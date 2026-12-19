use std::cmp::Ordering as CmpOrdering;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri_plugin_updater::UpdaterExt;
use tokio::io::AsyncWriteExt;

use crate::error::{AppError, AppResult};

static UPDATER_REGISTERED: AtomicBool = AtomicBool::new(false);

pub const GITHUB_LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/zhaoxc857/Knowstar/releases/latest";
pub const GITHUB_RELEASES_PAGE_URL: &str = "https://github.com/zhaoxc857/Knowstar/releases";
const ALLOWED_DOWNLOAD_HOSTS: &[&str] = &[
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
    "github-releases.githubusercontent.com",
];
const UPDATE_HTTP_TIMEOUT_SECS: u64 = 15;
const UPDATE_DOWNLOAD_TIMEOUT_SECS: u64 = 1_800;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCheckResult {
    pub status: String,
    pub current_version: String,
    pub latest_version: Option<String>,
    pub notes: Option<String>,
    pub message: Option<String>,
    pub release_url: Option<String>,
    pub asset_name: Option<String>,
    pub asset_size: Option<u64>,
    pub installer_path: Option<String>,
    pub update_mode: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UpdateProgressEvent {
    pub stage: String,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub percent: Option<u8>,
}

impl UpdateCheckResult {
    pub fn unconfigured(current_version: impl Into<String>) -> Self {
        Self {
            status: "unconfigured".to_string(),
            current_version: current_version.into(),
            latest_version: None,
            notes: None,
            message: Some("Online updates are not enabled in this build".to_string()),
            release_url: Some(GITHUB_RELEASES_PAGE_URL.to_string()),
            asset_name: None,
            asset_size: None,
            installer_path: None,
            update_mode: None,
        }
    }

    fn error(
        current_version: impl Into<String>,
        message: impl Into<String>,
        latest_version: Option<String>,
        notes: Option<String>,
        release_url: Option<String>,
        update_mode: Option<String>,
    ) -> Self {
        Self {
            status: "error".to_string(),
            current_version: current_version.into(),
            latest_version,
            notes,
            message: Some(message.into()),
            release_url,
            asset_name: None,
            asset_size: None,
            installer_path: None,
            update_mode,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
struct GitHubReleaseAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    digest: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct GitHubReleasePayload {
    tag_name: String,
    #[serde(default)]
    html_url: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GitHubReleaseAsset>,
}

pub fn normalize_version_str(raw: &str) -> String {
    raw.trim().trim_start_matches(['v', 'V']).to_string()
}

fn parse_semver_key(raw: &str) -> Option<((u64, u64, u64), bool, String)> {
    let cleaned = normalize_version_str(raw);
    let no_build = cleaned.split('+').next().unwrap_or("");
    let (core, pre) = match no_build.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (no_build, None),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    // Stable release (true) sorts higher than prerelease (false) for the same triple.
    let is_stable = pre.is_none();
    Some(((major, minor, patch), is_stable, pre.unwrap_or("").to_string()))
}

pub fn compare_semver(a: &str, b: &str) -> CmpOrdering {
    match (parse_semver_key(a), parse_semver_key(b)) {
        (Some(ka), Some(kb)) => ka.cmp(&kb),
        _ => normalize_version_str(a).cmp(&normalize_version_str(b)),
    }
}

fn is_allowed_download_url(raw_url: &str) -> bool {
    let Ok(parsed) = reqwest::Url::parse(raw_url.trim()) else {
        return false;
    };
    let Some(host) = parsed.host_str() else {
        return false;
    };
    let host_lower = host.to_ascii_lowercase();
    #[cfg(test)]
    if parsed.scheme() == "http" && matches!(host_lower.as_str(), "127.0.0.1" | "localhost") {
        return true;
    }
    parsed.scheme() == "https" && ALLOWED_DOWNLOAD_HOSTS.contains(&host_lower.as_str())
}

fn sanitize_asset_filename(name: &str) -> AppResult<String> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains("..")
        || trimmed.contains('\0')
    {
        return Err(AppError::invalid_input(format!(
            "Unsafe installer asset filename: '{name}'"
        )));
    }
    let cleaned: String = trimmed
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() || cleaned.starts_with('.') {
        return Err(AppError::invalid_input(format!(
            "Invalid installer asset filename: '{name}'"
        )));
    }
    Ok(cleaned)
}

fn select_platform_asset<'a>(
    assets: &'a [GitHubReleaseAsset],
    target_os: &str,
    target_arch: &str,
) -> Option<&'a GitHubReleaseAsset> {
    let lower_assets: Vec<(&GitHubReleaseAsset, String)> = assets
        .iter()
        .filter(|a| !a.name.to_ascii_lowercase().ends_with(".sig"))
        .map(|a| (a, a.name.to_ascii_lowercase()))
        .collect();

    match target_os {
        "windows" => lower_assets
            .iter()
            .find(|(_, n)| n.ends_with("-setup.exe"))
            .or_else(|| lower_assets.iter().find(|(_, n)| n.ends_with(".exe")))
            .or_else(|| lower_assets.iter().find(|(_, n)| n.ends_with(".msi")))
            .map(|(a, _)| *a),
        "macos" => {
            if target_arch == "aarch64" {
                lower_assets
                    .iter()
                    .find(|(_, n)| {
                        n.ends_with(".dmg") && (n.contains("aarch64") || n.contains("arm64"))
                    })
                    .or_else(|| lower_assets.iter().find(|(_, n)| n.ends_with(".dmg")))
                    .map(|(a, _)| *a)
            } else {
                lower_assets
                    .iter()
                    .find(|(_, n)| {
                        n.ends_with(".dmg") && (n.contains("x64") || n.contains("x86_64"))
                    })
                    .or_else(|| lower_assets.iter().find(|(_, n)| n.ends_with(".dmg")))
                    .map(|(a, _)| *a)
            }
        }
        "linux" => lower_assets
            .iter()
            .find(|(_, n)| n.ends_with(".deb") && (n.contains("amd64") || n.contains("x86_64")))
            .or_else(|| lower_assets.iter().find(|(_, n)| n.ends_with(".deb")))
            .or_else(|| lower_assets.iter().find(|(_, n)| n.ends_with(".appimage")))
            .map(|(a, _)| *a),
        _ => None,
    }
}

fn build_http_client(timeout_secs: u64, current_version: &str) -> AppResult<reqwest::Client> {
    crate::http_client_builder()
        .timeout(Duration::from_secs(timeout_secs))
        .user_agent(format!("KnowStar/{current_version}"))
        .build()
        .map_err(|e| AppError::unknown(format!("Failed to initialize HTTP client: {e}")))
}

async fn fetch_github_release(
    api_url: &str,
    current_version: &str,
) -> AppResult<GitHubReleasePayload> {
    let client = build_http_client(UPDATE_HTTP_TIMEOUT_SECS, current_version)?;
    let resp = client
        .get(api_url)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| AppError::unknown(format!("Update check request failed: {e}")))?;

    if !resp.status().is_success() {
        return Err(AppError::unknown(format!(
            "GitHub Releases API returned HTTP {}",
            resp.status().as_u16()
        )));
    }
    resp.json::<GitHubReleasePayload>()
        .await
        .map_err(|e| AppError::unknown(format!("Failed to parse GitHub release metadata: {e}")))
}

