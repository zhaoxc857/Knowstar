use std::sync::Arc;
use std::time::Instant;

use serde::Serialize;
use tauri::State;
use tauri::ipc::Channel;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::appearance::{
    self, AppearanceSettings, WallpaperEngineScanResult, WallpaperRecord,
};
use crate::diagnostics::{self, DiagnosticsExportResult};
use crate::error::{AppError, AppResult};
use crate::home_summary::{self, HomeDashboardSummary};
use crate::llm::openai_compat::{self, DeepSeekBalance};
use crate::llm::{ChatEvent, ChatMessage, ChatStreamRequest, ModelCaps, ModelInfo};
use crate::providers::{self, ProviderInput, ProviderKind, ProviderView, TestResult, UsageSummary};
use crate::settings::{self, AppSettings, ModelRole};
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
pub async fn chat_start(
    state: State<'_, Arc<AppState>>,
    role: ModelRole,
    messages: Vec<ChatMessage>,
    on_event: Channel<ChatEvent>,
) -> AppResult<String> {
    if messages.is_empty() {
        return Err(AppError::invalid_input("Messages cannot be empty"));
    }

    let (provider_id, model, cfg, caps) = {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        let app_settings = settings::get_settings(&conn)?;
        let model_ref = app_settings
            .roles
            .get(&role)
            .ok_or_else(|| AppError::role_not_configured(role.as_str()))?
            .clone();
        let cfg = providers::get_provider_config(
            &conn,
            state.secrets.as_ref(),
            &model_ref.provider_id,
        )?;
        let caps = providers::load_model_caps_map(&conn, &model_ref.provider_id)?;
        (model_ref.provider_id, model_ref.model, cfg, caps)
    };

    let stream_id = Uuid::now_v7().to_string();
    let cancel = CancellationToken::new();
    {
        let mut streams = state
            .streams
            .lock()
            .map_err(|_| AppError::unknown("Streams lock poisoned"))?;
        streams.insert(stream_id.clone(), cancel.clone());
    }

    let state_clone = Arc::clone(&state);
    let stream_id_clone = stream_id.clone();
    let provider = state.llm.provider_for(&cfg, caps);
    tokio::spawn(async move {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let on_event_forward = on_event.clone();
        let forward_task = tokio::spawn(async move {
            const FRAME_INTERVAL: std::time::Duration = std::time::Duration::from_millis(16);
            const FLUSH_BYTES_THRESHOLD: usize = 256;

            let mut emitted_first = false;
            let mut pending_delta = String::new();
            let mut pending_reasoning = String::new();
            let mut flush_deadline: Option<tokio::time::Instant> = None;

            let flush_pending = |on_ev: &Channel<ChatEvent>,
                                 p_reasoning: &mut String,
                                 p_delta: &mut String,
                                 deadline: &mut Option<tokio::time::Instant>| {
                if !p_reasoning.is_empty() {
                    let _ = on_ev.send(ChatEvent::Reasoning {
                        content: std::mem::take(p_reasoning),
                    });
                }
                if !p_delta.is_empty() {
                    let _ = on_ev.send(ChatEvent::Delta {
                        content: std::mem::take(p_delta),
                    });
                }
                *deadline = None;
            };

            loop {
                tokio::select! {
                    biased;
                    _ = async {
                        if let Some(dl) = flush_deadline {
                            tokio::time::sleep_until(dl).await;
                        }
                    }, if flush_deadline.is_some() => {
                        flush_pending(
                            &on_event_forward,
                            &mut pending_reasoning,
                            &mut pending_delta,
                            &mut flush_deadline,
                        );
                    }
                    maybe_ev = rx.recv() => {
                        match maybe_ev {
                            Some(ChatEvent::Delta { content }) => {
                                if content.is_empty() {
                                    continue;
                                }
                                if !emitted_first {
                                    emitted_first = true;
                                    let _ = on_event_forward.send(ChatEvent::Delta { content });
                                } else {
                                    pending_delta.push_str(&content);
                                    if pending_delta.len() + pending_reasoning.len() >= FLUSH_BYTES_THRESHOLD {
                                        flush_pending(
                                            &on_event_forward,
                                            &mut pending_reasoning,
                                            &mut pending_delta,
                                            &mut flush_deadline,
                                        );
                                    } else if flush_deadline.is_none() {
                                        flush_deadline = Some(tokio::time::Instant::now() + FRAME_INTERVAL);
                                    }
                                }
                            }
                            Some(ChatEvent::Reasoning { content }) => {
                                if content.is_empty() {
                                    continue;
                                }
                                if !emitted_first {
                                    emitted_first = true;
                                    let _ = on_event_forward.send(ChatEvent::Reasoning { content });
                                } else {
                                    pending_reasoning.push_str(&content);
                                    if pending_delta.len() + pending_reasoning.len() >= FLUSH_BYTES_THRESHOLD {
                                        flush_pending(
                                            &on_event_forward,
                                            &mut pending_reasoning,
                                            &mut pending_delta,
                                            &mut flush_deadline,
                                        );
                                    } else if flush_deadline.is_none() {
                                        flush_deadline = Some(tokio::time::Instant::now() + FRAME_INTERVAL);
                                    }
                                }
                            }
                            Some(terminal @ (ChatEvent::Done { .. } | ChatEvent::Error { .. })) => {
                                flush_pending(
                                    &on_event_forward,
                                    &mut pending_reasoning,
                                    &mut pending_delta,
                                    &mut flush_deadline,
                                );
                                let _ = on_event_forward.send(terminal);
                            }
                            None => {
                                flush_pending(
                                    &on_event_forward,
                                    &mut pending_reasoning,
                                    &mut pending_delta,
                                    &mut flush_deadline,
                                );
                                break;
                            }
                        }
                    }
                }
            }
        });

        let result = provider
            .chat_stream(
                ChatStreamRequest {
                    model: model.clone(),
                    messages,
                    temperature: None,
                    max_tokens: None,
                },
                cancel,
                tx,
            )
            .await;

        let _ = forward_task.await;

        match result {
            Ok(Some(usage)) => {
                if let Ok(conn) = state_clone.db.lock()
                    && let Err(err) =
                        providers::record_usage(&conn, &provider_id, &model, role, &usage)
                {
                    log::warn!("Failed to record LLM usage: {err}");
                }
            }
            Ok(None) => {}
            Err(err) => {
                let _ = on_event.send(ChatEvent::Error {
                    code: err.code.to_string(),
                    message: err.message,
                });
            }
        }

        if let Ok(mut streams) = state_clone.streams.lock() {
            streams.remove(&stream_id_clone);
        }
    });

    Ok(stream_id)
}

#[tauri::command]
pub fn chat_cancel(state: State<'_, Arc<AppState>>, stream_id: String) -> AppResult<()> {
    let token = {
        let mut streams = state
            .streams
            .lock()
            .map_err(|_| AppError::unknown("Streams lock poisoned"))?;
        streams.remove(&stream_id)
    };
    if let Some(cancel) = token {
        cancel.cancel();
    }
    Ok(())
}

#[tauri::command]
pub async fn sidecar_ping(state: State<'_, Arc<AppState>>) -> AppResult<SidecarInfo> {
    state.sidecar.ping().await
}

#[tauri::command]
pub async fn sidecar_download_models(
    state: State<'_, Arc<AppState>>,
    only: Option<String>,
    force: Option<bool>,
    on_event: Channel<SidecarProgress>,
) -> AppResult<ModelDownloadResult> {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Some(ev) = rx.recv().await {
            let _ = on_event.send(ev);
        }
    });
    state
        .sidecar
        .download_models(only, force.unwrap_or(false), Some(tx))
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
