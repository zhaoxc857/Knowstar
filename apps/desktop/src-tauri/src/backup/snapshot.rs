//! Safe live SQLite Online Backup, deterministic workspace ZIP archiving,
//! manifest checksum validation, zip-slip/symlink defense, and staged restore
//! with pre-restore safety snapshots and automatic rollback.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::{Cursor, Read, Seek, Write};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use chrono::Utc;
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tempfile::{NamedTempFile, tempdir};
use uuid::Uuid;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime as ZipDateTime, ZipArchive, ZipWriter};

use crate::db::{LATEST_SCHEMA_VERSION, ensure_sqlite_vec, now_millis, run_migrations};
use crate::error::{AppError, AppResult};

pub const SNAPSHOT_FORMAT_VERSION: u32 = 1;
pub const KV_DEVICE_ID_KEY: &str = "backup_device_id";
pub const MAX_ARCHIVE_FILES: usize = 50_000;
pub const MAX_TOTAL_UNCOMPRESSED_BYTES: u64 = 2 * 1024 * 1024 * 1024; // 2 GiB
const MAX_MANIFEST_BYTES: u64 = 16 * 1024 * 1024; // 16 MiB
const MAX_SAFETY_BACKUPS_KEPT: usize = 5;
pub(crate) const INCOMPLETE_ROLLBACK_MARKER: &str = ".rollback-incomplete";
const SQLITE_HEADER_MAGIC: &[u8; 16] = b"SQLite format 3\0";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BackupFileEntry {
    pub rel_path: String,
    pub sha256: String,
    pub bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BackupManifest {
    pub format_version: u32,
    pub app_version: String,
    pub schema_version: i32,
    pub created_at: String,
    pub device_id: String,
    #[serde(default)]
    pub include_wallpapers: bool,
    #[serde(default)]
    pub total_bytes: u64,
    pub files: Vec<BackupFileEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BackupExportResult {
    pub output_path: String,
    pub bytes_written: u64,
    pub file_count: usize,
    pub manifest: BackupManifest,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BackupRestoreResult {
    pub restored_files: usize,
    pub safety_backup_path: String,
    pub restored_at: String,
    pub manifest: BackupManifest,
}

pub fn backup_corrupt(message: impl Into<String>) -> AppError {
    AppError::new("backup_corrupt", message)
}

pub fn backup_schema_incompatible(message: impl Into<String>) -> AppError {
    AppError::new("backup_schema_incompatible", message)
}

fn fixed_zip_mtime() -> ZipDateTime {
    ZipDateTime::from_date_and_time(2025, 1, 1, 0, 0, 0).expect("valid constant zip timestamp")
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut hex = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

pub(super) fn read_device_id(conn: &Connection) -> AppResult<Option<String>> {
    let existing: Option<String> = conn
        .query_row(
            "SELECT value FROM kv WHERE key = ?1",
            [KV_DEVICE_ID_KEY],
            |row| row.get(0),
        )
        .optional()?;

    Ok(existing
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty()))
}

pub(super) fn save_device_id(conn: &Connection, id: &str) -> AppResult<()> {
    let now = now_millis();
    conn.execute(
        "INSERT INTO kv (key, value, updated_at) VALUES (?1, ?2, ?3)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
        params![KV_DEVICE_ID_KEY, id, now],
    )?;
    Ok(())
}

pub fn get_or_create_device_id(conn: &Connection) -> AppResult<String> {
    if let Some(id) = read_device_id(conn)? {
        return Ok(id);
    }
    let id = format!("ks-{}", Uuid::now_v7());
    save_device_id(conn, &id)?;
    Ok(id)
}

/// Safely creates a consistent point-in-time SQLite database file from an active
/// (possibly WAL-mode) connection using SQLite's Online Backup API.
/// Never raw-copies a live WAL database file.
pub fn backup_sqlite_to_file(src_conn: &Connection, dst_path: &Path) -> AppResult<()> {
    ensure_sqlite_vec();
    if let Some(parent) = dst_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }

    for suffix in ["", "-wal", "-shm"] {
        let candidate = if suffix.is_empty() {
            dst_path.to_path_buf()
        } else {
            PathBuf::from(format!("{}{}", dst_path.display(), suffix))
        };
        if candidate.exists() {
            let _ = fs::remove_file(&candidate);
        }
    }

    let mut dst_conn = Connection::open(dst_path)?;
    {
        let backup = rusqlite::backup::Backup::new(src_conn, &mut dst_conn)?;
        backup.run_to_completion(100, Duration::from_millis(25), None)?;
    }

    // Consolidate snapshot into a standalone single-file SQLite DB with no WAL sidecars.
    dst_conn.execute_batch("PRAGMA journal_mode = DELETE; PRAGMA synchronous = FULL;")?;
    let integrity: String =
        dst_conn.query_row("PRAGMA integrity_check;", [], |row| row.get(0))?;
    if !integrity.eq_ignore_ascii_case("ok") {
        return Err(AppError::db(format!(
            "SQLite online backup integrity check failed: {integrity}"
        )));
    }
    dst_conn
        .close()
        .map_err(|(_, err)| AppError::db(format!("Failed closing backup SQLite handle: {err}")))?;

    Ok(())
}

fn upgrade_staged_sqlite(path: &Path) -> AppResult<Connection> {
    let mut db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    run_migrations(&mut db)
        .map_err(|err| backup_corrupt(format!("Failed upgrading staged knowstar.db: {err}")))?;
    // Keep the migrated snapshot self-contained when the staging handle closes.
    db.execute_batch("PRAGMA journal_mode = DELETE;")?;
    Ok(db)
}

/// Safely restores a verified snapshot SQLite file into an active connection using
/// SQLite's Online Backup API, re-applying KnowStar WAL PRAGMAs and forward migrations.
pub fn restore_sqlite_from_file(src_path: &Path, dst_conn: &mut Connection) -> AppResult<()> {
    ensure_sqlite_vec();
    let staging;
    let mut src_conn = Connection::open_with_flags(src_path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let version: i32 = src_conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if !(1..=LATEST_SCHEMA_VERSION).contains(&version) {
        return Err(backup_schema_incompatible(format!(
            "Unsupported SQLite snapshot version {version}"
        )));
    }
    // Archive restores have already migrated their staging file. A direct
    // SQLite restore must also prove it can upgrade before replacing dst_conn.
    if version < LATEST_SCHEMA_VERSION {
        staging = tempdir()?;
        let copy = staging.path().join("knowstar.db");
        backup_sqlite_to_file(&src_conn, &copy)?;
        src_conn = upgrade_staged_sqlite(&copy)?;
    }
    crate::db::review_schema(&src_conn, LATEST_SCHEMA_VERSION)?;
    {
        let backup = rusqlite::backup::Backup::new(&src_conn, dst_conn)?;
        backup.run_to_completion(100, Duration::from_millis(25), None)?;
    }
    src_conn
        .close()
        .map_err(|(_, err)| AppError::db(format!("Failed closing staged SQLite handle: {err}")))?;

    run_migrations(dst_conn)?;
    crate::learning_activity::sessions::interrupt(dst_conn)?;
    crate::settings::invalidate_settings_cache(dst_conn);
    crate::appearance::invalidate_appearance_cache(dst_conn);
    Ok(())
}

// The restore limits count the manifest as an entry and include its uncompressed bytes.
fn check_export_limits(files: usize, data_bytes: u64, manifest_bytes: u64) -> AppResult<()> {
    if files >= MAX_ARCHIVE_FILES {
        return Err(AppError::export_failed(
            "Backup exceeds the archive file count limit",
        ));
    }
    if manifest_bytes > MAX_MANIFEST_BYTES {
        return Err(AppError::export_failed(
            "Backup manifest exceeds the 16 MiB restore limit",
        ));
    }
    if data_bytes.saturating_add(manifest_bytes) > MAX_TOTAL_UNCOMPRESSED_BYTES {
        return Err(AppError::export_failed(
            "Backup exceeds the 2 GiB restore limit",
        ));
    }
    Ok(())
}

pub(super) fn check_output_size(bytes: u64, max_bytes: u64) -> AppResult<()> {
    if bytes > max_bytes {
        return Err(AppError::export_failed(format!(
            "Encrypted backup exceeds the restore limit of {max_bytes} bytes"
        )));
    }
    Ok(())
}

/// Validates a relative path inside a `.ksbackup` ZIP archive against zip-slip,
/// absolute paths, drive letters, backslashes, control characters, and unexpected top-level dirs.
pub fn validate_archive_rel_path(raw: &str) -> AppResult<String> {
    if raw.is_empty() {
        return Err(backup_corrupt("Archive entry has an empty path"));
    }
    if raw.contains(['\0', '\r', '\n', '\\']) {
        return Err(backup_corrupt(format!(
            "Archive entry contains forbidden path characters: {raw:?}"
        )));
    }
    if raw.starts_with('/') || raw.ends_with('/') {
        return Err(backup_corrupt(format!(
            "Archive entry must be a relative file path without leading/trailing slash: {raw}"
        )));
    }

    let bytes = raw.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Err(backup_corrupt(format!(
            "Archive entry cannot contain a Windows drive prefix: {raw}"
        )));
    }

    let mut segments: Vec<&str> = Vec::new();
    for seg in raw.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." || seg.ends_with('.') || seg.ends_with(' ') {
            return Err(backup_corrupt(format!(
                "Archive entry contains invalid or traversal path segment: {raw}"
            )));
        }
        let stem = seg.split('.').next().unwrap_or(seg).to_ascii_uppercase();
        if matches!(
            stem.as_str(),
            "CON"
                | "PRN"
                | "AUX"
                | "NUL"
                | "COM1"
                | "COM2"
                | "COM3"
                | "COM4"
                | "COM5"
                | "COM6"
                | "COM7"
                | "COM8"
                | "COM9"
                | "LPT1"
                | "LPT2"
                | "LPT3"
                | "LPT4"
                | "LPT5"
                | "LPT6"
                | "LPT7"
                | "LPT8"
                | "LPT9"
        ) {
            return Err(backup_corrupt(format!(
                "Archive entry uses reserved Windows device name: {raw}"
            )));
        }
        segments.push(seg);
    }

    for comp in Path::new(raw).components() {
        if !matches!(comp, Component::Normal(_)) {
            return Err(backup_corrupt(format!(
                "Archive entry contains non-normal path component: {raw}"
            )));
        }
    }

    let allowed = matches!(
        segments.as_slice(),
        ["manifest.json"]
            | ["knowstar.db"]
            | ["materials" | "mistakes" | "wallpapers", _, ..]
    );

    if !allowed {
        return Err(backup_corrupt(format!(
            "Archive entry is outside allowed workspace roots: {raw}"
        )));
    }

    Ok(raw.to_string())
}

fn validate_archive_dir_path(raw: &str) -> AppResult<()> {
    let trimmed = raw.trim_end_matches('/');
    if trimmed.is_empty()
        || trimmed.contains(['\0', '\r', '\n', '\\'])
        || trimmed.starts_with('/')
    {
        return Err(backup_corrupt(format!(
            "Invalid directory entry in archive: {raw:?}"
        )));
    }
    let segments: Vec<&str> = trimmed.split('/').collect();
    if segments
        .iter()
        .any(|s| s.is_empty() || *s == "." || *s == "..")
    {
        return Err(backup_corrupt(format!(
            "Traversal directory entry in archive: {raw}"
        )));
    }
    if !matches!(
        segments.first().copied(),
        Some("materials" | "mistakes" | "wallpapers")
    ) {
        return Err(backup_corrupt(format!(
            "Directory entry outside allowed workspace roots: {raw}"
        )));
    }
    Ok(())
}

fn is_workspace_link(meta: &fs::Metadata) -> bool {
    // Junctions on Windows can escape the workspace just like symbolic links.
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

// Only compare with the entries actually streamed into (or verified from) the
// archive. Never open a path supplied by the database.
fn check_review_assets(db: &Path, manifest: &BackupManifest) -> AppResult<()> {
    if manifest.schema_version < 19 {
        return Ok(());
    }
    let conn = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    if conn.prepare("PRAGMA foreign_key_check")?.exists([])? {
        return Err(backup_corrupt("Broken foreign keys in workspace snapshot"));
    }
    // The original figure-only v19 stores PNGs inside SQLite. Require its
    // complete schema before accepting the absence of external review images.
    let schema = crate::db::review_schema(&conn, manifest.schema_version)
        .map_err(|err| backup_corrupt(format!("Invalid review schema: {err}")))?;
    if !schema.sources {
        return Ok(());
    }
    let entries: HashMap<_, _> = manifest.files.iter().map(|f| (f.rel_path.as_str(), f)).collect();
    let mut stmt = conn.prepare("SELECT rel_path, sha256, byte_len, mime FROM rs_image")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let path: String = row.get(0)?;
        let sha: String = row.get(1)?;
        let bytes: i64 = row.get(2)?;
        let mime: String = row.get(3)?;
        if !crate::materials::review_source::valid_image_entry(&path, &sha, &mime, bytes)
            || !entries.get(path.as_str()).is_some_and(|f| f.bytes == bytes as u64 && f.sha256 == sha)
        {
            return Err(backup_corrupt("Missing or damaged review image"));
        }
    }
    Ok(())
}

