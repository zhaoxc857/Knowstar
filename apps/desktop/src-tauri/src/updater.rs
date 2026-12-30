use std::cmp::Ordering as CmpOrdering;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tauri_plugin_updater::UpdaterExt;

use crate::error::{AppError, AppResult};

static UPDATER_REGISTERED: AtomicBool = AtomicBool::new(false);

pub const GITHUB_LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/zhaoxc857/Knowstar/releases/latest";
pub const GITHUB_RELEASES_PAGE_URL: &str = "https://github.com/zhaoxc857/Knowstar/releases";
const UPDATE_HTTP_TIMEOUT_SECS: u64 = 15;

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
    #[serde(default)]
    size: u64,
}

#[derive(Debug, Clone, Deserialize)]
struct GitHubReleasePayload {
    tag_name: String,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BundleVariant {
    Lite,
    Full,
}

impl BundleVariant {
    fn from_config(config: &tauri::Config) -> Self {
        // Only the Full build overlay sets this marker. A Lite user can install the
        // same model and export tools later without changing their update channel.
        match config
            .plugins
            .0
            .get("knowstar")
            .and_then(|settings| settings.get("bundleVariant"))
            .and_then(|value| value.as_str())
        {
            Some("full") => Self::Full,
            _ => Self::Lite,
        }
    }
}

fn select_release_asset<'a>(
    assets: &'a [GitHubReleaseAsset],
    version: &str,
    target_os: &str,
    target_arch: &str,
    variant: BundleVariant,
) -> Option<&'a GitHubReleaseAsset> {
    let prefix = format!("knowstar_{version}_").to_ascii_lowercase();
    let candidates = assets.iter().filter(|asset| {
        let name = asset.name.to_ascii_lowercase();
        name.strip_prefix(&prefix).is_some_and(|installer| {
            // Current builds use x64-full-setup.exe, older ones used Full_x64-setup.exe.
            let full = installer.starts_with("full_") || installer.contains("-full");
            full == (variant == BundleVariant::Full)
        })
    });
    select_platform_asset(candidates, target_os, target_arch)
}

fn select_platform_asset<'a>(
    assets: impl IntoIterator<Item = &'a GitHubReleaseAsset>,
    target_os: &str,
    target_arch: &str,
) -> Option<&'a GitHubReleaseAsset> {
    let extensions: &[&str] = match target_os {
        "windows" => &["-setup.exe", ".exe", ".msi"],
        "macos" => &[".dmg"],
        "linux" => &[".deb", ".appimage"],
        _ => return None,
    };
    let arches: &[&str] = match (target_os, target_arch) {
        ("linux", "x86_64") => &["amd64", "x86_64", "x64"],
        (_, "x86_64") => &["x64", "x86_64", "amd64"],
        (_, "aarch64") => &["aarch64", "arm64"],
        (_, "x86") => &["x86", "i686", "i386"],
        _ => return None,
    };
    assets
        .into_iter()
        .filter_map(|asset| {
            let name = asset.name.to_ascii_lowercase();
            let (_, installer) = name.strip_prefix("knowstar_")?.split_once('_')?;
            let ext = extensions.iter().position(|ext| installer.ends_with(*ext))?;
            let stem = installer.strip_suffix(extensions[ext])?;
            let legacy = stem
                .strip_prefix("lite_")
                .or_else(|| stem.strip_prefix("full_"));
            let arch = legacy
                .or_else(|| stem.strip_suffix("-full"))
                .unwrap_or(stem);
            let rank = arches.iter().position(|candidate| *candidate == arch)?;
            Some(((ext, legacy.is_some(), rank), asset))
        })
        .min_by_key(|(priority, _)| *priority)
        .map(|(_, asset)| asset)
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
    variant: BundleVariant,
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
            release_url: Some(GITHUB_RELEASES_PAGE_URL.to_string()),
            asset_name: None,
            asset_size: None,
            installer_path: None,
            update_mode: Some("github_release".to_string()),
        };
    }

    let latest_version = normalize_version_str(&release.tag_name);
    let release_url = Some(GITHUB_RELEASES_PAGE_URL.to_string());
    if compare_semver(&latest_version, current_version) == CmpOrdering::Greater {
        let matched_asset = select_release_asset(
            &release.assets,
            &latest_version,
            target_os,
            target_arch,
            variant,
        );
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
            "Signed Tauri updater pubkey/endpoints not configured; in-app installation disabled (manual GitHub Release metadata only)"
        );
        return Ok(false);
    }

    app.plugin(tauri_plugin_updater::Builder::new().build())
        .map_err(|e| AppError::unknown(format!("Failed to register updater plugin: {e}")))?;
    UPDATER_REGISTERED.store(true, Ordering::Relaxed);
    Ok(true)
}

