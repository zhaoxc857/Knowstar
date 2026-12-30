use super::*;
use crate::learning::{
    card_events::{record, tests::event},
    grading::tests::{expect_grades, subjective_grading_fixture},
};
use serde_json::json;

fn answer(state: &AppState, q: &str, n: i64, self_grade: bool) -> AppResult<String> {
    let mut db = state.db_write()?;
    let tx = db.transaction()?;
    let sid = format!("s{n}");
    let mut submit = event(q, &sid, "submit");
    submit.answer_json = Some(json!({"text":format!("work{n}!")}).to_string());
    let id = record(&tx, &submit, n)?.attempt_id.unwrap();
    if self_grade {
        record(&tx, &event(q, &sid, "selfGrade"), n + 100)?;
    }
    tx.commit()?;
    Ok(id)
}
fn prepare(state: &Arc<AppState>, ids: Vec<String>) -> AppResult<ReviewGradeApplyReq> {
    let q = quote(
        state,
        ReviewGradeQuoteReq {
            attempt_ids: ids.clone(),
        },
    )?;
    assert_eq!(q.attempt_ids, ids);
    Ok(ReviewGradeApplyReq {
        attempt_ids: ids,
        quote_id: q.quote_id,
    })
}
#[tokio::test]
async fn selected_3_and_7_then_only_failed_7_without_new_attempts() -> AppResult<()> {
    let (_dir, state, server, q) = subjective_grading_fixture().await;
    let ids = (1..=10)
        .map(|i| answer(&state, &q, i, true))
        .collect::<AppResult<Vec<_>>>()?;
    let chosen = vec![ids[2].clone(), ids[6].clone()];
    let req = prepare(&state, chosen.clone())?;
    let stale = prepare(&state, chosen.clone())?;
    let success = json!({"is_correct":true,"score":0.9,"feedback":"Good conclusion"});
    let changed = ReviewGradeApplyReq {
        attempt_ids: vec![ids[6].clone()],
        ..req.clone()
    };
    assert!(apply(&state, changed).await.is_err());
    assert!(server.received_requests().await.unwrap().is_empty());
    expect_grades(&server, success.clone(), 1).await;
    expect_grades(&server, json!({"bad":1}), 1).await;
    expect_grades(&server, success, 1).await;
    let (a, b) = tokio::join!(apply(&state, req.clone()), apply(&state, req.clone()));
    let _ = b?;
    a?;
    let items = apply(&state, req).await?;
    assert_eq!(
        items.iter().map(|x| x.status.as_str()).collect::<Vec<_>>(),
        ["done", "failed"]
    );
    assert_eq!(
        items[0].card.as_ref().unwrap().source.as_deref(),
        Some("ai")
    );
    assert!(
        apply(&state, stale)
            .await?
            .iter()
            .all(|i| i.status == "skipped")
    );
    let retry = prepare(&state, vec![ids[6].clone()])?;
    assert_eq!(apply(&state, retry).await?[0].status, "done");
    let sent = server
        .received_requests()
        .await
        .unwrap()
        .into_iter()
        .map(|r| {
            let body = String::from_utf8(r.body).unwrap();
            (1..=10)
                .find(|i| body.contains(&format!("work{i}!")))
                .unwrap()
        })
        .collect::<Vec<_>>();
    assert_eq!(sent, [3, 7, 7]);
    let db = state.db_read()?;
    for (sql, want) in [
        ("SELECT count(*) FROM attempt", 10),
        (
            "SELECT count(*) FROM attempt a JOIN rs_card_session s ON s.attempt_id=a.id
             WHERE a.answer_json=s.answer_json AND a.created_at=s.submitted_at",
            10,
        ),
        ("SELECT count(*) FROM rs_retest", 0),
        ("SELECT count(*) FROM llm_usage", 3),
        ("SELECT count(*) FROM attempt WHERE grading_mode='self'", 8),
        (
            "SELECT count(*) FROM rs_card_event WHERE kind='selfGrade'",
            10,
        ),
    ] {
        assert_eq!(
            db.query_row(sql, [], |r| r.get::<_, i64>(0))?,
            want,
            "{sql}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn running_answer_blocks_the_entire_second_quote_until_paid_failure_is_known() -> AppResult<()>
{
    use wiremock::{Mock, Request, ResponseTemplate, matchers::method};

    let (_dir, state, server, q) = subjective_grading_fixture().await;
    let a = answer(&state, &q, 1, true)?;
    let b = answer(&state, &q, 2, true)?;
    let first = prepare(&state, vec![a.clone()])?;
    let (send, recv) = std::sync::mpsc::channel();
    let during_post = Arc::clone(&state);
    let overlapping = vec![b, a.clone()];
    Mock::given(method("POST"))
        .respond_with(move |_: &Request| {
            // Quote [B, A] while A's first paid reply is still in flight.
            send.send(prepare(&during_post, overlapping.clone()))
                .unwrap();
            ResponseTemplate::new(200).set_body_json(json!({
                "choices": [{ "message": { "content": "{}" } }],
                "usage": { "prompt_tokens": 10, "completion_tokens": 5 }
            }))
        })
        .up_to_n_times(1)
        .expect(1)
        .mount(&server)
        .await;
    let failed = apply(&state, first.clone()).await?;
    assert_eq!(failed[0].code.as_deref(), Some("review_output_invalid"));
    assert_eq!(apply(&state, first).await?, failed);
    let overlap = recv.try_recv().unwrap();
    if let Ok(req) = &overlap {
        // A stale second confirmation must never send A again after its failure.
        apply(&state, req.clone()).await?;
    }
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
    assert_eq!(overlap.unwrap_err().code, "review_request_conflict");
    assert_eq!(
        state
            .db_read()?
            .query_row("SELECT count(*) FROM rs_grade_item", [], |r| r
                .get::<_, i64>(0))?,
        1
    );
    expect_grades(
        &server,
        json!({"is_correct":true,"score":0.9,"feedback":"Good conclusion"}),
        1,
    )
    .await;
    let retry = prepare(&state, vec![a])?;
    assert_eq!(apply(&state, retry).await?[0].status, "done");
    assert_eq!(server.received_requests().await.unwrap().len(), 2);
    Ok(())
}

#[tokio::test]
async fn earlier_mixed_quote_cannot_resend_an_answer_after_another_claim_is_lost() -> AppResult<()>
{
    let (_dir, state, server, q) = subjective_grading_fixture().await;
    let a = answer(&state, &q, 1, true)?;
    let b = answer(&state, &q, 2, true)?;
    let earlier = prepare(&state, vec![b, a.clone()])?;
    let later = prepare(&state, vec![a.clone()])?;
    {
        let mut db = state.db_write()?;
        let tx = db.transaction()?;
        let Claim::Send(plan) = claim(&state, &tx, &later.quote_id, &a, now_millis())? else {
            panic!("the new quote should claim the first answer");
        };
        finish(
            &plan.receipt,
            &tx,
            &later.quote_id,
            &a,
            Err(AppError::new(UNCERTAIN, "")),
        )?;
        tx.commit()?;
    }
    expect_grades(
        &server,
        json!({"is_correct":true,"score":0.9,"feedback":"Good conclusion"}),
        1,
    )
    .await;
    let items = apply(&state, earlier.clone()).await?;
    assert_eq!(items[0].status, "done");
    assert_eq!(items[1].code.as_deref(), Some("review_quote_stale"));
    assert_eq!(apply(&state, earlier).await?, items);
    assert_eq!(
        apply(&state, later).await?[0].code.as_deref(),
        Some(UNCERTAIN)
    );
    let sent = server.received_requests().await.unwrap();
    assert_eq!(sent.len(), 1);
    assert!(String::from_utf8_lossy(&sent[0].body).contains("work2!"));
    Ok(())
}

#[tokio::test]
async fn ungraded_and_invalid_sets_and_stale_before_send() -> AppResult<()> {
    let (_dir, state, server, q) = subjective_grading_fixture().await;
    let id = answer(&state, &q, 2, false)?;
    for ids in [vec![], vec![id.clone(), id.clone()], vec!["unknown".into()]] {
        assert!(prepare(&state, ids).is_err());
    }
    let req = prepare(&state, vec![id.clone()])?;
    state
        .db_write()?
        .execute("UPDATE question SET stem='changed' WHERE id=?", [&q])?;
    assert_eq!(apply(&state, req).await?[0].status, "skipped");
    assert!(server.received_requests().await.unwrap().is_empty());
    expect_grades(
        &server,
        json!({"is_correct":false,"score":0.1,"feedback":"Missing justification."}),
        1,
    )
    .await;
    let req = prepare(&state, vec![id.clone()])?;
    assert_eq!(apply(&state, req).await?[0].status, "done");
    let db = state.db_read()?;
    assert_eq!(
        db.query_row("SELECT created_at FROM attempt WHERE id=?", [id], |r| r
            .get::<_, i64>(0))?,
        2
    );
    Ok(())
}
#[tokio::test]
async fn refused_request_can_be_requoted_but_unknown_is_never_resent() -> AppResult<()> {
    use wiremock::{Mock, ResponseTemplate, matchers::method};
    let (_dir, state, server, q) = subjective_grading_fixture().await;
    let id = answer(&state, &q, 3, true)?;
    let req = prepare(&state, vec![id.clone()])?;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(503))
        .expect(1)
        .mount(&server)
        .await;
    let failed = apply(&state, req.clone()).await?;
    assert_eq!(failed[0].code.as_deref(), Some("review_incomplete"));
    assert_eq!(apply(&state, req).await?, failed);
    let next = prepare(&state, vec![id.clone()])?;
    state.db_write()?.execute(
        "UPDATE rs_grade_item SET state='unknown',code='review_usage_uncertain'
 WHERE quote_id=?",
        [&next.quote_id],
    )?;
    assert_eq!(
        apply(&state, next).await?[0].code.as_deref(),
        Some(UNCERTAIN)
    );
    assert_eq!(
        state
            .db_read()?
            .query_row("SELECT grading_mode FROM attempt WHERE id=?", [id], |r| {
                r.get::<_, String>(0)
            })?,
        "self"
    );
    Ok(())
}
#[tokio::test]
async fn concurrent_self_grade_survives_late_reply() -> AppResult<()> {
    let (_dir, state, _server, q) = subjective_grading_fixture().await;
    let id = answer(&state, &q, 3, false)?;
    let req = prepare(&state, vec![id.clone()])?;
    let mut db = state.db_write()?;
    let tx = db.transaction()?;
    let Claim::Send(plan) = claim(&state, &tx, &req.quote_id, &id, now_millis())? else {
        panic!("the confirmed grade must be claimed");
    };
    record(&tx, &event(&q, "s3", "selfGrade"), 4)?;
    let reply = json!({"score":0.2,"is_correct":false,"feedback":"Incomplete conclusion"});
    let item = finish(
        &plan.receipt,
        &tx,
        &req.quote_id,
        &id,
        Ok(reply.to_string()),
    )?;
    assert_eq!(item.code.as_deref(), Some("review_request_conflict"));
    assert_eq!(
        tx.query_row("SELECT grading_mode FROM attempt WHERE id=?", [id], |r| {
            r.get::<_, String>(0)
        })?,
        "self"
    );
    Ok(())
}
#[test]
fn grade_context_stays_in_authorized_material_and_section() -> AppResult<()> {
    use crate::learning::guide::tests::{fixture, seed};
    let mut db = fixture()?;
    let tx = db.transaction()?;
    let id = seed("test").insert(&tx, "c", 1)?;
    let mut q = question_get(&tx, &id)?;
    tx.execute_batch("
        INSERT INTO material (id,course_id,kind,title,file_path,sha256,parse_status,created_at,updated_at)
        VALUES ('other','c','pdf','Other','other','333','ready',1,1);
        INSERT INTO section VALUES('v','other',NULL,0,1,'D',1,1);
        INSERT INTO chunk(id,section_id,material_id,ord,text,page_start,page_end,token_count)
        VALUES ('ok','s','m',0,'CORRECT_CONTEXT',1,1,1),
               ('sibling','t','m',1,'OTHER_SECTION',1,1,1),
               ('other','v','other',0,'OTHER_MATERIAL',1,1,1),
               ('foreign','u','n',0,'OTHER_COURSE',1,1,1),
               ('wrong','s','n',1,'OTHER_COURSE',1,1,1);
        INSERT INTO knowledge_point_chunk(kp_id,chunk_id,relevance) SELECT 'k',id,1 FROM chunk;
    ")?;
    for _ in 0..2 {
        let ctx = grading::load_question_source_context(&tx, &q);
        assert!(
            ctx.contains("CORRECT_CONTEXT") && !ctx.contains("OTHER_"),
            "{ctx}"
        );
        q.kp_id = None;
        q.kp_ids.clear();
    }
    q.section_id = Some("u".into());
    assert!(grading::load_question_source_context(&tx, &q).is_empty());
    Ok(())
}

// Make the mutation in the mock POST handler, after the caller has claimed the
// item but before it can see the response. This needs no timing assumptions.
async fn change_while_grading(
    server: &wiremock::MockServer,
    state: &Arc<AppState>,
    change: fn(&Connection) -> AppResult<()>,
) {
    use wiremock::{Mock, Request, ResponseTemplate, matchers::method};
    let state = Arc::clone(state);
    Mock::given(method("POST"))
        .respond_with(move |_: &Request| {
            let db = state.db_write().unwrap();
            change(&db).unwrap();
            let grade = json!({"is_correct":true,"score":0.9,"feedback":"Good conclusion"});
            ResponseTemplate::new(200).set_body_json(json!({
                "choices": [{ "message": { "content": grade.to_string() } }],
                "usage": { "prompt_tokens": 10, "completion_tokens": 5 }
            }))
        })
        .expect(1)
        .mount(server)
        .await;
}

#[tokio::test]
async fn model_switch_retains_the_paid_reply_and_blocks_the_next_post() -> AppResult<()> {
    let (_dir, state, server, q) = subjective_grading_fixture().await;
    let first = answer(&state, &q, 1, true)?;
    let second = answer(&state, &q, 2, true)?;
    let req = prepare(&state, vec![first, second])?;
    change_while_grading(&server, &state, |db| {
        let mut cfg = settings::get_settings(db)?;
        cfg.roles.get_mut(&ModelRole::Main).unwrap().model = "mock-changed".into();
        settings::set_settings(db, &cfg)?;
        Ok(())
    })
    .await;
    let items = apply(&state, req.clone()).await?;
    assert_eq!(items[0].status, "done");
    assert_eq!(
        items[0].card.as_ref().unwrap().source.as_deref(),
        Some("ai")
    );
    assert_eq!(items[1].status, "skipped");
    assert_eq!(items[1].code.as_deref(), Some("review_quote_stale"));
    assert_eq!(apply(&state, req).await?, items);
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
    let db = state.db_read()?;
    assert_eq!(
        db.query_row("SELECT count(*) FROM llm_usage", [], |r| r.get::<_, i64>(0))?,
        1
    );
    Ok(())
}

#[tokio::test]
async fn changed_answer_refuses_a_late_grade_even_when_both_rows_match() -> AppResult<()> {
    let (_dir, state, server, q) = subjective_grading_fixture().await;
    let id = answer(&state, &q, 1, true)?;
    let req = prepare(&state, vec![id.clone()])?;
    change_while_grading(&server, &state, |db| {
        db.execute_batch(
            "UPDATE rs_card_session SET answer_json=json_quote('replacement');
             UPDATE attempt SET answer_json=json_quote('replacement');",
        )?;
        Ok(())
    })
    .await;
    let items = apply(&state, req).await?;
    assert_eq!(items[0].code.as_deref(), Some("review_request_conflict"));
    let db = state.db_read()?;
    assert_eq!(
        db.query_row("SELECT grading_mode FROM attempt WHERE id=?", [id], |r| {
            r.get::<_, String>(0)
        })?,
        "self"
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM llm_usage", [], |r| r.get::<_, i64>(0))?,
        1
    );
    Ok(())
}

#[tokio::test]
async fn startup_unknown_warns_on_the_same_answer_until_an_explicit_success() -> AppResult<()> {
    let (_dir, state, server, q) = subjective_grading_fixture().await;
    let id = answer(&state, &q, 1, false)?;
    let req = prepare(&state, vec![id.clone()])?;
    let current = || -> AppResult<serde_json::Value> {
        let cards = review_guide_state(
            &state,
            ReviewGuideStateReq {
                artifact_id: None,
                question_ids: Some(vec![q.clone()]),
            },
        )?;
        Ok(serde_json::to_value(&cards[0])?)
    };
    assert!(current()?.get("gradeUncertain").is_none());
    {
        let mut db = state.db_write()?;
        let tx = db.transaction()?;
        assert!(matches!(
            claim(&state, &tx, &req.quote_id, &id, now_millis())?,
            Claim::Send(_)
        ));
        tx.commit()?;
        assert_eq!(crate::recover_review_on_startup(&db)?, 1);
    }
    assert_eq!(current()?["gradeUncertain"], true);
    assert_eq!(
        apply(&state, req).await?[0].code.as_deref(),
        Some(UNCERTAIN)
    );
    let self_grade = review_attempt_event(&state, event(&q, "s1", "selfGrade"))?;
    assert_eq!(serde_json::to_value(self_grade)?["gradeUncertain"], true);
    let retry = prepare(&state, vec![id])?;
    assert_eq!(current()?["gradeUncertain"], true);
    assert!(server.received_requests().await.unwrap().is_empty());
    expect_grades(
        &server,
        json!({"is_correct":true,"score":0.9,"feedback":"Good conclusion"}),
        1,
    )
    .await;
    let result = apply(&state, retry).await?;
    assert_eq!(result[0].status, "done");
    assert!(
        serde_json::to_value(&result[0].card)?
            .get("gradeUncertain")
            .is_none()
    );
    assert!(current()?.get("gradeUncertain").is_none());
    assert_eq!(current()?["source"], "ai");
    Ok(())
}

#[tokio::test]
async fn interrupted_regrade_preserves_the_original_ai_score_with_a_warning() -> AppResult<()> {
    let (_dir, state, server, q) = subjective_grading_fixture().await;
    let id = answer(&state, &q, 1, true)?;
    let request = || prepare(&state, vec![id.clone()]);
    let current = || -> AppResult<serde_json::Value> {
        Ok(serde_json::to_value(
            &review_guide_state(
                &state,
                ReviewGuideStateReq {
                    artifact_id: None,
                    question_ids: Some(vec![q.clone()]),
                },
            )?[0],
        )?)
    };
    expect_grades(
        &server,
        json!({"is_correct":true,"score":0.9,"feedback":"Good conclusion"}),
        2,
    )
    .await;
    assert_eq!(apply(&state, request()?).await?[0].status, "done");
    let regrade = request()?;
    {
        let mut db = state.db_write()?;
        let tx = db.transaction()?;
        assert!(matches!(
            claim(&state, &tx, &regrade.quote_id, &id, now_millis())?,
            Claim::Send(_)
        ));
        tx.commit()?;
        assert_eq!(crate::recover_review_on_startup(&db)?, 1);
    }
    let before = current()?;
    assert_eq!(before["source"], "ai");
    assert_eq!(before["score"], 0.9);
    assert_eq!(before["gradeUncertain"], true);
    let result = apply(&state, request()?).await?;
    assert_eq!(result[0].status, "done");
    assert!(
        serde_json::to_value(&result[0].card)?
            .get("gradeUncertain")
            .is_none()
    );
    assert!(current()?.get("gradeUncertain").is_none());
    Ok(())
}
