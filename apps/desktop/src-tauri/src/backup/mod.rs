//! Wave 2 / P1-4: Encrypted Workspace Backup & Restore (`.ksbackup` AES-256-GCM)
//! and Personal WebDAV & S3-Compatible Remote Sync.

pub mod crypto;
pub mod remote;
pub mod snapshot;

use std::fs;
use std::io::{Cursor, Read, Seek};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use tauri::State;

use crate::backup::remote::{
    RemoteSyncConfigInput, RemoteSyncConfigView, RemoteSyncProvider, RemoteSyncTestResult,
    RemoteSyncTransferResult, StoredRemoteSyncConfig, active_download_policy,
    evaluate_remote_conflict, get_sync_config_view, load_stored_sync_config,
    pull_remote_snapshot_bytes, push_remote_snapshot_bytes, save_stored_sync_config,
    set_sync_config, sync_not_configured, test_remote_connection,
};
use crate::backup::snapshot::{
    BackupExportResult, BackupManifest, BackupRestoreResult, PostDirSwapHook,
    apply_staged_workspace_restore, build_workspace_snapshot_zip, get_or_create_device_id,
    inspect_snapshot_zip_bytes, read_device_id, save_device_id, stage_workspace_restore,
    write_atomic_backup, write_workspace_snapshot_zip,
};
use crate::error::{AppError, AppResult};
use crate::download::DownloadPolicy;
use crate::state::{AppState, DEFAULT_MAINTENANCE_DRAIN_TIMEOUT};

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

fn open_snapshot_zip(path: &Path, password: &str) -> AppResult<fs::File> {
    if !path.is_file() {
        return Err(AppError::file_not_found(&path.to_string_lossy()));
    }
    crypto::decrypt_file(fs::File::open(path)?, password)
}

pub fn export_snapshot_blocking(
    state: &AppState,
    output_path: &Path,
    password: &str,
    include_wallpapers: bool,
) -> AppResult<BackupExportResult> {
    crypto::validate_passphrase(password)?;
    let lease = state.begin_workspace_lease()?;

    let mut zip = tempfile::tempfile()?;
    let manifest = {
        let conn = state.db_write_in_generation(lease.generation())?;
        write_workspace_snapshot_zip(
            &conn,
            &state.data_dir,
            &state.app_version,
            include_wallpapers,
            &mut zip,
        )?
    };

    zip.rewind()?;
    let bytes_written = write_atomic_backup(output_path, |file| {
        crypto::encrypt_stream(zip, file, password)
    })?;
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
    snapshot::inspect_snapshot_zip(open_snapshot_zip(input_path, password)?)
}

/// Local and remote restores share preflight, drain, swap and rollback.
fn restore_snapshot_with_barrier(
    state: &AppState,
    expected_generation: u64,
    input: impl Read + Seek,
    drain_timeout: Duration,
    post_dir_swap_hook: PostDirSwapHook<'_>,
    remote: Option<(&StoredRemoteSyncConfig, &str)>,
) -> AppResult<BackupRestoreResult> {
    let staged = stage_workspace_restore(&state.data_dir, input)?;
    state.run_workspace_restore_maintenance(expected_generation, drain_timeout, |writer| {
        if let Some((config, device_id)) = remote
            && (load_stored_sync_config(writer)? != *config
                || read_device_id(writer)?.is_some_and(|id| id != device_id))
        {
            return Err(AppError::backup_busy(
                "Local sync settings changed during the download. Retry the pull.",
            ));
        }
        let save_local_sync = |conn: &rusqlite::Connection, manifest: &BackupManifest| {
            if let Some((config, device_id)) = remote {
                save_device_id(conn, device_id)?;
                let mut updated = config.clone();
                updated.last_pulled_at = Some(Utc::now().to_rfc3339());
                updated.last_remote_device_id = Some(manifest.device_id.clone());
                updated.last_remote_created_at = Some(manifest.created_at.clone());
                save_stored_sync_config(conn, &updated)?;
            }
            Ok(())
        };
        apply_staged_workspace_restore(
            writer,
            &state.data_dir,
            staged,
            &[],
            post_dir_swap_hook,
            Some(&save_local_sync),
        )
    })
}

pub fn restore_snapshot_blocking(
    state: &AppState,
    input_path: &Path,
    password: &str,
) -> AppResult<BackupRestoreResult> {
    restore_snapshot_blocking_with_options(
        state,
        input_path,
        password,
        DEFAULT_MAINTENANCE_DRAIN_TIMEOUT,
        None,
    )
}

pub(crate) fn restore_snapshot_blocking_with_options(
    state: &AppState,
    input_path: &Path,
    password: &str,
    drain_timeout: Duration,
    post_dir_swap_hook: PostDirSwapHook<'_>,
) -> AppResult<BackupRestoreResult> {
    crypto::validate_passphrase(password)?;
    let generation = state.restore_preflight_generation()?;
    let zip = open_snapshot_zip(input_path, password)?;

    restore_snapshot_with_barrier(
        state,
        generation,
        zip,
        drain_timeout,
        post_dir_swap_hook,
        None,
    )
}

