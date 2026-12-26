use super::*;
use crate::db::open_memory;
use crate::learning::mastery::compute_kp_mastery_for_ids;
use crate::materials::course_create;
use rusqlite::params;

const NOW: i64 = 99 * 86_400_000;

fn topics(conn: &Connection, course: &str, ids: &[&str]) {
    for id in ids {
        conn.execute(
            "INSERT INTO knowledge_point(id, course_id, title, created_at, updated_at)
             VALUES (?1,?2,?1,1,1)",
            params![id, course],
        )
        .unwrap();
    }
}

fn miss(conn: &Connection, course: &str, kp: &str, q: &str) {
    conn.execute(
        "INSERT INTO question(id, course_id, kind, difficulty, stem, answer_key, created_at, updated_at)
         VALUES (?1,?2,'short_answer','intermediate','private stem','hidden key',1,1)",
        params![q, course],
    ).unwrap();
    conn.execute(
        "INSERT INTO question_kp(question_id,kp_id) VALUES (?1,?2)",
        [q, kp],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO attempt(id,question_id,answer_json,is_correct,created_at,updated_at)
         VALUES (?1,?1,'private response',0,?2,?2)",
        params![q, NOW],
    )
    .unwrap();
}

fn focus(conn: &Connection) -> KpMasteryMetric {
    compute_kp_mastery_for_ids(conn, &["focus".into()], NOW)
        .unwrap()
        .remove("focus")
        .unwrap()
}

#[test]
fn follows_two_hops_once_with_cycles_and_rechecks_after_correction() {
    let conn = open_memory().unwrap();
    let course = course_create(&conn, "Calculus", None).unwrap().id;
    topics(&conn, &course, &["focus", "limit", "ratio", "algebra"]);
    conn.execute_batch(
        "INSERT INTO knowledge_point_prereq(kp_id,prereq_kp_id,strength) VALUES
           ('focus','limit',0.9),('focus','ratio',0.7),
           ('limit','focus',1),('limit','algebra',0.8),('ratio','algebra',1);",
    )
    .unwrap();
    miss(&conn, &course, "algebra", "a");
    miss(&conn, &course, "algebra", "b");
    assert!(focus(&conn).root_causes.is_empty(), "untested target");

    miss(&conn, &course, "focus", "one");
    miss(&conn, &course, "focus", "two");
    let selected = focus(&conn);
    let rec = crate::learning::adaptive::recommend(std::slice::from_ref(&selected)).unwrap();
    assert!(rec.guidance(true).contains("先修条件"));
    assert_eq!((rec.count, rec.difficulty), (3, "basic"));
    let restored = serde_json::to_value(&selected).unwrap();
    let roots: Vec<RootCause> = serde_json::from_value(restored["rootCauses"].clone()).unwrap();
    assert!(root_cause_summary(&roots, false).contains("algebra"));
    let m = focus(&conn);
    let all = ["ratio", "limit", "focus", "algebra"].map(str::to_owned);
    let batch = compute_kp_mastery_for_ids(&conn, &all, NOW).unwrap();
    assert_eq!(batch["focus"].root_causes, m.root_causes);
    assert_eq!(m.root_causes.len(), 1);
    let cause = &m.root_causes[0];
    assert_eq!(cause.kp_id, "algebra");
    assert_eq!(cause.depth, 2);
    assert_eq!(cause.via.as_deref(), Some("limit"));
    let json = serde_json::to_value(&m).unwrap();
    let payload = json["rootCauses"].clone();
    assert!(!payload.to_string().contains("private"));
    assert_eq!(payload[0]["evidence"]["kind"], "recent_misses");
    let roundtrip: Vec<RootCause> = serde_json::from_value(payload).unwrap();
    assert_eq!(
        root_cause_summary(&roundtrip, false),
        m.root_cause_summary(false)
    );
    assert!(m.root_cause_summary(true).contains("一道短题"));
    assert!(
        m.root_cause_summary(false)
            .contains("Possible prerequisite")
    );

    conn.execute(
        "UPDATE knowledge_point SET deleted_at=1 WHERE id='limit'",
        [],
    )
    .unwrap();
    assert_eq!(focus(&conn).root_causes[0].via.as_deref(), Some("ratio"));
    conn.execute("UPDATE attempt SET is_correct=1, score=1 WHERE id='b'", [])
        .unwrap();
    let updated = focus(&conn);
    assert!(updated.root_cause_summary(false).is_empty());
    assert!(
        serde_json::to_value(updated)
            .unwrap()
            .get("rootCauses")
            .is_none()
    );
}

