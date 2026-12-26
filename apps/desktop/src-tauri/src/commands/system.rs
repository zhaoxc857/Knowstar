use std::sync::Arc;
use std::time::Instant;

use serde::Serialize;
use tauri::State;
use tauri::ipc::Channel;
use tauri_plugin_opener::OpenerExt;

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

// Keep WebView creation off the main event loop on Windows. Only this fixed
// local page can be opened, and the mini window may only dismiss itself.
#[tauri::command]
pub async fn pomodoro_window_set_visible(
    window: tauri::WebviewWindow,
    visible: bool,
) -> AppResult<()> {
    use tauri::Manager;
    static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    const LABEL: &str = "pomodoro";
    const WIDTH: f64 = 300.0;
    const HEIGHT: f64 = 110.0;
    let _guard = SERIAL.lock().await;
    if window.label() != "main" && (visible || window.label() != LABEL) {
        return Err(AppError::invalid_input("Unexpected timer window"));
    }
    let app = window.app_handle();
    let fail = |err: tauri::Error| AppError::unknown(format!("Pomodoro window: {err}"));
    if !visible {
        if let Some(timer) = app.get_webview_window(LABEL) {
            timer.destroy().map_err(fail)?;
        }
        return Ok(());
    }
    let timer = match app.get_webview_window(LABEL) {
        Some(existing) => existing,
        None => {
            let timer = tauri::WebviewWindowBuilder::new(
                app,
                LABEL,
                tauri::WebviewUrl::App("index.html".into()),
            )
            .title("KnowStar · Pomodoro")
            .inner_size(WIDTH, HEIGHT)
            .decorations(false)
            .resizable(false)
            .maximizable(false)
            .minimizable(false)
            .skip_taskbar(true)
            .always_on_top(true)
            .visible(false)
            .build()
            .map_err(fail)?;
            // Use the monitor containing the workspace, including its DPI and
            // taskbar insets. Reopening an existing clock keeps its position.
            if let Ok(Some(monitor)) = window.current_monitor() {
                let area = monitor.work_area();
                let scale = monitor.scale_factor();
                let x = (area.size.width as f64 - (WIDTH + 20.0) * scale).max(0.0);
                let y = (area.size.height as f64 - HEIGHT * scale).clamp(0.0, 72.0 * scale);
                let _ = timer.set_position(tauri::PhysicalPosition::new(
                    area.position.x + x.round() as i32,
                    area.position.y + y.round() as i32,
                ));
            }
            timer
        }
    };
    if app.get_webview_window("main").is_none() {
        let _ = timer.destroy();
        return Err(AppError::cancelled("Workspace closed"));
    }
    let _ = timer.unminimize();
    if let Err(err) = timer.show() {
        let _ = timer.destroy();
        return Err(fail(err));
    }
    let _ = timer.set_focus();
    Ok(())
}

#[tauri::command]
pub fn settings_get(state: State<'_, Arc<AppState>>) -> AppResult<AppSettings> {
    let conn = state.db_read()?;
    settings::get_settings(&conn)
}

#[tauri::command]
pub fn settings_set(state: State<'_, Arc<AppState>>, settings: AppSettings) -> AppResult<()> {
    let conn = state.db_write()?;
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
    let conn = state.db_write()?;
    appearance::set_appearance(&conn, &appearance)
}

#[tauri::command]
pub async fn wallpaper_list(state: State<'_, Arc<AppState>>) -> AppResult<Vec<WallpaperRecord>> {
    let lease = state.begin_workspace_lease()?;
    let st = Arc::clone(state.inner());
    tokio::task::spawn_blocking(move || {
        lease.scope_sync(|| appearance::wallpaper_list_from_state(&st))
    })
    .await
    .map_err(|e| AppError::unknown(format!("Wallpaper list task failed: {e}")))?
}

#[tauri::command]
pub async fn wallpaper_import(
    state: State<'_, Arc<AppState>>,
    path: String,
) -> AppResult<WallpaperRecord> {
    let lease = state.begin_workspace_lease()?;
    let st = Arc::clone(state.inner());
    tokio::task::spawn_blocking(move || {
        lease.scope_sync(|| appearance::wallpaper_import_from_state(&st, &path))
    })
    .await
    .map_err(|e| AppError::unknown(format!("Wallpaper import task failed: {e}")))?
}

#[tauri::command]
pub async fn wallpaper_delete(state: State<'_, Arc<AppState>>, id: String) -> AppResult<()> {
    let lease = state.begin_workspace_lease()?;
    let st = Arc::clone(state.inner());
    tokio::task::spawn_blocking(move || {
        lease.scope_sync(|| appearance::wallpaper_delete_from_state(&st, &id))
    })
    .await
    .map_err(|e| AppError::unknown(format!("Wallpaper delete task failed: {e}")))?
}

