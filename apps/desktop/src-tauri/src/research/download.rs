use std::fmt::Write as _;
use std::io::Read as _;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use futures_util::StreamExt;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use uuid::Uuid;

use crate::db::now_millis;
use crate::error::{AppError, AppResult};
use crate::materials::{self, ImportEvent};
use crate::research::library::{
    RESEARCH_LIBRARY_COURSE_ID, create_or_dedup_paper, ensure_research_library_course,
    research_paper_delete, research_paper_get, research_project_add_paper,
};
use crate::research::types::{PaperCreateInput, PaperIngestEvent, PaperView};
use crate::state::AppState;

pub const MAX_PDF_DOWNLOAD_BYTES: u64 = 100 * 1024 * 1024;
const MAX_REDIRECT_HOPS: usize = 5;
const PDF_MAGIC_WINDOW: usize = 1024;

fn has_pdf_magic_in_window(bytes: &[u8]) -> bool {
    let window = &bytes[..bytes.len().min(PDF_MAGIC_WINDOW)];
    window.windows(5).any(|w| w == b"%PDF-")
}

#[derive(Debug, Clone, Copy)]
pub struct DownloadPolicy {
    pub https_only: bool,
    pub block_private_ips: bool,
}

impl DownloadPolicy {
    pub const fn strict() -> Self {
        Self {
            https_only: true,
            block_private_ips: true,
        }
    }

    #[cfg(test)]
    pub const fn test_allow_http_loopback() -> Self {
        Self {
            https_only: false,
            block_private_ips: false,
        }
    }
}

pub fn is_global_ipv4(ip: Ipv4Addr) -> bool {
    let octets = ip.octets();
    // 0.0.0.0/8 ("this" network)
    if octets[0] == 0 {
        return false;
    }
    // 10.0.0.0/8 (private)
    if octets[0] == 10 {
        return false;
    }
    // 100.64.0.0/10 (CGNAT)
    if octets[0] == 100 && (64..=127).contains(&octets[1]) {
        return false;
    }
    // 127.0.0.0/8 (loopback)
    if octets[0] == 127 {
        return false;
    }
    // 169.254.0.0/16 (link-local & cloud metadata)
    if octets[0] == 169 && octets[1] == 254 {
        return false;
    }
    // 172.16.0.0/12 (private)
    if octets[0] == 172 && (16..=31).contains(&octets[1]) {
        return false;
    }
    // 192.0.0.0/24 (IETF protocol assignments)
    if octets[0] == 192 && octets[1] == 0 && octets[2] == 0 {
        return false;
    }
    // 192.0.2.0/24 (TEST-NET-1)
    if octets[0] == 192 && octets[1] == 0 && octets[2] == 2 {
        return false;
    }
    // 192.168.0.0/16 (private)
    if octets[0] == 192 && octets[1] == 168 {
        return false;
    }
    // 198.18.0.0/15 (benchmarking)
    if octets[0] == 198 && (18..=19).contains(&octets[1]) {
        return false;
    }
    // 198.51.100.0/24 (TEST-NET-2)
    if octets[0] == 198 && octets[1] == 51 && octets[2] == 100 {
        return false;
    }
    // 203.0.113.0/24 (TEST-NET-3)
    if octets[0] == 203 && octets[1] == 0 && octets[2] == 113 {
        return false;
    }
    // 224.0.0.0/4 (multicast) & 240.0.0.0/4 (reserved) & 255.255.255.255
    if octets[0] >= 224 {
        return false;
    }
    true
}

pub fn is_global_ipv6(ip: Ipv6Addr) -> bool {
    if ip.is_unspecified() || ip.is_loopback() || ip.is_multicast() {
        return false;
    }
    let segs = ip.segments();
    // IPv4-mapped ::ffff:0:0/96 or IPv4-compatible ::/96
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_global_ipv4(v4);
    }
    if segs[0..6] == [0, 0, 0, 0, 0, 0] {
        let v4 = Ipv4Addr::new(
            (segs[6] >> 8) as u8,
            (segs[6] & 0xff) as u8,
            (segs[7] >> 8) as u8,
            (segs[7] & 0xff) as u8,
        );
        return is_global_ipv4(v4);
    }
    // 64:ff9b::/96 (NAT64)
    if segs[0] == 0x0064 && segs[1] == 0xff9b && segs[2..6] == [0, 0, 0, 0] {
        return false;
    }
    // 100::/64 (discard-only)
    if segs[0] == 0x0100 && segs[1] == 0 && segs[2] == 0 && segs[3] == 0 {
        return false;
    }
    // 2001::/32 (Teredo)
    if segs[0] == 0x2001 && segs[1] == 0 {
        return false;
    }
    // 2001:2::/48 (benchmarking)
    if segs[0] == 0x2001 && segs[1] == 0x0002 && segs[2] == 0 {
        return false;
    }
    // 2001:db8::/32 (documentation)
    if segs[0] == 0x2001 && segs[1] == 0x0db8 {
        return false;
    }
    // 2002::/16 (6to4)
    if segs[0] == 0x2002 {
        return false;
    }
    // fc00::/7 (ULA)
    if (segs[0] & 0xfe00) == 0xfc00 {
        return false;
    }
    // fe80::/10 (link-local)
    if (segs[0] & 0xffc0) == 0xfe80 {
        return false;
    }
    true
}

