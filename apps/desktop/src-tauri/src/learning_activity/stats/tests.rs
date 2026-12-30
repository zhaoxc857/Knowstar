//! SQLite fixtures use explicit UTC timestamps and the production migration.
use super::*;
use chrono::DateTime;
use rusqlite::params;

const MIN: i64 = 60_000;
const HOUR: i64 = 60 * MIN;
const DAY: i64 = 24 * HOUR;

fn utc(s: &str) -> i64 {
    DateTime::parse_from_rfc3339(s).unwrap().timestamp_millis()
}

fn now() -> i64 {
    utc("2025-01-02T12:00:00Z")
}

fn db() -> Connection {
    let db = crate::db::open_memory().unwrap();
    db.execute_batch(
        "INSERT INTO course(id,title,is_implicit,created_at,updated_at)
      VALUES('a','A',0,1,1),('b','B',0,1,1),('rs','RS',2,1,1),('implicit','file',1,1,1);
      INSERT OR REPLACE INTO study_settings(id,enabled,timezone,started_at,idle_seconds)
      VALUES(1,1,'UTC',1,300);
      DELETE FROM study_coverage;",
    )
    .unwrap();
    db
}

fn filter(from: &str, to: &str, course_id: Option<&str>) -> StudyFilter {
    StudyFilter {
        from: Some(from.into()),
        to: Some(to.into()),
        course_id: course_id.map(str::to_string),
    }
}

fn jan() -> StudyFilter {
    filter("2025-01-01", "2025-01-03", None)
}

fn segment(db: &Connection, id: &str, course: Option<&str>, start: i64, end: i64) {
    db.execute("INSERT INTO study_segment(id,course_id,course_title,start_ms,end_ms,timezone,kind,source,request_id,created_at,updated_at)
      VALUES(?1,?2,upper(?2),?3,?4,'UTC','read','auto',?1,?3,?4)", params![id,course,start,end]).unwrap();
}

fn event(db: &Connection, id: &str, kind: &str, entity: &str, ts: i64) {
    db.execute("INSERT INTO study_event(id,kind,entity_type,entity_id,occurrence_id,course_id,course_title,happened_at,source)
      VALUES(?1,?2,CASE ?2 WHEN 'practice' THEN 'question' ELSE ?2 END,?3,?1,'a','A',?4,'historical_import')", params![id,kind,entity,ts]).unwrap();
}

fn manual(start: &str, end: &str) -> ManualInput {
    ManualInput {
        day: "2025-01-01".into(),
        start: start.into(),
        end: end.into(),
        course_id: Some("a".into()),
        kind: "read".into(),
        note: Some("温习".into()),
        client_request_id: format!("test-{start}"),
        timezone: "UTC".into(),
        ..Default::default()
    }
}

#[test]
fn coverage_distinguishes_gaps_known_zero_and_future() {
    let db = db();
    db.execute(
        "INSERT INTO study_coverage(start_ms) VALUES(?1)",
        [now() - HOUR],
    )
    .unwrap();
    let result = summary(&db, &jan(), now()).unwrap();
    assert_eq!(
        result
            .days
            .iter()
            .map(|d| d.coverage.as_str())
            .collect::<Vec<_>>(),
        ["unrecorded", "partial", "future"]
    );
    db.execute("UPDATE study_coverage SET start_ms=?1", [now() - DAY])
        .unwrap();
    let result = summary(&db, &jan(), now()).unwrap();
    assert_eq!(result.days[1].coverage, "known");
    assert_eq!(
        (
            result.effective_ms,
            result.learning_days,
            result.activity_count,
            result.streak
        ),
        (0, 0, 0, 0)
    );
    assert!(
        result
            .courses
            .iter()
            .all(|c| c.mastery.is_none()
                && !matches!(c.course_id.as_deref(), Some("rs" | "implicit")))
    );
    assert!(summary(&db, &filter("2024-01-01", "2025-01-01", None), now()).is_err());
    assert!(summary(&db, &filter("2024-2-1", "2024-03-01", None), now()).is_err());
    assert!(records(&db, &jan(), -1, 10, now()).is_err());
}

#[test]
fn day_course_filter_and_raw_records_share_one_union() {
    let db = db();
    let t = utc("2025-01-01T08:00:00Z");
    segment(&db, "a1", Some("a"), t, t + 40 * MIN);
    segment(&db, "b1", Some("b"), t + HOUR, t + 80 * MIN);
    segment(&db, "focus", None, t - 1, t + 10 * MIN);
    db.execute(
        "UPDATE study_segment SET kind='focus',source='confirmed_focus' WHERE id='focus'",
        [],
    )
    .unwrap();
    let m = manual("08:30", "09:00");
    let pre = preview(&db, &m, now()).unwrap();
    assert_eq!((pre.raw_ms, pre.added_ms), (30 * MIN, 20 * MIN));
    save(&db, &m, now()).unwrap();
    let s = summary(&db, &jan(), now()).unwrap();
    assert_eq!(
        (s.effective_ms, s.activity_count, s.learning_days),
        (80 * MIN + 1, 0, 1)
    );
    let d = &s.days[0];
    assert!(d.has_manual);
    assert_eq!(
        (
            d.auto_ms,
            d.manual_exclusive_ms,
            d.manual_raw_ms,
            d.time_level
        ),
        (60 * MIN + 1, 20 * MIN, 30 * MIN, 3)
    );
    assert_eq!(d.coverage, "partial");
    assert_eq!(
        s.courses.iter().map(|v| v.effective_ms).sum::<i64>(),
        s.effective_ms
    );
    for (course, ms) in [("a", HOUR), ("b", 20 * MIN), ("", 1)] {
        let f = filter("2025-01-01", "2025-01-01", Some(course));
        assert_eq!(summary(&db, &f, now()).unwrap().effective_ms, ms);
        let rows = records(&db, &f, 0, 100, now()).unwrap();
        assert_eq!(rows.iter().map(|r| r.effective_ms).sum::<i64>(), ms);
    }
    let rows = records(&db, &jan(), 1, 1, now()).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].source, "user_reported");
    assert_eq!(rows[0].end_ms - rows[0].start_ms, 30 * MIN);
    assert_eq!(rows[0].effective_ms, 20 * MIN);
    assert_eq!(rows[0].note.as_deref(), Some("温习"));
}

