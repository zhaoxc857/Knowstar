//! Wave 2 / P1-4: Encrypted Workspace Backup & Restore (`.ksbackup` AES-256-GCM)
//! and Personal WebDAV & S3-Compatible Remote Sync.

pub mod crypto;
pub mod remote;
pub mod snapshot;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::Utc;
use tauri::State;

use crate::backup::remote::{
    KV_REMOTE_SYNC_CONFIG_KEY, RemoteSyncConfigInput, RemoteSyncConfigView, RemoteSyncProvider,
    RemoteSyncTestResult, RemoteSyncTransferResult, active_download_policy,
    evaluate_remote_conflict, get_sync_config_view, load_stored_sync_config,
    pull_remote_snapshot_bytes, push_remote_snapshot_bytes, save_stored_sync_config,
    set_sync_config, sync_not_configured, test_remote_connection,
};
use crate::backup::snapshot::{
    BackupExportResult, BackupManifest, BackupRestoreResult, KV_DEVICE_ID_KEY,
    MAX_TOTAL_UNCOMPRESSED_BYTES, build_workspace_snapshot_zip, get_or_create_device_id,
    inspect_snapshot_zip_bytes, restore_workspace_from_zip_bytes, write_atomic_file,
};
use crate::error::{AppError, AppResult};
use crate::research::download::DownloadPolicy;
use crate::state::AppState;

fn validate_local_file_path(raw: &str, field_name: &str) -> AppResult<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid_input(format!("{field_name} cannot be empty")));
    }
    if trimmed.contains(['\0', '\r', '\n']) {
        return Err(AppError::invalid_input(format!(
            "{field_name} cannot contain control characters"
        )));
    }
    Ok(PathBuf::from(trimmed))
}

fn read_encrypted_backup_file(path: &Path) -> AppResult<Vec<u8>> {
    if !path.is_file() {
        return Err(AppError::file_not_found(&path.to_string_lossy()));
    }
    let meta = fs::metadata(path)?;
    if meta.len() > MAX_TOTAL_UNCOMPRESSED_BYTES {
        return Err(AppError::invalid_input(
            "Backup file exceeds maximum supported size (2 GiB)",
        ));
    }
    Ok(fs::read(path)?)
}

pub fn export_snapshot_blocking(
    state: &AppState,
    output_path: &Path,
    password: &str,
    include_wallpapers: bool,
) -> AppResult<BackupExportResult> {
    crypto::validate_passphrase(password)?;

    let (zip_bytes, manifest) = {
        let conn = state.db_write()?;
        build_workspace_snapshot_zip(&conn, &state.data_dir, &state.app_version, include_wallpapers)?
    };

    let encrypted = crypto::encrypt_bytes(&zip_bytes, password)?;
    let bytes_written = write_atomic_file(output_path, &encrypted)?;
    let file_count = manifest.files.len();

    Ok(BackupExportResult {
        output_path: output_path.to_string_lossy().into_owned(),
        bytes_written,
        file_count,
        manifest,
    })
}

pub fn inspect_snapshot_blocking(input_path: &Path, password: &str) -> AppResult<BackupManifest> {
    crypto::validate_passphrase(password)?;
    let encrypted = read_encrypted_backup_file(input_path)?;
    let (_, zip_bytes) = crypto::decrypt_bytes(&encrypted, password)?;
    inspect_snapshot_zip_bytes(&zip_bytes)
}

pub fn restore_snapshot_blocking(
    state: &AppState,
    input_path: &Path,
    password: &str,
) -> AppResult<BackupRestoreResult> {
    crypto::validate_passphrase(password)?;
    let encrypted = read_encrypted_backup_file(input_path)?;
    let (_, zip_bytes) = crypto::decrypt_bytes(&encrypted, password)?;

    // Fail fast on corrupt or incompatible snapshot before locking the live DB writer.
    inspect_snapshot_zip_bytes(&zip_bytes)?;

    let mut writer = state.db_write()?;
    restore_workspace_from_zip_bytes(&mut writer, &state.data_dir, &zip_bytes, &[])
}