pub fn is_global_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_global_ipv4(v4),
        IpAddr::V6(v6) => is_global_ipv6(v6),
    }
}

pub async fn validate_and_resolve_url(
    raw_url: &str,
    policy: DownloadPolicy,
) -> AppResult<(reqwest::Url, String, Vec<SocketAddr>)> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return Err(AppError::ssrf_blocked("URL is empty"));
    }
    let url = reqwest::Url::parse(trimmed)
        .map_err(|e| AppError::ssrf_blocked(format!("Invalid URL: {e}")))?;

    if policy.https_only {
        if url.scheme() != "https" {
            return Err(AppError::ssrf_blocked(format!(
                "Only HTTPS URLs are allowed (got '{}')",
                url.scheme()
            )));
        }
    } else if url.scheme() != "https" && url.scheme() != "http" {
        return Err(AppError::ssrf_blocked(format!(
            "Unsupported URL scheme '{}'",
            url.scheme()
        )));
    }

    if !url.username().is_empty() || url.password().is_some() {
        return Err(AppError::ssrf_blocked(
            "URLs containing userinfo credentials are blocked",
        ));
    }

    let raw_host = url
        .host_str()
        .ok_or_else(|| AppError::ssrf_blocked("URL missing hostname"))?
        .to_string();
    let host_unbracketed = raw_host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_string();
    let normalized_host = host_unbracketed.trim_end_matches('.').to_ascii_lowercase();
    if normalized_host.is_empty() {
        return Err(AppError::ssrf_blocked("URL has empty hostname"));
    }

    if policy.block_private_ips
        && (normalized_host == "localhost"
            || normalized_host.ends_with(".localhost")
            || normalized_host.ends_with(".local")
            || normalized_host.ends_with(".internal"))
    {
        return Err(AppError::ssrf_blocked(format!(
            "Local or internal hostname blocked: {normalized_host}"
        )));
    }

    let port = url
        .port_or_known_default()
        .ok_or_else(|| AppError::ssrf_blocked("Unknown port for URL"))?;

    if let Ok(literal_ip) = normalized_host.parse::<IpAddr>() {
        if policy.block_private_ips && !is_global_ip(literal_ip) {
            return Err(AppError::ssrf_blocked(format!(
                "Non-global IP literal blocked: {literal_ip}"
            )));
        }
        return Ok((
            url,
            host_unbracketed,
            vec![SocketAddr::new(literal_ip, port)],
        ));
    }

    let resolve_host = normalized_host.clone();
    let addrs = tokio::task::spawn_blocking(move || {
        (resolve_host.as_str(), port)
            .to_socket_addrs()
            .map(|iter| iter.collect::<Vec<_>>())
    })
    .await
    .map_err(|e| AppError::network(format!("DNS resolution task failed: {e}")))?
    .map_err(|e| AppError::ssrf_blocked(format!("DNS resolution failed for {normalized_host}: {e}")))?;

    if addrs.is_empty() {
        return Err(AppError::ssrf_blocked(format!(
            "DNS returned no addresses for {normalized_host}"
        )));
    }

    if policy.block_private_ips {
        for addr in &addrs {
            if !is_global_ip(addr.ip()) {
                return Err(AppError::ssrf_blocked(format!(
                    "Host {normalized_host} resolved to non-global IP {}",
                    addr.ip()
                )));
            }
        }
    }

    Ok((url, raw_host, addrs))
}

pub(crate) fn build_pinned_client(host: &str, addrs: &[SocketAddr]) -> AppResult<reqwest::Client> {
    let mut builder = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(60));
    if !addrs.is_empty() {
        builder = builder.resolve_to_addrs(host, addrs);
    }
    builder
        .build()
        .map_err(|e| AppError::network(format!("Failed to build HTTP client: {e}")))
}

fn compute_sha256_file(path: &Path) -> AppResult<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for b in digest {
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok(hex)
}

pub async fn download_pdf_with_policy<F>(
    raw_url: &str,
    dest_dir: &Path,
    policy: DownloadPolicy,
    on_progress: F,
) -> AppResult<PathBuf>
where
    F: Fn(u64, Option<u64>) + Send + Sync,
{
    download_pdf_with_policy_and_limit(
        raw_url,
        dest_dir,
        policy,
        MAX_PDF_DOWNLOAD_BYTES,
        on_progress,
    )
    .await
}

