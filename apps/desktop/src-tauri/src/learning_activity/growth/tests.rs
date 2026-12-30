use super::*;
use chrono::DateTime;
use rusqlite::params;

fn at(s: &str) -> i64 {
    DateTime::parse_from_rfc3339(s).unwrap().timestamp_millis()
}

fn now() -> i64 {
    at("2024-03-11T16:00:00Z")
}
fn filter() -> StudyFilter {
    StudyFilter {
        from: Some("2024-03-10".into()),
        to: Some("2024-03-11".into()),
        course_id: None,
    }
}

fn db() -> Connection {
    let db = crate::db::open_memory().unwrap();
    db.execute_batch("UPDATE study_settings SET timezone='America/New_York';
        INSERT INTO course(id,title,is_implicit,created_at,updated_at) VALUES
            ('c','Course',0,1,1),('b','Second',0,1,1),('solo','Standalone',1,1,1),('rs','Research',2,1,1);
        INSERT INTO knowledge_point(id,course_id,title,created_at,updated_at) VALUES
            ('k','c','One',1,1),('k2','c','Two',1,1),('blank','c','Unseen',1,1),
            ('solo','solo','Standalone topic',1,1),('foreign','rs','Hidden',1,1);").unwrap();
    db
}

fn evidence(db: &Connection, id: &str, kp: &str, score: f64, ts: i64) {
    db.execute(
        "INSERT INTO learning_evidence(id,kp_id,source_kind,score,created_at)
        VALUES(?1,?2,'transfer',?3,?4)",
        params![id, kp, score, ts],
    )
    .unwrap();
}

fn row<'a>(rows: &'a [GrowthRow], kp: Option<&str>) -> &'a GrowthRow {
    rows.iter()
        .find(|r| r.course_id.as_deref() == Some("c") && r.kp_id.as_deref() == kp)
        .unwrap()
}