fn collect_regular_files_recursively(
    root_dir: &Path,
    rel_prefix: &str,
    out: &mut Vec<(String, PathBuf)>,
) -> AppResult<()> {
    if !root_dir.exists() {
        return Ok(());
    }
    let root_meta = fs::symlink_metadata(root_dir)?;
    if is_workspace_link(&root_meta) || !root_meta.is_dir() {
        return Ok(());
    }

    let mut stack: Vec<(PathBuf, String)> = vec![(root_dir.to_path_buf(), rel_prefix.to_string())];
    while let Some((dir, prefix)) = stack.pop() {
        let mut children: Vec<PathBuf> = Vec::new();
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            children.push(entry.path());
        }
        children.sort();

        for path in children {
            let meta = fs::symlink_metadata(&path)?;
            if is_workspace_link(&meta) {
                // Never follow or package symlinks to avoid escaping data_dir.
                continue;
            }
            let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if prefix.starts_with("materials/") && prefix.matches('/').count() == 1
                && file_name.starts_with(".review-staging") && meta.is_dir()
            {
                continue;
            }
            let rel_path = format!("{prefix}/{file_name}");
            if meta.is_dir() {
                stack.push((path, rel_path));
            } else if meta.is_file() {
                check_export_limits(out.len() + 1, meta.len(), 0)?;
                let validated = validate_archive_rel_path(&rel_path)?;
                out.push((validated, path));
            }
        }
    }

    Ok(())
}

/// Creates a deterministic plaintext ZIP snapshot of the live SQLite database and
/// workspace asset directories (`materials/`, `mistakes/`, optional `wallpapers/`),
/// plus `manifest.json` with SHA-256 checksums for every file.
pub fn build_workspace_snapshot_zip(
    conn: &Connection,
    data_dir: &Path,
    app_version: &str,
    include_wallpapers: bool,
) -> AppResult<(Vec<u8>, BackupManifest)> {
    let mut cursor = Cursor::new(Vec::new());
    let manifest =
        write_workspace_snapshot_zip(conn, data_dir, app_version, include_wallpapers, &mut cursor)?;
    Ok((cursor.into_inner(), manifest))
}

pub(super) fn write_workspace_snapshot_zip(
    conn: &Connection,
    data_dir: &Path,
    app_version: &str,
    include_wallpapers: bool,
    output: impl Write + Seek,
) -> AppResult<BackupManifest> {
    let device_id = get_or_create_device_id(conn)?;
    let schema_version: i32 = conn.query_row("PRAGMA user_version;", [], |row| row.get(0))?;

    let tmp = tempdir()?;
    let tmp_db_path = tmp.path().join("knowstar.db");
    backup_sqlite_to_file(conn, &tmp_db_path)?;

    let mut sources: Vec<(String, PathBuf)> = vec![("knowstar.db".to_string(), tmp_db_path.clone())];
    collect_regular_files_recursively(&data_dir.join("materials"), "materials", &mut sources)?;
    collect_regular_files_recursively(&data_dir.join("mistakes"), "mistakes", &mut sources)?;
    if include_wallpapers {
        collect_regular_files_recursively(
            &data_dir.join("wallpapers"),
            "wallpapers",
            &mut sources,
        )?;
    }

    sources.sort_by(|a, b| a.0.cmp(&b.0));
    let mut names = HashSet::with_capacity(sources.len());
    let mut source_bytes = 0u64;
    for (name, path) in &sources {
        if !names.insert(name.to_ascii_lowercase()) {
            return Err(AppError::export_failed(format!("Duplicate archive path: {name}")));
        }
        source_bytes = source_bytes.saturating_add(fs::metadata(path)?.len());
    }
    check_export_limits(sources.len(), source_bytes, 0)?;

    let mut manifest_files: Vec<BackupFileEntry> = Vec::with_capacity(sources.len());
    let mut total_bytes: u64 = 0;

    {
        let mut zip = ZipWriter::new(output);
        let options = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .last_modified_time(fixed_zip_mtime());

        let mut buf = [0u8; 64 * 1024];
        for (rel_path, disk_path) in &sources {
            zip.start_file(rel_path, options)
                .map_err(|e| AppError::export_failed(format!("ZIP start_file failed: {e}")))?;

            let mut file = File::open(disk_path)?;
            let mut hasher = Sha256::new();
            let mut file_bytes: u64 = 0;
            loop {
                let n = file.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                // A source can grow after the preflight metadata check.
                total_bytes = total_bytes.saturating_add(n as u64);
                check_export_limits(sources.len(), total_bytes, 0)?;
                hasher.update(&buf[..n]);
                zip.write_all(&buf[..n])
                    .map_err(|e| AppError::export_failed(format!("ZIP write failed: {e}")))?;
                file_bytes = file_bytes.saturating_add(n as u64);
            }

            let sha256 = hex_encode(&hasher.finalize());
            manifest_files.push(BackupFileEntry {
                rel_path: rel_path.clone(),
                sha256,
                bytes: file_bytes,
            });
        }

        let manifest = BackupManifest {
            format_version: SNAPSHOT_FORMAT_VERSION,
            app_version: app_version.to_string(),
            schema_version,
            created_at: Utc::now().to_rfc3339(),
            device_id,
            include_wallpapers,
            total_bytes,
            files: manifest_files,
        };

        check_review_assets(&tmp_db_path, &manifest)?;
        let manifest_json = serde_json::to_vec_pretty(&manifest)?;
        check_export_limits(sources.len(), total_bytes, manifest_json.len() as u64)?;
        zip.start_file("manifest.json", options)
            .map_err(|e| AppError::export_failed(format!("ZIP start_file failed: {e}")))?;
        zip.write_all(&manifest_json)
            .map_err(|e| AppError::export_failed(format!("ZIP write failed: {e}")))?;
        zip.finish()
            .map_err(|e| AppError::export_failed(format!("ZIP finish failed: {e}")))?;

        Ok(manifest)
    }
}

fn is_forbidden_unix_mode(mode: u32) -> bool {
    let file_type = mode & 0o170000;
    // Reject symlinks (0o120000), FIFOs (0o010000), char/block devices (0o020000, 0o060000), sockets (0o140000).
    matches!(
        file_type,
        0o120000 | 0o010000 | 0o020000 | 0o060000 | 0o140000
    )
}

fn validate_and_inspect_zip_internal(
    input: impl Read + Seek,
    extract_root: Option<&Path>,
) -> AppResult<BackupManifest> {
    let mut archive = ZipArchive::new(input)
        .map_err(|e| backup_corrupt(format!("Backup payload is not a valid ZIP archive: {e}")))?;

    if archive.len() > MAX_ARCHIVE_FILES {
        return Err(backup_corrupt(format!(
            "Backup archive exceeds maximum file count ({MAX_ARCHIVE_FILES})"
        )));
    }

    let mut seen_entries: HashSet<String> = HashSet::new();
    let mut seen_entries_lower: HashSet<String> = HashSet::new();
    let mut computed_files: HashMap<String, (u64, String)> = HashMap::new();
    let mut manifest_bytes: Option<Vec<u8>> = None;
    let mut db_header_prefix: Option<Vec<u8>> = None;
    let mut total_uncompressed: u64 = 0;

    let mut buf = [0u8; 64 * 1024];

    for idx in 0..archive.len() {
        let mut entry = archive
            .by_index(idx)
            .map_err(|e| backup_corrupt(format!("Failed reading ZIP entry #{idx}: {e}")))?;

        let raw_name = entry
            .name()
            .map_err(|e| backup_corrupt(format!("Invalid ZIP entry name at #{idx}: {e}")))?
            .into_owned();
        if entry.is_symlink() || entry.unix_mode().is_some_and(is_forbidden_unix_mode) {
            return Err(backup_corrupt(format!(
                "Archive contains forbidden symlink or special file entry: {raw_name}"
            )));
        }

        if entry.is_dir() {
            validate_archive_dir_path(&raw_name)?;
            continue;
        }

        let rel_path = validate_archive_rel_path(&raw_name)?;
        if !seen_entries.insert(rel_path.clone())
            || !seen_entries_lower.insert(rel_path.to_ascii_lowercase())
        {
            return Err(backup_corrupt(format!(
                "Duplicate or case-colliding file entry in backup archive: {rel_path}"
            )));
        }

        if rel_path == "manifest.json" {
            let mut raw = Vec::new();
            let mut limited = (&mut entry).take(MAX_MANIFEST_BYTES + 1);
            limited.read_to_end(&mut raw)?;
            if raw.len() as u64 > MAX_MANIFEST_BYTES {
                return Err(backup_corrupt("manifest.json exceeds maximum allowed size"));
            }
            total_uncompressed = total_uncompressed.saturating_add(raw.len() as u64);
            if total_uncompressed > MAX_TOTAL_UNCOMPRESSED_BYTES {
                return Err(backup_corrupt("Backup archive exceeds uncompressed size limit"));
            }
            manifest_bytes = Some(raw);
            continue;
        }

        let mut out_file = if let Some(root) = extract_root {
            let dest = safe_join_under(root, &rel_path)?;
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent)?;
                ensure_no_symlink_components(root, parent)?;
            }
            Some(File::create(&dest)?)
        } else {
            None
        };

        let mut hasher = Sha256::new();
        let mut file_bytes: u64 = 0;
        let mut prefix_capture = if rel_path == "knowstar.db" {
            Some(Vec::with_capacity(100))
        } else {
            None
        };

        loop {
            let n = entry.read(&mut buf)?;
            if n == 0 {
                break;
            }
            file_bytes = file_bytes.saturating_add(n as u64);
            total_uncompressed = total_uncompressed.saturating_add(n as u64);
            if total_uncompressed > MAX_TOTAL_UNCOMPRESSED_BYTES {
                return Err(backup_corrupt("Backup archive exceeds uncompressed size limit"));
            }
            hasher.update(&buf[..n]);
            if let Some(ref mut prefix) = prefix_capture
                && prefix.len() < 100
            {
                let need = (100 - prefix.len()).min(n);
                prefix.extend_from_slice(&buf[..need]);
            }
            if let Some(ref mut f) = out_file {
                f.write_all(&buf[..n])?;
            }
        }

        if let Some(ref mut f) = out_file {
            f.sync_all()?;
        }
        if let Some(prefix) = prefix_capture {
            db_header_prefix = Some(prefix);
        }

        computed_files.insert(rel_path, (file_bytes, hex_encode(&hasher.finalize())));
    }

    let manifest_raw = manifest_bytes
        .ok_or_else(|| backup_corrupt("Backup archive is missing manifest.json"))?;
    let manifest: BackupManifest = serde_json::from_slice(&manifest_raw)
        .map_err(|e| backup_corrupt(format!("Invalid manifest.json in backup archive: {e}")))?;

    if manifest.format_version != SNAPSHOT_FORMAT_VERSION {
        return Err(backup_corrupt(format!(
            "Unsupported snapshot manifest formatVersion: {}",
            manifest.format_version
        )));
    }

    if manifest.schema_version < 1 {
        return Err(backup_corrupt(format!(
            "Invalid SQLite schemaVersion in manifest: {}",
            manifest.schema_version
        )));
    }
    if manifest.schema_version > LATEST_SCHEMA_VERSION {
        return Err(backup_schema_incompatible(format!(
            "Backup schema version ({}) is newer than this KnowStar build (max supported: {}). Please update KnowStar first.",
            manifest.schema_version, LATEST_SCHEMA_VERSION
        )));
    }

    let db_prefix = db_header_prefix
        .ok_or_else(|| backup_corrupt("Backup archive is missing knowstar.db"))?;
    if db_prefix.len() < 64 || &db_prefix[..16] != SQLITE_HEADER_MAGIC {
        return Err(backup_corrupt(
            "knowstar.db inside archive is not a valid SQLite 3 database",
        ));
    }
    let db_user_version = i32::from_be_bytes([
        db_prefix[60],
        db_prefix[61],
        db_prefix[62],
        db_prefix[63],
    ]);
    if db_user_version != manifest.schema_version {
        return Err(backup_corrupt(format!(
            "Schema version mismatch between manifest ({}) and knowstar.db ({db_user_version})",
            manifest.schema_version
        )));
    }

    let mut manifested_paths: HashSet<String> = HashSet::with_capacity(manifest.files.len());
    for entry in &manifest.files {
        let rel = validate_archive_rel_path(&entry.rel_path)?;
        if rel == "manifest.json" {
            return Err(backup_corrupt(
                "manifest.json must not list itself in files[]",
            ));
        }
        if !manifested_paths.insert(rel.clone()) {
            return Err(backup_corrupt(format!(
                "Duplicate entry in manifest.json: {rel}"
            )));
        }
        let Some((actual_bytes, actual_sha)) = computed_files.get(&rel) else {
            return Err(backup_corrupt(format!(
                "Manifest file missing from archive: {rel}"
            )));
        };
        if *actual_bytes != entry.bytes {
            return Err(backup_corrupt(format!(
                "Byte size mismatch for {rel}: manifest={}, actual={actual_bytes}",
                entry.bytes
            )));
        }
        if !actual_sha.eq_ignore_ascii_case(&entry.sha256) {
            return Err(backup_corrupt(format!(
                "SHA-256 checksum mismatch for {rel}"
            )));
        }
    }

    if !manifested_paths.contains("knowstar.db") {
        return Err(backup_corrupt(
            "manifest.json must include knowstar.db checksum entry",
        ));
    }

    for actual_path in computed_files.keys() {
        if !manifested_paths.contains(actual_path) {
            return Err(backup_corrupt(format!(
                "Archive contains unmanifested file: {actual_path}"
            )));
        }
    }

    Ok(manifest)
}

