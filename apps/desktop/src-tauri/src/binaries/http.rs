use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use reqwest::StatusCode;
use reqwest::header::{CONTENT_RANGE, HeaderValue, RANGE, USER_AGENT};
use sha2::{Digest, Sha256};
use tokio::fs::{self, OpenOptions};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

use crate::error::{AppError, AppResult};

const USER_AGENT_VALUE: &str = "KnowStar-Downloader/0.4.0";
const STREAM_BUF_SIZE: usize = 64 * 1024;
const PROGRESS_THROTTLE: Duration = Duration::from_millis(80);
const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const DEFAULT_CHUNK_IDLE_TIMEOUT: Duration = Duration::from_secs(90);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpDownloadProgress {
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub percent: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpDownloadOutcome {
    pub bytes_written: u64,
    pub sha256: String,
    pub source_url: String,
}

#[derive(Debug, Clone)]
pub struct HttpDownloadSpec<'a> {
    pub label: &'a str,
    pub urls: &'a [String],
    pub dest_path: &'a Path,
    pub expected_sha256: Option<&'a str>,
    pub total_size_hint: Option<u64>,
    pub min_bytes: u64,
    pub max_retries_per_url: usize,
    pub retry_base_delay: Duration,
    pub cleanup_part_on_cancel: bool,
}

impl<'a> HttpDownloadSpec<'a> {
    pub fn new(label: &'a str, urls: &'a [String], dest_path: &'a Path) -> Self {
        Self {
            label,
            urls,
            dest_path,
            expected_sha256: None,
            total_size_hint: None,
            min_bytes: 1,
            max_retries_per_url: 2,
            retry_base_delay: Duration::from_millis(400),
            cleanup_part_on_cancel: false,
        }
    }
}

pub fn partial_download_path(dest: &Path) -> PathBuf {
    let file_name = dest
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "download.bin".to_string());
    let part_name = format!(".{file_name}.part");
    match dest.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(part_name),
        _ => PathBuf::from(part_name),
    }
}

pub fn build_github_urls(canonical_url: &str) -> Vec<String> {
    let mirror = std::env::var("KS_GITHUB_MIRROR_PREFIX").ok();
    build_github_urls_with_mirror(canonical_url, mirror.as_deref())
}

pub fn build_github_urls_with_mirror(
    canonical_url: &str,
    mirror_prefix: Option<&str>,
) -> Vec<String> {
    let canonical = canonical_url.trim();
    if let Some(raw_prefix) = mirror_prefix {
        let prefix = raw_prefix.trim().trim_end_matches('/');
        if !prefix.is_empty() {
            let mirrored = format!("{prefix}/{canonical}");
            if mirrored != canonical {
                return vec![mirrored, canonical.to_string()];
            }
        }
    }
    vec![canonical.to_string()]
}

pub fn resolve_hf_endpoints() -> Vec<String> {
    let ks_hf = std::env::var("KS_HF_ENDPOINTS").ok();
    let hf_ep = std::env::var("HF_ENDPOINT").ok();
    resolve_hf_endpoints_from_vars(ks_hf.as_deref(), hf_ep.as_deref())
}

pub fn resolve_hf_endpoints_from_vars(
    ks_hf_endpoints: Option<&str>,
    hf_endpoint: Option<&str>,
) -> Vec<String> {
    fn push_unique(out: &mut Vec<String>, raw: &str) {
        let cleaned = raw.trim().trim_end_matches('/');
        if !cleaned.is_empty() && !out.iter().any(|existing| existing == cleaned) {
            out.push(cleaned.to_string());
        }
    }

    let mut out = Vec::new();
    if let Some(list) = ks_hf_endpoints {
        for part in list.split(',') {
            push_unique(&mut out, part);
        }
        if !out.is_empty() {
            return out;
        }
    }

    if let Some(single) = hf_endpoint {
        push_unique(&mut out, single);
    }
    push_unique(&mut out, "https://huggingface.co");
    push_unique(&mut out, "https://hf-mirror.com");
    out
}