#[test]
fn current_mastery_excludes_unassessed_topics_and_keeps_verified_zeroes() {
    let db = db();
    db.execute("INSERT INTO study_segment(id,course_id,start_ms,end_ms,timezone,kind,source,request_id,created_at,updated_at)
        VALUES('manual','c',?1-600000,?1,'UTC','practice','user_reported','r',?1,?1)",[now()]).unwrap();
    assert!(growth(&db, &filter(), now()).unwrap().is_empty());
    evidence(&db, "one", "k", 0.8, now());
    evidence(&db, "two", "k2", 0.0, now());
    let rows = growth(&db, &filter(), now()).unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(row(&rows, None).mastery, Some(0.4));
    assert_eq!(row(&rows, Some("k")).mastery, Some(0.8));
    assert_eq!(row(&rows, Some("k2")).mastery, Some(0.0));
    let historical = StudyFilter {
        from: Some("2024-01-01".into()),
        to: Some("2024-01-02".into()),
        ..filter()
    };
    let old = growth(&db, &historical, now()).unwrap();
    let course = row(&old, None);
    assert_eq!(
        (course.mastery, course.evidence, course.previous_evidence),
        (Some(0.4), 0, 0)
    );
}

#[test]
fn previous_period_uses_equal_local_day_count_across_dst_and_truncates_current_future() {
    let db = db();
    for (id, s) in [
        ("outside", "2024-03-08T04:59:59Z"),
        ("previous", "2024-03-08T05:00:00Z"),
        ("last", "2024-03-10T04:59:59Z"),
        ("start", "2024-03-10T05:00:00Z"),
        ("today", "2024-03-11T16:00:00Z"),
        ("future", "2024-03-11T16:00:01Z"),
    ] {
        evidence(&db, id, "k", 0.4, at(s));
    }
    let range = StudyFilter {
        to: Some("2024-12-31".into()),
        ..filter()
    };
    let rows = growth(&db, &range, now()).unwrap();
    assert_eq!(rows.len(), 2);
    let topic = row(&rows, Some("k"));
    assert_eq!((topic.evidence, topic.previous_evidence), (2, 2));
    let bad = StudyFilter {
        from: Some("2023-01-01".into()),
        ..filter()
    };
    assert!(growth(&db, &bad, now()).is_err());
}

#[test]
fn course_counts_unique_attempts_and_new_mistakes_even_when_multiple_topics_or_no_topic() {
    let db = db();
    db.execute_batch(
        "INSERT INTO question(id,course_id,kind,stem,created_at,updated_at)
        VALUES('q','c','tf','question',1,1),('other','c','tf','no topic',1,1);
        INSERT INTO question_kp(question_id,kp_id) VALUES('q','k'),('q','k2');",
    )
    .unwrap();
    db.execute(
        "INSERT INTO attempt(id,question_id,answer_json,is_correct,created_at,updated_at)
        VALUES('a','q','false',0,?1,?1),('b','other','true',1,?1,?1),('p','q','true',1,?2,?2)",
        params![now(), at("2024-03-09T10:00:00Z")],
    )
    .unwrap();
    db.execute(
        "INSERT INTO mistake(id,course_id,kp_id,question_id,status,created_at,updated_at)
        VALUES('m','c','k','q','resolved',?1,?1),('p','c',NULL,'q','reviewed',?2,?1),
        ('standalone','c',NULL,NULL,'open',?1,?1),('unseen','c','blank',NULL,'open',?1,?1)",
        params![now(), at("2024-03-09T10:00:00Z")],
    )
    .unwrap();
    let rows = growth(&db, &filter(), now()).unwrap();
    assert_eq!(rows.len(), 4);
    let course = row(&rows, None);
    assert_eq!(
        (
            course.evidence,
            course.previous_evidence,
            course.mistakes,
            course.previous_mistakes
        ),
        (2, 1, 3, 1)
    );
    for kp in ["k", "k2"] {
        let topic = row(&rows, Some(kp));
        assert_eq!(
            (
                topic.evidence,
                topic.previous_evidence,
                topic.mistakes,
                topic.previous_mistakes
            ),
            (1, 1, 1, 1)
        );
    }
    assert!(row(&rows, Some("blank")).mastery.is_none());
}

#[test]
fn review_counts_use_rating_time_and_fall_back_to_flashcard_topic() {
    let db = db();
    db.execute_batch("INSERT INTO flashcard(id,course_id,kp_id,front,back,created_at,updated_at)
        VALUES('f','c','k','q','a',1,1);
        INSERT INTO review_card(id,course_id,flashcard_id,front,back,due_at,reps,stability,created_at,updated_at)
        VALUES('r','c','f','q','a',1,3,7,1,1);").unwrap();
    db.execute("INSERT INTO review_log(id,card_id,rating,state_before,state_after,reviewed_at,created_at,updated_at)
        VALUES('a','r',2,'learning','review',?1,?1,?1),('b','r',1,'review','learning',?2,?1,?1),
              ('c','r',3,'learning','review',?2+1,?1,?1)",params![now(),at("2024-03-09T11:00:00Z")]).unwrap();
    let rows = growth(&db, &filter(), now()).unwrap();
    assert_eq!(rows.len(), 2);
    for r in &rows {
        assert_eq!(
            (r.reviews, r.previous_reviews, r.evidence, r.mastery),
            (1, 2, 0, Some(0.5))
        );
    }
    // A removed file may share a still active topic with another flashcard.
    // The removed card must not change the surviving card's score.
    db.execute_batch("INSERT INTO material(id,course_id,kind,title,file_path,sha256,parse_status,created_at,updated_at,deleted_at)
        VALUES('deleted','c','pdf','source','fixture','sha','ready',1,1,2);
        INSERT INTO flashcard(id,course_id,kp_id,material_id,front,back,created_at,updated_at)
        VALUES('old','c','k','deleted','q','a',1,1);
        INSERT INTO review_card(id,course_id,flashcard_id,front,back,due_at,reps,stability,created_at,updated_at)
        VALUES('old-review','c','old','q','a',1,50,365,1,1);").unwrap();
    let after = growth(&db, &filter(), now()).unwrap();
    assert_eq!(
        row(&after, Some("k")).mastery,
        row(&rows, Some("k")).mastery
    );
    db.execute("UPDATE flashcard SET deleted_at=10", [])
        .unwrap();
    assert!(growth(&db, &filter(), now()).unwrap().is_empty());
}

#[test]
fn course_scope_standalone_and_research_exclusions_match_profile() {
    let db = db();
    for kp in ["k", "k2", "solo", "foreign"] {
        evidence(&db, kp, kp, 0.5, now());
    }
    db.execute(
        "UPDATE knowledge_point SET deleted_at=?1 WHERE id='k2'",
        [now()],
    )
    .unwrap();
    let rows = growth(&db, &filter(), now()).unwrap();
    assert_eq!(rows.len(), 4);
    assert!(
        rows.iter()
            .all(|r| r.evidence == 1 && r.course_id.as_deref() != Some("rs"))
    );
    for (key, count) in [("c", 2), ("", 2), ("rs", 0), ("b", 0)] {
        let f = StudyFilter {
            course_id: Some(key.into()),
            ..filter()
        };
        let selected = growth(&db, &f, now()).unwrap();
        assert_eq!(selected.len(), count);
        assert!(
            selected
                .iter()
                .all(|r| r.course_id.as_deref().unwrap_or_default() == key)
        );
    }
}

#[test]
fn topic_limit_keeps_most_active_and_never_truncates_course_totals() {
    let db = db();
    for i in 0..101 {
        let id = format!("topic{i:03}");
        db.execute(
            "INSERT INTO knowledge_point(id,course_id,title,created_at,updated_at)
            VALUES(?1,'c',?1,1,1)",
            [&id],
        )
        .unwrap();
        evidence(&db, &id, &id, 0.0, now());
    }
    evidence(&db, "extra", "topic100", 0.0, now());
    let rows = growth(&db, &filter(), now()).unwrap();
    assert_eq!(rows.len(), 101);
    assert!(rows[0].kp_id.is_none());
    assert_eq!(rows[0].evidence, 102);
    assert_eq!(rows[1].kp_id.as_deref(), Some("topic100"));
}