async fn check_github_release_at_url(
    api_url: &str,
    current_version: &str,
    target_os: &str,
    target_arch: &str,
) -> UpdateCheckResult {
    let release = match fetch_github_release(api_url, current_version).await {
        Ok(r) => r,
        Err(err) => {
            return UpdateCheckResult::error(
                current_version,
                err.message,
                None,
                None,
                Some(GITHUB_RELEASES_PAGE_URL.to_string()),
                Some("github_release".to_string()),
            );
        }
    };

    if release.draft || release.prerelease {
        return UpdateCheckResult {
            status: "up_to_date".to_string(),
            current_version: current_version.to_string(),
            latest_version: Some(current_version.to_string()),
            notes: None,
            message: Some("Application is up to date".to_string()),
            release_url: release
                .html_url
                .or_else(|| Some(GITHUB_RELEASES_PAGE_URL.to_string())),
            asset_name: None,
            asset_size: None,
            installer_path: None,
            update_mode: Some("github_release".to_string()),
        };
    }

    let latest_version = normalize_version_str(&release.tag_name);
    let release_url = release
        .html_url
        .filter(|s| !s.trim().is_empty())
        .or_else(|| Some(GITHUB_RELEASES_PAGE_URL.to_string()));
    let matched_asset = select_platform_asset(&release.assets, target_os, target_arch);

    if compare_semver(&latest_version, current_version) == CmpOrdering::Greater {
        UpdateCheckResult {
            status: "available".to_string(),
            current_version: current_version.to_string(),
            latest_version: Some(latest_version),
            notes: release.body,
            message: None,
            release_url,
            asset_name: matched_asset.map(|a| a.name.clone()),
            asset_size: matched_asset.map(|a| a.size),
            installer_path: None,
            update_mode: Some("github_release".to_string()),
        }
    } else {
        UpdateCheckResult {
            status: "up_to_date".to_string(),
            current_version: current_version.to_string(),
            latest_version: Some(latest_version),
            notes: None,
            message: Some("Application is up to date".to_string()),
            release_url,
            asset_name: None,
            asset_size: None,
            installer_path: None,
            update_mode: Some("github_release".to_string()),
        }
    }
}