#[test]
fn ignores_retries_cross_course_edges_deleted_materials_and_spurious_linked_attempts() {
    let conn = open_memory().unwrap();
    let c = course_create(&conn, "Statistics", None).unwrap().id;
    let other = course_create(&conn, "Geometry", None).unwrap().id;
    topics(&conn, &c, &["focus", "retry", "gone", "empty"]);
    topics(&conn, &other, &["foreign"]);
    conn.execute(
        "INSERT INTO material(id,course_id,kind,title,file_path,sha256,page_count,parse_status,created_at,updated_at,deleted_at)
         VALUES ('deleted',?1,'pdf','Deleted','a.pdf','sha',1,'ready',1,1,1)", [&c]
    ).unwrap();
    conn.execute_batch(
        "UPDATE knowledge_point SET material_id='deleted' WHERE id='gone';
         INSERT INTO knowledge_point_prereq(kp_id,prereq_kp_id) VALUES
           ('focus','retry'),('focus','foreign'),('focus','gone'),('focus','empty');",
    )
    .unwrap();
    miss(&conn, &c, "focus", "f");
    miss(&conn, &c, "retry", "r");
    for q in ["x", "y"] {
        miss(&conn, &other, "foreign", q);
        conn.execute(
            "INSERT INTO question_kp(question_id,kp_id) VALUES (?1,'empty')",
            [q],
        )
        .unwrap();
        miss(&conn, &c, "gone", &format!("deleted-{q}"));
        conn.execute(
            "INSERT INTO attempt(id,question_id,answer_json,is_correct,created_at,updated_at)
             VALUES (?1,'r','private',0,?2,?2)",
            params![format!("retry-{q}"), NOW],
        )
        .unwrap();
    }
    assert!(focus(&conn).root_causes.is_empty());
    let batch = compute_kp_mastery_for_ids(
        &conn,
        &["focus".into(), "foreign".into(), "empty".into()],
        NOW,
    )
    .unwrap();
    assert_eq!(batch["empty"].profile.distinct_questions, 0);
    assert!(batch["focus"].root_causes.is_empty());
}

#[test]
fn direct_gap_uses_distinct_unresolved_items_and_clears_on_resolution() {
    let conn = open_memory().unwrap();
    let c = course_create(&conn, "Mechanics", None).unwrap().id;
    topics(&conn, &c, &["focus", "forces"]);
    miss(&conn, &c, "focus", "f");
    conn.execute_batch(
        "INSERT INTO knowledge_point_prereq(kp_id,prereq_kp_id) VALUES ('focus','forces');",
    )
    .unwrap();
    conn.execute(
        "INSERT INTO question(id,course_id,kind,stem,created_at,updated_at)
         VALUES ('q1',?1,'short_answer','private',1,1),('q2',?1,'short_answer','private',1,1)",
        [&c],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO mistake(id,course_id,kp_id,question_id,created_at,updated_at)
         VALUES ('a',?1,'forces','q1',1,1),('b',?1,'forces','q1',1,1)",
        [&c],
    )
    .unwrap();
    assert!(focus(&conn).root_causes.is_empty());
    conn.execute("UPDATE mistake SET question_id='q2' WHERE id='b'", [])
        .unwrap();
    let m = focus(&conn);
    assert_eq!(m.root_causes[0].depth, 1);
    assert_eq!(m.root_causes[0].via, None);
    assert_eq!(m.root_causes[0].evidence, Evidence::Unresolved { count: 2 });
    conn.execute("UPDATE mistake SET status='resolved' WHERE id='b'", [])
        .unwrap();
    assert!(focus(&conn).root_causes.is_empty());
}

