use super::*;
use crate::{
    db::now_millis,
    error::AppResult,
    learning::{
        card_events::{record, tests::event},
        grading::tests::{expect_grades, subjective_grading_fixture},
        guide::{bind_questions, catalog},
        practice::{question_delete, question_get, questions_list},
    },
    settings,
};
use rusqlite::params;
use serde_json::json;

fn request(state: &AppState, q: &str) -> AppResult<ReviewRetestQuoteReq> {
    let db = state.db_read()?;
    Ok(ReviewRetestQuoteReq {
        course_id: db.query_row("SELECT course_id FROM question WHERE id=?", [q], |r| {
            r.get(0)
        })?,
        kp_id: "kp_g".into(),
        material_id: Some("m_g".into()),
        plan_id: None,
        difficulty: Some("basic".into()),
        count: 3,
        existing_only: None,
    })
}
fn mixed(state: &AppState, req: &ReviewRetestQuoteReq) -> AppResult<()> {
    let mut db = state.db_write()?;
    let tx = db.transaction()?;
    for (id, stem) in [
        ("q2", "second"),
        ("old", "old"),
        ("twin", "old"),
        ("onlyhint", "hint"),
        ("revealed", "seen"),
        ("held", "held"),
        ("removed", "deleted"),
        ("other", "other"),
        ("wronglevel", "harder"),
        ("variant", "variant"),
    ] {
        tx.execute("INSERT INTO question(id,course_id,material_id,section_id,kind,difficulty,stem,options_json,answer_key,created_at,updated_at)
 VALUES(?1,?2,'m_g','sec_g','short_answer','basic',?3,'[]','key',1,1)",params![id,req.course_id,stem])?;
        tx.execute(
            "INSERT INTO question_kp(question_id,kp_id) VALUES(?,'kp_g')",
            [id],
        )?;
    }
    tx.execute_batch("
 INSERT INTO course(id,title,is_implicit,created_at,updated_at) VALUES ('other','B',0,1,1);
 UPDATE question SET course_id='other' WHERE id='other';
 UPDATE question SET difficulty='challenge' WHERE id='wronglevel';
 UPDATE question SET deleted_at=1 WHERE id='removed';
 INSERT INTO attempt(id,question_id,answer_json,is_correct,created_at,updated_at) VALUES('a','old','{}',0,1,1);
 INSERT INTO rs_retest(id,batch_id,course_id,kp_id,question_id,quote_id,status,updated_at)
 SELECT 'r','other',course_id,'kp_g','held','other','reserved',1 FROM question WHERE id='held';
 INSERT INTO mistake(id,course_id,kp_id,status,error_type,stem,created_at,updated_at)
 SELECT 'mistake',course_id,'kp_g','open','concept_unclear','err',1,1 FROM question WHERE id='held';
 INSERT INTO mistake_variant(mistake_id,question_id,created_at) VALUES ('mistake','variant',1),('mistake','held',2);")?;
    record(&tx, &event("onlyhint", "s1", "hint"), 1)?;
    record(&tx, &event("revealed", "s2", "reveal"), 2)?;
    tx.commit()?;
    Ok(())
}
fn receipt(q: RetestQuote) -> ReviewRetestApplyReq {
    ReviewRetestApplyReq {
        quote_id: q.quote_id,
    }
}
fn launch(b: &RetestBatch) -> ReviewRetestStartReq {
    ReviewRetestStartReq {
        batch_id: b.batch_id.clone(),
    }
}
fn generated() -> serde_json::Value {
    json!({"questions":[{"kind":"short_answer","stem":"new","options":[],"answerKey":"new answer","rubric":"point"}]})
}

#[tokio::test]
async fn excludes_exposed_questions_and_fills_only_the_deficit_once() -> AppResult<()> {
    let (_dir, state, server, q) = subjective_grading_fixture().await;
    let req = request(&state, &q)?;
    mixed(&state, &req)?;
    let estimate = quote(&state, req.clone())?;
    assert_eq!((estimate.available, estimate.missing), (2, 1));
    assert_eq!(estimate.usage.targets.len(), 1);
    let other = quote(&state, req.clone())?;
    assert!(server.received_requests().await.unwrap().is_empty());
    assert!(question_get(&*state.db_read()?, &q).is_ok());
    expect_grades(&server, generated(), 1).await;
    let apply_req = receipt(estimate);
    let (first, replay) = tokio::join!(
        apply(&state, apply_req.clone()),
        apply(&state, apply_req.clone())
    );
    let batch = first?;
    let replay = replay?;
    assert_eq!(replay.batch_id, batch.batch_id);
    assert_eq!(replay.ready, 2);
    assert_eq!(replay.code.as_deref(), Some(UNCERTAIN));
    assert_eq!((batch.ready, batch.missing), (3, 0));
    assert_eq!(batch, apply(&state, apply_req).await?);
    assert!(apply(&state, receipt(other)).await.is_err());
    check_single_top_up(&server).await;
    {
        let db = state.db_read()?;
        assert!(is_reserved(&db, &q)?);
        assert!(question_get(&db, &q).is_err());
        assert!(
            !questions_list(&db, Some(&req.course_id), None, None)?
                .iter()
                .any(|i| i.id == q || i.id == "held" || i.stem == "new")
        );
        assert_eq!(
            crate::learning::mistake_get(&db, "mistake")?.variant_question_ids,
            ["variant"]
        );
    }
    assert!(question_delete(&*state.db_write()?, &q).is_err());
    let a = start(&state, launch(&batch))?;
    assert_eq!(a.question_ids.len(), 3);
    assert!(a.question_ids.contains(&q));
    assert_eq!(a, start(&state, launch(&batch))?);
    assert!(question_get(&*state.db_read()?, &q).is_ok());
    {
        let mut db = state.db_write()?;
        let tx = db.transaction()?;
        record(&tx, &event(&q, "done", "submit"), now_millis())?;
        record(&tx, &event(&q, "done", "selfGrade"), now_millis())?;
        let status: String = tx.query_row(
            "SELECT status FROM rs_retest WHERE question_id=?",
            [&q],
            |r| r.get(0),
        )?;
        assert_eq!(status, "done");
        tx.commit()?;
    }
    // The unfinished group stays visible after one answer. A separate
    // legacy reservation with no receipt must neither surface nor hide it.
    assert_eq!(
        resume_ids(&state, &req)?,
        std::slice::from_ref(&batch.batch_id)
    );
    assert_eq!(start(&state, launch(&batch))?, a);
    assert_eq!(quote(&state, req)?.available, 0);
    Ok(())
}
#[tokio::test]
async fn only_existing_requotes_without_a_model_and_never_silently_tops_up() -> AppResult<()> {
    let (_dir, state, server, q) = subjective_grading_fixture().await;
    let mut req = request(&state, &q)?;
    mixed(&state, &req)?;
    let earlier = quote(&state, req.clone())?;
    {
        let db = state.db_write()?;
        let mut config = settings::get_settings(&db)?;
        config.roles.clear();
        settings::set_settings(&db, &config)?;
    }
    req.existing_only = Some(true);
    let local = quote(&state, req.clone())?;
    assert_eq!(local.usage, ReviewUsage::zero());
    assert_eq!((local.available, local.missing), (2, 1));
    let token = receipt(local);
    let batch = apply(&state, token.clone()).await?;
    assert_eq!((batch.ready, batch.missing), (2, 1));
    assert_eq!(batch, apply(&state, token).await?);
    assert!(apply(&state, receipt(earlier)).await.is_err());
    let empty = quote(&state, req.clone())?;
    assert_eq!((empty.available, empty.missing), (0, 3));
    assert!(apply(&state, receipt(empty)).await.is_err());
    let a = start(&state, launch(&batch))?;
    assert_eq!(a.question_ids.len(), 2);
    assert_eq!(a, start(&state, launch(&batch))?);
    req.count = 0;
    assert!(quote(&state, req).is_err());
    state
        .db_write()?
        .execute("UPDATE material SET deleted_at=2 WHERE id='m_g'", [])?;
    assert!(start(&state, launch(&batch)).is_err());
    assert!(server.received_requests().await.unwrap().is_empty());
    Ok(())
}

async fn check_single_top_up(server: &wiremock::MockServer) {
    let sent = server.received_requests().await.unwrap();
    let counts = sent
        .iter()
        .map(|r| {
            let msg = serde_json::from_slice::<serde_json::Value>(&r.body).unwrap();
            let input = serde_json::from_str::<serde_json::Value>(
                msg["messages"][1]["content"].as_str().unwrap(),
            )
            .unwrap();
            input["count"].as_u64().unwrap()
        })
        .collect::<Vec<_>>();
    assert_eq!(counts, [1]);
}

#[tokio::test]
async fn no_public_twin_may_reveal_the_reserved_question() -> AppResult<()> {
    let (_dir, state, server, q) = subjective_grading_fixture().await;
    let mut req = request(&state, &q)?;
    req.existing_only = Some(true);
    mixed(&state, &req)?;
    state.db_write()?.execute(
        "UPDATE question SET stem='second' WHERE id='wronglevel'",
        [],
    )?;
    let local = quote(&state, req)?;
    assert_eq!((local.available, local.missing), (1, 2));
    let batch = apply(&state, receipt(local)).await?;
    assert_eq!(start(&state, launch(&batch))?.question_ids, [q]);
    assert!(server.received_requests().await.unwrap().is_empty());
    Ok(())
}

#[tokio::test]
async fn reject_oversized_batches_without_creating_any_slots() -> AppResult<()> {
    let (_dir, state, server, q) = subjective_grading_fixture().await;
    let mut req = request(&state, &q)?;
    req.count = 21;
    assert!(quote(&state, req.clone()).is_err());
    req.existing_only = Some(true);
    assert!(quote(&state, req.clone()).is_err());
    assert_eq!(
        state
            .db_read()?
            .query_row("SELECT count(*) FROM rs_retest", [], |r| r.get::<_, i64>(0))?,
        0
    );
    req.count = 20;
    assert_eq!(quote(&state, req)?.missing, 19);
    assert!(server.received_requests().await.unwrap().is_empty());
    Ok(())
}

fn two_due(state: &Arc<AppState>, req: &ReviewRetestQuoteReq) -> AppResult<()> {
    {
        let mut db = state.db_write()?;
        let tx = db.transaction()?;
        let mut seed = catalog(&tx, &req.course_id)?.remove(0).seed;
        seed.stem = "prior success".into();
        let anchor = seed.insert(&tx, &req.course_id, 1)?;
        tx.execute("INSERT INTO artifact(id,course_id,skill_id,stage,output_type,title,content_md,out_lang,created_at,updated_at)
 VALUES('a',?,'test','study','guide','test','test','zh-CN',1,1)",[&req.course_id])?;
        seed.purpose = "retest".into();
        seed.stem = "pre1".into();
        let mut two = seed.clone();
        two.card_key = "second".into();
        two.stem = "pre2".into();
        bind_questions(&tx, "a", &req.course_id, &[seed, two])?;
        record(&tx, &event(&anchor, "s", "submit"), now_millis())?;
        record(&tx, &event(&anchor, "s", "selfGrade"), now_millis())?;
        tx.commit()?;
    }
    assert_eq!(quote(state, req.clone())?.available, 1);
    {
        let db = state.db_write()?;
        db.execute_batch("UPDATE rs_card_session SET submitted_at=1,created_at=1; UPDATE attempt SET created_at=1; UPDATE rs_card_event SET created_at=1;")?;
    }

    Ok(())
}

#[tokio::test]
async fn four_needed_one_unseen_two_due_sends_only_one_generation() -> AppResult<()> {
    let (_dir, state, server, q) = subjective_grading_fixture().await;
    let mut req = request(&state, &q)?;
    two_due(&state, &req)?;
    req.count = 4;
    let estimate = quote(&state, req)?;
    assert_eq!((estimate.available, estimate.missing), (3, 1));
    expect_grades(&server, generated(), 1).await;
    let token = receipt(estimate);
    let batch = apply(&state, token.clone()).await?;
    assert_eq!(batch, apply(&state, token).await?);
    assert_eq!((batch.ready, batch.missing), (4, 0));
    let group = start(&state, launch(&batch))?;
    assert_eq!(group.question_ids.len(), 4);
    assert_eq!(group, start(&state, launch(&batch))?);
    check_single_top_up(&server).await;
    Ok(())
}

#[tokio::test]
async fn early_reservations_need_an_independent_due_date_and_transfer_without_duplication()
-> AppResult<()> {
    let (_dir, state, server, q) = subjective_grading_fixture().await;
    let mut req = request(&state, &q)?;
    two_due(&state, &req)?;
    assert!(resume_ids(&state, &req)?.is_empty());
    let ready = quote(&state, req.clone())?;
    assert_eq!(ready.usage, ReviewUsage::zero());
    assert_eq!((ready.available, ready.missing), (3, 0));
    req.count = 4;
    assert_eq!(quote(&state, req.clone())?.missing, 1);
    let b = apply(&state, receipt(ready)).await?;
    assert_eq!(b.ready, 3);
    assert_eq!(
        state.db_read()?.query_row(
            "SELECT count(*) FROM rs_retest WHERE status='reserved'",
            [],
            |r| r.get::<_, i64>(0)
        )?,
        3
    );
    let started = start(&state, launch(&b))?;
    assert!(started.question_ids.contains(&q));
    assert!(server.received_requests().await.unwrap().is_empty());
    Ok(())
}

fn resume_ids(state: &Arc<AppState>, req: &ReviewRetestQuoteReq) -> AppResult<Vec<String>> {
    let stages = review_stages(
        state,
        ReviewStagesReq {
            course_id: req.course_id.clone(),
            kp_ids: vec![req.kp_id.clone()],
            material_id: req.material_id.clone(),
            plan_id: req.plan_id.clone(),
        },
    )?;
    Ok(stages.into_iter().next().unwrap().retest_batch_ids)
}

#[tokio::test]
async fn restored_retest_handles_require_a_live_scope_and_an_unfinished_claim() -> AppResult<()> {
    let (_dir, state, server, q) = subjective_grading_fixture().await;
    let mut req = request(&state, &q)?;
    {
        let db = state.db_write()?;
        db.execute_batch(
            "INSERT INTO study_plan(id,title,created_at,updated_at) VALUES('p','Plan',1,1);
             INSERT INTO plan_material VALUES('p','m_g',0);",
        )?;
    }
    req.plan_id = Some("p".into());
    req.count = 1;
    let token = receipt(quote(&state, req.clone())?);
    assert!(resume_ids(&state, &req)?.is_empty());
    let batch = apply(&state, token).await?;
    assert_eq!(
        resume_ids(&state, &req)?,
        std::slice::from_ref(&batch.batch_id)
    );
    let mut wrong = req.clone();
    wrong.material_id = Some("other-material".into());
    assert!(resume_ids(&state, &wrong).is_err());
    wrong = req.clone();
    wrong.plan_id = Some("other-plan".into());
    assert!(resume_ids(&state, &wrong).is_err());
    let mut course = req.clone();
    course.plan_id = None;
    course.material_id = None;
    assert_eq!(
        resume_ids(&state, &course)?,
        std::slice::from_ref(&batch.batch_id)
    );
    state
        .db_write()?
        .execute("UPDATE study_plan SET deleted_at=1 WHERE id='p'", [])?;
    assert!(resume_ids(&state, &course)?.is_empty());
    state
        .db_write()?
        .execute("UPDATE study_plan SET deleted_at=NULL WHERE id='p'", [])?;
    assert_eq!(
        start(&state, launch(&batch))?.question_ids,
        std::slice::from_ref(&q)
    );
    assert_eq!(
        resume_ids(&state, &req)?,
        std::slice::from_ref(&batch.batch_id)
    );
    {
        let mut db = state.db_write()?;
        let tx = db.transaction()?;
        record(&tx, &event(&q, "resume", "submit"), now_millis())?;
        record(&tx, &event(&q, "resume", "selfGrade"), now_millis())?;
        tx.commit()?;
    }
    assert!(resume_ids(&state, &req)?.is_empty());
    assert!(server.received_requests().await.unwrap().is_empty());
    Ok(())
}

#[tokio::test]
async fn transfer_a_claimed_group_together_with_its_question_and_material() -> AppResult<()> {
    let (_dir, state, server, q) = subjective_grading_fixture().await;
    let mut req = request(&state, &q)?;
    req.count = 1;
    let quote = quote(&state, req.clone())?;
    assert_eq!(quote.usage, ReviewUsage::zero());
    let token = receipt(quote);
    let batch = apply(&state, token.clone()).await?;
    {
        let mut db = state.db_write()?;
        db.execute("INSERT INTO course(id,title,is_implicit,created_at,updated_at) VALUES('dest','B',0,1,1)",[])?;
        crate::materials::material_move_to_course(&mut db, "m_g", "dest")?;
        assert!(is_reserved(&db, &q)?);
    }
    assert_eq!(apply(&state, token).await?, batch);
    assert!(resume_ids(&state, &req).is_err());
    req.course_id = "dest".into();
    assert_eq!(
        resume_ids(&state, &req)?,
        std::slice::from_ref(&batch.batch_id)
    );
    assert_eq!(start(&state, launch(&batch))?.question_ids, [q]);
    assert!(server.received_requests().await.unwrap().is_empty());
    Ok(())
}

#[tokio::test]
async fn recovery_and_expiry_never_send_a_second_request() -> AppResult<()> {
    let (_dir, state, server, q) = subjective_grading_fixture().await;
    let req = request(&state, &q)?;
    let token = receipt(quote(&state, req.clone())?);
    state.db_write()?.execute(
        "UPDATE rs_retest SET status='failed' WHERE quote_id=?",
        [&token.quote_id],
    )?;
    assert_eq!(
        apply(&state, token).await?.code.as_deref(),
        Some("review_usage_uncertain")
    );
    let expired = receipt(quote(&state, req.clone())?);
    state.db_write()?.execute(
        "UPDATE rs_retest SET request_json=json_set(request_json,'$.expiresAt',1)
         WHERE quote_id=?",
        [&expired.quote_id],
    )?;
    assert_eq!(
        apply(&state, expired).await.unwrap_err().code,
        "review_quote_stale"
    );
    let changed = receipt(quote(&state, req)?);
    state
        .db_write()?
        .execute("UPDATE question SET stem='changed' WHERE id=?", [q])?;
    assert_eq!(
        apply(&state, changed).await.unwrap_err().code,
        "review_quote_stale"
    );
    assert!(server.received_requests().await.unwrap().is_empty());
    Ok(())
}

#[tokio::test]
async fn incomplete_model_output_preserves_valid_questions_and_never_publishes_duplicates()
-> AppResult<()> {
    let (_dir, state, server, q) = subjective_grading_fixture().await;
    let mut req = request(&state, &q)?;
    req.count = 5;
    let token = receipt(quote(&state, req)?);
    let one = generated()["questions"][0].clone();
    expect_grades(
        &server,
        json!({"questions":[one,one,
        {"kind":"mcq","stem":"bad","answerKey":"Z","options":["a","b"]},
        {"kind":"short_answer","stem":"bad","answerKey":"bad"}]}),
        1,
    )
    .await;
    let batch = apply(&state, token.clone()).await?;
    assert_eq!((batch.ready, batch.missing), (2, 3));
    assert_eq!(batch.code.as_deref(), Some("review_incomplete"));
    assert_eq!(batch, apply(&state, token).await?);
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
    assert_eq!(start(&state, launch(&batch))?.question_ids.len(), 2);
    Ok(())
}
#[test]
fn retest_wire_contract() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../src/lib/review-fixtures/retest.json"
    ))
    .unwrap();
    macro_rules! round_trip {
        ($name:literal,$ty:ty) => {{
            let item: $ty = serde_json::from_value(fixture[$name].clone()).unwrap();
            assert_eq!(serde_json::to_value(item).unwrap(), fixture[$name]);
        }};
    }
    round_trip!("request", ReviewRetestQuoteReq);
    round_trip!("quote", RetestQuote);
    round_trip!("batch", RetestBatch);
    round_trip!("start", RetestStart);
}
