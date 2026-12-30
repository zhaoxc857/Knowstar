use super::*;
use crate::commands::materials::material_generate_outline;

#[test]
fn retry_permission_requires_both_a_step_and_its_attempt_counter() {
    assert_eq!(retry_permission(None, None).unwrap(), None);
    assert_eq!(
        retry_permission(Some("two".into()), Some(2)).unwrap(),
        Some(("two".into(), 2))
    );
    for (step, attempts) in [
        (Some("two"), None),
        (None, Some(1)),
        (Some(" "), Some(1)),
        (Some("two"), Some(0)),
        (Some("two"), Some(-1)),
    ] {
        let err = retry_permission(step.map(String::from), attempts).unwrap_err();
        assert_eq!(err.code, "review_confirmation_required");
    }
}

#[tokio::test]
async fn old_outline_never_calls_a_model_without_a_quote() {
    let err = material_generate_outline("m".into()).await.unwrap_err();
    assert_eq!(err.code, "review_confirmation_required");
}

#[test]
fn legacy_import_options_never_authorize_vision() {
    for value in [None, Some(false), Some(true)] {
        assert_eq!(local_import_vision(value), Some(false));
    }
}

#[test]
fn protect_both_builtins_by_slug_and_database_id_and_preserve_other_skills() {
    let conn = crate::db::open_memory().unwrap();
    crate::skills::seed_builtin_skills(&conn).unwrap();
    for slug in ["ks.review.study-guide", "ks.review.cram-sheet"] {
        let id: String = conn
            .query_row("SELECT id FROM skill WHERE slug=?1", [slug], |row| {
                row.get(0)
            })
            .unwrap();
        for key in [slug, &id] {
            assert_eq!(
                guard_legacy_skill(&conn, key).unwrap_err().code,
                "review_confirmation_required"
            );
        }
    }
    guard_legacy_skill(&conn, "ks.review.flashcards").unwrap();
    guard_legacy_skill(&conn, "custom.reader").unwrap();
}

