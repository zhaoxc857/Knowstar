use crate::error::{AppError, AppResult};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs};
use std::time::Duration;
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
    .map_err(|e| {
        AppError::ssrf_blocked(format!("DNS resolution failed for {normalized_host}: {e}"))
    })?;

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
    let mut builder = crate::http_client_builder()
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

#[cfg(test)]
mod tests {
    use super::*;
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
}