/// Validates and inspects a plaintext `.ksbackup` ZIP archive without mutating the workspace.
pub fn inspect_snapshot_zip_bytes(zip_bytes: &[u8]) -> AppResult<BackupManifest> {
    inspect_snapshot_zip(Cursor::new(zip_bytes))
}

pub(super) fn inspect_snapshot_zip(input: impl Read + Seek) -> AppResult<BackupManifest> {
    validate_and_inspect_zip_internal(input, None)
}

fn safe_join_under(root: &Path, rel_path: &str) -> AppResult<PathBuf> {
    let validated = validate_archive_rel_path(rel_path)?;
    let mut joined = root.to_path_buf();
    for seg in validated.split('/') {
        joined.push(seg);
    }
    Ok(joined)
}

// Older snapshots store absolute paths from the exporting machine. Use the same
// validated, platform-independent asset names as the ZIP entries when relocating.
fn relocated_asset(data_dir: &Path, folder: &str, raw: &str) -> AppResult<Option<String>> {
    let normalized = raw.replace('\\', "/");
    let marker = format!("{folder}/");
    let Some(tail) = normalized
        .rsplit_once(&format!("/{marker}"))
        .map(|(_, t)| t)
        .or_else(|| normalized.strip_prefix(&marker))
    else {
        return Ok(None);
    };
    let path = safe_join_under(data_dir, &format!("{marker}{tail}"))?;
    let new_path = path.to_string_lossy();
    Ok((new_path != raw).then(|| new_path.into_owned()))
}

fn relocate_workspace_assets(conn: &Connection, data_dir: &Path) -> AppResult<()> {
    for (table, column, folder, json_key) in [
        ("material", "file_path", "materials", None),
        ("material_slide", "image_path", "materials", None),
        ("mistake", "source_image_path", "mistakes", None),
        (
            "material_cache",
            "slides_json",
            "materials",
            Some("image_path"),
        ),
        ("kv", "value", "wallpapers", Some("filePath")),
    ] {
        let mut query = format!("SELECT rowid, {column} FROM {table} WHERE {column} IS NOT NULL");
        if table == "kv" {
            query.push_str(" AND key = ?1");
        }
        let mut select = conn.prepare(&query)?;
        let mut update = conn.prepare(&format!(
            "UPDATE {table} SET {column} = ?1 WHERE rowid = ?2"
        ))?;
        let mut rows = if table == "kv" {
            select.query([crate::appearance::WALLPAPERS_KEY])?
        } else {
            select.query([])?
        };
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            let raw: String = row.get(1)?;
            let replacement = if let Some(key) = json_key {
                let mut entries: Vec<serde_json::Value> = serde_json::from_str(&raw)?;
                let mut changed = false;
                for entry in &mut entries {
                    if let Some(old) = entry.get(key).and_then(|v| v.as_str())
                        && let Some(new) = relocated_asset(data_dir, folder, old)?
                    {
                        entry[key] = new.into();
                        changed = true;
                    }
                }
                changed
                    .then(|| serde_json::to_string(&entries))
                    .transpose()?
            } else {
                relocated_asset(data_dir, folder, &raw)?
            };
            if let Some(new) = replacement {
                update.execute(params![new, id])?;
            }
        }
    }
    Ok(())
}

fn ensure_no_symlink_components(root: &Path, target_dir: &Path) -> AppResult<()> {
    let rel = target_dir
        .strip_prefix(root)
        .map_err(|_| backup_corrupt("Extracted path escaped staging root"))?;
    let mut cur = root.to_path_buf();
    for comp in rel.components() {
        cur.push(comp);
        if cur.exists() {
            let meta = fs::symlink_metadata(&cur)?;
            if is_workspace_link(&meta) {
                return Err(backup_corrupt(format!(
                    "Refusing to traverse symlink during restore: {}",
                    cur.display()
                )));
            }
        }
    }
    Ok(())
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> AppResult<()> {
    let src_meta = fs::symlink_metadata(src)?;
    if is_workspace_link(&src_meta) || !src_meta.is_dir() {
        return Err(backup_corrupt(format!(
            "Expected directory {}",
            src.display()
        )));
    }

    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let path = entry.path();
        let meta = fs::symlink_metadata(&path)?;
        if is_workspace_link(&meta) {
            return Err(backup_corrupt("Cannot copy a linked workspace entry"));
        }
        let target = dst.join(entry.file_name());
        if meta.is_dir() {
            copy_dir_recursive(&path, &target)?;
        } else if meta.is_file() {
            fs::copy(&path, &target)?;
        } else {
            return Err(backup_corrupt(format!(
                "Cannot safely copy this workspace entry: {}",
                path.display()
            )));
        }
    }
    Ok(())
}

fn replace_dir_from(target: &Path, staged_source: &Path) -> AppResult<()> {
    let has_source = staged_source.try_exists()?;
    if target.try_exists()? {
        let meta = fs::symlink_metadata(target)?;
        if is_workspace_link(&meta) || !meta.is_dir() {
            return Err(backup_corrupt(format!(
                "Expected directory {}",
                target.display()
            )));
        }
        fs::remove_dir_all(target)?;
    }
    if has_source && fs::rename(staged_source, target).is_err() {
        copy_dir_recursive(staged_source, target)?;
    }
    Ok(())
}

fn restore_dir_from_safety(
    target: &Path,
    safety_source: &Path,
    existed_before: bool,
) -> AppResult<()> {
    if existed_before {
        // Finish reading the safety copy before removing any live files. A
        // missing or unreadable copy must leave the current directory intact.
        let parent = target
            .parent()
            .ok_or_else(|| AppError::invalid_input("Missing workspace"))?;
        let pending = tempfile::tempdir_in(parent)?;
        let staged = pending.path().join("restored");
        copy_dir_recursive(safety_source, &staged)?;
        return replace_dir_from(target, &staged);
    }
    if target.try_exists()? {
        fs::remove_dir_all(target)?;
    }
    Ok(())
}

fn pending_recovery_marker(safety_root: &Path) -> std::io::Result<Option<PathBuf>> {
    if !safety_root.try_exists()? {
        return Ok(None);
    }
    for copy in fs::read_dir(safety_root)? {
        let copy = copy?;
        if copy.file_type()?.is_dir() {
            let marker = copy.path().join(INCOMPLETE_ROLLBACK_MARKER);
            if marker.try_exists()? {
                return Ok(Some(marker));
            }
        }
    }
    Ok(None)
}

/// Must run before opening SQLite. Even startup migrations or task recovery
/// would write to a workspace whose files and DB might no longer match.
pub(crate) fn ensure_workspace_recovered(data_dir: &Path) -> AppResult<()> {
    let safety_root = data_dir.join(".restore-safety");
    let marker = pending_recovery_marker(&safety_root).map_err(|err| {
        let path = safety_root.display();
        AppError::new(
            "backup_recovery_check_failed",
            format!(
                "无法检查恢复状态。请核对以下目录及其读取权限后重试。\n\
                 Cannot check recovery status. Check the folder and its read permissions, then retry.\n\
                 {path}\n{err}"
            ),
        )
    })?;
    if let Some(marker) = marker {
        let path = marker.display();
        return Err(AppError::backup_rollback_incomplete(format!(
            "上次恢复未完成，KnowStar 未打开数据库。请先将下方标记所在的安全副本目录复制到工作区外。\
             手动恢复并核对数据库和资料文件后，将标记改名为 .rollback-resolved，再启动 KnowStar。\n\n\
             A previous restore was interrupted. KnowStar left the database closed. \
             Copy the folder containing this marker outside the workspace. \
             After manually recovering and verifying the database and files, \
             rename the marker to .rollback-resolved and restart KnowStar.\n\n{path}"
        )));
    }
    Ok(())
}

fn prune_old_safety_backups(safety_root: &Path, keep_name: &str) {
    let Ok(read_dir) = fs::read_dir(safety_root) else {
        return;
    };
    let mut dirs: Vec<(String, PathBuf)> = read_dir
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            if p.is_dir() && matches!(p.join(INCOMPLETE_ROLLBACK_MARKER).try_exists(), Ok(false)) {
                Some((e.file_name().to_string_lossy().into_owned(), p))
            } else {
                None
            }
        })
        .collect();
    dirs.sort_by(|a, b| a.0.cmp(&b.0));

    while dirs.len() > MAX_SAFETY_BACKUPS_KEPT {
        if let Some(pos) = dirs.iter().position(|(name, _)| name != keep_name) {
            let (_, oldest) = dirs.remove(pos);
            let _ = fs::remove_dir_all(oldest);
        } else {
            break;
        }
    }
}

fn verify_staged_sqlite_db(staged_db: &Path, expected_schema_version: i32) -> AppResult<()> {
    ensure_sqlite_vec();
    let conn = Connection::open_with_flags(staged_db, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| backup_corrupt(format!("Failed opening staged knowstar.db: {e}")))?;

    let integrity: String = conn
        .query_row("PRAGMA integrity_check;", [], |row| row.get(0))
        .map_err(|e| backup_corrupt(format!("Failed SQLite integrity_check: {e}")))?;
    if !integrity.eq_ignore_ascii_case("ok") {
        return Err(backup_corrupt(format!(
            "Staged knowstar.db failed integrity_check: {integrity}"
        )));
    }

    let user_version: i32 = conn.query_row("PRAGMA user_version;", [], |row| row.get(0))?;
    if user_version != expected_schema_version {
        return Err(backup_corrupt(format!(
            "Staged knowstar.db schema mismatch: expected {expected_schema_version}, found {user_version}"
        )));
    }
    if user_version > LATEST_SCHEMA_VERSION {
        return Err(backup_schema_incompatible(format!(
            "Backup schema version ({user_version}) exceeds supported version ({LATEST_SCHEMA_VERSION})"
        )));
    }

    let has_kv: i32 = conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'kv'",
        [],
        |row| row.get(0),
    )?;
    if has_kv != 1 {
        return Err(backup_corrupt(
            "Staged knowstar.db is missing core KnowStar schema table 'kv'",
        ));
    }

    Ok(())
}

/// Restores a verified snapshot ZIP into the live workspace (`writer_conn` + `data_dir`).
///
/// Guarantees:
/// 1. Full archive checksum, path confinement, symlink, and SQLite integrity verification BEFORE any mutation.
/// 2. Pre-restore local safety copy created under `data_dir/.restore-safety/`.
/// 3. On apply errors, attempt every rollback and report any incomplete recovery.
pub fn restore_workspace_from_zip_bytes(
    writer_conn: &mut Connection,
    data_dir: &Path,
    zip_bytes: &[u8],
    preserve_kv_keys: &[&str],
) -> AppResult<BackupRestoreResult> {
    restore_workspace_from_zip_bytes_with_hook(
        writer_conn,
        data_dir,
        zip_bytes,
        preserve_kv_keys,
        None,
    )
}

pub(crate) type PostDirSwapHook<'a> = Option<&'a dyn Fn() -> AppResult<()>>;
pub(super) type RestoreDbHook<'a> =
    Option<&'a dyn Fn(&Connection, &BackupManifest) -> AppResult<()>>;

pub(crate) fn restore_workspace_from_zip_bytes_with_hook(
    writer_conn: &mut Connection,
    data_dir: &Path,
    zip_bytes: &[u8],
    preserve_kv_keys: &[&str],
    post_dir_swap_hook: PostDirSwapHook<'_>,
) -> AppResult<BackupRestoreResult> {
    let staged = stage_workspace_restore(data_dir, Cursor::new(zip_bytes))?;
    apply_staged_workspace_restore(
        writer_conn,
        data_dir,
        staged,
        preserve_kv_keys,
        post_dir_swap_hook,
        None,
    )
}