async fn download_github_asset<F>(
    asset: &GitHubReleaseAsset,
    updates_dir: &Path,
    current_version: &str,
    mut on_progress: F,
) -> AppResult<PathBuf>
where
    F: FnMut(UpdateProgressEvent),
{
    if !is_allowed_download_url(&asset.browser_download_url) {
        return Err(AppError::invalid_input(format!(
            "Blocked untrusted update download URL: {}",
            asset.browser_download_url
        )));
    }

    let safe_name = sanitize_asset_filename(&asset.name)?;
    tokio::fs::create_dir_all(updates_dir)
        .await
        .map_err(|e| AppError::unknown(format!("Failed to create updates directory: {e}")))?;

    let final_path = updates_dir.join(&safe_name);
    let part_path = updates_dir.join(format!("{safe_name}.part"));

    let client = build_http_client(UPDATE_DOWNLOAD_TIMEOUT_SECS, current_version)?;
    let resp = client
        .get(&asset.browser_download_url)
        .send()
        .await
        .map_err(|e| AppError::unknown(format!("Failed to download update installer: {e}")))?;

    if !resp.status().is_success() {
        return Err(AppError::unknown(format!(
            "Installer download returned HTTP {}",
            resp.status().as_u16()
        )));
    }
    if !is_allowed_download_url(resp.url().as_str()) {
        return Err(AppError::invalid_input(format!(
            "Update download redirected to untrusted host: {}",
            resp.url()
        )));
    }

    let total_bytes = resp
        .content_length()
        .or_else(|| (asset.size > 0).then_some(asset.size));

    let mut file = tokio::fs::File::create(&part_path)
        .await
        .map_err(|e| AppError::unknown(format!("Failed to create installer file: {e}")))?;

    let mut hasher = Sha256::new();
    let mut downloaded: u64 = 0;
    let mut last_emit = Instant::now() - Duration::from_secs(1);
    let mut stream = resp.bytes_stream();

    on_progress(UpdateProgressEvent {
        stage: "downloading".to_string(),
        downloaded_bytes: 0,
        total_bytes,
        percent: total_bytes.map(|_| 0),
    });

    while let Some(chunk_res) = stream.next().await {
        let chunk = match chunk_res {
            Ok(c) => c,
            Err(e) => {
                let _ = tokio::fs::remove_file(&part_path).await;
                return Err(AppError::unknown(format!(
                    "Interrupted while downloading update installer: {e}"
                )));
            }
        };
        if let Err(e) = file.write_all(&chunk).await {
            let _ = tokio::fs::remove_file(&part_path).await;
            return Err(AppError::unknown(format!(
                "Failed to write installer chunk: {e}"
            )));
        }
        hasher.update(&chunk);
        downloaded += chunk.len() as u64;

        if last_emit.elapsed() >= Duration::from_millis(120)
            || total_bytes.is_some_and(|t| downloaded >= t)
        {
            let percent = total_bytes
                .and_then(|t| downloaded.saturating_mul(100).checked_div(t))
                .map(|v| v.min(100) as u8);
            on_progress(UpdateProgressEvent {
                stage: "downloading".to_string(),
                downloaded_bytes: downloaded,
                total_bytes,
                percent,
            });
            last_emit = Instant::now();
        }
    }

    file.flush()
        .await
        .map_err(|e| AppError::unknown(format!("Failed to flush installer file: {e}")))?;
    drop(file);

    on_progress(UpdateProgressEvent {
        stage: "verifying".to_string(),
        downloaded_bytes: downloaded,
        total_bytes,
        percent: Some(100),
    });

    if downloaded == 0 {
        let _ = tokio::fs::remove_file(&part_path).await;
        return Err(AppError::unknown("Downloaded update installer is empty"));
    }
    if asset.size > 0 && downloaded != asset.size {
        let _ = tokio::fs::remove_file(&part_path).await;
        return Err(AppError::unknown(format!(
            "Installer size mismatch: expected {} bytes, got {} bytes",
            asset.size, downloaded
        )));
    }
    if let Some(raw_digest) = asset.digest.as_deref()
        && let Some(expected_hex) = raw_digest
            .trim()
            .strip_prefix("sha256:")
            .or_else(|| raw_digest.trim().strip_prefix("SHA256:"))
    {
        let actual_hex = format!("{:x}", hasher.finalize());
        if !actual_hex.eq_ignore_ascii_case(expected_hex.trim()) {
            let _ = tokio::fs::remove_file(&part_path).await;
            return Err(AppError::unknown(format!(
                "Installer SHA-256 verification failed: expected {}, got {}",
                expected_hex.trim(),
                actual_hex
            )));
        }
    }

    if final_path.exists() {
        let _ = tokio::fs::remove_file(&final_path).await;
    }
    tokio::fs::rename(&part_path, &final_path)
        .await
        .map_err(|e| AppError::unknown(format!("Failed to finalize downloaded installer: {e}")))?;

    Ok(final_path)
}

