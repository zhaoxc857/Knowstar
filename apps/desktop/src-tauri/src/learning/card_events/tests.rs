use super::*;
use crate::learning::guide::{
    bind_questions,
    tests::{fixture, seed},
};

pub(crate) fn event(q: &str, session: &str, kind: &str) -> ReviewAttemptEventReq {
    ReviewAttemptEventReq {
        question_id: q.into(),
        artifact_id: None,
        card_key: None,
        session_id: session.into(),
        event_id: format!("{session}-{kind}"),
        kind: kind.into(),
        answer_json: (kind == "submit").then(|| r#"{"text":"42"}"#.into()),
        score: (kind == "selfGrade").then_some(1.),
    }
}
#[test]
fn cross_entry_same_tick_help_and_idempotent_self_grade() -> AppResult<()> {
    let mut db = fixture()?;
    let tx = db.transaction()?;
    let id = bind_questions(&tx, "a", "c", &[seed("one")])?
        .remove(0)
        .question_id;
    let req = ReviewGuideStateReq {
        artifact_id: Some("a".into()),
        question_ids: None,
    };
    let initial = cards(&tx, &req)?;
    assert_eq!(initial.len(), 1);
    assert!(initial[0].answer_key.is_none());
    let mut reveal = event(&id, "session", "reveal");
    reveal.artifact_id = Some("a".into());
    reveal.card_key = Some("one".into());
    assert_eq!(record(&tx, &reveal, 2)?.answer_key.as_deref(), Some("42"));
    let pending = record(&tx, &event(&id, "session", "submit"), 2)?;
    assert!(pending.assisted);
    assert_eq!(pending.status, "submitted");
    assert_eq!(
        tx.query_row("SELECT count(*) FROM attempt", [], |r| r.get::<_, i64>(0))?,
        0
    );
    tx.commit()?;
    assert_eq!(cards(&db, &req)?[0].attempt_id, pending.attempt_id);
    let tx = db.transaction()?;
    let grade = event(&id, "session", "selfGrade");
    let graded = record(&tx, &grade, 40)?;
    assert_eq!(graded.attempt_id, pending.attempt_id);
    assert_eq!(graded.source.as_deref(), Some("self"));
    assert_eq!(record(&tx, &grade, 51)?, graded);
    let mut bad = grade.clone();
    bad.score = Some(0.);
    assert_eq!(
        record(&tx, &bad, 52).unwrap_err().code,
        "review_request_conflict"
    );
    assert_eq!(
        tx.query_row(
            "SELECT count(*) FROM attempt WHERE created_at=2 AND updated_at=40",
            [],
            |r| r.get::<_, i64>(0)
        )?,
        1
    );
    assert!(!record(&tx, &event(&id, "second", "submit"), 55)?.assisted);
    assert!(!record(&tx, &event(&id, "second", "reveal"), 55)?.assisted);
    Ok(())
}
#[test]
fn competing_sessions_never_replace_answer_and_invalid_self_score_rejected() -> AppResult<()> {
    let mut db = fixture()?;
    let tx = db.transaction()?;
    let id = bind_questions(&tx, "a", "c", &[seed("one")])?
        .remove(0)
        .question_id;
    let first = record(&tx, &event(&id, "one", "hint"), 1);
    assert!(first.is_ok());
    assert!(first?.answer_key.is_none());
    assert!(record(&tx, &event(&id, "other", "submit"), 1).is_err());
    record(&tx, &event(&id, "one", "submit"), 1)?;
    let mut changed = event(&id, "one", "submit");
    changed.event_id = "duplicate".into();
    changed.answer_json = Some("42".into());
    assert!(record(&tx, &changed, 2).is_err());
    let mut out = event(&id, "one", "selfGrade");
    out.score = Some(1.1);
    assert!(record(&tx, &out, 3).is_err());
    assert_eq!(
        tx.query_row("SELECT count(*) FROM rs_card_event", [], |r| r
            .get::<_, i64>(0))?,
        2
    );
    Ok(())
}
#[test]
fn objective_reuses_local_comparison_and_reservation_stays_hidden() -> AppResult<()> {
    let mut db = fixture()?;
    let tx = db.transaction()?;
    let mut objective = seed("first");
    objective.kind = "tf".into();
    objective.answer_key = "true".into();
    let mut hidden = seed("hidden");
    hidden.purpose = "retest".into();
    let refs = bind_questions(&tx, "a", "c", &[objective, hidden])?;
    assert_eq!(
        cards(
            &tx,
            &ReviewGuideStateReq {
                artifact_id: Some("a".into()),
                question_ids: None
            }
        )?
        .len(),
        1
    );
    let mut submit = event(&refs[0].question_id, "one", "submit");
    submit.answer_json = Some(r#"{"selected":"对"}"#.into());
    let state = record(&tx, &submit, 1)?;
    assert_eq!(state.score, Some(1.));
    assert_eq!(state.source.as_deref(), Some("objective"));
    assert!(record(&tx, &event(&refs[1].question_id, "two", "read"), 1).is_err());
    assert!(crate::learning::card_events::check_legacy(&tx, &refs[0].question_id).is_err());
    Ok(())
}
#[test]
fn replay_with_fresh_event_id_also_reserves_the_payload() -> AppResult<()> {
    let mut db = fixture()?;
    let tx = db.transaction()?;
    let id = bind_questions(&tx, "a", "c", &[seed("one")])?
        .remove(0)
        .question_id;
    let mut submit = event(&id, "sid", "submit");
    let first = record(&tx, &submit, 1)?;
    submit.event_id = "retry".into();
    assert_eq!(record(&tx, &submit, 2)?, first);
    let mut other = event(&id, "sid", "hint");
    other.event_id = submit.event_id;
    assert_eq!(
        record(&tx, &other, 3).unwrap_err().code,
        "review_request_conflict"
    );
    assert_eq!(
        tx.query_row(
            "SELECT count(*) FROM rs_card_event WHERE kind='submit'",
            [],
            |r| r.get::<_, i64>(0)
        )?,
        1
    );
    Ok(())
}