/// Check the JSON that plan state will decode before swapping any live data.
/// A valid location may refer to an older source revision. Keep it for review.
fn check_plan_state(path: &Path) -> AppResult<()> {
    use crate::learning::review_api::Cursor as CourseCursor;
    use crate::review_contract::StoredAllocation;
    use std::collections::BTreeMap;

    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut policies = db
        .prepare("SELECT mode,cursor_json,focus_kp_ids_json FROM rs_course_policy")
        .map_err(|_| backup_corrupt("Missing course policy"))?;
    let mut rows = policies.query([])?;
    while let Some(row) = rows.next()? {
        let mode: String = row.get(0)?;
        let cursor: Option<String> = row.get(1)?;
        let focus: String = row.get(2)?;
        let location = cursor
            .as_deref()
            .map(serde_json::from_str::<CourseCursor>)
            .transpose()
            .map_err(|_| backup_corrupt("Unreadable classroom location"))?;
        let ids: Vec<String> = serde_json::from_str(&focus)
            .map_err(|_| backup_corrupt("Unreadable course focus"))?;
        let mut seen = HashSet::new();
        if (mode == "classroom" && location.is_none())
            || location.is_some_and(|c| !c.valid_shape())
            || ids.iter().any(|id| id.trim().is_empty() || !seen.insert(id))
        {
            return Err(backup_corrupt("Invalid course policy"));
        }
    }

    let mut stmt = db.prepare("SELECT allocations_json,total_minutes FROM rs_day_budget")
        .map_err(|_| backup_corrupt("Missing daily schedule budget"))?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let raw: String = row.get(0)?;
        let values: BTreeMap<String, StoredAllocation> = serde_json::from_str(&raw)
            .map_err(|_| backup_corrupt("Invalid daily schedule allocations"))?;
        let mut remaining: i64 = row.get(1)?;
        for (course, a) in values {
            if course.trim().is_empty()
                || [Some(a.minutes), a.locked_minutes, a.requested_minutes]
                    .into_iter().flatten().any(|n| !(0..=1440).contains(&n))
                || a.minutes > remaining
                || a.locked_minutes.is_some_and(|n| n != a.minutes)
                || a.requested_minutes.is_some_and(|n| n != a.minutes)
            {
                return Err(backup_corrupt("Invalid course budget"));
            }
            remaining -= a.minutes;
        }
    }
    Ok(())
}

pub(super) struct StagedWorkspaceRestore {
    directory: tempfile::TempDir,
    manifest: BackupManifest,
}

/// Extract once, on the same volume as the workspace, before cancelling active
/// operations. Dropping this value also cleans up rejected or timed-out restores.
pub(super) fn stage_workspace_restore(
    data_dir: &Path,
    input: impl Read + Seek,
) -> AppResult<StagedWorkspaceRestore> {
    fs::create_dir_all(data_dir)?;
    let directory = tempfile::Builder::new()
        .prefix(".restore-staging-")
        .tempdir_in(data_dir)?;
    let manifest = validate_and_inspect_zip_internal(input, Some(directory.path()))?;
    let staged_db = directory.path().join("knowstar.db");
    verify_staged_sqlite_db(&staged_db, manifest.schema_version)?;
    check_review_assets(&staged_db, &manifest)?;
    if manifest.schema_version >= 23 {
        check_plan_state(&staged_db)?;
    }
    // Only upgrade the verified, disposable copy. A migration failure must
    // precede cancellation of live tasks, directory swaps and database writes.
    // Retain the original archive version in the manifest returned to callers.
    if manifest.schema_version < LATEST_SCHEMA_VERSION {
        upgrade_staged_sqlite(&staged_db)?;
    }
    Ok(StagedWorkspaceRestore {
        directory,
        manifest,
    })
}

pub(super) fn apply_staged_workspace_restore(
    writer_conn: &mut Connection,
    data_dir: &Path,
    staged: StagedWorkspaceRestore,
    preserve_kv_keys: &[&str],
    post_dir_swap_hook: PostDirSwapHook<'_>,
    restore_db_hook: RestoreDbHook<'_>,
) -> AppResult<BackupRestoreResult> {
    let StagedWorkspaceRestore {
        directory,
        manifest,
    } = staged;
    let staging_dir = directory.path();
    let staged_db = staging_dir.join("knowstar.db");

    // Preserve caller-requested local kv entries.
    let mut preserved_kv: Vec<(String, String)> = Vec::new();
    for key in preserve_kv_keys {
        let val: Option<String> = writer_conn
            .query_row("SELECT value FROM kv WHERE key = ?1", [key], |row| row.get(0))
            .optional()?;
        if let Some(v) = val {
            preserved_kv.push(((*key).to_string(), v));
        }
    }

    // Create the pre-restore safety copy in data_dir/.restore-safety/.
    let safety_root = data_dir.join(".restore-safety");
    fs::create_dir_all(&safety_root)?;
    let stamp = Utc::now().format("%Y%m%dT%H%M%SZ");
    // UUIDv7's first bytes contain time. Keep the random suffix so rapid
    // retries can never merge into an earlier workspace's recovery directory.
    let safety_name = format!("pre-restore-{stamp}-{}", Uuid::now_v7().simple());
    let safety_dir = safety_root.join(&safety_name);
    fs::create_dir(&safety_dir)?;

    let safety_db = safety_dir.join("knowstar.db");
    backup_sqlite_to_file(writer_conn, &safety_db)?;

    let live_materials = data_dir.join("materials");
    let live_mistakes = data_dir.join("mistakes");
    let live_wallpapers = data_dir.join("wallpapers");
    let had_materials = live_materials.try_exists()?;
    let had_mistakes = live_mistakes.try_exists()?;
    let had_wallpapers = live_wallpapers.try_exists()?;

    let safety_materials = safety_dir.join("materials");
    let safety_mistakes = safety_dir.join("mistakes");
    let safety_wallpapers = safety_dir.join("wallpapers");

    if had_materials {
        copy_dir_recursive(&live_materials, &safety_materials)?;
    }
    if had_mistakes {
        copy_dir_recursive(&live_mistakes, &safety_mistakes)?;
    }
    let staged_wallpapers = staging_dir.join("wallpapers");
    let restore_wallpapers = manifest.include_wallpapers || staged_wallpapers.try_exists()?;
    if restore_wallpapers && had_wallpapers {
        copy_dir_recursive(&live_wallpapers, &safety_wallpapers)?;
    }

    // Use the original workspace language even if the database is replaced.
    let english = crate::settings::get_settings(writer_conn).is_ok_and(|s| s.ui_lang == "en-US");

    // Record the unfinished operation *before* the first swap. A crash or
    // full disk during rollback must not silently reopen a mixed workspace.
    let marker = safety_dir.join(INCOMPLETE_ROLLBACK_MARKER);
    let sync_result = File::create_new(&marker)?.sync_all();
    if let Err(err) = sync_result {
        // No live data has changed yet.
        fs::remove_file(&marker)?;
        return Err(err.into());
    }

    let apply_result: AppResult<()> = (|| {
        replace_dir_from(&live_materials, &staging_dir.join("materials"))?;
        replace_dir_from(&live_mistakes, &staging_dir.join("mistakes"))?;
        if restore_wallpapers {
            replace_dir_from(&live_wallpapers, &staged_wallpapers)?;
        }

        if let Some(hook) = post_dir_swap_hook {
            hook()?;
        }

        restore_sqlite_from_file(&staged_db, writer_conn)?;

        let tx = writer_conn.transaction()?;
        relocate_workspace_assets(&tx, data_dir)?;
        crate::materials::recover_interrupted_imports(&tx)?;
        crate::tasks::recover_interrupted_tasks(&tx)?;
        crate::workspace_agent::revoke_on_restore(&tx)?;
        crate::recover_interrupted_reviews(&tx)?;
        // Consent does not transfer between workspaces. Keep accepted runs as
        // durable receipts, including any unconfirmed provider responses.
        tx.execute("DELETE FROM rs_review_quote", [])?;
        tx.execute("UPDATE rs_prepare_quote SET state='expired' WHERE state='quoted'", [])?;
        tx.execute(
            "UPDATE rs_grade_item SET state='expired', code='review_quote_stale' WHERE state='quoted'",
            [],
        )?;
        tx.execute("UPDATE rs_retest SET status='expired' WHERE status='quoted'", [])?;
        let now = now_millis();
        for (key, value) in &preserved_kv {
            tx.execute(
                "INSERT INTO kv (key, value, updated_at) VALUES (?1, ?2, ?3)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
                params![key, value, now],
            )?;
        }
        // Metadata belongs to the same restore. Failures must roll back both the
        // database and asset directories before any readers are admitted.
        if let Some(hook) = restore_db_hook {
            hook(&tx, &manifest)?;
        }
        tx.commit()?;
        fs::remove_file(&marker)?;
        Ok(())
    })();

    if let Err(apply_err) = apply_result {
        log::error!(
            "Workspace restore failed ({apply_err}); rolling back from safety copy {}",
            safety_dir.display()
        );
        let mut failures = Vec::new();
        let mut rollback = |name: &str, result: AppResult<()>| {
            if let Err(err) = result {
                failures.push(format!("{name} ({err})"));
            }
        };
        rollback(
            "materials",
            restore_dir_from_safety(&live_materials, &safety_materials, had_materials),
        );
        rollback(
            "mistakes",
            restore_dir_from_safety(&live_mistakes, &safety_mistakes, had_mistakes),
        );
        if restore_wallpapers {
            rollback(
                "wallpapers",
                restore_dir_from_safety(&live_wallpapers, &safety_wallpapers, had_wallpapers),
            );
        }
        rollback(
            "SQLite (knowstar.db)",
            verify_staged_sqlite_db(&safety_db, LATEST_SCHEMA_VERSION)
                .and_then(|()| restore_sqlite_from_file(&safety_db, writer_conn)),
        );
        if failures.is_empty() {
            match fs::remove_file(&marker) {
                Ok(()) => return Err(apply_err),
                Err(err) => failures.push(format!("Clearing the recovery marker ({err})")),
            }
        }

        // Retain the marker until the user has verified manual recovery.
        let path = safety_dir.display();
        let details = failures.join(" / ");
        log::error!("Incomplete rollback at {path}: {details}");
        let message = if english {
            format!(
                "Restore failed and rollback is incomplete. Stop editing and syncing. \
                 Close KnowStar and copy the safety folder at “{path}” before manual recovery. \
                 Rollback failed for {details}. The original error was {apply_err}"
            )
        } else {
            format!(
                "恢复失败，回滚未完成。请停止编辑和同步，关闭 KnowStar，将安全副本目录“{path}”\
                 复制到其他位置后再手动恢复。回滚失败的环节为 {details}。原始错误为 {apply_err}"
            )
        };
        return Err(AppError::new("backup_rollback_incomplete", message));
    }

    prune_old_safety_backups(&safety_root, &safety_name);

    Ok(BackupRestoreResult {
        restored_files: manifest.files.len(),
        safety_backup_path: safety_dir.to_string_lossy().into_owned(),
        restored_at: Utc::now().to_rfc3339(),
        manifest,
    })
}

/// Atomically writes bytes to `output_path` via a temp file in the destination parent directory.
pub fn write_atomic_file(output_path: &Path, data: &[u8]) -> AppResult<u64> {
    write_limited_backup(output_path, data, MAX_TOTAL_UNCOMPRESSED_BYTES)
}

fn write_limited_backup(output_path: &Path, data: &[u8], max_bytes: u64) -> AppResult<u64> {
    check_output_size(data.len() as u64, max_bytes)?;
    write_atomic_backup(output_path, |file| Ok(file.write_all(data)?))
}

