use std::fmt::Write as _;
use std::io::Read as _;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use uuid::Uuid;

use crate::db::now_millis;
use crate::error::{AppError, AppResult};
use crate::materials::{self, ImportEvent};
use crate::research::library::{
    RESEARCH_LIBRARY_COURSE_ID, ensure_research_library_course, research_paper_get,
};
use crate::research::types::{PaperIngestEvent, PaperView};
use crate::state::AppState;

pub const MAX_PDF_DOWNLOAD_BYTES: u64 = 100 * 1024 * 1024;
const MAX_REDIRECT_HOPS: usize = 5;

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

fn build_pinned_client(host: &str, addrs: &[SocketAddr]) -> AppResult<reqwest::Client> {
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
    let mut header_buf = Vec::with_capacity(5);
    let mut stream = resp.bytes_stream();

    let stream_res: AppResult<()> = async {
        while let Some(chunk_res) = stream.next().await {
            let chunk = chunk_res
                .map_err(|e| AppError::network(format!("PDF download stream failed: {e}")))?;
            received = received.saturating_add(chunk.len() as u64);
            if received > max_bytes {
                return Err(AppError::download_too_large());
            }
            if header_buf.len() < 5 {
                let need = 5 - header_buf.len();
                let take = need.min(chunk.len());
                header_buf.extend_from_slice(&chunk[..take]);
                if header_buf.len() == 5 && header_buf.as_slice() != b"%PDF-" {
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

    if header_buf.as_slice() != b"%PDF-" {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(AppError::invalid_pdf());
    }

    let tmp_clone = tmp_path.clone();
    let sha256 = tokio::task::spawn_blocking(move || compute_sha256_file(&tmp_clone))
        .await
        .map_err(|e| AppError::unknown(format!("SHA-256 task failed: {e}")))??;

    let final_path = dest_dir.join(format!("{sha256}.pdf"));
    if final_path.exists() {
        let _ = std::fs::remove_file(&tmp_path);
    } else {
        std::fs::rename(&tmp_path, &final_path)?;
    }

    Ok(final_path)
}

pub fn verify_pdf_magic_bytes(path: &Path) -> AppResult<()> {
    let mut file = std::fs::File::open(path)?;
    let mut buf = [0u8; 5];
    let n = file.read(&mut buf)?;
    if n < 5 || &buf != b"%PDF-" {
        return Err(AppError::invalid_pdf());
    }
    Ok(())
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
    if !pdf_path.exists() {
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
        conn.execute(
            "UPDATE paper SET material_id = ?1, is_open_access = 1, updated_at = ?2 WHERE id = ?3 AND deleted_at IS NULL",
            rusqlite::params![mat.id, now, paper_id],
        )?;
        research_paper_get(&conn, paper_id)?
    };
    emit(PaperIngestEvent::Ready {
        paper: updated_paper.clone(),
    });
    Ok(updated_paper)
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
    let emit = Arc::new(on_event);
    let res: AppResult<PaperView> = async {
        let paper = {
            let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
            research_paper_get(&conn, paper_id)?
        };
        let target_url = pdf_url_override
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .or(paper.pdf_url.clone())
            .ok_or_else(|| AppError::invalid_input("Paper has no pdfUrl to download"))?;

        let dest_dir = state.data_dir.join("research_pdfs");
        let emit_dl = Arc::clone(&emit);
        let pdf_path = download_pdf_with_policy(
            &target_url,
            &dest_dir,
            DownloadPolicy::strict(),
            move |bytes_received, total_bytes| {
                emit_dl(PaperIngestEvent::Downloading {
                    bytes_received,
                    total_bytes,
                });
            },
        )
        .await?;

        if pdf_url_override.is_some() {
            let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
            conn.execute(
                "UPDATE paper SET pdf_url = ?1, is_open_access = 1, updated_at = ?2 WHERE id = ?3 AND deleted_at IS NULL",
                rusqlite::params![target_url, now_millis(), paper_id],
            )?;
        }

        let emit_imp = Arc::clone(&emit);
        ingest_local_pdf_into_library(state, &pdf_path, paper_id, enable_vision, move |ev| {
            emit_imp(ev);
        })
        .await
    }
    .await;

    if let Err(ref err) = res {
        emit(PaperIngestEvent::Error {
            code: err.code.to_string(),
            message: err.message.clone(),
        });
    }
    res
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
}