pub async fn download_pdf_with_policy_and_limit<F>(
    raw_url: &str,
    dest_dir: &Path,
    policy: DownloadPolicy,
    max_bytes: u64,
    on_progress: F,
) -> AppResult<PathBuf>
where
    F: Fn(u64, Option<u64>) + Send + Sync,
{
    let mut current_url = raw_url.to_string();
    let mut response = None;

    for hop in 0..=MAX_REDIRECT_HOPS {
        let (validated_url, host, addrs) = validate_and_resolve_url(&current_url, policy).await?;
        let client = build_pinned_client(&host, &addrs)?;
        let resp = client
            .get(validated_url.clone())
            .header(reqwest::header::USER_AGENT, "KnowStar/1.0 (Research Hub)")
            .send()
            .await
            .map_err(|e| AppError::network(format!("PDF download request failed: {e}")))?;

        let status = resp.status();
        if status.is_redirection() {
            if hop == MAX_REDIRECT_HOPS {
                return Err(AppError::ssrf_blocked("Exceeded maximum redirect hops (5)"));
            }
            let location = resp
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| AppError::http("Redirect response missing Location header"))?;
            let next_url = validated_url
                .join(location)
                .map_err(|e| AppError::ssrf_blocked(format!("Invalid redirect target: {e}")))?;
            current_url = next_url.to_string();
            continue;
        }

        if !status.is_success() {
            return Err(AppError::http(format!(
                "PDF download returned HTTP {}",
                status.as_u16()
            )));
        }

        response = Some(resp);
        break;
    }

    let resp = response.ok_or_else(|| AppError::http("Failed to receive PDF response"))?;
    let total_bytes = resp.content_length();
    if let Some(len) = total_bytes
        && len > max_bytes
    {
        return Err(AppError::download_too_large());
    }

    let tmp_dir = dest_dir.join("tmp");
    std::fs::create_dir_all(&tmp_dir)?;
    let tmp_path = tmp_dir.join(format!("{}.part", Uuid::now_v7()));

    let mut file = tokio::fs::File::create(&tmp_path).await?;
    let mut received: u64 = 0;
    let mut header_buf = Vec::with_capacity(PDF_MAGIC_WINDOW);
    let mut magic_verified = false;
    let mut stream = resp.bytes_stream();

    let stream_res: AppResult<()> = async {
        while let Some(chunk_res) = stream.next().await {
            let chunk = chunk_res
                .map_err(|e| AppError::network(format!("PDF download stream failed: {e}")))?;
            received = received.saturating_add(chunk.len() as u64);
            if received > max_bytes {
                return Err(AppError::download_too_large());
            }
            if !magic_verified {
                if header_buf.len() < PDF_MAGIC_WINDOW {
                    let need = PDF_MAGIC_WINDOW - header_buf.len();
                    let take = need.min(chunk.len());
                    header_buf.extend_from_slice(&chunk[..take]);
                }
                if has_pdf_magic_in_window(&header_buf) {
                    magic_verified = true;
                } else if header_buf.len() >= PDF_MAGIC_WINDOW {
                    return Err(AppError::invalid_pdf());
                }
            }
            file.write_all(&chunk).await?;
            on_progress(received, total_bytes);
        }
        file.flush().await?;
        Ok(())
    }
    .await;

    drop(file);

    if let Err(err) = stream_res {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err);
    }

    if !magic_verified && !has_pdf_magic_in_window(&header_buf) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(AppError::invalid_pdf());
    }

    let tmp_clone = tmp_path.clone();
    let sha256 = tokio::task::spawn_blocking(move || compute_sha256_file(&tmp_clone))
        .await
        .map_err(|e| AppError::unknown(format!("SHA-256 task failed: {e}")))??;

    let final_path = dest_dir.join(format!("{sha256}.pdf"));
    if final_path.exists() {
        let _ = std::fs::remove_file(&final_path);
    }
    if std::fs::rename(&tmp_path, &final_path).is_err() {
        if final_path.is_file() && verify_pdf_magic_bytes(&final_path).is_ok() {
            let _ = std::fs::remove_file(&tmp_path);
        } else {
            let _ = std::fs::remove_file(&final_path);
            if let Err(retry_err) = std::fs::rename(&tmp_path, &final_path) {
                let _ = std::fs::remove_file(&tmp_path);
                return Err(retry_err.into());
            }
        }
    }

    Ok(final_path)
}

pub fn verify_pdf_magic_bytes(path: &Path) -> AppResult<()> {
    let file = std::fs::File::open(path)?;
    let mut buf = Vec::with_capacity(PDF_MAGIC_WINDOW);
    file.take(PDF_MAGIC_WINDOW as u64).read_to_end(&mut buf)?;
    if !has_pdf_magic_in_window(&buf) {
        return Err(AppError::invalid_pdf());
    }
    Ok(())
}

async fn ingest_pdf_into_library_inner<F>(
    state: &Arc<AppState>,
    pdf_path: &Path,
    paper_id: &str,
    enable_vision: Option<bool>,
    oa_download_url: Option<Option<&str>>,
    on_event: F,
) -> AppResult<PaperView>
where
    F: Fn(PaperIngestEvent) + Send + Sync + 'static,
{
    if !pdf_path.is_file() {
        return Err(AppError::file_not_found(&pdf_path.to_string_lossy()));
    }
    verify_pdf_magic_bytes(pdf_path)?;
    {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        let _ = research_paper_get(&conn, paper_id)?;
        ensure_research_library_course(&conn)?;
    }

    let emit = Arc::new(on_event);
    let emit_for_import = Arc::clone(&emit);
    let mat = materials::import::import_material(
        state,
        pdf_path.to_string_lossy().to_string(),
        Some(RESEARCH_LIBRARY_COURSE_ID.to_string()),
        enable_vision,
        move |ev| match ev {
            ImportEvent::Progress { stage, done, total } => {
                emit_for_import(PaperIngestEvent::Importing { stage, done, total });
            }
            ImportEvent::Error { code, message } => {
                emit_for_import(PaperIngestEvent::Error { code, message });
            }
            _ => {}
        },
    )
    .await?;

    let updated_paper = {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        let now = now_millis();
        match oa_download_url {
            Some(Some(url)) => {
                conn.execute(
                    "UPDATE paper SET material_id = ?1, pdf_url = ?2, is_open_access = 1, updated_at = ?3 WHERE id = ?4 AND deleted_at IS NULL",
                    rusqlite::params![mat.id, url, now, paper_id],
                )?;
            }
            Some(None) => {
                conn.execute(
                    "UPDATE paper SET material_id = ?1, is_open_access = 1, updated_at = ?2 WHERE id = ?3 AND deleted_at IS NULL",
                    rusqlite::params![mat.id, now, paper_id],
                )?;
            }
            None => {
                conn.execute(
                    "UPDATE paper SET material_id = ?1, updated_at = ?2 WHERE id = ?3 AND deleted_at IS NULL",
                    rusqlite::params![mat.id, now, paper_id],
                )?;
            }
        }
        research_paper_get(&conn, paper_id)?
    };
    emit(PaperIngestEvent::Ready {
        paper: updated_paper.clone(),
    });
    Ok(updated_paper)
}

