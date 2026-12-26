use super::*;
use crate::db::open_memory;
use crate::learning::mastery::{LearningProfile, compute_kp_mastery_for_ids};
use crate::materials::course_create;
use rusqlite::params;

fn estimate(events: &[Event]) -> Option<Observation> {
    estimate_at(events, events.last()?.at)
}

fn trial(method: Method, correct: bool) -> Vec<Event> {
    (0..4)
        .flat_map(|i| {
            let at = i * 5 * DAY;
            [
                Event {
                    at,
                    method: Some(method),
                    question: None,
                    session: Some(i),
                    result: None,
                },
                Event {
                    at: at + DAY,
                    method: Some(Method::Practice),
                    question: Some(i),
                    session: None,
                    result: Some((Level::Basic, correct)),
                },
            ]
        })
        .collect()
}

#[test]
fn deliberate_abstention_for_sparse_ambiguous_assisted_or_reused_outcomes() {
    let mut timeline = trial(Method::Teachback, true);
    assert!(estimate(&timeline[..6]).is_none());
    let best = estimate(&timeline).unwrap();
    assert_eq!(
        (best.method, best.correct, best.total),
        (Method::Teachback, 4, 4)
    );
    timeline[7].result = Some((Level::Challenge, true));
    assert!(
        estimate(&timeline).is_none(),
        "do not pool difficulty levels"
    );
    timeline[7].result = Some((Level::Basic, false));
    assert!(
        estimate(&timeline).is_none(),
        "do not promote a noisy 3/4 result"
    );

    let mut repeated = trial(Method::Hints, true);
    repeated[6].session = repeated[0].session;
    assert!(estimate(&repeated).is_none());
    let mut same_item = trial(Method::Hints, true);
    same_item[6].question = same_item[7].question;
    assert!(estimate(&same_item).is_none());
    let mut late = trial(Method::Transfer, true);
    late[7].at = late[6].at + FOLLOW_UP + 1;
    assert!(estimate(&late).is_none());
    let mut instant = trial(Method::Transfer, true);
    instant[7].at = instant[6].at + QUIET - 1;
    assert!(estimate(&instant).is_none());
    let mut mixed = trial(Method::Review, true);
    mixed.insert(
        1,
        Event {
            at: 10,
            method: Some(Method::Hints),
            question: None,
            session: None,
            result: None,
        },
    );
    assert!(estimate(&mixed).is_none());
    let mut tied = trial(Method::Review, true);
    tied.insert(
        2,
        Event {
            at: DAY,
            method: Some(Method::Hints),
            question: None,
            session: None,
            result: None,
        },
    );
    assert!(estimate(&tied).is_none());

    let unsuccessful = estimate(&trial(Method::Guided, false)).unwrap();
    assert!(
        unsuccessful
            .advice(false)
            .unwrap()
            .contains("different approach")
    );
    assert!(unsuccessful.advice(true).unwrap().contains("换种方法"));
}

const NOW: i64 = 300 * DAY;

