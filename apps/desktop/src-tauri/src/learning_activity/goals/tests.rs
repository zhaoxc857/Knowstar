use super::*;
use crate::db::open_memory;
use chrono::DateTime;
use rusqlite::params;

const MINUTE: i64 = 60_000;
const DAY: i64 = 1440 * MINUTE;

fn instant(raw: &str) -> i64 {
    DateTime::parse_from_rfc3339(raw)
        .unwrap()
        .timestamp_millis()
}
fn date_scope(from: &str, to: &str, course: Option<&str>) -> StudyFilter {
    StudyFilter {
        from: Some(from.into()),
        to: Some(to.into()),
        course_id: course.map(str::to_owned),
    }
}
fn prefs(enabled: bool, achievements: bool) -> GoalSettings {
    GoalSettings {
        enabled,
        achievements,
        weekly_minutes: 150,
        weekly_days: 3,
    }
}
fn workspace() -> Connection {
    let db = open_memory().unwrap();
    db.execute_batch(
        "UPDATE study_settings SET timezone='UTC';
        INSERT INTO course(id,title,created_at,updated_at) VALUES ('a','A',1,1),('b','B',1,1);",
    )
    .unwrap();
    db
}
fn segment(db: &Connection, id: &str, course: Option<&str>, start: i64, duration: i64) {
    db.execute("INSERT INTO study_segment(id,course_id,start_ms,end_ms,timezone,kind,source,created_at,updated_at,request_id)
        VALUES(?1,?2,?3,?4,'UTC','practice','user_reported',?3,?4,?1)",
        params![id,course,start,start+duration]).unwrap();
}
fn event(db: &Connection, id: &str, kind: &str, when: i64) {
    db.execute(
        "INSERT INTO study_event(id,kind,entity_type,entity_id,occurrence_id,course_id,happened_at)
       VALUES(?1,?2,?2,?1,?1,'a',?3)",
        params![id, kind, when],
    )
    .unwrap();
}

#[test]
fn defaults_are_opt_in_and_invalid_edits_leave_existing_private_preferences_untouched() {
    let db = workspace();
    let other = workspace();
    assert_eq!(get(&db).unwrap(), prefs(false, false));
    for (minutes, days) in [(5, 1), (10080, 7)] {
        let input = GoalSettings {
            weekly_minutes: minutes,
            weekly_days: days,
            ..prefs(true, false)
        };
        assert_eq!(save(&db, &input, 123).unwrap(), input);
        assert_eq!(get(&db).unwrap(), input);
    }
    let saved = get(&db).unwrap();
    for (minutes, days) in [(4, 1), (10081, 1), (5, 0), (5, 8), (-1, 4)] {
        let invalid = GoalSettings {
            weekly_minutes: minutes,
            weekly_days: days,
            ..prefs(false, true)
        };
        assert_eq!(save(&db, &invalid, 124).unwrap_err().code, "study_invalid");
        assert_eq!(get(&db).unwrap(), saved);
    }
    assert_eq!(get(&other).unwrap(), prefs(false, false));
}

#[test]
fn week_respects_reporting_zone_course_year_boundary_and_deduplicated_minutes() {
    let db = workspace();
    db.execute("UPDATE study_settings SET timezone='Asia/Shanghai'", [])
        .unwrap();
    let monday = instant("2024-12-29T16:00:00Z"); // 2024-12-30 00:00 local
    let now = instant("2025-01-01T16:01:00Z"); // Thursday local
    segment(
        &db,
        "previous",
        Some("a"),
        monday - 15 * MINUTE,
        15 * MINUTE,
    );
    segment(&db, "first", Some("a"), monday, 55 * MINUTE);
    segment(&db, "overlap", Some("a"), monday + 45 * MINUTE, 15 * MINUTE);
    segment(&db, "short", Some("a"), monday + DAY, 5 * MINUTE - 1);
    event(&db, "real", "practice", monday + 2 * DAY);
    segment(&db, "other", Some("b"), monday + 70 * MINUTE, 300 * MINUTE);
    segment(
        &db,
        "unclassified",
        None,
        monday + DAY + 60 * MINUTE,
        10 * MINUTE,
    );
    let selected = date_scope("2025-01-01", "2025-12-31", Some("a"));
    let hidden = progress(&db, &selected, now).unwrap();
    assert_eq!((hidden.effective_ms, hidden.learning_days), (0, 0));
    assert!(hidden.badges.is_empty());
    save(&db, &prefs(true, false), now).unwrap();
    let week = progress(&db, &selected, now).unwrap();
    assert_eq!(
        (week.week_start.as_str(), week.week_end.as_str()),
        ("2024-12-30", "2025-01-05")
    );
    assert_eq!(
        (week.effective_ms, week.learning_days),
        (65 * MINUTE - 1, 2)
    );
    assert!(week.badges.is_empty());
    let unclassified =
        progress(&db, &date_scope("2025-01-01", "2025-12-31", Some("")), now).unwrap();
    assert_eq!(
        (unclassified.effective_ms, unclassified.learning_days),
        (10 * MINUTE, 1)
    );
}

