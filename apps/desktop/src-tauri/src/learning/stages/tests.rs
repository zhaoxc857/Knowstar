use super::list;
use crate::error::AppResult;
use crate::learning::{
    guide::tests::fixture,
    review_api::{ReviewStagesReq, StageView},
};
use rusqlite::{Connection, params};

const DAY: i64 = 86_400_000;
const MON: i64 = 100 * DAY;
const FRI: i64 = MON + 4 * DAY;

fn setup() -> AppResult<Connection> {
    let db = fixture()?;
    db.execute_batch("
        INSERT INTO question(id,course_id,material_id,kind,stem,answer_key,created_at,updated_at)
        VALUES('a','c','m','short_answer','One','1',1,1),('copy','c','m','short_answer','One','1',1,1),
              ('b','c','m','proof','Two','2',1,1),('c','c','m','short_answer','Three','3',1,1),
              ('d','d','n','tf','One','1',1,1);
        INSERT INTO question_kp(question_id,kp_id) VALUES('a','k'),('copy','k'),('b','k'),('c','k'),('d','j');
        INSERT INTO study_plan(id,title,created_at,updated_at) VALUES('p','Plan',1,1);
        INSERT INTO plan_material VALUES('p','m',0);")?;
    Ok(db)
}

fn request() -> ReviewStagesReq {
    ReviewStagesReq {
        course_id: "c".into(),
        kp_ids: vec!["k".into()],
        material_id: None,
        plan_id: None,
    }
}
fn view(db: &Connection, now: i64) -> AppResult<StageView> {
    Ok(list(db, &request(), now)?.remove(0))
}

fn answer(db: &Connection, id: &str, q: &str, at: i64, events: &[&str]) -> AppResult<()> {
    let helped = events
        .iter()
        .take_while(|e| **e != "submit")
        .any(|e| matches!(*e, "reveal" | "hint"));
    db.execute(
        "INSERT INTO rs_card_session VALUES(?1,?2,NULL,NULL,?1,'{}',?3,?4,'graded',?3,?3)",
        params![id, q, at, helped],
    )?;
    for (i, event) in events.iter().enumerate() {
        db.execute("INSERT INTO rs_card_event(event_id,session_id,kind,payload_json,created_at) VALUES(?,?,?,'{}',?)",
            params![format!("{id}-{i}"),id,event,at])?;
    }
    db.execute("INSERT INTO attempt(id,question_id,answer_json,is_correct,score,grading_mode,created_at,updated_at)
        VALUES(?1,?2,'{}',1,1,'self',?3,?3)",params![id,q,at])?;
    Ok(())
}

const OK: &[&str] = &["submit", "selfGrade", "grade"];

#[test]
fn same_millisecond_order_separates_help_from_feedback() -> AppResult<()> {
    for (events, stage) in [
        (&["hint", "submit", "grade"][..], "assisted"),
        (&["reveal", "submit", "grade"], "assisted"),
        (
            &["read", "submit", "replay", "reveal", "grade"],
            "independent",
        ),
        (&["submit", "grade", "hint"], "independent"),
    ] {
        let db = setup()?;
        answer(&db, "first", "a", MON, events)?;
        let row = view(&db, MON)?;
        assert_eq!(row.stage, stage);
        assert_eq!(row.source.as_deref(), Some("self"));
        assert_eq!(
            row.due_at,
            (stage == "independent").then_some(MON + 3 * DAY)
        );
    }
    Ok(())
}

#[test]
fn submission_clock_regrade_variant_and_later_failure() -> AppResult<()> {
    let db = setup()?;
    answer(&db, "one", "a", MON, OK)?;
    assert_eq!(view(&db, MON)?.stage, "independent");
    db.execute(
        "UPDATE attempt SET updated_at=?1,grading_mode='rubric' WHERE id='one'",
        [FRI],
    )?;
    let friday = view(&db, FRI)?;
    assert_eq!(friday.stage, "independent");
    assert_eq!(friday.due_at, Some(MON + 3 * DAY));
    assert_eq!(friday.source.as_deref(), Some("ai"));
    answer(&db, "again", "a", FRI, OK)?;
    answer(&db, "restyled", "copy", FRI, OK)?;
    assert_eq!(view(&db, FRI)?.stage, "independent");
    answer(&db, "new", "c", FRI, OK)?;
    let retained = view(&db, FRI)?;
    assert_eq!(retained.stage, "retained");
    assert_eq!(retained.source.as_deref(), Some("self"));
    assert_eq!(retained.attempt_id.as_deref(), Some("new"));
    assert_eq!(retained.evidence_ids, ["one", "new"]);
    assert_eq!(retained.due_at, Some(FRI + 3 * DAY));
    answer(&db, "miss", "b", FRI, OK)?;
    db.execute_batch("UPDATE attempt SET grading_mode='rubric',is_correct=0 WHERE id='miss'")?;
    let miss = view(&db, FRI)?;
    assert!(miss.needs_practice);
    assert_eq!(miss.evidence_ids, retained.evidence_ids);
    db.execute_batch("UPDATE attempt SET deleted_at=2 WHERE id='new';UPDATE attempt SET is_correct=0 WHERE id='one'")?;
    assert_eq!(view(&db, FRI)?.stage, "assisted");
    db.execute_batch("UPDATE attempt SET is_correct=1 WHERE id='one'")?;
    assert_eq!(view(&db, FRI)?.stage, "independent");
    Ok(())
}

#[test]
fn transfer_is_not_retention_and_a_retry_is_not_new() -> AppResult<()> {
    let db = setup()?;
    answer(&db, "one", "a", MON, OK)?;
    db.execute_batch("UPDATE attempt SET score=0.79 WHERE id='one'")?;
    answer(&db, "retry", "a", MON + 1, OK)?;
    assert_eq!(view(&db, MON + 1)?.stage, "assisted");
    db.execute_batch("UPDATE attempt SET score=0.8 WHERE id='one'")?;
    answer(&db, "two", "b", MON + 3 * DAY - 1, OK)?;
    let transfer = view(&db, FRI)?;
    assert_eq!(transfer.stage, "transfer");
    assert_eq!(transfer.evidence_ids, ["one", "two"]);
    assert_eq!(transfer.due_at, Some(MON + 3 * DAY));
    answer(&db, "three", "c", MON + 3 * DAY, OK)?;
    assert_eq!(view(&db, FRI)?.stage, "retained");
    Ok(())
}

#[test]
fn unverified_history_and_tutor_hints_never_mint_an_independent_pass() -> AppResult<()> {
    let db = setup()?;
    db.execute_batch(
        "INSERT INTO attempt(id,question_id,answer_json,is_correct,score,created_at,updated_at)
                   VALUES('old','a','{}',1,1,10,10)",
    )?;
    assert_eq!(view(&db, MON)?.stage, "unseen");
    answer(&db, "same", "copy", MON, OK)?;
    assert_eq!(view(&db, MON)?.stage, "assisted");
    db.execute_batch(r#"INSERT INTO learning_evidence(id,kp_id,source_kind,score,hints_used,metadata_json,created_at)
        VALUES('h','k','scaffolding',0,1,'{"questionId":"b"}',99)"#)?;
    answer(&db, "new", "b", FRI, OK)?;
    assert_eq!(view(&db, FRI)?.stage, "assisted");
    db.execute_batch("UPDATE learning_evidence SET metadata_json='{}'")?;
    assert_eq!(view(&db, FRI)?.stage, "independent");
    Ok(())
}

#[test]
fn read_and_scope_do_not_mix_courses_or_deleted_materials() -> AppResult<()> {
    let db = setup()?;
    db.execute_batch("INSERT INTO rs_card_session VALUES('read','a',NULL,NULL,NULL,NULL,NULL,0,'started',5,5);
        INSERT INTO rs_card_event(event_id,session_id,kind,payload_json,created_at) VALUES('e','read','read','{}',5)")?;
    answer(&db, "foreign", "d", MON, &["submit", "grade"])?;
    db.execute_batch("UPDATE attempt SET grading_mode='objective' WHERE id='foreign'")?;
    assert_eq!(view(&db, FRI)?.stage, "read");
    let mut req = request();
    req.plan_id = Some("p".into());
    req.material_id = Some("m".into());
    req.kp_ids = vec!["l".into(), "k".into(), "l".into()];
    let rows = list(&db, &req, MON)?;
    assert_eq!(
        rows.iter().map(|r| r.stage.as_str()).collect::<Vec<_>>(),
        ["unseen", "read"]
    );
    req.kp_ids = vec!["j".into()];
    assert_eq!(
        list(&db, &req, MON).unwrap_err().code,
        "review_scope_invalid"
    );
    req.course_id = "d".into();
    req.material_id = None;
    assert_eq!(
        list(&db, &req, MON).unwrap_err().code,
        "review_scope_invalid"
    );
    req.plan_id = None;
    assert_eq!(
        list(&db, &req, MON)?[0].source.as_deref(),
        Some("objective")
    );
    db.execute("UPDATE material SET deleted_at=2 WHERE id='n'", [])?;
    assert_eq!(
        list(&db, &req, MON).unwrap_err().code,
        "review_scope_invalid"
    );
    req.kp_ids.clear();
    assert!(list(&db, &req, MON)?.is_empty());
    Ok(())
}

#[test]
fn assisted_session_is_kept_in_totals_without_promoting_independent_recommendations()
-> AppResult<()> {
    let db = setup()?;
    for q in ["a", "b", "c"] {
        answer(&db, q, q, MON, &["reveal", "submit", "grade"])?;
    }
    let graph = crate::learning::knowledge_graph_get(&db, "c")?;
    let k = graph.nodes.iter().find(|n| n.id == "k").unwrap();
    let json = serde_json::to_value(k)?;
    let metrics = crate::learning::mastery::compute_kp_mastery_for_ids(&db, &["k".into()], MON)?;
    assert_eq!(metrics["k"].attempt_count, 3);
    assert_eq!(metrics["k"].profile.first_try_correct, 0);
    assert_eq!(json["courseId"], "c");
    Ok(())
}

#[test]
fn tutor_help_blocks_identical_unopened_question_and_scope_is_read_only() -> AppResult<()> {
    let mut db = setup()?;
    let tx = db.transaction()?;
    tx.execute_batch(r#"INSERT INTO learning_evidence(id,kp_id,source_kind,score,hints_used,metadata_json,created_at)
        VALUES('h','k','scaffolding',0,1,'{"questionId":"a"}',99)"#)?;
    answer(&tx, "aliased", "copy", MON, OK)?;
    assert_eq!(view(&tx, MON)?.stage, "assisted");
    assert_eq!(
        tx.query_row("SELECT count(*) FROM learning_evidence", [], |row| row
            .get::<_, i64>(0))?,
        1
    );
    tx.rollback()?;
    assert_eq!(view(&db, MON)?.stage, "unseen");
    Ok(())
}

#[test]
fn a_helped_third_item_cannot_unlock_an_upgrade() -> AppResult<()> {
    let db = setup()?;
    db.execute_batch("UPDATE question SET difficulty='intermediate'")?;
    answer(&db, "one", "a", MON, OK)?;
    answer(&db, "two", "b", MON, OK)?;
    answer(&db, "three", "c", MON, &["hint", "submit", "grade"])?;
    let metrics = crate::learning::mastery::compute_kp_mastery_for_ids(&db, &["k".into()], MON)?;
    let k = &metrics["k"];
    assert_eq!(k.attempt_count, 3);
    assert_eq!(k.profile.first_try_correct, 2);
    assert_eq!(k.profile.distinct_questions, 2);
    let saved = serde_json::to_value(&k.profile)?;
    assert_eq!(
        serde_json::from_value::<crate::learning::mastery::LearningProfile>(saved)?,
        k.profile
    );
    assert!(crate::learning::adaptive::recommend(std::slice::from_ref(k)).is_none());
    Ok(())
}

#[test]
fn personal_history_legacy_answers_consume_only_authorized_first_tries() -> AppResult<()> {
    let db = setup()?;
    let scope = [("k".into(), [("a".into(), MON)].into())].into();
    let history = || super::for_history(&db, "c", &scope, FRI);
    db.execute(
        "INSERT INTO attempt(id,question_id,answer_json,is_correct,score,created_at,updated_at)
         VALUES('past','a','{}',1,0.9,?1,?3),('excluded','c','{}',1,0.9,?2,?3)",
        params![MON - 1, MON, FRI],
    )?;
    answer(&db, "current", "a", MON + 1, OK)?;
    assert_eq!(history()?["k"], (MON + 1, 1., "independent".into()));
    db.execute("UPDATE attempt SET created_at=? WHERE id='past'", [MON])?;
    assert_eq!(history()?["k"], (MON + 1, 1., "assisted".into()));
    db.execute("UPDATE attempt SET deleted_at=1 WHERE id='current'", [])?;
    assert!(history()?.is_empty());
    Ok(())
}

#[test]
fn personal_history_help_is_scoped_to_the_grant_and_submission_clock() -> AppResult<()> {
    let db = setup()?;
    let scope = [("k".into(), [("a".into(), MON)].into())].into();
    let history = || super::for_history(&db, "c", &scope, FRI);
    answer(&db, "current", "a", MON + 1, OK)?;
    db.execute("UPDATE attempt SET updated_at=?", [FRI])?;
    db.execute(
        "INSERT INTO learning_evidence(id,kp_id,source_kind,score,hints_used,created_at)
         VALUES('other','l','scaffolding',0,1,?1),('none','k','scaffolding',0,0,?1),
               ('old','k','scaffolding',0,1,?2),('help','k','scaffolding',0,1,?3)",
        params![MON, MON - 1, MON + 2],
    )?;
    assert_eq!(history()?["k"], (FRI, 1., "independent".into()));
    db.execute(
        "UPDATE learning_evidence SET created_at=? WHERE id='help'",
        [MON],
    )?;
    assert_eq!(history()?["k"], (FRI, 1., "assisted".into()));
    Ok(())
}

#[test]
fn personal_history_scopes_tutor_hints_to_the_authorized_question() -> AppResult<()> {
    let db = setup()?;
    // Both questions target k. Only page one (section s) is authorized.
    db.execute_batch(
        "UPDATE question SET section_id='s' WHERE id='a';
         UPDATE question SET section_id='t' WHERE id='b';",
    )?;
    let scope = [("k".into(), [("a".into(), MON)].into())].into();
    answer(&db, "current", "a", MON + 1, OK)?;
    db.execute("UPDATE attempt SET updated_at=?", [FRI])?;
    for (metadata, at, expected) in [
        (r#"{"questionId":"b"}"#, MON, "independent"),
        (r#"{"questionId":"a"}"#, MON - 1, "independent"),
        (r#"{"questionId":"a"}"#, MON + 2, "independent"),
        (r#"{"questionId":"a"}"#, MON, "assisted"),
        (r#"{"questionId":"a"}"#, MON + 1, "assisted"),
        (r#"{"questionId":1}"#, MON, "independent"),
        (r#"{"questionId":" "}"#, MON, "independent"),
        ("{}", MON, "assisted"),
    ] {
        db.execute(
            "INSERT OR REPLACE INTO learning_evidence
                (id,kp_id,source_kind,score,hints_used,created_at,metadata_json)
             VALUES ('help','k','scaffolding',0,1,?1,?2)",
            params![at, metadata],
        )?;
        let result = super::for_history(&db, "c", &scope, FRI)?;
        assert_eq!(
            result["k"],
            (FRI, 1., expected.into()),
            "{metadata} at {at}"
        );
    }
    Ok(())
}

#[test]
fn personal_history_different_kinds_prove_variants_without_fingerprints() -> AppResult<()> {
    let db = setup()?;
    let scope = [("k".into(), [("a".into(), MON), ("b".into(), MON)].into())].into();
    answer(&db, "first", "a", MON, OK)?;
    answer(&db, "next", "b", MON + 1, OK)?;
    assert_eq!(
        super::for_history(&db, "c", &scope, FRI)?["k"].2,
        "transfer"
    );
    let db = setup()?;
    answer(&db, "first", "a", MON, OK)?;
    answer(&db, "next", "b", FRI, OK)?;
    assert_eq!(
        super::for_history(&db, "c", &scope, FRI)?["k"].2,
        "retained"
    );
    Ok(())
}

#[test]
fn personal_history_same_kind_needs_two_distinct_verified_fingerprints() -> AppResult<()> {
    let db = setup()?;
    let scope = [("k".into(), [("a".into(), MON), ("c".into(), MON)].into())].into();
    let history = || super::for_history(&db, "c", &scope, FRI);
    answer(&db, "first", "a", MON, OK)?;
    answer(&db, "next", "c", FRI, OK)?;
    assert_eq!(history()?["k"].2, "independent");
    db.execute(
        "INSERT INTO rs_guide_card VALUES('a','one','a','one','selfTest')",
        [],
    )?;
    assert_eq!(history()?["k"].2, "independent");
    db.execute(
        "INSERT INTO rs_guide_card VALUES('a','two','c','two','selfTest')",
        [],
    )?;
    assert_eq!(history()?["k"].2, "retained");
    db.execute("DELETE FROM rs_guide_card WHERE card_key='one'", [])?;
    assert_eq!(history()?["k"].2, "independent");
    Ok(())
}

#[test]
fn personal_history_scores_only_current_authorized_pairs() -> AppResult<()> {
    use crate::learning::review_api::mastery_for_history;
    use std::collections::BTreeMap;

    let db = setup()?;
    answer(&db, "old", "a", MON - 1, OK)?;
    answer(&db, "first", "a", MON, OK)?;
    answer(&db, "second", "b", MON + 1, OK)?;
    answer(&db, "later", "c", FRI + 1, OK)?;
    db.execute(
        "UPDATE attempt SET score=9,max_score=10,updated_at=?1 WHERE id='first'",
        [FRI],
    )?;
    db.execute("UPDATE attempt SET score=0.83 WHERE id='second'", [])?;
    let mut pairs = BTreeMap::from([("a".to_owned(), MON)]);
    let scoped = |pairs: &BTreeMap<String, i64>| {
        mastery_for_history(&db, "c", &BTreeMap::from([("k".to_owned(), pairs.clone())]))
    };
    assert_eq!(scoped(&pairs)?["k"], (FRI, 0.9, "independent".into()));
    pairs.insert("b".to_owned(), MON);
    let current = scoped(&pairs)?;
    assert_eq!(current["k"].0, FRI);
    assert_eq!(current["k"].1, 0.83);
    assert_ne!(current["k"].2, "retained");
    pairs.insert("a".to_owned(), MON + 1);
    pairs.remove("b");
    assert!(scoped(&pairs)?.is_empty());
    let scope = BTreeMap::from([("k".to_owned(), BTreeMap::from([("a".to_owned(), MON)]))]);
    assert!(mastery_for_history(&db, "d", &scope)?.is_empty());
    db.execute("UPDATE material SET deleted_at=99 WHERE id='m'", [])?;
    assert!(mastery_for_history(&db, "c", &scope)?.is_empty());
    Ok(())
}

#[test]
fn personal_history_keeps_assistance_and_excludes_unverified_or_invalid_scores() -> AppResult<()> {
    use crate::learning::review_api::mastery_for_history;
    use std::collections::BTreeMap;
    let db = setup()?;
    answer(&db, "one", "a", MON, &["hint", "submit", "grade"])?;
    answer(&db, "unknown", "b", FRI, &["submit"])?;
    answer(&db, "bad", "c", FRI + 1, OK)?;
    db.execute("UPDATE attempt SET score=3,max_score=2 WHERE id='bad'", [])?;
    let scope = BTreeMap::from([(
        "k".to_owned(),
        BTreeMap::from([
            ("a".to_owned(), MON),
            ("b".to_owned(), MON),
            ("c".to_owned(), MON),
        ]),
    )]);
    let history = || mastery_for_history(&db, "c", &scope);
    assert_eq!(history()?["k"], (MON, 1., "assisted".into()));
    db.execute("UPDATE attempt SET deleted_at=1 WHERE id='one'", [])?;
    assert!(history()?.is_empty());
    Ok(())
}
