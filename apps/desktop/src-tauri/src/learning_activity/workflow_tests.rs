//! Native file-backed test. The reader clock is driven deterministically at
//! real checkpoint cadence, using the same migration and query paths as IPC.
use super::{exports, profile, sessions, settings, stats, types::*};
use crate::{backup::snapshot, db};
use chrono::DateTime;

#[test]
fn live_reader_heatmap_manual_relaunch_restore_export_and_clear() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("workspace");
    let path = root.join("knowstar.db");
    let c = db::open_db(&path).unwrap();
    let at = DateTime::parse_from_rfc3339("2024-02-29T08:00:00Z")
        .unwrap()
        .timestamp_millis();
    let now = at + 4 * 3_600_000;
    c.execute_batch("UPDATE study_settings SET timezone='UTC',started_at=0;
        UPDATE study_coverage SET start_ms=0;
        INSERT INTO course(id,title,created_at,updated_at) VALUES('course','=local',1,1);
        INSERT INTO material(id,course_id,kind,title,file_path,sha256,parse_status,created_at,updated_at)
        VALUES('pdf','course','pdf','Fixture','temporary','hash','ready',1,1);
        INSERT INTO wa_notification(day,kind,created_at) VALUES ('today','lesson',1);").unwrap();
    let mut pulse = StudyPulse {
        action: "start".into(),
        kind: "read".into(),
        session_id: uuid::Uuid::new_v4().to_string(),
        material_id: Some("pdf".into()),
        entity_id: Some("pdf".into()),
        active: true,
        ..Default::default()
    };
    for n in 0..=120 {
        pulse.action = match n {
            0 => "start",
            120 => "end",
            _ => "beat",
        }
        .into();
        sessions::pulse(&c, &pulse, "main", at + n * 20_000, n * 20_000).unwrap();
    }
    let day = Some("2024-02-29".to_string());
    let filter = StudyFilter {
        from: day.clone(),
        to: day,
        course_id: Some("course".into()),
    };
    let sum = stats::summary(&c, &filter, now).unwrap();
    assert_eq!(
        (
            sum.days[0].time_level,
            sum.days[0].activity_count,
            sum.effective_ms
        ),
        (2, 1, 2_400_000)
    );
    let input = ManualInput {
        day: "2024-02-29".into(),
        start: "08:30".into(),
        end: "09:00".into(),
        timezone: "UTC".into(),
        kind: "other".into(),
        client_request_id: uuid::Uuid::new_v4().to_string(),
        course_id: filter.course_id.clone(),
        note: Some("=secret+1".into()),
        ..Default::default()
    };
    let preview = stats::preview(&c, &input, now).unwrap();
    assert_eq!((preview.added_ms, preview.raw_ms), (1_200_000, 1_800_000));
    let id = stats::save(&c, &input, now).unwrap();
    let snapshot = dir.path().join("copy.db");
    profile::save(
        &c,
        &ProfileInput {
            nickname: "Local".into(),
            signature: "PRIVATE".into(),
            ..Default::default()
        },
        now,
    )
    .unwrap();
    snapshot::backup_sqlite_to_file(&c, &snapshot).unwrap();
    drop(c);
    let mut c = db::open_db(&path).unwrap();
    sessions::interrupt(&c).unwrap();
    let s = stats::summary(&c, &filter, now).unwrap();
    assert_eq!(s.effective_ms, 3_600_000);
    assert_eq!(s.days[0].manual_exclusive_ms, 1_200_000);
    let rows = stats::records(&c, &filter, 0, 100, now).unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows.iter().map(|r| r.effective_ms).sum::<i64>(), 3_600_000);
    for format in ["csv", "json"] {
        let dest = dir.path().join(format!("out.{format}"));
        exports::write(&c, &root, &dest, &filter, format, false, now).unwrap();
        let result = std::fs::read_to_string(&dest).unwrap();
        assert!(result.contains("2024-02-29") && result.contains("user_reported"));
        assert!(!result.contains("secret") && !result.contains("PRIVATE"));
        if format == "json" {
            let data: serde_json::Value = serde_json::from_str(&result).unwrap();
            assert_eq!(data["summary"]["effectiveMs"], 3_600_000);
        }
        exports::write(&c, &root, &dest, &filter, format, true, now).unwrap();
        let shared = std::fs::read_to_string(&dest).unwrap();
        assert!(shared.contains("secret"));
        if format == "csv" {
            assert!(shared.contains("'=secret+1") && shared.contains("'=local"));
        }
    }
    assert!(
        exports::write(
            &c,
            &root,
            &root.join("hidden.json"),
            &filter,
            "json",
            true,
            now
        )
        .is_err()
    );
    stats::delete(
        &c,
        &DeleteInput {
            id,
            record_type: "segment".into(),
            expected_revision: 1,
        },
        now,
    )
    .unwrap();
    assert_eq!(
        stats::summary(&c, &filter, now).unwrap().effective_ms,
        2_400_000
    );
    stats::clear(&c, &filter, now).unwrap();
    assert_eq!(stats::summary(&c, &filter, now).unwrap().activity_count, 0);
    snapshot::restore_sqlite_from_file(&snapshot, &mut c).unwrap();
    assert_eq!(
        stats::summary(&c, &filter, now).unwrap().effective_ms,
        3_600_000
    );
    assert_eq!(settings::get(&c, 1).unwrap().timezone, "UTC");
    assert_eq!(
        c.query_row("SELECT count(*) FROM wa_notification", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
}
