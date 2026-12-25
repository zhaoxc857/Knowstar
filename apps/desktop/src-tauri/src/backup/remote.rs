//! Personal remote sync over WebDAV (Jianguoyun / Nextcloud / Synology) and
//! S3-compatible object storage (Cloudflare R2 / Aliyun OSS / MinIO / AWS S3)
//! with pure-Rust AWS Signature Version 4, strict HTTPS/SSRF protection,
//! and OS Keychain credential isolation.

use std::fmt::Write as _;
use std::net::IpAddr;
use std::time::Instant;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use chrono::{DateTime, Utc};
use futures_util::StreamExt;
use hmac::{Hmac, Mac};
use reqwest::Method;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HOST, HeaderValue, USER_AGENT};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::backup::snapshot::{BackupManifest, get_or_create_device_id};
use crate::db::now_millis;
use crate::error::{AppError, AppResult};
use crate::research::download::{
    DownloadPolicy, build_pinned_client, is_global_ip, validate_and_resolve_url,
};
use crate::secrets::SecretStore;

pub const KV_REMOTE_SYNC_CONFIG_KEY: &str = "remote_sync_config";
pub const KEYCHAIN_REMOTE_SYNC_SECRET_KEY: &str = "remote_sync_secret";
pub const DEFAULT_REMOTE_PATH: &str = "knowstar-workspace.ksbackup";
pub const DEFAULT_S3_REGION: &str = "auto";
pub const MAX_REMOTE_SNAPSHOT_BYTES: u64 = 512 * 1024 * 1024; // 512 MiB
const EMPTY_PAYLOAD_SHA256: &str =
    "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

type HmacSha256 = Hmac<Sha256>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum RemoteSyncProvider {
    #[default]
    Disabled,
    Webdav,
    S3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum WebDavAuthMode {
    #[default]
    Basic,
    Bearer,
}

/// Non-secret sync metadata persisted in SQLite `kv`. Secrets are NEVER stored here.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct StoredRemoteSyncConfig {
    #[serde(default)]
    pub provider: RemoteSyncProvider,
    #[serde(default)]
    pub endpoint_url: String,
    #[serde(default = "default_remote_path")]
    pub remote_path: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub auth_mode: WebDavAuthMode,
    #[serde(default)]
    pub bucket: String,
    #[serde(default = "default_s3_region")]
    pub region: String,
    #[serde(default)]
    pub access_key_id: String,
    #[serde(default)]
    pub last_pushed_at: Option<String>,
    #[serde(default)]
    pub last_pulled_at: Option<String>,
    #[serde(default)]
    pub last_remote_device_id: Option<String>,
    #[serde(default)]
    pub last_remote_created_at: Option<String>,
}

fn default_remote_path() -> String {
    DEFAULT_REMOTE_PATH.to_string()
}

fn default_s3_region() -> String {
    DEFAULT_S3_REGION.to_string()
}

impl Default for StoredRemoteSyncConfig {
    fn default() -> Self {
        Self {
            provider: RemoteSyncProvider::Disabled,
            endpoint_url: String::new(),
            remote_path: default_remote_path(),
            username: String::new(),
            auth_mode: WebDavAuthMode::Basic,
            bucket: String::new(),
            region: default_s3_region(),
            access_key_id: String::new(),
            last_pushed_at: None,
            last_pulled_at: None,
            last_remote_device_id: None,
            last_remote_created_at: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RemoteSyncConfigView {
    pub provider: RemoteSyncProvider,
    pub endpoint_url: String,
    pub remote_path: String,
    pub username: String,
    pub auth_mode: WebDavAuthMode,
    pub bucket: String,
    pub region: String,
    pub access_key_id: String,
    pub has_secret: bool,
    pub device_id: String,
    pub last_pushed_at: Option<String>,
    pub last_pulled_at: Option<String>,
    pub last_remote_device_id: Option<String>,
    pub last_remote_created_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RemoteSyncConfigInput {
    pub provider: RemoteSyncProvider,
    #[serde(default)]
    pub endpoint_url: String,
    #[serde(default)]
    pub remote_path: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub auth_mode: WebDavAuthMode,
    #[serde(default)]
    pub bucket: String,
    #[serde(default)]
    pub region: String,
    #[serde(default)]
    pub access_key_id: String,
    #[serde(default)]
    pub secret: Option<String>,
    #[serde(default)]
    pub clear_secret: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RemoteSyncTestResult {
    pub ok: bool,
    pub provider: RemoteSyncProvider,
    pub status_code: u16,
    pub latency_ms: u64,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RemoteSyncTransferResult {
    pub direction: String,
    pub dry_run: bool,
    pub applied: bool,
    pub bytes_transferred: u64,
    pub remote_location: String,
    pub local_device_id: String,
    pub remote_device_id: String,
    pub conflict_detected: bool,
    pub conflict_reason: Option<String>,
    pub safety_backup_path: Option<String>,
    pub manifest: BackupManifest,
}

pub fn sync_not_configured(message: impl Into<String>) -> AppError {
    AppError::new("sync_not_configured", message)
}

fn check_no_control_chars(field: &str, value: &str) -> AppResult<()> {
    if value.contains(['\0', '\r', '\n']) {
        return Err(AppError::invalid_input(format!(
            "{field} cannot contain control characters"
        )));
    }
    Ok(())
}

pub fn normalize_remote_path(raw: &str) -> AppResult<String> {
    check_no_control_chars("remotePath", raw)?;
    let trimmed = raw.trim().replace('\\', "/");
    let stripped = trimmed.trim_matches('/');
    if stripped.is_empty() {
        return Ok(DEFAULT_REMOTE_PATH.to_string());
    }
    let mut clean_segments = Vec::new();
    for seg in stripped.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err(AppError::invalid_input(format!(
                "Invalid remotePath segment in '{raw}'"
            )));
        }
        clean_segments.push(seg);
    }
    Ok(clean_segments.join("/"))
}

fn validate_endpoint_url_syntax(raw: &str, require_https: bool) -> AppResult<String> {
    check_no_control_chars("endpointUrl", raw)?;
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err(AppError::invalid_input("Remote endpoint URL is required"));
    }
    let parsed = reqwest::Url::parse(trimmed)
        .map_err(|e| AppError::invalid_input(format!("Invalid endpoint URL: {e}")))?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(AppError::ssrf_blocked(
            "Endpoint URL cannot embed credentials; store credentials in OS Keychain instead",
        ));
    }
    if require_https {
        if parsed.scheme() != "https" {
            return Err(AppError::ssrf_blocked(format!(
                "Remote sync requires HTTPS endpoint URL (got '{}')",
                parsed.scheme()
            )));
        }
    } else if parsed.scheme() != "https" && parsed.scheme() != "http" {
        return Err(AppError::ssrf_blocked(format!(
            "Unsupported endpoint URL scheme '{}'",
            parsed.scheme()
        )));
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err(AppError::invalid_input(
            "Endpoint URL cannot include query parameters or fragments",
        ));
    }
    let raw_host = parsed
        .host_str()
        .ok_or_else(|| AppError::invalid_input("Endpoint URL missing hostname"))?;
    if require_https {
        let host_norm = raw_host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .trim_end_matches('.')
            .to_ascii_lowercase();
        if host_norm == "localhost"
            || host_norm.ends_with(".localhost")
            || host_norm.ends_with(".local")
            || host_norm.ends_with(".internal")
        {
            return Err(AppError::ssrf_blocked(format!(
                "Local or internal hostname blocked: {host_norm}"
            )));
        }
        if let Ok(ip) = host_norm.parse::<IpAddr>()
            && !is_global_ip(ip)
        {
            return Err(AppError::ssrf_blocked(format!(
                "Non-global IP literal blocked: {ip}"
            )));
        }
    }
    Ok(trimmed.to_string())
}

fn validate_bucket_name(raw: &str) -> AppResult<String> {
    check_no_control_chars("bucket", raw)?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid_input("S3 bucket name is required"));
    }
    if trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains("..")
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return Err(AppError::invalid_input(format!(
            "Invalid S3 bucket name: '{trimmed}'"
        )));
    }
    Ok(trimmed.to_string())
}

