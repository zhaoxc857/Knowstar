use super::{profile, sessions, settings, types::*};
use crate::{backup::snapshot, db};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use image::{DynamicImage, ImageFormat};
use rusqlite::Connection;
use std::io::Cursor;

fn image_input(format: ImageFormat, mime: &str) -> String {
    let mut out = Cursor::new(Vec::new());
    DynamicImage::new_rgb8(850, 600)
        .write_to(&mut out, format)
        .unwrap();
    format!(
        "data:image/{mime};base64,{}",
        STANDARD.encode(out.into_inner())
    )
}

#[test]
fn private_profile_crop_revision_reopen_and_restore() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("workspace.sqlite");
    let backup = dir.path().join("backup.sqlite");
    let c = db::open_db(&path).unwrap();
    let original = profile::get(&c).unwrap();
    let mut edit = ProfileInput {
        nickname: " 星光🌟 ".into(),
        signature: "<b>纯文本</b>".into(),
        avatar: Some(image_input(ImageFormat::Jpeg, "jpeg")),
        ..Default::default()
    };
    let saved = profile::save(&c, &edit, db::now_millis()).unwrap();
    assert_eq!(saved.nickname, "星光🌟");
    assert_eq!(saved.revision, 1);
    assert_eq!(saved.workspace_id, original.workspace_id);
    let png = STANDARD
        .decode(
            saved
                .avatar
                .as_ref()
                .unwrap()
                .strip_prefix("data:image/png;base64,")
                .unwrap(),
        )
        .unwrap();
    let img = image::load_from_memory(&png).unwrap();
    assert_eq!((img.width(), img.height()), (512, 512));
    assert_eq!(profile::save(&c, &edit, 0).unwrap_err().code, "study_stale");
    drop(c);
    let mut c = db::open_db(&path).unwrap();
    assert_eq!(profile::get(&c).unwrap().avatar, saved.avatar);
    snapshot::backup_sqlite_to_file(&c, &backup).unwrap();
    edit.avatar = None;
    edit.expected_revision = 1;
    assert!(
        profile::save(&c, &edit, db::now_millis())
            .unwrap()
            .avatar
            .is_none()
    );
    snapshot::restore_sqlite_from_file(&backup, &mut c).unwrap();
    assert_eq!(profile::get(&c).unwrap().avatar, saved.avatar);
}

#[test]
fn bad_inputs_and_cancelled_previews_do_not_change_profile() {
    let c = db::open_memory().unwrap();
    for name in [" ".into(), "🚀".repeat(25), "X\nY".into()] {
        assert!(
            profile::save(
                &c,
                &ProfileInput {
                    nickname: name,
                    ..Default::default()
                },
                0
            )
            .is_err()
        );
    }
    for invalid in [
        "https://example.org".into(),
        "../test.png".into(),
        "data:image/svg+xml;base64,PHN2Zz4=".into(),
        image_input(ImageFormat::Png, "jpeg"),
        "data:image/png;base64,".to_owned() + &"a".repeat(7_000_000),
    ] {
        assert!(profile::prepare(&invalid).is_err());
    }
    assert!(profile::prepare(&image_input(ImageFormat::WebP, "webp")).is_ok());
    assert_eq!(profile::get(&c).unwrap().revision, 0);
}

fn fixture() -> (Connection, StudyPulse) {
    let c = db::open_memory().unwrap();
    c.execute_batch("INSERT INTO course(id,title,created_at,updated_at) VALUES('c','Course',0,0),('d','Other',1,1);
        INSERT INTO material(id,course_id,kind,title,file_path,sha256,parse_status,created_at,updated_at)
        VALUES('m','c','pdf','PDF','fixture','sha','ready',0,0);").unwrap();
    (
        c,
        StudyPulse {
            session_id: uuid::Uuid::new_v4().to_string(),
            active: true,
            action: "start".into(),
            kind: "read".into(),
            course_id: Some("c".into()),
            material_id: Some("m".into()),
            entity_id: Some("m".into()),
            generation: 1,
        },
    )
}

fn ms(c: &Connection) -> i64 {
    c.query_row(
        "SELECT coalesce(sum(end_ms-start_ms),0) FROM study_segment WHERE deleted_at IS NULL",
        [],
        |r| r.get(0),
    )
    .unwrap()
}

#[test]
fn note_time_follows_moved_material_while_preserving_prior_segments() {
    let (c, mut p) = fixture();
    c.execute_batch(
        "INSERT INTO learning_quick_note(id,material_id,material_title_snapshot,material_sha256,
        course_id,course_title_snapshot,title,body_markdown,revision,created_at,updated_at)
        VALUES('n','m','PDF','sha','c','Course','Note','Body',1,0,0)",
    )
    .unwrap();
    p.kind = "note".into();
    p.entity_id = Some("n".into());
    p.course_id = None;
    assert!(sessions::pulse(&c, &p, "main", 1000, 0).unwrap());
    p.action = "end".into();
    sessions::pulse(&c, &p, "main", 21_000, 20_000).unwrap();

    c.execute("UPDATE material SET course_id='d' WHERE id='m'", [])
        .unwrap();
    p.session_id = uuid::Uuid::new_v4().to_string();
    p.action = "start".into();
    p.course_id = Some("c".into());
    assert!(sessions::pulse(&c, &p, "main", 31_000, 30_000).is_err());
    p.course_id = None;
    assert!(sessions::pulse(&c, &p, "main", 31_000, 30_000).unwrap());
    p.action = "end".into();
    sessions::pulse(&c, &p, "main", 41_000, 40_000).unwrap();
    let mut stmt = c
        .prepare(
            "SELECT course_id,course_title,end_ms-start_ms FROM study_segment
        WHERE kind='note' AND material_id='m' ORDER BY start_ms",
        )
        .unwrap();
    let segments = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(
        segments,
        [
            ("c".into(), "Course".into(), 20_000),
            ("d".into(), "Other".into(), 10_000)
        ]
    );
}

