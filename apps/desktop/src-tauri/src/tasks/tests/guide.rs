use super::*;
use crate::tasks::runner::{
    guide::{ID, RewriteUnit, attach_inspection, estimate_rewrite},
    run_skill_task_to_completion_with_params,
};
use serde_json::{Value, json};

#[tokio::test]
async fn chapter_quote_binds_the_selected_scope_and_can_only_start_one_task() {
    let dir = tempdir().unwrap();
    let (conn, req) = setup();
    let state = build_state(conn, dir.path());
    let server = MockServer::start().await;
    configure_deepseek_roles(&state, &server.uri(), None, "en-US", Some("en-US"));
    let estimate = {
        let conn = state.db_write().unwrap();
        let mut estimate = crate::tasks::estimator::estimate_skill_cost_with_addons(
            &conn, state.secrets.as_ref(), &req, None,
        ).unwrap();
        crate::tasks::runner::chapter_quote::issue(&conn, &req, &json!({}), &mut estimate).unwrap();
        estimate
    };
    let id = estimate.chapter_quote_id.unwrap();
    let extra = json!({"chapterQuoteId": id});
    let launch = |request, params| crate::tasks::runner::start_skill_task_bg_with_params(
        state.clone(), request, params, noop_emitter(),
    );
    let mut changed = req.clone();
    changed.section_ids = None;
    assert_eq!(launch(changed, extra.clone()).await.unwrap_err().code, "review_quote_stale");
    assert_eq!(launch(req.clone(), json!({"chapterQuoteId": id, "custom": 1})).await.unwrap_err().code,
               "review_quote_stale");
    assert!(task_list(&state.db_read().unwrap(), None, None).unwrap().is_empty());
    Mock::given(method("POST")).respond_with(reply("## Guide topic")).mount(&server).await;
    let task = launch(req.clone(), extra.clone()).await.unwrap();
    assert_eq!(launch(req, extra).await.unwrap_err().code, "review_quote_stale");
    for _ in 0..250 {
        if !state.tasks.lock().unwrap().contains_key(&task.id) { break; }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let db = state.db_read().unwrap();
    let tasks = task_list(&db, None, None).unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].status, TaskStatus::Completed);
    assert!(!super::super::repo::get_task_record(&db, &task.id).unwrap().params_json.contains(&id));
}

fn setup() -> (Connection, RunSkillRequest) {
    let conn = open_memory().unwrap();
    seed_builtin_skills(&conn).unwrap();
    let (course, material) = seed_20_chapter_textbook(&conn);
    conn.execute("UPDATE chunk SET token_count=3600", [])
        .unwrap();
    for (id, section, source) in [
        ("claimed", "ch_01", Some("ck_01_1")),
        ("unclaimed", "ch_02", Some("ck_02_1")),
        ("unlinked", "ch_02", None),
        ("elsewhere", "ch_04", Some("ck_04_1")),
    ] {
        conn.execute(
            "INSERT INTO knowledge_point (id,course_id,material_id,section_id,title,summary,created_at,updated_at)
             VALUES (?1,?2,?3,?4,?1,'',1,1)",
            params![id, course, material, section],
        ).unwrap();
        if let Some(chunk) = source {
            conn.execute(
                "INSERT INTO knowledge_point_chunk (kp_id,chunk_id,relevance) VALUES (?1,?2,1)",
                params![id, chunk],
            )
            .unwrap();
        }
    }
    (
        conn,
        RunSkillRequest {
            skill_id: ID.into(),
            scope_kind: "material".into(),
            scope_id: material,
            section_ids: Some(vec!["ch_01".into(), "ch_02".into(), "ch_03".into()]),
            detail: Some("standard".into()),
            out_lang: Some("en-US".into()),
            custom_prompt: None,
            title: Some("My guide".into()),
        },
    )
}

fn reply(content: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "choices":[{"message": {"content":content}}],
        "usage":{"prompt_tokens":30, "completion_tokens":10}
    }))
}