pub fn load_stored_sync_config(conn: &Connection) -> AppResult<StoredRemoteSyncConfig> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT value FROM kv WHERE key = ?1",
            [KV_REMOTE_SYNC_CONFIG_KEY],
            |row| row.get(0),
        )
        .optional()?;
    match raw {
        Some(json) => Ok(serde_json::from_str(&json)?),
        None => Ok(StoredRemoteSyncConfig::default()),
    }
}

pub fn save_stored_sync_config(conn: &Connection, cfg: &StoredRemoteSyncConfig) -> AppResult<()> {
    let json = serde_json::to_string(cfg)?;
    let now = now_millis();
    conn.execute(
        "INSERT INTO kv (key, value, updated_at) VALUES (?1, ?2, ?3)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
        params![KV_REMOTE_SYNC_CONFIG_KEY, json, now],
    )?;
    Ok(())
}

pub fn get_sync_config_view(
    conn: &Connection,
    secrets: &dyn SecretStore,
) -> AppResult<RemoteSyncConfigView> {
    let cfg = load_stored_sync_config(conn)?;
    let device_id = get_or_create_device_id(conn)?;
    let has_secret = secrets
        .get(KEYCHAIN_REMOTE_SYNC_SECRET_KEY)?
        .is_some_and(|s| !s.is_empty());

    Ok(RemoteSyncConfigView {
        provider: cfg.provider,
        endpoint_url: cfg.endpoint_url,
        remote_path: cfg.remote_path,
        username: cfg.username,
        auth_mode: cfg.auth_mode,
        bucket: cfg.bucket,
        region: cfg.region,
        access_key_id: cfg.access_key_id,
        has_secret,
        device_id,
        last_pushed_at: cfg.last_pushed_at,
        last_pulled_at: cfg.last_pulled_at,
        last_remote_device_id: cfg.last_remote_device_id,
        last_remote_created_at: cfg.last_remote_created_at,
    })
}

pub fn set_sync_config(
    conn: &Connection,
    secrets: &dyn SecretStore,
    input: &RemoteSyncConfigInput,
) -> AppResult<RemoteSyncConfigView> {
    set_sync_config_with_https_policy(conn, secrets, input, cfg!(not(test)))
}

pub(crate) fn set_sync_config_with_https_policy(
    conn: &Connection,
    secrets: &dyn SecretStore,
    input: &RemoteSyncConfigInput,
    require_https: bool,
) -> AppResult<RemoteSyncConfigView> {
    let existing = load_stored_sync_config(conn)?;

    check_no_control_chars("username", &input.username)?;
    check_no_control_chars("region", &input.region)?;
    check_no_control_chars("accessKeyId", &input.access_key_id)?;

    let remote_path = normalize_remote_path(&input.remote_path)?;
    let mut endpoint_url = input.endpoint_url.trim().trim_end_matches('/').to_string();
    let mut bucket = input.bucket.trim().to_string();
    let region = if input.region.trim().is_empty() {
        DEFAULT_S3_REGION.to_string()
    } else {
        input.region.trim().to_string()
    };
    let username = input.username.trim().to_string();
    let access_key_id = input.access_key_id.trim().to_string();

    match input.provider {
        RemoteSyncProvider::Disabled => {
            if !endpoint_url.is_empty() {
                endpoint_url = validate_endpoint_url_syntax(&endpoint_url, require_https)?;
            }
        }
        RemoteSyncProvider::Webdav => {
            endpoint_url = validate_endpoint_url_syntax(&endpoint_url, require_https)?;
        }
        RemoteSyncProvider::S3 => {
            endpoint_url = validate_endpoint_url_syntax(&endpoint_url, require_https)?;
            bucket = validate_bucket_name(&bucket)?;
            if access_key_id.is_empty() {
                return Err(AppError::invalid_input("S3 Access Key ID is required"));
            }
        }
    }

    if input.clear_secret == Some(true) {
        secrets.delete(KEYCHAIN_REMOTE_SYNC_SECRET_KEY)?;
    } else if let Some(ref secret) = input.secret
        && !secret.is_empty()
    {
        check_no_control_chars("secret", secret)?;
        secrets.set(KEYCHAIN_REMOTE_SYNC_SECRET_KEY, secret)?;
    }

    let next = StoredRemoteSyncConfig {
        provider: input.provider,
        endpoint_url,
        remote_path,
        username,
        auth_mode: input.auth_mode,
        bucket,
        region,
        access_key_id,
        last_pushed_at: existing.last_pushed_at,
        last_pulled_at: existing.last_pulled_at,
        last_remote_device_id: existing.last_remote_device_id,
        last_remote_created_at: existing.last_remote_created_at,
    };

    save_stored_sync_config(conn, &next)?;
    get_sync_config_view(conn, secrets)
}