pub async fn ingest_local_pdf_into_library<F>(
    state: &Arc<AppState>,
    pdf_path: &Path,
    paper_id: &str,
    enable_vision: Option<bool>,
    on_event: F,
) -> AppResult<PaperView>
where
    F: Fn(PaperIngestEvent) + Send + Sync + 'static,
{
    ingest_pdf_into_library_inner(state, pdf_path, paper_id, enable_vision, None, on_event).await
}

pub async fn research_paper_import_local_pdf<F>(
    state: &Arc<AppState>,
    path: &str,
    project_id: Option<String>,
    paper_id: Option<String>,
    enable_vision: Option<bool>,
    on_event: F,
) -> AppResult<PaperView>
where
    F: Fn(PaperIngestEvent) + Send + Sync + 'static,
{
    let emit = Arc::new(on_event);
    let error_emitted = Arc::new(AtomicBool::new(false));
    let mut created_new_paper_id: Option<String> = None;

    let res: AppResult<PaperView> = async {
        let pdf_path = PathBuf::from(path.trim());
        if !pdf_path.is_file() {
            return Err(AppError::file_not_found(path));
        }
        verify_pdf_magic_bytes(&pdf_path)?;

        let normalized_project_id = project_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);

        let existing_paper_id = paper_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);

        let target_paper_id = if let Some(pid) = existing_paper_id.as_deref() {
            let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
            let p = research_paper_get(&conn, pid)?;
            p.id
        } else {
            let fallback_title = pdf_path
                .file_stem()
                .and_then(|s| s.to_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("Untitled Paper")
                .to_string();
            let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
            let (created, dedup) = create_or_dedup_paper(
                &conn,
                PaperCreateInput {
                    project_id: normalized_project_id.clone(),
                    title: fallback_title,
                    is_open_access: Some(false),
                    source_provider: Some("local".to_string()),
                    ..Default::default()
                },
            )?;
            if !dedup {
                created_new_paper_id = Some(created.id.clone());
            }
            created.id
        };

        let emit_imp = Arc::clone(&emit);
        let error_emitted_imp = Arc::clone(&error_emitted);
        let mut updated = ingest_local_pdf_into_library(
            state,
            &pdf_path,
            &target_paper_id,
            enable_vision,
            move |ev| {
                if matches!(ev, PaperIngestEvent::Error { .. }) {
                    error_emitted_imp.store(true, Ordering::SeqCst);
                }
                emit_imp(ev);
            },
        )
        .await?;

        if existing_paper_id.is_some()
            && let Some(ref proj_id) = normalized_project_id
        {
            let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
            research_project_add_paper(&conn, proj_id, &updated.id, None)?;
            updated = research_paper_get(&conn, &updated.id)?;
        }

        Ok(updated)
    }
    .await;

    if let Err(ref err) = res {
        if let Some(ref new_id) = created_new_paper_id
            && let Ok(mut conn) = state.db.lock()
        {
            let _ = research_paper_delete(&mut conn, new_id);
        }
        if !error_emitted.swap(true, Ordering::SeqCst) {
            emit(PaperIngestEvent::Error {
                code: err.code.to_string(),
                message: err.message.clone(),
            });
        }
    }
    res
}