#[test]
fn limits_expansion_by_strength_and_reports_only_current_evidence() {
    let conn = open_memory().unwrap();
    let c = course_create(&conn, "Physics", None).unwrap().id;
    topics(&conn, &c, &["focus", "bridge"]);
    miss(&conn, &c, "focus", "q");
    conn.execute(
        "INSERT INTO knowledge_point_prereq(kp_id,prereq_kp_id) VALUES ('focus','bridge')",
        [],
    )
    .unwrap();
    for i in 0..=FANOUT {
        let id = format!("p{i}");
        topics(&conn, &c, &[&id]);
        conn.execute("INSERT INTO knowledge_point_prereq(kp_id,prereq_kp_id,strength) VALUES ('bridge',?1,?2)",
          params![id,1.0/(i+1) as f64]).unwrap();
        for n in 0..3 {
            conn.execute(
                "INSERT INTO learning_evidence(id,kp_id,source_kind,score,hints_used,created_at)
                 VALUES (?1,?2,'scaffolding',0.6,1,?3)",
                params![format!("{id}-{n}"), id, NOW],
            )
            .unwrap();
        }
    }
    assert_eq!(
        links(&conn, &["bridge".into()], true).unwrap()["bridge"].len(),
        FANOUT
    );
    let result = focus(&conn);
    assert_eq!(result.root_causes.len(), MAX_CAUSES);
    assert_eq!(result.root_causes[0].kp_id, "p0");
    assert_eq!(result.root_causes[1].kp_id, "p1");
    assert!(
        result
            .root_cause_summary(false)
            .contains("frequent use of hints")
    );
    conn.execute("UPDATE learning_evidence SET created_at=?1", [NOW + 1])
        .unwrap();
    assert!(focus(&conn).root_causes.is_empty());
}

// The tests below read back the actual metric each time. Attempts on a
// question are inserted out of timestamp order to exercise profile folding.
fn recovery_fixture() -> Connection {
    let conn = open_memory().unwrap();
    let course = course_create(&conn, "Calculus", None).unwrap().id;
    topics(&conn, &course, &["focus", "gap", "other"]);
    conn.execute(
        "INSERT INTO knowledge_point_prereq(kp_id,prereq_kp_id) VALUES ('focus','gap')",
        [],
    )
    .unwrap();
    conn
}

fn answer(conn: &Connection, kp: &str, q: &str, at: i64, correct: bool) {
    conn.execute(
        "INSERT OR IGNORE INTO question(id,course_id,kind,stem,created_at,updated_at)
         SELECT ?1,course_id,'short_answer','private',1,1 FROM knowledge_point WHERE id=?2",
        [q, kp],
    )
    .unwrap();
    conn.execute(
        "INSERT OR IGNORE INTO question_kp(question_id,kp_id) VALUES (?1,?2)",
        [q, kp],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO attempt(id,question_id,answer_json,is_correct,score,created_at,updated_at)
         VALUES (?1,?2,'private',?3,?3,?4,?4)",
        params![format!("{q}@{at}"), q, correct, at],
    )
    .unwrap();
}

fn open_item(conn: &Connection, kp: &str, id: &str, at: i64) {
    conn.execute(
        "INSERT INTO mistake(id,course_id,kp_id,created_at,updated_at)
         SELECT ?1,course_id,id,?2,?2 FROM knowledge_point WHERE id=?3",
        params![id, at, kp],
    )
    .unwrap();
}