#[test]
fn manual_rechecks_conflicts_at_save_and_allows_touching_edges() {
    let db = db();
    let t = utc("2025-01-01T08:00:00Z");
    let m = manual("08:20", "09:10");
    assert!(preview(&db, &m, now()).unwrap().conflicts.is_empty());
    segment(&db, "b1", Some("b"), t, t + 40 * MIN);
    let conflicts = preview(&db, &m, now()).unwrap().conflicts;
    assert_eq!(conflicts.len(), 1);
    assert_eq!(
        (conflicts[0].start_ms, conflicts[0].end_ms),
        (t + 20 * MIN, t + 40 * MIN)
    );
    assert_eq!(save(&db, &m, now()).unwrap_err().code, "study_conflict");
    let m = manual("08:40", "09:10");
    save(&db, &m, now()).unwrap();
    assert_eq!(preview(&db, &m, now()).unwrap().added_ms, 0);
    assert_eq!(summary(&db, &jan(), now()).unwrap().effective_ms, 70 * MIN);
}

#[test]
fn idempotent_manual_edit_delete_and_stale_retries_never_recreate() {
    let db = db();
    let m = manual("10:30", "11:00");
    let id = save(&db, &m, now()).unwrap();
    assert!(!id.is_empty());
    assert_eq!(id, save(&db, &m, now()).unwrap());
    let edit = ManualInput {
        day: "2024-12-31".into(),
        id: Some(id.clone()),
        expected_revision: Some(1),
        client_request_id: "edit".into(),
        ..m.clone()
    };
    assert_eq!(save(&db, &edit, now()).unwrap(), id);
    assert_eq!(save(&db, &edit, now()).unwrap(), id);
    assert_eq!(save(&db, &m, now()).unwrap(), id);
    assert_eq!(summary(&db, &jan(), now()).unwrap().effective_ms, 0);
    let year = filter("2024-01-01", "2024-12-31", None);
    let rows = records(&db, &year, 0, 50, now()).unwrap();
    assert_eq!((rows.len(), rows[0].revision), (1, 2));
    assert!(
        save(
            &db,
            &ManualInput {
                client_request_id: "stale".into(),
                ..edit.clone()
            },
            now()
        )
        .is_err()
    );
    assert!(
        save(
            &db,
            &ManualInput {
                end: "11:10".into(),
                ..edit.clone()
            },
            now()
        )
        .is_err()
    );
    let mut del = DeleteInput {
        record_type: "segment".into(),
        id,
        expected_revision: 1,
    };
    assert!(delete(&db, &del, now()).is_err());
    del.expected_revision = 2;
    delete(&db, &del, now()).unwrap();
    delete(&db, &del, now()).unwrap();
    let _ = save(&db, &m, now());
    assert_eq!(summary(&db, &year, now()).unwrap().effective_ms, 0);
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM study_segment WHERE note IS NOT NULL",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
}