#[tokio::test]
async fn chapter_order_guides_sort_new_work_but_resume_and_rewrite_original_unit_indexes() {
    use crate::skills::executor::{ScopeOrder, resolve_scope_context_in_order};
    use crate::skills::loader::get_skill_bundle;
    use crate::tasks::{repo, runner};

    let temp = tempdir().unwrap();
    let (mut conn, mut req) = setup();
    conn.execute_batch(
        "UPDATE material SET title='Chapter 10',created_at=1;
         INSERT INTO material (id,course_id,kind,title,file_path,sha256,page_count,parse_status,created_at,updated_at)
           SELECT 'early',course_id,'pdf','Chapter 2','early','early',8,'ready',2,2 FROM material;
         INSERT INTO section (id,material_id,ord,level,title,page_start,page_end)
           VALUES ('early-sec','early',0,1,'Introduction',1,8);
         INSERT INTO chunk (id,material_id,section_id,ord,text,page_start,page_end,token_count)
           VALUES ('early-ck','early','early-sec',0,'Fundamentals of linear algebra.',3,3,8);",
    ).unwrap();
    req.scope_kind = "course".into();
    req.scope_id = conn
        .query_row("SELECT id FROM course LIMIT 1", [], |r| r.get(0))
        .unwrap();
    req.section_ids = Some(vec!["ch_01".into(), "early-sec".into()]);

    // Materialize the exact pre-upgrade checkpoint format, including missing order metadata.
    let old_scope = resolve_scope_context_in_order(
        &conn,
        "course",
        &req.scope_id,
        req.section_ids.as_deref(),
        false,
        ScopeOrder::Import,
    )
    .unwrap();
    let def = get_skill_bundle(&conn, ID).unwrap().definition;
    let steps = runner::materialize_steps(&def, &old_scope, "standard").unwrap();
    let params = json!({"request":req,"outLang":"en-US","detail":"standard","title":"Old guide"});
    repo::create_task_with_steps(
        &mut conn,
        "legacy",
        "skill",
        Some(ID),
        "course",
        &req.scope_id,
        "Old guide",
        &params.to_string(),
        0,
        0,
        0.0,
        &steps,
        None,
    )
    .unwrap();
    assert_eq!(recover_interrupted_tasks(&conn).unwrap(), 1);
    let state = build_state(conn, temp.path());
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(|r: &Request| {
            let body = String::from_utf8_lossy(&r.body);
            if body.contains("[chunk:early-ck|") {
                reply("## Earlier topic [[cite:early-ck|p.3]]")
            } else if body.contains("[chunk:ck_01_1|") {
                reply("## Later topic [[cite:ck_01_1|p.1]]")
            } else {
                reply("# Review overview")
            }
        })
        .expect(8)
        .mount(&server)
        .await;
    configure_deepseek_roles(&state, &server.uri(), None, "en-US", Some("en-US"));
    let new = run_skill_task_to_completion(state.clone(), req.clone(), noop_emitter())
        .await
        .unwrap();
    {
        let conn = state.db_read().unwrap();
        let units = task_get(&conn, &new.id).unwrap().guide_units.unwrap();
        assert_eq!(units[0].material_title, "Chapter 2");
        let doc = artifact_get(&conn, &new.artifact_id.unwrap()).unwrap();
        assert_eq!(doc.section_ids, ["early-sec", "ch_01"]);
        assert!(
            doc.content_md.find("Earlier topic").unwrap()
                < doc.content_md.find("Later topic").unwrap()
        );
        assert!(doc.content_md.contains("[[cite:early-ck|p.3]]"));
    }
    let requests = server.received_requests().await.unwrap();
    let request: Value = serde_json::from_slice(&requests.last().unwrap().body).unwrap();
    let overview = request["messages"].as_array().unwrap().last().unwrap()["content"]
        .as_str()
        .unwrap();
    // A generated topic heading may omit the number that only appears on the file.
    let first = overview.find("Chapter 2 — Introduction").expect(overview);
    let second = overview.find("Chapter 10 — ").expect(overview);
    assert!(first < overview.find("Earlier topic").unwrap());
    assert!(overview.find("Earlier topic").unwrap() < second);
    assert!(second < overview.find("Later topic").unwrap());
    assert!(!overview.contains("[P1]") && !overview.contains("[P2]"));
    let resumed = resume_task_to_completion(state.clone(), "legacy".into(), noop_emitter())
        .await
        .unwrap();
    let target = RewriteUnit {
        artifact_id: resumed.artifact_id.unwrap(),
        unit_index: 0,
    };
    {
        let conn = state.db_read().unwrap();
        assert!(estimate_rewrite(&conn, state.secrets.as_ref(), &req, target.clone()).is_ok());
    }
    let revised = run_skill_task_to_completion_with_params(
        state.clone(),
        req,
        json!({"rewriteGuideUnit":target}),
        noop_emitter(),
    )
    .await
    .unwrap();
    let conn = state.db_read().unwrap();
    let doc = artifact_get(&conn, &revised.artifact_id.unwrap()).unwrap();
    assert_eq!(doc.section_ids, ["ch_01", "early-sec"]);
    assert!(
        doc.content_md.find("Later topic").unwrap() < doc.content_md.find("Earlier topic").unwrap()
    );
}

