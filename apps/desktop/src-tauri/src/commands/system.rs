use std::sync::Arc;
use std::time::Instant;

use serde::Serialize;
use tauri::State;
use tauri::ipc::Channel;

use crate::appearance::{
    self, AppearanceSettings, WallpaperEngineScanResult, WallpaperRecord,
};
use crate::diagnostics::{self, DiagnosticsExportResult};
use crate::error::{AppError, AppResult};
use crate::home_summary::{self, HomeDashboardSummary};
use crate::llm::openai_compat::{self, DeepSeekBalance};
use crate::llm::{ModelCaps, ModelInfo};
use crate::providers::{self, ProviderInput, ProviderKind, ProviderView, TestResult, UsageSummary};
use crate::settings::{self, AppSettings};
use crate::sidecar::{ModelDownloadResult, SidecarInfo, SidecarProgress};
use crate::state::AppState;
use crate::updater::{self, UpdateCheckResult};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    pub version: String,
    pub data_dir: String,
}

#[tauri::command]
pub fn app_info(state: State<'_, Arc<AppState>>) -> AppInfo {
    AppInfo {
        version: state.app_version.clone(),
        data_dir: state.data_dir.to_string_lossy().into_owned(),
    }
}

#[tauri::command]
pub fn settings_get(state: State<'_, Arc<AppState>>) -> AppResult<AppSettings> {
    let conn = state.db_read()?;
    settings::get_settings(&conn)
}

#[tauri::command]
pub fn settings_set(state: State<'_, Arc<AppState>>, settings: AppSettings) -> AppResult<()> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    settings::set_settings(&conn, &settings)
}

#[tauri::command]
pub fn appearance_get(state: State<'_, Arc<AppState>>) -> AppResult<AppearanceSettings> {
    let conn = state.db_read()?;
    appearance::get_appearance(&conn)
}

#[tauri::command]
pub fn appearance_set(
    state: State<'_, Arc<AppState>>,
    appearance: AppearanceSettings,
) -> AppResult<AppearanceSettings> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    appearance::set_appearance(&conn, &appearance)
}

#[tauri::command]
pub async fn wallpaper_list(state: State<'_, Arc<AppState>>) -> AppResult<Vec<WallpaperRecord>> {
    let st = Arc::clone(state.inner());
    tokio::task::spawn_blocking(move || appearance::wallpaper_list_from_state(&st))
        .await
        .map_err(|e| AppError::unknown(format!("Wallpaper list task failed: {e}")))?
}

#[tauri::command]
pub async fn wallpaper_import(
    state: State<'_, Arc<AppState>>,
    path: String,
) -> AppResult<WallpaperRecord> {
    let st = Arc::clone(state.inner());
    tokio::task::spawn_blocking(move || appearance::wallpaper_import_from_state(&st, &path))
        .await
        .map_err(|e| AppError::unknown(format!("Wallpaper import task failed: {e}")))?
}

#[tauri::command]
pub async fn wallpaper_delete(state: State<'_, Arc<AppState>>, id: String) -> AppResult<()> {
    let st = Arc::clone(state.inner());
    tokio::task::spawn_blocking(move || appearance::wallpaper_delete_from_state(&st, &id))
        .await
        .map_err(|e| AppError::unknown(format!("Wallpaper delete task failed: {e}")))?
}

#[tauri::command]
pub async fn wallpaper_read_bytes(
    state: State<'_, Arc<AppState>>,
    id: String,
) -> AppResult<tauri::ipc::Response> {
    let st = Arc::clone(state.inner());
    let bytes = tokio::task::spawn_blocking(move || appearance::wallpaper_read_bytes_from_state(&st, &id))
        .await
        .map_err(|e| AppError::unknown(format!("Wallpaper read task failed: {e}")))??;
    Ok(tauri::ipc::Response::new(bytes))
}

#[tauri::command]
pub async fn wallpaper_engine_scan(
    state: State<'_, Arc<AppState>>,
    custom_dir: Option<String>,
) -> AppResult<WallpaperEngineScanResult> {
    let st = Arc::clone(state.inner());
    tokio::task::spawn_blocking(move || {
        appearance::wallpaper_engine_scan_from_state(&st, custom_dir.as_deref())
    })
    .await
    .map_err(|e| AppError::unknown(format!("Wallpaper Engine scan task failed: {e}")))?
}

#[tauri::command]
pub fn providers_list(state: State<'_, Arc<AppState>>) -> AppResult<Vec<ProviderView>> {
    let conn = state.db_read()?;
    providers::list_providers(&conn, state.secrets.as_ref())
}

#[tauri::command]
pub fn provider_upsert(
    state: State<'_, Arc<AppState>>,
    input: ProviderInput,
) -> AppResult<ProviderView> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    providers::upsert_provider(&conn, state.secrets.as_ref(), input)
}

#[tauri::command]
pub fn provider_delete(state: State<'_, Arc<AppState>>, id: String) -> AppResult<()> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    providers::delete_provider(&conn, state.secrets.as_ref(), &id)
}