pub async fn push_snapshot_with_policy(
    state: &Arc<AppState>,
    passphrase: &str,
    include_wallpapers: bool,
    policy: DownloadPolicy,
) -> AppResult<RemoteSyncTransferResult> {
    crypto::validate_passphrase(passphrase)?;

    let (cfg, local_device_id) = {
        let conn = state.db_write()?;
        let cfg = load_stored_sync_config(&conn)?;
        if cfg.provider == RemoteSyncProvider::Disabled {
            return Err(sync_not_configured(
                "Remote sync is disabled; configure WebDAV or S3 before pushing",
            ));
        }
        let dev = get_or_create_device_id(&conn)?;
        (cfg, dev)
    };

    // Fail fast if OS Keychain credential is missing before spending CPU on encryption.
    if state
        .secrets
        .get(remote::KEYCHAIN_REMOTE_SYNC_SECRET_KEY)?
        .filter(|s| !s.is_empty())
        .is_none()
    {
        return Err(sync_not_configured(
            "Remote sync credential is not saved in OS Keychain",
        ));
    }

    let state_clone = Arc::clone(state);
    let pw = passphrase.to_string();
    let (encrypted_bytes, manifest) = tokio::task::spawn_blocking(move || {
        let (zip_bytes, manifest) = {
            let conn = state_clone.db_write()?;
            build_workspace_snapshot_zip(
                &conn,
                &state_clone.data_dir,
                &state_clone.app_version,
                include_wallpapers,
            )?
        };
        let encrypted = crypto::encrypt_bytes(&zip_bytes, &pw)?;
        Ok::<(Vec<u8>, BackupManifest), AppError>((encrypted, manifest))
    })
    .await
    .map_err(|e| AppError::unknown(format!("Backup snapshot task failed: {e}")))??;

    let bytes_transferred = encrypted_bytes.len() as u64;
    let remote_location = push_remote_snapshot_bytes(
        &cfg,
        state.secrets.as_ref(),
        encrypted_bytes,
        policy,
    )
    .await?;

    {
        let conn = state.db_write()?;
        let mut updated_cfg = load_stored_sync_config(&conn)?;
        updated_cfg.last_pushed_at = Some(Utc::now().to_rfc3339());
        updated_cfg.last_remote_device_id = Some(manifest.device_id.clone());
        updated_cfg.last_remote_created_at = Some(manifest.created_at.clone());
        save_stored_sync_config(&conn, &updated_cfg)?;
    }

    Ok(RemoteSyncTransferResult {
        direction: "push".to_string(),
        dry_run: false,
        applied: true,
        bytes_transferred,
        remote_location,
        local_device_id,
        remote_device_id: manifest.device_id.clone(),
        conflict_detected: false,
        conflict_reason: None,
        safety_backup_path: None,
        manifest,
    })
}