pub fn encode_hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn compute_percent(downloaded: u64, total: Option<u64>) -> u8 {
    match total {
        Some(t) if t > 0 => ((downloaded.saturating_mul(100)) / t).min(100) as u8,
        _ => 0,
    }
}

fn is_loopback_url(url: &str) -> bool {
    let after_scheme = url
        .strip_prefix("http://")
        .or_else(|| url.strip_prefix("https://"))
        .unwrap_or("");
    let authority = after_scheme.split('/').next().unwrap_or("");
    let host = if authority.starts_with('[') {
        authority
            .split(']')
            .next()
            .map(|h| format!("{h}]"))
            .unwrap_or_default()
    } else {
        authority.split(':').next().unwrap_or("").to_string()
    };
    matches!(
        host.to_ascii_lowercase().as_str(),
        "127.0.0.1" | "localhost" | "[::1]"
    )
}

fn build_client_for_url(url: &str) -> AppResult<reqwest::Client> {
    let mut builder = crate::http_client_builder().connect_timeout(DEFAULT_CONNECT_TIMEOUT);
    if is_loopback_url(url) {
        builder = builder.no_proxy();
    }
    builder
        .build()
        .map_err(|e| AppError::network(format!("Failed to initialize HTTP client: {e}")))
}

/// Parses `Content-Range: bytes <start>-<end>/<total|*>`.
fn parse_content_range(raw: &str) -> Option<(u64, u64, Option<u64>)> {
    let trimmed = raw.trim();
    let rest = trimmed
        .strip_prefix("bytes ")
        .or_else(|| trimmed.strip_prefix("BYTES "))?;
    let (range_part, total_part) = rest.split_once('/')?;
    let total = if total_part.trim() == "*" {
        None
    } else {
        Some(total_part.trim().parse::<u64>().ok()?)
    };
    if range_part.trim() == "*" {
        return Some((0, 0, total));
    }
    let (start_s, end_s) = range_part.split_once('-')?;
    let start = start_s.trim().parse::<u64>().ok()?;
    let end = end_s.trim().parse::<u64>().ok()?;
    if start > end {
        return None;
    }
    Some((start, end, total))
}

async fn hash_existing_file_with_cancel(
    path: &Path,
    cancel: &CancellationToken,
) -> AppResult<(Sha256, u64)> {
    let mut file = fs::File::open(path)
        .await
        .map_err(|e| AppError::unknown(format!("Failed to read partial file {}: {e}", path.display())))?;
    let mut hasher = Sha256::new();
    let mut total = 0u64;
    let mut buf = vec![0u8; STREAM_BUF_SIZE];
    loop {
        if cancel.is_cancelled() {
            return Err(AppError::cancelled("Download cancelled"));
        }
        let n = file
            .read(&mut buf)
            .await
            .map_err(|e| AppError::unknown(format!("Failed reading partial file {}: {e}", path.display())))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total += n as u64;
    }
    Ok((hasher, total))
}

async fn atomic_replace_file(src: &Path, dst: &Path) -> AppResult<()> {
    if let Some(parent) = dst.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).await.map_err(|e| {
            AppError::unknown(format!(
                "Failed to create destination directory {}: {e}",
                parent.display()
            ))
        })?;
    }
    match fs::rename(src, dst).await {
        Ok(()) => Ok(()),
        Err(first_err) => {
            if fs::try_exists(dst).await.unwrap_or(false) {
                let _ = fs::remove_file(dst).await;
                fs::rename(src, dst).await.map_err(|e| {
                    AppError::unknown(format!(
                        "Failed to atomically move {} -> {}: {e}",
                        src.display(),
                        dst.display()
                    ))
                })
            } else {
                Err(AppError::unknown(format!(
                    "Failed to atomically move {} -> {}: {first_err}",
                    src.display(),
                    dst.display()
                )))
            }
        }
    }
}