pub(crate) struct SignedUpdateMetadata {
    pub version: String,
    pub notes: Option<String>,
}

pub(crate) type ChunkProgressFn = Box<dyn FnMut(usize, Option<u64>) + Send + 'static>;
pub(crate) type DownloadFinishFn = Box<dyn FnOnce() + Send + 'static>;

#[async_trait::async_trait]
pub(crate) trait SignedUpdatePackage: Send {
    fn metadata(&self) -> SignedUpdateMetadata;
    async fn download_and_install(
        self: Box<Self>,
        on_chunk: ChunkProgressFn,
        on_download_finish: DownloadFinishFn,
    ) -> Result<(), String>;
}

#[derive(Debug, Clone)]
pub(crate) enum SignedUpdaterCheckError {
    PluginUnavailable(String),
    CheckFailed(String),
}

impl std::fmt::Display for SignedUpdaterCheckError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::PluginUnavailable(msg) | Self::CheckFailed(msg) => f.write_str(msg),
        }
    }
}

#[async_trait::async_trait]
pub(crate) trait SignedUpdaterBackend: Sync {
    fn current_version(&self) -> String;
    fn bundle_variant(&self) -> BundleVariant {
        BundleVariant::Lite
    }
    fn is_configured(&self) -> bool;
    async fn check_signed_update(
        &self,
    ) -> Result<Option<Box<dyn SignedUpdatePackage>>, SignedUpdaterCheckError>;
}

struct TauriSignedUpdatePackage(tauri_plugin_updater::Update);

#[async_trait::async_trait]
impl SignedUpdatePackage for TauriSignedUpdatePackage {
    fn metadata(&self) -> SignedUpdateMetadata {
        SignedUpdateMetadata {
            version: self.0.version.clone(),
            notes: self.0.body.clone(),
        }
    }

    async fn download_and_install(
        self: Box<Self>,
        on_chunk: ChunkProgressFn,
        on_download_finish: DownloadFinishFn,
    ) -> Result<(), String> {
        self.0
            .download_and_install(on_chunk, on_download_finish)
            .await
            .map_err(|e| e.to_string())
    }
}

struct TauriUpdaterBackend<'a> {
    app: &'a tauri::AppHandle,
}

#[async_trait::async_trait]
impl SignedUpdaterBackend for TauriUpdaterBackend<'_> {
    fn current_version(&self) -> String {
        self.app.package_info().version.to_string()
    }

    fn bundle_variant(&self) -> BundleVariant {
        BundleVariant::from_config(self.app.config())
    }

    fn is_configured(&self) -> bool {
        is_updater_configured(self.app)
    }

    async fn check_signed_update(
        &self,
    ) -> Result<Option<Box<dyn SignedUpdatePackage>>, SignedUpdaterCheckError> {
        if !UPDATER_REGISTERED.load(Ordering::Relaxed) {
            return Err(SignedUpdaterCheckError::PluginUnavailable(
                "Signed Tauri updater plugin is not registered".to_string(),
            ));
        }
        let updater = self
            .app
            .updater()
            .map_err(|e| SignedUpdaterCheckError::PluginUnavailable(e.to_string()))?;
        match updater.check().await {
            Ok(Some(update)) => Ok(Some(Box::new(TauriSignedUpdatePackage(update)))),
            Ok(None) => Ok(None),
            Err(err) => Err(SignedUpdaterCheckError::CheckFailed(err.to_string())),
        }
    }
}

pub async fn check_for_updates(app: &tauri::AppHandle) -> AppResult<UpdateCheckResult> {
    let backend = TauriUpdaterBackend { app };
    check_for_updates_with_backend(&backend, GITHUB_LATEST_RELEASE_API).await
}