#[tauri::command]
pub async fn provider_test(state: State<'_, Arc<AppState>>, id: String) -> AppResult<TestResult> {
    let (cfg, caps) = {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        let cfg = providers::get_provider_config(&conn, state.secrets.as_ref(), &id)?;
        let caps = providers::load_model_caps_map(&conn, &id)?;
        (cfg, caps)
    };
    let provider = state.llm.provider_for(&cfg, caps);
    let start = Instant::now();
    let models = provider.list_models().await?;
    Ok(TestResult {
        latency_ms: start.elapsed().as_millis() as u64,
        model_count: models.len(),
    })
}

#[tauri::command]
pub async fn provider_fetch_models(
    state: State<'_, Arc<AppState>>,
    id: String,
) -> AppResult<Vec<ModelInfo>> {
    let (cfg, caps) = {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        let cfg = providers::get_provider_config(&conn, state.secrets.as_ref(), &id)?;
        let caps = providers::load_model_caps_map(&conn, &id)?;
        (cfg, caps)
    };
    let provider = state.llm.provider_for(&cfg, caps);
    let models = provider.list_models().await?;
    let model_ids: Vec<String> = models.into_iter().map(|m| m.id).collect();
    let mut conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    providers::save_fetched_models(&mut conn, &id, &model_ids)
}

#[tauri::command]
pub fn provider_set_model_caps(
    state: State<'_, Arc<AppState>>,
    provider_id: String,
    model_id: String,
    caps: ModelCaps,
) -> AppResult<()> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    providers::set_model_caps(&conn, &provider_id, &model_id, &caps)
}

#[tauri::command]
pub async fn sidecar_ping(state: State<'_, Arc<AppState>>) -> AppResult<SidecarInfo> {
    let mut info = state.sidecar.ping().await?;
    let rust_bge_ready =
        crate::binaries::models::bge_m3_ready(&state.data_dir, state.resource_dir.as_deref());
    info.bge_m3_ready = Some(info.bge_m3_ready.unwrap_or(false) || rust_bge_ready);
    info.rapidocr_ready = Some(crate::ocr::is_ocr_ready(state.inner()));
    Ok(info)
}

#[tauri::command]
pub async fn sidecar_download_models(
    state: State<'_, Arc<AppState>>,
    only: Option<String>,
    force: Option<bool>,
    on_event: Channel<SidecarProgress>,
) -> AppResult<ModelDownloadResult> {
    let job = crate::binaries::register_download_job(crate::binaries::JOB_MODELS);
    let ocr_ready = crate::ocr::is_ocr_ready(state.inner());
    crate::binaries::models::download_bge_m3_models(
        &state.data_dir,
        only.as_deref(),
        force.unwrap_or(false),
        ocr_ready,
        job.token(),
        move |ev| {
            let _ = on_event.send(ev);
        },
    )
    .await
}

#[tauri::command]
pub fn usage_summary(
    state: State<'_, Arc<AppState>>,
    since_ms: Option<i64>,
) -> AppResult<UsageSummary> {
    let conn = state.db_read()?;
    providers::get_usage_summary(&conn, since_ms)
}

#[tauri::command]
pub async fn provider_balance(
    state: State<'_, Arc<AppState>>,
    id: String,
) -> AppResult<DeepSeekBalance> {
    let cfg = {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        providers::get_provider_config(&conn, state.secrets.as_ref(), &id)?
    };
    if matches!(cfg.kind, ProviderKind::Anthropic | ProviderKind::Gemini) {
        return Err(AppError::invalid_input(
            "Balance check is only supported for DeepSeek providers",
        ));
    }
    openai_compat::fetch_deepseek_balance_via_transport(
        state.llm.transport().as_ref(),
        state.llm.retry_config(),
        &cfg.base_url,
        &cfg.api_key,
    )
    .await
}

// M6-B: Diagnostics & Updater

#[tauri::command]
pub async fn diagnostics_export_bundle(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    output_path: String,
) -> AppResult<DiagnosticsExportResult> {
    diagnostics::export_diagnostics_bundle(&app, state.inner(), &output_path).await
}

#[tauri::command]
pub async fn app_check_update(
    app: tauri::AppHandle,
    _state: State<'_, Arc<AppState>>,
) -> AppResult<UpdateCheckResult> {
    updater::check_for_updates(&app).await
}

#[tauri::command]
pub async fn app_install_update(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    on_event: Channel<updater::UpdateProgressEvent>,
) -> AppResult<UpdateCheckResult> {
    let updates_dir = state.data_dir.join("updates");
    updater::install_update(&app, &updates_dir, move |ev| {
        let _ = on_event.send(ev);
    })
    .await
}

#[tauri::command]
pub fn app_restart(app: tauri::AppHandle) -> AppResult<()> {
    app.restart();
}

// === P0-3 Home Summary & Spotlight ===

#[tauri::command]
pub fn home_dashboard_summary(
    state: State<'_, Arc<AppState>>,
    recent_limit: Option<usize>,
) -> AppResult<HomeDashboardSummary> {
    let conn = state.db_read()?;
    home_summary::home_dashboard_summary(&conn, recent_limit)
}