#[tokio::test]
async fn review_study_guide_stops_at_failure_resumes_and_rewrites_one_unit_in_a_copy() {
    let temp = tempdir().unwrap();
    let (conn, req) = setup();
    let state = build_state(conn, temp.path());
    let server = MockServer::start().await;
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = calls.clone();
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(
            move |_: &Request| match counter.fetch_add(1, Ordering::SeqCst) {
                0 => reply("## Saved unit one [[cite:ck_01_1|p.1]]"),
                1 => ResponseTemplate::new(503),
                2 => reply("## Old unit two"),
                3 => reply("## Saved unit three"),
                4 => reply("# Old overview [[cite:ck_04_1|p.31]]"),
                5 => reply("## Rewritten unit two"),
                _ => reply("# New overview"),
            },
        )
        .mount(&server)
        .await;
    configure_deepseek_roles(&state, &server.uri(), None, "en-US", Some("en-US"));
    run_skill_task_to_completion(state.clone(), req.clone(), noop_emitter())
        .await
        .unwrap_err();
    assert_eq!(
        calls.load(Ordering::SeqCst),
        2,
        "no transport retry or later unit"
    );
    let id = {
        let conn = state.db_read().unwrap();
        let task = task_list(&conn, None, None).unwrap().remove(0);
        assert_eq!(task.status, TaskStatus::Failed);
        let detail = task_get(&conn, &task.id).unwrap();
        let units = detail.guide_units.unwrap();
        assert_eq!(units.len(), 3);
        assert!(
            units[0]
                .content_md
                .as_ref()
                .unwrap()
                .contains("Saved unit one")
        );
        assert!(units[1].content_md.is_none() && units[2].content_md.is_none());
        assert!(
            detail
                .steps
                .iter()
                .any(|s| s.step_key == "units:2:draft" && s.attempts == 0)
        );
        task.id
    };
    let task = retry_failed_task_to_completion(state.clone(), id, noop_emitter())
        .await
        .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 5);
    let old_id = task.artifact_id.unwrap();
    let target = RewriteUnit {
        artifact_id: old_id.clone(),
        unit_index: 1,
    };
    let extra = json!({"rewriteGuideUnit":target});
    let original = {
        let conn = state.db_read().unwrap();
        let mut old = artifact_get(&conn, &old_id).unwrap();
        attach_inspection(&conn, &mut old);
        let meta: Value = serde_json::from_str(&old.metadata_json).unwrap();
        assert_eq!(meta["guideCanRewrite"], true);
        assert!(!old.citations.contains_key("ck_04_1"));
        let points = meta["guideCoverage"].as_array().unwrap();
        assert_eq!(points.len(), 3);
        assert!(points.iter().any(|p| p["id"] == "claimed"
            && p["cited"] == true
            && p["source"]["chunkId"] == "ck_01_1"));
        assert!(points.iter().any(|p| p["id"] == "unclaimed"
            && p["cited"] == false
            && p["source"]["chunkId"] == "ck_02_1"));
        assert!(
            points
                .iter()
                .any(|p| p["id"] == "unlinked" && p["source"].is_null())
        );
        let cost = estimate_rewrite(&conn, state.secrets.as_ref(), &req, target.clone()).unwrap();
        assert_eq!(cost.step_count, 4);
        let full = estimate_skill_cost(&conn, state.secrets.as_ref(), &req).unwrap();
        assert!(cost.prompt_tokens < full.prompt_tokens);
        let mut invalid = target.clone();
        invalid.unit_index = 9;
        assert!(estimate_rewrite(&conn, state.secrets.as_ref(), &req, invalid).is_err());
        old.content_md
    };
    assert_eq!(
        calls.load(Ordering::SeqCst),
        5,
        "estimation and inspection are local"
    );
    let mut ui_req = req.clone();
    ui_req.section_ids = None;
    let revision = run_skill_task_to_completion_with_params(
        state.clone(),
        ui_req.clone(),
        extra.clone(),
        noop_emitter(),
    )
    .await
    .unwrap();
    assert_eq!(
        calls.load(Ordering::SeqCst),
        7,
        "only the selected unit and overview"
    );
    {
        let conn = state.db_write().unwrap();
        let new = artifact_get(&conn, revision.artifact_id.as_deref().unwrap()).unwrap();
        assert_ne!(new.summary.id, old_id);
        assert!(
            new.content_md.contains("Saved unit one")
                && new.content_md.contains("Saved unit three")
        );
        assert!(
            new.content_md.contains("Rewritten unit two")
                && !new.content_md.contains("Old unit two")
        );
        assert_eq!(artifact_get(&conn, &old_id).unwrap().content_md, original);
        let detail = task_get(&conn, &revision.id).unwrap();
        assert!(
            detail
                .steps
                .iter()
                .any(|s| s.step_key == "units:0:draft" && s.attempts == 0 && s.prompt_tokens == 0)
        );
        assert_eq!(revision.actual_prompt_tokens, 60);
        conn.execute(
            "UPDATE chunk SET text='Replacement content' WHERE id='ck_01_1'",
            [],
        )
        .unwrap();
        assert!(estimate_rewrite(&conn, state.secrets.as_ref(), &req, target).is_err());
        conn.execute(
            "UPDATE material SET deleted_at=1 WHERE id=?1",
            [&req.scope_id],
        )
        .unwrap();
    }
    assert!(
        run_skill_task_to_completion_with_params(state.clone(), ui_req, extra, noop_emitter())
            .await
            .is_err()
    );
    assert_eq!(calls.load(Ordering::SeqCst), 7);
}