pub(crate) async fn check_for_updates_with_backend(
    backend: &dyn SignedUpdaterBackend,
    github_api_url: &str,
) -> AppResult<UpdateCheckResult> {
    let current_version = backend.current_version();
    if backend.is_configured() {
        return match backend.check_signed_update().await {
            Ok(Some(update)) => {
                let meta = update.metadata();
                Ok(UpdateCheckResult {
                    status: "available".to_string(),
                    current_version,
                    latest_version: Some(meta.version),
                    notes: meta.notes,
                    message: None,
                    release_url: Some(GITHUB_RELEASES_PAGE_URL.to_string()),
                    asset_name: None,
                    asset_size: None,
                    installer_path: None,
                    update_mode: Some("tauri_updater".to_string()),
                })
            }
            Ok(None) => Ok(UpdateCheckResult {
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
            }),
            Err(SignedUpdaterCheckError::PluginUnavailable(err)) => {
                log::warn!("Signed Tauri updater plugin unavailable during check: {err}");
                Ok(UpdateCheckResult::error(
                    current_version,
                    format!("Signed updater plugin unavailable: {err}"),
                    None,
                    None,
                    Some(GITHUB_RELEASES_PAGE_URL.to_string()),
                    Some("tauri_updater".to_string()),
                ))
            }
            Err(SignedUpdaterCheckError::CheckFailed(err)) => {
                log::warn!("Signed Tauri updater check failed: {err}");
                Ok(UpdateCheckResult::error(
                    current_version,
                    err,
                    None,
                    None,
                    Some(GITHUB_RELEASES_PAGE_URL.to_string()),
                    Some("tauri_updater".to_string()),
                ))
            }
        };
    }

    Ok(check_github_release_at_url(
        github_api_url,
        &current_version,
        std::env::consts::OS,
        std::env::consts::ARCH,
        backend.bundle_variant(),
    )
    .await)
}

pub async fn install_update<F>(
    app: &tauri::AppHandle,
    on_progress: F,
) -> AppResult<UpdateCheckResult>
where
    F: FnMut(UpdateProgressEvent) + Send + 'static,
{
    let backend = TauriUpdaterBackend { app };
    install_update_with_backend(&backend, on_progress).await
}