fn launch_downloaded_installer(installer_path: &Path) -> AppResult<()> {
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new(installer_path)
            .spawn()
            .map_err(|e| AppError::unknown(format!("Failed to launch Windows installer: {e}")))?;
        Ok(())
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(installer_path)
            .spawn()
            .map_err(|e| AppError::unknown(format!("Failed to open macOS installer: {e}")))?;
        Ok(())
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(installer_path)
            .spawn()
            .map_err(|e| AppError::unknown(format!("Failed to open Linux package: {e}")))?;
        Ok(())
    }
}

pub fn has_updater_config(config: &tauri::Config) -> bool {
    let Some(updater_cfg) = config.plugins.0.get("updater") else {
        return false;
    };
    let has_pubkey = updater_cfg
        .get("pubkey")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .is_some_and(|s| !s.is_empty());
    let has_endpoints = updater_cfg
        .get("endpoints")
        .and_then(|v| v.as_array())
        .is_some_and(|arr| {
            arr.iter()
                .any(|item| item.as_str().map(str::trim).is_some_and(|s| !s.is_empty()))
        });
    has_pubkey && has_endpoints
}

pub fn is_updater_configured(app: &tauri::AppHandle) -> bool {
    has_updater_config(app.config())
}

pub fn register_updater_if_configured<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
) -> AppResult<bool> {
    if !has_updater_config(app.config()) {
        log::info!(
            "Signed Tauri updater pubkey/endpoints not configured; GitHub Releases in-app updater will be used"
        );
        return Ok(false);
    }

    app.plugin(tauri_plugin_updater::Builder::new().build())
        .map_err(|e| AppError::unknown(format!("Failed to register updater plugin: {e}")))?;
    UPDATER_REGISTERED.store(true, Ordering::Relaxed);
    Ok(true)
}

