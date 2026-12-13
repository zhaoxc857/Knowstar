use std::collections::HashMap;
use std::io::Read;

use knowstar_lib::db::open_db;
use knowstar_lib::diagnostics::{
    MAX_LOGS_TOTAL_BYTES, build_diagnostics_zip, format_crash_log, install_panic_hook,
    redact_secrets, rotate_logs,
};
use knowstar_lib::settings::{AppSettings, Theme, get_settings, set_settings};
use knowstar_lib::updater::UpdateCheckResult;
use tempfile::tempdir;
use zip::ZipArchive;

#[test]
fn t1_m6b_01_diagnostics_redaction_rotation_zip_and_updater_fallback() {
    assert_eq!(MAX_LOGS_TOTAL_BYTES, 20 * 1024 * 1024);

    // 1. Secret redaction across crash logs & arbitrary strings
    let raw = "Authorization: Bearer tok_secret_abc.12345 api_key=\"sk-1234567890abcdef\" sk-ant-xyz123456789 AIzaSyAbCdEfGhIjKlMnOpQr";
    let redacted = redact_secrets(raw);
    assert!(!redacted.contains("tok_secret_abc"));
    assert!(!redacted.contains("sk-1234567890abcdef"));
    assert!(!redacted.contains("sk-ant-xyz123456789"));
    assert!(!redacted.contains("AIzaSyAbCdEfGhIjKlMnOpQr"));
    assert!(redacted.contains("***REDACTED***"));

    let crash_txt = format_crash_log(
        "2026-12-05T12:00:00Z",
        "panic with sk-secret12345678",
        Some("main.rs:10:1"),
        "stack",
    );
    assert!(!crash_txt.contains("sk-secret12345678"));
    assert!(crash_txt.contains("***REDACTED***"));

    // 2. Log rotation caps directory size
    let dir = tempdir().unwrap();
    let logs_dir = dir.path().join("logs");
    std::fs::create_dir_all(&logs_dir).unwrap();
    for i in 0..4 {
        std::fs::write(logs_dir.join(format!("app-{i}.log")), vec![b'a'; 1024]).unwrap();
    }
    rotate_logs(&logs_dir, 2048).unwrap();
    let remaining_size: u64 = std::fs::read_dir(&logs_dir)
        .unwrap()
        .filter_map(Result::ok)
        .filter_map(|e| e.metadata().ok())
        .map(|m| m.len())
        .sum();
    assert!(remaining_size <= 2048);

    // 3. Diagnostics ZIP bundle redacts logs and system-info.json
    std::fs::write(
        logs_dir.join("crash-20261205.log"),
        "Panic token sk-crash9988776655",
    )
    .unwrap();
    let zip_path = dir.path().join("diag.zip");
    let sys_info = r#"{"version":"0.1.0","apiKey":"sk-sysinfo12345678"}"#;
    let res = build_diagnostics_zip(&zip_path, &[("data", &logs_dir)], sys_info).unwrap();
    assert!(res.bytes_written > 0);
    assert!(res.crash_log_count >= 1);

    let file = std::fs::File::open(&zip_path).unwrap();
    let mut archive = ZipArchive::new(file).unwrap();
    for idx in 0..archive.len() {
        let mut entry = archive.by_index(idx).unwrap();
        let mut buf = String::new();
        entry.read_to_string(&mut buf).unwrap();
        assert!(!buf.contains("sk-crash9988776655"));
        assert!(!buf.contains("sk-sysinfo12345678"));
    }

    // 4. Updater unconfigured fallback DTO
    let upd = UpdateCheckResult::unconfigured("0.1.0");
    assert_eq!(upd.status, "unconfigured");
    assert_eq!(upd.current_version, "0.1.0");
    assert!(upd.latest_version.is_none());

    // 5. onboarding_completed persists across settings_set / settings_get
    let conn = open_db(&dir.path().join("m6b.db")).unwrap();
    let initial = get_settings(&conn).unwrap();
    assert!(!initial.onboarding_completed);
    set_settings(
        &conn,
        &AppSettings {
            ui_lang: "en-US".to_string(),
            output_lang: None,
            theme: Theme::Dark,
            roles: HashMap::new(),
            pandoc_path: None,
            typst_path: None,
            onboarding_completed: true,
            ..AppSettings::default()
        },
    )
    .unwrap();
    let reloaded = get_settings(&conn).unwrap();
    assert!(reloaded.onboarding_completed);
}

#[test]
fn t1_m6b_02_panic_hook_writes_redacted_crash_log_and_evicts_oldest() {
    let dir = tempdir().unwrap();
    install_panic_hook(dir.path().to_path_buf());

    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        panic!("simulated crash with sk-panichook99887766 and api_key=\"secret_panic_val\"");
    }));
    assert!(caught.is_err());

    let logs_dir = dir.path().join("logs");
    assert!(logs_dir.is_dir(), "panic hook must create logs/ directory");
    let crash_files: Vec<_> = std::fs::read_dir(&logs_dir)
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("crash-") && n.ends_with(".log"))
        })
        .collect();
    assert!(
        !crash_files.is_empty(),
        "panic hook must write at least one crash-*.log file"
    );

    let crash_content = std::fs::read_to_string(&crash_files[0]).unwrap();
    assert!(crash_content.contains("KnowStar Crash Report"));
    assert!(!crash_content.contains("sk-panichook99887766"));
    assert!(!crash_content.contains("secret_panic_val"));
    assert!(crash_content.contains("***REDACTED***"));

    // Oldest-first log eviction
    let evict_dir = tempdir().unwrap();
    let old_log = evict_dir.path().join("01-oldest.log");
    let mid_log = evict_dir.path().join("02-middle.log");
    let new_log = evict_dir.path().join("03-newest.log");
    std::fs::write(&old_log, vec![b'a'; 600]).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(25));
    std::fs::write(&mid_log, vec![b'b'; 600]).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(25));
    std::fs::write(&new_log, vec![b'c'; 600]).unwrap();

    rotate_logs(evict_dir.path(), 1000).unwrap();
    assert!(!old_log.exists(), "oldest log should be evicted first");
    assert!(!mid_log.exists(), "second oldest log should be evicted next");
    assert!(new_log.exists(), "newest log should be retained");
}