pub(crate) async fn install_update_with_backend<F>(
    backend: &dyn SignedUpdaterBackend,
    mut on_progress: F,
) -> AppResult<UpdateCheckResult>
where
    F: FnMut(UpdateProgressEvent) + Send + 'static,
{
    let current_version = backend.current_version();
    if !backend.is_configured() {
        return Ok(UpdateCheckResult::unconfigured(current_version));
    }

    on_progress(UpdateProgressEvent {
        stage: "checking".to_string(),
        downloaded_bytes: 0,
        total_bytes: None,
        percent: None,
    });

    match backend.check_signed_update().await {
        Ok(Some(update)) => {
            let meta = update.metadata();
            let latest_version = meta.version;
            let notes = meta.notes;
            let progress_cb = Arc::new(Mutex::new(on_progress));
            let dl_cb = Arc::clone(&progress_cb);
            let fin_cb = Arc::clone(&progress_cb);
            let transfer_state = Arc::new(Mutex::new((0_u64, None::<u64>)));
            let dl_state = Arc::clone(&transfer_state);
            let fin_state = Arc::clone(&transfer_state);

            match update
                .download_and_install(
                    Box::new(move |chunk_len, total_len| {
                        let (downloaded, resolved_total) = {
                            let mut st = dl_state.lock().unwrap_or_else(|e| e.into_inner());
                            st.0 = st.0.saturating_add(chunk_len as u64);
                            if total_len.is_some() {
                                st.1 = total_len;
                            }
                            *st
                        };
                        let percent = resolved_total
                            .and_then(|t| downloaded.saturating_mul(100).checked_div(t))
                            .map(|v| v.min(100) as u8);
                        if let Ok(mut cb) = dl_cb.lock() {
                            cb(UpdateProgressEvent {
                                stage: "downloading".to_string(),
                                downloaded_bytes: downloaded,
                                total_bytes: resolved_total,
                                percent,
                            });
                        }
                    }),
                    Box::new(move || {
                        let (downloaded, resolved_total) = *fin_state
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        let total = resolved_total.or_else(|| (downloaded > 0).then_some(downloaded));
                        if let Ok(mut cb) = fin_cb.lock() {
                            cb(UpdateProgressEvent {
                                stage: "verifying".to_string(),
                                downloaded_bytes: downloaded,
                                total_bytes: total,
                                percent: Some(100),
                            });
                        }
                    }),
                )
                .await
            {
                Ok(()) => {
                    let (downloaded, resolved_total) = *transfer_state
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    let total = resolved_total.or_else(|| (downloaded > 0).then_some(downloaded));
                    if let Ok(mut cb) = progress_cb.lock() {
                        cb(UpdateProgressEvent {
                            stage: "installed".to_string(),
                            downloaded_bytes: downloaded,
                            total_bytes: total,
                            percent: Some(100),
                        });
                    }
                    Ok(UpdateCheckResult {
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
                    })
                }
                Err(err) => Ok(UpdateCheckResult::error(
                    current_version,
                    err,
                    Some(latest_version),
                    notes,
                    Some(GITHUB_RELEASES_PAGE_URL.to_string()),
                    Some("tauri_updater".to_string()),
                )),
            }
        }
        Ok(None) => Ok(UpdateCheckResult {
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
        }),
        Err(SignedUpdaterCheckError::PluginUnavailable(err)) => {
            log::warn!("Signed Tauri updater plugin unavailable during install: {err}");
            Ok(UpdateCheckResult::error(
                current_version,
                format!("Signed updater plugin unavailable: {err}"),
                None,
                None,
                Some(GITHUB_RELEASES_PAGE_URL.to_string()),
                Some("tauri_updater".to_string()),
            ))
        }
        Err(SignedUpdaterCheckError::CheckFailed(err)) => {
            log::warn!("Signed Tauri updater install check failed: {err}");
            Ok(UpdateCheckResult::error(
                current_version,
                err,
                None,
                None,
                Some(GITHUB_RELEASES_PAGE_URL.to_string()),
                Some("tauri_updater".to_string()),
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;
    use std::sync::{Arc, Mutex};
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    #[derive(Clone)]
    enum MockCheckBehavior {
        PluginUnavailable(String),
        CheckFailed(String),
        UpToDate,
        Available {
            version: String,
            notes: Option<String>,
            chunks: Vec<usize>,
            total_bytes: Option<u64>,
            install_result: Result<(), String>,
        },
    }

    struct MockSignedPackage {
        version: String,
        notes: Option<String>,
        chunks: Vec<usize>,
        total_bytes: Option<u64>,
        install_result: Result<(), String>,
        install_calls: Arc<AtomicUsize>,
        payload_executed: Arc<AtomicBool>,
        events_ref: Option<Arc<Mutex<Vec<UpdateProgressEvent>>>>,
        stages_at_download_finish: Option<Arc<Mutex<Vec<String>>>>,
    }

    #[async_trait::async_trait]
    impl SignedUpdatePackage for MockSignedPackage {
        fn metadata(&self) -> SignedUpdateMetadata {
            SignedUpdateMetadata {
                version: self.version.clone(),
                notes: self.notes.clone(),
            }
        }

        async fn download_and_install(
            self: Box<Self>,
            mut on_chunk: ChunkProgressFn,
            on_download_finish: DownloadFinishFn,
        ) -> Result<(), String> {
            self.install_calls.fetch_add(1, Ordering::SeqCst);
            for chunk in &self.chunks {
                on_chunk(*chunk, self.total_bytes);
            }
            // Mirrors tauri_plugin_updater::Update::download_and_install:
            // on_download_finish fires right after HTTP body download, BEFORE signature verification & package execution.
            on_download_finish();
            if let (Some(events), Some(snapshot)) =
                (&self.events_ref, &self.stages_at_download_finish)
            {
                let stages = events
                    .lock()
                    .unwrap()
                    .iter()
                    .map(|e| e.stage.clone())
                    .collect::<Vec<_>>();
                *snapshot.lock().unwrap() = stages;
            }
            match self.install_result {
                Ok(()) => {
                    self.payload_executed.store(true, Ordering::SeqCst);
                    Ok(())
                }
                Err(err) => Err(err),
            }
        }
    }

    struct MockUpdaterBackend {
        current_version: String,
        configured: bool,
        behavior: MockCheckBehavior,
        check_calls: Arc<AtomicUsize>,
        install_calls: Arc<AtomicUsize>,
        payload_executed: Arc<AtomicBool>,
        events_ref: Option<Arc<Mutex<Vec<UpdateProgressEvent>>>>,
        stages_at_download_finish: Option<Arc<Mutex<Vec<String>>>>,
    }

    impl MockUpdaterBackend {
        fn new(configured: bool, behavior: MockCheckBehavior) -> Self {
            Self {
                current_version: "0.6.0".to_string(),
                configured,
                behavior,
                check_calls: Arc::new(AtomicUsize::new(0)),
                install_calls: Arc::new(AtomicUsize::new(0)),
                payload_executed: Arc::new(AtomicBool::new(false)),
                events_ref: None,
                stages_at_download_finish: None,
            }
        }
    }

    #[async_trait::async_trait]
    impl SignedUpdaterBackend for MockUpdaterBackend {
        fn current_version(&self) -> String {
            self.current_version.clone()
        }

        fn is_configured(&self) -> bool {
            self.configured
        }

        async fn check_signed_update(
            &self,
        ) -> Result<Option<Box<dyn SignedUpdatePackage>>, SignedUpdaterCheckError> {
            self.check_calls.fetch_add(1, Ordering::SeqCst);
            match &self.behavior {
                MockCheckBehavior::PluginUnavailable(msg) => {
                    Err(SignedUpdaterCheckError::PluginUnavailable(msg.clone()))
                }
                MockCheckBehavior::CheckFailed(msg) => {
                    Err(SignedUpdaterCheckError::CheckFailed(msg.clone()))
                }
                MockCheckBehavior::UpToDate => Ok(None),
                MockCheckBehavior::Available {
                    version,
                    notes,
                    chunks,
                    total_bytes,
                    install_result,
                } => Ok(Some(Box::new(MockSignedPackage {
                    version: version.clone(),
                    notes: notes.clone(),
                    chunks: chunks.clone(),
                    total_bytes: *total_bytes,
                    install_result: install_result.clone(),
                    install_calls: Arc::clone(&self.install_calls),
                    payload_executed: Arc::clone(&self.payload_executed),
                    events_ref: self.events_ref.clone(),
                    stages_at_download_finish: self.stages_at_download_finish.clone(),
                }))),
            }
        }
    }

    async fn mount_mock_github_release_server() -> MockServer {
        let server = MockServer::start().await;
        let download_url = format!("{}/download/KnowStar_0.6.1_x64-setup.exe", server.uri());
        let dmg_url = format!("{}/download/KnowStar_0.6.1_aarch64.dmg", server.uri());
        let deb_url = format!("{}/download/KnowStar_0.6.1_amd64.deb", server.uri());

        Mock::given(method("GET"))
            .and(path("/releases/latest"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "tag_name": "v0.6.1",
                "html_url": "https://github.com/untrusted-fork/Knowstar/releases/tag/v0.6.1",
                "body": "- Signed-only in-app update channel",
                "draft": false,
                "prerelease": false,
                "assets": [
                    {
                        "name": "KnowStar_0.6.1_x64-setup.exe",
                        "browser_download_url": download_url,
                        "size": 128
                    },
                    {
                        "name": "KnowStar_0.6.1_aarch64.dmg",
                        "browser_download_url": dmg_url,
                        "size": 128
                    },
                    {
                        "name": "KnowStar_0.6.1_amd64.deb",
                        "browser_download_url": deb_url,
                        "size": 128
                    }
                ]
            })))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;

        server
    }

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
                size: 120,
            },
            GitHubReleaseAsset {
                name: "KnowStar_0.3.4_x64-setup.exe".to_string(),
                size: 1000,
            },
            GitHubReleaseAsset {
                name: "KnowStar_0.3.4_aarch64.dmg".to_string(),
                size: 2000,
            },
            GitHubReleaseAsset {
                name: "KnowStar_0.3.4_amd64.deb".to_string(),
                size: 3000,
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
    }

    #[tokio::test]
    async fn unconfigured_mode_displays_pinned_github_metadata_and_blocks_direct_install_ipc() {
        let server = mount_mock_github_release_server().await;
        let api_url = format!("{}/releases/latest", server.uri());

        // Row 1 (check): unconfigured build may display GitHub version/notes metadata,
        // but MUST pin release_url to the fixed KnowStar Releases page.
        let backend = MockUpdaterBackend::new(false, MockCheckBehavior::UpToDate);
        let check_res = check_for_updates_with_backend(&backend, &api_url)
            .await
            .unwrap();
        assert_eq!(check_res.status, "available");
        assert_eq!(check_res.latest_version.as_deref(), Some("0.6.1"));
        assert_eq!(check_res.update_mode.as_deref(), Some("github_release"));
        assert_eq!(
            check_res.release_url.as_deref(),
            Some(GITHUB_RELEASES_PAGE_URL),
            "check_for_updates must always pin GITHUB_RELEASES_PAGE_URL instead of echoing payload html_url"
        );
        assert_eq!(backend.check_calls.load(Ordering::SeqCst), 0);

        // Row 1 (direct install IPC): unconfigured build MUST NOT query GitHub, download, or spawn anything.
        let events = Arc::new(Mutex::new(Vec::new()));
        let events_sink = Arc::clone(&events);
        let install_res = install_update_with_backend(&backend, move |ev| {
            events_sink.lock().unwrap().push(ev);
        })
        .await
        .unwrap();

        assert_eq!(
            install_res.status, "unconfigured",
            "direct install_update IPC without configured signed updater must reject as unconfigured"
        );
        assert_eq!(
            install_res.release_url.as_deref(),
            Some(GITHUB_RELEASES_PAGE_URL)
        );
        assert!(install_res.installer_path.is_none());
        assert_eq!(backend.check_calls.load(Ordering::SeqCst), 0);
        assert_eq!(backend.install_calls.load(Ordering::SeqCst), 0);
        assert!(events.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn plugin_unavailable_returns_distinguishable_error_without_github_fallback() {
        let server = mount_mock_github_release_server().await;
        let api_url = format!("{}/releases/latest", server.uri());

        let backend = MockUpdaterBackend::new(
            true,
            MockCheckBehavior::PluginUnavailable(
                "Signed Tauri updater plugin is not registered".to_string(),
            ),
        );

        let check_res = check_for_updates_with_backend(&backend, &api_url)
            .await
            .unwrap();
        assert_eq!(check_res.status, "error");
        assert_eq!(check_res.update_mode.as_deref(), Some("tauri_updater"));
        assert_eq!(
            check_res.release_url.as_deref(),
            Some(GITHUB_RELEASES_PAGE_URL)
        );
        assert!(
            check_res
                .message
                .as_deref()
                .is_some_and(|m| m.contains("not registered"))
        );

        let install_res = install_update_with_backend(&backend, |_| {}).await.unwrap();
        assert_eq!(install_res.status, "error");
        assert_eq!(install_res.update_mode.as_deref(), Some("tauri_updater"));
        assert!(
            install_res
                .message
                .as_deref()
                .is_some_and(|m| m.contains("not registered"))
        );
        assert!(
            server.received_requests().await.unwrap().is_empty(),
            "plugin-unavailable signed updater must never fall back to GitHub Releases"
        );
    }

    #[tokio::test]
    async fn check_or_signature_failures_keep_distinguishable_errors_with_zero_fallback_and_zero_false_success() {
        let server = mount_mock_github_release_server().await;
        let api_url = format!("{}/releases/latest", server.uri());

        // 1) Check failure / missing .sig in manifest
        let missing_sig_backend = MockUpdaterBackend::new(
            true,
            MockCheckBehavior::CheckFailed(
                "missing signature field in updater manifest".to_string(),
            ),
        );
        let check_err = check_for_updates_with_backend(&missing_sig_backend, &api_url)
            .await
            .unwrap();
        assert_eq!(check_err.status, "error");
        assert_eq!(check_err.update_mode.as_deref(), Some("tauri_updater"));
        assert!(
            check_err
                .message
                .as_deref()
                .is_some_and(|m| m.contains("missing signature"))
        );

        let install_check_err = install_update_with_backend(&missing_sig_backend, |_| {})
            .await
            .unwrap();
        assert_eq!(install_check_err.status, "error");
        assert_eq!(
            install_check_err.update_mode.as_deref(),
            Some("tauri_updater")
        );

        // 2) Bad signature AFTER download finishes (on_download_finish runs before verification fails!)
        let events = Arc::new(Mutex::new(Vec::new()));
        let stages_at_finish = Arc::new(Mutex::new(Vec::new()));
        let mut bad_sig_backend = MockUpdaterBackend::new(
            true,
            MockCheckBehavior::Available {
                version: "0.6.1".to_string(),
                notes: Some("Security release".to_string()),
                chunks: vec![256, 256],
                total_bytes: Some(512),
                install_result: Err(
                    "signature verification failed: invalid minisign signature".to_string()
                ),
            },
        );
        bad_sig_backend.events_ref = Some(Arc::clone(&events));
        bad_sig_backend.stages_at_download_finish = Some(Arc::clone(&stages_at_finish));

        let events_sink = Arc::clone(&events);
        let bad_sig_res = install_update_with_backend(&bad_sig_backend, move |ev| {
            events_sink.lock().unwrap().push(ev);
        })
        .await
        .unwrap();

        assert_eq!(bad_sig_res.status, "error");
        assert_eq!(bad_sig_res.update_mode.as_deref(), Some("tauri_updater"));
        assert!(
            bad_sig_res
                .message
                .as_deref()
                .is_some_and(|m| m.contains("signature verification failed"))
        );
        assert!(
            !bad_sig_backend.payload_executed.load(Ordering::SeqCst),
            "downloaded file must never execute when signature verification fails"
        );
        let recorded_events = events.lock().unwrap().clone();
        assert!(
            recorded_events.iter().any(|e| e.stage == "verifying"),
            "on_download_finish must emit stage='verifying', got: {recorded_events:?}"
        );
        assert!(
            !recorded_events.iter().any(|e| e.stage == "installed"),
            "must NEVER emit premature stage='installed' before signature verification succeeds"
        );

        // 3) Package installation error after verification
        let install_fail_backend = MockUpdaterBackend::new(
            true,
            MockCheckBehavior::Available {
                version: "0.6.1".to_string(),
                notes: None,
                chunks: vec![128],
                total_bytes: Some(128),
                install_result: Err("installer exited with non-zero code 1".to_string()),
            },
        );
        let install_fail_events = Arc::new(Mutex::new(Vec::new()));
        let install_fail_sink = Arc::clone(&install_fail_events);
        let install_fail_res =
            install_update_with_backend(&install_fail_backend, move |ev| {
                install_fail_sink.lock().unwrap().push(ev);
            })
            .await
            .unwrap();
        assert_eq!(install_fail_res.status, "error");
        assert_eq!(
            install_fail_res.update_mode.as_deref(),
            Some("tauri_updater")
        );
        assert!(
            !install_fail_events
                .lock()
                .unwrap()
                .iter()
                .any(|e| e.stage == "installed")
        );

        assert!(
            server.received_requests().await.unwrap().is_empty(),
            "signed check/verification/install failures must have zero second install path to GitHub"
        );
    }

    #[tokio::test]
    async fn valid_signed_update_uses_tauri_plugin_once_and_emits_installed_only_after_ok() {
        let server = mount_mock_github_release_server().await;
        let api_url = format!("{}/releases/latest", server.uri());

        let events = Arc::new(Mutex::new(Vec::new()));
        let stages_at_finish = Arc::new(Mutex::new(Vec::new()));
        let mut backend = MockUpdaterBackend::new(
            true,
            MockCheckBehavior::Available {
                version: "0.6.1".to_string(),
                notes: Some("Verified signed update".to_string()),
                chunks: vec![512, 512],
                total_bytes: Some(1024),
                install_result: Ok(()),
            },
        );
        backend.events_ref = Some(Arc::clone(&events));
        backend.stages_at_download_finish = Some(Arc::clone(&stages_at_finish));

        let events_sink = Arc::clone(&events);
        let res = install_update_with_backend(&backend, move |ev| {
            events_sink.lock().unwrap().push(ev);
        })
        .await
        .unwrap();

        assert_eq!(res.status, "installed");
        assert_eq!(res.latest_version.as_deref(), Some("0.6.1"));
        assert_eq!(res.update_mode.as_deref(), Some("tauri_updater"));
        assert_eq!(backend.check_calls.load(Ordering::SeqCst), 1);
        assert_eq!(backend.install_calls.load(Ordering::SeqCst), 1);
        assert!(server.received_requests().await.unwrap().is_empty());

        let finish_stages = stages_at_finish.lock().unwrap().clone();
        assert_eq!(
            finish_stages,
            vec!["checking", "downloading", "downloading", "verifying"],
            "at on_download_finish time, stage must be 'verifying' and not yet 'installed'"
        );

        let all_events = events.lock().unwrap().clone();
        assert_eq!(
            all_events.last(),
            Some(&UpdateProgressEvent {
                stage: "installed".to_string(),
                downloaded_bytes: 1024,
                total_bytes: Some(1024),
                percent: Some(100),
            })
        );

        // Up-to-date signed channel performs zero installation
        let up_to_date_backend = MockUpdaterBackend::new(true, MockCheckBehavior::UpToDate);
        let up_check = check_for_updates_with_backend(&up_to_date_backend, &api_url)
            .await
            .unwrap();
        assert_eq!(up_check.status, "up_to_date");
        assert_eq!(up_check.update_mode.as_deref(), Some("tauri_updater"));

        let up_install = install_update_with_backend(&up_to_date_backend, |_| {})
            .await
            .unwrap();
        assert_eq!(up_install.status, "up_to_date");
        assert_eq!(up_to_date_backend.install_calls.load(Ordering::SeqCst), 0);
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
        let mut lite_signed_cfg = lite_cfg.clone();
        let parsed_lite_unsigned: tauri::Config = serde_json::from_value(lite_cfg)
            .expect("merged Lite release config must deserialize cleanly as tauri::Config");
        assert!(
            !has_updater_config(&parsed_lite_unsigned),
            "Lite release without signing secrets must remain unconfigured and bootable"
        );

        // Simulate release.yml conditional tauri.updater.conf.json overlay for signed Lite builds
        let updater_overlay = serde_json::json!({
            "bundle": { "createUpdaterArtifacts": true },
            "plugins": {
                "updater": {
                    "pubkey": "dW50cnVzdGVkIGNvbW1lbnQ6IG1vY2sgbWluaXNpZ24gcHVia2V5",
                    "endpoints": [
                        "https://github.com/zhaoxc857/Knowstar/releases/latest/download/latest.json"
                    ]
                }
            }
        });
        rfc7396_merge(&mut lite_signed_cfg, &updater_overlay);
        assert_eq!(
            lite_signed_cfg["bundle"]["createUpdaterArtifacts"].as_bool(),
            Some(true)
        );
        let parsed_lite_signed: tauri::Config = serde_json::from_value(lite_signed_cfg)
            .expect("signed Lite release config must deserialize cleanly as tauri::Config");
        assert!(has_updater_config(&parsed_lite_signed));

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
        let parsed_full: tauri::Config = serde_json::from_value(full_cfg)
            .expect("merged Full release config must deserialize cleanly as tauri::Config");
        assert!(
            !has_updater_config(&parsed_full),
            "Full variant must remain on manual GitHub Release assets without signed updater overlay"
        );

        let release_yml = include_str!("../../../../.github/workflows/release.yml");
        assert!(release_yml.contains(
            r#"if [ "$BUNDLE_VARIANT" = "lite" ] && [ "$HAS_UPDATER_KEY" = true ] && [ -n "${TAURI_UPDATER_PUBKEY:-}" ]; then"#
        ));
        assert!(
            release_yml.contains("uploadUpdaterJson: false")
                && release_yml.contains("uploadUpdaterSignatures: true")
                && release_yml.contains(r#"if [[ "$BUNDLE_MODE" != full && "$SIGNED_UPDATER" == true ]]; then"#)
                && release_yml.contains("python3 scripts/build_update_manifest.py")
                && release_yml.contains(r#"gh release upload "$TAG_NAME" "$ASSETS_DIR/latest.json""#)
        );
    }
}