#[test]
fn legacy_resume_must_reconfirm_and_only_review_runner_can_continue_v1() {
    let conn = crate::db::open_memory().unwrap();
    conn.execute_batch("INSERT INTO course(id,title,created_at,updated_at) VALUES ('c','Course',1,1);
        INSERT INTO task (id, kind, skill_id, scope_kind, scope_id, title, status, params_json, created_at, updated_at)
        VALUES ('old','skill','ks.review.study-guide','global','','Old','failed','{}',1,1),
               ('unscoped','review_v1','ks.review.study-guide','global','','New','failed','{}',1,1),
               ('new','review_v1','ks.review.study-guide','course','c','New','failed','{}',1,1),
               ('other','skill','custom.reader','global','','Read','failed','{}',1,1)").unwrap();
    for action in [LegacyAction::Resume, LegacyAction::Checkpoint] {
        assert_eq!(
            guard_task_action(&conn, "old", action).unwrap_err().code,
            "review_confirmation_required"
        );
        guard_task_action(&conn, "other", action).unwrap();
        assert_eq!(
            guard_task_action(&conn, "unscoped", action).unwrap_err().code,
            "task_not_found"
        );
    }
    guard_task_action(&conn, "new", LegacyAction::Resume).unwrap();
    assert_eq!(
        guard_task_action(&conn, "new", LegacyAction::Checkpoint)
            .unwrap_err()
            .code,
        "review_confirmation_required"
    );
}

#[test]
fn review_prepare_errors_can_only_name_a_numeric_target_in_the_estimate() {
    for code in ["review_image_unavailable", "review_prepare_unavailable", "review_scope_invalid"] {
        let error = AppError::new(code, "prepare:2:0");
        assert_eq!(error.clone().for_prepare_estimate(), error);
        assert_eq!(error.for_review().message, "");
        for input in ["private", "prepare:1:3:4", "prepare:1:../", "prepare:0:2",
                      "prepare:12:-1", "prepare:1:2147483648", "prepare:0001:2"] {
            assert_eq!(AppError::new(code, input).for_prepare_estimate().message, "");
        }
    }
    assert_eq!(AppError::new("http", "prepare:1:48").for_prepare_estimate().message, "");
}

#[test]
fn review_errors_never_forward_provider_or_storage_details() {
    for code in [
        "review_quote_stale",
        "review_incomplete",
        "db",
        "http",
        "cancelled",
    ] {
        let e = AppError::new(code, "private-response").for_review();
        assert_eq!(e.code, code);
        assert!(
            !serde_json::to_string(&e)
                .unwrap()
                .contains("private-response")
        );
    }
}

#[tokio::test]
async fn restore_waits_for_the_blocking_worker_and_suppresses_late_data() {
    use std::time::Duration;
    let dir = tempfile::tempdir().unwrap();
    let state = crate::backup::tests::make_file_backed_state(dir.path());
    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
    let (finish_tx, finish_rx) = std::sync::mpsc::channel();
    let worker = tokio::spawn(review_job(state.clone(), move |state, lease| {
        let old_id = lease.generation();
        let _: i32 = read_snapshot(state, |tx| {
            Ok(tx.query_row("SELECT 42", [], |row| row.get(0))?)
        })?;
        ready_tx.send((old_id, lease.cancel_token())).unwrap();
        finish_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        Ok("private old image")
    }));
    let (generation, cancel) = ready_rx.await.unwrap();
    let restore = std::thread::spawn(move || {
        state.run_workspace_restore_maintenance(generation, Duration::from_secs(8), |_| Ok(()))
    });
    tokio::time::timeout(Duration::from_secs(5), cancel.cancelled())
        .await
        .unwrap();
    assert!(!restore.is_finished());
    finish_tx.send(()).unwrap();
    let error = worker.await.unwrap().unwrap_err();
    assert_eq!(error.code, "cancelled");
    assert!(error.message.is_empty());
    restore.join().unwrap().unwrap();
}

#[tokio::test]
async fn review_async_retains_admission_when_the_caller_disconnects() {
    use std::time::Duration;
    let dir = tempfile::tempdir().unwrap();
    let state = crate::backup::tests::make_file_backed_state(dir.path());
    for disconnect in [true, false] {
        let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
        let (finish_tx, finish_rx) = tokio::sync::oneshot::channel();
        let caller = tokio::spawn(review_async(state.clone(), move |state| async move {
            let lease = state.begin_workspace_lease()?;
            ready_tx.send((lease.generation(), lease.cancel_token())).unwrap();
            drop(lease);
            finish_rx.await.unwrap();
            // Scoped reads may finish while draining. New admissions must fail.
            assert!(state.db_read().is_ok());
            assert!(state.begin_workspace_lease().is_err());
            Ok("private result")
        }));
        let (generation, cancel) = ready_rx.await.unwrap();
        if disconnect {
            caller.abort();
        }
        let active = state.clone();
        let restore = std::thread::spawn(move || {
            active.run_workspace_restore_maintenance(generation, Duration::from_secs(8), |_| Ok(()))
        });
        tokio::time::timeout(Duration::from_secs(5), cancel.cancelled()).await.unwrap();
        assert!(!restore.is_finished());
        finish_tx.send(()).unwrap();
        if disconnect {
            assert!(caller.await.unwrap_err().is_cancelled());
        } else {
            let error = caller.await.unwrap().unwrap_err();
            assert_eq!(error.code, "cancelled");
            assert!(error.message.is_empty());
        }
        // Keep the single-thread executor polling the detached worker.
        tokio::task::spawn_blocking(move || restore.join().unwrap())
            .await
            .unwrap()
            .unwrap();
    }
    let error = review_async(state, |_| async { Err::<(), _>(AppError::db("private")) })
        .await
        .unwrap_err();
    assert!(error.message.is_empty());
}

#[tokio::test]
async fn review_writer_uses_admission_generation_and_hides_storage_errors() {
    let dir = tempfile::tempdir().unwrap();
    let state = crate::backup::tests::make_file_backed_state(dir.path());
    let result = review_job(state.clone(), |state, lease| {
        write_current(state, lease, |db| {
            db.execute(
                "INSERT INTO course(id,title,created_at,updated_at) VALUES('c','title',1,1)",
                [],
            )?;
            Ok(42)
        })
    })
    .await
    .unwrap();
    assert_eq!(result, 42);
    let error = review_job(state, |state, lease| {
        write_current::<()>(state, lease, |_| Err(AppError::db("private db path")))
    })
    .await
    .unwrap_err();
    assert_eq!(error.code, "db");
    assert!(error.message.is_empty());
}

#[test]
fn registered_source_commands_reject_unknown_fields_and_paths() {
    use crate::materials::{
        bundle::BundleReq,
        review_source::{ImageReq, SourceListReq},
    };
    use serde_json::{from_value, json};
    let _ = (
        super::review_bundle_create,
        super::review_source_list,
        super::review_image_get,
    );
    let bundle = json!({"title":"New","materialIds":["a","b"],"requestId":"req"});
    let req: BundleReq = from_value(bundle).unwrap();
    assert_eq!(req.material_ids, ["a", "b"]);
    assert!(from_value::<SourceListReq>(json!({"materialIds":["a"],"courseId":"b"})).is_err());
    let mut input = json!({"materialId":"m","revision":"a1","imageId":"i"});
    let req: ImageReq = from_value(input.clone()).unwrap();
    assert_eq!(req.image_id, "i");
    input["path"] = json!("file:///private");
    assert!(from_value::<ImageReq>(input).is_err());
}

#[test]
fn review_confirmation_commands_have_a_fallback_when_the_channel_disconnects() {
    use crate::tasks::TaskEvent;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let _ = (super::review_estimate, super::review_start);
    let dir = tempfile::tempdir().unwrap();
    let state = crate::backup::tests::make_file_backed_state(dir.path());
    let callbacks = Arc::new(AtomicUsize::new(0));
    let count = callbacks.clone();
    let ch = tauri::ipc::Channel::new(move |_| {
        count.fetch_add(1, Ordering::SeqCst);
        Err(tauri::Error::Io(std::io::ErrorKind::BrokenPipe.into()))
    });
    seed_running_review(&state);
    let view = super::super::dispatch_task_event(
        &state,
        &ch,
        TaskEvent::StepCompleted {
            task_id: "live".into(),
            step_id: "step".into(),
            step_key: "analysis".into(),
            completed_steps: 1,
            total_steps: 3,
        },
    )
    .unwrap();
    assert_eq!(callbacks.load(Ordering::SeqCst), 1);
    assert_eq!(view.id, "live");
    assert_eq!(view.title, "Current");
    let hidden = super::super::dispatch_task_event(
        &state,
        &ch,
        TaskEvent::StepCompleted {
            task_id: "unscoped".into(),
            step_id: "step".into(),
            step_key: "analysis".into(),
            completed_steps: 1,
            total_steps: 3,
        },
    );
    assert_eq!(callbacks.load(Ordering::SeqCst), 2);
    assert!(hidden.is_none());
}

fn seed_running_review(state: &Arc<AppState>) {
    let lease = state.begin_workspace_lease().unwrap();
    write_current(state, &lease, |db| {
        db.execute_batch("INSERT INTO course(id,title,created_at,updated_at) VALUES ('c','Course',1,1);
            INSERT INTO task(id,kind,scope_kind,scope_id,title,status,params_json,created_at,updated_at)
            VALUES ('unscoped','review_v1','global','','Current','running','{}',1,1),
                   ('live','review_v1','course','c','Current','running','{}',1,1)")?;
        Ok(())
    }).unwrap();
}

#[test]
fn pricing_accepts_scoped_choices_but_rejects_expanded_access() {
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../src/lib/review-fixtures/personal.json"
    ))
    .unwrap();
    let mut draft: ReviewDraft = serde_json::from_value(fixture["draft"].clone()).unwrap();
    validate_generation(&draft).unwrap();
    draft.prepare_retests = false;
    validate_generation(&draft).unwrap();
    draft.personal.as_mut().unwrap().selections[0].ranges[0].start_page -= 1;
    assert_eq!(validate_generation(&draft).unwrap_err().code, "review_history_denied");
    draft.personal = None;
    validate_generation(&draft).unwrap();
    draft.prepare_retests = true;
    validate_generation(&draft).unwrap();
}