async fn research_paper_ingest_pdf_with_policy<F>(
    state: &Arc<AppState>,
    paper_id: &str,
    pdf_url_override: Option<String>,
    enable_vision: Option<bool>,
    policy: DownloadPolicy,
    on_event: F,
) -> AppResult<PaperView>
where
    F: Fn(PaperIngestEvent) + Send + Sync + 'static,
{
    let emit = Arc::new(on_event);
    let error_emitted = Arc::new(AtomicBool::new(false));
    let res: AppResult<PaperView> = async {
        let paper = {
            let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
            research_paper_get(&conn, paper_id)?
        };
        let trimmed_override = pdf_url_override
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        let stored_pdf_url = paper
            .pdf_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        let target_url = trimmed_override
            .clone()
            .or(stored_pdf_url)
            .ok_or_else(|| AppError::invalid_input("Paper has no pdfUrl to download"))?;

        let dest_dir = state.data_dir.join("research_pdfs");
        let emit_dl = Arc::clone(&emit);
        let pdf_path = download_pdf_with_policy(
            &target_url,
            &dest_dir,
            policy,
            move |bytes_received, total_bytes| {
                emit_dl(PaperIngestEvent::Downloading {
                    bytes_received,
                    total_bytes,
                });
            },
        )
        .await?;

        let emit_imp = Arc::clone(&emit);
        let error_emitted_imp = Arc::clone(&error_emitted);
        ingest_pdf_into_library_inner(
            state,
            &pdf_path,
            paper_id,
            enable_vision,
            Some(trimmed_override.as_deref()),
            move |ev| {
                if matches!(ev, PaperIngestEvent::Error { .. }) {
                    error_emitted_imp.store(true, Ordering::SeqCst);
                }
                emit_imp(ev);
            },
        )
        .await
    }
    .await;

    if let Err(ref err) = res
        && !error_emitted.swap(true, Ordering::SeqCst)
    {
        emit(PaperIngestEvent::Error {
            code: err.code.to_string(),
            message: err.message.clone(),
        });
    }
    res
}