#[test]
fn recovery_requires_two_recent_distinct_first_attempts_and_rechecks_after_appeal() {
    let conn = recovery_fixture();
    let day = 86_400_000;
    open_item(&conn, "gap", "g1", NOW - 30 * day);
    open_item(&conn, "gap", "g2", NOW - 30 * day);
    assert!(focus(&conn).root_causes.is_empty(), "target untested");
    answer(&conn, "focus", "focus-miss", NOW - 100, false);
    answer(&conn, "gap", "stale", NOW - 16 * day, true);
    answer(&conn, "gap", "fresh", NOW - 60, true);
    answer(&conn, "gap", "fresh", NOW - 50, true);
    answer(&conn, "other", "unrelated", NOW - 40, true);
    answer(&conn, "gap", "future", NOW + 1, true);
    assert_eq!(focus(&conn).root_causes.len(), 1);

    answer(&conn, "gap", "second", NOW - 70, true);
    assert!(
        focus(&conn).root_causes.is_empty(),
        "old open mistakes no longer justify a prerequisite check"
    );
    let all = compute_kp_mastery_for_ids(&conn, &["focus".into(), "gap".into()], NOW).unwrap();
    assert_eq!(all["gap"].profile.distinct_open_items, 2);
    assert_eq!(all["gap"].open_mistake_count, 2);
    assert!(all["focus"].root_causes.is_empty());
    assert!(
        serde_json::to_value(&all["focus"])
            .unwrap()
            .get("rootCauses")
            .is_none()
    );

    conn.execute(
        "UPDATE attempt SET is_correct=0,score=0 WHERE question_id='second'",
        [],
    )
    .unwrap();
    assert_eq!(focus(&conn).root_causes.len(), 1);
    conn.execute(
        "UPDATE attempt SET is_correct=1,score=1 WHERE question_id='second'",
        [],
    )
    .unwrap();
    assert!(focus(&conn).root_causes.is_empty());
    conn.execute(
        "UPDATE attempt SET deleted_at=1 WHERE question_id='second'",
        [],
    )
    .unwrap();
    assert_eq!(focus(&conn).root_causes.len(), 1);
}

#[test]
fn recovery_on_target_is_cancelled_by_later_failure_even_after_a_successful_retry() {
    let conn = recovery_fixture();
    open_item(&conn, "gap", "g1", 1);
    open_item(&conn, "gap", "g2", 1);
    open_item(&conn, "focus", "f1", NOW - 90);
    answer(&conn, "focus", "old", NOW - 100, true);
    answer(&conn, "focus", "one", NOW - 80, true);
    assert_eq!(
        focus(&conn).root_causes.len(),
        1,
        "success before the open item is insufficient"
    );
    answer(&conn, "focus", "two", NOW - 70, true);
    assert!(focus(&conn).root_causes.is_empty());
    answer(&conn, "focus", "one", NOW - 60, false);
    answer(&conn, "focus", "one", NOW - 50, true);
    answer(&conn, "focus", "three", NOW - 40, true);
    assert_eq!(
        focus(&conn).root_causes.len(),
        1,
        "a retry cannot hide the intervening failure"
    );
    answer(&conn, "focus", "four", NOW - 30, true);
    assert!(focus(&conn).root_causes.is_empty());
    open_item(&conn, "focus", "f2", NOW - 20);
    assert_eq!(
        focus(&conn).root_causes.len(),
        1,
        "new mistake needs a check"
    );
}

#[test]
fn recovery_after_hints_needs_fresh_questions_and_a_new_hint_reopens_the_check() {
    let conn = recovery_fixture();
    answer(&conn, "focus", "f", NOW - 110, false);
    for q in ["old1", "old2"] {
        answer(&conn, "gap", q, NOW - 100, false);
        answer(&conn, "gap", q, NOW - 50, true);
    }
    let hint = |at: i64| {
        conn.execute(
            "INSERT INTO learning_evidence(id,kp_id,source_kind,score,hints_used,created_at)
             VALUES (?1,'gap','scaffolding',0.8,1,?2)",
            params![format!("h{at}"), at],
        )
        .unwrap();
    };
    for ago in [90, 80, 70] {
        hint(NOW - ago);
    }
    assert_eq!(
        focus(&conn).root_causes.len(),
        1,
        "correct retries alone cannot establish independence"
    );
    answer(&conn, "gap", "one", NOW - 40, true);
    answer(&conn, "gap", "two", NOW - 30, true);
    assert!(focus(&conn).root_causes.is_empty());
    hint(NOW - 20);
    answer(&conn, "gap", "same-time", NOW - 20, true);
    answer(&conn, "gap", "three", NOW - 10, true);
    assert_eq!(
        focus(&conn).root_causes.len(),
        1,
        "a tied timestamp does not establish order"
    );
    answer(&conn, "gap", "four", NOW - 5, true);
    assert!(focus(&conn).root_causes.is_empty());
}