pub async fn pull_snapshot_with_policy(
    state: &Arc<AppState>,
    passphrase: &str,
    dry_run: bool,
    policy: DownloadPolicy,
) -> AppResult<RemoteSyncTransferResult> {
    crypto::validate_passphrase(passphrase)?;

    let (cfg, local_device_id) = {
        let conn = state.db_write()?;
        let cfg = load_stored_sync_config(&conn)?;
        if cfg.provider == RemoteSyncProvider::Disabled {
            return Err(sync_not_configured(
                "Remote sync is disabled; configure WebDAV or S3 before pulling",
            ));
        }
        let dev = get_or_create_device_id(&conn)?;
        (cfg, dev)
    };

    let (remote_location, encrypted_bytes) =
        pull_remote_snapshot_bytes(&cfg, state.secrets.as_ref(), policy).await?;
    let bytes_transferred = encrypted_bytes.len() as u64;

    let state_clone = Arc::clone(state);
    let pw = passphrase.to_string();
    let local_dev_clone = local_device_id.clone();
    let last_pushed_clone = cfg.last_pushed_at.clone();

    let (manifest, conflict_detected, conflict_reason, safety_backup_path, applied) =
        tokio::task::spawn_blocking(move || {
            let (_, zip_bytes) = crypto::decrypt_bytes(&encrypted_bytes, &pw)?;
            let manifest = inspect_snapshot_zip_bytes(&zip_bytes)?;
            let (conflict_detected, conflict_reason) = evaluate_remote_conflict(
                &local_dev_clone,
                last_pushed_clone.as_deref(),
                &manifest,
            );

            if dry_run {
                return Ok::<_, AppError>((
                    manifest,
                    conflict_detected,
                    conflict_reason,
                    None,
                    false,
                ));
            }

            let mut writer = state_clone.db_write()?;
            let restore_res = restore_workspace_from_zip_bytes(
                &mut writer,
                &state_clone.data_dir,
                &zip_bytes,
                &[KV_DEVICE_ID_KEY, KV_REMOTE_SYNC_CONFIG_KEY],
            )?;

            let mut updated_cfg = load_stored_sync_config(&writer)?;
            updated_cfg.last_pulled_at = Some(Utc::now().to_rfc3339());
            updated_cfg.last_remote_device_id = Some(restore_res.manifest.device_id.clone());
            updated_cfg.last_remote_created_at = Some(restore_res.manifest.created_at.clone());
            save_stored_sync_config(&writer, &updated_cfg)?;

            Ok((
                restore_res.manifest,
                conflict_detected,
                conflict_reason,
                Some(restore_res.safety_backup_path),
                true,
            ))
        })
        .await
        .map_err(|e| AppError::unknown(format!("Remote restore task failed: {e}")))??;

    Ok(RemoteSyncTransferResult {
        direction: "pull".to_string(),
        dry_run,
        applied,
        bytes_transferred,
        remote_location,
        local_device_id,
        remote_device_id: manifest.device_id.clone(),
        conflict_detected,
        conflict_reason,
        safety_backup_path,
        manifest,
    })
}

// ===========================================================================
// Tauri IPC Commands (8 commands registered in lib.rs)
// ===========================================================================

#[tauri::command]
pub async fn backup_export_snapshot(
    state: State<'_, Arc<AppState>>,
    output_path: String,
    password: String,
    include_wallpapers: bool,
) -> AppResult<BackupExportResult> {
    let out_path = validate_local_file_path(&output_path, "outputPath")?;
    let state = Arc::clone(state.inner());
    tokio::task::spawn_blocking(move || {
        export_snapshot_blocking(&state, &out_path, &password, include_wallpapers)
    })
    .await
    .map_err(|e| AppError::unknown(format!("Backup export task failed: {e}")))?
}

#[tauri::command]
pub async fn backup_inspect_snapshot(
    input_path: String,
    password: String,
) -> AppResult<BackupManifest> {
    let in_path = validate_local_file_path(&input_path, "inputPath")?;
    tokio::task::spawn_blocking(move || inspect_snapshot_blocking(&in_path, &password))
        .await
        .map_err(|e| AppError::unknown(format!("Backup inspect task failed: {e}")))?
}

#[tauri::command]
pub async fn backup_restore_snapshot(
    state: State<'_, Arc<AppState>>,
    input_path: String,
    password: String,
) -> AppResult<BackupRestoreResult> {
    let in_path = validate_local_file_path(&input_path, "inputPath")?;
    let state = Arc::clone(state.inner());
    tokio::task::spawn_blocking(move || restore_snapshot_blocking(&state, &in_path, &password))
        .await
        .map_err(|e| AppError::unknown(format!("Backup restore task failed: {e}")))?
}

#[tauri::command]
pub fn sync_config_get(state: State<'_, Arc<AppState>>) -> AppResult<RemoteSyncConfigView> {
    let conn = state.db_write()?;
    get_sync_config_view(&conn, state.secrets.as_ref())
}

#[tauri::command]
pub fn sync_config_set(
    state: State<'_, Arc<AppState>>,
    input: RemoteSyncConfigInput,
) -> AppResult<RemoteSyncConfigView> {
    let conn = state.db_write()?;
    set_sync_config(&conn, state.secrets.as_ref(), &input)
}

#[tauri::command]
pub async fn sync_test_connection(
    state: State<'_, Arc<AppState>>,
) -> AppResult<RemoteSyncTestResult> {
    let cfg = {
        let conn = state.db_read()?;
        load_stored_sync_config(&conn)?
    };
    test_remote_connection(&cfg, state.secrets.as_ref(), active_download_policy()).await
}