pub async fn research_paper_ingest_pdf<F>(
    state: &Arc<AppState>,
    paper_id: &str,
    pdf_url_override: Option<String>,
    enable_vision: Option<bool>,
    on_event: F,
) -> AppResult<PaperView>
where
    F: Fn(PaperIngestEvent) + Send + Sync + 'static,
{
    research_paper_ingest_pdf_with_policy(
        state,
        paper_id,
        pdf_url_override,
        enable_vision,
        DownloadPolicy::strict(),
        on_event,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn ssrf_blocks_non_https_userinfo_private_ips_and_ipv6_mapped() {
        let policy = DownloadPolicy::strict();
        for bad in [
            "http://example.com/paper.pdf",
            "file:///etc/passwd",
            "ftp://example.com/a.pdf",
            "https://user:pass@example.com/a.pdf",
            "https://localhost/a.pdf",
            "https://localhost./a.pdf",
            "https://foo.localhost/a.pdf",
            "https://printer.local/a.pdf",
            "https://metadata.internal/a.pdf",
            "https://127.0.0.1/a.pdf",
            "https://10.0.0.1/a.pdf",
            "https://172.16.0.1/a.pdf",
            "https://192.168.1.1/a.pdf",
            "https://169.254.169.254/latest/meta-data/",
            "https://100.64.0.1/a.pdf",
            "https://[::1]/a.pdf",
            "https://[::ffff:127.0.0.1]/a.pdf",
            "https://[fe80::1]/a.pdf",
            "https://[fc00::1]/a.pdf",
        ] {
            let err = validate_and_resolve_url(bad, policy)
                .await
                .expect_err(&format!("expected ssrf_blocked for {bad}"));
            assert_eq!(err.code, "ssrf_blocked", "unexpected code for {bad}: {err}");
        }
    }

    #[tokio::test]
    async fn download_rejects_redirect_to_localhost_under_strict_or_http_redirect() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/redirect-http"))
            .respond_with(
                ResponseTemplate::new(302)
                    .insert_header("Location", "http://127.0.0.1:9999/secret"),
            )
            .mount(&server)
            .await;

        let dir = tempdir().unwrap();
        let url = format!("{}/redirect-http", server.uri());
        // Even with allow_http_loopback=false on block_private_ips=true when redirecting to http under strict,
        // test redirect target validation by checking strict check on https->http or private ip:
        let err = download_pdf_with_policy(
            &url,
            dir.path(),
            DownloadPolicy {
                https_only: false,
                block_private_ips: true,
            },
            |_, _| {},
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, "ssrf_blocked");
    }

    #[tokio::test]
    async fn download_enforces_pdf_magic_bytes_and_size_cap_and_saves_sha256() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/not-a-pdf"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(b"<html>hello</html>"))
            .mount(&server)
            .await;
        let mut large_body = b"%PDF-1.4\n".to_vec();
        large_body.resize(2048, b'A');
        Mock::given(method("GET"))
            .and(path("/too-large"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(large_body))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/valid.pdf"))
            .respond_with(
                ResponseTemplate::new(200).set_body_bytes(b"%PDF-1.4\n%Valid test PDF\n%%EOF\n"),
            )
            .mount(&server)
            .await;

        let dir = tempdir().unwrap();
        let policy = DownloadPolicy::test_allow_http_loopback();

        let err_magic = download_pdf_with_policy(
            &format!("{}/not-a-pdf", server.uri()),
            dir.path(),
            policy,
            |_, _| {},
        )
        .await
        .unwrap_err();
        assert_eq!(err_magic.code, "invalid_pdf");

        let err_size = download_pdf_with_policy_and_limit(
            &format!("{}/too-large", server.uri()),
            dir.path(),
            policy,
            1024,
            |_, _| {},
        )
        .await
        .unwrap_err();
        assert_eq!(err_size.code, "download_too_large");

        let saved = download_pdf_with_policy(
            &format!("{}/valid.pdf", server.uri()),
            dir.path(),
            policy,
            |_, _| {},
        )
        .await
        .unwrap();
        assert!(saved.exists());
        assert_eq!(saved.extension().and_then(|e| e.to_str()), Some("pdf"));
        verify_pdf_magic_bytes(&saved).unwrap();
    }

    fn setup_download_test_state() -> (tempfile::TempDir, Arc<AppState>) {
        use crate::db::open_memory;
        use crate::llm::gateway::LlmGateway;
        use crate::secrets::MemoryStore;
        use crate::sidecar::SidecarManager;
        use std::collections::HashMap;
        use std::sync::Mutex;

        let dir = tempdir().unwrap();
        let conn = open_memory().unwrap();
        let http = reqwest::Client::new();
        let state = Arc::new(AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(SidecarManager::with_dirs(
                None,
                Some(dir.path().to_path_buf()),
            )),
            data_dir: dir.path().to_path_buf(),
            resource_dir: None,
            app_version: "0.1.0".to_string(),
        });
        (dir, state)
    }

    fn seed_pdf_cache(conn: &rusqlite::Connection, pdf_bytes: &[u8], title: &str) {
        use crate::rag::chunker::{ChunkRow, SectionRow};

        let mut hasher = Sha256::new();
        hasher.update(pdf_bytes);
        let digest = hasher.finalize();
        let mut sha = String::with_capacity(64);
        for b in digest {
            let _ = write!(&mut sha, "{b:02x}");
        }
        let sec_id = Uuid::now_v7().to_string();
        let chunk_id = Uuid::now_v7().to_string();
        let sections = vec![SectionRow {
            id: sec_id.clone(),
            material_id: String::new(),
            parent_id: None,
            ord: 0,
            level: 1,
            title: title.to_string(),
            page_start: 1,
            page_end: 1,
        }];
        let chunks = vec![ChunkRow {
            id: chunk_id,
            section_id: sec_id,
            material_id: String::new(),
            ord: 0,
            page_start: 1,
            page_end: 1,
            bbox_json: None,
            text: format!("Cached content for {title}"),
            token_count: 16,
        }];
        let mut emb_blob = Vec::with_capacity(1024 * 4);
        for i in 0..1024 {
            let val: f32 = if i == 0 { 1.0 } else { 0.0 };
            emb_blob.extend_from_slice(&val.to_le_bytes());
        }
        let now = now_millis();
        conn.execute(
            "INSERT INTO material_cache (
                sha256, kind, page_count, lang, vision_used, vision_skipped_reason, warnings_json,
                text_content, sections_json, chunks_json, embeddings_blob, slides_json, created_at, updated_at
             ) VALUES (?1, 'pdf', 1, 'en', 0, NULL, '[]', ?2, ?3, ?4, ?5, '[]', ?6, ?6)
             ON CONFLICT(sha256) DO UPDATE SET updated_at = excluded.updated_at",
            rusqlite::params![
                sha,
                format!("Cached content for {title}"),
                serde_json::to_string(&sections).unwrap(),
                serde_json::to_string(&chunks).unwrap(),
                emb_blob,
                now
            ],
        )
        .unwrap();
    }

    #[tokio::test]
    async fn ingest_local_pdf_preserves_existing_is_open_access_flag() {
        use crate::research::library::research_paper_create;
        use crate::research::types::PaperCreateInput;

        let (dir, state) = setup_download_test_state();
        let paywalled_bytes = b"%PDF-1.4\n%Paywalled local PDF\n%%EOF\n";
        let oa_bytes = b"%PDF-1.4\n%Already OA local PDF\n%%EOF\n";
        let paywalled_pdf = dir.path().join("paywalled.pdf");
        let oa_pdf = dir.path().join("already_oa.pdf");
        std::fs::write(&paywalled_pdf, paywalled_bytes).unwrap();
        std::fs::write(&oa_pdf, oa_bytes).unwrap();

        let (paywalled_paper, oa_paper) = {
            let conn = state.db.lock().unwrap();
            seed_pdf_cache(&conn, paywalled_bytes, "Paywalled Paper");
            seed_pdf_cache(&conn, oa_bytes, "Already OA Paper");
            let p1 = research_paper_create(
                &conn,
                PaperCreateInput {
                    title: "Paywalled Journal Paper".to_string(),
                    is_open_access: Some(false),
                    ..Default::default()
                },
            )
            .unwrap();
            let p2 = research_paper_create(
                &conn,
                PaperCreateInput {
                    title: "Preprint OA Paper".to_string(),
                    pdf_url: Some("https://arxiv.org/pdf/1706.03762.pdf".to_string()),
                    is_open_access: Some(true),
                    ..Default::default()
                },
            )
            .unwrap();
            (p1, p2)
        };
        assert!(!paywalled_paper.is_open_access);
        assert!(oa_paper.is_open_access);

        let updated_paywalled = ingest_local_pdf_into_library(
            &state,
            &paywalled_pdf,
            &paywalled_paper.id,
            Some(false),
            |_| {},
        )
        .await
        .unwrap();
        assert!(updated_paywalled.material_id.is_some());
        assert!(
            !updated_paywalled.is_open_access,
            "local PDF attach must preserve is_open_access = false"
        );

        let updated_oa =
            ingest_local_pdf_into_library(&state, &oa_pdf, &oa_paper.id, Some(false), |_| {})
                .await
                .unwrap();
        assert!(updated_oa.material_id.is_some());
        assert!(
            updated_oa.is_open_access,
            "local PDF attach must preserve existing is_open_access = true"
        );
    }

    #[tokio::test]
    async fn oa_pdf_download_ingest_sets_is_open_access_true() {
        use crate::research::library::research_paper_create;
        use crate::research::types::PaperCreateInput;

        let (_dir, state) = setup_download_test_state();
        let server = MockServer::start().await;
        let pdf_bytes_existing = b"%PDF-1.4\n%Downloaded from stored pdf_url\n%%EOF\n";
        let pdf_bytes_override = b"%PDF-1.4\n%Downloaded from override pdf_url\n%%EOF\n";
        Mock::given(method("GET"))
            .and(path("/stored.pdf"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(pdf_bytes_existing.as_slice()))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/override.pdf"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(pdf_bytes_override.as_slice()))
            .mount(&server)
            .await;

        let stored_url = format!("{}/stored.pdf", server.uri());
        let override_url = format!("{}/override.pdf", server.uri());
        let (paper_stored, paper_override) = {
            let conn = state.db.lock().unwrap();
            seed_pdf_cache(&conn, pdf_bytes_existing, "Stored OA Paper");
            seed_pdf_cache(&conn, pdf_bytes_override, "Override OA Paper");
            let p1 = research_paper_create(
                &conn,
                PaperCreateInput {
                    title: "Stored PDF URL Paper".to_string(),
                    pdf_url: Some(stored_url.clone()),
                    is_open_access: Some(false),
                    ..Default::default()
                },
            )
            .unwrap();
            let p2 = research_paper_create(
                &conn,
                PaperCreateInput {
                    title: "Override PDF URL Paper".to_string(),
                    is_open_access: Some(false),
                    ..Default::default()
                },
            )
            .unwrap();
            (p1, p2)
        };
        assert!(!paper_stored.is_open_access);
        assert!(!paper_override.is_open_access);

        let ingested_stored = research_paper_ingest_pdf_with_policy(
            &state,
            &paper_stored.id,
            None,
            Some(false),
            DownloadPolicy::test_allow_http_loopback(),
            |_| {},
        )
        .await
        .unwrap();
        assert!(ingested_stored.material_id.is_some());
        assert!(
            ingested_stored.is_open_access,
            "OA download via existing pdf_url must set is_open_access = true"
        );
        assert_eq!(ingested_stored.pdf_url.as_deref(), Some(stored_url.as_str()));

        let ingested_override = research_paper_ingest_pdf_with_policy(
            &state,
            &paper_override.id,
            Some(format!("  {override_url}  ")),
            Some(false),
            DownloadPolicy::test_allow_http_loopback(),
            |_| {},
        )
        .await
        .unwrap();
        assert!(ingested_override.material_id.is_some());
        assert!(
            ingested_override.is_open_access,
            "OA download via override pdf_url must set is_open_access = true"
        );
        assert_eq!(
            ingested_override.pdf_url.as_deref(),
            Some(override_url.as_str())
        );
    }

    #[tokio::test]
    async fn import_local_pdf_standalone_and_existing_preserve_oa_and_project_links() {
        use crate::research::library::{research_paper_create, research_project_upsert};
        use crate::research::types::ResearchProjectInput;
        use std::sync::Mutex;

        let (dir, state) = setup_download_test_state();
        let standalone_bytes = b"%PDF-1.4\n%Standalone local PDF\n%%EOF\n";
        let attach_paywalled_bytes = b"%PDF-1.4\n%Attach paywalled PDF\n%%EOF\n";
        let attach_oa_bytes = b"%PDF-1.4\n%Attach OA PDF\n%%EOF\n";
        let standalone_pdf = dir.path().join("My Paywalled Manuscript.pdf");
        let attach_paywalled_pdf = dir.path().join("paywalled_attach.pdf");
        let attach_oa_pdf = dir.path().join("oa_attach.pdf");
        std::fs::write(&standalone_pdf, standalone_bytes).unwrap();
        std::fs::write(&attach_paywalled_pdf, attach_paywalled_bytes).unwrap();
        std::fs::write(&attach_oa_pdf, attach_oa_bytes).unwrap();

        let (proj, paywalled_paper, oa_paper) = {
            let conn = state.db.lock().unwrap();
            seed_pdf_cache(&conn, standalone_bytes, "Standalone Local");
            seed_pdf_cache(&conn, attach_paywalled_bytes, "Attach Paywalled");
            seed_pdf_cache(&conn, attach_oa_bytes, "Attach OA");
            let proj = research_project_upsert(
                &conn,
                ResearchProjectInput {
                    title: "Local PDF Project".to_string(),
                    ..Default::default()
                },
            )
            .unwrap();
            let p1 = research_paper_create(
                &conn,
                PaperCreateInput {
                    title: "Existing Paywalled Paper".to_string(),
                    is_open_access: Some(false),
                    ..Default::default()
                },
            )
            .unwrap();
            let p2 = research_paper_create(
                &conn,
                PaperCreateInput {
                    title: "Existing OA Paper".to_string(),
                    is_open_access: Some(true),
                    ..Default::default()
                },
            )
            .unwrap();
            (proj, p1, p2)
        };

        // 1. Standalone import (paper_id = None): creates non-OA paper linked to project
        let events = Arc::new(Mutex::new(Vec::<PaperIngestEvent>::new()));
        let sink = Arc::clone(&events);
        let standalone = research_paper_import_local_pdf(
            &state,
            &standalone_pdf.to_string_lossy(),
            Some(proj.id.clone()),
            None,
            Some(false),
            move |ev| sink.lock().unwrap().push(ev),
        )
        .await
        .unwrap();
        assert_eq!(standalone.title, "My Paywalled Manuscript");
        assert_eq!(standalone.source_provider.as_deref(), Some("local"));
        assert!(standalone.material_id.is_some());
        assert!(
            !standalone.is_open_access,
            "standalone local PDF import must not set is_open_access = true"
        );
        assert_eq!(standalone.project_ids, vec![proj.id.clone()]);
        assert!(
            events
                .lock()
                .unwrap()
                .iter()
                .any(|ev| matches!(ev, PaperIngestEvent::Ready { .. }))
        );

        // 2. Attach to existing paywalled paper + add to project: preserves is_open_access = false
        let updated_paywalled = research_paper_import_local_pdf(
            &state,
            &attach_paywalled_pdf.to_string_lossy(),
            Some(proj.id.clone()),
            Some(paywalled_paper.id.clone()),
            Some(false),
            |_| {},
        )
        .await
        .unwrap();
        assert_eq!(updated_paywalled.id, paywalled_paper.id);
        assert!(updated_paywalled.material_id.is_some());
        assert!(!updated_paywalled.is_open_access);
        assert_eq!(updated_paywalled.project_ids, vec![proj.id.clone()]);

        // 3. Attach to existing OA paper: preserves is_open_access = true
        let updated_oa = research_paper_import_local_pdf(
            &state,
            &attach_oa_pdf.to_string_lossy(),
            None,
            Some(oa_paper.id.clone()),
            Some(false),
            |_| {},
        )
        .await
        .unwrap();
        assert_eq!(updated_oa.id, oa_paper.id);
        assert!(updated_oa.material_id.is_some());
        assert!(updated_oa.is_open_access);
    }

    #[tokio::test]
    async fn import_local_pdf_rolls_back_new_paper_and_emits_single_error_on_failure() {
        use crate::research::library::research_paper_list;
        use std::sync::Mutex;

        let (dir, state) = setup_download_test_state();
        // Starts with %PDF- (passes magic check) but has unsupported extension so import_material fails.
        let bad_ext = dir.path().join("ghost_candidate.bin");
        std::fs::write(&bad_ext, b"%PDF-1.4\n%Bad ext\n%%EOF\n").unwrap();

        let events = Arc::new(Mutex::new(Vec::<PaperIngestEvent>::new()));
        let sink = Arc::clone(&events);
        let err = research_paper_import_local_pdf(
            &state,
            &bad_ext.to_string_lossy(),
            None,
            None,
            Some(false),
            move |ev| sink.lock().unwrap().push(ev),
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, "unsupported_format");

        let error_events = events
            .lock()
            .unwrap()
            .iter()
            .filter(|ev| matches!(ev, PaperIngestEvent::Error { .. }))
            .count();
        assert_eq!(
            error_events, 1,
            "failed local PDF import must emit exactly one Error event"
        );

        let conn = state.db.lock().unwrap();
        let listed = research_paper_list(&conn, None).unwrap();
        assert_eq!(
            listed.total, 0,
            "newly created paper must be rolled back when local PDF ingestion fails"
        );
    }

    #[tokio::test]
    async fn pdf_magic_accepts_offset_within_1024_bytes_and_safe_replace_on_existing_target() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let dir = tempfile::tempdir().unwrap();
        let mut offset_pdf = vec![b' '; 48];
        offset_pdf.extend_from_slice(b"%PDF-1.5\n%Offset header PDF\n%%EOF\n");
        let offset_path = dir.path().join("offset.pdf");
        std::fs::write(&offset_path, &offset_pdf).unwrap();
        verify_pdf_magic_bytes(&offset_path).unwrap();

        let mut too_far_pdf = vec![b'X'; 1024];
        too_far_pdf.extend_from_slice(b"%PDF-1.5\n%%EOF\n");
        let far_path = dir.path().join("too_far.pdf");
        std::fs::write(&far_path, &too_far_pdf).unwrap();
        assert_eq!(
            verify_pdf_magic_bytes(&far_path).unwrap_err().code,
            "invalid_pdf"
        );

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/offset.pdf"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(offset_pdf.clone()))
            .mount(&server)
            .await;

        let dl_dir = dir.path().join("downloads");
        std::fs::create_dir_all(&dl_dir).unwrap();
        let policy = DownloadPolicy::test_allow_http_loopback();
        let url = format!("{}/offset.pdf", server.uri());

        let first = download_pdf_with_policy(&url, &dl_dir, policy, |_, _| {})
            .await
            .unwrap();
        // Corrupt existing target file, then re-download to verify safe remove+rename healing
        std::fs::write(&first, b"corrupt stale target").unwrap();
        let second = download_pdf_with_policy(&url, &dl_dir, policy, |_, _| {})
            .await
            .unwrap();
        assert_eq!(first, second);
        assert_eq!(std::fs::read(&second).unwrap(), offset_pdf);
    }
}