pub async fn check_for_updates(app: &tauri::AppHandle) -> AppResult<UpdateCheckResult> {
    let current_version = app.package_info().version.to_string();
    if is_updater_configured(app)
        && UPDATER_REGISTERED.load(Ordering::Relaxed)
        && let Ok(updater) = app.updater()
    {
        match updater.check().await {
            Ok(Some(update)) => {
                return Ok(UpdateCheckResult {
                    status: "available".to_string(),
                    current_version,
                    latest_version: Some(update.version),
                    notes: update.body,
                    message: None,
                    release_url: Some(GITHUB_RELEASES_PAGE_URL.to_string()),
                    asset_name: None,
                    asset_size: None,
                    installer_path: None,
                    update_mode: Some("tauri_updater".to_string()),
                });
            }
            Ok(None) => {
                return Ok(UpdateCheckResult {
                    status: "up_to_date".to_string(),
                    current_version,
                    latest_version: None,
                    notes: None,
                    message: Some("Application is up to date".to_string()),
                    release_url: Some(GITHUB_RELEASES_PAGE_URL.to_string()),
                    asset_name: None,
                    asset_size: None,
                    installer_path: None,
                    update_mode: Some("tauri_updater".to_string()),
                });
            }
            Err(err) => {
                log::warn!(
                    "Signed Tauri updater check failed ({err}); falling back to GitHub Releases API"
                );
            }
        }
    }

    Ok(check_github_release_at_url(
        GITHUB_LATEST_RELEASE_API,
        &current_version,
        std::env::consts::OS,
        std::env::consts::ARCH,
    )
    .await)
}

