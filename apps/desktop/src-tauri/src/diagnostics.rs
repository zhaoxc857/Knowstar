use std::collections::HashSet;
use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::panic::{self, PanicHookInfo};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Once};
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::Utc;
use serde::Serialize;
use tauri::Manager;
use tempfile::NamedTempFile;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::error::{AppError, AppResult};
use crate::export::{ExportToolsStatus, export_check_tools};
use crate::providers::{self, ProviderKind};
use crate::settings::{AppSettings, get_settings};
use crate::state::AppState;

pub const MAX_LOGS_TOTAL_BYTES: u64 = 20 * 1024 * 1024;
pub const MAX_DIAGNOSTIC_LOG_FILE_BYTES: u64 = 10 * 1024 * 1024;
const REDACTED_MARKER: &str = "***REDACTED***";
static PANIC_HOOK_ONCE: Once = Once::new();

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticsExportResult {
    pub output_path: String,
    pub bytes_written: u64,
    pub log_file_count: usize,
    pub crash_log_count: usize,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DiagnosticsProviderSummary {
    id: String,
    name: String,
    kind: ProviderKind,
    base_url: String,
    has_key: bool,
    model_count: usize,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct DiagnosticsSettingsSummary {
    ui_lang: String,
    output_lang: Option<String>,
    theme: crate::settings::Theme,
    onboarding_completed: bool,
    roles: std::collections::HashMap<crate::settings::ModelRole, crate::settings::ModelRef>,
    pandoc_path: Option<String>,
    typst_path: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct DiagnosticsSystemInfo {
    generated_at: String,
    app_version: String,
    os: String,
    arch: String,
    db_user_version: i32,
    export_tools: Option<ExportToolsStatus>,
    settings: DiagnosticsSettingsSummary,
    providers: Vec<DiagnosticsProviderSummary>,
}

fn is_token_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

fn is_bearer_token_char(b: u8) -> bool {
    b.is_ascii_alphanumeric()
        || matches!(b, b'.' | b'_' | b'-' | b'~' | b'+' | b'/' | b'=' | b'|')
}

fn is_kv_key_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

fn is_boundary_before(prev: Option<char>) -> bool {
    match prev {
        None => true,
        Some(c) => !(c.is_ascii_alphanumeric() || c == '_'),
    }
}

fn starts_with_ignore_ascii_case(haystack: &str, needle: &str) -> bool {
    haystack
        .as_bytes()
        .get(..needle.len())
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(needle.as_bytes()))
}

fn ends_with_ignore_ascii_case(haystack: &str, suffix: &str) -> bool {
    haystack.len() >= suffix.len()
        && haystack.as_bytes()[haystack.len() - suffix.len()..]
            .eq_ignore_ascii_case(suffix.as_bytes())
}

fn is_sensitive_kv_key(key: &str) -> Option<bool> {
    if key.eq_ignore_ascii_case("authorization") {
        return Some(true);
    }
    const SENSITIVE_KEY_SUFFIXES: &[&str] = &[
        "api_key",
        "api-key",
        "apikey",
        "access_token",
        "access-token",
        "accesstoken",
        "refresh_token",
        "refresh-token",
        "refreshtoken",
        "id_token",
        "id-token",
        "idtoken",
        "client_secret",
        "client-secret",
        "clientsecret",
        "code_verifier",
        "code-verifier",
        "codeverifier",
    ];
    if SENSITIVE_KEY_SUFFIXES
        .iter()
        .any(|suffix| ends_with_ignore_ascii_case(key, suffix))
    {
        return Some(false);
    }
    None
}

fn try_redact_json_kv(input: &str, start: usize) -> Option<(usize, String)> {
    let rest = &input[start..];
    let (escaped, quote_len) = if rest.starts_with(r#"\""#) {
        (true, 2)
    } else if rest.starts_with('"') {
        (false, 1)
    } else {
        return None;
    };
    let quote_delim = if escaped { r#"\""# } else { "\"" };

    let bytes = rest.as_bytes();
    let mut key_idx = quote_len;
    while key_idx < bytes.len() && is_kv_key_char(bytes[key_idx]) {
        key_idx += 1;
    }
    if key_idx == quote_len || !rest[key_idx..].starts_with(quote_delim) {
        return None;
    }
    let key_name = &rest[quote_len..key_idx];
    is_sensitive_kv_key(key_name)?;
    let key_end = key_idx + quote_len;
    let key_raw = &rest[..key_end];
    let mut idx = key_end;
    while idx < bytes.len() && matches!(bytes[idx], b' ' | b'\t') {
        idx += 1;
    }
    if bytes.get(idx).copied() != Some(b':') {
        return None;
    }
    let sep_start = key_end;
    idx += 1;
    while idx < bytes.len() && matches!(bytes[idx], b' ' | b'\t') {
        idx += 1;
    }
    if !rest[idx..].starts_with(quote_delim) {
        return None;
    }
    let sep_and_space = &rest[sep_start..idx];
    idx += quote_len; // skip opening value quote delimiter

    while idx < bytes.len() {
        if escaped {
            if bytes[idx] == b'"' {
                // Reached unescaped outer JSON string terminator before inner quote closed
                break;
            } else if matches!(bytes[idx], b'\r' | b'\n') {
                break;
            } else if bytes[idx] == b'\\' {
                match bytes.get(idx + 1).copied() {
                    Some(b'"') => {
                        let total_len = idx + 2;
                        let replaced = format!("{key_raw}{sep_and_space}\\\"{REDACTED_MARKER}\\\"");
                        return Some((total_len, replaced));
                    }
                    Some(b'\\') => {
                        if bytes.get(idx + 2).copied() == Some(b'\\')
                            && matches!(bytes.get(idx + 3).copied(), Some(b'"') | Some(b'\\'))
                        {
                            idx += 4;
                        } else {
                            idx += 2;
                        }
                    }
                    Some(_) => {
                        let step = rest[idx + 1..].chars().next().map_or(0, |c| c.len_utf8());
                        idx += 1 + step;
                    }
                    None => {
                        idx += 1;
                    }
                }
            } else {
                idx += rest[idx..].chars().next().map_or(1, |c| c.len_utf8());
            }
        } else if bytes[idx] == b'\\' {
            if idx + 1 < bytes.len() {
                let step = rest[idx + 1..].chars().next().map_or(0, |c| c.len_utf8());
                idx += 1 + step;
            } else {
                idx += 1;
            }
        } else if bytes[idx] == b'"' {
            let total_len = idx + 1;
            let replaced = format!("{key_raw}{sep_and_space}\"{REDACTED_MARKER}\"");
            return Some((total_len, replaced));
        } else if matches!(bytes[idx], b'\r' | b'\n') {
            break;
        } else {
            idx += rest[idx..].chars().next().map_or(1, |c| c.len_utf8());
        }
    }

    // Truncated / unclosed-quote JSON value before \r, \n, outer quote, or EOF
    let replaced = format!("{key_raw}{sep_and_space}{quote_delim}{REDACTED_MARKER}");
    Some((idx, replaced))
}

fn try_redact_bare_kv(input: &str, start: usize, prev: Option<char>) -> Option<(usize, String)> {
    if !is_boundary_before(prev) {
        return None;
    }
    let rest = &input[start..];
    let bytes = rest.as_bytes();
    let mut idx = 0;
    while idx < bytes.len() && is_kv_key_char(bytes[idx]) {
        idx += 1;
    }
    if idx == 0 {
        return None;
    }
    let is_authorization = is_sensitive_kv_key(&rest[..idx])?;
    while idx < bytes.len() && matches!(bytes[idx], b' ' | b'\t') {
        idx += 1;
    }
    if !matches!(bytes.get(idx).copied(), Some(b'=') | Some(b':')) {
        return None;
    }
    idx += 1;
    while idx < bytes.len() && matches!(bytes[idx], b' ' | b'\t') {
        idx += 1;
    }
    if idx >= bytes.len() {
        return None;
    }

    let prefix = &rest[..idx];
    let quote = bytes[idx];
    if quote == b'"' || quote == b'\'' {
        let q = quote as char;
        let mut val_idx = idx + 1;
        while val_idx < bytes.len() {
            if bytes[val_idx] == b'\\' {
                if val_idx + 1 < bytes.len() {
                    let step = rest[val_idx + 1..].chars().next().map_or(0, |c| c.len_utf8());
                    val_idx += 1 + step;
                } else {
                    val_idx += 1;
                }
            } else if bytes[val_idx] == quote {
                return Some((val_idx + 1, format!("{prefix}{q}{REDACTED_MARKER}{q}")));
            } else if matches!(bytes[val_idx], b'\r' | b'\n') {
                break;
            } else {
                val_idx += rest[val_idx..].chars().next().map_or(1, |c| c.len_utf8());
            }
        }
        return Some((val_idx, format!("{prefix}{q}{REDACTED_MARKER}")));
    }

    // Handle `Authorization: <scheme> <token>` as a single credential value
    if is_authorization {
        let mut scheme_end = idx;
        while scheme_end < bytes.len() && is_kv_key_char(bytes[scheme_end]) {
            scheme_end += 1;
        }
        if scheme_end > idx
            && matches!(bytes.get(scheme_end).copied(), Some(b' ') | Some(b'\t'))
        {
            let mut tok_idx = scheme_end;
            while tok_idx < bytes.len() && matches!(bytes[tok_idx], b' ' | b'\t') {
                tok_idx += 1;
            }
            let tok_start = tok_idx;
            while tok_idx < bytes.len() && is_bearer_token_char(bytes[tok_idx]) {
                tok_idx += 1;
            }
            if tok_idx > tok_start {
                return Some((tok_idx, format!("{prefix}{REDACTED_MARKER}")));
            }
        }
    }

    let val_start = idx;
    while idx < bytes.len() {
        let b = bytes[idx];
        if b.is_ascii_whitespace()
            || matches!(b, b',' | b';' | b'&' | b'"' | b'\'' | b')' | b']' | b'}')
        {
            break;
        }
        idx += 1;
    }
    if idx == val_start {
        return None;
    }
    Some((idx, format!("{prefix}{REDACTED_MARKER}")))
}

fn try_redact_bearer(input: &str, start: usize, prev: Option<char>) -> Option<(usize, String)> {
    if !is_boundary_before(prev) {
        return None;
    }
    let rest = &input[start..];
    if !starts_with_ignore_ascii_case(rest, "bearer") {
        return None;
    }
    let bytes = rest.as_bytes();
    let mut idx = "bearer".len();
    if !matches!(bytes.get(idx).copied(), Some(b' ') | Some(b'\t')) {
        return None;
    }
    while idx < bytes.len() && matches!(bytes[idx], b' ' | b'\t') {
        idx += 1;
    }
    let tok_start = idx;
    while idx < bytes.len() && is_bearer_token_char(bytes[idx]) {
        idx += 1;
    }
    if idx == tok_start {
        return None;
    }
    Some((idx, format!("Bearer {REDACTED_MARKER}")))
}

fn try_redact_url_userinfo(
    input: &str,
    start: usize,
    prev: Option<char>,
) -> Option<(usize, String)> {
    if !is_boundary_before(prev) {
        return None;
    }
    let rest = &input[start..];
    let bytes = rest.as_bytes();
    if !bytes.first().is_some_and(u8::is_ascii_alphabetic) {
        return None;
    }
    let mut scheme_len = 1usize;
    while scheme_len < bytes.len()
        && scheme_len <= 16
        && (bytes[scheme_len].is_ascii_alphanumeric()
            || matches!(bytes[scheme_len], b'+' | b'-' | b'.'))
    {
        scheme_len += 1;
    }
    if scheme_len < 2 || !rest[scheme_len..].starts_with("://") {
        return None;
    }

    let auth_start = scheme_len + 3;
    let mut auth_end = auth_start;
    while auth_end < bytes.len() {
        let b = bytes[auth_end];
        if b.is_ascii_whitespace()
            || matches!(
                b,
                b'/' | b'?' | b'#' | b'"' | b'\'' | b'\\' | b')' | b']' | b'}' | b'>' | b',' | b';'
            )
        {
            break;
        }
        auth_end += 1;
    }
    if auth_end <= auth_start {
        return None;
    }

    let authority = &rest[auth_start..auth_end];
    let at_rel = authority.rfind('@')?;
    let userinfo = &authority[..at_rel];
    let host_part = &authority[at_rel + 1..];
    if userinfo.is_empty() || host_part.is_empty() {
        return None;
    }

    let scheme = &rest[..scheme_len];
    let consumed_through_at = auth_start + at_rel + 1;

    if let Some((user, pass)) = userinfo.split_once(':') {
        if pass.is_empty() {
            return None;
        }
        return Some((
            consumed_through_at,
            format!("{scheme}://{user}:{REDACTED_MARKER}@"),
        ));
    }

    if try_redact_prefixed_token(userinfo, 0, None) == Some(userinfo.len()) {
        return Some((
            consumed_through_at,
            format!("{scheme}://{REDACTED_MARKER}@"),
        ));
    }

    None
}

fn try_redact_prefixed_token(input: &str, start: usize, prev: Option<char>) -> Option<usize> {
    if !is_boundary_before(prev) {
        return None;
    }
    let rest = &input[start..];
    let bytes = rest.as_bytes();

    for &(prefix, min_tail_len) in &[
        ("sk-ant-", 8usize),
        ("sk-", 8usize),
        ("AIza", 12usize),
        ("github_pat_", 8usize),
        ("ghp_", 8usize),
        ("gho_", 8usize),
        ("ghu_", 8usize),
        ("ghs_", 8usize),
        ("ghr_", 8usize),
        ("gsk_", 8usize),
        ("xai-", 8usize),
        ("hf_", 8usize),
        ("pplx-", 8usize),
    ] {
        if rest.starts_with(prefix) {
            let mut idx = prefix.len();
            while idx < bytes.len() && is_token_char(bytes[idx]) {
                idx += 1;
            }
            if idx - prefix.len() >= min_tail_len {
                return Some(idx);
            }
        }
    }

    None
}

pub fn redact_secrets(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    let mut prev: Option<char> = None;

    while i < input.len() {
        if let Some((consumed, replacement)) = try_redact_json_kv(input, i) {
            out.push_str(&replacement);
            prev = replacement.chars().last();
            i += consumed;
            continue;
        }
        if let Some((consumed, replacement)) = try_redact_url_userinfo(input, i, prev) {
            out.push_str(&replacement);
            prev = replacement.chars().last();
            i += consumed;
            continue;
        }
        if let Some((consumed, replacement)) = try_redact_bare_kv(input, i, prev) {
            out.push_str(&replacement);
            prev = replacement.chars().last();
            i += consumed;
            continue;
        }
        if let Some((consumed, replacement)) = try_redact_bearer(input, i, prev) {
            out.push_str(&replacement);
            prev = replacement.chars().last();
            i += consumed;
            continue;
        }
        if let Some(consumed) = try_redact_prefixed_token(input, i, prev) {
            out.push_str(REDACTED_MARKER);
            prev = REDACTED_MARKER.chars().last();
            i += consumed;
            continue;
        }

        let ch = input[i..].chars().next().expect("valid utf-8 boundary");
        out.push(ch);
        prev = Some(ch);
        i += ch.len_utf8();
    }

    out
}

pub fn redact_sensitive_text(input: &str) -> String {
    redact_secrets(input)
}

pub(crate) fn summarize_providers_for_diagnostics(
    provider_views: Vec<providers::ProviderView>,
) -> Vec<DiagnosticsProviderSummary> {
    provider_views
        .into_iter()
        .map(|p| DiagnosticsProviderSummary {
            id: p.id,
            name: redact_secrets(&p.name),
            kind: p.kind,
            base_url: redact_secrets(&p.base_url),
            has_key: p.has_key,
            model_count: p.models.len(),
        })
        .collect()
}

pub fn format_crash_log(
    timestamp_iso: &str,
    payload: &str,
    location: Option<&str>,
    backtrace: &str,
) -> String {
    let raw = format!(
        "KnowStar Crash Report\nTimestamp: {timestamp_iso}\nLocation: {}\nPayload: {payload}\n\nBacktrace:\n{backtrace}\n",
        location.unwrap_or("<unknown>")
    );
    redact_secrets(&raw)
}

fn extract_panic_payload(info: &PanicHookInfo<'_>) -> String {
    if let Some(s) = info.payload().downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = info.payload().downcast_ref::<String>() {
        s.clone()
    } else {
        "<non-string panic payload>".to_string()
    }
}

fn write_panic_crash_log(data_dir: &Path, info: &PanicHookInfo<'_>) {
    let logs_dir = data_dir.join("logs");
    if fs::create_dir_all(&logs_dir).is_err() {
        return;
    }

    let now_utc = Utc::now();
    let timestamp_iso = now_utc.to_rfc3339();
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let file_name = format!("crash-{}-{millis}.log", now_utc.format("%Y%m%dT%H%M%SZ"));

    let payload = extract_panic_payload(info);
    let location = info
        .location()
        .map(|loc| format!("{}:{}:{}", loc.file(), loc.line(), loc.column()));
    let backtrace = std::backtrace::Backtrace::force_capture().to_string();
    let content = format_crash_log(&timestamp_iso, &payload, location.as_deref(), &backtrace);

    let crash_path = logs_dir.join(file_name);
    let _ = fs::write(&crash_path, content.as_bytes());
    let _ = rotate_logs(&logs_dir, MAX_LOGS_TOTAL_BYTES);
}

pub fn install_panic_hook(data_dir: PathBuf) {
    PANIC_HOOK_ONCE.call_once(|| {
        let prev_hook = panic::take_hook();
        panic::set_hook(Box::new(move |info| {
            write_panic_crash_log(&data_dir, info);
            prev_hook(info);
        }));
    });
}

fn is_log_file(path: &Path) -> bool {
    path.is_file()
        && path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("log"))
}

pub fn rotate_logs(logs_dir: &Path, max_total_bytes: u64) -> AppResult<()> {
    if !logs_dir.exists() {
        return Ok(());
    }

    let mut entries: Vec<(PathBuf, u64, SystemTime, String)> = Vec::new();
    for entry in fs::read_dir(logs_dir)? {
        let entry = entry?;
        let path = entry.path();
        if !is_log_file(&path) {
            continue;
        }
        let meta = entry.metadata()?;
        let modified = meta.modified().unwrap_or(UNIX_EPOCH);
        let name = entry.file_name().to_string_lossy().into_owned();
        entries.push((path, meta.len(), modified, name));
    }

    entries.sort_by(|a, b| {
        a.2.cmp(&b.2)
            .then_with(|| a.3.starts_with("crash-").cmp(&b.3.starts_with("crash-")))
            .then_with(|| a.3.cmp(&b.3))
    });

    let mut total_bytes: u64 = entries.iter().map(|e| e.1).sum();
    while total_bytes > max_total_bytes && entries.len() > 1 {
        let oldest = entries.remove(0);
        fs::remove_file(&oldest.0)?;
        total_bytes = total_bytes.saturating_sub(oldest.1);
    }

    if entries.len() == 1 && entries[0].1 > max_total_bytes {
        let newest = &entries[0].0;
        if max_total_bytes == 0 {
            fs::write(newest, b"")?;
        } else {
            let buf = fs::read(newest)?;
            let keep_len = usize::try_from(max_total_bytes).unwrap_or(usize::MAX);
            if buf.len() > keep_len {
                let mut start = buf.len() - keep_len;
                while start < buf.len() && (buf[start] & 0b1100_0000) == 0b1000_0000 {
                    start += 1;
                }
                fs::write(newest, &buf[start..])?;
            }
        }
    }

    Ok(())
}

fn sanitize_zip_component(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        "log.txt".to_string()
    } else {
        cleaned
    }
}

pub fn rotate_startup_logs(data_dir: &Path, app_log_dir: Option<&Path>) {
    let data_logs_dir = data_dir.join("logs");
    if let Err(err) = rotate_logs(&data_logs_dir, MAX_LOGS_TOTAL_BYTES) {
        log::warn!("Startup data log rotation failed: {err}");
    }
    if let Some(app_logs) = app_log_dir {
        let same_dir = match (fs::canonicalize(&data_logs_dir), fs::canonicalize(app_logs)) {
            (Ok(a), Ok(b)) => a == b,
            _ => data_logs_dir == app_logs,
        };
        if !same_dir && let Err(err) = rotate_logs(app_logs, MAX_LOGS_TOTAL_BYTES) {
            log::warn!("Startup app log rotation failed: {err}");
        }
    }
}

fn read_log_tail_bounded(path: &Path, max_bytes: u64) -> std::io::Result<Vec<u8>> {
    let mut file = fs::File::open(path)?;
    if max_bytes == 0 {
        return Ok(Vec::new());
    }
    let file_len = file.metadata()?.len();
    if file_len <= max_bytes {
        let mut buf = Vec::with_capacity(usize::try_from(file_len).unwrap_or(0));
        file.take(max_bytes).read_to_end(&mut buf)?;
        return Ok(buf);
    }

    let offset = file_len - max_bytes;
    file.seek(SeekFrom::Start(offset))?;
    let cap = usize::try_from(max_bytes).unwrap_or(10 * 1024 * 1024);
    let mut tail = Vec::with_capacity(cap);
    file.take(max_bytes).read_to_end(&mut tail)?;

    let mut start = 0usize;
    while start < tail.len() && (tail[start] & 0b1100_0000) == 0b1000_0000 {
        start += 1;
    }
    let kept = &tail[start..];
    let skipped = file_len.saturating_sub(kept.len() as u64);
    let header = format!(
        "[... truncated {skipped} leading bytes; showing tail {} bytes ...]\n",
        kept.len()
    );
    let mut out = Vec::with_capacity(header.len() + kept.len());
    out.extend_from_slice(header.as_bytes());
    out.extend_from_slice(kept);
    Ok(out)
}

pub fn build_diagnostics_zip(
    output_path: &Path,
    log_dirs: &[(&str, &Path)],
    system_info_json: &str,
) -> AppResult<DiagnosticsExportResult> {
    build_diagnostics_zip_with_limit(
        output_path,
        log_dirs,
        system_info_json,
        MAX_DIAGNOSTIC_LOG_FILE_BYTES,
    )
}

pub fn build_diagnostics_zip_with_limit(
    output_path: &Path,
    log_dirs: &[(&str, &Path)],
    system_info_json: &str,
    max_log_file_bytes: u64,
) -> AppResult<DiagnosticsExportResult> {
    if let Some(parent) = output_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }

    let parent_dir = output_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let temp = NamedTempFile::new_in(parent_dir)?;

    let mut log_file_count = 0usize;
    let mut crash_log_count = 0usize;
    let mut seen_dirs: HashSet<PathBuf> = HashSet::new();
    let mut used_entries: HashSet<String> = HashSet::new();
    let mut warnings: Vec<String> = Vec::new();

    {
        let mut zip = ZipWriter::new(temp.as_file());
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

        zip.start_file("system-info.json", options)
            .map_err(|e| AppError::export_failed(format!("ZIP start_file failed: {e}")))?;
        zip.write_all(redact_secrets(system_info_json).as_bytes())
            .map_err(|e| AppError::export_failed(format!("ZIP write failed: {e}")))?;

        for &(tag, dir) in log_dirs {
            if !dir.is_dir() {
                continue;
            }
            let canonical = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
            if !seen_dirs.insert(canonical) {
                continue;
            }

            let mut files: Vec<PathBuf> = Vec::new();
            for entry in fs::read_dir(dir)? {
                let entry = entry?;
                let path = entry.path();
                if path.is_file() {
                    files.push(path);
                }
            }
            files.sort();

            for file_path in files {
                let raw_bytes = match read_log_tail_bounded(&file_path, max_log_file_bytes) {
                    Ok(bytes) => bytes,
                    Err(err) => {
                        warnings.push(redact_secrets(&format!(
                            "Skipped unreadable log file {}: {err}",
                            file_path.display()
                        )));
                        continue;
                    }
                };

                let raw_name = file_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("app.log");
                let safe_name = sanitize_zip_component(raw_name);
                let mut archive_name = format!("logs/{tag}/{safe_name}");
                let mut suffix = 1usize;
                while !used_entries.insert(archive_name.clone()) {
                    archive_name = format!("logs/{tag}/{suffix}-{safe_name}");
                    suffix += 1;
                }

                let redacted = redact_secrets(&String::from_utf8_lossy(&raw_bytes));

                zip.start_file(&archive_name, options)
                    .map_err(|e| AppError::export_failed(format!("ZIP start_file failed: {e}")))?;
                zip.write_all(redacted.as_bytes())
                    .map_err(|e| AppError::export_failed(format!("ZIP write failed: {e}")))?;

                log_file_count += 1;
                if raw_name.starts_with("crash-") {
                    crash_log_count += 1;
                }
            }
        }

        if !warnings.is_empty() {
            zip.start_file("diagnostics-warnings.txt", options)
                .map_err(|e| AppError::export_failed(format!("ZIP start_file failed: {e}")))?;
            let warning_body = format!("{}\n", warnings.join("\n"));
            zip.write_all(warning_body.as_bytes())
                .map_err(|e| AppError::export_failed(format!("ZIP write failed: {e}")))?;
        }

        zip.finish()
            .map_err(|e| AppError::export_failed(format!("ZIP finish failed: {e}")))?;
    }

    temp.as_file().sync_all()?;
    temp.persist(output_path)
        .map_err(|e| AppError::export_failed(format!("Failed to persist diagnostics ZIP: {e}")))?;

    let bytes_written = fs::metadata(output_path)?.len();
    Ok(DiagnosticsExportResult {
        output_path: output_path.to_string_lossy().into_owned(),
        bytes_written,
        log_file_count,
        crash_log_count,
    })
}