#[test]
fn historical_goal_uses_selected_week_even_at_a_dst_boundary() {
    let db = workspace();
    db.execute("UPDATE study_settings SET timezone='America/New_York'", [])
        .unwrap();
    let now = instant("2025-07-15T16:00:00Z");
    save(&db, &prefs(true, true), now).unwrap();
    let spring = instant("2025-03-09T05:00:00Z");
    segment(&db, "dst", Some("a"), spring, DAY);
    let result = progress(&db, &date_scope("2025-03-09", "2025-03-09", None), now).unwrap();
    assert_eq!(
        (result.week_start.as_str(), result.week_end.as_str()),
        ("2025-03-03", "2025-03-09")
    );
    assert_eq!(result.effective_ms, 23 * 60 * MINUTE);
    assert_eq!(result.learning_days, 1);
    assert_eq!(result.badges, ["first_day", "ten_hours"]);
    assert!(progress(&db, &date_scope("2025-02-30", "2025-03-01", None), now).is_err());
}

#[test]
fn historical_week_stops_at_selected_day_and_underlying_record_deletions_take_effect() {
    let db = workspace();
    let monday = instant("2025-02-03T01:00:00Z");
    let now = monday + 28 * DAY;
    let period = date_scope("2025-01-01", "2025-02-05", Some("a"));
    segment(&db, "monday", Some("a"), monday, 6 * MINUTE);
    segment(&db, "thursday", Some("a"), monday + 3 * DAY, 300 * MINUTE);
    event(&db, "wednesday", "task", monday + 2 * DAY);
    save(&db, &prefs(true, true), now).unwrap();
    let both = progress(&db, &period, now).unwrap();
    assert_eq!((both.effective_ms, both.learning_days), (6 * MINUTE, 2));
    assert_eq!(
        (both.week_start.as_str(), both.week_end.as_str()),
        ("2025-02-03", "2025-02-09")
    );
    assert_eq!(both.badges, ["first_day"]);
    save(&db, &prefs(true, false), now).unwrap();
    let goal_only = progress(&db, &period, now).unwrap();
    assert_eq!(
        (goal_only.effective_ms, goal_only.learning_days),
        (6 * MINUTE, 2)
    );
    assert!(goal_only.badges.is_empty());
    db.execute("UPDATE study_event SET deleted_at=2", [])
        .unwrap();
    db.execute(
        "UPDATE study_segment SET deleted_at=2 WHERE id='monday'",
        [],
    )
    .unwrap();
    let cleared = progress(&db, &period, now).unwrap();
    assert_eq!((cleared.effective_ms, cleared.learning_days), (0, 0));
}

#[test]
fn thresholds_depend_on_distinct_period_facts_and_revocation_removes_badges() {
    let db = workspace();
    let from = instant("2025-04-01T00:00:00Z");
    let now = from + 10 * DAY;
    let period = date_scope("2025-04-01", "2025-04-05", Some("a"));
    save(&db, &prefs(false, true), now).unwrap();
    segment(&db, "long", Some("a"), from, 600 * MINUTE - 1);
    segment(&db, "duplicate", Some("a"), from, 500 * MINUTE);
    segment(&db, "different", Some("b"), from + DAY, 900 * MINUTE);
    event(&db, "outside", "review", from - 1);
    for (kind, n) in [("review", 9), ("practice", 9), ("focus", 4)] {
        for i in 0..n {
            event(&db, &format!("{kind}-{i}"), kind, from + (i % 4) * DAY);
        }
    }
    let below = progress(&db, &period, now).unwrap();
    assert_eq!(below.badges, ["first_day"]);
    assert_eq!((below.effective_ms, below.learning_days), (0, 0));
    segment(&db, "one-ms", Some("a"), from + 600 * MINUTE, 1);
    for kind in ["review", "practice", "focus"] {
        event(&db, &format!("latest-{kind}"), kind, from + 4 * DAY);
    }
    let all = progress(&db, &period, now).unwrap();
    assert_eq!(
        all.badges,
        [
            "first_day",
            "five_days",
            "review_ten",
            "practice_ten",
            "focus_five",
            "ten_hours"
        ]
    );
    db.execute_batch(
        "UPDATE study_event SET deleted_at=1 WHERE id LIKE 'latest-%';
                      UPDATE study_segment SET deleted_at=1 WHERE id='one-ms';",
    )
    .unwrap();
    assert_eq!(progress(&db, &period, now).unwrap(), below);
    assert_eq!(
        db.query_row("SELECT count(*) FROM study_event", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        26
    );
    assert!(
        progress(&db, &date_scope("2025-04-07", "2025-04-09", None), now)
            .unwrap()
            .badges
            .is_empty()
    );
}