#[tauri::command]
pub async fn wallpaper_read_bytes(
    state: State<'_, Arc<AppState>>,
    id: String,
) -> AppResult<tauri::ipc::Response> {
    let lease = state.begin_workspace_lease()?;
    let st = Arc::clone(state.inner());
    let bytes = tokio::task::spawn_blocking(move || {
        lease.scope_sync(|| appearance::wallpaper_read_bytes_from_state(&st, &id))
    })
    .await
    .map_err(|e| AppError::unknown(format!("Wallpaper read task failed: {e}")))??;
    Ok(tauri::ipc::Response::new(bytes))
}

#[tauri::command]
pub async fn wallpaper_engine_scan(
    state: State<'_, Arc<AppState>>,
    custom_dir: Option<String>,
) -> AppResult<WallpaperEngineScanResult> {
    let lease = state.begin_workspace_lease()?;
    let st = Arc::clone(state.inner());
    tokio::task::spawn_blocking(move || {
        lease.scope_sync(|| appearance::wallpaper_engine_scan_from_state(&st, custom_dir.as_deref()))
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
    let conn = state.db_write()?;
    providers::upsert_provider(&conn, state.secrets.as_ref(), input)
}

#[tauri::command]
pub async fn chatgpt_sign_in(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    id: Option<String>,
) -> AppResult<ProviderView> {
    let _lease = state.begin_workspace_lease()?;
    crate::chatgpt::sign_in(&app, state.inner(), id).await
}

#[tauri::command]
pub fn chatgpt_cancel_login() -> AppResult<()> {
    crate::chatgpt::cancel()
}

#[tauri::command]
pub async fn chatgpt_sign_out(state: State<'_, Arc<AppState>>, id: String) -> AppResult<()> {
    let _lease = state.begin_workspace_lease()?;
    crate::chatgpt::disconnect(state.inner(), &id, false).await
}

#[tauri::command]
pub fn chatgpt_manage_usage(app: tauri::AppHandle) -> AppResult<()> {
    app.opener().open_url("https://chatgpt.com/settings/usage", None::<String>)
        .map_err(|_| AppError::new("chatgpt_browser", "Unable to open ChatGPT usage settings"))
}

#[tauri::command]
pub async fn provider_delete(state: State<'_, Arc<AppState>>, id: String) -> AppResult<()> {
    let _lease = state.begin_workspace_lease()?;
    let subscription = {
        let conn = state.db_read()?;
        providers::is_chatgpt(&conn, &id)?
    };
    if subscription {
        return crate::chatgpt::disconnect(state.inner(), &id, true).await;
    }
    let conn = state.db_write()?;
    providers::delete_provider(&conn, state.secrets.as_ref(), &id)
}

#[tauri::command]
pub async fn provider_test(state: State<'_, Arc<AppState>>, id: String) -> AppResult<TestResult> {
    let (cfg, caps) = {
        let conn = state.db_read()?;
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
    let _lease = state.begin_workspace_lease()?;
    let subscription = {
        let conn = state.db_read()?;
        providers::is_chatgpt(&conn, &id)?
    };
    if subscription {
        return crate::chatgpt::fetch_catalog(state.inner(), &id).await;
    }
    let (cfg, caps) = {
        let conn = state.db_read()?;
        let cfg = providers::get_provider_config(&conn, state.secrets.as_ref(), &id)?;
        let caps = providers::load_model_caps_map(&conn, &id)?;
        (cfg, caps)
    };
    let provider = state.llm.provider_for(&cfg, caps);
    let models = provider.list_models().await?;
    let model_ids: Vec<String> = models.into_iter().map(|m| m.id).collect();
    let mut conn = state.db_write()?;
    providers::save_fetched_models(&mut conn, &id, &model_ids)
}

#[tauri::command]
pub fn provider_set_model_caps(
    state: State<'_, Arc<AppState>>,
    provider_id: String,
    model_id: String,
    caps: ModelCaps,
) -> AppResult<()> {
    let conn = state.db_write()?;
    providers::set_model_caps(&conn, &provider_id, &model_id, &caps)
}

#[tauri::command]
pub async fn sidecar_ping(state: State<'_, Arc<AppState>>) -> AppResult<SidecarInfo> {
    let mut info = state.sidecar.ping().await?;
    // Only the running worker can report which embedding weights it can see.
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
        let conn = state.db_read()?;
        providers::get_provider_config(&conn, state.secrets.as_ref(), &id)?
    };
    if matches!(
        cfg.kind,
        ProviderKind::Anthropic | ProviderKind::Gemini | ProviderKind::Local | ProviderKind::Chatgpt
    ) {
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
    _state: State<'_, Arc<AppState>>,
    on_event: Channel<updater::UpdateProgressEvent>,
) -> AppResult<UpdateCheckResult> {
    updater::install_update(&app, move |ev| {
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