#[tauri::command]
pub async fn sync_push_snapshot(
    state: State<'_, Arc<AppState>>,
    passphrase: String,
    include_wallpapers: bool,
) -> AppResult<RemoteSyncTransferResult> {
    push_snapshot_with_policy(
        state.inner(),
        &passphrase,
        include_wallpapers,
        active_download_policy(),
    )
    .await
}

#[tauri::command]
pub async fn sync_pull_snapshot(
    state: State<'_, Arc<AppState>>,
    passphrase: String,
    dry_run: bool,
) -> AppResult<RemoteSyncTransferResult> {
    pull_snapshot_with_policy(
        state.inner(),
        &passphrase,
        dry_run,
        active_download_policy(),
    )
    .await
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Mutex;

    use futures_util::future::BoxFuture;
    use tempfile::tempdir;
    use wiremock::matchers::{header_exists, method, path};
    use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

    use super::*;
    use crate::backup::remote::{
        KEYCHAIN_REMOTE_SYNC_SECRET_KEY, WebDavAuthMode, set_sync_config_with_https_policy,
    };
    use crate::db::{now_millis, open_db};
    use crate::llm::gateway::LlmGateway;
    use crate::secrets::MemoryStore;
    use crate::sidecar::{
        DocTree, EmbedParams, EmbedResponse, OcrParams, OcrResponse, ParseParams, SidecarClient,
        SidecarInfo, SidecarProgress,
    };

    struct DummySidecar;
    impl SidecarClient for DummySidecar {
        fn ping(&self) -> BoxFuture<'_, AppResult<SidecarInfo>> {
            Box::pin(async { Ok(SidecarInfo::default()) })
        }
        fn parse(
            &self,
            _params: ParseParams,
            _progress_tx: Option<tokio::sync::mpsc::UnboundedSender<SidecarProgress>>,
        ) -> BoxFuture<'_, AppResult<DocTree>> {
            Box::pin(async { unreachable!() })
        }
        fn ocr(&self, _params: OcrParams) -> BoxFuture<'_, AppResult<OcrResponse>> {
            Box::pin(async { unreachable!() })
        }
        fn embed(&self, _params: EmbedParams) -> BoxFuture<'_, AppResult<EmbedResponse>> {
            Box::pin(async { unreachable!() })
        }
        fn export_anki(
            &self,
            _params: crate::sidecar::ExportAnkiParams,
        ) -> BoxFuture<'_, AppResult<crate::sidecar::ExportAnkiResponse>> {
            Box::pin(async { unreachable!() })
        }
    }

    fn make_file_backed_state(data_dir: &Path) -> Arc<AppState> {
        let db_path = data_dir.join("knowstar.db");
        let conn = open_db(&db_path).unwrap();
        let http = reqwest::Client::new();
        let state = Arc::new(AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(DummySidecar),
            data_dir: data_dir.to_path_buf(),
            resource_dir: None,
            app_version: "0.3.0".to_string(),
        });
        state.init_read_pool(&db_path).unwrap();
        state
    }

    struct InMemoryObjectResponder {
        blob: Arc<Mutex<Option<Vec<u8>>>>,
    }

    impl Respond for InMemoryObjectResponder {
        fn respond(&self, request: &Request) -> ResponseTemplate {
            match request.method.as_str() {
                "PUT" => {
                    *self.blob.lock().unwrap() = Some(request.body.clone());
                    ResponseTemplate::new(201)
                }
                "GET" => match self.blob.lock().unwrap().clone() {
                    Some(bytes) => ResponseTemplate::new(200).set_body_bytes(bytes),
                    None => ResponseTemplate::new(404),
                },
                _ => ResponseTemplate::new(405),
            }
        }
    }

    #[test]
    fn encrypted_ksbackup_end_to_end_export_inspect_restore_with_wal_read_pool() {
        let dir = tempdir().unwrap();
        let state = make_file_backed_state(dir.path());
        assert!(state.has_read_pool());

        // Populate WAL DB + materials/mistakes and warm pooled reader
        let now = now_millis();
        {
            let conn = state.db_write().unwrap();
            conn.execute(
                "INSERT INTO course (id, title, is_implicit, created_at, updated_at)
                 VALUES ('c_enc', 'Quantum Mechanics', 0, ?1, ?1)",
                [now],
            )
            .unwrap();
        }
        {
            let reader = state.db_read().unwrap();
            let t: String = reader
                .query_row("SELECT title FROM course WHERE id = 'c_enc'", [], |r| r.get(0))
                .unwrap();
            assert_eq!(t, "Quantum Mechanics");
        }
        fs::create_dir_all(dir.path().join("materials")).unwrap();
        fs::write(dir.path().join("materials").join("qm.pdf"), b"%PDF-1.7-qm").unwrap();

        let backup_path = dir.path().join("workspace.ksbackup");
        let exported =
            export_snapshot_blocking(&state, &backup_path, "top-secret-pass", false).unwrap();
        assert_eq!(exported.file_count, 2);
        assert!(exported.bytes_written > crypto::MIN_ENCRYPTED_LEN as u64);

        // Wrong password fails inspect & restore with backup_auth_failed
        let err = inspect_snapshot_blocking(&backup_path, "wrong-pass").unwrap_err();
        assert_eq!(err.code, "backup_auth_failed");

        // Correct password inspects without mutating
        let inspected = inspect_snapshot_blocking(&backup_path, "top-secret-pass").unwrap();
        assert_eq!(inspected, exported.manifest);

        // Mutate live DB & materials
        {
            let conn = state.db_write().unwrap();
            conn.execute("UPDATE course SET title = 'Mutated' WHERE id = 'c_enc'", [])
                .unwrap();
        }
        fs::write(dir.path().join("materials").join("qm.pdf"), b"MUTATED").unwrap();

        // Restore into live file-backed WAL DB with active DbReadPool
        let restored =
            restore_snapshot_blocking(&state, &backup_path, "top-secret-pass").unwrap();
        assert_eq!(restored.restored_files, 2);
        assert!(Path::new(&restored.safety_backup_path).join("knowstar.db").is_file());

        // Verify both pooled reader AND writer see the restored state!
        {
            let reader = state.db_read().unwrap();
            let t: String = reader
                .query_row("SELECT title FROM course WHERE id = 'c_enc'", [], |r| r.get(0))
                .unwrap();
            assert_eq!(t, "Quantum Mechanics");
        }
        assert_eq!(
            fs::read(dir.path().join("materials").join("qm.pdf")).unwrap(),
            b"%PDF-1.7-qm"
        );
    }

    #[tokio::test]
    async fn end_to_end_remote_sync_push_and_cross_device_dry_run_and_pull_restore() {
        let server = MockServer::start().await;
        let stored_blob: Arc<Mutex<Option<Vec<u8>>>> = Arc::new(Mutex::new(None));

        Mock::given(method("PUT"))
            .and(path("/knowstar-sync/workspace.ksbackup"))
            .and(header_exists("authorization"))
            .respond_with(InMemoryObjectResponder {
                blob: Arc::clone(&stored_blob),
            })
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/knowstar-sync/workspace.ksbackup"))
            .and(header_exists("authorization"))
            .respond_with(InMemoryObjectResponder {
                blob: Arc::clone(&stored_blob),
            })
            .mount(&server)
            .await;

        let policy = DownloadPolicy::test_allow_http_loopback();

        // Device A sets up S3 sync, writes data, and pushes encrypted snapshot
        let dir_a = tempdir().unwrap();
        let state_a = make_file_backed_state(dir_a.path());
        {
            let conn = state_a.db_write().unwrap();
            let now = now_millis();
            conn.execute(
                "INSERT INTO course (id, title, is_implicit, created_at, updated_at)
                 VALUES ('c_sync', 'Distributed Systems', 0, ?1, ?1)",
                [now],
            )
            .unwrap();
            set_sync_config_with_https_policy(
                &conn,
                state_a.secrets.as_ref(),
                &RemoteSyncConfigInput {
                    provider: RemoteSyncProvider::S3,
                    endpoint_url: server.uri(),
                    remote_path: "workspace.ksbackup".to_string(),
                    username: String::new(),
                    auth_mode: WebDavAuthMode::Basic,
                    bucket: "knowstar-sync".to_string(),
                    region: "auto".to_string(),
                    access_key_id: "AKIA_DEVICE_A".to_string(),
                    secret: Some("secret-key-device-a".to_string()),
                    clear_secret: None,
                },
                false,
            )
            .unwrap();
        }
        fs::create_dir_all(dir_a.path().join("materials")).unwrap();
        fs::write(dir_a.path().join("materials").join("raft.pdf"), b"%PDF-raft").unwrap();

        let push_res = push_snapshot_with_policy(&state_a, "sync-passphrase-123", false, policy)
            .await
            .unwrap();
        assert_eq!(push_res.direction, "push");
        assert!(push_res.applied);
        assert!(push_res.bytes_transferred > crypto::MIN_ENCRYPTED_LEN as u64);

        // Verify uploaded bytes are genuinely encrypted (.ksbackup magic, plaintext NOT exposed!)
        let uploaded = stored_blob.lock().unwrap().clone().unwrap();
        assert_eq!(&uploaded[0..4], b"KSBK");
        assert!(!uploaded.windows(19).any(|w| w == b"Distributed Systems"));

        // Device B configures its own sync credentials and pulls with dry_run = true first
        let dir_b = tempdir().unwrap();
        let state_b = make_file_backed_state(dir_b.path());
        let dev_b_id = {
            let conn = state_b.db_write().unwrap();
            let view = set_sync_config_with_https_policy(
                &conn,
                state_b.secrets.as_ref(),
                &RemoteSyncConfigInput {
                    provider: RemoteSyncProvider::S3,
                    endpoint_url: server.uri(),
                    remote_path: "workspace.ksbackup".to_string(),
                    username: String::new(),
                    auth_mode: WebDavAuthMode::Basic,
                    bucket: "knowstar-sync".to_string(),
                    region: "auto".to_string(),
                    access_key_id: "AKIA_DEVICE_B".to_string(),
                    secret: Some("secret-key-device-b".to_string()),
                    clear_secret: None,
                },
                false,
            )
            .unwrap();
            view.device_id
        };

        let dry_res = pull_snapshot_with_policy(&state_b, "sync-passphrase-123", true, policy)
            .await
            .unwrap();
        assert_eq!(dry_res.direction, "pull");
        assert!(dry_res.dry_run);
        assert!(!dry_res.applied);
        assert!(
            dry_res.conflict_detected,
            "Pulling snapshot from another device must flag conflict_detected"
        );
        assert_eq!(dry_res.local_device_id, dev_b_id);
        assert_eq!(dry_res.remote_device_id, push_res.local_device_id);
        assert!(dry_res.safety_backup_path.is_none());

        // Dry run must NOT have mutated Device B's DB!
        {
            let conn = state_b.db_read().unwrap();
            let count: i64 = conn
                .query_row("SELECT COUNT(*) FROM course WHERE id = 'c_sync'", [], |r| r.get(0))
                .unwrap();
            assert_eq!(count, 0);
        }

        // Now apply real pull restore (dry_run = false)
        let apply_res = pull_snapshot_with_policy(&state_b, "sync-passphrase-123", false, policy)
            .await
            .unwrap();
        assert!(apply_res.applied);
        assert!(!apply_res.dry_run);
        assert!(apply_res.safety_backup_path.is_some());

        // Verify Device B now has Device A's course & material, while preserving Device B's own device_id & sync config!
        {
            let conn = state_b.db_read().unwrap();
            let title: String = conn
                .query_row("SELECT title FROM course WHERE id = 'c_sync'", [], |r| r.get(0))
                .unwrap();
            assert_eq!(title, "Distributed Systems");

            let view_after = get_sync_config_view(&conn, state_b.secrets.as_ref()).unwrap();
            assert_eq!(view_after.device_id, dev_b_id);
            assert_eq!(view_after.access_key_id, "AKIA_DEVICE_B");
            assert!(view_after.has_secret);
            assert!(view_after.last_pulled_at.is_some());
            assert_eq!(
                state_b
                    .secrets
                    .get(KEYCHAIN_REMOTE_SYNC_SECRET_KEY)
                    .unwrap()
                    .as_deref(),
                Some("secret-key-device-b")
            );
        }
        assert_eq!(
            fs::read(dir_b.path().join("materials").join("raft.pdf")).unwrap(),
            b"%PDF-raft"
        );
    }
}