#[test]
fn invalid_dates_times_courses_notes_and_automatic_mutations_fail_closed() {
    let db = db();
    let base = manual("10:30", "11:00");
    let bad = [
        ManualInput {
            day: "2025-01-03".into(),
            ..base.clone()
        },
        ManualInput {
            day: "2025-02-29".into(),
            ..base.clone()
        },
        ManualInput {
            day: "2025-01-02".into(),
            end: "12:01".into(),
            ..base.clone()
        },
        ManualInput {
            kind: "chatbot".into(),
            ..base.clone()
        },
        ManualInput {
            timezone: "Asia/Shanghai".into(),
            ..base.clone()
        },
        ManualInput {
            course_id: Some("missing".into()),
            ..base.clone()
        },
        ManualInput {
            course_id: Some("rs".into()),
            ..base.clone()
        },
        ManualInput {
            course_id: Some("implicit".into()),
            ..base.clone()
        },
        ManualInput {
            note: Some("文".repeat(201)),
            ..base.clone()
        },
        ManualInput {
            note: Some("bad\0".into()),
            ..base.clone()
        },
        ManualInput {
            client_request_id: String::new(),
            ..base.clone()
        },
        manual("12:30", "11:00"),
        manual("11:00", "11:00"),
        manual("1:00", "11:00"),
        manual("00:00", "24:01"),
    ];
    for m in bad {
        assert!(save(&db, &m, now()).is_err(), "{m:?}");
    }
    segment(&db, "auto", Some("a"), now() - 1000, now());
    let fake = ManualInput {
        id: Some("auto".into()),
        expected_revision: Some(1),
        ..base.clone()
    };
    assert!(save(&db, &fake, now()).is_err());
    assert_eq!(summary(&db, &jan(), now()).unwrap().effective_ms, 1000);
    db.execute("UPDATE study_settings SET enabled=0", [])
        .unwrap();
    save(
        &db,
        &ManualInput {
            note: Some("文".repeat(200)),
            ..base
        },
        now(),
    )
    .unwrap();
    assert_eq!(
        summary(&db, &jan(), now()).unwrap().effective_ms,
        30 * MIN + 1000
    );
}

#[test]
fn leap_day_midnight_zone_recalculation_and_dst_use_elapsed_time() {
    let db = db();
    let t = utc("2024-02-29T00:00:00Z");
    segment(&db, "midnight", None, t - 10 * MIN, t + 10 * MIN);
    let f = filter("2024-02-28", "2024-02-29", None);
    let s = summary(&db, &f, now()).unwrap();
    assert_eq!(
        s.days.iter().map(|d| d.effective_ms).collect::<Vec<_>>(),
        [10 * MIN, 10 * MIN]
    );
    let one = filter("2024-02-29", "2024-02-29", None);
    let rows = records(&db, &one, 0, 1, now()).unwrap();
    assert_eq!(
        (rows[0].start_ms, rows[0].end_ms, rows[0].effective_ms),
        (t - 10 * MIN, t + 10 * MIN, 10 * MIN)
    );
    db.execute("UPDATE study_settings SET timezone='America/New_York'", [])
        .unwrap();
    assert_eq!(summary(&db, &one, now()).unwrap().effective_ms, 0);
    let spring = ManualInput {
        day: "2024-03-10".into(),
        timezone: "America/New_York".into(),
        ..manual("00:00", "24:00")
    };
    let fall = ManualInput {
        day: "2024-11-03".into(),
        client_request_id: "autumn".into(),
        ..spring.clone()
    };
    assert_eq!(preview(&db, &spring, now()).unwrap().raw_ms, 23 * HOUR);
    assert_eq!(preview(&db, &fall, now()).unwrap().raw_ms, 25 * HOUR);
    assert_eq!(
        preview(
            &db,
            &ManualInput {
                start: "02:30".into(),
                ..spring.clone()
            },
            now()
        )
        .unwrap_err()
        .code,
        "study_time_missing"
    );
    assert_eq!(
        preview(
            &db,
            &ManualInput {
                start: "01:30".into(),
                ..fall.clone()
            },
            now()
        )
        .unwrap_err()
        .code,
        "study_time_ambiguous"
    );
    save(&db, &spring, now()).unwrap();
    save(&db, &fall, now()).unwrap();
    assert_eq!(
        summary(&db, &filter("2024-03-10", "2024-11-03", None), now())
            .unwrap()
            .effective_ms,
        48 * HOUR
    );
}

#[test]
fn current_streak_can_end_yesterday_and_span_years_but_past_years_end_dec_31() {
    let db = db();
    segment(&db, "short", Some("a"), now() - 299_999, now());
    segment(&db, "five", Some("a"), now() - DAY, now() - DAY + 300_000);
    event(&db, "old", "practice", "q", now() - DAY * 2);
    event(&db, "older", "practice", "q", now() - DAY * 3);
    let year = filter("2024-01-01", "2024-12-31", None);
    let s = summary(&db, &year, now()).unwrap();
    assert_eq!(
        (s.streak, s.streak_end.as_str(), s.learning_days),
        (2, "2024-12-31", 2)
    );
    let s = summary(&db, &jan(), now()).unwrap();
    assert_eq!(
        (s.streak, s.streak_end.as_str(), s.learning_days),
        (3, "2025-01-01", 1)
    );
    event(&db, "today", "practice", "q", now());
    let s = summary(&db, &jan(), now()).unwrap();
    assert_eq!(
        (s.streak, s.streak_end.as_str(), s.learning_days),
        (4, "2025-01-02", 2)
    );
    db.execute("DELETE FROM study_event WHERE id IN ('today','old')", [])
        .unwrap();
    assert_eq!(summary(&db, &year, now()).unwrap().streak, 0);
    db.execute("DELETE FROM study_segment WHERE id='five'", [])
        .unwrap();
    assert_eq!(summary(&db, &jan(), now()).unwrap().streak, 0);
}