#[derive(Debug)]
enum AttemptError {
    Cancelled,
    Retryable(AppError),
    NextMirror(AppError),
}

async fn sleep_or_cancel(delay: Duration, cancel: &CancellationToken) -> Result<(), AttemptError> {
    tokio::select! {
        _ = cancel.cancelled() => Err(AttemptError::Cancelled),
        _ = tokio::time::sleep(delay) => Ok(()),
    }
}

/// Downloads a file using streaming I/O, HTTP `Range` `.part` resume, exponential retry on
/// transient errors, multi-URL mirror fallback, cancellation support, and full-file SHA-256 verification.
pub async fn download_file(
    spec: &HttpDownloadSpec<'_>,
    cancel: &CancellationToken,
    on_progress: impl Fn(HttpDownloadProgress) + Send + Sync,
) -> AppResult<HttpDownloadOutcome> {
    if spec.urls.is_empty() {
        return Err(AppError::invalid_input(format!(
            "No download URLs configured for {}",
            spec.label
        )));
    }
    if cancel.is_cancelled() {
        return Err(AppError::cancelled("Download cancelled"));
    }

    if let Some(parent) = spec.dest_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).await.map_err(|e| {
            AppError::unknown(format!(
                "Failed to create download directory {}: {e}",
                parent.display()
            ))
        })?;
    }

    let part_path = partial_download_path(spec.dest_path);
    let mut last_error: Option<AppError> = None;

    for url in spec.urls {
        let client = match build_client_for_url(url) {
            Ok(c) => c,
            Err(e) => {
                last_error = Some(e);
                continue;
            }
        };

        let mut attempt = 0usize;
        let max_attempts = spec.max_retries_per_url.saturating_add(1);

        while attempt < max_attempts {
            attempt += 1;

            match attempt_single_download(
                &client,
                url,
                spec,
                &part_path,
                cancel,
                &on_progress,
            )
            .await
            {
                Ok(outcome) => return Ok(outcome),
                Err(AttemptError::Cancelled) => {
                    if spec.cleanup_part_on_cancel {
                        let _ = fs::remove_file(&part_path).await;
                    }
                    return Err(AppError::cancelled("Download cancelled"));
                }
                Err(AttemptError::NextMirror(err)) => {
                    last_error = Some(err);
                    break;
                }
                Err(AttemptError::Retryable(err)) => {
                    last_error = Some(err);
                    if attempt < max_attempts {
                        let factor = 1u32.checked_shl((attempt - 1) as u32).unwrap_or(8);
                        let delay = spec.retry_base_delay.saturating_mul(factor);
                        if sleep_or_cancel(delay, cancel).await.is_err() {
                            if spec.cleanup_part_on_cancel {
                                let _ = fs::remove_file(&part_path).await;
                            }
                            return Err(AppError::cancelled("Download cancelled"));
                        }
                    }
                }
            }
        }
    }

    Err(last_error.unwrap_or_else(|| {
        AppError::network(format!("Failed to download {}", spec.label))
    }))
}

