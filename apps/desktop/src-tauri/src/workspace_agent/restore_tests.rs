//! Restore preserves reversible work and revokes old approvals.
//! A fresh AppState deliberately resets the in-process counter.
use super::*;
use crate::backup::{self, tests::make_file_backed_state};

fn draft(state: &AppState, request: &str, kind: &str) -> AppResult<Run> {
    let lease = state.begin_workspace_lease()?;
    let mut db = state.db_write_in_generation(lease.generation())?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let input = serde_json::from_value(json!({
        "sessionId":"s","courseIds":["c"],"clientRequestId":request,
        "userText":"Create one study item",
        "intent":{"kind":kind,"front":request,"back":"B"}
    }))?;
    let (run, generate) = start(&tx, None, &input, lease.generation(), now_millis())?;
    assert!(!generate);
    assert_eq!(run.phase, "awaiting_approval");
    tx.commit()?;
    Ok(run)
}

fn act(state: &AppState, run: &Run, action: &str) -> AppResult<Run> {
    let lease = state.begin_workspace_lease()?;
    let input = serde_json::from_value(json!({
        "taskId":run.id,"action":action,"revision":run.revision,"digest":run.digest
    }))?;
    let (result, generate) = transition(state, lease.generation(), &input)?;
    assert!(!generate);
    Ok(result)
}

fn counts(state: &AppState) -> AppResult<(i64, i64, i64)> {
    Ok(state.db_read()?.query_row(
        "SELECT (SELECT count(*) FROM question WHERE deleted_at IS NULL),
                (SELECT count(*) FROM flashcard WHERE deleted_at IS NULL),
                (SELECT count(*) FROM wa_receipt)",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?)
}

#[test]
fn encrypted_restore_revokes_pending_and_undo_approvals_but_preserves_receipts() -> AppResult<()> {
    let dir = tempfile::tempdir()?;
    let archive = dir.path().join("study.ksbackup");
    let password = "fixture-only-password";
    let source = make_file_backed_state(&dir.path().join("source"));
    let before_epoch = {
        let db = source.db_write()?;
        db.execute_batch(
            "INSERT INTO course(id,title,created_at,updated_at) VALUES ('c','Study',1,1);
             INSERT INTO tutor_session(id,title,scope_type,scope_id,created_at,updated_at)
             VALUES ('s','Study','course','c','1','1');
             INSERT INTO wa_notification(day,kind,created_at) VALUES ('2031-04-12','due',1);",
        )?;
        let enabled = preferences::WorkspacePreferences {
            due: true,
            morning: true,
            ..Default::default()
        };
        db.execute(
            "INSERT INTO kv(key,value,updated_at) VALUES ('workspace_agent.preferences.v1',?1,1)",
            [serde_json::to_string(&enabled)?],
        )?;
        assert!(preferences::get(&db)?.due);
        scope::epoch(&db)?
    };
    let question = draft(&source, "first", "practice")?;
    let applied = act(&source, &question, "apply")?;
    let old_inverse = act(&source, &applied, "undoPreview")?;
    let pending = draft(&source, "pending", "flashcard")?;
    let receipt = journal::receipt(&*source.db_read()?, &question.id, "apply")?.unwrap();
    assert_eq!(counts(&source)?, (1, 0, 1));
    backup::export_snapshot_blocking(&source, &archive, password, false)?;
    drop(source);

    let path = dir.path().join("restored");
    let restored = make_file_backed_state(&path);
    let old_generation = restored.restore_preflight_generation()?;
    let old_destination_epoch = scope::epoch(&*restored.db_read()?)?;
    backup::restore_snapshot_blocking(&restored, &archive, password)?;
    assert!(restored.db_write_in_generation(old_generation).is_err());
    let restored_epoch = {
        let db = restored.db_read()?;
        let epoch = scope::epoch(&db)?;
        assert_ne!(epoch, before_epoch);
        assert_ne!(epoch, old_destination_epoch);
        assert_eq!(
            journal::receipt(&db, &question.id, "apply")?.unwrap(),
            receipt
        );
        let cancelled = journal::load(&db, &pending.id)?;
        assert_eq!(cancelled.phase, "cancelled");
        assert_eq!(cancelled.view(&db)?["status"], "cancelled");
        assert!(cancelled.digest.is_empty() && cancelled.expires.is_none());
        assert_eq!(journal::load(&db, &question.id)?.phase, "applied");
        // Reminder history remains available for deduplication, but opting in
        // on a different installation does not enable notifications here.
        let prefs = preferences::get(&db)?;
        assert!(!prefs.due && !prefs.exam && !prefs.morning && !prefs.evening);
        assert!(
            db.prepare("SELECT 1 FROM wa_notification WHERE day='2031-04-12' AND kind='due'")?
                .exists([])?
        );
        epoch
    };
    assert!(act(&restored, &pending, "apply").is_err());
    assert!(act(&restored, &old_inverse, "undo").is_err());
    assert_eq!(counts(&restored)?, (1, 0, 1));
    let fresh = draft(&restored, "new-after-restore", "flashcard")?;
    assert_eq!(fresh.scope["workspaceEpoch"], restored_epoch);
    drop(restored);

    let reopened = make_file_backed_state(&path);
    assert_eq!(reopened.restore_preflight_generation()?, old_generation);
    assert_eq!(scope::epoch(&*reopened.db_read()?)?, restored_epoch);
    assert!(act(&reopened, &pending, "apply").is_err());
    assert!(act(&reopened, &old_inverse, "undo").is_err());
    assert_eq!(counts(&reopened)?, (1, 0, 1));
    assert_eq!(act(&reopened, &fresh, "apply")?.phase, "applied");
    let new_inverse = act(&reopened, &applied, "undoPreview")?;
    assert_ne!(new_inverse.digest, old_inverse.digest);
    assert_eq!(act(&reopened, &new_inverse, "undo")?.phase, "undone");
    assert_eq!(counts(&reopened)?, (0, 1, 3));
    let db = reopened.db_read()?;
    assert_eq!(
        journal::receipt(&db, &question.id, "apply")?.unwrap(),
        receipt
    );
    assert!(journal::receipt(&db, &question.id, "undo")?.is_some());
    assert!(!db.prepare("PRAGMA foreign_key_check")?.exists([])?);
    Ok(())
}