#[test]
fn outputs_use_distinct_note_ids_real_events_and_learning_artifacts_only() {
    let db = db();
    for (id, kind, entity) in [
        ("a", "note", "n"),
        ("b", "note", "n"),
        ("c", "review", "rc"),
        ("d", "focus", "timer"),
        ("e", "practice", "q"),
        ("f", "practice", "q"),
    ] {
        event(&db, id, kind, entity, now() - 1000);
    }
    db.execute("INSERT INTO artifact(id,course_id,skill_id,stage,output_type,title,content_md,out_lang,created_at,updated_at)
      VALUES ('real','a','ks.document','learn','document','t','doc','zh',?1,?1),
             ('research','rs','ks.document','learn','document','t','doc','zh',?1,?1),
             ('stage','a','ks.document','research','document','t','doc','zh',?1,?1),
             ('future','a','ks.document','learn','document','t','doc','zh',?1+1,?1+1)",[now()]).unwrap();
    let s = summary(&db, &jan(), now()).unwrap();
    assert_eq!(
        (
            s.effective_ms,
            s.activity_count,
            s.notes,
            s.attempts,
            s.reviews,
            s.focuses,
            s.artifacts
        ),
        (0, 6, 1, 2, 1, 1, 1)
    );
    assert_eq!(s.days[1].activity_level, 3);
    assert_eq!(s.days[1].coverage, "partial");
    let other = filter("2025-01-01", "2025-01-02", Some("b"));
    assert_eq!(summary(&db, &other, now()).unwrap().artifacts, 0);
}

#[test]
fn task_progress_and_mastery_exclude_unassessed_topics_and_unrelated_courses() {
    let db = db();
    db.execute_batch("INSERT INTO study_plan(id,title,course_id,created_at,updated_at) VALUES('p','P','a',1,1);
      INSERT INTO plan_daily_task(id,plan_id,course_id,stage,title,scheduled_date,completed,created_at,updated_at)
        VALUES('done','p','a','learn','done','2025-01-01',1,1,1),('todo','p','a','learn','todo','2025-01-01',0,1,1);
      INSERT INTO knowledge_point(id,course_id,title,created_at,updated_at)
        VALUES('assessed','a','A',1,1),('other','a','A',1,1),('unseen','b','B',1,1);").unwrap();
    db.execute("INSERT INTO learning_evidence(id,kp_id,source_kind,score,created_at) VALUES('e','assessed','transfer',0.8,?1)",[now()]).unwrap();
    let s = summary(&db, &jan(), now()).unwrap();
    let c = s
        .courses
        .iter()
        .find(|v| v.course_id.as_deref() == Some("a"))
        .unwrap();
    assert_eq!(
        (c.completed_tasks, c.total_tasks, c.mastery),
        (1, 2, Some(0.8))
    );
    assert!(
        s.courses
            .iter()
            .find(|v| v.course_id.as_deref() == Some("b"))
            .unwrap()
            .mastery
            .is_none()
    );
}

#[test]
fn plan_progress_counts_mirrored_tasks_once_and_keeps_legacy_tasks_distinct() {
    let db = db();
    db.execute_batch(
        "INSERT INTO study_plan(id,title,course_id,created_at,updated_at)
            VALUES('p','Daily','a',1,1),('s','Sprint','a',1,1);
         INSERT INTO plan_daily_task(id,plan_id,course_id,stage,title,scheduled_date,completed,created_at,updated_at)
            VALUES('done','p','a','learn','done','2025-01-01',1,1,1),
                  ('copy','s','a','learn','done','2025-01-01',1,1,1),
                  ('todo','p','a','learn','todo','2025-01-01',0,1,1);
         INSERT INTO rs_task_slot(task_id,occurrence_key,minutes,manual,version)
            VALUES('done','todo',15,1,'v1'),('copy','todo',15,1,'v2');",
    ).unwrap();
    let progress = || {
        let s = summary(&db, &jan(), now()).unwrap();
        let c = s
            .courses
            .iter()
            .find(|c| c.course_id.as_deref() == Some("a"))
            .unwrap();
        (c.completed_tasks, c.total_tasks)
    };
    // The occurrence key intentionally equals an unrelated legacy task's ID.
    assert_eq!(progress(), (1, 2));
    db.execute("UPDATE plan_daily_task SET completed=0 WHERE id='copy'", [])
        .unwrap();
    assert_eq!(progress(), (1, 2));
    db.execute("UPDATE study_plan SET deleted_at=2 WHERE id='p'", [])
        .unwrap();
    assert_eq!(progress(), (0, 1));
}

#[test]
fn course_mastery_includes_standalone_topics_and_excludes_removed_card_sources() {
    let db = db();
    db.execute_batch(
        "INSERT INTO knowledge_point(id,course_id,title,created_at,updated_at)
            VALUES('k','implicit','Solo',1,1),('unseen','implicit','Other',1,1),('topic','a','Topic',1,1);
         INSERT INTO material(id,course_id,kind,title,file_path,sha256,parse_status,created_at,updated_at)
            VALUES('m','a','pdf','m','test','abc','ready',1,1);
         INSERT INTO flashcard(id,course_id,kp_id,material_id,front,back,created_at,updated_at)
            VALUES('f','a','topic','m','q','a',1,1);
         INSERT INTO review_card(id,course_id,flashcard_id,front,back,due_at,reps,stability,created_at,updated_at)
            VALUES('r','a','f','q','a',1,3,7,1,1);",
    ).unwrap();
    db.execute(
        "INSERT INTO learning_evidence(id,kp_id,source_kind,score,created_at)
        VALUES('e','k','transfer',0.8,?1)",
        [now()],
    )
    .unwrap();
    let scores = |course_id: Option<&str>| {
        let f = filter("2025-01-01", "2025-01-02", course_id);
        let s = summary(&db, &f, now()).unwrap();
        let score = |id: Option<&str>| {
            s.courses
                .iter()
                .find(|c| c.course_id.as_deref() == id)
                .unwrap()
                .mastery
        };
        (score(None), score(Some("a")))
    };
    assert_eq!(scores(None), (Some(0.8), Some(0.5)));
    assert_eq!(scores(Some("")), (Some(0.8), None));
    assert_eq!(scores(Some("a")), (None, Some(0.5)));
    db.execute("UPDATE material SET deleted_at=2 WHERE id='m'", [])
        .unwrap();
    assert_eq!(scores(None), (Some(0.8), None));
}

#[test]
fn partial_clear_splits_intersecting_segments_and_excludes_imports_without_deleting_business_data()
{
    let db = db();
    let t = utc("2025-01-01T00:00:00Z");
    segment(&db, "cross", Some("a"), t - MIN, t + DAY + MIN);
    segment(&db, "keep", Some("b"), t + HOUR, t + 2 * HOUR);
    event(&db, "e", "practice", "q", t);
    db.execute("INSERT INTO question(id,course_id,kind,stem,created_at,updated_at) VALUES('q','a','tf','test',1,1)",[]).unwrap();
    let f = filter("2025-01-01", "2025-01-01", Some("a"));
    assert_eq!(clear(&db, &f, now()).unwrap(), 2);
    assert_eq!(clear(&db, &f, now()).unwrap(), 0);
    let wide = filter("2024-12-31", "2025-01-02", None);
    assert_eq!(
        summary(&db, &wide, now()).unwrap().effective_ms,
        HOUR + 2 * MIN
    );
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM study_event WHERE deleted_at IS NOT NULL",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
    assert!(db.query_row("SELECT EXISTS(SELECT 1 FROM study_exclusion WHERE start_ms=?1 AND end_ms=?2 AND course_id='a')",params![t,t+DAY],|r|r.get::<_,bool>(0)).unwrap());
    clear(&db, &StudyFilter::default(), now()).unwrap();
    assert!(records(&db, &wide, 0, 100, now()).unwrap().is_empty());
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM question WHERE deleted_at IS NULL",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
}

#[test]
fn deleted_questions_and_courses_keep_history_but_no_live_link() {
    let db = db();
    db.execute("INSERT INTO question(id,course_id,kind,stem,created_at,updated_at) VALUES('q','a','tf','test',1,1)",[]).unwrap();
    event(&db, "e", "practice", "q", now());
    let r = records(&db, &jan(), 0, 100, now()).unwrap();
    assert_eq!(r.len(), 1);
    assert!(r[0].available);
    assert_eq!(r[0].entity_id.as_deref(), Some("q"));
    db.execute("UPDATE question SET deleted_at=2", []).unwrap();
    assert!(!records(&db, &jan(), 0, 100, now()).unwrap()[0].available);
    db.execute(
        "UPDATE course SET deleted_at=2,title='renamed' WHERE id='a'",
        [],
    )
    .unwrap();
    let s = summary(&db, &jan(), now()).unwrap();
    assert!(
        s.courses
            .iter()
            .any(|c| c.deleted && c.title == "A" && c.activity_count == 1)
    );
    let del = DeleteInput {
        record_type: "event".into(),
        id: "e".into(),
        expected_revision: 1,
    };
    delete(&db, &del, now()).unwrap();
    assert_eq!(summary(&db, &jan(), now()).unwrap().activity_count, 0);
}

#[test]
fn short_manual_time_does_not_create_an_activity_or_a_learning_day() {
    let db = db();
    let m = ManualInput {
        course_id: None,
        ..manual("09:00", "09:04")
    };
    save(&db, &m, now()).unwrap();
    let f = filter("2025-01-01", "2025-01-01", Some(""));
    let s = summary(&db, &f, now()).unwrap();
    assert_eq!(
        (s.effective_ms, s.activity_count, s.learning_days),
        (4 * MIN, 0, 0)
    );
    save(
        &db,
        &ManualInput {
            course_id: None,
            ..manual("09:03", "09:05")
        },
        now(),
    )
    .unwrap();
    let s = summary(&db, &f, now()).unwrap();
    assert_eq!(
        (s.effective_ms, s.activity_count, s.learning_days),
        (5 * MIN, 0, 1)
    );
    assert_eq!(
        (s.days[0].manual_raw_ms, s.days[0].manual_exclusive_ms),
        (6 * MIN, 5 * MIN)
    );
}

#[test]
fn partial_coverage_respects_disabled_gaps_and_adjacent_windows() {
    let db = db();
    let t = utc("2025-01-01T00:00:00Z");
    db.execute(
        "INSERT INTO study_coverage(start_ms,end_ms) VALUES(?1,?2),(?2,?3),(?4,NULL)",
        params![t, t + HOUR, t + DAY, t + DAY + MIN],
    )
    .unwrap();
    let s = summary(&db, &jan(), now()).unwrap();
    assert_eq!(
        s.days
            .iter()
            .map(|d| d.coverage.as_str())
            .collect::<Vec<_>>(),
        ["known", "partial", "future"]
    );
}

#[test]
fn record_links_point_to_live_plans_and_flashcards() {
    let db = db();
    db.execute_batch("INSERT INTO study_plan(id,title,course_id,created_at,updated_at) VALUES('p','P','a',1,1);
      INSERT INTO plan_daily_task(id,plan_id,course_id,stage,title,scheduled_date,completed,created_at,updated_at)
        VALUES('daily','p','a','learn','done','2025-01-01',1,1,1);
      INSERT INTO flashcard(id,course_id,front,back,created_at,updated_at) VALUES('flash','a','q','a',1,1);
      INSERT INTO review_card(id,course_id,flashcard_id,front,back,due_at,created_at,updated_at)
        VALUES ('card','a','flash','q','a',1,1,1);").unwrap();
    event(&db, "e1", "task", "daily", now() - 1);
    event(&db, "e2", "review", "card", now());
    db.execute_batch("UPDATE study_event SET entity_type=CASE kind WHEN 'task' THEN 'plan_daily_task' ELSE 'review_card' END;").unwrap();
    let rows = records(&db, &jan(), 0, 10, now()).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(
        (
            rows[0].entity_type.as_deref(),
            rows[0].entity_id.as_deref(),
            rows[0].available
        ),
        (Some("flashcard"), Some("flash"), true)
    );
    assert_eq!(
        (
            rows[1].entity_type.as_deref(),
            rows[1].entity_id.as_deref(),
            rows[1].available
        ),
        (Some("plan"), Some("p"), true)
    );
}

#[test]
fn skipped_civil_day_does_not_return_or_split_a_neighboring_record() {
    let db = db();
    db.execute("UPDATE study_settings SET timezone='Pacific/Apia'", [])
        .unwrap();
    let transition = utc("2011-12-30T10:00:00Z");
    segment(&db, "midnight", None, transition - MIN, transition + MIN);
    let skipped = filter("2011-12-30", "2011-12-30", None);
    assert!(records(&db, &skipped, 0, 10, now()).unwrap().is_empty());
    assert_eq!(clear(&db, &skipped, now()).unwrap(), 0);
    let around = filter("2011-12-29", "2011-12-31", None);
    let rows = records(&db, &around, 0, 10, now()).unwrap();
    assert_eq!((rows.len(), rows[0].effective_ms), (1, 2 * MIN));
    let s = summary(&db, &around, now()).unwrap();
    assert_eq!(
        s.days.iter().map(|d| d.effective_ms).collect::<Vec<_>>(),
        [MIN, 0, MIN]
    );
}

#[test]
fn stale_review_material_invalidates_navigation_but_preserves_the_event() {
    let db = db();
    db.execute_batch("INSERT INTO material(id,course_id,kind,title,file_path,sha256,parse_status,created_at,updated_at)
        VALUES('m','a','pdf','m','test','abc','ready',1,1);
      INSERT INTO flashcard(id,course_id,front,back,material_id,created_at,updated_at) VALUES('flash','a','q','a','m',1,1);
      INSERT INTO review_card(id,course_id,flashcard_id,front,back,due_at,created_at,updated_at)
        VALUES ('card','a','flash','q','a',1,1,1);").unwrap();
    event(&db, "review", "review", "card", now());
    db.execute_batch(
        "UPDATE study_event SET entity_type='review_card';
        UPDATE material SET deleted_at=2;",
    )
    .unwrap();
    assert!(!records(&db, &jan(), 0, 10, now()).unwrap()[0].available);
    assert_eq!(summary(&db, &jan(), now()).unwrap().reviews, 1);
}

#[test]
fn rollback_never_credits_future_manual_time_in_daily_totals() {
    let db = db();
    let m = manual("10:00", "11:00");
    save(&db, &m, now()).unwrap();
    let earlier = utc("2025-01-01T10:15:00Z");
    let s = summary(&db, &jan(), earlier).unwrap();
    assert_eq!(
        (s.effective_ms, s.days[0].manual_raw_ms),
        (15 * MIN, 15 * MIN)
    );
    let rows = records(&db, &jan(), 0, 10, earlier).unwrap();
    assert_eq!(
        (rows[0].effective_ms, rows[0].end_ms - rows[0].start_ms),
        (15 * MIN, HOUR)
    );
}

#[test]
fn on_disk_reopen_keeps_manual_receipts_and_deleted_events() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("isolated.sqlite");
    let m = ManualInput {
        course_id: None,
        ..manual("08:30", "09:00")
    };
    let first_id = {
        let db = crate::db::open_db(&file).unwrap();
        db.execute("UPDATE study_settings SET timezone='UTC'", [])
            .unwrap();
        event(&db, "attempt", "practice", "q", now());
        delete(
            &db,
            &DeleteInput {
                record_type: "event".into(),
                id: "attempt".into(),
                expected_revision: 1,
            },
            now(),
        )
        .unwrap();
        save(&db, &m, now()).unwrap()
    };
    let db = crate::db::open_db(&file).unwrap();
    assert_eq!(save(&db, &m, now()).unwrap(), first_id);
    let s = summary(&db, &jan(), now()).unwrap();
    assert_eq!(
        (s.effective_ms, s.activity_count, s.days[0].manual_raw_ms),
        (30 * MIN, 0, 30 * MIN)
    );
    let affected=db.execute("INSERT OR IGNORE INTO study_event(id,kind,entity_type,entity_id,occurrence_id,happened_at)
         VALUES('reimport','practice','question','q','attempt',?1)",[now()]).unwrap();
    assert_eq!(affected, 0);
}

#[test]
fn manual_edits_never_truncate_existing_cross_day_or_repeated_local_time() {
    for (zone, day, start, end, new_start, new_end) in [
        (
            "Asia/Shanghai",
            "2025-01-01",
            "15:30",
            "16:30",
            "23:30",
            "24:00",
        ),
        (
            "America/New_York",
            "2024-11-03",
            "05:10",
            "06:50",
            "01:10",
            "01:50",
        ),
    ] {
        let db = db();
        let original = ManualInput {
            day: day.into(),
            ..manual(start, end)
        };
        let id = save(&db, &original, now()).unwrap();
        db.execute("UPDATE study_settings SET timezone=?1", [zone])
            .unwrap();
        let edit = ManualInput {
            day: day.into(),
            timezone: zone.into(),
            id: Some(id),
            expected_revision: Some(1),
            client_request_id: "edit".into(),
            note: Some("new".into()),
            ..manual(new_start, new_end)
        };
        assert_eq!(
            preview(&db, &edit, now()).unwrap_err().code,
            "study_cross_day"
        );
        assert_eq!(save(&db, &edit, now()).unwrap_err().code, "study_cross_day");
        let stored = db
            .query_row("SELECT revision,note FROM study_segment", [], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
            })
            .unwrap();
        assert_eq!(stored, (1, "温习".into()));
    }
    let db = db();
    let original = manual("23:30", "24:00");
    let id = save(&db, &original, now()).unwrap();
    let edit = ManualInput {
        id: Some(id),
        expected_revision: Some(1),
        client_request_id: "edit".into(),
        ..original
    };
    assert_eq!(preview(&db, &edit, now()).unwrap().raw_ms, 30 * MIN);
}

fn timed_segment(db: &Connection, session: &str, kind: &str, entity: &str, start: i64, end: i64) {
    db.execute("INSERT INTO study_session(id,owner,generation,entity_id,kind,state,started_at,last_at,active_at,monotonic_ms,run_id,material_id)
        VALUES(?1,?1,1,?2,?3,'ended',?4,?5,?4,?5-?4,'test',CASE WHEN ?3='read' THEN ?2 END)",params![session,entity,kind,start,end]).unwrap();
    db.execute("INSERT INTO study_segment(id,session_id,kind,start_ms,end_ms,timezone,source,request_id,created_at,updated_at)
        VALUES(?1,?1,?2,?3,?4,'UTC',CASE WHEN ?2='focus' THEN 'confirmed_focus' ELSE 'auto' END,?1,?3,?4)",params![session,kind,start,end]).unwrap();
}

fn delete_segment(db: &Connection, id: &str) {
    delete(
        db,
        &DeleteInput {
            record_type: "segment".into(),
            id: id.into(),
            expected_revision: 1,
        },
        now(),
    )
    .unwrap();
}

#[test]
fn deleting_last_read_segment_tombstones_its_activity_only() {
    let db = db();
    timed_segment(&db, "s", "read", "m", now() - 5 * MIN, now());
    db.execute(
        "INSERT INTO study_event(id,kind,entity_type,entity_id,occurrence_id,happened_at)
        VALUES('read','read','material','m','s',?1)",
        [now()],
    )
    .unwrap();
    event(&db, "business", "practice", "q", now() - DAY);
    delete_segment(&db, "s");
    delete_segment(&db, "s");
    let s = summary(&db, &jan(), now()).unwrap();
    assert_eq!(
        (
            s.effective_ms,
            s.learning_days,
            s.activity_count,
            s.attempts
        ),
        (0, 1, 1, 1)
    );
    assert_eq!(
        db.query_row(
            "SELECT revision FROM study_event WHERE id='read' AND deleted_at IS NOT NULL",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        2
    );
    assert_eq!(db.execute("INSERT OR IGNORE INTO study_event(id,kind,entity_type,entity_id,occurrence_id,happened_at)
        VALUES('retry','read','material','m','s',?1)",[now()]).unwrap(),0);
}

#[test]
fn clearing_previous_day_rechecks_read_threshold_on_surviving_time() {
    let midnight = utc("2025-01-02T00:00:00Z");
    for duration in [4 * MIN, 5 * MIN, 6 * MIN] {
        let db = db();
        timed_segment(
            &db,
            "s",
            "read",
            "m",
            midnight - 2 * MIN,
            midnight + duration,
        );
        db.execute(
            "INSERT INTO study_event(id,kind,entity_type,entity_id,occurrence_id,happened_at)
            VALUES('e','read','material','m','s',?1)",
            [midnight + 3 * MIN],
        )
        .unwrap();
        clear(&db, &filter("2025-01-01", "2025-01-01", None), now()).unwrap();
        let s = summary(&db, &jan(), now()).unwrap();
        assert_eq!(s.effective_ms, duration);
        if duration < 5 * MIN {
            assert_eq!((s.activity_count, s.learning_days), (0, 0));
        } else {
            assert_eq!((s.activity_count, s.learning_days), (1, 1));
            let ts = db
                .query_row(
                    "SELECT happened_at FROM study_event WHERE id='e'",
                    [],
                    |r| r.get::<_, i64>(0),
                )
                .unwrap();
            assert_eq!(ts, midnight + 5 * MIN);
        }
    }
}

#[test]
fn focus_revalidation_uses_one_timer_across_owners_and_ignores_other_timers() {
    let db = db();
    let t = now() - 5 * MIN;
    timed_segment(&db, "w1", "focus", "timer", t, t + MIN);
    timed_segment(&db, "w2", "focus", "timer", t + MIN, t + 2 * MIN);
    timed_segment(&db, "w3", "focus", "else", t + 2 * MIN, t + 3 * MIN);
    db.execute(
        "INSERT INTO study_event(id,kind,entity_type,entity_id,occurrence_id,happened_at)
        VALUES('f1','focus','focus','timer','timer',?1),('f2','focus','focus','else','else',?2)",
        params![t + 2 * MIN, t + 3 * MIN],
    )
    .unwrap();
    delete_segment(&db, "w1");
    assert_eq!(summary(&db, &jan(), now()).unwrap().focuses, 2);
    delete_segment(&db, "w2");
    assert_eq!(summary(&db, &jan(), now()).unwrap().focuses, 1);
    assert_eq!(
        db.query_row(
            "SELECT id FROM study_event WHERE deleted_at IS NULL",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "f2"
    );
}

#[test]
fn full_year_with_10950_segments_keeps_daily_totals_and_page_boundaries() {
    let mut db = db();
    let first = utc("2025-01-01T00:00:00Z");
    let cutoff = first + 365 * DAY - 1;
    let year = filter("2025-01-01", "2025-12-31", None);
    let tx = db.transaction().unwrap();
    for day in 0..365 {
        for slot in 0..30 {
            let start = first + day * DAY + slot * 2 * MIN;
            let course = if slot % 2 == 0 { "a" } else { "b" };
            segment(
                &tx,
                &format!("day-{day}-{slot}"),
                Some(course),
                start,
                start + MIN,
            );
        }
    }
    tx.commit().unwrap();
    let started = std::time::Instant::now();
    let stats = summary(&db, &year, cutoff).unwrap();
    let elapsed = started.elapsed();
    assert_eq!(stats.days.len(), 365);
    assert!(stats.days.iter().all(|d| d.effective_ms == 30 * MIN));
    assert_eq!((stats.learning_days, stats.streak), (365, 365));
    assert_eq!(stats.effective_ms, 10950 * MIN);
    for id in ["a", "b"] {
        let course = stats
            .courses
            .iter()
            .find(|c| c.course_id.as_deref() == Some(id))
            .unwrap();
        assert_eq!(course.effective_ms, 5475 * MIN);
    }
    let started = std::time::Instant::now();
    let tail = records(&db, &year, 10900, 100, cutoff).unwrap();
    eprintln!(
        "10950 segments, summary {elapsed:?}, last page {:?}",
        started.elapsed()
    );
    assert_eq!(tail.len(), 50);
    assert_eq!(tail.last().unwrap().start_ms, first);
}