pub async fn push_snapshot_with_policy(
    state: &Arc<AppState>,
    passphrase: &str,
    include_wallpapers: bool,
    policy: DownloadPolicy,
) -> AppResult<RemoteSyncTransferResult> {
    crypto::validate_passphrase(passphrase)?;
    let lease = state.begin_workspace_lease()?;
    let lease_gen = lease.generation();

    let (cfg, local_device_id) = {
        let conn = state.db_write_in_generation(lease_gen)?;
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
            let conn = state_clone.db_write_in_generation(lease_gen)?;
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

    if lease.is_cancelled() {
        return Err(AppError::cancelled("Workspace restore in progress"));
    }

    let bytes_transferred = encrypted_bytes.len() as u64;
    let remote_location = push_remote_snapshot_bytes(
        &cfg,
        state.secrets.as_ref(),
        encrypted_bytes,
        policy,
    )
    .await?;

    {
        let conn = state.db_write_in_generation(lease_gen)?;
        let mut updated_cfg = load_stored_sync_config(&conn)?;
        updated_cfg.last_pushed_at = Some(Utc::now().to_rfc3339());
        updated_cfg.last_remote_device_id = Some(manifest.device_id.clone());
        updated_cfg.last_remote_created_at = Some(manifest.created_at.clone());
        save_stored_sync_config(&conn, &updated_cfg)?;
    }
    drop(lease);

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
    pull_snapshot_with_policy_and_timeout(
        state,
        passphrase,
        dry_run,
        policy,
        DEFAULT_MAINTENANCE_DRAIN_TIMEOUT,
    )
    .await
}

pub(crate) async fn pull_snapshot_with_policy_and_timeout(
    state: &Arc<AppState>,
    passphrase: &str,
    dry_run: bool,
    policy: DownloadPolicy,
    drain_timeout: Duration,
) -> AppResult<RemoteSyncTransferResult> {
    crypto::validate_passphrase(passphrase)?;

    let generation = if dry_run {
        None
    } else {
        Some(state.restore_preflight_generation()?)
    };
    let (cfg, local_device_id) = {
        let conn = state.db_read()?;
        let cfg = load_stored_sync_config(&conn)?;
        if cfg.provider == RemoteSyncProvider::Disabled {
            return Err(sync_not_configured(
                "Remote sync is disabled; configure WebDAV or S3 before pulling",
            ));
        }
        // A failed pull or preview must not create a persistent device ID.
        let dev = read_device_id(&conn)?.unwrap_or_else(|| {
            if dry_run {
                "ks-preview-device".to_string()
            } else {
                format!("ks-{}", uuid::Uuid::now_v7())
            }
        });
        (cfg, dev)
    };

    let (remote_location, encrypted_bytes) =
        pull_remote_snapshot_bytes(&cfg, state.secrets.as_ref(), policy).await?;
    let bytes_transferred = encrypted_bytes.len() as u64;

    let state_clone = Arc::clone(state);
    let pw = passphrase.to_string();
    let local_dev_clone = local_device_id.clone();

    let (manifest, conflict_detected, conflict_reason, safety_backup_path, applied) =
        tokio::task::spawn_blocking(move || {
            let (_, zip_bytes) = crypto::decrypt_bytes(&encrypted_bytes, &pw)?;
            let (manifest, safety_backup_path) = if let Some(generation) = generation {
                let restored = restore_snapshot_with_barrier(
                    &state_clone,
                    generation,
                    Cursor::new(zip_bytes),
                    drain_timeout,
                    None,
                    Some((&cfg, &local_dev_clone)),
                )?;
                (restored.manifest, Some(restored.safety_backup_path))
            } else {
                (inspect_snapshot_zip_bytes(&zip_bytes)?, None)
            };
            let (conflict_detected, conflict_reason) = evaluate_remote_conflict(
                &local_dev_clone,
                cfg.last_pushed_at.as_deref(),
                &manifest,
            );
            Ok::<_, AppError>((
                manifest,
                conflict_detected,
                conflict_reason,
                safety_backup_path,
                !dry_run,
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
pub(crate) mod tests {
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
        DocTree, EmbedParams, EmbedResponse, ParseParams, SidecarClient, SidecarInfo,
        SidecarProgress,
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
        fn embed(&self, _params: EmbedParams) -> BoxFuture<'_, AppResult<EmbedResponse>> {
            Box::pin(async { unreachable!() })
        }
    }

    pub(crate) fn make_file_backed_state(data_dir: &Path) -> Arc<AppState> {
        let db_path = data_dir.join("knowstar.db");
        let conn = open_db(&db_path).unwrap();
        let http = crate::http_client();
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
        assert_eq!(
            exported.bytes_written,
            fs::metadata(&backup_path).unwrap().len()
        );
        assert_eq!(&fs::read(&backup_path).unwrap()[..6], b"KSBK\0\x02");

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
        snapshot::ensure_workspace_recovered(dir.path()).unwrap();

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

    #[test]
    #[ignore = "run in an isolated process to measure peak memory for large local archives"]
    fn profile_local_backup_memory() {
        use std::io::Write;

        let mib: u64 = std::env::var("KNOWSTAR_BACKUP_MIB")
            .unwrap_or_else(|_| "8".to_string())
            .parse()
            .unwrap();
        assert!((1..=1024).contains(&mib));
        let dir = tempdir().unwrap();
        let state = make_file_backed_state(dir.path());
        let material = dir.path().join("materials/entropy.bin");
        fs::create_dir_all(material.parent().unwrap()).unwrap();
        {
            let mut buf = [0u8; 64 * 1024];
            let mut source = fs::File::create(&material).unwrap();
            for _ in 0..mib * 16 {
                getrandom::getrandom(&mut buf).unwrap();
                source.write_all(&buf).unwrap();
            }
        }
        let path = dir.path().join("profile.ksbackup");
        let exported = export_snapshot_blocking(&state, &path, "profile", false).unwrap();
        let inspected = inspect_snapshot_blocking(&path, "profile").unwrap();
        assert_eq!(inspected, exported.manifest);
        let bytes = fs::metadata(material).unwrap().len();
        assert_eq!(bytes, mib * 1024 * 1024);
        println!(
            "material_bytes={bytes} encrypted_bytes={}",
            exported.bytes_written
        );
    }

    #[test]
    fn local_v2_rejects_incomplete_or_reordered_records_before_draining_live_workspace() {
        let dir = tempdir().unwrap();
        let state = make_file_backed_state(dir.path());
        let material = dir.path().join("materials/payload.bin");
        fs::create_dir_all(material.parent().unwrap()).unwrap();
        // Incompressible input ensures the ZIP spans two full records and a final short one.
        let mut original = vec![0; 2 * 1024 * 1024 + 8192];
        getrandom::getrandom(&mut original).unwrap();
        fs::write(&material, &original).unwrap();
        let path = dir.path().join("archive.ksbackup");
        let result = export_snapshot_blocking(&state, &path, "pw", false).unwrap();
        let bytes = fs::read(&path).unwrap();
        assert_eq!(&bytes[..6], b"KSBK\0\x02");
        let full_record = 1024 * 1024 + 16;
        let last_start = 40 + 2 * full_record;
        assert!(bytes.len() > last_start + 16);
        fs::write(&material, b"live").unwrap();
        let lease = state.begin_workspace_lease().unwrap();
        let reject = |payload: &[u8]| {
            fs::write(&path, payload).unwrap();
            let err = restore_snapshot_blocking_with_options(
                &state,
                &path,
                "pw",
                Duration::from_millis(50),
                None,
            )
            .unwrap_err();
            assert_eq!(err.code, "backup_auth_failed");
            assert!(!lease.is_cancelled());
            assert_eq!(fs::read(&material).unwrap(), b"live");
            assert!(!dir.path().join(".restore-safety").exists());
        };
        reject(&bytes[..last_start]);
        reject(&bytes[..bytes.len() - 1]);
        let mut changed = bytes.clone();
        changed[40..last_start].rotate_left(full_record);
        reject(&changed);
        changed.copy_from_slice(&bytes);
        changed[39] ^= 1;
        reject(&changed);
        changed.copy_from_slice(&bytes);
        changed[last_start] ^= 1;
        reject(&changed);
        changed.copy_from_slice(&bytes);
        changed.push(0);
        reject(&changed);
        drop(lease);
        fs::write(&path, &bytes).unwrap();
        assert_eq!(
            inspect_snapshot_blocking(&path, "pw").unwrap(),
            result.manifest
        );
        restore_snapshot_blocking(&state, &path, "pw").unwrap();
        assert_eq!(fs::read(material).unwrap(), original);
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
        let note = crate::quick_notes::tests::BackupNote::seed(&state_a);

        let push_res = push_snapshot_with_policy(&state_a, "sync-passphrase-123", false, policy)
            .await
            .unwrap();
        assert_eq!(push_res.direction, "push");
        assert!(push_res.applied);
        assert!(push_res.bytes_transferred > crypto::MIN_ENCRYPTED_LEN as u64);

        // Verify uploaded bytes are genuinely encrypted (.ksbackup magic, plaintext NOT exposed!)
        let uploaded = stored_blob.lock().unwrap().clone().unwrap();
        assert_eq!(&uploaded[0..6], b"KSBK\0\x01", "remote peers still read v1");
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
        assert!(!dir_b.path().join("materials/quick-notes").exists());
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
        note.assert_restored(&state_b);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn tdd_1_restore_cancels_active_stream_and_blocks_late_generation_writeback() {
        use crate::llm::ModelCaps;
        use crate::providers::{ProviderInput, ProviderKind, set_model_caps, upsert_provider};
        use crate::settings::{AppSettings, ModelRef, ModelRole, Theme, set_settings};
        use crate::tutor::repo::tutor_session_create;
        use crate::tutor::stream::tutor_send_with_emitter;
        use crate::tutor::types::{CreateTutorSessionInput, TutorSendInput};
        use std::sync::atomic::{AtomicBool, Ordering};

        let llm_server = MockServer::start().await;
        let llm_entered = Arc::new(tokio::sync::Notify::new());
        let llm_entered_responder = Arc::clone(&llm_entered);
        let (llm_release, llm_release_rx) = std::sync::mpsc::channel();

        struct GatedSseResponder {
            entered: Arc<tokio::sync::Notify>,
            release: Mutex<std::sync::mpsc::Receiver<()>>,
        }
        impl Respond for GatedSseResponder {
            fn respond(&self, _req: &Request) -> ResponseTemplate {
                // Keep the permit if the request beats the test task to the wait.
                self.entered.notify_one();
                self.release
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(30))
                    .expect("restore must cancel the stream before the mock responds");
                let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"STALE_PRE_RESTORE_REPLY\"}}]}\n\ndata: [DONE]\n\n";
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(sse)
            }
        }

        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .respond_with(GatedSseResponder {
                entered: llm_entered_responder,
                release: Mutex::new(llm_release_rx),
            })
            .mount(&llm_server)
            .await;

        let dir = tempdir().unwrap();
        let state = make_file_backed_state(dir.path());
        let now = now_millis();

        // 1. Seed clean baseline workspace and export Snapshot A
        {
            let conn = state.db_write().unwrap();
            conn.execute(
                "INSERT INTO course (id, title, is_implicit, created_at, updated_at)
                 VALUES ('c_clean', 'Clean Snapshot Course', 0, ?1, ?1)",
                [now],
            )
            .unwrap();
        }
        fs::create_dir_all(dir.path().join("materials")).unwrap();
        fs::write(dir.path().join("materials").join("clean.txt"), b"CLEAN_V1").unwrap();

        let backup_path = dir.path().join("clean.ksbackup");
        export_snapshot_blocking(&state, &backup_path, "barrier-pass-123", false).unwrap();

        // 2. Configure mock provider & start an in-flight tutor stream + an in-flight leased worker
        let session_id = {
            let conn = state.db_write().unwrap();
            let prov = upsert_provider(
                &conn,
                state.secrets.as_ref(),
                ProviderInput {
                    id: None,
                    name: "MockLLM".to_string(),
                    kind: ProviderKind::OpenaiCompatible,
                    base_url: format!("{}/v1", llm_server.uri()),
                    api_key: Some("sk-mock".to_string()),
                },
            )
            .unwrap();
            set_model_caps(
                &conn,
                &prov.id,
                "gpt-test",
                &ModelCaps {
                    vision: false,
                    json: true,
                    tools: true,
                    reasoning: false,
                    context_window: Some(16_000),
                },
            )
            .unwrap();
            let mut roles = HashMap::new();
            roles.insert(
                ModelRole::Main,
                ModelRef {
                    provider_id: prov.id,
                    model: "gpt-test".to_string(),
                },
            );
            set_settings(
                &conn,
                &AppSettings {
                    ui_lang: "en-US".to_string(),
                    output_lang: Some("en-US".to_string()),
                    theme: Theme::Light,
                    roles,
                    onboarding_completed: true,
                    ..AppSettings::default()
                },
            )
            .unwrap();
            tutor_session_create(
                &conn,
                CreateTutorSessionInput {
                    scope_type: Some("course".to_string()),
                    scope_id: Some("c_clean".to_string()),
                    title: Some("Pre-restore chat".to_string()),
                    ..CreateTutorSessionInput::default()
                },
            )
            .unwrap()
            .id
        };

        let ack = tutor_send_with_emitter(
            Arc::clone(&state),
            TutorSendInput {
                session_id: session_id.clone(),
                content: "Explain quantum tunneling".to_string(),
                role: None,
                provider_id: None,
                model_id: None,
                material_id: None,
                target_page: None,
                kp_id: None,
                mistake_id: None,
                artifact_id: None,
                context_snippet: None,
                top_k: None,
                out_lang: Some("en-US".to_string()),
                addon_skill_ids: None,
                smart_skill_mode: Some(false),
                ..Default::default()
            },
            Arc::new(|_| {}),
        )
        .await
        .unwrap();

        // Wait until the stream is genuinely mid-flight awaiting LLM I/O (not holding state.db)
        tokio::time::timeout(Duration::from_secs(15), llm_entered.notified())
            .await
            .expect("tutor stream did not reach the mock LLM");
        let stream_cancel = state
            .streams
            .lock()
            .unwrap()
            .get(&ack.stream_id)
            .expect("tutor stream must be active before restore")
            .clone();
        assert!(!stream_cancel.is_cancelled());

        // Also capture a pre-restore generation token from an old worker that attempts a late write-back AFTER restore
        let pre_restore_lease = state.begin_workspace_lease().unwrap();
        let old_gen = pre_restore_lease.generation();
        drop(pre_restore_lease);

        let streams_drained_before_swap = Arc::new(AtomicBool::new(false));
        let streams_drained_flag = Arc::clone(&streams_drained_before_swap);
        let state_for_hook = Arc::clone(&state);

        let state_for_restore = Arc::clone(&state);
        let bp_clone = backup_path.clone();
        let restore_handle = tokio::task::spawn_blocking(move || {
            let hook = || {
                let empty = state_for_hook.streams.lock().unwrap().is_empty();
                streams_drained_flag.store(empty, Ordering::SeqCst);
                Ok(())
            };
            restore_snapshot_blocking_with_options(
                &state_for_restore,
                &bp_clone,
                "barrier-pass-123",
                Duration::from_secs(5),
                Some(&hook),
            )
        });

        tokio::time::timeout(Duration::from_secs(20), stream_cancel.cancelled())
            .await
            .expect("restore did not cancel the active tutor stream");
        llm_release.send(()).unwrap();
        let restore_res = restore_handle.await.unwrap().unwrap();
        assert_eq!(restore_res.restored_files, 2);

        assert!(
            streams_drained_before_swap.load(Ordering::SeqCst),
            "Active streams must be cancelled and drained BEFORE directory/SQLite swap begins"
        );

        // Simulate late write-back from a detached pre-restore worker holding old generation `old_gen`
        let late_write_res = state.db_write_in_generation(old_gen).and_then(|conn| {
            conn.execute(
                "INSERT INTO course (id, title, is_implicit, created_at, updated_at)
                 VALUES ('c_late_pollution', 'Stale Pre-Restore Worker Output', 0, ?1, ?1)",
                [now],
            )?;
            Ok(())
        });
        assert!(
            late_write_res.is_err(),
            "Late write-back from pre-restore generation must be rejected"
        );

        // Verify restored DB is 100% clean: zero stale worker rows and zero post-snapshot tutor messages!
        let reader = state.db_read().unwrap();
        let late_courses: i64 = reader
            .query_row(
                "SELECT COUNT(*) FROM course WHERE id = 'c_late_pollution'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(late_courses, 0, "Restored DB was polluted by late worker write-back");

        let tutor_msgs: i64 = reader
            .query_row("SELECT COUNT(*) FROM tutor_message", [], |r| r.get(0))
            .unwrap();
        assert_eq!(
            tutor_msgs, 0,
            "Restored DB was polluted by late in-flight tutor stream finalization"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn tdd_2_concurrent_local_restore_and_remote_pull_reject_contender_with_backup_busy() {
        type GetGate = (
            tokio::sync::oneshot::Sender<()>,
            std::sync::mpsc::Receiver<()>,
        );
        struct GatedGetObjectResponder {
            blob: Arc<Mutex<Option<Vec<u8>>>>,
            get_gate: Arc<Mutex<Option<GetGate>>>,
        }
        impl Respond for GatedGetObjectResponder {
            fn respond(&self, request: &Request) -> ResponseTemplate {
                match request.method.as_str() {
                    "PUT" => {
                        *self.blob.lock().unwrap() = Some(request.body.clone());
                        ResponseTemplate::new(201)
                    }
                    "GET" => {
                        let gate = self.get_gate.lock().unwrap().take();
                        if let Some((started_tx, release_rx)) = gate {
                            let _ = started_tx.send(());
                            let _ = release_rx.recv_timeout(Duration::from_secs(5));
                        }
                        match self.blob.lock().unwrap().clone() {
                            Some(bytes) => ResponseTemplate::new(200).set_body_bytes(bytes),
                            None => ResponseTemplate::new(404),
                        }
                    }
                    _ => ResponseTemplate::new(405),
                }
            }
        }

        let server = MockServer::start().await;
        let stored_blob: Arc<Mutex<Option<Vec<u8>>>> = Arc::new(Mutex::new(None));
        let get_gate: Arc<Mutex<Option<GetGate>>> = Arc::new(Mutex::new(None));

        Mock::given(method("PUT"))
            .and(path("/knowstar-sync/workspace.ksbackup"))
            .and(header_exists("authorization"))
            .respond_with(GatedGetObjectResponder {
                blob: Arc::clone(&stored_blob),
                get_gate: Arc::clone(&get_gate),
            })
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/knowstar-sync/workspace.ksbackup"))
            .and(header_exists("authorization"))
            .respond_with(GatedGetObjectResponder {
                blob: Arc::clone(&stored_blob),
                get_gate: Arc::clone(&get_gate),
            })
            .mount(&server)
            .await;

        let policy = DownloadPolicy::test_allow_http_loopback();
        let dir = tempdir().unwrap();
        let state = make_file_backed_state(dir.path());
        {
            let conn = state.db_write().unwrap();
            let now = now_millis();
            conn.execute(
                "INSERT INTO course (id, title, is_implicit, created_at, updated_at)
                 VALUES ('c_conc', 'Concurrent Barrier Course', 0, ?1, ?1)",
                [now],
            )
            .unwrap();
            set_sync_config_with_https_policy(
                &conn,
                state.secrets.as_ref(),
                &RemoteSyncConfigInput {
                    provider: RemoteSyncProvider::S3,
                    endpoint_url: server.uri(),
                    remote_path: "workspace.ksbackup".to_string(),
                    username: String::new(),
                    auth_mode: WebDavAuthMode::Basic,
                    bucket: "knowstar-sync".to_string(),
                    region: "auto".to_string(),
                    access_key_id: "AKIA_CONC".to_string(),
                    secret: Some("secret-conc".to_string()),
                    clear_secret: None,
                },
                false,
            )
            .unwrap();
        }
        fs::create_dir_all(dir.path().join("materials")).unwrap();
        fs::write(dir.path().join("materials").join("a.txt"), b"CONC").unwrap();

        let local_backup = dir.path().join("local.ksbackup");
        export_snapshot_blocking(&state, &local_backup, "conc-pass", false).unwrap();
        push_snapshot_with_policy(&state, "conc-pass", false, policy)
            .await
            .unwrap();

        // Phase A: Contenders arriving while local restore is mid-apply fast-fail immediately with backup_busy.
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel::<()>();
        let entered_tx = Mutex::new(Some(entered_tx));
        let (release_tx, release_rx) = std::sync::mpsc::sync_channel::<()>(1);
        let release_rx = Mutex::new(release_rx);
        let state_local = Arc::clone(&state);
        let lb_clone = local_backup.clone();

        let local_fut = tokio::task::spawn_blocking(move || {
            let hook = || {
                if let Some(tx) = entered_tx.lock().unwrap().take() {
                    let _ = tx.send(());
                }
                let _ = release_rx
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(5));
                Ok(())
            };
            restore_snapshot_blocking_with_options(
                &state_local,
                &lb_clone,
                "conc-pass",
                Duration::from_secs(5),
                Some(&hook),
            )
        });

        entered_rx.await.unwrap();
        let remote_res = pull_snapshot_with_policy(&state, "conc-pass", false, policy).await;
        let second_local_res =
            restore_snapshot_blocking(&state, &local_backup, "conc-pass");
        let _ = release_tx.send(());
        let local_res = local_fut.await.unwrap();

        assert!(
            local_res.is_ok(),
            "Primary in-progress local restore should succeed: {local_res:?}"
        );
        assert_eq!(
            remote_res
                .expect_err("Concurrent remote pull(dry_run=false) must be rejected while local restore is active")
                .code,
            "backup_busy"
        );
        assert_eq!(
            second_local_res
                .expect_err("Concurrent second local restore must be rejected with backup_busy")
                .code,
            "backup_busy"
        );

        // Phase B: Simultaneous race where remote pull(dry_run=false) starts while Open, downloads & decrypts,
        // and collides at the barrier CAS after local restore enters Restoring.
        let (get_started_tx, get_started_rx) = tokio::sync::oneshot::channel::<()>();
        let (allow_get_tx, allow_get_rx) = std::sync::mpsc::sync_channel::<()>(1);
        *get_gate.lock().unwrap() = Some((get_started_tx, allow_get_rx));

        let state_pull = Arc::clone(&state);
        let pull_task = tokio::spawn(async move {
            pull_snapshot_with_policy(&state_pull, "conc-pass", false, policy).await
        });

        get_started_rx.await.unwrap();

        let (entered2_tx, entered2_rx) = tokio::sync::oneshot::channel::<()>();
        let entered2_tx = Mutex::new(Some(entered2_tx));
        let (release2_tx, release2_rx) = std::sync::mpsc::sync_channel::<()>(1);
        let release2_rx = Mutex::new(release2_rx);
        let state_local2 = Arc::clone(&state);
        let lb_clone2 = local_backup.clone();

        let local_fut2 = tokio::task::spawn_blocking(move || {
            let hook = || {
                if let Some(tx) = entered2_tx.lock().unwrap().take() {
                    let _ = tx.send(());
                }
                let _ = release2_rx
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(5));
                Ok(())
            };
            restore_snapshot_blocking_with_options(
                &state_local2,
                &lb_clone2,
                "conc-pass",
                Duration::from_secs(5),
                Some(&hook),
            )
        });

        entered2_rx.await.unwrap();
        let _ = allow_get_tx.send(());

        let pull_race_res = pull_task.await.unwrap();
        let _ = release2_tx.send(());
        let local_race_res = local_fut2.await.unwrap();

        assert!(local_race_res.is_ok(), "Barrier winner must succeed: {local_race_res:?}");
        assert_eq!(
            pull_race_res
                .expect_err("Barrier contender racing after download/preflight must fail with backup_busy")
                .code,
            "backup_busy"
        );

        // Phase C: A slow download can also outlive the entire winning restore.
        // It must not overwrite edits made after that workspace reopens.
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (allow_tx, allow_rx) = std::sync::mpsc::sync_channel(1);
        *get_gate.lock().unwrap() = Some((started_tx, allow_rx));
        let pending = Arc::clone(&state);
        let pull = tokio::spawn(async move {
            pull_snapshot_with_policy(&pending, "conc-pass", false, policy).await
        });
        started_rx.await.unwrap();
        restore_snapshot_blocking(&state, &local_backup, "conc-pass").unwrap();
        let edit = dir.path().join("materials").join("a.txt");
        fs::write(&edit, b"post-restore edit").unwrap();
        allow_tx.send(()).unwrap();
        assert_eq!(pull.await.unwrap().unwrap_err().code, "backup_busy");
        assert_eq!(fs::read(edit).unwrap(), b"post-restore edit");
    }

    #[tokio::test]
    async fn restore_drain_rejects_unscoped_edits_but_allows_lease_cleanup() {
        let dir = tempdir().unwrap();
        let state = make_file_backed_state(dir.path());
        let lease = state.begin_workspace_lease().unwrap();
        let generation = lease.generation();
        let cancel = lease.cancel_token();
        let restoring = Arc::clone(&state);
        let (swapping_tx, swapping_rx) = tokio::sync::oneshot::channel();
        let (finish_tx, finish_rx) = std::sync::mpsc::sync_channel(1);
        let restore = tokio::task::spawn_blocking(move || {
            restoring.run_workspace_restore_maintenance(generation, Duration::from_secs(5), |db| {
                assert_eq!(read_device_id(db)?.as_deref(), Some("lease-cleanup"));
                swapping_tx.send(()).unwrap();
                finish_rx.recv_timeout(Duration::from_secs(5)).unwrap();
                Ok(())
            })
        });
        cancel.cancelled().await;
        assert_eq!(state.db_write().err().unwrap().code, "backup_busy");
        assert_eq!(state.db_read().err().unwrap().code, "backup_busy");
        lease
            .scope(async {
                save_device_id(&state.db_write().unwrap(), "lease-cleanup").unwrap();
                let id = read_device_id(&state.db_read().unwrap()).unwrap();
                assert_eq!(id.as_deref(), Some("lease-cleanup"));
            })
            .await;
        // A blocking worker holds its own generation even when the async
        // IPC caller is dropped while waiting for the worker.
        let worker = Arc::clone(&state);
        tokio::task::spawn_blocking(move || {
            lease.scope_sync(|| {
                assert_eq!(
                    read_device_id(&worker.db_read().unwrap()).unwrap().as_deref(),
                    Some("lease-cleanup")
                );
            });
        })
        .await
        .unwrap();
        swapping_rx.await.unwrap();
        assert_eq!(state.db_write().err().unwrap().code, "backup_busy");
        finish_tx.send(()).unwrap();
        restore.await.unwrap().unwrap();
        assert!(state.db_write().is_ok());
    }

    #[test]
    fn restore_invalid_staged_db_never_cancels_active_work() {
        let dir = tempdir().unwrap();
        let state = make_file_backed_state(dir.path());
        let lease = state.begin_workspace_lease().unwrap();
        // Only main is backed up. A temporary kv lets the test build an archive
        // with a valid header and checksums but no persistent KnowStar schema.
        let db = rusqlite::Connection::open_in_memory().unwrap();
        db.execute_batch(
            "PRAGMA user_version = 1;
             CREATE TEMP TABLE kv (key TEXT PRIMARY KEY, value TEXT, updated_at INTEGER);",
        )
        .unwrap();
        let (zip, _) = build_workspace_snapshot_zip(&db, dir.path(), "0.6.0", false).unwrap();
        inspect_snapshot_zip_bytes(&zip).unwrap();
        let err = restore_snapshot_with_barrier(
            &state,
            lease.generation(),
            Cursor::new(zip),
            Duration::from_millis(50),
            None,
            None,
        )
        .unwrap_err();
        assert_eq!(err.code, "backup_corrupt");
        assert!(!lease.is_cancelled());
        assert!(!dir.path().join(".restore-safety").exists());
        assert!(fs::read_dir(dir.path()).unwrap().all(|item| {
            !item
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".restore-staging-")
        }));
    }

    #[test]
    fn remote_metadata_failure_rolls_back_sqlite_and_assets() {
        let dir = tempdir().unwrap();
        let state = make_file_backed_state(dir.path());
        let material = dir.path().join("materials").join("doc.txt");
        fs::create_dir_all(material.parent().unwrap()).unwrap();
        let config = StoredRemoteSyncConfig {
            provider: RemoteSyncProvider::S3,
            ..Default::default()
        };
        let (zip, _) = {
            let db = state.db_write().unwrap();
            fs::write(&material, b"remote").unwrap();
            // Inject a failure only when writing final pull metadata.
            db.execute_batch(
                r#"CREATE TRIGGER fail_sync_metadata BEFORE INSERT ON kv
                   WHEN NEW.key = 'remote_sync_config' AND NEW.value LIKE '%"lastPulledAt":"%'
                   BEGIN SELECT RAISE(ABORT, 'simulated sync metadata error'); END;"#,
            )
            .unwrap();
            let snapshot = build_workspace_snapshot_zip(&db, dir.path(), "0.6.0", false).unwrap();
            db.execute_batch("DROP TRIGGER fail_sync_metadata;")
                .unwrap();
            save_device_id(&db, "local").unwrap();
            save_stored_sync_config(&db, &config).unwrap();
            fs::write(&material, b"local").unwrap();
            snapshot
        };
        let error = restore_snapshot_with_barrier(
            &state,
            state.restore_preflight_generation().unwrap(),
            Cursor::new(zip),
            Duration::from_secs(5),
            None,
            Some((&config, "local")),
        )
        .unwrap_err();
        assert!(
            error.message.contains("simulated sync metadata error"),
            "{error}"
        );
        assert_eq!(fs::read(material).unwrap(), b"local");
        {
            let db = state.db_read().unwrap();
            assert!(db.is_pooled());
            assert_eq!(read_device_id(&db).unwrap().as_deref(), Some("local"));
            assert_eq!(load_stored_sync_config(&db).unwrap(), config);
        }
        assert!(state.db_write().is_ok());
    }

    #[test]
    fn tdd_3_drain_timeout_and_preflight_failures_never_replace_original_workspace() {
        let dir = tempdir().unwrap();
        let state = make_file_backed_state(dir.path());
        let now = now_millis();

        // Create Snapshot A ("Snapshot Old")
        {
            let conn = state.db_write().unwrap();
            conn.execute(
                "INSERT INTO course (id, title, is_implicit, created_at, updated_at)
                 VALUES ('c_orig', 'Snapshot Old', 0, ?1, ?1)",
                [now],
            )
            .unwrap();
        }
        fs::create_dir_all(dir.path().join("materials")).unwrap();
        fs::write(dir.path().join("materials").join("live.pdf"), b"SNAP_OLD").unwrap();

        let backup_path = dir.path().join("snap.ksbackup");
        export_snapshot_blocking(&state, &backup_path, "valid-pass", false).unwrap();

        // Advance workspace to live state ("Original Live Course" + "LIVE_BYTES")
        {
            let conn = state.db_write().unwrap();
            conn.execute(
                "UPDATE course SET title = 'Original Live Course' WHERE id = 'c_orig'",
                [],
            )
            .unwrap();
        }
        fs::write(dir.path().join("materials").join("live.pdf"), b"LIVE_BYTES").unwrap();

        // Hold an uncancellable active WorkspaceLease
        let _active_lease = state.begin_workspace_lease().unwrap();

        // 1. Preflight / decrypt failures fail BEFORE entering barrier (even while lease is held!)
        let wrong_pw_err = restore_snapshot_blocking_with_options(
            &state,
            &backup_path,
            "wrong-pass",
            Duration::from_millis(40),
            None,
        )
        .unwrap_err();
        assert_eq!(wrong_pw_err.code, "backup_auth_failed");

        let corrupt_zip = crypto::encrypt_bytes(b"not-a-valid-zip", "valid-pass").unwrap();
        let corrupt_path = dir.path().join("corrupt.ksbackup");
        fs::write(&corrupt_path, corrupt_zip).unwrap();
        let corrupt_err = restore_snapshot_blocking_with_options(
            &state,
            &corrupt_path,
            "valid-pass",
            Duration::from_millis(40),
            None,
        )
        .unwrap_err();
        assert_eq!(corrupt_err.code, "backup_corrupt");

        // 2. Drain timeout while uncancellable lease remains active -> returns backup_busy without touching DB or files!
        let timeout_err = restore_snapshot_blocking_with_options(
            &state,
            &backup_path,
            "valid-pass",
            Duration::from_millis(50),
            None,
        )
        .unwrap_err();
        assert_eq!(timeout_err.code, "backup_busy");

        drop(_active_lease);

        let reader = state.db_read().unwrap();
        let live_title: String = reader
            .query_row("SELECT title FROM course WHERE id = 'c_orig'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(live_title, "Original Live Course");
        assert_eq!(
            fs::read(dir.path().join("materials").join("live.pdf")).unwrap(),
            b"LIVE_BYTES"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn tdd_4_remote_pull_dry_run_skips_barrier_while_apply_shares_barrier_and_preserves_device_id() {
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

        // Remote device pushes snapshot
        let dir_remote = tempdir().unwrap();
        let state_remote = make_file_backed_state(dir_remote.path());
        {
            let conn = state_remote.db_write().unwrap();
            let now = now_millis();
            conn.execute(
                "INSERT INTO course (id, title, is_implicit, created_at, updated_at)
                 VALUES ('c_rem', 'Remote Snapshot Course', 0, ?1, ?1)",
                [now],
            )
            .unwrap();
            set_sync_config_with_https_policy(
                &conn,
                state_remote.secrets.as_ref(),
                &RemoteSyncConfigInput {
                    provider: RemoteSyncProvider::S3,
                    endpoint_url: server.uri(),
                    remote_path: "workspace.ksbackup".to_string(),
                    username: String::new(),
                    auth_mode: WebDavAuthMode::Basic,
                    bucket: "knowstar-sync".to_string(),
                    region: "auto".to_string(),
                    access_key_id: "AKIA_REMOTE".to_string(),
                    secret: Some("secret-remote".to_string()),
                    clear_secret: None,
                },
                false,
            )
            .unwrap();
        }
        fs::create_dir_all(dir_remote.path().join("materials")).unwrap();
        fs::write(dir_remote.path().join("materials").join("rem.pdf"), b"%PDF-remote").unwrap();
        push_snapshot_with_policy(&state_remote, "shared-pass", false, policy)
            .await
            .unwrap();

        // Local device configures sync
        let dir_local = tempdir().unwrap();
        let state_local = make_file_backed_state(dir_local.path());
        let local_dev_id = {
            let conn = state_local.db_write().unwrap();
            set_sync_config_with_https_policy(
                &conn,
                state_local.secrets.as_ref(),
                &RemoteSyncConfigInput {
                    provider: RemoteSyncProvider::S3,
                    endpoint_url: server.uri(),
                    remote_path: "workspace.ksbackup".to_string(),
                    username: String::new(),
                    auth_mode: WebDavAuthMode::Basic,
                    bucket: "knowstar-sync".to_string(),
                    region: "auto".to_string(),
                    access_key_id: "AKIA_LOCAL".to_string(),
                    secret: Some("secret-local".to_string()),
                    clear_secret: None,
                },
                false,
            )
            .unwrap()
            .device_id
        };

        // Hold an active WorkspaceLease: dry_run=true MUST skip the barrier and succeed without mutating!
        let active_lease = state_local.begin_workspace_lease().unwrap();
        let preview = pull_snapshot_with_policy(&state_local, "shared-pass", true, policy)
            .await
            .unwrap();
        assert!(preview.dry_run);
        assert!(!preview.applied);

        // dry_run=false MUST share the barrier and time out with backup_busy while active_lease is held!
        let busy_err = pull_snapshot_with_policy_and_timeout(
            &state_local,
            "shared-pass",
            false,
            policy,
            Duration::from_millis(50),
        )
        .await
        .unwrap_err();
        assert_eq!(busy_err.code, "backup_busy");

        // Verify local DB was NOT overwritten on drain timeout
        {
            let reader = state_local.db_read().unwrap();
            let cnt: i64 = reader
                .query_row("SELECT COUNT(*) FROM course WHERE id = 'c_rem'", [], |r| r.get(0))
                .unwrap();
            assert_eq!(cnt, 0);
        }

        // Release lease -> dry_run=false now succeeds and preserves local device_id & sync config
        drop(active_lease);
        let applied = pull_snapshot_with_policy(&state_local, "shared-pass", false, policy)
            .await
            .unwrap();
        assert!(applied.applied);

        let reader = state_local.db_read().unwrap();
        let title: String = reader
            .query_row("SELECT title FROM course WHERE id = 'c_rem'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(title, "Remote Snapshot Course");
        let view = get_sync_config_view(&reader, state_local.secrets.as_ref()).unwrap();
        assert_eq!(view.device_id, local_dev_id);
        assert_eq!(view.access_key_id, "AKIA_LOCAL");
        assert!(view.last_pulled_at.is_some());
    }

    #[test]
    fn tdd_5_first_post_restore_read_observes_atomic_snapshot_and_new_tasks_succeed() {
        let dir = tempdir().unwrap();
        let state = make_file_backed_state(dir.path());
        let now = now_millis();

        // 1. Seed target snapshot state ("V2_RESTORED" + "ASSET_V2_RESTORED" + ui_lang = "en-US")
        {
            let conn = state.db_write().unwrap();
            conn.execute(
                "INSERT INTO course (id, title, is_implicit, created_at, updated_at)
                 VALUES ('c_atom', 'V2_RESTORED', 0, ?1, ?1)",
                [now],
            )
            .unwrap();
            crate::settings::set_settings(
                &conn,
                &crate::settings::AppSettings {
                    ui_lang: "en-US".to_string(),
                    ..crate::settings::AppSettings::default()
                },
            )
            .unwrap();
        }
        fs::create_dir_all(dir.path().join("materials")).unwrap();
        fs::write(dir.path().join("materials").join("atom.txt"), b"ASSET_V2_RESTORED").unwrap();

        let backup_path = dir.path().join("atomic.ksbackup");
        export_snapshot_blocking(&state, &backup_path, "atomic-pass", false).unwrap();

        // 2. Mutate live workspace to pre-restore state ("V1_OLD" + "ASSET_V1_OLD" + ui_lang = "zh-CN") and warm DbReadPool & settings cache
        {
            let conn = state.db_write().unwrap();
            conn.execute("UPDATE course SET title = 'V1_OLD' WHERE id = 'c_atom'", [])
                .unwrap();
            crate::settings::set_settings(
                &conn,
                &crate::settings::AppSettings {
                    ui_lang: "zh-CN".to_string(),
                    ..crate::settings::AppSettings::default()
                },
            )
            .unwrap();
        }
        fs::write(dir.path().join("materials").join("atom.txt"), b"ASSET_V1_OLD").unwrap();
        {
            let warm_reader = state.db_read().unwrap();
            assert!(warm_reader.is_pooled());
            let t: String = warm_reader
                .query_row("SELECT title FROM course WHERE id = 'c_atom'", [], |r| r.get(0))
                .unwrap();
            assert_eq!(t, "V1_OLD");
            assert_eq!(crate::settings::get_settings(&warm_reader).unwrap().ui_lang, "zh-CN");
        }

        // 3. During post_dir_swap_hook (materials/ already swapped to V2, SQLite not yet overwritten),
        // launch concurrent DB + URI asset readers calling state.db_read() and state.with_uri_asset_read()!
        let (hook_tx, hook_rx) = std::sync::mpsc::channel::<()>();
        let (asset_hook_tx, asset_hook_rx) = std::sync::mpsc::channel::<()>();
        let state_reader = Arc::clone(&state);
        let asset_path = dir.path().join("materials").join("atom.txt");
        let asset_path2 = asset_path.clone();
        let reader_handle = std::thread::spawn(move || {
            hook_rx.recv().unwrap();
            let conn = state_reader.db_read().unwrap();
            let db_title: String = conn
                .query_row("SELECT title FROM course WHERE id = 'c_atom'", [], |r| r.get(0))
                .unwrap();
            let ui_lang = crate::settings::get_settings(&conn).unwrap().ui_lang;
            let file_bytes = fs::read(&asset_path).unwrap();
            (conn.is_pooled(), db_title, ui_lang, file_bytes)
        });
        let state_uri_reader = Arc::clone(&state);
        let uri_reader_handle = std::thread::spawn(move || {
            asset_hook_rx.recv().unwrap();
            state_uri_reader.with_uri_asset_read(|| {
                let conn = state_uri_reader.db_read().unwrap();
                let db_title: String = conn
                    .query_row("SELECT title FROM course WHERE id = 'c_atom'", [], |r| r.get(0))
                    .unwrap();
                let bytes = fs::read(&asset_path2).unwrap();
                (db_title, bytes)
            })
        });

        let hook = || {
            let _ = hook_tx.send(());
            let _ = asset_hook_tx.send(());
            std::thread::sleep(Duration::from_millis(40));
            Ok(())
        };
        restore_snapshot_blocking_with_options(
            &state,
            &backup_path,
            "atomic-pass",
            Duration::from_secs(5),
            Some(&hook),
        )
        .unwrap();

        let (is_pooled, first_db_title, first_ui_lang, first_file_bytes) =
            reader_handle.join().unwrap();
        let (uri_db_title, uri_file_bytes) = uri_reader_handle.join().unwrap();
        assert!(is_pooled, "Post-restore DbReadPool must be re-initialized for WAL reads");
        assert_eq!(
            first_db_title, "V2_RESTORED",
            "First post-restore db_read() observed torn pre-restore DB row alongside post-restore filesystem"
        );
        assert_eq!(first_ui_lang, "en-US", "Settings cache must be invalidated on restore");
        assert_eq!(first_file_bytes, b"ASSET_V2_RESTORED");
        assert_eq!(uri_db_title, "V2_RESTORED");
        assert_eq!(uri_file_bytes, b"ASSET_V2_RESTORED");

        // 4. Verify new leases and writes succeed cleanly after restore
        let post_lease = state.begin_workspace_lease().unwrap();
        {
            let conn = state.db_write_in_generation(post_lease.generation()).unwrap();
            crate::materials::course_create(&conn, "Post-Restore New Course", None).unwrap();
        }
        drop(post_lease);
    }

    #[test]
    fn tdd_6_complete_rollback_reopens_workspace_while_incomplete_rollback_blocks_subsequent_writes() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        let state = make_file_backed_state(root);
        let now = now_millis();

        // 1. Export Snapshot A
        {
            let conn = state.db_write().unwrap();
            conn.execute(
                "INSERT INTO course (id, title, is_implicit, created_at, updated_at)
                 VALUES ('c_rb', 'Snapshot A', 0, ?1, ?1)",
                [now],
            )
            .unwrap();
        }
        fs::create_dir_all(root.join("materials")).unwrap();
        fs::write(root.join("materials").join("doc.txt"), b"SNAP_A").unwrap();
        let backup_path = root.join("rb.ksbackup");
        export_snapshot_blocking(&state, &backup_path, "rb-pass", false).unwrap();

        // Advance workspace to Live State B
        {
            let conn = state.db_write().unwrap();
            conn.execute("UPDATE course SET title = 'Live State B' WHERE id = 'c_rb'", [])
                .unwrap();
        }
        fs::write(root.join("materials").join("doc.txt"), b"LIVE_B").unwrap();

        // Part A: Mid-apply failure with COMPLETE rollback -> restores Live State B and reopens workspace!
        let fail_clean = || {
            let pending = snapshot::ensure_workspace_recovered(root).unwrap_err();
            assert_eq!(pending.code, "backup_rollback_incomplete");
            Err(AppError::unknown("simulated mid-apply error"))
        };
        let err_a = restore_snapshot_blocking_with_options(
            &state,
            &backup_path,
            "rb-pass",
            Duration::from_secs(5),
            Some(&fail_clean),
        )
        .unwrap_err();
        assert_eq!(err_a.code, "unknown");
        snapshot::ensure_workspace_recovered(root).unwrap();

        {
            let reader = state.db_read().unwrap();
            assert!(reader.is_pooled());
            let title: String = reader
                .query_row("SELECT title FROM course WHERE id = 'c_rb'", [], |r| r.get(0))
                .unwrap();
            assert_eq!(title, "Live State B");
        }
        assert_eq!(fs::read(root.join("materials").join("doc.txt")).unwrap(), b"LIVE_B");

        // Workspace must accept new leases & writes after a complete rollback
        {
            let lease = state.begin_workspace_lease().unwrap();
            let conn = state.db_write_in_generation(lease.generation()).unwrap();
            conn.execute("UPDATE course SET title = 'Live State B2' WHERE id = 'c_rb'", [])
                .unwrap();
        }

        // Part B: Mid-apply failure with INCOMPLETE rollback -> preserves .restore-safety/ and blocks all subsequent writes/leases!
        let fail_incomplete = || {
            let newest_safety = fs::read_dir(root.join(".restore-safety"))
                .unwrap()
                .filter_map(|e| e.ok().map(|x| x.path()))
                .filter(|p| p.is_dir())
                .max()
                .unwrap();
            fs::rename(newest_safety.join("materials"), newest_safety.join("moved-materials"))?;
            fs::rename(newest_safety.join("knowstar.db"), newest_safety.join("moved.db"))?;
            fs::write(newest_safety.join("knowstar.db"), b"")?;
            Err(AppError::unknown("injected catastrophic apply failure"))
        };
        let err_b = restore_snapshot_blocking_with_options(
            &state,
            &backup_path,
            "rb-pass",
            Duration::from_secs(5),
            Some(&fail_incomplete),
        )
        .unwrap_err();
        assert_eq!(err_b.code, "backup_rollback_incomplete");
        assert!(
            err_b.message.contains(".restore-safety"),
            "Incomplete rollback error must surface safety backup recovery path: {err_b}"
        );

        // Verify .restore-safety/<dir>/.rollback-incomplete marker exists
        let has_marker = fs::read_dir(root.join(".restore-safety"))
            .unwrap()
            .filter_map(|e| e.ok().map(|x| x.path()))
            .any(|p| p.join(crate::backup::snapshot::INCOMPLETE_ROLLBACK_MARKER).is_file());
        assert!(has_marker, "Incomplete rollback safety directory must be marked for retention");

        // Subsequent writes and new background leases MUST be blocked with backup_rollback_incomplete!
        let write_err = match state.db_write() {
            Ok(_) => panic!("state.db_write() must be blocked after backup_rollback_incomplete"),
            Err(e) => e,
        };
        assert_eq!(write_err.code, "backup_rollback_incomplete");

        let lease_err = match state.begin_workspace_lease() {
            Ok(_) => panic!("state.begin_workspace_lease() must be blocked after backup_rollback_incomplete"),
            Err(e) => e,
        };
        assert_eq!(lease_err.code, "backup_rollback_incomplete");

        // Simulate a fresh process: the in-memory maintenance registry is gone.
        drop(state);
        let pending = snapshot::ensure_workspace_recovered(root).unwrap_err();
        assert_eq!(pending.code, "backup_rollback_incomplete");
        assert!(pending.message.contains(snapshot::INCOMPLETE_ROLLBACK_MARKER));
        assert!(pending.message.contains(".rollback-resolved"));
    }

    #[test]
    fn v16_workspace_backup_upgrades_to_latest_and_restores_pre_upgrade_v16_snapshot() {
        use crate::db::{LATEST_SCHEMA_VERSION, open_db_at_schema_version};
        use crate::learning::review::{
            CreateFlashcardInput, create_flashcard, flashcards_list_scoped, review_due_cards_scoped,
        };

        let dir = tempdir().unwrap();
        let root = dir.path();
        let db_path = root.join("knowstar.db");
        let materials_dir = root.join("materials");
        fs::create_dir_all(&materials_dir).unwrap();
        fs::write(materials_dir.join("lec1.pdf"), b"%PDF-1.4-v16-lec1").unwrap();
        fs::write(materials_dir.join("lec2.pdf"), b"%PDF-1.4-v16-lec2").unwrap();

        let passphrase = "pre-upgrade-v16-passphrase";
        let v16_backup_path = root.join("pre-upgrade-v0.6.0.ksbackup");

        // 1. Create a genuine v16 (v0.6.0) SQLite workspace and export a pre-upgrade .ksbackup snapshot
        {
            let v16_conn = open_db_at_schema_version(&db_path, 16).unwrap();
            let ver_v16: i32 = v16_conn
                .query_row("PRAGMA user_version;", [], |r| r.get(0))
                .unwrap();
            assert_eq!(ver_v16, 16);
            assert!(
                v16_conn.prepare("SELECT material_id FROM flashcard").is_err(),
                "v16 schema must precede migration 0017_flashcard_material.sql"
            );

            let now = 1_760_000_000_000_i64;
            v16_conn
                .execute_batch(&format!(
                    "INSERT INTO course (id, title, is_implicit, created_at, updated_at)
                     VALUES ('c_v16', 'Probability & Statistics', 0, {now}, {now});
                     INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
                     VALUES
                       ('m_prob_1', 'c_v16', 'pdf', 'Lecture 1.pdf', 'materials/lec1.pdf', 'sha_lec1', 12, 'ready', {now}, {now}),
                       ('m_prob_2', 'c_v16', 'pdf', 'Lecture 2.pdf', 'materials/lec2.pdf', 'sha_lec2', 15, 'ready', {now}, {now});
                     INSERT INTO flashcard (id, course_id, kp_id, front, back, tags_json, source_task_id, created_at, updated_at)
                     VALUES ('fc_v16_legacy', 'c_v16', NULL, 'Bayes Theorem', 'P(A|B) = P(B|A)P(A)/P(B)', '[\"legacy\"]', NULL, {now}, {now});
                     INSERT INTO review_card (id, course_id, flashcard_id, kp_id, front, back, state, reps, lapses, stability, difficulty, due_at, created_at, updated_at)
                     VALUES ('rc_v16_legacy', 'c_v16', 'fc_v16_legacy', NULL, 'Bayes Theorem', 'P(A|B) = P(B|A)P(A)/P(B)', 'new', 0, 0, 0.0, 0.0, {now}, {now}, {now});"
                ))
                .unwrap();

            let (zip_bytes, v16_manifest) =
                build_workspace_snapshot_zip(&v16_conn, root, "0.6.0", false).unwrap();
            assert_eq!(v16_manifest.schema_version, 16);
            assert_eq!(v16_manifest.app_version, "0.6.0");
            let encrypted = crypto::encrypt_bytes(&zip_bytes, passphrase).unwrap();
            assert_eq!(&encrypted[..6], b"KSBK\0\x01");
            snapshot::write_atomic_file(&v16_backup_path, &encrypted).unwrap();
        }

        let inspected = inspect_snapshot_blocking(&v16_backup_path, passphrase).unwrap();
        assert_eq!(inspected.schema_version, 16);
        assert_eq!(inspected.app_version, "0.6.0");

        // 2. Reopen the v16 workspace and apply all pending migrations.
        let state = make_file_backed_state(root);
        {
            let reader = state.db_read().unwrap();
            assert!(reader.is_pooled());
            let version: i32 = reader
                .query_row("PRAGMA user_version;", [], |r| r.get(0))
                .unwrap();
            assert_eq!(version, LATEST_SCHEMA_VERSION);

            // Legacy flashcard must NOT be guessed to either m_prob_1 or m_prob_2
            let legacy_mat: Option<String> = reader
                .query_row(
                    "SELECT material_id FROM flashcard WHERE id = 'fc_v16_legacy'",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(legacy_mat, None);

            let course_cards = flashcards_list_scoped(&reader, Some("c_v16"), None, None).unwrap();
            assert_eq!(course_cards.len(), 1);
            assert_eq!(course_cards[0].id, "fc_v16_legacy");

            let file1_cards =
                flashcards_list_scoped(&reader, Some("c_v16"), None, Some("m_prob_1")).unwrap();
            assert!(
                file1_cards.is_empty(),
                "Legacy unassigned v16 flashcard must not be guessed into file-scoped m_prob_1 view"
            );
        }

        // 3. Mutate the upgraded workspace (add a v17 material-scoped flashcard + alter files)
        let created_v17_id = {
            let mut writer = state.db_write().unwrap();
            let fc_new = create_flashcard(
                &mut writer,
                CreateFlashcardInput {
                    course_id: Some("c_v16".to_string()),
                    material_id: Some("m_prob_1".to_string()),
                    plan_id: None,
                    kp_id: None,
                    front: "Law of Total Probability".to_string(),
                    back: "Sum over partition B_i of P(A|B_i)P(B_i)".to_string(),
                    tags: Some(vec!["v17-scoped".to_string()]),
                },
            )
            .unwrap();
            let stored_mat: Option<String> = writer
                .query_row(
                    "SELECT material_id FROM flashcard WHERE id = ?1",
                    [&fc_new.id],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(stored_mat.as_deref(), Some("m_prob_1"));
            let file1_cards =
                flashcards_list_scoped(&writer, Some("c_v16"), None, Some("m_prob_1")).unwrap();
            assert_eq!(file1_cards.len(), 1);
            assert_eq!(file1_cards[0].id, fc_new.id);
            fc_new.id
        };
        fs::write(materials_dir.join("lec1.pdf"), b"%PDF-1.4-v17-mutated").unwrap();
        fs::write(materials_dir.join("v17_extra.pdf"), b"%PDF-1.4-extra").unwrap();

        // 4. Restore the pre-upgrade v16 .ksbackup snapshot through the W0.2-B restore barrier
        let restore_res = restore_snapshot_blocking(&state, &v16_backup_path, passphrase).unwrap();
        assert_eq!(restore_res.manifest.schema_version, 16);
        assert_eq!(restore_res.manifest.app_version, "0.6.0");
        assert!(Path::new(&restore_res.safety_backup_path).exists());

        // 5. First post-restore pooled read sees the clean, migrated v16 snapshot.
        {
            let reader = state.db_read().unwrap();
            assert!(reader.is_pooled());
            let ver_after: i32 = reader
                .query_row("PRAGMA user_version;", [], |r| r.get(0))
                .unwrap();
            assert_eq!(ver_after, LATEST_SCHEMA_VERSION);

            let fk_violations: i64 = reader
                .prepare("PRAGMA foreign_key_check;")
                .unwrap()
                .query_map([], |_| Ok(1_i64))
                .unwrap()
                .count() as i64;
            assert_eq!(fk_violations, 0);

            let cards_after = flashcards_list_scoped(&reader, Some("c_v16"), None, None).unwrap();
            assert_eq!(cards_after.len(), 1);
            assert_eq!(cards_after[0].id, "fc_v16_legacy");
            assert!(cards_after.iter().all(|c| c.id != created_v17_id));
            let legacy_mat_after: Option<String> = reader
                .query_row(
                    "SELECT material_id FROM flashcard WHERE id = 'fc_v16_legacy'",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(legacy_mat_after, None);

            let due_after =
                review_due_cards_scoped(&reader, Some("c_v16"), None, None, None, Some(true))
                    .unwrap();
            assert_eq!(due_after.len(), 1);
            assert_eq!(due_after[0].id, "rc_v16_legacy");
        }
        assert_eq!(
            fs::read(materials_dir.join("lec1.pdf")).unwrap(),
            b"%PDF-1.4-v16-lec1"
        );
        assert_eq!(
            fs::read(materials_dir.join("lec2.pdf")).unwrap(),
            b"%PDF-1.4-v16-lec2"
        );
        assert!(!materials_dir.join("v17_extra.pdf").exists());

        // Post-restore v17 writes continue to work normally
        {
            let mut writer = state.db_write().unwrap();
            let post_restore_card = create_flashcard(
                &mut writer,
                CreateFlashcardInput {
                    course_id: Some("c_v16".to_string()),
                    material_id: Some("m_prob_2".to_string()),
                    plan_id: None,
                    kp_id: None,
                    front: "Variance identity".to_string(),
                    back: "Var(X) = E[X^2] - (E[X])^2".to_string(),
                    tags: None,
                },
            )
            .unwrap();
            let post_mat: Option<String> = writer
                .query_row(
                    "SELECT material_id FROM flashcard WHERE id = ?1",
                    [&post_restore_card.id],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(post_mat.as_deref(), Some("m_prob_2"));
        }
    }
}