async fn attempt_single_download(
    client: &reqwest::Client,
    url: &str,
    spec: &HttpDownloadSpec<'_>,
    part_path: &Path,
    cancel: &CancellationToken,
    on_progress: &(impl Fn(HttpDownloadProgress) + Send + Sync),
) -> Result<HttpDownloadOutcome, AttemptError> {
    if cancel.is_cancelled() {
        return Err(AttemptError::Cancelled);
    }

    let existing_len = fs::metadata(part_path)
        .await
        .ok()
        .map(|m| m.len())
        .unwrap_or(0);

    let mut req = client
        .get(url)
        .header(USER_AGENT, HeaderValue::from_static(USER_AGENT_VALUE));

    if existing_len > 0 {
        let range_val = format!("bytes={existing_len}-");
        if let Ok(hv) = HeaderValue::from_str(&range_val) {
            req = req.header(RANGE, hv);
        }
    }

    let mut resp = tokio::select! {
        _ = cancel.cancelled() => return Err(AttemptError::Cancelled),
        res = req.send() => res.map_err(|e| {
            AttemptError::Retryable(AppError::network(format!(
                "Network request failed for {} ({url}): {e}",
                spec.label
            )))
        })?,
    };

    let status = resp.status();

    if status == StatusCode::RANGE_NOT_SATISFIABLE && existing_len > 0 {
        // Check if existing `.part` is already complete and matches expected SHA-256.
        let (hasher, hashed_len) = hash_existing_file_with_cancel(part_path, cancel)
            .await
            .map_err(|e| {
                if e.code == "cancelled" {
                    AttemptError::Cancelled
                } else {
                    AttemptError::Retryable(e)
                }
            })?;
        let digest = encode_hex_lower(&hasher.finalize());
        let range_total = resp
            .headers()
            .get(CONTENT_RANGE)
            .and_then(|h| h.to_str().ok())
            .and_then(parse_content_range)
            .and_then(|(_, _, tot)| tot);

        let complete_and_valid = if let Some(exp) = spec.expected_sha256 {
            hashed_len >= spec.min_bytes && digest.eq_ignore_ascii_case(exp.trim())
        } else {
            hashed_len >= spec.min_bytes && range_total == Some(hashed_len)
        };

        if complete_and_valid {
            atomic_replace_file(part_path, spec.dest_path)
                .await
                .map_err(AttemptError::Retryable)?;
            on_progress(HttpDownloadProgress {
                downloaded_bytes: hashed_len,
                total_bytes: Some(hashed_len),
                percent: 100,
            });
            return Ok(HttpDownloadOutcome {
                bytes_written: hashed_len,
                sha256: digest,
                source_url: url.to_string(),
            });
        }

        // Corrupt or oversized `.part`: delete and retry cleanly from byte 0.
        let _ = fs::remove_file(part_path).await;
        return Err(AttemptError::Retryable(AppError::http(format!(
            "HTTP 416 Range Not Satisfiable for {}; reset partial download",
            spec.label
        ))));
    }

    if status.is_server_error()
        || status == StatusCode::REQUEST_TIMEOUT
        || status == StatusCode::TOO_MANY_REQUESTS
    {
        return Err(AttemptError::Retryable(AppError::http(format!(
            "HTTP {} while downloading {} from {url}",
            status.as_u16(),
            spec.label
        ))));
    }

    if !(status == StatusCode::OK || (status == StatusCode::PARTIAL_CONTENT && existing_len > 0)) {
        return Err(AttemptError::NextMirror(AppError::http(format!(
            "HTTP {} while downloading {} from {url}",
            status.as_u16(),
            spec.label
        ))));
    }

    let content_range_parsed = resp
        .headers()
        .get(CONTENT_RANGE)
        .and_then(|h| h.to_str().ok())
        .and_then(parse_content_range);

    let resuming = if status == StatusCode::PARTIAL_CONTENT && existing_len > 0 {
        match content_range_parsed {
            Some((start, _, _)) if start != existing_len => {
                // Broken range offset from server: discard partial file and retry from 0.
                let _ = fs::remove_file(part_path).await;
                return Err(AttemptError::Retryable(AppError::http(format!(
                    "Unexpected Content-Range start {start} (expected {existing_len}) for {}",
                    spec.label
                ))));
            }
            _ => true,
        }
    } else {
        false
    };

    let expected_stream_total = if resuming {
        content_range_parsed
            .and_then(|(_, _, tot)| tot)
            .or_else(|| resp.content_length().map(|cl| existing_len.saturating_add(cl)))
    } else {
        resp.content_length()
    };
    let display_total = expected_stream_total.or(spec.total_size_hint);

    let (mut hasher, mut downloaded, mut part_file) = if resuming {
        let (h, hashed_len) = hash_existing_file_with_cancel(part_path, cancel)
            .await
            .map_err(|e| {
                if e.code == "cancelled" {
                    AttemptError::Cancelled
                } else {
                    AttemptError::Retryable(e)
                }
            })?;
        let f = OpenOptions::new()
            .create(true)
            .append(true)
            .open(part_path)
            .await
            .map_err(|e| {
                AttemptError::Retryable(AppError::unknown(format!(
                    "Failed to open partial file {} for resume: {e}",
                    part_path.display()
                )))
            })?;
        (h, hashed_len, f)
    } else {
        let f = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(part_path)
            .await
            .map_err(|e| {
                AttemptError::Retryable(AppError::unknown(format!(
                    "Failed to create partial file {}: {e}",
                    part_path.display()
                )))
            })?;
        (Sha256::new(), 0u64, f)
    };

    on_progress(HttpDownloadProgress {
        downloaded_bytes: downloaded,
        total_bytes: display_total,
        percent: compute_percent(downloaded, display_total),
    });
    let mut last_emit: Option<Instant> = None;

    loop {
        if cancel.is_cancelled() {
            let _ = part_file.flush().await;
            drop(part_file);
            return Err(AttemptError::Cancelled);
        }

        let next_chunk = tokio::select! {
            _ = cancel.cancelled() => {
                let _ = part_file.flush().await;
                drop(part_file);
                return Err(AttemptError::Cancelled);
            }
            timed = tokio::time::timeout(DEFAULT_CHUNK_IDLE_TIMEOUT, resp.chunk()) => {
                match timed {
                    Ok(Ok(opt)) => opt,
                    Ok(Err(e)) => {
                        let _ = part_file.flush().await;
                        drop(part_file);
                        if cancel.is_cancelled() {
                            return Err(AttemptError::Cancelled);
                        }
                        return Err(AttemptError::Retryable(AppError::network(format!(
                            "Stream interrupted for {} ({url}): {e}",
                            spec.label
                        ))));
                    }
                    Err(_) => {
                        let _ = part_file.flush().await;
                        drop(part_file);
                        return Err(AttemptError::Retryable(AppError::network(format!(
                            "Stream timed out while downloading {} ({url})",
                            spec.label
                        ))));
                    }
                }
            }
        };

        let Some(chunk) = next_chunk else {
            break;
        };
        if chunk.is_empty() {
            continue;
        }

        part_file.write_all(&chunk).await.map_err(|e| {
            AttemptError::Retryable(AppError::unknown(format!(
                "Failed writing chunk to {}: {e}",
                part_path.display()
            )))
        })?;
        hasher.update(&chunk);
        downloaded = downloaded.saturating_add(chunk.len() as u64);

        let should_emit = match last_emit {
            None => true,
            Some(prev) => prev.elapsed() >= PROGRESS_THROTTLE || Some(downloaded) == display_total,
        };
        if should_emit {
            on_progress(HttpDownloadProgress {
                downloaded_bytes: downloaded,
                total_bytes: display_total,
                percent: compute_percent(downloaded, display_total),
            });
            last_emit = Some(Instant::now());
        }
    }

    if cancel.is_cancelled() {
        let _ = part_file.flush().await;
        drop(part_file);
        return Err(AttemptError::Cancelled);
    }

    part_file.flush().await.map_err(|e| {
        AttemptError::Retryable(AppError::unknown(format!(
            "Failed flushing {}: {e}",
            part_path.display()
        )))
    })?;
    let _ = part_file.sync_all().await;
    drop(part_file);

    if let Some(exp_len) = expected_stream_total
        && downloaded != exp_len
    {
        if downloaded > exp_len {
            let _ = fs::remove_file(part_path).await;
        }
        return Err(AttemptError::Retryable(AppError::network(format!(
            "Incomplete transfer for {}: received {downloaded} of {exp_len} bytes",
            spec.label
        ))));
    }

    if downloaded < spec.min_bytes {
        let _ = fs::remove_file(part_path).await;
        return Err(AttemptError::NextMirror(AppError::invalid_input(format!(
            "Downloaded payload for {} is too small ({downloaded} bytes < {} minimum)",
            spec.label, spec.min_bytes
        ))));
    }

    let actual_sha256 = encode_hex_lower(&hasher.finalize());
    if let Some(expected_raw) = spec.expected_sha256 {
        let expected = expected_raw.trim().to_ascii_lowercase();
        if actual_sha256 != expected {
            // Mandatory integrity guard: delete corrupt `.part` immediately on SHA-256 mismatch.
            let _ = fs::remove_file(part_path).await;
            return Err(AttemptError::NextMirror(AppError::invalid_input(format!(
                "SHA-256 mismatch for {}: expected {expected}, got {actual_sha256}",
                spec.label
            ))));
        }
    }

    atomic_replace_file(part_path, spec.dest_path)
        .await
        .map_err(AttemptError::Retryable)?;

    on_progress(HttpDownloadProgress {
        downloaded_bytes: downloaded,
        total_bytes: Some(downloaded),
        percent: 100,
    });

    Ok(HttpDownloadOutcome {
        bytes_written: downloaded,
        sha256: actual_sha256,
        source_url: url.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};
    use std::sync::atomic::{AtomicUsize, Ordering};

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;

    fn sha256_hex(data: &[u8]) -> String {
        encode_hex_lower(&Sha256::digest(data))
    }

    async fn read_http_headers(stream: &mut tokio::net::TcpStream) -> String {
        let mut buf = Vec::with_capacity(1024);
        let mut tmp = [0u8; 512];
        loop {
            let n = stream.read(&mut tmp).await.unwrap_or(0);
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&tmp[..n]);
            if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                break;
            }
        }
        String::from_utf8_lossy(&buf).into_owned()
    }

    #[test]
    fn url_helpers_respect_github_mirror_and_hf_endpoints() {
        let canonical = "https://github.com/typst/typst/releases/download/v0.15.1/typst.zip";
        assert_eq!(
            build_github_urls_with_mirror(canonical, None),
            vec![canonical.to_string()]
        );
        assert_eq!(
            build_github_urls_with_mirror(canonical, Some("https://mirror.example.com/")),
            vec![
                format!("https://mirror.example.com/{canonical}"),
                canonical.to_string()
            ]
        );

        assert_eq!(
            resolve_hf_endpoints_from_vars(None, None),
            vec![
                "https://huggingface.co".to_string(),
                "https://hf-mirror.com".to_string()
            ]
        );
        assert_eq!(
            resolve_hf_endpoints_from_vars(
                Some(" http://127.0.0.1:9001/ , http://127.0.0.1:9002 "),
                Some("https://ignored.example.com")
            ),
            vec![
                "http://127.0.0.1:9001".to_string(),
                "http://127.0.0.1:9002".to_string()
            ]
        );
    }

    #[tokio::test]
    async fn sha256_mismatch_rejects_and_deletes_corrupt_part_file() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let _ = read_http_headers(&mut socket).await;
            let body = b"corrupted-binary-payload-bytes";
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            socket.write_all(header.as_bytes()).await.unwrap();
            socket.write_all(body).await.unwrap();
        });

        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("pandoc.zip");
        let part = partial_download_path(&dest);
        let urls = vec![format!("http://{addr}/pandoc.zip")];
        let expected = "0000000000000000000000000000000000000000000000000000000000000000";

        let mut spec = HttpDownloadSpec::new("pandoc.zip", &urls, &dest);
        spec.expected_sha256 = Some(expected);
        spec.max_retries_per_url = 0;

        let cancel = CancellationToken::new();
        let err = download_file(&spec, &cancel, |_| {}).await.unwrap_err();
        server.await.unwrap();

        assert_eq!(err.code, "invalid_input");
        assert!(
            err.message.contains("SHA-256 mismatch"),
            "unexpected error: {err:?}"
        );
        assert!(!dest.exists(), "destination must not exist after SHA-256 mismatch");
        assert!(!part.exists(), "corrupt .part file must be deleted on SHA-256 mismatch");
    }

    #[tokio::test]
    async fn http_206_range_resume_completes_interrupted_download_with_full_sha256() {
        let mut payload = Vec::with_capacity(200_000);
        for i in 0..200_000u32 {
            payload.push(((i.wrapping_mul(31)) & 0xff) as u8);
        }
        let expected_sha = sha256_hex(&payload);
        let payload_arc = Arc::new(payload);
        let split_at = 75_000usize;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let req_count = Arc::new(AtomicUsize::new(0));
        let req_count_srv = Arc::clone(&req_count);
        let saw_range_header = Arc::new(AtomicUsize::new(0));
        let saw_range_srv = Arc::clone(&saw_range_header);
        let data_srv = Arc::clone(&payload_arc);

        let server = tokio::spawn(async move {
            // Request 1: advertise full Content-Length, drop TCP connection after `split_at` bytes
            {
                let (mut socket, _) = listener.accept().await.unwrap();
                req_count_srv.fetch_add(1, Ordering::SeqCst);
                let _ = read_http_headers(&mut socket).await;
                let hdr = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    data_srv.len()
                );
                socket.write_all(hdr.as_bytes()).await.unwrap();
                socket.write_all(&data_srv[..split_at]).await.unwrap();
                let _ = socket.shutdown().await;
            }
            // Request 2: verify `Range: bytes=75000-` and respond with `206 Partial Content`
            {
                let (mut socket, _) = listener.accept().await.unwrap();
                req_count_srv.fetch_add(1, Ordering::SeqCst);
                let req_txt = read_http_headers(&mut socket).await;
                let expected_range = format!("range: bytes={split_at}-");
                if req_txt.to_ascii_lowercase().contains(&expected_range) {
                    saw_range_srv.store(1, Ordering::SeqCst);
                }
                let tail = &data_srv[split_at..];
                let hdr = format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {}-{}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    split_at,
                    data_srv.len() - 1,
                    data_srv.len(),
                    tail.len()
                );
                socket.write_all(hdr.as_bytes()).await.unwrap();
                socket.write_all(tail).await.unwrap();
            }
        });

        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("typst.tar.xz");
        let urls = vec![format!("http://{addr}/typst.tar.xz")];
        let mut spec = HttpDownloadSpec::new("typst.tar.xz", &urls, &dest);
        spec.expected_sha256 = Some(&expected_sha);
        spec.max_retries_per_url = 2;
        spec.retry_base_delay = Duration::from_millis(15);

        let cancel = CancellationToken::new();
        let mut last_pct = 0u8;
        let progress_events = Mutex::new(Vec::new());
        let outcome = download_file(&spec, &cancel, |ev| {
            progress_events.lock().unwrap().push(ev);
        })
        .await
        .unwrap();
        server.await.unwrap();

        assert_eq!(req_count.load(Ordering::SeqCst), 2);
        assert_eq!(saw_range_header.load(Ordering::SeqCst), 1, "expected Range header on retry");
        assert_eq!(outcome.sha256, expected_sha);
        assert_eq!(outcome.bytes_written, payload_arc.len() as u64);
        assert_eq!(std::fs::read(&dest).unwrap(), *payload_arc);
        assert!(!partial_download_path(&dest).exists());

        for ev in progress_events.lock().unwrap().iter() {
            last_pct = ev.percent;
        }
        assert_eq!(last_pct, 100);
    }

    #[tokio::test]
    async fn transient_500_retries_and_falls_back_to_secondary_mirror() {
        let body = b"authentic-mirror-fallback-payload-v1";
        let expected_sha = sha256_hex(body);

        // Primary server always returns 500 Internal Server Error
        let primary_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let primary_addr = primary_listener.local_addr().unwrap();
        let primary_hits = Arc::new(AtomicUsize::new(0));
        let primary_hits_srv = Arc::clone(&primary_hits);
        let primary_srv = tokio::spawn(async move {
            for _ in 0..2 {
                let (mut socket, _) = primary_listener.accept().await.unwrap();
                primary_hits_srv.fetch_add(1, Ordering::SeqCst);
                let _ = read_http_headers(&mut socket).await;
                socket
                    .write_all(b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 5\r\nConnection: close\r\n\r\nerror")
                    .await
                    .unwrap();
            }
        });

        // Secondary mirror succeeds on first hit after one transient 503 on another test or direct 200
        let fallback_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let fallback_addr = fallback_listener.local_addr().unwrap();
        let fallback_hits = Arc::new(AtomicUsize::new(0));
        let fallback_hits_srv = Arc::clone(&fallback_hits);
        let fallback_srv = tokio::spawn(async move {
            // Hit 1: transient 503
            {
                let (mut socket, _) = fallback_listener.accept().await.unwrap();
                fallback_hits_srv.fetch_add(1, Ordering::SeqCst);
                let _ = read_http_headers(&mut socket).await;
                socket
                    .write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 4\r\nConnection: close\r\n\r\nbusy")
                    .await
                    .unwrap();
            }
            // Hit 2: 200 OK
            {
                let (mut socket, _) = fallback_listener.accept().await.unwrap();
                fallback_hits_srv.fetch_add(1, Ordering::SeqCst);
                let _ = read_http_headers(&mut socket).await;
                let hdr = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                socket.write_all(hdr.as_bytes()).await.unwrap();
                socket.write_all(body).await.unwrap();
            }
        });

        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("model.json");
        let urls = vec![
            format!("http://{primary_addr}/model.json"),
            format!("http://{fallback_addr}/model.json"),
        ];
        let mut spec = HttpDownloadSpec::new("model.json", &urls, &dest);
        spec.expected_sha256 = Some(&expected_sha);
        spec.max_retries_per_url = 1; // 2 attempts on primary, then switches to fallback!
        spec.retry_base_delay = Duration::from_millis(10);

        let cancel = CancellationToken::new();
        let outcome = download_file(&spec, &cancel, |_| {}).await.unwrap();
        primary_srv.await.unwrap();
        fallback_srv.await.unwrap();

        assert_eq!(primary_hits.load(Ordering::SeqCst), 2);
        assert_eq!(fallback_hits.load(Ordering::SeqCst), 2);
        assert_eq!(outcome.source_url, urls[1]);
        assert_eq!(outcome.sha256, expected_sha);
        assert_eq!(std::fs::read(&dest).unwrap(), body);
    }

    #[tokio::test]
    async fn cancellation_token_aborts_inflight_stream_immediately() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let _ = read_http_headers(&mut socket).await;
            let hdr = "HTTP/1.1 200 OK\r\nContent-Length: 1000000\r\nConnection: close\r\n\r\n";
            socket.write_all(hdr.as_bytes()).await.unwrap();
            socket.write_all(&[0x42u8; 32_768]).await.unwrap();
            // Hold stream open until client cancels and drops connection
            tokio::time::sleep(Duration::from_secs(5)).await;
        });

        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("large.bin");
        let urls = vec![format!("http://{addr}/large.bin")];
        let mut spec = HttpDownloadSpec::new("large.bin", &urls, &dest);
        spec.cleanup_part_on_cancel = true;

        let cancel = CancellationToken::new();
        let cancel_on_chunk = cancel.clone();
        let err = download_file(&spec, &cancel, move |ev| {
            if ev.downloaded_bytes > 0 {
                cancel_on_chunk.cancel();
            }
        })
        .await
        .unwrap_err();
        server.abort();

        assert_eq!(err.code, "cancelled");
        assert!(!dest.exists());
        assert!(!partial_download_path(&dest).exists());
    }
}