// Insert newest first. Consecutive outcome days refer to distinct questions and
// every intervention is a day before its outcome. The older period is strong
// enough that the 90-day aggregate alone would miss even a sustained reversal.
fn history(old_correct: bool, recent: &[(i64, &str, bool)]) -> Connection {
    let conn = open_memory().unwrap();
    let course = course_create(&conn, "Changing methods", None).unwrap();
    conn.execute(
        "INSERT INTO knowledge_point(id,course_id,title,created_at,updated_at)
         VALUES ('topic',?1,'Topic',1,1)",
        [&course.id],
    )
    .unwrap();
    let older = (0..16).map(|i| (20 + 3 * i, "teachback", old_correct));
    for (days, source, correct) in recent.iter().copied().chain(older) {
        let at = NOW - days * DAY;
        let id = format!("q{days}");
        conn.execute(
            "INSERT INTO learning_evidence(id,kp_id,source_kind,score,created_at)
             VALUES (?1,'topic',?2,0.5,?3)",
            params![id, source, at - DAY],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO question(id,course_id,kind,difficulty,stem,created_at,updated_at)
             VALUES (?1,?2,'tf','basic',?1,1,1)",
            params![id, course.id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO question_kp(question_id,kp_id) VALUES (?1,'topic')",
            [&id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO attempt(id,question_id,answer_json,is_correct,score,created_at,updated_at)
             VALUES (?1,?1,'answer',?2,?2,?3,?3)",
            params![id, i64::from(correct), at],
        )
        .unwrap();
    }
    conn
}

fn observed_at(conn: &Connection, now: i64) -> Option<Observation> {
    compute_kp_mastery_for_ids(conn, &["topic".into()], now)
        .unwrap()
        .remove("topic")
        .unwrap()
        .profile
        .strategy
}

#[test]
fn graph_practice_insight_tracks_distinct_items_and_supported_follow_ups_only() {
    use crate::learning::mastery::knowledge_graph_get;
    use serde_json::json;

    let conn = history(true, &[0, 2, 4, 6].map(|days| (days, "teachback", false)));
    let now = crate::db::now_millis() - 1_000;
    for table in ["attempt", "learning_evidence"] {
        conn.execute(
            &format!("UPDATE {table} SET created_at = created_at + ?1"),
            [now - NOW],
        )
        .unwrap();
    }
    let course_id: String = conn
        .query_row("SELECT course_id FROM knowledge_point", [], |r| r.get(0))
        .unwrap();
    conn.execute(
        "INSERT INTO knowledge_point(id,course_id,title,created_at,updated_at)
         VALUES ('new',?1,'Untested',1,1)",
        [&course_id],
    )
    .unwrap();
    let insight = |id: &str| {
        let graph = knowledge_graph_get(&conn, &course_id).unwrap();
        let node = graph.nodes.iter().find(|n| n.id == id).unwrap();
        json!(node)["practiceInsight"].clone()
    };
    assert_eq!(
        insight("new"),
        json!({
            "priority": 5, "guidance": {"action": "diagnose"},
            "distinctQuestions": 0, "firstTryCorrect": 0, "latestCorrect": 0,
            "strategy": null, "recommendation": null
        })
    );
    assert_eq!(
        insight("topic"),
        json!({
            "priority": 0, "guidance": {"action":"contrast","missed":3,"sampled":3},
            "distinctQuestions": 20, "firstTryCorrect": 16, "latestCorrect": 16,
            "strategy": {"method":"teachback","level":"basic","correct":0,"total":4,"windowDays":14},
            "recommendation": {"goal":"repair","difficulty":"basic","count":3}
        })
    );
    conn.execute("UPDATE attempt SET deleted_at=?1 WHERE id <> 'q0'", [now])
        .unwrap();
    conn.execute(
        "INSERT INTO attempt(id,question_id,answer_json,is_correct,score,created_at,updated_at)
         VALUES ('retry','q0','private answer',1,1,?1,?1)",
        [now + 1],
    )
    .unwrap();
    let retry = insight("topic");
    assert_eq!(retry["distinctQuestions"], 1);
    assert_eq!(retry["firstTryCorrect"], 0);
    assert_eq!(retry["latestCorrect"], 1);
    assert!(retry["strategy"].is_null());
    assert!(retry["recommendation"].is_null());
}

#[test]
fn fresh_evidence_expires_per_method_and_difficulty_even_without_new_writes() {
    let conn = history(true, &[(0, "teachback", true), (6, "teachback", true)]);
    assert!(observed_at(&conn, NOW).is_some());
    assert!(
        observed_at(&conn, NOW + 9 * DAY).is_none(),
        "one remaining recent item"
    );
    assert!(
        observed_at(&conn, NOW + 20 * DAY).is_none(),
        "all outcomes stale"
    );
    conn.execute(
        "UPDATE question SET difficulty='challenge' WHERE id='q6'",
        [],
    )
    .unwrap();
    assert!(
        observed_at(&conn, NOW).is_none(),
        "other difficulty cannot refresh the estimate"
    );
    let other = history(true, &[(0, "teachback", true), (6, "transfer", true)]);
    assert!(
        observed_at(&other, NOW).is_none(),
        "other method cannot refresh the estimate"
    );
}

#[test]
fn pause_after_two_reversals_but_not_one_and_rebuild_on_appeal_or_deletion() {
    let conn = history(
        true,
        &[
            (0, "teachback", false),
            (2, "teachback", false),
            (4, "teachback", true),
            (6, "teachback", true),
            (8, "teachback", true),
        ],
    );
    let one_miss = observed_at(&conn, NOW - 2 * DAY).unwrap();
    assert!(one_miss.correct * 2 > one_miss.total);
    assert!(
        observed_at(&conn, NOW).is_none(),
        "two misses conflict with the old recommendation"
    );
    conn.execute(
        "UPDATE attempt SET appealed=1, is_correct=1, score=1 WHERE id='q2'",
        [],
    )
    .unwrap();
    assert!(observed_at(&conn, NOW).is_some());
    conn.execute("UPDATE attempt SET is_correct=0, score=0 WHERE id='q2'", [])
        .unwrap();
    assert!(observed_at(&conn, NOW).is_none());
    conn.execute("UPDATE attempt SET deleted_at=?1 WHERE id='q0'", [NOW])
        .unwrap();
    assert!(observed_at(&conn, NOW).is_some());
}

#[test]
fn sustained_change_in_either_direction_uses_the_recent_denominator() {
    for now_correct in [true, false] {
        let recent = [0, 2, 4, 6].map(|days| (days, "teachback", now_correct));
        let conn = history(!now_correct, &recent);
        let current = observed_at(&conn, NOW).unwrap();
        assert_eq!(current.method, Method::Teachback);
        assert_eq!(current.total, recent.len());
        assert_eq!(current.correct, if now_correct { recent.len() } else { 0 });
        assert!(current.advice(true).unwrap().contains("近14天"));
        assert!(current.advice(false).unwrap().contains("last 14 days"));
    }
}

#[test]
fn supported_alternative_replaces_a_method_with_recent_reversals() {
    let conn = history(
        true,
        &[
            (0, "teachback", false),
            (2, "transfer", true),
            (4, "teachback", false),
            (6, "transfer", true),
            (8, "transfer", true),
            (10, "transfer", true),
            (12, "teachback", true),
        ],
    );
    let replacement = observed_at(&conn, NOW).unwrap();
    assert_eq!(
        (replacement.method, replacement.correct, replacement.total),
        (Method::Transfer, 4, 4)
    );
}

fn setup() -> (Connection, String) {
    let conn = open_memory().unwrap();
    let course = course_create(&conn, "Transfer", None).unwrap();
    conn.execute(
        "INSERT INTO knowledge_point(id,course_id,title,created_at,updated_at)
         VALUES ('topic',?1,'Topic',1,1), ('secondary',?1,'Secondary',2,2)",
        [&course.id],
    )
    .unwrap();
    for i in 0..4 {
        let at = NOW - i * 5 * DAY;
        let qid = format!("item-{i}");
        conn.execute(
            "INSERT INTO question(id,course_id,kind,difficulty,stem,created_at,updated_at)
             VALUES (?1,?2,'tf','intermediate',?1,1,1)",
            params![qid, course.id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO question_kp(question_id,kp_id,weight)
             VALUES (?1,'topic',1), (?1,'secondary',0.5)",
            [&qid],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO attempt(id,question_id,answer_json,is_correct,score,created_at,updated_at)
             VALUES (?1,?1,'private answer',1,1,?2,?2)",
            params![qid, at],
        )
        .unwrap();
    }
    (conn, course.id)
}

fn profile(conn: &Connection) -> LearningProfile {
    let mut metrics =
        compute_kp_mastery_for_ids(conn, &["topic".into(), "secondary".into()], NOW).unwrap();
    assert!(metrics["secondary"].profile.strategy_advice(true).is_none());
    metrics.remove("topic").unwrap().profile
}

fn tutor_fixture() -> Connection {
    let (conn, _) = setup();
    for i in 0..4 {
        let session = format!("s{i}");
        conn.execute(
            "INSERT INTO tutor_session(id,title,scope_type,scope_id,kp_id,created_at,updated_at)
             VALUES (?1,'Tutor','kp','topic','topic','1','1')",
            [&session],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO learning_evidence(id,kp_id,source_kind,score,hints_used,metadata_json,created_at)
             VALUES (?1,'topic','scaffolding',0,1,json_object('sessionId',?1),?2)",
            params![session,NOW-(i*5+1)*DAY],
        ).unwrap();
    }
    conn
}

#[test]
fn tutor_context_recovers_session_only_question_but_prefers_original_event_binding() {
    let conn = tutor_fixture();
    let read = || {
        compute_kp_mastery_for_ids(&conn, &["topic".into()], NOW)
            .unwrap()
            .remove("topic")
            .unwrap()
    };
    let initial = read();
    assert!(initial.profile.strategy.is_some());
    conn.execute(
        "UPDATE tutor_session SET state_json=json_object('questionId','item-0') WHERE id='s0'",
        [],
    )
    .unwrap();
    let assisted = read();
    assert_eq!(
        assisted.mastery_pct, initial.mastery_pct,
        "context must not change mastery inputs"
    );
    assert!(
        assisted.profile.strategy.is_none(),
        "guided item cannot verify itself"
    );
    // The live session moved on to item-0. The event actually concerns an
    // older question after its original first attempt, which stays valid.
    conn.execute("UPDATE learning_evidence SET metadata_json=json_object('sessionId','s0','questionId','item-3') WHERE id='s0'", []).unwrap();
    assert_eq!(read().profile.strategy, initial.profile.strategy);
    conn.execute(
        "UPDATE learning_evidence SET metadata_json=json_object('sessionId','s0') WHERE id='s0'",
        [],
    )
    .unwrap();
    conn.execute(
        "UPDATE tutor_session SET state_json=json_object('questionId','removed') WHERE id='s0'",
        [],
    )
    .unwrap();
    assert!(read().profile.strategy.is_none(), "dangling session target");
    for malformed in ["not-json", "[]", "null"] {
        conn.execute(
            "UPDATE tutor_session SET state_json=?1 WHERE id='s0'",
            [malformed],
        )
        .unwrap();
        conn.execute(
            "UPDATE learning_evidence SET metadata_json=json_object('sessionId','s0') WHERE id='s0'",
            [],
        )
        .unwrap();
        assert!(read().profile.strategy.is_none(), "invalid session state");
        conn.execute(
            "UPDATE learning_evidence SET metadata_json=json_object('sessionId','s0','questionId','item-3') WHERE id='s0'",
            [],
        )
        .unwrap();
        assert_eq!(read().profile.strategy, initial.profile.strategy);
    }
}

#[test]
fn tutor_context_checks_unhinted_methods_and_nullable_mistake_links() {
    let conn = tutor_fixture();
    for source in ["scaffolding", "teachback", "transfer"] {
        conn.execute(
            "UPDATE learning_evidence SET source_kind=?1,hints_used=0",
            [source],
        )
        .unwrap();
        conn.execute("UPDATE tutor_session SET state_json='{}' WHERE id='s0'", [])
            .unwrap();
        assert!(profile(&conn).strategy.is_some());
        conn.execute(
            "UPDATE tutor_session SET state_json=json_object('questionId','item-0') WHERE id='s0'",
            [],
        )
        .unwrap();
        assert!(
            profile(&conn).strategy.is_none(),
            "same item in {source} session"
        );
    }
    conn.execute(
        "INSERT INTO mistake(id,course_id,question_id,created_at,updated_at)
         SELECT 'm',course_id,'item-3',1,1 FROM knowledge_point WHERE id='topic'",
        [],
    )
    .unwrap();
    conn.execute("UPDATE tutor_session SET scope_type='mistake',scope_id='m',mistake_id='m',state_json='{}' WHERE id='s0'", []).unwrap();
    assert!(
        profile(&conn).strategy.is_some(),
        "topic linked through question"
    );
    conn.execute("UPDATE mistake SET kp_id='topic'", [])
        .unwrap();
    conn.execute(
        "UPDATE tutor_session SET scope_id='wrong' WHERE id='s0'",
        [],
    )
    .unwrap();
    assert!(
        profile(&conn).strategy.is_none(),
        "mismatched mistake scope"
    );
}

#[test]
fn malformed_context_cannot_establish_or_reopen_a_prerequisite_pattern() {
    let (conn, _) = setup();
    conn.execute(
        "UPDATE attempt SET is_correct=0,score=0 WHERE id='item-3'",
        [],
    )
    .unwrap();
    assert!(profile(&conn).prerequisite_recovered);
    for (i, bad) in ["broken json", "[]", "null"].into_iter().enumerate() {
        conn.execute(
            "INSERT INTO learning_evidence(id,kp_id,source_kind,score,hints_used,metadata_json,created_at)
             VALUES (?1,'topic','scaffolding',0,1,?2,?3)", params![i.to_string(),bad,NOW],
        ).unwrap();
    }
    let after = profile(&conn);
    assert_eq!(
        (after.guided_sessions, after.with_hints),
        (3, 3),
        "keep the original history"
    );
    assert!(after.prerequisite_recovered);
    assert!(!after.frequent_hints());
}

#[test]
fn earlier_explicit_help_cannot_become_a_fresh_question_when_the_timeline_is_trimmed() {
    let conn = tutor_fixture();
    assert_eq!(profile(&conn).strategy.unwrap().total, 4);
    conn.execute(
        "INSERT INTO learning_evidence(id,kp_id,source_kind,score,hints_used,metadata_json,created_at)
         VALUES ('prior','topic','scaffolding',0,1,json_object('questionId','item-0'),?1)",
        [NOW-OBSERVATION-1],
    ).unwrap();
    assert!(profile(&conn).strategy.is_none());
    conn.execute("DELETE FROM learning_evidence WHERE id='prior'", [])
        .unwrap();
    // An out-of-order import should retain the newest outcomes, not the last
    // rows inserted. Older events must not consume the entire bounded buffer.
    for i in 0..(MAX_EVENTS + 10) {
        conn.execute(
            "INSERT INTO learning_evidence(id,kp_id,source_kind,score,created_at)
             VALUES (?1,'topic','teachback',1,?2)",
            params![i.to_string(), NOW - 60 * DAY - i as i64],
        )
        .unwrap();
    }
    assert_eq!(profile(&conn).strategy.unwrap().total, 4);
}

#[test]
fn fresh_practice_needs_new_items_and_cannot_turn_old_retries_into_firsts() {
    let (conn, course) = setup();
    // These four new questions can yield only three follow-ups.
    assert!(profile(&conn).strategy.is_none());
    conn.execute(
        "INSERT INTO question(id,course_id,kind,difficulty,stem,created_at,updated_at)
         VALUES ('prior',?1,'tf','intermediate','first',1,1)",
        [&course],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO question_kp(question_id,kp_id) VALUES ('prior','topic')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO attempt(id,question_id,answer_json,is_correct,score,created_at,updated_at)
         VALUES ('prior','prior','answer',0,0,?1,?1)",
        [NOW - 20 * DAY],
    )
    .unwrap();
    let first = profile(&conn).strategy.unwrap();
    assert_eq!(
        (first.method, first.correct, first.total),
        (Method::Practice, 4, 4)
    );
    conn.execute("UPDATE attempt SET deleted_at=?1 WHERE id='item-0'", [NOW])
        .unwrap();
    assert!(profile(&conn).strategy.is_none());
    conn.execute("UPDATE attempt SET deleted_at=NULL WHERE id='item-0'", [])
        .unwrap();
    conn.execute(
        "INSERT INTO attempt(id,question_id,answer_json,is_correct,score,created_at,updated_at)
         VALUES ('older','item-0','older',0,0,?1,?1)",
        [NOW - OBSERVATION - 1],
    )
    .unwrap();
    assert!(profile(&conn).strategy.is_none());
}

#[test]
fn tutor_strategy_is_rebuilt_from_active_records_and_the_current_first_verdict() {
    let (conn, course) = setup();
    for i in 0..4 {
        let session = format!("s-{i}");
        let metadata = serde_json::json!({"sessionId":session, "notes":"private notes"});
        conn.execute(
            "INSERT INTO tutor_session(id,title,scope_type,scope_id,created_at,updated_at)
             VALUES (?1,'Tutor','course',?2,'1','1')",
            params![session, course],
        )
        .unwrap();
        for topic in ["topic", "secondary"] {
            conn.execute(
                "INSERT INTO learning_evidence(id,kp_id,source_kind,score,hints_used,metadata_json,created_at)
                 VALUES (?1,?2,'scaffolding',0,2,?3,?4)",
                params![format!("{topic}-{i}"),topic,metadata.to_string(),NOW-(i*5+1)*DAY],
            ).unwrap();
        }
    }
    let learned = profile(&conn);
    assert!(learned.summary(true).contains("分步提示"));
    assert!(learned.strategy_advice(false).unwrap().contains("4/4"));
    let mut saved = serde_json::to_value(&learned).unwrap();
    assert!(!saved.to_string().contains("private"));
    assert_eq!(
        serde_json::from_value::<LearningProfile>(saved.clone()).unwrap(),
        learned
    );
    saved.as_object_mut().unwrap().remove("strategy");
    assert!(
        serde_json::from_value::<LearningProfile>(saved)
            .unwrap()
            .strategy_advice(true)
            .is_none()
    );

    // An appeal changes only the existing first verdict. Ten later correct
    // answers to the same question cannot override it.
    conn.execute(
        "UPDATE attempt SET appealed=1, is_correct=0, score=0 WHERE id='item-1'",
        [],
    )
    .unwrap();
    for i in 1..=10 {
        conn.execute(
            "INSERT INTO attempt(id,question_id,answer_json,is_correct,score,created_at,updated_at)
             VALUES (?1,'item-1','retry',1,1,?2,?2)",
            params![format!("retry-{i}"), NOW - 5 * DAY + i],
        )
        .unwrap();
    }
    assert!(profile(&conn).strategy.is_none());
    conn.execute(
        "UPDATE attempt SET is_correct=1, score=1 WHERE id='item-1'",
        [],
    )
    .unwrap();
    assert_eq!(profile(&conn).strategy, learned.strategy);

    let another = course_create(&conn, "Other", None).unwrap();
    conn.execute(
        "UPDATE question SET course_id=?1 WHERE id='item-2'",
        [&another.id],
    )
    .unwrap();
    assert!(profile(&conn).strategy.is_none());
    conn.execute(
        "UPDATE question SET course_id=?1 WHERE id='item-2'",
        [&course],
    )
    .unwrap();
    conn.execute(
        "UPDATE tutor_session SET scope_id=?1 WHERE id='s-2'",
        [&another.id],
    )
    .unwrap();
    assert!(profile(&conn).strategy.is_none());
    conn.execute(
        "UPDATE tutor_session SET scope_id=?1 WHERE id='s-2'",
        [&course],
    )
    .unwrap();
    assert_eq!(profile(&conn).strategy, learned.strategy);
    conn.execute("DELETE FROM tutor_session WHERE id='s-3'", [])
        .unwrap();
    assert!(profile(&conn).strategy.is_none());
}

#[test]
fn review_strategy_uses_delayed_active_reviews_not_ratings_or_future_work() {
    let (conn, course) = setup();
    conn.execute(
        "INSERT INTO review_card(id,course_id,kp_id,front,back,reps,due_at,created_at,updated_at)
         VALUES ('card',?1,'topic','private','private',5,?2,1,1)",
        params![course, NOW + DAY],
    )
    .unwrap();
    for i in 0..4 {
        conn.execute(
            "INSERT INTO review_log(id,card_id,rating,elapsed_days,state_before,state_after,reviewed_at,created_at,updated_at)
             VALUES (?1,'card',1,5,'review','review',?2,?2,?2)",
            params![i.to_string(), NOW-(i*5+1)*DAY],
        ).unwrap();
    }
    let strategy = profile(&conn).strategy.unwrap();
    assert_eq!((strategy.method, strategy.correct), (Method::Review, 4));
    conn.execute("UPDATE review_log SET elapsed_days=0 WHERE id='1'", [])
        .unwrap();
    assert!(profile(&conn).strategy.is_none());
    conn.execute("UPDATE review_log SET elapsed_days=5 WHERE id='1'", [])
        .unwrap();
    conn.execute(
        "UPDATE attempt SET created_at=?1 WHERE id='item-0'",
        [NOW + 1],
    )
    .unwrap();
    assert!(profile(&conn).strategy.is_none());
    conn.execute("UPDATE attempt SET created_at=?1 WHERE id='item-0'", [NOW])
        .unwrap();
    conn.execute("UPDATE review_card SET deleted_at=?1", [NOW])
        .unwrap();
    assert!(profile(&conn).strategy.is_none());
}