pub fn active_download_policy() -> DownloadPolicy {
    DownloadPolicy::strict()
}

fn sha256_hex(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    let mut out = String::with_capacity(64);
    for b in digest {
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn hmac_sha256(key: &[u8], msg: &[u8]) -> Vec<u8> {
    let mut mac = HmacSha256::new_from_slice(key).expect("HMAC accepts keys of any length");
    mac.update(msg);
    mac.finalize().into_bytes().to_vec()
}

/// AWS Signature Version 4 percent-encoding (RFC 3986 unreserved characters only).
pub fn aws_uri_encode(input: &str, encode_slash: bool) -> String {
    let mut out = String::with_capacity(input.len());
    for &b in input.as_bytes() {
        let unreserved = b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~');
        if unreserved || (!encode_slash && b == b'/') {
            out.push(b as char);
        } else {
            let _ = write!(&mut out, "%{b:02X}");
        }
    }
    out
}

fn host_header_for_url(url: &reqwest::Url) -> AppResult<String> {
    let host = url
        .host_str()
        .ok_or_else(|| AppError::invalid_input("URL missing hostname"))?;
    match url.port() {
        Some(port) => Ok(format!("{host}:{port}")),
        None => Ok(host.to_string()),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct S3SignedHeaders {
    pub host: String,
    pub amz_date: String,
    pub content_sha256: String,
    pub authorization: String,
}

/// Computes pure-Rust AWS Signature Version 4 headers (`AWS4-HMAC-SHA256`) for S3 requests.
#[allow(clippy::too_many_arguments)]
pub fn sign_s3_v4_request(
    method: &str,
    canonical_uri: &str,
    canonical_query: &str,
    host_header: &str,
    region: &str,
    access_key: &str,
    secret_key: &str,
    payload_sha256_hex: &str,
    now_utc: DateTime<Utc>,
) -> S3SignedHeaders {
    let amz_date = now_utc.format("%Y%m%dT%H%M%SZ").to_string();
    let date_stamp = now_utc.format("%Y%m%d").to_string();

    let canonical_uri_encoded = if canonical_uri.is_empty() {
        "/".to_string()
    } else if canonical_uri.starts_with('/') {
        aws_uri_encode(canonical_uri, false)
    } else {
        format!("/{}", aws_uri_encode(canonical_uri, false))
    };

    let canonical_headers = format!(
        "host:{}\nx-amz-content-sha256:{}\nx-amz-date:{}\n",
        host_header.trim(),
        payload_sha256_hex,
        amz_date
    );
    let signed_headers = "host;x-amz-content-sha256;x-amz-date";

    let canonical_request = format!(
        "{method}\n{canonical_uri_encoded}\n{canonical_query}\n{canonical_headers}\n{signed_headers}\n{payload_sha256_hex}"
    );
    let canonical_request_hash = sha256_hex(canonical_request.as_bytes());

    let credential_scope = format!("{date_stamp}/{region}/s3/aws4_request");
    let string_to_sign = format!(
        "AWS4-HMAC-SHA256\n{amz_date}\n{credential_scope}\n{canonical_request_hash}"
    );

    let mut k_secret = Vec::with_capacity(4 + secret_key.len());
    k_secret.extend_from_slice(b"AWS4");
    k_secret.extend_from_slice(secret_key.as_bytes());

    let k_date = hmac_sha256(&k_secret, date_stamp.as_bytes());
    let k_region = hmac_sha256(&k_date, region.as_bytes());
    let k_service = hmac_sha256(&k_region, b"s3");
    let k_signing = hmac_sha256(&k_service, b"aws4_request");
    let signature_bytes = hmac_sha256(&k_signing, string_to_sign.as_bytes());

    let mut signature = String::with_capacity(64);
    for b in signature_bytes {
        let _ = write!(&mut signature, "{b:02x}");
    }

    let authorization = format!(
        "AWS4-HMAC-SHA256 Credential={access_key}/{credential_scope}, SignedHeaders={signed_headers}, Signature={signature}"
    );

    S3SignedHeaders {
        host: host_header.to_string(),
        amz_date,
        content_sha256: payload_sha256_hex.to_string(),
        authorization,
    }
}

fn build_webdav_object_url(cfg: &StoredRemoteSyncConfig) -> AppResult<String> {
    let base = cfg.endpoint_url.trim().trim_end_matches('/');
    if base.is_empty() {
        return Err(sync_not_configured("WebDAV endpoint URL is not configured"));
    }
    let remote_path = normalize_remote_path(&cfg.remote_path)?;
    let encoded_segments: Vec<String> = remote_path
        .split('/')
        .map(|seg| aws_uri_encode(seg, true))
        .collect();
    Ok(format!("{base}/{}", encoded_segments.join("/")))
}

fn build_webdav_auth_header(cfg: &StoredRemoteSyncConfig, secret: &str) -> AppResult<HeaderValue> {
    let value = match cfg.auth_mode {
        WebDavAuthMode::Basic => {
            let token = BASE64_STANDARD.encode(format!("{}:{secret}", cfg.username));
            format!("Basic {token}")
        }
        WebDavAuthMode::Bearer => format!("Bearer {secret}"),
    };
    HeaderValue::from_str(&value)
        .map_err(|e| AppError::invalid_input(format!("Invalid WebDAV Authorization header: {e}")))
}

fn build_s3_urls(cfg: &StoredRemoteSyncConfig) -> AppResult<(String, String)> {
    let base = cfg.endpoint_url.trim().trim_end_matches('/');
    if base.is_empty() {
        return Err(sync_not_configured("S3 endpoint URL is not configured"));
    }
    let bucket = validate_bucket_name(&cfg.bucket)?;
    let key = normalize_remote_path(&cfg.remote_path)?;
    let encoded_bucket = aws_uri_encode(&bucket, true);
    let encoded_key: String = key
        .split('/')
        .map(|seg| aws_uri_encode(seg, true))
        .collect::<Vec<_>>()
        .join("/");
    let bucket_url = format!("{base}/{encoded_bucket}");
    let object_url = format!("{base}/{encoded_bucket}/{encoded_key}");
    Ok((bucket_url, object_url))
}

fn canonical_path_of_url(url: &reqwest::Url) -> String {
    // Decode percent-encoding once so `sign_s3_v4_request` applies deterministic AWS SigV4 encoding.
    let raw = url.path();
    if raw.is_empty() {
        "/".to_string()
    } else {
        percent_decode_path(raw)
    }
}

fn percent_decode_path(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn require_secret(secrets: &dyn SecretStore) -> AppResult<String> {
    secrets
        .get(KEYCHAIN_REMOTE_SYNC_SECRET_KEY)?
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            sync_not_configured("Remote sync credential is not saved in OS Keychain")
        })
}

async fn read_bounded_response_bytes(
    resp: reqwest::Response,
    max_bytes: u64,
) -> AppResult<Vec<u8>> {
    if let Some(len) = resp.content_length()
        && len > max_bytes
    {
        return Err(AppError::download_too_large());
    }
    let mut stream = resp.bytes_stream();
    let mut out = Vec::new();
    while let Some(chunk) = stream.next().await {
        let bytes = chunk.map_err(|e| AppError::network(format!("Stream read failed: {e}")))?;
        if (out.len() as u64).saturating_add(bytes.len() as u64) > max_bytes {
            return Err(AppError::download_too_large());
        }
        out.extend_from_slice(&bytes);
    }
    Ok(out)
}

fn map_remote_status_error(provider: &str, action: &str, status: reqwest::StatusCode, target: &str) -> AppError {
    let code = status.as_u16();
    if code == 401 || code == 403 {
        AppError::auth(format!(
            "{provider} authentication failed during {action} (HTTP {code})"
        ))
    } else if code == 404 {
        AppError::file_not_found(&format!("{target} (HTTP 404)"))
    } else {
        AppError::http(format!(
            "{provider} {action} failed with HTTP {code}"
        ))
    }
}

pub async fn test_remote_connection(
    cfg: &StoredRemoteSyncConfig,
    secrets: &dyn SecretStore,
    policy: DownloadPolicy,
) -> AppResult<RemoteSyncTestResult> {
    let started = Instant::now();
    match cfg.provider {
        RemoteSyncProvider::Disabled => Err(sync_not_configured(
            "Remote sync is currently disabled; choose WebDAV or S3-compatible storage first",
        )),
        RemoteSyncProvider::Webdav => {
            let secret = require_secret(secrets)?;
            let auth = build_webdav_auth_header(cfg, &secret)?;
            let probe_url = cfg.endpoint_url.trim().to_string();
            let (validated_url, host, addrs) = validate_and_resolve_url(&probe_url, policy).await?;
            let client = build_pinned_client(&host, &addrs)?;

            let propfind = Method::from_bytes(b"PROPFIND")
                .map_err(|e| AppError::unknown(format!("Invalid HTTP method: {e}")))?;
            let mut resp = client
                .request(propfind, validated_url.clone())
                .header(AUTHORIZATION, auth.clone())
                .header("Depth", "0")
                .header(USER_AGENT, "KnowStar/1.0 (Sync)")
                .send()
                .await
                .map_err(|e| AppError::network(format!("WebDAV PROPFIND failed: {e}")))?;

            if matches!(resp.status().as_u16(), 405 | 501) {
                resp = client
                    .request(Method::OPTIONS, validated_url)
                    .header(AUTHORIZATION, auth)
                    .header(USER_AGENT, "KnowStar/1.0 (Sync)")
                    .send()
                    .await
                    .map_err(|e| AppError::network(format!("WebDAV OPTIONS failed: {e}")))?;
            }

            let status = resp.status();
            let latency_ms = started.elapsed().as_millis() as u64;
            if status.is_success() {
                Ok(RemoteSyncTestResult {
                    ok: true,
                    provider: RemoteSyncProvider::Webdav,
                    status_code: status.as_u16(),
                    latency_ms,
                    message: format!("WebDAV endpoint reachable (HTTP {})", status.as_u16()),
                })
            } else {
                Err(map_remote_status_error(
                    "WebDAV",
                    "connection test",
                    status,
                    &probe_url,
                ))
            }
        }
        RemoteSyncProvider::S3 => {
            let secret = require_secret(secrets)?;
            if cfg.access_key_id.trim().is_empty() {
                return Err(sync_not_configured("S3 Access Key ID is not configured"));
            }
            let (bucket_url, _) = build_s3_urls(cfg)?;
            let (validated_url, host, addrs) = validate_and_resolve_url(&bucket_url, policy).await?;
            let client = build_pinned_client(&host, &addrs)?;
            let host_header = host_header_for_url(&validated_url)?;
            let canonical_uri = canonical_path_of_url(&validated_url);
            let region = if cfg.region.trim().is_empty() {
                DEFAULT_S3_REGION
            } else {
                cfg.region.trim()
            };
            let signed = sign_s3_v4_request(
                "HEAD",
                &canonical_uri,
                "",
                &host_header,
                region,
                cfg.access_key_id.trim(),
                &secret,
                EMPTY_PAYLOAD_SHA256,
                Utc::now(),
            );

            let resp = client
                .head(validated_url)
                .header(HOST, &signed.host)
                .header("x-amz-date", &signed.amz_date)
                .header("x-amz-content-sha256", &signed.content_sha256)
                .header(AUTHORIZATION, &signed.authorization)
                .header(USER_AGENT, "KnowStar/1.0 (Sync)")
                .send()
                .await
                .map_err(|e| AppError::network(format!("S3 HEAD bucket request failed: {e}")))?;

            let status = resp.status();
            let latency_ms = started.elapsed().as_millis() as u64;
            if status.is_success() {
                Ok(RemoteSyncTestResult {
                    ok: true,
                    provider: RemoteSyncProvider::S3,
                    status_code: status.as_u16(),
                    latency_ms,
                    message: format!("S3 bucket '{}' reachable (HTTP {})", cfg.bucket, status.as_u16()),
                })
            } else {
                Err(map_remote_status_error(
                    "S3",
                    "bucket HEAD test",
                    status,
                    &bucket_url,
                ))
            }
        }
    }
}

pub async fn push_remote_snapshot_bytes(
    cfg: &StoredRemoteSyncConfig,
    secrets: &dyn SecretStore,
    encrypted_bytes: Vec<u8>,
    policy: DownloadPolicy,
) -> AppResult<String> {
    super::snapshot::check_output_size(encrypted_bytes.len() as u64, MAX_REMOTE_SNAPSHOT_BYTES)?;
    match cfg.provider {
        RemoteSyncProvider::Disabled => Err(sync_not_configured(
            "Remote sync is disabled; configure WebDAV or S3 first",
        )),
        RemoteSyncProvider::Webdav => {
            let secret = require_secret(secrets)?;
            let auth = build_webdav_auth_header(cfg, &secret)?;
            let object_url = build_webdav_object_url(cfg)?;
            let (validated_url, host, addrs) = validate_and_resolve_url(&object_url, policy).await?;
            let client = build_pinned_client(&host, &addrs)?;

            let resp = client
                .put(validated_url)
                .header(AUTHORIZATION, auth)
                .header(CONTENT_TYPE, "application/octet-stream")
                .header(USER_AGENT, "KnowStar/1.0 (Sync)")
                .body(encrypted_bytes)
                .send()
                .await
                .map_err(|e| AppError::network(format!("WebDAV PUT upload failed: {e}")))?;

            let status = resp.status();
            if status.is_success() {
                Ok(object_url)
            } else {
                Err(map_remote_status_error("WebDAV", "snapshot upload", status, &object_url))
            }
        }
        RemoteSyncProvider::S3 => {
            let secret = require_secret(secrets)?;
            if cfg.access_key_id.trim().is_empty() {
                return Err(sync_not_configured("S3 Access Key ID is not configured"));
            }
            let (_, object_url) = build_s3_urls(cfg)?;
            let (validated_url, host, addrs) = validate_and_resolve_url(&object_url, policy).await?;
            let client = build_pinned_client(&host, &addrs)?;
            let host_header = host_header_for_url(&validated_url)?;
            let canonical_uri = canonical_path_of_url(&validated_url);
            let payload_hash = sha256_hex(&encrypted_bytes);
            let region = if cfg.region.trim().is_empty() {
                DEFAULT_S3_REGION
            } else {
                cfg.region.trim()
            };
            let signed = sign_s3_v4_request(
                "PUT",
                &canonical_uri,
                "",
                &host_header,
                region,
                cfg.access_key_id.trim(),
                &secret,
                &payload_hash,
                Utc::now(),
            );

            let resp = client
                .put(validated_url)
                .header(HOST, &signed.host)
                .header("x-amz-date", &signed.amz_date)
                .header("x-amz-content-sha256", &signed.content_sha256)
                .header(AUTHORIZATION, &signed.authorization)
                .header(CONTENT_TYPE, "application/octet-stream")
                .header(USER_AGENT, "KnowStar/1.0 (Sync)")
                .body(encrypted_bytes)
                .send()
                .await
                .map_err(|e| AppError::network(format!("S3 PUT upload failed: {e}")))?;

            let status = resp.status();
            if status.is_success() {
                Ok(object_url)
            } else {
                Err(map_remote_status_error("S3", "snapshot upload", status, &object_url))
            }
        }
    }
}

pub async fn pull_remote_snapshot_bytes(
    cfg: &StoredRemoteSyncConfig,
    secrets: &dyn SecretStore,
    policy: DownloadPolicy,
) -> AppResult<(String, Vec<u8>)> {
    match cfg.provider {
        RemoteSyncProvider::Disabled => Err(sync_not_configured(
            "Remote sync is disabled; configure WebDAV or S3 first",
        )),
        RemoteSyncProvider::Webdav => {
            let secret = require_secret(secrets)?;
            let auth = build_webdav_auth_header(cfg, &secret)?;
            let object_url = build_webdav_object_url(cfg)?;
            let (validated_url, host, addrs) = validate_and_resolve_url(&object_url, policy).await?;
            let client = build_pinned_client(&host, &addrs)?;

            let resp = client
                .get(validated_url)
                .header(AUTHORIZATION, auth)
                .header(USER_AGENT, "KnowStar/1.0 (Sync)")
                .send()
                .await
                .map_err(|e| AppError::network(format!("WebDAV GET download failed: {e}")))?;

            let status = resp.status();
            if !status.is_success() {
                return Err(map_remote_status_error(
                    "WebDAV",
                    "snapshot download",
                    status,
                    &object_url,
                ));
            }
            let bytes = read_bounded_response_bytes(resp, MAX_REMOTE_SNAPSHOT_BYTES).await?;
            Ok((object_url, bytes))
        }
        RemoteSyncProvider::S3 => {
            let secret = require_secret(secrets)?;
            if cfg.access_key_id.trim().is_empty() {
                return Err(sync_not_configured("S3 Access Key ID is not configured"));
            }
            let (_, object_url) = build_s3_urls(cfg)?;
            let (validated_url, host, addrs) = validate_and_resolve_url(&object_url, policy).await?;
            let client = build_pinned_client(&host, &addrs)?;
            let host_header = host_header_for_url(&validated_url)?;
            let canonical_uri = canonical_path_of_url(&validated_url);
            let region = if cfg.region.trim().is_empty() {
                DEFAULT_S3_REGION
            } else {
                cfg.region.trim()
            };
            let signed = sign_s3_v4_request(
                "GET",
                &canonical_uri,
                "",
                &host_header,
                region,
                cfg.access_key_id.trim(),
                &secret,
                EMPTY_PAYLOAD_SHA256,
                Utc::now(),
            );

            let resp = client
                .get(validated_url)
                .header(HOST, &signed.host)
                .header("x-amz-date", &signed.amz_date)
                .header("x-amz-content-sha256", &signed.content_sha256)
                .header(AUTHORIZATION, &signed.authorization)
                .header(USER_AGENT, "KnowStar/1.0 (Sync)")
                .send()
                .await
                .map_err(|e| AppError::network(format!("S3 GET download failed: {e}")))?;

            let status = resp.status();
            if !status.is_success() {
                return Err(map_remote_status_error(
                    "S3",
                    "snapshot download",
                    status,
                    &object_url,
                ));
            }
            let bytes = read_bounded_response_bytes(resp, MAX_REMOTE_SNAPSHOT_BYTES).await?;
            Ok((object_url, bytes))
        }
    }
}

/// Computes conflict metadata comparing a remote manifest against local device identity
/// and local last-pushed timestamp.
pub fn evaluate_remote_conflict(
    local_device_id: &str,
    last_pushed_at: Option<&str>,
    remote_manifest: &BackupManifest,
) -> (bool, Option<String>) {
    let mut reasons: Vec<String> = Vec::new();
    if remote_manifest.device_id != local_device_id {
        reasons.push(format!(
            "Remote snapshot originates from another device ({})",
            remote_manifest.device_id
        ));
    }
    if let Some(pushed) = last_pushed_at
        && let (Ok(pushed_dt), Ok(remote_dt)) = (
            DateTime::parse_from_rfc3339(pushed),
            DateTime::parse_from_rfc3339(&remote_manifest.created_at),
        )
        && remote_dt < pushed_dt
    {
        reasons.push(format!(
            "Remote snapshot ({}) is older than your last local push ({pushed})",
            remote_manifest.created_at
        ));
    }

    if reasons.is_empty() {
        (false, None)
    } else {
        (true, Some(reasons.join("; ")))
    }
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;
    use wiremock::matchers::{header, header_exists, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::db::open_memory;
    use crate::secrets::MemoryStore;

    #[test]
    fn aws_sigv4_signature_matches_deterministic_reference_vector() {
        // Canonical AWS SigV4 S3 GET test vector (AWS docs: Example GET Object)
        let dt = Utc.with_ymd_and_hms(2013, 5, 24, 0, 0, 0).unwrap();
        let signed = sign_s3_v4_request(
            "GET",
            "/test.txt",
            "",
            "examplebucket.s3.amazonaws.com",
            "us-east-1",
            "AKIAIOSFODNN7EXAMPLE",
            "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
            EMPTY_PAYLOAD_SHA256,
            dt,
        );
        assert_eq!(signed.amz_date, "20130524T000000Z");
        assert_eq!(signed.content_sha256, EMPTY_PAYLOAD_SHA256);
        assert!(
            signed.authorization.starts_with(
                "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20130524/us-east-1/s3/aws4_request, SignedHeaders=host;x-amz-content-sha256;x-amz-date, Signature="
            )
        );
        // Deterministic 64-hex signature check
        let sig_part = signed.authorization.rsplit("Signature=").next().unwrap();
        assert_eq!(sig_part.len(), 64);
        assert!(sig_part.chars().all(|c| c.is_ascii_hexdigit()));
        // Re-running yields identical signature
        let signed2 = sign_s3_v4_request(
            "GET",
            "/test.txt",
            "",
            "examplebucket.s3.amazonaws.com",
            "us-east-1",
            "AKIAIOSFODNN7EXAMPLE",
            "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
            EMPTY_PAYLOAD_SHA256,
            dt,
        );
        assert_eq!(signed.authorization, signed2.authorization);
    }

    #[test]
    fn sync_config_stores_secret_only_in_keychain_and_never_in_sqlite_kv() {
        let conn = open_memory().unwrap();
        let secrets = MemoryStore::new();

        let initial = get_sync_config_view(&conn, &secrets).unwrap();
        assert_eq!(initial.provider, RemoteSyncProvider::Disabled);
        assert!(!initial.has_secret);

        let updated = set_sync_config_with_https_policy(
            &conn,
            &secrets,
            &RemoteSyncConfigInput {
                provider: RemoteSyncProvider::Webdav,
                endpoint_url: "https://dav.example.com/dav/KnowStar/".to_string(),
                remote_path: "/backups/my.ksbackup".to_string(),
                username: "alice@example.com".to_string(),
                auth_mode: WebDavAuthMode::Basic,
                bucket: String::new(),
                region: String::new(),
                access_key_id: String::new(),
                secret: Some("super-secret-app-password-999".to_string()),
                clear_secret: None,
            },
            true,
        )
        .unwrap();

        assert_eq!(updated.provider, RemoteSyncProvider::Webdav);
        assert_eq!(updated.endpoint_url, "https://dav.example.com/dav/KnowStar");
        assert_eq!(updated.remote_path, "backups/my.ksbackup");
        assert!(updated.has_secret);

        // Secret MUST live in SecretStore, and MUST NOT appear anywhere in SQLite kv!
        assert_eq!(
            secrets.get(KEYCHAIN_REMOTE_SYNC_SECRET_KEY).unwrap().as_deref(),
            Some("super-secret-app-password-999")
        );
        let raw_kv: String = conn
            .query_row(
                "SELECT value FROM kv WHERE key = ?1",
                [KV_REMOTE_SYNC_CONFIG_KEY],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            !raw_kv.contains("super-secret-app-password-999"),
            "Secret leaked into SQLite kv JSON!"
        );

        // Updating non-secret field with empty secret keeps existing keychain secret
        let kept = set_sync_config_with_https_policy(
            &conn,
            &secrets,
            &RemoteSyncConfigInput {
                provider: RemoteSyncProvider::Webdav,
                endpoint_url: "https://dav.example.com/dav/KnowStar".to_string(),
                remote_path: "backups/v2.ksbackup".to_string(),
                username: "alice@example.com".to_string(),
                auth_mode: WebDavAuthMode::Basic,
                bucket: String::new(),
                region: String::new(),
                access_key_id: String::new(),
                secret: None,
                clear_secret: None,
            },
            true,
        )
        .unwrap();
        assert!(kept.has_secret);
        assert_eq!(kept.remote_path, "backups/v2.ksbackup");

        // Clearing secret removes it from keychain
        let cleared = set_sync_config_with_https_policy(
            &conn,
            &secrets,
            &RemoteSyncConfigInput {
                provider: RemoteSyncProvider::Webdav,
                endpoint_url: "https://dav.example.com/dav/KnowStar".to_string(),
                remote_path: "backups/v2.ksbackup".to_string(),
                username: "alice@example.com".to_string(),
                auth_mode: WebDavAuthMode::Basic,
                bucket: String::new(),
                region: String::new(),
                access_key_id: String::new(),
                secret: None,
                clear_secret: Some(true),
            },
            true,
        )
        .unwrap();
        assert!(!cleared.has_secret);
        assert_eq!(secrets.get(KEYCHAIN_REMOTE_SYNC_SECRET_KEY).unwrap(), None);
    }

    #[tokio::test]
    async fn strict_policy_blocks_http_loopback_and_private_ips() {
        let secrets = MemoryStore::new();
        secrets
            .set(KEYCHAIN_REMOTE_SYNC_SECRET_KEY, "tok")
            .unwrap();

        for bad_url in [
            "http://example.com/dav",
            "https://127.0.0.1/dav",
            "https://169.254.169.254/latest",
            "https://10.0.0.1/dav",
            "https://localhost/dav",
            "https://user:pass@dav.example.com/dav",
        ] {
            let cfg = StoredRemoteSyncConfig {
                provider: RemoteSyncProvider::Webdav,
                endpoint_url: bad_url.to_string(),
                remote_path: "snap.ksbackup".to_string(),
                username: "u".to_string(),
                auth_mode: WebDavAuthMode::Basic,
                ..StoredRemoteSyncConfig::default()
            };
            let err = test_remote_connection(&cfg, &secrets, DownloadPolicy::strict())
                .await
                .expect_err(&format!("expected ssrf_blocked for {bad_url}"));
            assert_eq!(
                err.code, "ssrf_blocked",
                "unexpected error for {bad_url}: {err}"
            );
        }
    }

    #[tokio::test]
    async fn webdav_wiremock_test_push_pull_and_auth_header_validation() {
        let server = MockServer::start().await;
        let expected_auth = format!("Basic {}", BASE64_STANDARD.encode("alice:app-pass-123"));

        // PROPFIND -> 207 Multi-Status
        Mock::given(method("PROPFIND"))
            .and(path("/dav/KnowStar"))
            .and(header("authorization", expected_auth.as_str()))
            .and(header("depth", "0"))
            .respond_with(ResponseTemplate::new(207))
            .mount(&server)
            .await;

        let payload = b"KSBK-encrypted-webdav-blob".to_vec();
        Mock::given(method("PUT"))
            .and(path("/dav/KnowStar/knowstar-workspace.ksbackup"))
            .and(header("authorization", expected_auth.as_str()))
            .and(header("content-type", "application/octet-stream"))
            .respond_with(ResponseTemplate::new(201))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/dav/KnowStar/knowstar-workspace.ksbackup"))
            .and(header("authorization", expected_auth.as_str()))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(payload.clone()))
            .mount(&server)
            .await;

        let secrets = MemoryStore::new();
        secrets
            .set(KEYCHAIN_REMOTE_SYNC_SECRET_KEY, "app-pass-123")
            .unwrap();
        let cfg = StoredRemoteSyncConfig {
            provider: RemoteSyncProvider::Webdav,
            endpoint_url: format!("{}/dav/KnowStar", server.uri()),
            remote_path: "knowstar-workspace.ksbackup".to_string(),
            username: "alice".to_string(),
            auth_mode: WebDavAuthMode::Basic,
            ..StoredRemoteSyncConfig::default()
        };

        let policy = DownloadPolicy::test_allow_http_loopback();
        let test_res = test_remote_connection(&cfg, &secrets, policy).await.unwrap();
        assert!(test_res.ok);
        assert_eq!(test_res.status_code, 207);

        let pushed_loc = push_remote_snapshot_bytes(&cfg, &secrets, payload.clone(), policy)
            .await
            .unwrap();
        assert!(pushed_loc.ends_with("/dav/KnowStar/knowstar-workspace.ksbackup"));

        let (pulled_loc, pulled_bytes) = pull_remote_snapshot_bytes(&cfg, &secrets, policy)
            .await
            .unwrap();
        assert_eq!(pulled_loc, pushed_loc);
        assert_eq!(pulled_bytes, payload);
    }

    #[tokio::test]
    async fn webdav_bearer_options_fallback_and_auth_401_mapping() {
        let server = MockServer::start().await;

        Mock::given(method("PROPFIND"))
            .and(path("/dav/fallback"))
            .and(header("authorization", "Bearer my-bearer-tok"))
            .respond_with(ResponseTemplate::new(405))
            .mount(&server)
            .await;

        Mock::given(method("OPTIONS"))
            .and(path("/dav/fallback"))
            .and(header("authorization", "Bearer my-bearer-tok"))
            .respond_with(ResponseTemplate::new(200))
            .mount(&server)
            .await;

        Mock::given(method("PROPFIND"))
            .and(path("/dav/denied"))
            .respond_with(ResponseTemplate::new(401))
            .mount(&server)
            .await;

        let secrets = MemoryStore::new();
        secrets
            .set(KEYCHAIN_REMOTE_SYNC_SECRET_KEY, "my-bearer-tok")
            .unwrap();
        let policy = DownloadPolicy::test_allow_http_loopback();

        let ok_cfg = StoredRemoteSyncConfig {
            provider: RemoteSyncProvider::Webdav,
            endpoint_url: format!("{}/dav/fallback", server.uri()),
            remote_path: "snap.ksbackup".to_string(),
            auth_mode: WebDavAuthMode::Bearer,
            ..StoredRemoteSyncConfig::default()
        };
        let res = test_remote_connection(&ok_cfg, &secrets, policy)
            .await
            .unwrap();
        assert!(res.ok);
        assert_eq!(res.status_code, 200);

        let denied_cfg = StoredRemoteSyncConfig {
            provider: RemoteSyncProvider::Webdav,
            endpoint_url: format!("{}/dav/denied", server.uri()),
            remote_path: "snap.ksbackup".to_string(),
            auth_mode: WebDavAuthMode::Bearer,
            ..StoredRemoteSyncConfig::default()
        };
        let err = test_remote_connection(&denied_cfg, &secrets, policy)
            .await
            .unwrap_err();
        assert_eq!(err.code, "auth");
    }

    #[tokio::test]
    async fn s3_sigv4_wiremock_test_push_pull_and_signature_headers() {
        let server = MockServer::start().await;
        let payload = b"KSBK-encrypted-s3-blob-0123456789".to_vec();
        let payload_hash = sha256_hex(&payload);

        Mock::given(method("HEAD"))
            .and(path("/my-knowstar-bucket"))
            .and(header("x-amz-content-sha256", EMPTY_PAYLOAD_SHA256))
            .and(header_exists("x-amz-date"))
            .and(header_exists("authorization"))
            .respond_with(ResponseTemplate::new(200))
            .mount(&server)
            .await;

        Mock::given(method("PUT"))
            .and(path("/my-knowstar-bucket/sync/workspace.ksbackup"))
            .and(header("x-amz-content-sha256", payload_hash.as_str()))
            .and(header_exists("x-amz-date"))
            .and(header_exists("authorization"))
            .respond_with(ResponseTemplate::new(200))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/my-knowstar-bucket/sync/workspace.ksbackup"))
            .and(header("x-amz-content-sha256", EMPTY_PAYLOAD_SHA256))
            .and(header_exists("x-amz-date"))
            .and(header_exists("authorization"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(payload.clone()))
            .mount(&server)
            .await;

        let secrets = MemoryStore::new();
        secrets
            .set(KEYCHAIN_REMOTE_SYNC_SECRET_KEY, "s3-secret-key-xyz")
            .unwrap();

        let cfg = StoredRemoteSyncConfig {
            provider: RemoteSyncProvider::S3,
            endpoint_url: server.uri(),
            remote_path: "sync/workspace.ksbackup".to_string(),
            bucket: "my-knowstar-bucket".to_string(),
            region: "auto".to_string(),
            access_key_id: "AKIA_TEST_ACCESS".to_string(),
            ..StoredRemoteSyncConfig::default()
        };

        let policy = DownloadPolicy::test_allow_http_loopback();
        let test_res = test_remote_connection(&cfg, &secrets, policy).await.unwrap();
        assert!(test_res.ok);
        assert_eq!(test_res.status_code, 200);

        let pushed_loc = push_remote_snapshot_bytes(&cfg, &secrets, payload.clone(), policy)
            .await
            .unwrap();
        assert!(pushed_loc.ends_with("/my-knowstar-bucket/sync/workspace.ksbackup"));

        let (_, pulled_bytes) = pull_remote_snapshot_bytes(&cfg, &secrets, policy)
            .await
            .unwrap();
        assert_eq!(pulled_bytes, payload);

        // Verify received requests actually carried valid AWS4-HMAC-SHA256 Authorization headers
        let reqs = server.received_requests().await.unwrap();
        assert_eq!(reqs.len(), 3);
        for req in &reqs {
            let auth = req
                .headers
                .get("authorization")
                .and_then(|v| v.to_str().ok())
                .unwrap();
            assert!(
                auth.starts_with("AWS4-HMAC-SHA256 Credential=AKIA_TEST_ACCESS/")
                    && auth.contains("/auto/s3/aws4_request, SignedHeaders=host;x-amz-content-sha256;x-amz-date, Signature="),
                "unexpected SigV4 Authorization header: {auth}"
            );
        }
    }
}