#[test]
fn recovery_after_spaced_lapses_is_overridden_by_a_subsequent_lapse() {
    let conn = recovery_fixture();
    answer(&conn, "focus", "f", NOW - 100, false);
    conn.execute(
        "INSERT INTO review_card(id,course_id,kp_id,front,back,state,reps,stability,due_at,created_at,updated_at)
         SELECT 'card',course_id,id,'f','b','review',4,8,1,1,1 FROM knowledge_point WHERE id='gap'", []
    ).unwrap();
    let lapse = |at: i64| {
        conn.execute(
            "INSERT INTO review_log(id,card_id,rating,elapsed_days,state_before,state_after,reviewed_at,created_at,updated_at)
             VALUES (?1,'card',1,7,'review','review',?2,?2,?2)", params![format!("r{at}"),at]
        ).unwrap();
    };
    for ago in [30, 20, 10] {
        lapse(NOW - ago * 86_400_000);
    }
    assert_eq!(focus(&conn).root_causes.len(), 1);
    answer(&conn, "gap", "fresh-a", NOW - 90, true);
    answer(&conn, "gap", "fresh-b", NOW - 80, true);
    assert!(focus(&conn).root_causes.is_empty());
    lapse(NOW - 20);
    assert_eq!(focus(&conn).root_causes.len(), 1);
}

#[test]
fn recovery_excludes_coached_questions_from_metadata_or_session_without_trusting_unrelated_ids() {
    let conn = recovery_fixture();
    open_item(&conn, "gap", "g1", 1);
    open_item(&conn, "gap", "g2", 1);
    answer(&conn, "focus", "f", NOW - 200, false);
    for (i, q) in ["explicit", "session-only", "from-mistake", "fresh"]
        .into_iter()
        .enumerate()
    {
        answer(&conn, "gap", q, NOW - 80 + i as i64, true);
    }
    conn.execute(
        "UPDATE mistake SET question_id='from-mistake' WHERE id='g2'",
        [],
    )
    .unwrap();
    let other = course_create(&conn, "Unrelated", None).unwrap().id;
    conn.execute(
        "INSERT INTO tutor_session(id,title,scope_type,scope_id,kp_id,mistake_id,state_json,created_at,updated_at)
         VALUES ('s','session','kp','gap','gap',NULL,'{\"questionId\":\"session-only\"}','1','1'),
                ('m','mistake','mistake','g2','gap','g2','{}','1','1'),
                ('x','other','course',?1,NULL,NULL,'{\"questionId\":\"fresh\"}','1','1')", [&other]
    ).unwrap();
    for (i, metadata) in [
        r#"{"questionId":"explicit"}"#,
        r#"{"sessionId":"s"}"#,
        r#"{"sessionId":"m"}"#,
        r#"{"sessionId":"x"}"#,
        "not-json",
    ]
    .into_iter()
    .enumerate()
    {
        conn.execute(
            "INSERT INTO learning_evidence(id,kp_id,source_kind,score,hints_used,metadata_json,created_at)
             VALUES (?1,'gap','scaffolding',1,1,?2,?3)",params![format!("hint-{i}"),metadata,NOW-100]
        ).unwrap();
    }
    assert_eq!(
        focus(&conn).root_causes.len(),
        1,
        "only one independently answered question"
    );
    answer(&conn, "gap", "another-fresh", NOW - 5, true);
    assert!(
        focus(&conn).root_causes.is_empty(),
        "unrelated session cannot invalidate a good answer"
    );
    conn.execute("UPDATE mistake SET status='resolved'", [])
        .unwrap();
    conn.execute(
        "UPDATE learning_evidence SET metadata_json=?1",
        [r#"{"sessionId":"x"}"#],
    )
    .unwrap();
    assert!(
        focus(&conn).root_causes.is_empty(),
        "foreign hints cannot establish a pattern"
    );
}