pub async fn install_update<F>(
    app: &tauri::AppHandle,
    updates_dir: &Path,
    mut on_progress: F,
) -> AppResult<UpdateCheckResult>
where
    F: FnMut(UpdateProgressEvent) + Send + 'static,
{
    let current_version = app.package_info().version.to_string();
    on_progress(UpdateProgressEvent {
        stage: "checking".to_string(),
        downloaded_bytes: 0,
        total_bytes: None,
        percent: None,
    });

    if is_updater_configured(app)
        && UPDATER_REGISTERED.load(Ordering::Relaxed)
        && let Ok(updater) = app.updater()
    {
        match updater.check().await {
            Ok(Some(update)) => {
                let latest_version = update.version.clone();
                let notes = update.body.clone();
                let progress_cb = std::sync::Arc::new(std::sync::Mutex::new(on_progress));
                let dl_cb = std::sync::Arc::clone(&progress_cb);
                let fin_cb = std::sync::Arc::clone(&progress_cb);
                let mut downloaded: u64 = 0;

                match update
                    .download_and_install(
                        move |chunk_len, total_len| {
                            downloaded = downloaded.saturating_add(chunk_len as u64);
                            let percent = total_len
                                .and_then(|t| downloaded.saturating_mul(100).checked_div(t))
                                .map(|v| v.min(100) as u8);
                            if let Ok(mut cb) = dl_cb.lock() {
                                cb(UpdateProgressEvent {
                                    stage: "downloading".to_string(),
                                    downloaded_bytes: downloaded,
                                    total_bytes: total_len,
                                    percent,
                                });
                            }
                        },
                        move || {
                            if let Ok(mut cb) = fin_cb.lock() {
                                cb(UpdateProgressEvent {
                                    stage: "installed".to_string(),
                                    downloaded_bytes: 0,
                                    total_bytes: None,
                                    percent: Some(100),
                                });
                            }
                        },
                    )
                    .await
                {
                    Ok(()) => {
                        return Ok(UpdateCheckResult {
                            status: "installed".to_string(),
                            current_version,
                            latest_version: Some(latest_version),
                            notes,
                            message: None,
                            release_url: Some(GITHUB_RELEASES_PAGE_URL.to_string()),
                            asset_name: None,
                            asset_size: None,
                            installer_path: None,
                            update_mode: Some("tauri_updater".to_string()),
                        });
                    }
                    Err(err) => {
                        return Ok(UpdateCheckResult::error(
                            current_version,
                            err.to_string(),
                            Some(latest_version),
                            notes,
                            Some(GITHUB_RELEASES_PAGE_URL.to_string()),
                            Some("tauri_updater".to_string()),
                        ));
                    }
                }
            }
            Ok(None) => {
                return Ok(UpdateCheckResult {
                    status: "up_to_date".to_string(),
                    current_version,
                    latest_version: None,
                    notes: None,
                    message: Some("Application is up to date".to_string()),
                    release_url: Some(GITHUB_RELEASES_PAGE_URL.to_string()),
                    asset_name: None,
                    asset_size: None,
                    installer_path: None,
                    update_mode: Some("tauri_updater".to_string()),
                });
            }
            Err(err) => {
                log::warn!(
                    "Signed Tauri updater install check failed ({err}); falling back to GitHub Releases download"
                );
            }
        }
    }

    // Fallback / default mode: download platform installer directly from GitHub Releases and launch it.
    let release = match fetch_github_release(GITHUB_LATEST_RELEASE_API, &current_version).await {
        Ok(r) => r,
        Err(err) => {
            return Ok(UpdateCheckResult::error(
                current_version,
                err.message,
                None,
                None,
                Some(GITHUB_RELEASES_PAGE_URL.to_string()),
                Some("github_release".to_string()),
            ));
        }
    };

    let latest_version = normalize_version_str(&release.tag_name);
    let release_url = release
        .html_url
        .filter(|s| !s.trim().is_empty())
        .or_else(|| Some(GITHUB_RELEASES_PAGE_URL.to_string()));

    if compare_semver(&latest_version, &current_version) != CmpOrdering::Greater {
        return Ok(UpdateCheckResult {
            status: "up_to_date".to_string(),
            current_version,
            latest_version: Some(latest_version),
            notes: None,
            message: Some("Application is up to date".to_string()),
            release_url,
            asset_name: None,
            asset_size: None,
            installer_path: None,
            update_mode: Some("github_release".to_string()),
        });
    }

    let Some(asset) =
        select_platform_asset(&release.assets, std::env::consts::OS, std::env::consts::ARCH)
    else {
        return Ok(UpdateCheckResult::error(
            current_version,
            format!(
                "No installer asset found for {}/{} in release v{}",
                std::env::consts::OS,
                std::env::consts::ARCH,
                latest_version
            ),
            Some(latest_version),
            release.body,
            release_url,
            Some("github_release".to_string()),
        ));
    };

    let downloaded_path =
        match download_github_asset(asset, updates_dir, &current_version, &mut on_progress).await {
            Ok(p) => p,
            Err(err) => {
                return Ok(UpdateCheckResult::error(
                    current_version,
                    err.message,
                    Some(latest_version),
                    release.body,
                    release_url,
                    Some("github_release".to_string()),
                ));
            }
        };

    on_progress(UpdateProgressEvent {
        stage: "launching".to_string(),
        downloaded_bytes: asset.size,
        total_bytes: (asset.size > 0).then_some(asset.size),
        percent: Some(100),
    });

    if let Err(err) = launch_downloaded_installer(&downloaded_path) {
        return Ok(UpdateCheckResult::error(
            current_version,
            err.message,
            Some(latest_version),
            release.body,
            release_url,
            Some("github_release".to_string()),
        ));
    }

    Ok(UpdateCheckResult {
        status: "installer_launched".to_string(),
        current_version,
        latest_version: Some(latest_version),
        notes: release.body,
        message: None,
        release_url,
        asset_name: Some(asset.name.clone()),
        asset_size: Some(asset.size),
        installer_path: Some(downloaded_path.to_string_lossy().to_string()),
        update_mode: Some("github_release".to_string()),
    })
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    #[test]
    fn unconfigured_tauri_conf_returns_unconfigured_status() {
        let conf: tauri::Config = serde_json::from_str(include_str!("../tauri.conf.json"))
            .expect("tauri.conf.json should parse as tauri::Config");
        assert!(!has_updater_config(&conf));

        let expected_version = env!("CARGO_PKG_VERSION");
        assert_eq!(conf.version.as_deref(), Some(expected_version));

        let res = UpdateCheckResult::unconfigured(
            conf.version.as_deref().unwrap_or(expected_version),
        );
        assert_eq!(res.status, "unconfigured");
        assert_eq!(res.current_version, expected_version);
        assert_eq!(res.latest_version, None);
        assert_eq!(res.notes, None);
        assert!(res.message.as_deref().is_some_and(|m| !m.is_empty()));
    }

    #[test]
    fn has_updater_config_requires_non_empty_pubkey_and_endpoints() {
        let missing_endpoints: tauri::Config = serde_json::from_str(
            r#"{
                "identifier": "dev.knowstar.app",
                "plugins": {
                    "updater": {
                        "pubkey": "dW50cnVzdGVkIGNvbW1lbnQ=",
                        "endpoints": []
                    }
                }
            }"#,
        )
        .unwrap();
        assert!(!has_updater_config(&missing_endpoints));

        let blank_pubkey: tauri::Config = serde_json::from_str(
            r#"{
                "identifier": "dev.knowstar.app",
                "plugins": {
                    "updater": {
                        "pubkey": "   ",
                        "endpoints": ["https://example.com/latest.json"]
                    }
                }
            }"#,
        )
        .unwrap();
        assert!(!has_updater_config(&blank_pubkey));

        let valid: tauri::Config = serde_json::from_str(
            r#"{
                "identifier": "dev.knowstar.app",
                "plugins": {
                    "updater": {
                        "pubkey": "dW50cnVzdGVkIGNvbW1lbnQ=",
                        "endpoints": ["https://example.com/latest.json"]
                    }
                }
            }"#,
        )
        .unwrap();
        assert!(has_updater_config(&valid));
    }

    #[test]
    fn semver_comparison_and_platform_asset_selection_work_accurately() {
        assert_eq!(compare_semver("v0.3.3", "0.3.0"), CmpOrdering::Greater);
        assert_eq!(compare_semver("v0.3.10", "0.3.3"), CmpOrdering::Greater);
        assert_eq!(compare_semver("0.3.3", "v0.3.3"), CmpOrdering::Equal);
        assert_eq!(compare_semver("0.3.3-rc.1", "0.3.3"), CmpOrdering::Less);

        let assets = vec![
            GitHubReleaseAsset {
                name: "KnowStar_0.3.4_x64-setup.exe.sig".to_string(),
                browser_download_url: "https://github.com/zhaoxc857/Knowstar/releases/download/v0.3.4/KnowStar_0.3.4_x64-setup.exe.sig".to_string(),
                size: 120,
                digest: None,
            },
            GitHubReleaseAsset {
                name: "KnowStar_0.3.4_x64-setup.exe".to_string(),
                browser_download_url: "https://github.com/zhaoxc857/Knowstar/releases/download/v0.3.4/KnowStar_0.3.4_x64-setup.exe".to_string(),
                size: 1000,
                digest: None,
            },
            GitHubReleaseAsset {
                name: "KnowStar_0.3.4_aarch64.dmg".to_string(),
                browser_download_url: "https://github.com/zhaoxc857/Knowstar/releases/download/v0.3.4/KnowStar_0.3.4_aarch64.dmg".to_string(),
                size: 2000,
                digest: None,
            },
            GitHubReleaseAsset {
                name: "KnowStar_0.3.4_amd64.deb".to_string(),
                browser_download_url: "https://github.com/zhaoxc857/Knowstar/releases/download/v0.3.4/KnowStar_0.3.4_amd64.deb".to_string(),
                size: 3000,
                digest: None,
            },
        ];

        assert_eq!(
            select_platform_asset(&assets, "windows", "x86_64").map(|a| a.name.as_str()),
            Some("KnowStar_0.3.4_x64-setup.exe")
        );
        assert_eq!(
            select_platform_asset(&assets, "macos", "aarch64").map(|a| a.name.as_str()),
            Some("KnowStar_0.3.4_aarch64.dmg")
        );
        assert_eq!(
            select_platform_asset(&assets, "linux", "x86_64").map(|a| a.name.as_str()),
            Some("KnowStar_0.3.4_amd64.deb")
        );
        assert!(sanitize_asset_filename("../evil.exe").is_err());
        assert!(!is_allowed_download_url("https://evil.example/KnowStar.exe"));
        assert!(is_allowed_download_url(
            "https://github.com/zhaoxc857/Knowstar/releases/download/v0.3.4/KnowStar_0.3.4_x64-setup.exe"
        ));
    }

    #[tokio::test]
    async fn github_release_check_and_verified_asset_download_work_end_to_end() {
        let server = MockServer::start().await;
        let payload_bytes = b"KNOWSTAR_MOCK_INSTALLER_PAYLOAD_BYTES".to_vec();
        let expected_sha = format!("{:x}", Sha256::digest(&payload_bytes));
        let download_url = format!("{}/download/KnowStar_0.3.4_x64-setup.exe", server.uri());

        Mock::given(method("GET"))
            .and(path("/releases/latest"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "tag_name": "v0.3.4",
                "html_url": "https://github.com/zhaoxc857/Knowstar/releases/tag/v0.3.4",
                "body": "- Added Review Studio\n- Added in-app updater",
                "draft": false,
                "prerelease": false,
                "assets": [{
                    "name": "KnowStar_0.3.4_x64-setup.exe",
                    "browser_download_url": download_url,
                    "size": payload_bytes.len(),
                    "digest": format!("sha256:{expected_sha}")
                }]
            })))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/download/KnowStar_0.3.4_x64-setup.exe"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(payload_bytes.clone()))
            .mount(&server)
            .await;

        let api_url = format!("{}/releases/latest", server.uri());
        let available = check_github_release_at_url(&api_url, "0.3.0", "windows", "x86_64").await;
        assert_eq!(available.status, "available");
        assert_eq!(available.latest_version.as_deref(), Some("0.3.4"));
        assert_eq!(available.asset_name.as_deref(), Some("KnowStar_0.3.4_x64-setup.exe"));
        assert_eq!(available.update_mode.as_deref(), Some("github_release"));

        let up_to_date = check_github_release_at_url(&api_url, "0.3.4", "windows", "x86_64").await;
        assert_eq!(up_to_date.status, "up_to_date");

        let dir = tempdir().unwrap();
        let asset = GitHubReleaseAsset {
            name: "KnowStar_0.3.4_x64-setup.exe".to_string(),
            browser_download_url: download_url,
            size: payload_bytes.len() as u64,
            digest: Some(format!("sha256:{expected_sha}")),
        };
        let mut events = Vec::new();
        let saved = download_github_asset(&asset, dir.path(), "0.3.0", |ev| events.push(ev))
            .await
            .unwrap();
        assert_eq!(std::fs::read(&saved).unwrap(), payload_bytes);
        assert!(events.iter().any(|e| e.stage == "downloading"));
        assert!(events.iter().any(|e| e.stage == "verifying"));
    }

    fn rfc7396_merge(target: &mut serde_json::Value, patch: &serde_json::Value) {
        if let serde_json::Value::Object(patch_map) = patch {
            if !target.is_object() {
                *target = serde_json::Value::Object(serde_json::Map::new());
            }
            let target_map = target.as_object_mut().unwrap();
            for (k, v) in patch_map {
                if v.is_null() {
                    target_map.remove(k);
                } else {
                    let entry = target_map
                        .entry(k.clone())
                        .or_insert(serde_json::Value::Null);
                    rfc7396_merge(entry, v);
                }
            }
        } else {
            *target = patch.clone();
        }
    }

    #[test]
    fn merged_release_config_eliminates_duplicate_sidecar_resource_mapping() {
        let mut lite_cfg: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let release_patch: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.release.conf.json")).unwrap();
        rfc7396_merge(&mut lite_cfg, &release_patch);

        let lite_res = lite_cfg["bundle"]["resources"]
            .as_object()
            .expect("merged Lite bundle.resources must be a map");
        assert!(!lite_res.contains_key("sidecar"));
        assert!(
            !lite_res.contains_key("binaries/*"),
            "Lite release config must exclude 272 MiB bundled binaries/*"
        );
        assert_eq!(
            lite_res
                .get("../../../sidecar/dist/ks-sidecar/")
                .and_then(|v| v.as_str()),
            Some("sidecar/")
        );

        let mut full_cfg = lite_cfg.clone();
        let _parsed_lite: tauri::Config = serde_json::from_value(lite_cfg)
            .expect("merged Lite release config must deserialize cleanly as tauri::Config");

        let full_patch: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.full.conf.json")).unwrap();
        rfc7396_merge(&mut full_cfg, &full_patch);
        let full_res = full_cfg["bundle"]["resources"]
            .as_object()
            .expect("merged Full bundle.resources must be a map");
        assert_eq!(
            full_res.get("binaries/*").and_then(|v| v.as_str()),
            Some("binaries/")
        );
        assert_eq!(
            full_res
                .get("../../../sidecar/dist/ks-sidecar/")
                .and_then(|v| v.as_str()),
            Some("sidecar/")
        );
        let _parsed_full: tauri::Config = serde_json::from_value(full_cfg)
            .expect("merged Full release config must deserialize cleanly as tauri::Config");
    }
}