pub(super) fn write_atomic_backup(
    output_path: &Path,
    write: impl FnOnce(&mut File) -> AppResult<()>,
) -> AppResult<u64> {
    if let Some(parent) = output_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let parent_dir = output_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut temp = NamedTempFile::new_in(parent_dir)?;
    write(temp.as_file_mut())?;
    let size = temp.as_file().metadata()?.len();
    check_output_size(size, MAX_TOTAL_UNCOMPRESSED_BYTES)?;
    temp.as_file().sync_all()?;
    temp.persist(output_path)
        .map_err(|e| AppError::export_failed(format!("Failed to persist backup file: {e}")))?;
    Ok(size)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::open_db;

    fn review_workspace(root: &Path) -> (Connection, String) {
        let conn = open_db(&root.join("knowstar.db")).unwrap();
        conn.execute_batch(
            "INSERT INTO course (id,title,created_at,updated_at) VALUES ('c','Course',1,1);
             INSERT INTO rs_review_quote VALUES('unused','d','{}','[]',1,9999999999999);
             INSERT INTO task (id,kind,scope_kind,scope_id,title,status,created_at,updated_at)
             VALUES ('t','review_v1','course','c','Guide','running',1,1);
             INSERT INTO rs_review_run VALUES('t','request','used','d','{}',1);
             INSERT INTO artifact (id,task_id,skill_id,stage,output_type,title,content_md,out_lang,metadata_json,created_at,updated_at)
             VALUES ('legacy',NULL,'ks.review.study-guide','review','document','Legacy','original','zh-CN','{}',1,1);",
        ).unwrap();
        let image = seed_review_image(&conn, root);
        (conn, image)
    }

    fn seed_review_image(conn: &Connection, root: &Path) -> String {
        let original = root.join("materials/source.pdf");
        let data = b"synthetic figure";
        let sha = hex_encode(&Sha256::digest(data));
        let image =
            format!("materials/00000000-0000-7000-8000-000000000001/figures/embedded/{sha}.png");
        fs::create_dir_all(root.join(&image).parent().unwrap()).unwrap();
        fs::write(root.join(&image), data).unwrap();
        fs::write(&original, b"source").unwrap();
        conn.execute(
            "INSERT INTO material (id,course_id,kind,title,file_path,sha256,page_count,parse_status,created_at,updated_at)
             VALUES ('m','c','pdf','Synthetic',?1,'abc',1,'ready',1,1)",
            [original.to_string_lossy()],
        ).unwrap();
        conn.execute(
            "INSERT INTO rs_image VALUES('m','i',?1,?2,'image/png',?3)",
            params![sha, image, data.len() as i64],
        )
        .unwrap();
        image
    }

    fn count(conn: &Connection, sql: &str) -> i64 {
        conn.query_row(sql, [], |row| row.get(0)).unwrap()
    }

    #[test]
    fn review_plan_restore_preserves_locked_minutes_and_the_actual_completion_day() {
        let src = tempdir().unwrap();
        let dst = tempdir().unwrap();
        let (conn, _) = review_workspace(src.path());
        conn.execute_batch(r#"
            INSERT INTO study_plan(id,title,course_id,goal,created_at,updated_at)
                VALUES('p','Exam','c','Keep me',1,1);
            INSERT INTO plan_daily_task(id,plan_id,course_id,stage,title,scheduled_date,completed,created_at,updated_at)
                VALUES('task','p','c','review','Review','2031-01-01',1,1,1);
            INSERT INTO rs_course_policy VALUES('c','goal',NULL,'p','pass','2031-01-05','v',1,'[]',660);
            INSERT INTO rs_task_slot VALUES('task','["v1","c","card","card","3"]',20,1,600,'2031-01-02','v','m',0);
            INSERT INTO rs_task_link SELECT occurrence_key,task_id,'sprint','p' FROM rs_task_slot;
            INSERT INTO rs_day_budget VALUES('2031-01-02',90,
              '{"c":{"minutes":60,"lockedMinutes":60,"requestedMinutes":null,"planIds":["p"]}}','v',1);
        "#).unwrap();
        let (zip, _) = build_workspace_snapshot_zip(&conn,src.path(),"test",false).unwrap();
        let path = dst.path().join("knowstar.db");
        let mut dest = open_db(&path).unwrap();
        restore_workspace_from_zip_bytes(&mut dest,dst.path(),&zip,&[]).unwrap();
        drop(dest);
        let dest = open_db(&path).unwrap();
        assert_eq!(count(&dest,"SELECT count(*) FROM rs_task_link l JOIN rs_task_slot s USING(task_id,occurrence_key)
            JOIN plan_daily_task t ON s.task_id=t.id JOIN rs_day_budget b ON b.day=s.completed_day
            JOIN rs_course_policy c ON t.course_id=c.course_id JOIN study_plan p ON p.id=l.source_id
            WHERE b.allocations_json->>'$.c.lockedMinutes'=60 AND b.total_minutes=90 AND c.exam_minute=660
              AND p.goal='Keep me' AND t.scheduled_date='2031-01-01' AND t.completed=1
              AND s.completed_day='2031-01-02' AND s.completed_day_estimated=0 AND s.start_minute=600 AND s.manual=1"),1);
        assert_eq!(count(&dest,"SELECT count(*) FROM pragma_foreign_key_check"),0);
    }

    #[test]
    fn review_plan_restore_keeps_a_paused_class_and_its_old_location_after_reopening() {
        let src = tempdir().unwrap();
        let dst = tempdir().unwrap();
        let (conn, _) = review_workspace(src.path());
        conn.execute_batch(r#"
            INSERT INTO study_plan(id,title,course_id,created_at,updated_at)
            VALUES('p','Final','c',1,1);
            INSERT INTO rs_course_policy VALUES('c','free',
              '{"materialId":"m","revision":"previous","chapterId":null,"page":3}',
              'p','coverage','2031-01-05','v',1,'["k1"]',660);
        "#).unwrap();
        let (zip, _) = build_workspace_snapshot_zip(&conn, src.path(), "test", false).unwrap();
        let path = dst.path().join("knowstar.db");
        let mut dest = open_db(&path).unwrap();
        restore_workspace_from_zip_bytes(&mut dest, dst.path(), &zip, &[]).unwrap();
        drop(dest);
        let reopened = open_db(&path).unwrap();
        assert_eq!(count(&reopened, "SELECT count(*) FROM rs_course_policy WHERE course_id='c'
            AND mode='free' AND owner_plan_id='p' AND goal='coverage' AND exam_minute=660
            AND cursor_json->>'$.page'=3 AND cursor_json->>'$.revision'='previous'
            AND focus_kp_ids_json->>'$[0]'='k1'"), 1);
    }

    #[test]
    fn review_plan_restore_rejects_unreadable_course_state_before_the_swap() {
        for (cursor, focus) in [
            (None, "[]"),
            (Some("{}"), "[]"),
            (Some(r#"{"materialId":"m","revision":"r","chapterId":"ch","page":1}"#), "[]"),
            (Some(r#"{"materialId":"m","revision":"r","chapterId":null,"page":0}"#), "[]"),
            (Some(r#"{"materialId":"m","revision":"r","chapterId":"ch","page":null}"#), "[42]"),
            (Some(r#"{"materialId":"m","revision":"r","chapterId":"ch","page":null}"#), r#"[" "]"#),
            (Some(r#"{"materialId":"m","revision":"r","chapterId":"ch","page":null}"#), r#"["k1","k1"]"#),
        ] {
            let src = tempdir().unwrap();
            let dst = tempdir().unwrap();
            let (conn, _) = review_workspace(src.path());
            conn.execute("INSERT INTO rs_course_policy(course_id,mode,cursor_json,focus_kp_ids_json,version,updated_at)
                VALUES('c','classroom',?1,?2,'v',1)", params![cursor, focus]).unwrap();
            let (zip, _) = build_workspace_snapshot_zip(&conn, src.path(), "test", false).unwrap();
            let mut dest = open_db(&dst.path().join("knowstar.db")).unwrap();
            dest.execute("INSERT INTO course(id,title,created_at,updated_at) VALUES('local','Keep',1,1)", []).unwrap();
            let result = restore_workspace_from_zip_bytes(&mut dest, dst.path(), &zip, &[]);
            assert_eq!(result.unwrap_err().code, "backup_corrupt");
            assert_eq!(count(&dest, "SELECT count(*) FROM course WHERE id='local'"), 1);
        }
    }

    #[test]
    fn review_plan_restore_rejects_unreadable_allocations_before_replacing_workspace() {
        for bad in [
            r#"{"c":null}"#,
            r#"{"c":{"minutes":-1,"planIds":[]}}"#,
            r#"{"c":{"minutes":60,"planIds":[]},"d":{"minutes":40,"planIds":[]}}"#,
            r#"{"c":{"minutes":50,"lockedMinutes":60,"planIds":[]}}"#,
        ] {
            let src = tempdir().unwrap();
            let dst = tempdir().unwrap();
            let (conn, _) = review_workspace(src.path());
            conn.execute("INSERT INTO rs_day_budget VALUES('2031-01-02',90,?1,'v',1)", [bad]).unwrap();
            let (zip, _) = build_workspace_snapshot_zip(&conn,src.path(),"test",false).unwrap();
            let mut dest = open_db(&dst.path().join("knowstar.db")).unwrap();
            dest.execute("INSERT INTO course(id,title,created_at,updated_at) VALUES ('local','Keep',1,1)",[]).unwrap();
            let result = restore_workspace_from_zip_bytes(&mut dest,dst.path(),&zip,&[]);
            assert_eq!(result.unwrap_err().code,"backup_corrupt");
            assert_eq!(count(&dest,"SELECT count(*) FROM course WHERE id='local'"),1);
        }
    }

    #[test]
    fn review_restore_invalidates_only_pending_consent_and_relocates_figures() {
        let src = tempdir().unwrap();
        let dst = tempdir().unwrap();
        let (conn, image) = review_workspace(src.path());
        let (zip, manifest) = build_workspace_snapshot_zip(&conn, src.path(), "test", false).unwrap();
        assert!(manifest.files.iter().any(|f| f.rel_path == image));
        let mut dest = open_db(&dst.path().join("knowstar.db")).unwrap();
        restore_workspace_from_zip_bytes(&mut dest, dst.path(), &zip, &[]).unwrap();
        assert_eq!(count(&dest,"SELECT count(*) FROM rs_review_quote"), 0);
        assert_eq!(count(&conn,"SELECT count(*) FROM rs_review_quote"), 1);
        assert_eq!(count(&dest,"SELECT count(*) FROM rs_review_run WHERE request_id='request' AND quote_id='used'"), 1);
        assert_eq!(count(&dest,"SELECT count(*) FROM task WHERE id='t' AND status NOT IN ('queued','running')"), 1);
        assert_eq!(count(&dest,"SELECT count(*) FROM artifact WHERE id='legacy' AND content_md='original'"), 1);
        assert_eq!(count(&dest,"SELECT count(*) FROM pragma_foreign_key_check"), 0);
        assert_eq!(fs::read(dst.path().join(image)).unwrap(), b"synthetic figure");
    }

    fn seed_review_evidence(conn: &Connection) {
        conn.execute_batch(
            "INSERT INTO knowledge_point(id,course_id,title,created_at,updated_at) VALUES('k','c','Test',1,1);
             INSERT INTO question(id,course_id,kind,stem,created_at,updated_at)
                VALUES('q','c','short_answer','Test?',1,1),('r','c','tf','Reserved?',1,1);
             INSERT INTO artifact(id,course_id,skill_id,stage,output_type,title,content_md,out_lang,metadata_json,created_at,updated_at)
                VALUES ('extra','c','review','review','document','Personal','Only mine','zh-CN','{}',1,1);
             INSERT INTO rs_review_version VALUES('legacy','t','general',NULL,'d','{}',1),
                ('extra','t','personal','legacy','d2','{}',1);
             INSERT INTO rs_guide_card VALUES ('legacy','key','q','fingerprint','selfTest');
             INSERT INTO rs_card_session VALUES ('s','q','legacy','key','future','[1]',10,0,'submitted',10,10);
             INSERT INTO rs_card_event(event_id,session_id,kind,payload_json,created_at)
                VALUES('first','s','submit','{}',10),('late','s','reveal','{}',10);
             INSERT INTO rs_grade_item VALUES('open','future','v1','{}','quoted',NULL,NULL,1),
                ('sent','future','v1','{}','running',NULL,NULL,1);
             INSERT INTO rs_retest VALUES('p','p','c','k',NULL,NULL,'quoted','p','d','{}',1),
                ('s','s','c','k',NULL,NULL,'generating','s','d','{}',1),
                ('ready','ready','c','k','r',20,'reserved',NULL,NULL,NULL,1);",
        ).unwrap();
    }

    #[test]
    fn review_restore_protects_pending_answers_and_does_not_reopen_sent_requests() {
        let src = tempdir().unwrap();
        let dst = tempdir().unwrap();
        let (conn, _) = review_workspace(src.path());
        seed_review_evidence(&conn);
        let (zip, _) = build_workspace_snapshot_zip(&conn, src.path(), "test", false).unwrap();
        let mut dest = open_db(&dst.path().join("knowstar.db")).unwrap();
        restore_workspace_from_zip_bytes(&mut dest, dst.path(), &zip, &[]).unwrap();
        assert_eq!(count(&dest,"SELECT count(*) FROM rs_grade_item WHERE state='expired' AND quote_id='open'"), 1);
        assert_eq!(count(&dest,"SELECT count(*) FROM rs_retest WHERE status='expired' AND quote_id='p'"), 1);
        assert_eq!(count(&dest,"SELECT count(*) FROM rs_grade_item WHERE state='unknown' AND quote_id='sent' AND code='review_usage_uncertain'"), 1);
        assert_eq!(count(&dest,"SELECT count(*) FROM rs_retest WHERE status='failed' AND quote_id='s'"), 1);
        assert_eq!(count(&dest,"SELECT count(*) FROM rs_retest WHERE status='reserved' AND question_id='r'"), 1);
        assert_eq!(count(&dest,"SELECT count(*) FROM rs_review_version WHERE artifact_id='extra' AND base_artifact_id='legacy'"), 1);
        assert_eq!(count(&dest,"SELECT count(*) FROM rs_card_session WHERE answer_json='[1]' AND assisted=0 AND submitted_at=10"), 1);
        assert_eq!(count(&dest,"SELECT count(*) FROM rs_card_event a JOIN rs_card_event b USING(session_id)
            WHERE a.kind='submit' AND b.kind='reveal' AND a.seq < b.seq"), 1);
        assert_eq!(count(&dest,"SELECT count(*) FROM attempt"), 0);
        assert_eq!(count(&dest,"SELECT count(*) FROM pragma_foreign_key_check"), 0);
        assert_eq!(count(&conn,"SELECT count(*) FROM rs_grade_item WHERE state='running'"), 1);
        assert_eq!(crate::recover_review_on_startup(&dest).unwrap(), 0);
    }

    #[test]
    fn review_restore_startup_closes_abandoned_learning_claims_once() {
        let root = tempdir().unwrap();
        let (conn, _) = review_workspace(root.path());
        seed_review_evidence(&conn);
        drop(conn);
        for expected in [2, 0] {
            let db = open_db(&root.path().join("knowstar.db")).unwrap();
            assert_eq!(crate::recover_review_on_startup(&db).unwrap(), expected);
            assert_eq!(count(&db, "SELECT count(*) FROM rs_grade_item WHERE state='unknown'"), 1);
            assert_eq!(count(&db, "SELECT count(*) FROM rs_retest WHERE status='failed'"), 1);
            assert_eq!(count(&db, "SELECT count(*) FROM rs_retest WHERE status='reserved'"), 1);
        }
    }

    #[test]
    fn review_restore_failed_startup_recovery_rolls_back_all_claims() {
        let root = tempdir().unwrap();
        let (conn, _) = review_workspace(root.path());
        seed_review_evidence(&conn);
        conn.execute_batch(
            "CREATE TEMP TRIGGER inject_failure BEFORE UPDATE ON rs_retest
             BEGIN SELECT RAISE(ABORT, 'recovery interrupted'); END;",
        ).unwrap();
        assert!(crate::recover_review_on_startup(&conn).is_err());
        assert_eq!(count(&conn, "SELECT count(*) FROM rs_grade_item WHERE state='running'"), 1);
        assert_eq!(count(&conn, "SELECT count(*) FROM rs_retest WHERE status='generating'"), 1);
        conn.execute_batch("DROP TRIGGER inject_failure").unwrap();
        assert_eq!(crate::recover_review_on_startup(&conn).unwrap(), 2);
    }

    #[test]
    fn review_restore_expires_preparation_quotes_without_losing_history() {
        let src = tempdir().unwrap();
        let dst = tempdir().unwrap();
        let (conn, _) = review_workspace(src.path());
        conn.execute_batch(
            "INSERT INTO rs_source VALUES ('m','a1',NULL,'abc','1',1,1,1);
             INSERT INTO rs_prepare_quote VALUES ('pending','d1','cfg','quoted',1,9999999999999);
             INSERT INTO rs_prepare_quote VALUES ('complete','d2','cfg','finished',1,9999999999999);
             INSERT INTO rs_prepare_item VALUES ('pending',0,'m','a1','outline',NULL,'[]',NULL,'pending',NULL);
             INSERT INTO rs_prepare_item VALUES ('complete',0,'m','a1','page',1,'[]','{}','done',NULL);",
        ).unwrap();
        let (zip, _) = build_workspace_snapshot_zip(&conn, src.path(), "test", false).unwrap();
        let path = dst.path().join("knowstar.db");
        let mut dest = open_db(&path).unwrap();
        restore_workspace_from_zip_bytes(&mut dest, dst.path(), &zip, &[]).unwrap();
        drop(dest);
        let dest = open_db(&path).unwrap();
        assert_eq!(count(&conn,"SELECT count(*) FROM rs_prepare_quote WHERE state='quoted'"), 1);
        assert_eq!(count(&dest,"SELECT count(*) FROM rs_prepare_quote WHERE quote_id='pending' AND state='expired'"), 1);
        assert_eq!(count(&dest,"SELECT count(*) FROM rs_prepare_quote q JOIN rs_prepare_item i USING(quote_id)
            WHERE q.state='finished' AND i.state='done' AND i.result_json='{}' AND q.quote_id='complete'"), 1);
        assert_eq!(count(&dest,"SELECT count(*) FROM pragma_foreign_key_check"), 0);
    }

    #[test]
    fn review_restore_startup_never_reopens_a_sent_preparation() {
        let root = tempdir().unwrap();
        let path = root.path().join("knowstar.db");
        let (conn, _) = review_workspace(root.path());
        conn.execute_batch(
            r#"INSERT INTO rs_source VALUES ('m','a1',NULL,'abc','1',2,1,1);
               INSERT INTO rs_prepare_quote VALUES ('batch','d','cfg','running',1,9999999999999);
               INSERT INTO rs_prepare_item VALUES ('batch',0,'m','a1','page',1,'[]',
                 '{"calls":["done","running","pending"]}','running',NULL);"#,
        ).unwrap();
        drop(conn);
        for expected in [1, 0] {
            let reopened = open_db(&path).unwrap();
            assert_eq!(crate::recover_review_on_startup(&reopened).unwrap(), expected);
            assert_eq!(count(&reopened, r#"SELECT count(*) FROM rs_prepare_item i
                JOIN rs_prepare_quote q USING(quote_id)
                WHERE q.state='finished' AND i.state='failed' AND i.code='review_prepare_interrupted'
                AND json_extract(i.result_json,'$.calls')='["done","failed","failed"]'"#), 1);
        }
    }

    #[test]
    fn review_restore_closes_interrupted_preparation_and_keeps_published_results() {
        let src = tempdir().unwrap();
        let dst = tempdir().unwrap();
        let (conn, _) = review_workspace(src.path());
        conn.execute_batch(
            "INSERT INTO rs_source VALUES ('m','a1',NULL,'abc','1',2,1,1);
             INSERT INTO rs_prepare_quote VALUES ('batch','d','cfg','running',1,9999999999999);
             INSERT INTO rs_prepare_item VALUES ('batch',0,'m','a1','outline',NULL,'[]','{}','done',NULL);
             INSERT INTO rs_prepare_item VALUES ('batch',1,'m','a1','page',1,'[]',NULL,'running',NULL);
             INSERT INTO rs_prepare_item VALUES ('batch',2,'m','a1','page',2,'[]',NULL,'pending',NULL);",
        ).unwrap();
        let (zip, _) = build_workspace_snapshot_zip(&conn, src.path(), "test", false).unwrap();
        let path = dst.path().join("knowstar.db");
        let mut dest = open_db(&path).unwrap();
        restore_workspace_from_zip_bytes(&mut dest, dst.path(), &zip, &[]).unwrap();
        drop(dest);
        let dest = open_db(&path).unwrap();
        assert_eq!(count(&dest, "SELECT count(*) FROM rs_prepare_quote
            WHERE quote_id='batch' AND state='finished'"), 1);
        assert_eq!(count(&dest, "SELECT count(*) FROM rs_prepare_item
            WHERE ord=0 AND state='done' AND result_json='{}'"), 1);
        assert_eq!(count(&dest, "SELECT count(*) FROM rs_prepare_item
            WHERE ord IN (1,2) AND state='failed' AND code='review_prepare_interrupted'"), 2);
        assert_eq!(count(&dest, "SELECT count(*) FROM pragma_foreign_key_check"), 0);
        assert_eq!(count(&conn, "SELECT count(*) FROM rs_prepare_quote WHERE state='running'"), 1);
    }

    #[test]
    fn review_restore_keeps_uncertain_sends_paused_across_reopen() {
        let src = tempdir().unwrap();
        let dst = tempdir().unwrap();
        let (conn, _) = review_workspace(src.path());
        let ledger = r#"{"sending":"subcall-1","done":{"saved":{"unit":"u1"}}}"#;
        conn.execute("INSERT INTO task_step
            (id,task_id,step_key,ord,title,step_kind,status,output_json,created_at,updated_at)
            VALUES ('st','t','analyze',0,'Analysis','analysis','running',?1,1,1)", [ledger]).unwrap();
        let (zip, _) = build_workspace_snapshot_zip(&conn, src.path(), "test", false).unwrap();
        let path = dst.path().join("knowstar.db");
        let mut dest = open_db(&path).unwrap();
        restore_workspace_from_zip_bytes(&mut dest, dst.path(), &zip, &[]).unwrap();
        drop(dest);
        let dest = open_db(&path).unwrap();
        assert_eq!(crate::tasks::recover_interrupted_tasks(&dest).unwrap(), 0);
        assert_eq!(count(&dest, "SELECT count(*) FROM task
            WHERE id='t' AND status='paused' AND error_code='review_quote_stale'"), 1);
        let saved: String = dest.query_row(
            "SELECT output_json FROM task_step WHERE id='st' AND status='paused'",
            [], |r| r.get(0),
        ).unwrap();
        assert_eq!(saved, ledger);
        assert_eq!(count(&dest, "SELECT count(*) FROM rs_review_quote"), 0);
        assert_eq!(count(&dest, "SELECT count(*) FROM rs_review_run WHERE request_id='request'"), 1);
    }

    #[test]
    fn review_snapshot_rejects_unusable_image_metadata_even_with_matching_digest() {
        let src = tempdir().unwrap();
        let (conn, image) = review_workspace(src.path());
        let mut previous = image.clone();
        for (path, mime) in [
            (image.clone(), "image/jpeg"),
            (image.replace(".png", ".svg"), "image/svg+xml"),
            (image.replace("00000000-0000-7000-8000-000000000001", "tmp"), "image/png"),
        ] {
            if path != previous {
                let target = src.path().join(&path);
                fs::create_dir_all(target.parent().unwrap()).unwrap();
                fs::rename(src.path().join(&previous), target).unwrap();
                previous = path.clone();
            }
            conn.execute("UPDATE rs_image SET rel_path=?1, mime=?2", params![path, mime]).unwrap();
            assert!(build_workspace_snapshot_zip(&conn, src.path(), "test", false).is_err(),
                "backup should reject {path} {mime}");
        }
    }

    #[test]
    fn review_snapshot_rejects_corrupted_or_missing_images_and_omits_staging() {
        let src = tempdir().unwrap();
        let (conn, image) = review_workspace(src.path());
        let work = src.path().join("materials/run/.review-staging-123");
        fs::create_dir_all(&work).unwrap();
        fs::write(work.join("pending.png"), b"temporary").unwrap();
        let (_, manifest) = build_workspace_snapshot_zip(&conn, src.path(), "test", false).unwrap();
        assert!(!manifest.files.iter().any(|file| file.rel_path.contains(".review-staging")));
        fs::write(src.path().join(&image), b"synthetic defect").unwrap();
        assert!(build_workspace_snapshot_zip(&conn, src.path(), "test", false).is_err());
        fs::remove_file(src.path().join(&image)).unwrap();
        assert!(build_workspace_snapshot_zip(&conn, src.path(), "test", false).is_err());
        conn.execute("UPDATE rs_image SET rel_path='materials/../mistakes/file'", []).unwrap();
        assert!(build_workspace_snapshot_zip(&conn, src.path(), "test", false).is_err());
    }

    #[test]
    fn both_v19_backups_restore_and_reopen_with_figures_and_review_tables() {
        use crate::db::merged_upgrade_tests::{assert_figure_history, figure_v19};
        for figures in [true, false] {
            let src = tempdir().unwrap();
            let dst = tempdir().unwrap();
            let path = src.path().join("knowstar.db");
            let old = if figures {
                figure_v19(&path)
            } else {
                let db = crate::db::open_db_at_schema_version(&path, 19).unwrap();
                db.execute_batch(
                    "INSERT INTO course(id,title,created_at,updated_at) VALUES ('c','Logic',1,1);
                     INSERT INTO rs_bundle VALUES ('req','keep','c',1);",
                )
                .unwrap();
                db
            };
            let external_image = (!figures).then(|| seed_review_image(&old, src.path()));
            let (zip, manifest) =
                build_workspace_snapshot_zip(&old, src.path(), "old", false).unwrap();
            assert_eq!(manifest.schema_version, 19);
            let dest_path = dst.path().join("knowstar.db");
            let mut dest = open_db(&dest_path).unwrap();
            let result =
                restore_workspace_from_zip_bytes(&mut dest, dst.path(), &zip, &[]).unwrap();
            assert_eq!(result.manifest.schema_version, 19);
            drop(dest);
            let reopened = open_db(&dest_path).unwrap();
            assert_eq!(
                count(&reopened, "PRAGMA user_version"),
                i64::from(LATEST_SCHEMA_VERSION)
            );
            assert_eq!(
                count(&reopened, "SELECT count(*) FROM pragma_foreign_key_check"),
                0
            );
            if let Some(image) = external_image {
                assert_eq!(count(&reopened, "SELECT count(*) FROM rs_image"), 1);
                assert_eq!(
                    fs::read(dst.path().join(&image)).unwrap(),
                    b"synthetic figure"
                );
                assert_eq!(
                    count(
                        &reopened,
                        "SELECT count(*) FROM rs_bundle WHERE input_digest='keep'"
                    ),
                    1
                );
                assert_eq!(count(&reopened, "SELECT count(*) FROM figure_attempt"), 0);
                fs::remove_file(src.path().join(image)).unwrap();
                assert!(build_workspace_snapshot_zip(&old, src.path(), "old", false).is_err());
            } else {
                assert_eq!(count(&reopened, "SELECT count(*) FROM rs_image"), 0);
                assert_figure_history(&reopened);
            }
            assert_eq!(count(&old, "PRAGMA user_version"), 19);
        }
    }

    #[test]
    fn direct_sqlite_restore_never_replaces_a_live_database_with_an_unusable_copy() {
        use crate::db::merged_upgrade_tests::{assert_figure_history, figure_v19};
        let root = tempdir().unwrap();
        let src = root.path().join("snapshot.sqlite");
        let mut live = open_db(&root.path().join("live.sqlite")).unwrap();
        live.execute_batch(
            "INSERT INTO course(id,title,created_at,updated_at) VALUES ('live','Keep me',1,1);",
        )
        .unwrap();
        let source = figure_v19(&src);
        source
            .pragma_update(None, "user_version", LATEST_SCHEMA_VERSION + 1)
            .unwrap();
        assert!(restore_sqlite_from_file(&src, &mut live).is_err());
        assert_eq!(
            count(&live, "SELECT count(*) FROM course WHERE id='live'"),
            1
        );
        source
            .execute_batch("PRAGMA user_version=19; CREATE TABLE rs_task_link(sentinel TEXT)")
            .unwrap();
        assert!(restore_sqlite_from_file(&src, &mut live).is_err());
        assert_eq!(
            count(&live, "SELECT count(*) FROM course WHERE id='live'"),
            1
        );
        source.execute_batch("DROP TABLE rs_task_link").unwrap();
        restore_sqlite_from_file(&src, &mut live).unwrap();
        assert_figure_history(&live);
        assert_eq!(count(&live, "SELECT count(*) FROM rs_source"), 0);
        assert_eq!(count(&source, "PRAGMA user_version"), 19);
    }

    #[test]
    fn failed_legacy_migration_is_rejected_before_any_workspace_swap() {
        let src = tempdir().unwrap();
        let dst = tempdir().unwrap();
        let old =
            crate::db::open_db_at_schema_version(&src.path().join("knowstar.db"), 18).unwrap();
        old.execute_batch("CREATE TABLE rs_task_link(sentinel TEXT)")
            .unwrap();
        let (zip, _) = build_workspace_snapshot_zip(&old, src.path(), "old", false).unwrap();
        let (mut dest, image) = review_workspace(dst.path());
        assert!(restore_workspace_from_zip_bytes(&mut dest, dst.path(), &zip, &[]).is_err());
        assert!(!dst.path().join(".restore-safety").exists());
        assert_eq!(count(&dest, "SELECT count(*) FROM rs_review_quote"), 1);
        assert_eq!(
            fs::read(dst.path().join(image)).unwrap(),
            b"synthetic figure"
        );
    }

    #[test]
    fn review_restore_rollback_keeps_live_consent_and_v18_upgrade_runs_once() {
        let src = tempdir().unwrap();
        let dst = tempdir().unwrap();
        let conn = crate::db::open_db_at_schema_version(&src.path().join("knowstar.db"), 18).unwrap();
        let (zip, _) = build_workspace_snapshot_zip(&conn, src.path(), "old", false).unwrap();
        let (mut dest, image) = review_workspace(dst.path());
        let staged = stage_workspace_restore(dst.path(), Cursor::new(&zip)).unwrap();
        let result = apply_staged_workspace_restore(&mut dest, dst.path(), staged, &[], None,
            Some(&|_, _| Err(AppError::db("injected metadata failure"))));
        assert!(result.is_err());
        assert_eq!(count(&dest,"SELECT count(*) FROM rs_review_quote"), 1);
        assert_eq!(fs::read(dst.path().join(&image)).unwrap(), b"synthetic figure");
        restore_workspace_from_zip_bytes(&mut dest, dst.path(), &zip, &[]).unwrap();
        assert_eq!(count(&dest,"PRAGMA user_version"), i64::from(LATEST_SCHEMA_VERSION));
        assert_eq!(count(&dest,"SELECT count(*) FROM rs_review_quote"), 0);
        assert_eq!(count(&dest,"SELECT count(*) FROM pragma_foreign_key_check"), 0);
    }

    #[test]
    fn startup_recovery_guard_allows_only_resolved_safety_copies() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        ensure_workspace_recovered(root).unwrap();
        let copies = root.join(".restore-safety");
        let interrupted = copies.join("pre-restore-older");
        fs::create_dir_all(&interrupted).unwrap();
        fs::create_dir(copies.join("pre-restore-recent")).unwrap();
        ensure_workspace_recovered(root).unwrap();

        let marker = interrupted.join(INCOMPLETE_ROLLBACK_MARKER);
        fs::write(&marker, b"pending").unwrap();
        let err = ensure_workspace_recovered(root).unwrap_err();
        assert_eq!(err.code, "backup_rollback_incomplete");
        assert!(err.message.contains(marker.to_string_lossy().as_ref()));
        assert!(err.message.contains(".rollback-resolved"));
        assert_eq!(fs::read(&marker).unwrap(), b"pending");
        assert!(!root.join("knowstar.db").exists());

        fs::rename(marker, interrupted.join(".rollback-resolved")).unwrap();
        ensure_workspace_recovered(root).unwrap();
    }

    #[test]
    fn startup_recovery_guard_rejects_unreadable_safety_root() {
        let dir = tempdir().unwrap();
        let copies = dir.path().join(".restore-safety");
        fs::write(&copies, b"not a directory").unwrap();
        let err = ensure_workspace_recovered(dir.path()).unwrap_err();
        assert_eq!(err.code, "backup_recovery_check_failed");
        assert!(err.message.contains(copies.to_string_lossy().as_ref()));
    }

    fn make_malicious_zip(entries: &[(&str, &[u8], Option<u32>)]) -> Vec<u8> {
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut zip = ZipWriter::new(&mut cursor);
            for &(name, data, unix_mode) in entries {
                let mut opts = SimpleFileOptions::default()
                    .compression_method(CompressionMethod::Deflated);
                if let Some(mode) = unix_mode {
                    opts = opts.unix_permissions(mode);
                }
                zip.start_file(name, opts).unwrap();
                zip.write_all(data).unwrap();
            }
            zip.finish().unwrap();
        }
        cursor.into_inner()
    }

    #[test]
    fn export_enforces_restore_limits_before_replacing_a_backup() {
        let max_data = MAX_TOTAL_UNCOMPRESSED_BYTES - MAX_MANIFEST_BYTES;
        check_export_limits(MAX_ARCHIVE_FILES - 1, max_data, MAX_MANIFEST_BYTES).unwrap();
        assert!(check_export_limits(MAX_ARCHIVE_FILES, 1, 1).is_err());
        assert!(check_export_limits(1, max_data + 1, MAX_MANIFEST_BYTES).is_err());
        assert!(check_export_limits(1, 1, MAX_MANIFEST_BYTES + 1).is_err());
        let dir = tempdir().unwrap();
        let file = dir.path().join("latest.ksbackup");
        write_limited_backup(&file, b"old", 4).unwrap();
        write_limited_backup(&file, b"good", 4).unwrap();
        assert!(write_limited_backup(&file, b"large", 4).is_err());
        assert_eq!(fs::read(&file).unwrap(), b"good");
        let limit = crate::backup::remote::MAX_REMOTE_SNAPSHOT_BYTES;
        check_output_size(limit, limit).unwrap();
        assert!(check_output_size(limit + 1, limit).is_err());
    }

    #[test]
    fn restore_between_workspaces_relocates_assets_and_keeps_source_intact() {
        let source = tempdir().unwrap();
        let target = tempdir().unwrap();
        let a = source.path();
        let b = target.path();
        let conn = open_db(&a.join("knowstar.db")).unwrap();
        let mut dest = open_db(&b.join("knowstar.db")).unwrap();
        let mut appearance = crate::appearance::get_appearance(&dest).unwrap();
        appearance.high_contrast_text = !appearance.high_contrast_text;
        crate::appearance::set_appearance(&dest, &appearance).unwrap();
        let course = crate::materials::course_create(&conn, "Restore", None).unwrap();
        conn.execute(
            "INSERT INTO task (id, kind, scope_kind, scope_id, title, status, created_at, updated_at)
             VALUES ('lost', 'skill', 'course', ?1, 'Restore task', 'running', 1, 1)",
            [&course.id],
        ).unwrap();
        fs::create_dir_all(a.join("materials/m/slides")).unwrap();
        let original = a.join("materials/m.pdf");
        let slide = a.join("materials/m/slides/1.png");
        fs::write(&original, b"original").unwrap();
        fs::write(&slide, b"slide").unwrap();
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
             VALUES ('m', ?1, 'pdf', 'Notes', ?2, 'abc', 1, 'ready', 1, 1)",
            params![course.id, original.to_string_lossy()],
        ).unwrap();
        conn.execute(
            "INSERT INTO material_slide (material_id, page, image_path) VALUES ('m', 1, ?1)",
            [slide.to_string_lossy()],
        )
        .unwrap();
        conn.execute("INSERT INTO material_cache (sha256, kind, page_count, embeddings_blob, slides_json, created_at, updated_at)
            VALUES ('abc', 'pdf', 1, X'', ?1, 1, 1)",
            [serde_json::json!([{"page":1, "image_path":slide}]).to_string()]).unwrap();
        conn.execute(
            "INSERT INTO mistake (id, course_id, source_image_path, created_at, updated_at)
            VALUES ('err', ?1, ?2, 1, 1)",
            params![course.id, r"D:\old\mistakes\err.png"],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO kv (key, value, updated_at) VALUES ('wallpapers', ?1, 1)",
            [r#"[{"filePath":"/old/wallpapers/bg.jpg"}]"#],
        )
        .unwrap();

        let (zip, _) = build_workspace_snapshot_zip(&conn, a, "0.5.0", true).unwrap();
        restore_workspace_from_zip_bytes(&mut dest, b, &zip, &[]).unwrap();
        let status: String = dest
            .query_row("SELECT status FROM task WHERE id = 'lost'", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(status, "paused");
        assert_eq!(
            crate::appearance::get_appearance(&dest).unwrap(),
            crate::appearance::get_appearance(&conn).unwrap()
        );
        assert_eq!(
            crate::materials::material_read_bytes(&dest, b, "m").unwrap(),
            b"original"
        );
        for (query, relative) in [
            (
                "SELECT image_path FROM material_slide",
                "materials/m/slides/1.png",
            ),
            (
                "SELECT json_extract(slides_json, '$[0].image_path') FROM material_cache",
                "materials/m/slides/1.png",
            ),
            ("SELECT source_image_path FROM mistake", "mistakes/err.png"),
            (
                "SELECT json_extract(value, '$[0].filePath') FROM kv WHERE key = 'wallpapers'",
                "wallpapers/bg.jpg",
            ),
        ] {
            let path: String = dest.query_row(query, [], |r| r.get(0)).unwrap();
            assert_eq!(Path::new(&path), b.join(relative));
        }
        crate::materials::material_delete(&mut dest, "m").unwrap();
        assert!(!b.join("materials/m.pdf").exists());
        assert!(b.join("materials/m/slides/1.png").exists());
        // A previously restored database may still point at the original directory.
        restore_workspace_from_zip_bytes(&mut dest, b, &zip, &[]).unwrap();
        dest.execute(
            "UPDATE material SET file_path = ?1",
            [original.to_string_lossy()],
        )
        .unwrap();
        dest.execute(
            "UPDATE material_slide SET image_path = ?1",
            [slide.to_string_lossy()],
        )
        .unwrap();
        crate::materials::material_delete(&mut dest, "m").unwrap();
        assert_eq!(fs::read(original).unwrap(), b"original");
        assert_eq!(fs::read(slide).unwrap(), b"slide");
    }

    #[test]
    fn live_wal_online_backup_and_restore_roundtrip_preserves_rows_fts_and_assets() {
        let dir = tempdir().unwrap();
        let data_dir = dir.path();
        let db_path = data_dir.join("knowstar.db");
        let mut conn = open_db(&db_path).unwrap();

        // Verify database is actively in WAL mode and has uncheckpointed writes.
        let mode: String = conn
            .query_row("PRAGMA journal_mode;", [], |r| r.get(0))
            .unwrap();
        assert_eq!(mode.to_ascii_lowercase(), "wal");

        let now = now_millis();
        conn.execute(
            "INSERT INTO course (id, title, is_implicit, created_at, updated_at)
             VALUES ('c_wal', 'Linear Algebra WAL', 0, ?1, ?1)",
            [now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
             VALUES ('m_wal', 'c_wal', 'pdf', 'Notes', 'materials/m_wal.pdf', 'deadbeef', 3, 'ready', ?1, ?1)",
            [now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
             VALUES ('s_wal', 'm_wal', NULL, 0, 1, 'Ch 1', 1, 3)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, bbox_json, token_count)
             VALUES ('ch_wal', 's_wal', 'm_wal', 0, '正交矩阵与奇异值分解定理', 1, 1, NULL, 12)",
            [],
        )
        .unwrap();

        // Populate materials, mistakes, and wallpapers directories
        fs::create_dir_all(data_dir.join("materials").join("sub")).unwrap();
        fs::create_dir_all(data_dir.join("mistakes")).unwrap();
        fs::create_dir_all(data_dir.join("wallpapers")).unwrap();
        fs::write(data_dir.join("materials").join("sub").join("m_wal.pdf"), b"%PDF-1.7-original").unwrap();
        fs::write(data_dir.join("mistakes").join("err1.png"), b"PNG-ORIGINAL").unwrap();
        fs::write(data_dir.join("wallpapers").join("wp1.jpg"), b"JPG-ORIGINAL").unwrap();

        let (zip_bytes, manifest) =
            build_workspace_snapshot_zip(&conn, data_dir, "0.3.0", true).unwrap();
        assert_eq!(manifest.format_version, SNAPSHOT_FORMAT_VERSION);
        assert_eq!(manifest.schema_version, LATEST_SCHEMA_VERSION);
        assert!(manifest.include_wallpapers);
        assert_eq!(manifest.files.len(), 4);

        // Inspect must succeed without mutating anything
        let inspected = inspect_snapshot_zip_bytes(&zip_bytes).unwrap();
        assert_eq!(inspected, manifest);

        // Now mutate live DB and files heavily (respecting FK order)
        conn.execute("DELETE FROM chunk WHERE id = 'ch_wal'", [])
            .unwrap();
        conn.execute("DELETE FROM section WHERE id = 's_wal'", [])
            .unwrap();
        conn.execute("DELETE FROM material WHERE id = 'm_wal'", [])
            .unwrap();
        conn.execute("DELETE FROM course WHERE id = 'c_wal'", [])
            .unwrap();
        conn.execute(
            "INSERT INTO course (id, title, is_implicit, created_at, updated_at)
             VALUES ('c_new', 'Temporary Course', 0, ?1, ?1)",
            [now],
        )
        .unwrap();
        fs::write(data_dir.join("materials").join("sub").join("m_wal.pdf"), b"CORRUPTED").unwrap();
        fs::write(data_dir.join("materials").join("extra.txt"), b"should-be-removed").unwrap();
        fs::remove_file(data_dir.join("mistakes").join("err1.png")).unwrap();
        fs::write(data_dir.join("wallpapers").join("wp1.jpg"), b"MODIFIED").unwrap();

        // Restore snapshot
        let res = restore_workspace_from_zip_bytes(&mut conn, data_dir, &zip_bytes, &[]).unwrap();
        assert_eq!(res.restored_files, 4);
        assert!(Path::new(&res.safety_backup_path).join("knowstar.db").is_file());

        // Verify SQLite rows + FTS5 restored accurately
        let title: String = conn
            .query_row("SELECT title FROM course WHERE id = 'c_wal'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(title, "Linear Algebra WAL");
        let tmp_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM course WHERE id = 'c_new'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(tmp_count, 0);
        let fts_hits: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM chunk_fts WHERE chunk_fts MATCH '\"奇异值\"'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(fts_hits, 1);

        // Verify filesystem assets restored and stale extra file removed
        assert_eq!(
            fs::read(data_dir.join("materials").join("sub").join("m_wal.pdf")).unwrap(),
            b"%PDF-1.7-original"
        );
        assert!(!data_dir.join("materials").join("extra.txt").exists());
        assert_eq!(
            fs::read(data_dir.join("mistakes").join("err1.png")).unwrap(),
            b"PNG-ORIGINAL"
        );
        assert_eq!(
            fs::read(data_dir.join("wallpapers").join("wp1.jpg")).unwrap(),
            b"JPG-ORIGINAL"
        );
    }

    #[test]
    fn restore_rejects_zip_slip_symlinks_checksum_tampering_and_newer_schema() {
        let dir = tempdir().unwrap();
        let data_dir = dir.path();
        let db_path = data_dir.join("knowstar.db");
        let mut conn = open_db(&db_path).unwrap();
        let now = now_millis();
        conn.execute(
            "INSERT INTO course (id, title, is_implicit, created_at, updated_at)
             VALUES ('c_keep', 'Untouched Course', 0, ?1, ?1)",
            [now],
        )
        .unwrap();
        fs::create_dir_all(data_dir.join("materials")).unwrap();
        fs::write(data_dir.join("materials").join("keep.txt"), b"keep-me").unwrap();

        // 1. Zip-slip traversal
        let slip_zip = make_malicious_zip(&[("../evil.txt", b"pwn", None)]);
        let err = restore_workspace_from_zip_bytes(&mut conn, data_dir, &slip_zip, &[]).unwrap_err();
        assert_eq!(err.code, "backup_corrupt");
        assert!(!data_dir.parent().unwrap().join("evil.txt").exists());

        // 2. Backslash traversal on Windows
        let backslash_zip = make_malicious_zip(&[("materials\\..\\evil.txt", b"pwn", None)]);
        let err = inspect_snapshot_zip_bytes(&backslash_zip).unwrap_err();
        assert_eq!(err.code, "backup_corrupt");

        // 3. Unix symlink entry
        let symlink_zip = make_malicious_zip(&[("materials/link.pdf", b"/etc/passwd", Some(0o120777))]);
        let err = inspect_snapshot_zip_bytes(&symlink_zip).unwrap_err();
        assert_eq!(err.code, "backup_corrupt");

        // 4. Checksum mismatch inside valid archive structure
        let (valid_zip, mut manifest) =
            build_workspace_snapshot_zip(&conn, data_dir, "0.3.0", false).unwrap();
        manifest.files[0].sha256 = "0".repeat(64);
        let mut tampered_cursor = Cursor::new(Vec::new());
        {
            let mut src_archive = ZipArchive::new(Cursor::new(&valid_zip)).unwrap();
            let mut dst = ZipWriter::new(&mut tampered_cursor);
            let opts = SimpleFileOptions::default();
            for i in 0..src_archive.len() {
                let mut e = src_archive.by_index(i).unwrap();
                let name = e.name().unwrap().into_owned();
                dst.start_file(&name, opts).unwrap();
                if name == "manifest.json" {
                    dst.write_all(&serde_json::to_vec(&manifest).unwrap()).unwrap();
                } else {
                    let mut bytes = Vec::new();
                    e.read_to_end(&mut bytes).unwrap();
                    dst.write_all(&bytes).unwrap();
                }
            }
            dst.finish().unwrap();
        }
        let err = restore_workspace_from_zip_bytes(
            &mut conn,
            data_dir,
            &tampered_cursor.into_inner(),
            &[],
        )
        .unwrap_err();
        assert_eq!(err.code, "backup_corrupt");

        // 5. Newer schema version (> LATEST_SCHEMA_VERSION) rejected with backup_schema_incompatible
        let (_, mut future_manifest) =
            build_workspace_snapshot_zip(&conn, data_dir, "9.9.9", false).unwrap();
        future_manifest.schema_version = LATEST_SCHEMA_VERSION + 1;
        let mut future_cursor = Cursor::new(Vec::new());
        {
            let mut src_archive = ZipArchive::new(Cursor::new(&valid_zip)).unwrap();
            let mut dst = ZipWriter::new(&mut future_cursor);
            let opts = SimpleFileOptions::default();
            for i in 0..src_archive.len() {
                let mut e = src_archive.by_index(i).unwrap();
                let name = e.name().unwrap().into_owned();
                dst.start_file(&name, opts).unwrap();
                if name == "manifest.json" {
                    dst.write_all(&serde_json::to_vec(&future_manifest).unwrap()).unwrap();
                } else {
                    let mut bytes = Vec::new();
                    e.read_to_end(&mut bytes).unwrap();
                    dst.write_all(&bytes).unwrap();
                }
            }
            dst.finish().unwrap();
        }
        let err = inspect_snapshot_zip_bytes(&future_cursor.into_inner()).unwrap_err();
        assert_eq!(err.code, "backup_schema_incompatible");

        // Verify original workspace stayed 100% untouched after all rejected attempts
        let title: String = conn
            .query_row("SELECT title FROM course WHERE id = 'c_keep'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(title, "Untouched Course");
        assert_eq!(fs::read(data_dir.join("materials").join("keep.txt")).unwrap(), b"keep-me");
    }

    #[test]
    fn restore_automatically_rolls_back_db_and_files_when_apply_fails_midway() {
        let dir = tempdir().unwrap();
        let data_dir = dir.path();
        let db_path = data_dir.join("knowstar.db");
        let mut conn = open_db(&db_path).unwrap();
        let now = now_millis();

        // Snapshot state A
        conn.execute(
            "INSERT INTO course (id, title, is_implicit, created_at, updated_at)
             VALUES ('c_snap', 'Snapshot State A', 0, ?1, ?1)",
            [now],
        )
        .unwrap();
        fs::create_dir_all(data_dir.join("materials")).unwrap();
        fs::write(data_dir.join("materials").join("doc.txt"), b"state-A").unwrap();
        let (snap_a_zip, _) = build_workspace_snapshot_zip(&conn, data_dir, "0.3.0", false).unwrap();

        // Advance workspace to state B
        conn.execute("UPDATE course SET title = 'Live State B' WHERE id = 'c_snap'", [])
            .unwrap();
        fs::write(data_dir.join("materials").join("doc.txt"), b"state-B").unwrap();
        fs::write(data_dir.join("materials").join("new_b.txt"), b"only-in-B").unwrap();

        // Inject failure right after directory swap (before SQLite overwrite)
        let fail_hook = || Err(AppError::unknown("simulated mid-restore disk failure"));
        let err = restore_workspace_from_zip_bytes_with_hook(
            &mut conn,
            data_dir,
            &snap_a_zip,
            &[],
            Some(&fail_hook),
        )
        .unwrap_err();
        assert_eq!(err.code, "unknown");
        assert!(err.message.contains("simulated mid-restore disk failure"));

        // Verify BOTH live DB and materials directory rolled back cleanly to State B!
        let title: String = conn
            .query_row("SELECT title FROM course WHERE id = 'c_snap'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(title, "Live State B");
        assert_eq!(fs::read(data_dir.join("materials").join("doc.txt")).unwrap(), b"state-B");
        assert_eq!(fs::read(data_dir.join("materials").join("new_b.txt")).unwrap(), b"only-in-B");
    }

    fn safety_copy(root: &Path) -> PathBuf {
        fs::read_dir(root.join(".restore-safety"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path()
    }

    #[test]
    fn rollback_reports_all_blocked_paths_restores_other_parts_and_keeps_safety_copy() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        let db = root.join("knowstar.db");
        let mut conn = open_db(&db).unwrap();
        let (zip, manifest) = build_workspace_snapshot_zip(&conn, root, "test", true).unwrap();
        for name in ["materials", "mistakes", "wallpapers"] {
            fs::create_dir_all(root.join(name)).unwrap();
            fs::write(root.join(name).join("keep"), b"original").unwrap();
        }

        let fail = || {
            // Obstacles at the first and last directory should not prevent
            // either the middle one or SQLite from being restored.
            fs::write(root.join("materials"), b"occupied")?;
            fs::write(root.join("wallpapers"), b"occupied")?;
            Connection::open(&db)?.execute(
                "UPDATE kv SET value = 'interrupted' WHERE key = ?1",
                [KV_DEVICE_ID_KEY],
            )?;
            Err(AppError::unknown("injected apply failure"))
        };
        let err =
            restore_workspace_from_zip_bytes_with_hook(&mut conn, root, &zip, &[], Some(&fail))
                .unwrap_err();
        assert_eq!(err.code, "backup_rollback_incomplete");
        for detail in ["materials", "wallpapers", "injected apply failure"] {
            assert!(err.message.contains(detail), "{err}");
        }
        assert_eq!(fs::read(root.join("mistakes/keep")).unwrap(), b"original");
        assert_eq!(get_or_create_device_id(&conn).unwrap(), manifest.device_id);

        let safety = safety_copy(root);
        assert!(err.message.contains(safety.to_string_lossy().as_ref()));
        let copies = root.join(".restore-safety");
        for i in 0..=MAX_SAFETY_BACKUPS_KEPT {
            fs::create_dir(copies.join(format!("pre-restore-z{i}"))).unwrap();
        }
        prune_old_safety_backups(&copies, "pre-restore-z1");
        assert_eq!(
            fs::read(safety.join("materials/keep")).unwrap(),
            b"original"
        );
        assert_eq!(
            fs::read(safety.join("wallpapers/keep")).unwrap(),
            b"original"
        );
        assert!(safety.join("knowstar.db").is_file());
    }

    #[test]
    fn rollback_preserves_live_files_and_db_if_safety_sources_become_unavailable() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        let mut conn = open_db(&root.join("knowstar.db")).unwrap();
        fs::create_dir_all(root.join("materials")).unwrap();
        fs::write(root.join("materials/doc"), b"staged").unwrap();
        let (zip, manifest) = build_workspace_snapshot_zip(&conn, root, "test", false).unwrap();
        fs::write(root.join("materials/doc"), b"original").unwrap();

        let fail = || {
            let safety = safety_copy(root);
            fs::rename(safety.join("materials"), safety.join("saved-materials"))?;
            fs::rename(safety.join("knowstar.db"), safety.join("saved.db"))?;
            // SQLite can open an empty file. Reject it before changing the live DB.
            fs::write(safety.join("knowstar.db"), b"")?;
            Err(AppError::unknown("injected apply failure"))
        };
        let err =
            restore_workspace_from_zip_bytes_with_hook(&mut conn, root, &zip, &[], Some(&fail))
                .unwrap_err();
        assert_eq!(err.code, "backup_rollback_incomplete");
        assert!(err.message.contains("materials"));
        assert!(err.message.contains("SQLite (knowstar.db)"));
        assert_eq!(fs::read(root.join("materials/doc")).unwrap(), b"staged");
        assert_eq!(get_or_create_device_id(&conn).unwrap(), manifest.device_id);
    }
}