#[test]
fn idle_cap_reader_event_crash_restart_and_owner_isolation() {
    let (c, mut p) = fixture();
    assert!(sessions::pulse(&c, &p, "main", 1000, 0).unwrap());
    p.action = "beat".into();
    p.active = false;
    assert!(!sessions::pulse(&c, &p, "other", 21_000, 20_000).unwrap());
    for n in 1..=15 {
        sessions::pulse(&c, &p, "main", 1000 + n * 20_000, n * 20_000).unwrap();
    }
    assert!(!sessions::pulse(&c, &p, "main", 321_000, 320_000).unwrap());
    assert_eq!(ms(&c), 300_000);
    assert_eq!(
        c.query_row(
            "SELECT count(*) FROM study_event WHERE kind='read'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
    p.action = "start".into();
    p.active = true;
    assert!(sessions::pulse(&c, &p, "main", 450_000, 449_000).unwrap());
    p.action = "beat".into();
    sessions::pulse(&c, &p, "main", 470_000, 469_000).unwrap();
    sessions::interrupt(&c).unwrap();
    assert!(!sessions::pulse(&c, &p, "main", 480_000, 479_000).unwrap());
    assert_eq!(ms(&c), 320_000);
}

#[test]
fn wrong_context_clock_jumps_sleep_and_disabled_capture_add_nothing() {
    for (wall, tick) in [(500, 20_000), (150_000, 20_000), (500_000, 499_000)] {
        let (c, mut p) = fixture();
        p.course_id = Some("d".into());
        assert!(sessions::pulse(&c, &p, "main", 1000, 0).is_err());
        p.course_id = Some("c".into());
        sessions::pulse(&c, &p, "main", 1000, 0).unwrap();
        p.action = "beat".into();
        assert!(!sessions::pulse(&c, &p, "main", wall, tick).unwrap());
        let mut opt = settings::get(&c, 1).unwrap();
        opt.enabled = false;
        settings::update(&c, &opt, opt.started_at + 1).unwrap();
        p.action = "start".into();
        assert!(!sessions::pulse(&c, &p, "main", 2000, 1000).unwrap());
        assert_eq!(ms(&c), 0);
    }
}

#[test]
fn focus_pause_resume_and_retry_counts_one_real_completion() {
    let (c, mut p) = fixture();
    p.kind = "focus".into();
    p.material_id = None;
    p.course_id = None;
    p.entity_id = Some(uuid::Uuid::new_v4().to_string());
    for (action, t) in [
        ("start", 0),
        ("pause", 20_000),
        ("start", 50_000),
        ("beat", 70_000),
        ("complete", 90_000),
        ("complete", 90_000),
    ] {
        p.action = action.into();
        sessions::pulse(&c, &p, "main", 1000 + t, t).unwrap();
    }
    assert_eq!(ms(&c), 60_000);
    assert_eq!(
        c.query_row(
            "SELECT count(*) FROM study_event WHERE kind='focus'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
}

#[test]
fn foreground_handoff_drops_stale_beats_and_cannot_reopen_an_ended_session() {
    let (c, mut reader) = fixture();
    sessions::pulse(&c, &reader, "main", 1000, 0).unwrap();
    reader.action = "beat".into();
    sessions::pulse(&c, &reader, "main", 21000, 20000).unwrap();
    let mut note = reader.clone();
    note.action = "start".into();
    note.kind = "note".into();
    note.entity_id = None;
    note.session_id = uuid::Uuid::new_v4().to_string();
    assert!(sessions::pulse(&c, &note, "floating", 21000, 20000).unwrap());
    assert!(!sessions::pulse(&c, &reader, "main", 41000, 40000).unwrap());
    note.action = "end".into();
    sessions::pulse(&c, &note, "floating", 41000, 40000).unwrap();
    note.action = "start".into();
    assert!(!sessions::pulse(&c, &note, "floating", 42000, 41000).unwrap());
    assert_eq!(ms(&c), 40000);
}

#[test]
fn lock_interrupts_at_checkpoint_and_requires_a_new_foreground_signal() {
    let (c, mut p) = fixture();
    sessions::pulse(&c, &p, "main", 1000, 0).unwrap();
    p.action = "beat".into();
    sessions::pulse(&c, &p, "main", 21000, 20000).unwrap();
    sessions::interrupt(&c).unwrap();
    assert!(!sessions::pulse(&c, &p, "main", 41000, 40000).unwrap());
    assert_eq!(ms(&c), 20000);
}