fn redacted_settings_summary(settings: &AppSettings) -> DiagnosticsSettingsSummary {
    DiagnosticsSettingsSummary {
        ui_lang: settings.ui_lang.clone(),
        output_lang: settings.output_lang.clone(),
        theme: settings.theme,
        onboarding_completed: settings.onboarding_completed,
        roles: settings.roles.clone(),
        pandoc_path: settings.pandoc_path.as_deref().map(redact_secrets),
        typst_path: settings.typst_path.as_deref().map(redact_secrets),
    }
}

pub async fn export_diagnostics_bundle(
    app: &tauri::AppHandle,
    state: &Arc<AppState>,
    output_path: &str,
) -> AppResult<DiagnosticsExportResult> {
    let trimmed = output_path.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid_input("outputPath must not be empty"));
    }
    let out_path = PathBuf::from(trimmed);
    if out_path.is_dir() {
        return Err(AppError::invalid_input(format!(
            "outputPath must be a file path, got directory: {}",
            out_path.display()
        )));
    }

    let (settings, db_user_version, provider_views) = {
        let conn = state
            .db
            .lock()
            .map_err(|_| AppError::db("DB lock poisoned"))?;
        let settings = get_settings(&conn)?;
        let user_version: i32 = conn.query_row("PRAGMA user_version;", [], |row| row.get(0))?;
        let providers = providers::list_providers(&conn, state.secrets.as_ref())?;
        (settings, user_version, providers)
    };

    let export_tools = export_check_tools(state).await.ok();

    let providers_summary = summarize_providers_for_diagnostics(provider_views);

    let system_info = DiagnosticsSystemInfo {
        generated_at: Utc::now().to_rfc3339(),
        app_version: state.app_version.clone(),
        os: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
        db_user_version,
        export_tools,
        settings: redacted_settings_summary(&settings),
        providers: providers_summary,
    };
    let system_info_json = serde_json::to_string_pretty(&system_info)?;

    let data_logs_dir = state.data_dir.join("logs");
    let app_log_dir = app.path().app_log_dir().ok();
    let mut log_dirs: Vec<(&str, &Path)> = vec![("data-logs", data_logs_dir.as_path())];
    if let Some(ref app_logs) = app_log_dir {
        log_dirs.push(("app-logs", app_logs.as_path()));
    }

    build_diagnostics_zip(&out_path, &log_dirs, &system_info_json)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;
    use tempfile::tempdir;
    use zip::ZipArchive;

    #[test]
    fn redact_secrets_masks_all_supported_formats() {
        let input = concat!(
            "openai=sk-proj-AbCdEfGh1234567890 ",
            "anthropic=sk-ant-api03-XyZ987654321 ",
            "gemini=AIzaSyDaB1234567890_xyz ",
            "hdr=\"Authorization\": \"Bearer eyJhbGciOiJIUzI1NiJ9.payload.sig\" ",
            "plain=Bearer tok_abc.123-xyz ",
            "api_key=my_secret_123&other=ok ",
            "apiKey: \"anotherSecretValue\" ",
            "Authorization: Bearer topSecretJwt.456\n",
            "safe_word=disk-1234567890"
        );

        let redacted = redact_secrets(input);
        assert!(!redacted.contains("AbCdEfGh1234567890"));
        assert!(!redacted.contains("XyZ987654321"));
        assert!(!redacted.contains("AIzaSyDaB1234567890_xyz"));
        assert!(!redacted.contains("eyJhbGciOiJIUzI1NiJ9"));
        assert!(!redacted.contains("tok_abc.123-xyz"));
        assert!(!redacted.contains("my_secret_123"));
        assert!(!redacted.contains("anotherSecretValue"));
        assert!(!redacted.contains("topSecretJwt.456"));
        assert!(redacted.contains(REDACTED_MARKER));
        assert!(redacted.contains("other=ok"));
        assert!(redacted.contains("disk-1234567890"));
    }

    #[test]
    fn redact_secrets_masks_prefixed_api_keys_and_base64_bearer_tokens() {
        let input = concat!(
            "openai_api_key=custom_secret_123 ",
            "KNOWSTAR_API_KEY=custom_secret_456 ",
            r#"{"gemini_api_key":"custom_secret_789","safe":"keep_me"} "#,
            "Authorization: Bearer abc+def/ghi= ",
            "standalone=Bearer xyz+123/456=="
        );

        let redacted = redact_secrets(input);
        assert!(!redacted.contains("custom_secret_123"));
        assert!(!redacted.contains("custom_secret_456"));
        assert!(!redacted.contains("custom_secret_789"));
        assert!(!redacted.contains("abc+def/ghi="));
        assert!(!redacted.contains("+def/ghi="));
        assert!(!redacted.contains("xyz+123/456=="));
        assert!(redacted.contains("openai_api_key=***REDACTED***"));
        assert!(redacted.contains("KNOWSTAR_API_KEY=***REDACTED***"));
        assert!(redacted.contains(r#"{"gemini_api_key":"***REDACTED***","safe":"keep_me"}"#));
        assert!(redacted.contains("Authorization: ***REDACTED***"));
        assert!(redacted.contains("standalone=Bearer ***REDACTED***"));
    }

    #[test]
    fn rotate_logs_enforces_cap_by_deleting_oldest_first() {
        let dir = tempdir().unwrap();
        let f1 = dir.path().join("01-old.log");
        let f2 = dir.path().join("02-mid.log");
        let f3 = dir.path().join("03-new.log");

        fs::write(&f1, vec![b'a'; 600]).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::write(&f2, vec![b'b'; 600]).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::write(&f3, vec![b'c'; 600]).unwrap();

        rotate_logs(dir.path(), 1000).unwrap();

        assert!(!f1.exists());
        assert!(!f2.exists());
        assert!(f3.exists());
        assert_eq!(fs::metadata(&f3).unwrap().len(), 600);

        // Single file exceeding cap is truncated cleanly
        let f4 = dir.path().join("04-huge.log");
        fs::remove_file(&f3).unwrap();
        fs::write(&f4, vec![b'z'; 1500]).unwrap();
        rotate_logs(dir.path(), 500).unwrap();
        assert!(f4.exists());
        assert!(fs::metadata(&f4).unwrap().len() <= 500);
    }

    #[test]
    fn crash_log_formatting_and_diagnostics_zip_redact_secrets() {
        let crash_text = format_crash_log(
            "2026-12-05T00:00:00Z",
            "boom with api_key=secret_payload_123 and sk-1234567890abcdef",
            Some("src/main.rs:42:5"),
            "0: frame Authorization: Bearer secret.jwt.token",
        );
        assert!(!crash_text.contains("secret_payload_123"));
        assert!(!crash_text.contains("1234567890abcdef"));
        assert!(!crash_text.contains("secret.jwt.token"));
        assert!(crash_text.contains("src/main.rs:42:5"));
        assert!(crash_text.contains(REDACTED_MARKER));

        let temp = tempdir().unwrap();
        let data_logs = temp.path().join("data_logs");
        let app_logs = temp.path().join("app_logs");
        fs::create_dir_all(&data_logs).unwrap();
        fs::create_dir_all(&app_logs).unwrap();

        fs::write(data_logs.join("crash-20261205.log"), &crash_text).unwrap();
        fs::write(
            app_logs.join("knowstar.log"),
            "INFO request failed Authorization: Bearer leaked_token_999\n",
        )
        .unwrap();

        let out_zip = temp.path().join("out").join("diag.zip");
        let result = build_diagnostics_zip(
            &out_zip,
            &[("data-logs", &data_logs), ("app-logs", &app_logs)],
            r#"{"appVersion":"0.1.0","apiKey":"sk-ant-should_not_leak_123"}"#,
        )
        .unwrap();

        assert_eq!(result.log_file_count, 2);
        assert_eq!(result.crash_log_count, 1);
        assert!(result.bytes_written > 0);
        assert!(out_zip.is_file());

        let file = File::open(&out_zip).unwrap();
        let mut archive = ZipArchive::new(file).unwrap();
        assert_eq!(archive.len(), 3);

        let mut sys_info = String::new();
        archive
            .by_name("system-info.json")
            .unwrap()
            .read_to_string(&mut sys_info)
            .unwrap();
        assert!(!sys_info.contains("should_not_leak_123"));
        assert!(sys_info.contains(REDACTED_MARKER));

        let mut app_log = String::new();
        archive
            .by_name("logs/app-logs/knowstar.log")
            .unwrap()
            .read_to_string(&mut app_log)
            .unwrap();
        assert!(!app_log.contains("leaked_token_999"));
        assert!(app_log.contains(REDACTED_MARKER));
    }

    #[test]
    fn redact_secrets_masks_json_escaped_credentials() {
        let input = r#"{"payload":"{\"apiKey\":\"custom_secret_123\",\"api_key\": \"another_secret_456\",\"authorization\":\"Bearer jwt.tok~en\",\"nested\":\"val\\\"still_ok\",\"safe\":\"keep_me\"}"}"#;
        let redacted = redact_secrets(input);
        assert!(!redacted.contains("custom_secret_123"));
        assert!(!redacted.contains("another_secret_456"));
        assert!(!redacted.contains("jwt.tok~en"));
        assert!(redacted.contains(r#"\"apiKey\":\"***REDACTED***\""#));
        assert!(redacted.contains(r#"\"api_key\": \"***REDACTED***\""#));
        assert!(redacted.contains(r#"\"authorization\":\"***REDACTED***\""#));
        assert!(redacted.contains(r#"\"safe\":\"keep_me\""#));
    }

    #[test]
    fn redact_secrets_masks_non_bearer_auth_schemes_and_tilde_tokens() {
        let input = concat!(
            "Authorization: Basic dXNlcjpwYXNz==\n",
            "Authorization: Token tok_abc~123\n",
            "Authorization: ApiKey key.val~xyz\n",
            "Authorization: Bearer rfc6750~tok_123\n",
            "plain=Bearer standalone~tok_456"
        );
        let redacted = redact_secrets(input);
        assert!(!redacted.contains("dXNlcjpwYXNz"));
        assert!(!redacted.contains("tok_abc~123"));
        assert!(!redacted.contains("key.val~xyz"));
        assert!(!redacted.contains("rfc6750~tok_123"));
        assert!(!redacted.contains("standalone~tok_456"));
        assert!(redacted.contains("Authorization: ***REDACTED***"));
        assert!(redacted.contains("plain=Bearer ***REDACTED***"));
    }

    #[test]
    fn redact_secrets_masks_truncated_unclosed_quote_values() {
        let bare_eof = r#"api_key="truncated_secret"#;
        let bare_nl = "api_key=\"truncated_secret\nsafe=keep_me";
        let json_eof = r#"{"apiKey": "truncated"#;
        let json_nl = "{\"apiKey\": \"truncated\n\"safe\": \"keep_me\"}";
        let escaped_outer_end = r#"{"payload":"{\"apiKey\":\"truncated_inner"}"#;

        let r_bare_eof = redact_secrets(bare_eof);
        assert!(!r_bare_eof.contains("truncated_secret"));
        assert!(r_bare_eof.contains(REDACTED_MARKER));

        let r_bare_nl = redact_secrets(bare_nl);
        assert!(!r_bare_nl.contains("truncated_secret"));
        assert!(r_bare_nl.contains("\nsafe=keep_me"));

        let r_json_eof = redact_secrets(json_eof);
        assert!(!r_json_eof.contains("truncated"));
        assert!(r_json_eof.contains(REDACTED_MARKER));

        let r_json_nl = redact_secrets(json_nl);
        assert!(!r_json_nl.contains("truncated"));
        assert!(r_json_nl.contains("\n\"safe\": \"keep_me\"}"));

        let r_escaped = redact_secrets(escaped_outer_end);
        assert!(!r_escaped.contains("truncated_inner"));
        assert!(r_escaped.contains(REDACTED_MARKER));
    }

    #[test]
    fn rotate_logs_preserves_crash_logs_on_identical_timestamp_tie() {
        let dir = tempdir().unwrap();
        let regular_path = dir.path().join("z-regular.log");
        let crash_path = dir.path().join("crash-20261205.log");

        let fixed_time = UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        {
            let mut f = File::create(&regular_path).unwrap();
            f.write_all(&vec![b'r'; 600]).unwrap();
            f.set_modified(fixed_time).unwrap();
        }
        {
            let mut f = File::create(&crash_path).unwrap();
            f.write_all(&vec![b'c'; 600]).unwrap();
            f.set_modified(fixed_time).unwrap();
        }

        rotate_logs(dir.path(), 700).unwrap();

        assert!(!regular_path.exists());
        assert!(crash_path.exists());
    }

    #[test]
    fn build_diagnostics_zip_skips_unreadable_file_and_writes_warning() {
        let temp = tempdir().unwrap();
        let logs_dir = temp.path().join("logs");
        fs::create_dir_all(&logs_dir).unwrap();

        let good_log = logs_dir.join("good.log");
        fs::write(&good_log, "INFO ok api_key=good_secret\n").unwrap();

        let locked_log = logs_dir.join("locked.log");
        fs::write(&locked_log, "secret_in_locked_file\n").unwrap();

        #[cfg(windows)]
        let _locked_guard = {
            use std::os::windows::fs::OpenOptionsExt;
            fs::OpenOptions::new()
                .read(true)
                .write(true)
                .share_mode(0)
                .open(&locked_log)
                .unwrap()
        };

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&locked_log, fs::Permissions::from_mode(0o000)).unwrap();
        }

        let out_zip = temp.path().join("out").join("diag.zip");
        let result = build_diagnostics_zip(&out_zip, &[("app-logs", &logs_dir)], "{}").unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&locked_log, fs::Permissions::from_mode(0o644));
        }

        assert_eq!(result.log_file_count, 1);
        let file = File::open(&out_zip).unwrap();
        let mut archive = ZipArchive::new(file).unwrap();

        let mut good_content = String::new();
        archive
            .by_name("logs/app-logs/good.log")
            .unwrap()
            .read_to_string(&mut good_content)
            .unwrap();
        assert!(!good_content.contains("good_secret"));
        assert!(good_content.contains(REDACTED_MARKER));

        let mut warnings = String::new();
        archive
            .by_name("diagnostics-warnings.txt")
            .unwrap()
            .read_to_string(&mut warnings)
            .unwrap();
        assert!(warnings.contains("locked.log"));
    }

    #[test]
    fn redact_secrets_masks_url_userinfo_and_github_tokens() {
        let input = concat!(
            "proxy=https://alice:s3cr3tP@ss!@proxy.internal:8443/v1?api_key=q_secret_1 ",
            "repo=https://ghp_1234567890abcdef@github.com/org/repo.git ",
            "classic=ghp_AbCdEfGh1234567890 ",
            "fine=github_pat_11ABCDEF0_1234567890xyz ",
            "sanctum=Bearer 42|sanctum_secret_999 ",
            "ssh_safe=ssh://git@github.com/org/repo.git"
        );
        let redacted = redact_secrets(input);
        assert!(!redacted.contains("s3cr3tP@ss"));
        assert!(!redacted.contains("q_secret_1"));
        assert!(!redacted.contains("1234567890abcdef"));
        assert!(!redacted.contains("AbCdEfGh1234567890"));
        assert!(!redacted.contains("11ABCDEF0_1234567890xyz"));
        assert!(!redacted.contains("sanctum_secret_999"));
        assert!(redacted.contains("https://alice:***REDACTED***@proxy.internal:8443/v1?api_key=***REDACTED***"));
        assert!(redacted.contains("https://***REDACTED***@github.com/org/repo.git"));
        assert!(redacted.contains("ssh://git@github.com/org/repo.git"));
    }

    #[test]
    fn startup_log_rotation_and_bounded_zip_tail_read_preserve_utf8_and_redact() {
        let temp = tempdir().unwrap();
        let data_dir = temp.path().join("data");
        let data_logs = data_dir.join("logs");
        let app_logs = temp.path().join("app_logs");
        fs::create_dir_all(&data_logs).unwrap();
        fs::create_dir_all(&app_logs).unwrap();

        // Populate oversized logs (> 20 MiB total in app_logs) to verify rotate_startup_logs
        let old_huge = app_logs.join("00-old.log");
        let recent_ok = app_logs.join("01-recent.log");
        fs::write(&old_huge, vec![b'x'; 12 * 1024 * 1024]).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::write(&recent_ok, vec![b'y'; 9 * 1024 * 1024]).unwrap();
        rotate_startup_logs(&data_dir, Some(&app_logs));
        assert!(!old_huge.exists(), "startup log rotation must evict oldest log above cap");
        assert!(recent_ok.exists());
        fs::remove_file(&recent_ok).unwrap();

        // Write multi-byte UTF-8 CJK log exceeding custom 512-byte per-file ZIP tail cap
        let mut oversized = "头部旧日志记录将被截断\n".repeat(40);
        oversized.push_str("TAIL_MARKER api_key=tail_secret_777 尾部保留正常\n");
        fs::write(data_logs.join("huge.log"), oversized.as_bytes()).unwrap();

        let out_zip = temp.path().join("bounded.zip");
        let res = build_diagnostics_zip_with_limit(
            &out_zip,
            &[("data-logs", &data_logs)],
            "{}",
            256,
        )
        .unwrap();
        assert_eq!(res.log_file_count, 1);

        let file = File::open(&out_zip).unwrap();
        let mut archive = ZipArchive::new(file).unwrap();
        let mut archived_log = String::new();
        archive
            .by_name("logs/data-logs/huge.log")
            .unwrap()
            .read_to_string(&mut archived_log)
            .unwrap();
        assert!(archived_log.contains("truncated"));
        assert!(archived_log.contains("TAIL_MARKER"));
        assert!(archived_log.contains("尾部保留正常"));
        assert!(!archived_log.contains('\u{FFFD}'));
        assert!(!archived_log.contains("tail_secret_777"));
        assert!(archived_log.contains(REDACTED_MARKER));
    }

    #[test]
    fn redact_secrets_masks_oauth_tokens_and_pkce_keys() {
        const SYNTH_MARKER: &str = "ks_synth_cred_marker_01928374";
        let oauth_keys = [
            "access_token",
            "access-token",
            "refresh_token",
            "refresh-token",
            "id_token",
            "id-token",
            "client_secret",
            "client-secret",
            "code_verifier",
        ];

        for key in oauth_keys {
            let bare_eq = format!("INFO oauth {key}={SYNTH_MARKER}_{key} status=401");
            let bare_colon = format!("WARN {key}: \"{SYNTH_MARKER}_{key}\" retry=false");
            let json_kv = format!(r#"{{"{key}": "{SYNTH_MARKER}_{key}", "promptTokens": "128", "errorCode": "chatgpt_login"}}"#);
            let escaped_json = format!(
                r#"{{"body":"{{\"{key}\":\"{SYNTH_MARKER}_{key}\",\"safe\":\"keep_me\"}}"}}"#
            );
            let query_kv = format!(
                "https://auth.openai.com/oauth/token?{key}={SYNTH_MARKER}_{key}&grant_type=refresh_token"
            );
            let truncated = format!(r#"{key}="{SYNTH_MARKER}_truncated"#);

            for (label, sample) in [
                ("bare_eq", &bare_eq),
                ("bare_colon", &bare_colon),
                ("json_kv", &json_kv),
                ("escaped_json", &escaped_json),
                ("query_kv", &query_kv),
                ("truncated", &truncated),
            ] {
                let redacted = redact_sensitive_text(sample);
                assert!(
                    !redacted.contains(SYNTH_MARKER),
                    "OAuth key '{key}' ({label}) leaked synthetic marker in redacted output: {redacted}"
                );
                assert!(
                    redacted.contains(REDACTED_MARKER),
                    "OAuth key '{key}' ({label}) did not emit REDACTED_MARKER: {redacted}"
                );
            }
        }

        let safe_sample = r#"{"promptTokens":"128","completion_tokens":"64","errorCode":"chatgpt_login","client_id":"app_public_id"}"#;
        assert_eq!(redact_sensitive_text(safe_sample), safe_sample);
    }
}