#[tokio::test]
async fn review_study_guide_retries_only_corrupt_check_and_counts_reported_usage() {
    let temp = tempdir().unwrap();
    let (conn, mut req) = setup();
    req.detail = Some("deep".into());
    req.section_ids = Some(vec!["ch_01".into()]);
    let state = build_state(conn, temp.path());
    let server = MockServer::start().await;
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = calls.clone();
    Mock::given(method("POST"))
        .respond_with(
            move |_: &Request| match counter.fetch_add(1, Ordering::SeqCst) {
                0 => reply("## Unchecked draft"),
                1 => reply("\u{fffd}\u{fffd}\u{fffd}\u{fffd}\u{fffd}\u{fffd}\u{fffd}"),
                2 => reply("## Checked version"),
                _ => reply("# Overview"),
            },
        )
        .mount(&server)
        .await;
    configure_deepseek_roles(
        &state,
        &server.uri(),
        Some(&server.uri()),
        "en-US",
        Some("en-US"),
    );
    run_skill_task_to_completion(state.clone(), req, noop_emitter())
        .await
        .unwrap_err();
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    let id = {
        let conn = state.db_read().unwrap();
        let task = task_list(&conn, None, None).unwrap().remove(0);
        let detail = task_get(&conn, &task.id).unwrap();
        assert_eq!(task.actual_prompt_tokens, 60);
        assert!(detail.guide_units.unwrap()[0].content_md.is_none());
        task.id
    };
    let done = retry_failed_task_to_completion(state.clone(), id, noop_emitter())
        .await
        .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 4);
    assert_eq!(done.actual_prompt_tokens, 120);
    let conn = state.db_read().unwrap();
    assert_eq!(
        task_get(&conn, &done.id).unwrap().guide_units.unwrap()[0]
            .content_md
            .as_deref(),
        Some("## Checked version")
    );
}

#[tokio::test]
async fn review_study_guide_plan_removal_blocks_rewrite_but_keeps_saved_document() {
    let temp = tempdir().unwrap();
    let (conn, mut req) = setup();
    conn.execute(
        "INSERT INTO study_plan (id, title, course_id, created_at, updated_at)
         SELECT 'plan-a', 'Plan', course_id, 1, 1 FROM material WHERE id=?1",
        [&req.scope_id],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO plan_material (plan_id, material_id, ord) VALUES ('plan-a',?1,0)",
        [&req.scope_id],
    )
    .unwrap();
    req.scope_kind = "plan".into();
    req.scope_id = "plan-a".into();
    req.section_ids = Some(vec!["ch_01".into()]);
    let state = build_state(conn, temp.path());
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(reply("Study text [[cite:ck_01_1|p.1]]"))
        .expect(2)
        .mount(&server)
        .await;
    configure_deepseek_roles(&state, &server.uri(), None, "en-US", Some("en-US"));
    let task = run_skill_task_to_completion(state.clone(), req.clone(), noop_emitter())
        .await
        .unwrap();
    let id = task.artifact_id.unwrap();
    {
        let conn = state.db_write().unwrap();
        let mut old = artifact_get(&conn, &id).unwrap();
        // An orphaned guide can still navigate its visible, original sections.
        old.summary.task_id = None;
        attach_inspection(&conn, &mut old);
        assert!(old.citations.contains_key("ck_01_1"));
        assert_eq!(
            serde_json::from_str::<Value>(&old.metadata_json).unwrap()["guideCanRewrite"],
            false
        );
        conn.execute("DELETE FROM plan_material WHERE plan_id='plan-a'", [])
            .unwrap();
        let mut stale = artifact_get(&conn, &id).unwrap();
        attach_inspection(&conn, &mut stale);
        assert_eq!(old.content_md, stale.content_md);
        assert!(stale.citations.is_empty());
        assert_eq!(
            serde_json::from_str::<Value>(&stale.metadata_json).unwrap()["guideCanRewrite"],
            false
        );
    }
    let extra = json!({"rewriteGuideUnit":{"artifactId":id,"unitIndex":0}});
    assert!(
        run_skill_task_to_completion_with_params(state, req, extra, noop_emitter())
            .await
            .is_err()
    );
    server.verify().await;
}
