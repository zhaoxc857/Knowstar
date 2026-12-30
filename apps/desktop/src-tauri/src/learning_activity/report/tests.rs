use super::*;
use crate::learning_activity::{stats, types::*};
#[test]
fn private_readable_report_escapes_course_text_and_omits_other_courses_and_notes() {
    let c = crate::db::open_memory().unwrap();
    c.execute_batch(
        "INSERT INTO course(id,title,created_at,updated_at)
        VALUES('a','<script>x</script>',1,1),('b','Hidden course',1,1);
        UPDATE study_settings SET timezone='UTC';",
    )
    .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("workspace");
    std::fs::create_dir(&root).unwrap();
    let time = 1_735_689_600_000;
    let q = StudyFilter {
        from: Some("2024-12-30".into()),
        to: Some("2024-12-31".into()),
        course_id: Some("a".into()),
    };
    stats::save(
        &c,
        &ManualInput {
            client_request_id: "report-save".into(),
            day: "2024-12-31".into(),
            start: "09:00".into(),
            end: "10:15".into(),
            course_id: q.course_id.clone(),
            kind: "read".into(),
            note: Some("Do not export".into()),
            timezone: "UTC".into(),
            ..Default::default()
        },
        time,
    )
    .unwrap();
    let dest = dir.path().join("summary.html");
    write(&c, &root, &dest, &q, "html", "en-US", None, time).unwrap();
    let html = std::fs::read_to_string(&dest).unwrap();
    assert!(html.contains("75") && html.contains("2024-12-31") && html.contains("&lt;script&gt;"));
    assert!(
        !html.contains("<script>")
            && !html.contains("Do not export")
            && !html.contains("Hidden course")
    );
    let output = dir.path().join("report.png");
    assert!(
        write(
            &c,
            &root,
            &output,
            &q,
            "png",
            "zh-CN",
            Some("bad data"),
            time
        )
        .is_err()
    );
    assert!(!output.exists());
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    let bytes = include_bytes!("../../../icons/128x128.png");
    write(
        &c,
        &root,
        &output,
        &q,
        "png",
        "zh-CN",
        Some(&STANDARD.encode(bytes)),
        time,
    )
    .unwrap();
    assert_eq!(image::open(output).unwrap().width(), 128);
}
