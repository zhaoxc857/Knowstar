use std::sync::Arc;
use std::time::Instant;

use serde::{Deserialize, Serialize};
use tauri::ipc::Channel;
use tauri::{Emitter, State};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::appearance::{
    self, AppearanceSettings, WallpaperEngineScanResult, WallpaperRecord,
};
use crate::diagnostics::{self, DiagnosticsExportResult};
use crate::error::{AppError, AppResult};
use crate::export::anki::{ExportAnkiRequest, ExportAnkiResult};
use crate::export::mindmap::{ExportMindmapRequest, ExportMindmapResult};
use crate::export::obsidian::{ObsidianPushRequest, ObsidianPushResult};
use crate::interactive::{
    self, CreateInteractiveArtifactInput, InteractiveRepairResult, InteractiveTemplateDetail,
    InteractiveTemplateView, SandboxRuntimeError, SaveInteractiveTemplateInput,
};
use crate::learning::{
    self, AttemptAppealRequest, AttemptView, CreateFlashcardInput, ExamImportResult,
    FlashcardView, KnowledgeGraph, MistakeCreateFromImageRequest, MistakeCreateFromImageResult,
    MistakeExportRequest, MistakeListFilter, MistakeUpdateStatusRequest, MistakeView,
    PlanDailyTaskView, PracticeGenerateRequest, PracticeImportExamRequest, PrereqCheckReport,
    QuestionListFilter, QuestionSubmitRequest, QuestionView, ReviewCardView, ReviewSubmitResult,
};
use crate::llm::openai_compat::{self, DeepSeekBalance};
use crate::llm::outline;
use crate::llm::{ChatEvent, ChatMessage, ChatStreamRequest, ModelCaps, ModelInfo};
use crate::materials::clipper::QuickClipInput;
use crate::materials::import::{import_material, reindex_material};
use crate::materials::obsidian_sync::{
    ObsidianVaultNoteEntry, ObsidianVaultSyncRequest, ObsidianVaultSyncResult,
};
use crate::materials::{
    self, Course, ImportEvent, Material, MaterialDetail, SectionNode, StudyPlan, StudyPlanInput,
};
use crate::providers::{self, ProviderInput, ProviderKind, ProviderView, TestResult, UsageSummary};
use crate::rag::search::{self, SearchHit};
use crate::research::{
    self, BatchPaperImportResult, BibImportInput, CitationExportInput, CitationExportResult,
    CitationGraphFetchInput, CitationGraphViewData, PaperCreateInput, PaperIngestEvent,
    PaperListFilter, PaperListResponse, PaperNoteUpsertInput, PaperNoteView, PaperSearchInput,
    PaperSearchResponse, PaperUpdateInput, PaperView, ResearchProjectInput, ResearchProjectView,
    S2ApiKeyStatus, ZoteroInspectResult, ZoteroPushInput, ZoteroPushResult, ZoteroScanInput,
};
use crate::settings::{self, AppSettings, ModelRole};
use crate::sidecar::{ModelDownloadResult, SidecarInfo, SidecarProgress};
use crate::skills::{
    self, SaveCustomSkillInput, SkillBatchBackupResult, SkillDetail, SkillImportMdOptions,
    SkillPackageExportResult, SkillPackageImportResult, SkillView,
};
use crate::state::AppState;
use crate::tasks::{
    self, ArtifactDetail, ArtifactSummary, CostEstimate, KnowledgePointView, ResolvedChunk,
    RunSkillRequest, TaskDetailView, TaskEmitter, TaskEvent, TaskView,
};
use crate::tutor::repo::{TutorSaveToNoteInput, save_tutor_to_note};
use crate::tutor::{
    self, CreateTutorSessionInput, TutorEmitter, TutorSendAck, TutorSendInput, TutorSession,
    TutorSessionDetail, TutorStreamEvent,
};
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
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    settings::get_settings(&conn)
}

#[tauri::command]
pub fn settings_set(state: State<'_, Arc<AppState>>, settings: AppSettings) -> AppResult<()> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    settings::set_settings(&conn, &settings)
}

#[tauri::command]
pub fn appearance_get(state: State<'_, Arc<AppState>>) -> AppResult<AppearanceSettings> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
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
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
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
pub fn course_list(
    state: State<'_, Arc<AppState>>,
    include_implicit: Option<bool>,
) -> AppResult<Vec<Course>> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    materials::course_list(&conn, include_implicit.unwrap_or(false))
}

#[tauri::command]
pub fn course_create(
    state: State<'_, Arc<AppState>>,
    title: String,
    description: Option<String>,
) -> AppResult<Course> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    materials::course_create(&conn, &title, description.as_deref())
}

#[tauri::command]
pub fn course_update(
    state: State<'_, Arc<AppState>>,
    id: String,
    title: String,
    description: Option<String>,
) -> AppResult<Course> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    materials::course_update(&conn, &id, &title, description.as_deref())
}

#[tauri::command]
pub fn course_delete(state: State<'_, Arc<AppState>>, id: String) -> AppResult<()> {
    let mut conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    materials::course_delete(&mut conn, &id)
}

#[tauri::command]
pub fn course_promote(
    state: State<'_, Arc<AppState>>,
    course_id: String,
    title: String,
    description: Option<String>,
) -> AppResult<Course> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    materials::course_promote(&conn, &course_id, &title, description.as_deref())
}

#[tauri::command]
pub async fn material_import(
    state: State<'_, Arc<AppState>>,
    path: String,
    course_id: Option<String>,
    enable_vision: Option<bool>,
    on_event: Channel<ImportEvent>,
) -> AppResult<Material> {
    import_material(
        state.inner(),
        path,
        course_id,
        enable_vision,
        move |ev| {
            let _ = on_event.send(ev);
        },
    )
    .await
}

#[tauri::command]
pub fn material_scan_paths(paths: Vec<String>) -> AppResult<Vec<String>> {
    materials::material_scan_paths(&paths)
}

#[tauri::command]
pub fn material_list(
    state: State<'_, Arc<AppState>>,
    course_id: Option<String>,
    only_implicit: Option<bool>,
) -> AppResult<Vec<Material>> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    materials::material_list(&conn, course_id.as_deref(), only_implicit.unwrap_or(false))
}

#[tauri::command]
pub fn material_get(state: State<'_, Arc<AppState>>, id: String) -> AppResult<MaterialDetail> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    materials::material_get(&conn, &id)
}

#[tauri::command]
pub fn material_delete(state: State<'_, Arc<AppState>>, id: String) -> AppResult<()> {
    let mut conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    materials::material_delete(&mut conn, &id)
}

#[tauri::command]
pub fn material_move_to_course(
    state: State<'_, Arc<AppState>>,
    material_id: String,
    target_course_id: String,
) -> AppResult<Material> {
    let mut conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    materials::material_move_to_course(&mut conn, &material_id, &target_course_id)
}

#[tauri::command]
pub async fn material_read_bytes(
    state: State<'_, Arc<AppState>>,
    id: String,
) -> AppResult<tauri::ipc::Response> {
    let st = Arc::clone(state.inner());
    let bytes = tokio::task::spawn_blocking(move || materials::material_read_bytes_from_state(&st, &id))
        .await
        .map_err(|e| AppError::unknown(format!("Material read task failed: {e}")))??;
    Ok(tauri::ipc::Response::new(bytes))
}

#[tauri::command]
pub async fn material_read_slide_image(
    state: State<'_, Arc<AppState>>,
    material_id: String,
    page: i32,
) -> AppResult<String> {
    let st = Arc::clone(state.inner());
    tokio::task::spawn_blocking(move || {
        materials::material_read_slide_image_from_state(&st, &material_id, page)
    })
    .await
    .map_err(|e| AppError::unknown(format!("Slide image read task failed: {e}")))?
}

#[tauri::command]
pub async fn rag_search(
    state: State<'_, Arc<AppState>>,
    query: String,
    course_id: Option<String>,
    material_id: Option<String>,
    plan_id: Option<String>,
    limit: Option<u32>,
) -> AppResult<Vec<SearchHit>> {
    search::rag_search(state.inner(), query, course_id, material_id, plan_id, limit).await
}

#[tauri::command]
pub fn plan_list(state: State<'_, Arc<AppState>>) -> AppResult<Vec<StudyPlan>> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    materials::plan_list(&conn)
}

#[tauri::command]
pub fn plan_upsert(
    state: State<'_, Arc<AppState>>,
    input: StudyPlanInput,
) -> AppResult<StudyPlan> {
    let mut conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    materials::plan_upsert(&mut conn, input)
}

#[tauri::command]
pub fn plan_delete(state: State<'_, Arc<AppState>>, id: String) -> AppResult<()> {
    let mut conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    materials::plan_delete(&mut conn, &id)
}

#[tauri::command]
pub fn usage_summary(
    state: State<'_, Arc<AppState>>,
    since_ms: Option<i64>,
) -> AppResult<UsageSummary> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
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

#[tauri::command]
pub async fn material_reindex(
    state: State<'_, Arc<AppState>>,
    id: String,
    enable_vision: Option<bool>,
    on_event: Channel<ImportEvent>,
) -> AppResult<Material> {
    reindex_material(state.inner(), id, enable_vision, move |ev| {
        let _ = on_event.send(ev);
    })
    .await
}

#[tauri::command]
pub async fn material_generate_outline(
    state: State<'_, Arc<AppState>>,
    id: String,
) -> AppResult<Vec<SectionNode>> {
    outline::regenerate_material_outline(state.inner(), id).await
}

fn make_task_emitter(
    app: tauri::AppHandle,
    state: Arc<AppState>,
    on_event: Channel<TaskEvent>,
) -> TaskEmitter {
    Arc::new(move |ev: TaskEvent| {
        let _ = on_event.send(ev.clone());
        let task_view_opt = match &ev {
            TaskEvent::Started { task }
            | TaskEvent::Completed { task, .. }
            | TaskEvent::Failed { task, .. }
            | TaskEvent::Cancelled { task } => Some(task.clone()),
            TaskEvent::StepStarted { task_id, .. }
            | TaskEvent::StepCompleted { task_id, .. }
            | TaskEvent::StepFailed { task_id, .. } => state
                .db
                .lock()
                .ok()
                .and_then(|conn| tasks::repo::get_task_view(&conn, task_id).ok()),
        };
        if let Some(view) = task_view_opt {
            let _ = app.emit("task://updated", &view);
        }
    })
}

#[tauri::command]
pub fn skill_list(state: State<'_, Arc<AppState>>) -> AppResult<Vec<SkillView>> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    skills::skill_list(&conn)
}

#[tauri::command]
pub fn skill_get(state: State<'_, Arc<AppState>>, slug: String) -> AppResult<SkillDetail> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    skills::skill_get(&conn, &slug)
}

#[tauri::command]
pub fn skill_toggle(
    state: State<'_, Arc<AppState>>,
    slug: String,
    enabled: bool,
) -> AppResult<SkillView> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    skills::skill_toggle(&conn, &slug, enabled)
}

#[tauri::command]
pub fn skill_save_custom(
    state: State<'_, Arc<AppState>>,
    input: SaveCustomSkillInput,
) -> AppResult<SkillDetail> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    skills::skill_save_custom(&conn, input)
}

#[tauri::command]
pub fn skill_import_md(
    state: State<'_, Arc<AppState>>,
    markdown: String,
    filename: Option<String>,
    options: Option<SkillImportMdOptions>,
) -> AppResult<SkillDetail> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    skills::skill_import_md_with_options(&conn, &markdown, filename.as_deref(), options)
}

#[tauri::command]
pub fn skill_delete_custom(state: State<'_, Arc<AppState>>, slug: String) -> AppResult<()> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    skills::skill_delete_custom(&conn, &slug)
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunSkillCommandInput {
    #[serde(flatten)]
    pub base: RunSkillRequest,
    #[serde(default)]
    pub addon_skill_ids: Option<Vec<String>>,
    #[serde(default)]
    pub paper_ids: Option<Vec<String>>,
    #[serde(default)]
    pub paper_id: Option<String>,
    #[serde(default)]
    pub citation_style: Option<String>,
}

#[tauri::command]
pub fn skill_recommend_for_review(
    state: State<'_, Arc<AppState>>,
    req: skills::ReviewSkillRecommendRequest,
) -> AppResult<skills::ReviewSkillRecommendation> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    skills::recommend_review_skills(&conn, &req)
}

#[tauri::command]
pub fn skill_estimate_cost(
    state: State<'_, Arc<AppState>>,
    req: RunSkillCommandInput,
) -> AppResult<CostEstimate> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    crate::tasks::estimator::estimate_skill_cost_with_addons_and_papers(
        &conn,
        state.secrets.as_ref(),
        &req.base,
        req.addon_skill_ids.as_deref(),
        req.paper_ids.as_deref(),
    )
}

#[tauri::command]
pub async fn task_start_skill(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    req: RunSkillCommandInput,
    on_event: Channel<TaskEvent>,
) -> AppResult<TaskView> {
    let state_arc = Arc::clone(state.inner());
    let emit = make_task_emitter(app, Arc::clone(&state_arc), on_event);
    let addon_ids = skills::normalize_addon_skill_ids(
        req.addon_skill_ids.as_deref(),
        Some(&req.base.skill_id),
    );
    let mut extra_map = serde_json::Map::new();
    if !addon_ids.is_empty() {
        extra_map.insert("addonSkillIds".to_string(), serde_json::json!(addon_ids));
    }
    if let Some(paper_ids) = req.paper_ids
        && !paper_ids.is_empty()
    {
        extra_map.insert("paperIds".to_string(), serde_json::json!(paper_ids));
    }
    if let Some(paper_id) = req
        .paper_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        extra_map.insert(
            "paperId".to_string(),
            serde_json::Value::String(paper_id.to_string()),
        );
    }
    if let Some(citation_style) = req
        .citation_style
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        extra_map.insert(
            "citationStyle".to_string(),
            serde_json::Value::String(citation_style.to_string()),
        );
    }

    if extra_map.is_empty() {
        tasks::start_skill_task_bg(state_arc, req.base, emit).await
    } else {
        crate::tasks::runner::start_skill_task_bg_with_params(
            state_arc,
            req.base,
            serde_json::Value::Object(extra_map),
            emit,
        )
        .await
    }
}

#[tauri::command]
pub fn task_list(
    state: State<'_, Arc<AppState>>,
    scope_kind: Option<String>,
    scope_id: Option<String>,
) -> AppResult<Vec<TaskView>> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    tasks::task_list(&conn, scope_kind.as_deref(), scope_id.as_deref())
}

#[tauri::command]
pub fn task_get(state: State<'_, Arc<AppState>>, task_id: String) -> AppResult<TaskDetailView> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    tasks::task_get(&conn, &task_id)
}

#[tauri::command]
pub async fn task_resume(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    task_id: String,
    on_event: Channel<TaskEvent>,
) -> AppResult<TaskView> {
    let state_arc = Arc::clone(state.inner());
    let emit = make_task_emitter(app, Arc::clone(&state_arc), on_event);
    tasks::resume_task_bg(state_arc, task_id, emit).await
}

#[tauri::command]
pub async fn task_retry_failed(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    task_id: String,
    on_event: Channel<TaskEvent>,
) -> AppResult<TaskView> {
    let state_arc = Arc::clone(state.inner());
    let emit = make_task_emitter(app, Arc::clone(&state_arc), on_event);
    tasks::retry_failed_task_bg(state_arc, task_id, emit).await
}

#[tauri::command]
pub fn task_cancel(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    task_id: String,
) -> AppResult<TaskView> {
    let app_clone = app.clone();
    let emit: TaskEmitter = Arc::new(move |ev: TaskEvent| {
        if let TaskEvent::Cancelled { task } = ev {
            let _ = app_clone.emit("task://updated", &task);
        }
    });
    tasks::cancel_task(state.inner(), &task_id, &emit)
}

#[tauri::command]
pub fn knowledge_points_list(
    state: State<'_, Arc<AppState>>,
    course_id: Option<String>,
    material_id: Option<String>,
) -> AppResult<Vec<KnowledgePointView>> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    tasks::knowledge_points_list(&conn, course_id.as_deref(), material_id.as_deref())
}

#[tauri::command]
pub fn artifacts_list(
    state: State<'_, Arc<AppState>>,
    course_id: Option<String>,
    material_id: Option<String>,
    plan_id: Option<String>,
    stage: Option<String>,
) -> AppResult<Vec<ArtifactSummary>> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    tasks::artifacts_list(
        &conn,
        course_id.as_deref(),
        material_id.as_deref(),
        plan_id.as_deref(),
        stage.as_deref(),
    )
}

#[tauri::command]
pub fn artifact_get(
    state: State<'_, Arc<AppState>>,
    artifact_id: String,
) -> AppResult<ArtifactDetail> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    tasks::artifact_get(&conn, &artifact_id)
}

#[tauri::command]
pub fn artifact_delete(state: State<'_, Arc<AppState>>, artifact_id: String) -> AppResult<()> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    tasks::artifact_delete(&conn, &artifact_id)
}

#[tauri::command]
pub fn chunks_resolve(
    state: State<'_, Arc<AppState>>,
    chunk_ids: Vec<String>,
) -> AppResult<Vec<ResolvedChunk>> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    tasks::chunks_resolve(&conn, &chunk_ids)
}

#[tauri::command]
pub async fn export_artifact(
    state: State<'_, Arc<AppState>>,
    req: crate::export::ExportArtifactRequest,
) -> AppResult<crate::export::ExportResult> {
    crate::export::export_artifact(state.inner(), req).await
}

#[tauri::command]
pub async fn export_check_tools(
    state: State<'_, Arc<AppState>>,
) -> AppResult<crate::export::ExportToolsStatus> {
    crate::export::export_check_tools(state.inner()).await
}

#[tauri::command]
pub fn obsidian_push_artifacts(
    state: State<'_, Arc<AppState>>,
    req: ObsidianPushRequest,
) -> AppResult<ObsidianPushResult> {
    crate::export::obsidian::obsidian_push_artifacts(state.inner(), req)
}

#[tauri::command]
pub fn obsidian_vault_list_notes(
    state: State<'_, Arc<AppState>>,
    vault_path: Option<String>,
    course_id: Option<String>,
) -> AppResult<Vec<ObsidianVaultNoteEntry>> {
    crate::materials::obsidian_sync::obsidian_vault_list_notes(state.inner(), vault_path, course_id)
}

#[tauri::command]
pub async fn obsidian_vault_sync_notes(
    state: State<'_, Arc<AppState>>,
    req: ObsidianVaultSyncRequest,
) -> AppResult<ObsidianVaultSyncResult> {
    crate::materials::obsidian_sync::obsidian_vault_sync_notes(state.inner(), req).await
}

#[tauri::command]
pub async fn material_quick_clip(
    state: State<'_, Arc<AppState>>,
    input: QuickClipInput,
) -> AppResult<Material> {
    crate::materials::clipper::material_quick_clip(state.inner(), input).await
}

#[tauri::command]
pub fn preview_prereq_check(
    state: State<'_, Arc<AppState>>,
    course_id: Option<String>,
    material_id: Option<String>,
    plan_id: Option<String>,
    section_ids: Option<Vec<String>>,
) -> AppResult<PrereqCheckReport> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    learning::preview_prereq_check(
        &conn,
        course_id.as_deref(),
        material_id.as_deref(),
        plan_id.as_deref(),
        section_ids.as_deref(),
    )
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn questions_list(
    state: State<'_, Arc<AppState>>,
    course_id: Option<String>,
    material_id: Option<String>,
    plan_id: Option<String>,
    kp_id: Option<String>,
    difficulty: Option<String>,
    kind: Option<String>,
    source: Option<String>,
) -> AppResult<Vec<QuestionView>> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    learning::questions_list_filtered(
        &conn,
        &QuestionListFilter {
            course_id,
            material_id,
            plan_id,
            kp_id,
            difficulty,
            kind,
            source,
        },
    )
}

#[tauri::command]
pub fn question_get(state: State<'_, Arc<AppState>>, question_id: String) -> AppResult<QuestionView> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    learning::question_get(&conn, &question_id)
}

#[tauri::command]
pub fn question_delete(state: State<'_, Arc<AppState>>, question_id: String) -> AppResult<()> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    learning::question_delete(&conn, &question_id)
}

#[tauri::command]
pub async fn question_submit_attempt(
    state: State<'_, Arc<AppState>>,
    question_id: String,
    answer_json: String,
) -> AppResult<AttemptView> {
    learning::question_submit_attempt(
        state.inner(),
        QuestionSubmitRequest {
            question_id,
            answer_json,
        },
    )
    .await
}

#[tauri::command]
pub async fn attempt_appeal(
    state: State<'_, Arc<AppState>>,
    attempt_id: String,
    reason: String,
) -> AppResult<AttemptView> {
    learning::attempt_appeal(state.inner(), AttemptAppealRequest { attempt_id, reason }).await
}

#[tauri::command]
pub fn attempts_list(
    state: State<'_, Arc<AppState>>,
    question_id: Option<String>,
    course_id: Option<String>,
) -> AppResult<Vec<AttemptView>> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    learning::attempts_list(&conn, question_id.as_deref(), course_id.as_deref())
}

#[tauri::command]
pub async fn practice_import_exam(
    state: State<'_, Arc<AppState>>,
    req: PracticeImportExamRequest,
) -> AppResult<ExamImportResult> {
    learning::practice_import_exam(state.inner(), req).await
}

#[tauri::command]
pub async fn practice_generate(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    req: PracticeGenerateRequest,
    on_event: Channel<TaskEvent>,
) -> AppResult<TaskView> {
    let state_arc = Arc::clone(state.inner());
    let emit = make_task_emitter(app, Arc::clone(&state_arc), on_event);
    learning::practice_generate(state_arc, req, emit).await
}

// M3-B: Mistakes Notebook, Review/FSRS, Knowledge Graph, Daily Plan Scheduler & Anki/Mindmap Export

#[tauri::command]
pub fn mistakes_list(
    state: State<'_, Arc<AppState>>,
    course_id: Option<String>,
    plan_id: Option<String>,
    kp_id: Option<String>,
    status: Option<String>,
    error_type: Option<String>,
) -> AppResult<Vec<MistakeView>> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    learning::mistakes_list(
        &conn,
        &MistakeListFilter {
            course_id,
            material_id: None,
            plan_id,
            kp_id,
            status,
            error_type,
        },
    )
}

#[tauri::command]
pub fn mistake_get(state: State<'_, Arc<AppState>>, mistake_id: String) -> AppResult<MistakeView> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    learning::mistake_get(&conn, &mistake_id)
}

#[tauri::command]
pub async fn mistake_create_from_image(
    state: State<'_, Arc<AppState>>,
    req: MistakeCreateFromImageRequest,
) -> AppResult<MistakeCreateFromImageResult> {
    learning::mistake_create_from_image(state.inner(), req).await
}

#[tauri::command]
pub fn mistake_update_status(
    state: State<'_, Arc<AppState>>,
    req: MistakeUpdateStatusRequest,
) -> AppResult<MistakeView> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    learning::mistake_update_status(&conn, req)
}

#[tauri::command]
pub async fn mistake_read_image(
    state: State<'_, Arc<AppState>>,
    mistake_id: String,
) -> AppResult<String> {
    use base64::Engine as _;

    let raw_path = {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        let view = learning::mistake_get(&conn, &mistake_id)?;
        view.source_image_path
            .ok_or_else(|| AppError::file_not_found("Mistake has no attached image"))?
    };
    let data_dir = state.data_dir.clone();
    tokio::task::spawn_blocking(move || {
        let root = data_dir.join("mistakes");
        let canonical_root = std::fs::canonicalize(&root)
            .map_err(|_| AppError::file_not_found("Mistakes image directory not found"))?;
        let canonical_file = std::fs::canonicalize(&raw_path)
            .map_err(|_| AppError::file_not_found("Mistake image file not found"))?;
        if !canonical_file.starts_with(&canonical_root) {
            return Err(AppError::invalid_input(
                "Mistake image path is outside allowed storage root",
            ));
        }
        let bytes = std::fs::read(&canonical_file)?;
        let ext = canonical_file
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        let mime = match ext.as_str() {
            "jpg" | "jpeg" => "image/jpeg",
            "webp" => "image/webp",
            "gif" => "image/gif",
            "bmp" => "image/bmp",
            "tiff" | "tif" => "image/tiff",
            _ => "image/png",
        };
        Ok(format!(
            "data:{mime};base64,{}",
            base64::engine::general_purpose::STANDARD.encode(&bytes)
        ))
    })
    .await
    .map_err(|e| AppError::unknown(format!("Mistake image read task failed: {e}")))?
}

#[tauri::command]
pub fn mistake_variants_list(
    state: State<'_, Arc<AppState>>,
    mistake_id: String,
) -> AppResult<Vec<QuestionView>> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    learning::mistake_variants_list(&conn, &mistake_id)
}

#[tauri::command]
pub async fn mistake_classify(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    mistake_id: String,
    out_lang: Option<String>,
    addon_skill_ids: Option<Vec<String>>,
    on_event: Channel<TaskEvent>,
) -> AppResult<TaskView> {
    let state_arc = Arc::clone(state.inner());
    let emit = make_task_emitter(app, Arc::clone(&state_arc), on_event);
    learning::mistake_classify(state_arc, mistake_id, out_lang, addon_skill_ids, emit).await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn mistake_generate_variants(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    mistake_id: String,
    count: Option<u32>,
    difficulty: Option<String>,
    out_lang: Option<String>,
    custom_prompt: Option<String>,
    addon_skill_ids: Option<Vec<String>>,
    on_event: Channel<TaskEvent>,
) -> AppResult<TaskView> {
    let state_arc = Arc::clone(state.inner());
    let emit = make_task_emitter(app, Arc::clone(&state_arc), on_event);
    learning::mistake_generate_variants(
        state_arc,
        mistake_id,
        count,
        difficulty,
        out_lang,
        custom_prompt,
        addon_skill_ids,
        emit,
    )
    .await
}

#[tauri::command]
pub async fn mistake_export(
    state: State<'_, Arc<AppState>>,
    req: MistakeExportRequest,
) -> AppResult<crate::export::ExportResult> {
    learning::mistake_export(state.inner(), req).await
}

#[tauri::command]
pub fn review_due_cards(
    state: State<'_, Arc<AppState>>,
    course_id: Option<String>,
    plan_id: Option<String>,
    limit: Option<u32>,
    include_upcoming: Option<bool>,
) -> AppResult<Vec<ReviewCardView>> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    learning::review_due_cards(
        &conn,
        course_id.as_deref(),
        plan_id.as_deref(),
        limit,
        include_upcoming,
    )
}

#[tauri::command]
pub fn review_submit_rating(
    state: State<'_, Arc<AppState>>,
    card_id: String,
    rating: i32,
) -> AppResult<ReviewSubmitResult> {
    let mut conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    learning::review_submit_rating(&mut conn, &card_id, rating)
}

#[tauri::command]
pub fn flashcards_list(
    state: State<'_, Arc<AppState>>,
    course_id: Option<String>,
    plan_id: Option<String>,
) -> AppResult<Vec<FlashcardView>> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    learning::flashcards_list(&conn, course_id.as_deref(), plan_id.as_deref())
}

#[tauri::command]
pub fn knowledge_graph_get(
    state: State<'_, Arc<AppState>>,
    course_id: Option<String>,
    plan_id: Option<String>,
    material_id: Option<String>,
) -> AppResult<KnowledgeGraph> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    learning::mastery::knowledge_graph_get_scoped(
        &conn,
        course_id.as_deref(),
        material_id.as_deref(),
        plan_id.as_deref(),
    )
}

#[tauri::command]
pub fn plan_generate_schedule(
    state: State<'_, Arc<AppState>>,
    plan_id: String,
    locale: Option<String>,
) -> AppResult<Vec<PlanDailyTaskView>> {
    let mut conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    learning::plan_generate_schedule_with_locale(&mut conn, &plan_id, locale.as_deref())
}

#[tauri::command]
pub fn plan_daily_tasks_list(
    state: State<'_, Arc<AppState>>,
    plan_id: String,
) -> AppResult<Vec<PlanDailyTaskView>> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    learning::plan_daily_tasks_list(&conn, &plan_id)
}

#[tauri::command]
pub fn plan_daily_task_update_status(
    state: State<'_, Arc<AppState>>,
    task_id: String,
    completed: bool,
) -> AppResult<PlanDailyTaskView> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    learning::plan_daily_task_update_status(&conn, &task_id, completed)
}

#[tauri::command]
pub fn home_today_tasks(
    state: State<'_, Arc<AppState>>,
    date: Option<String>,
) -> AppResult<Vec<PlanDailyTaskView>> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    learning::home_today_tasks(&conn, date.as_deref())
}

#[tauri::command]
pub async fn export_anki(
    state: State<'_, Arc<AppState>>,
    req: ExportAnkiRequest,
) -> AppResult<ExportAnkiResult> {
    crate::export::anki::export_anki(state.inner(), req).await
}

#[tauri::command]
pub fn export_mindmap(
    state: State<'_, Arc<AppState>>,
    req: ExportMindmapRequest,
    locale: Option<String>,
) -> AppResult<ExportMindmapResult> {
    crate::export::mindmap::export_mindmap_with_locale(state.inner(), req, locale.as_deref())
}

// M4: Contextual AI Tutor

#[tauri::command]
pub fn tutor_session_list(
    state: State<'_, Arc<AppState>>,
    scope_type: Option<String>,
    scope_id: Option<String>,
) -> AppResult<Vec<TutorSession>> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    tutor::tutor_session_list(&conn, scope_type.as_deref(), scope_id.as_deref())
}

#[tauri::command]
pub fn tutor_session_create(
    state: State<'_, Arc<AppState>>,
    input: CreateTutorSessionInput,
) -> AppResult<TutorSession> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    tutor::tutor_session_create(&conn, input)
}

#[tauri::command]
pub fn tutor_session_get(
    state: State<'_, Arc<AppState>>,
    session_id: String,
) -> AppResult<TutorSessionDetail> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    tutor::tutor_session_get(&conn, &session_id)
}

#[tauri::command]
pub fn tutor_session_delete(
    state: State<'_, Arc<AppState>>,
    session_id: String,
) -> AppResult<()> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    tutor::tutor_session_delete(&conn, &session_id)
}

fn make_tutor_emitter(app: tauri::AppHandle) -> TutorEmitter {
    Arc::new(move |ev: TutorStreamEvent| match ev {
        TutorStreamEvent::Delta(payload) => {
            let _ = app.emit("llm:delta", &payload);
        }
        TutorStreamEvent::Done(payload) => {
            let _ = app.emit("llm:done", &payload);
        }
        TutorStreamEvent::Error(payload) => {
            let _ = app.emit("llm:error", &payload);
        }
    })
}

#[tauri::command]
pub async fn tutor_send(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    input: TutorSendInput,
) -> AppResult<TutorSendAck> {
    let state_arc = Arc::clone(state.inner());
    let emitter = make_tutor_emitter(app);
    tutor::tutor_send_with_emitter(state_arc, input, emitter).await
}

#[tauri::command]
pub fn tutor_cancel(state: State<'_, Arc<AppState>>, stream_id: String) -> AppResult<()> {
    tutor::tutor_cancel(state.inner(), &stream_id)
}

// M4-B: Interactive Templates, Sandbox Repair, Tutor Notes & Quick Flashcards

#[tauri::command]
pub fn interactive_template_list(
    state: State<'_, Arc<AppState>>,
) -> AppResult<Vec<InteractiveTemplateView>> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    interactive::list_templates(&conn)
}

#[tauri::command]
pub fn interactive_template_get(
    state: State<'_, Arc<AppState>>,
    id_or_slug: String,
) -> AppResult<InteractiveTemplateDetail> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    interactive::get_template(&conn, &id_or_slug)
}

#[tauri::command]
pub fn interactive_template_save(
    state: State<'_, Arc<AppState>>,
    input: SaveInteractiveTemplateInput,
) -> AppResult<InteractiveTemplateDetail> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    interactive::save_template(&conn, input)
}

#[tauri::command]
pub fn interactive_template_delete(state: State<'_, Arc<AppState>>, id: String) -> AppResult<()> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    interactive::delete_template(&conn, &id)
}

#[tauri::command]
pub async fn interactive_artifact_create(
    state: State<'_, Arc<AppState>>,
    input: CreateInteractiveArtifactInput,
) -> AppResult<ArtifactDetail> {
    interactive::create_interactive_artifact(state.inner(), input).await
}

#[tauri::command]
pub async fn interactive_artifact_repair(
    state: State<'_, Arc<AppState>>,
    artifact_id: String,
    error_report: SandboxRuntimeError,
) -> AppResult<InteractiveRepairResult> {
    interactive::repair_interactive_artifact(state.inner(), &artifact_id, error_report).await
}

#[tauri::command]
pub fn tutor_save_to_note(
    state: State<'_, Arc<AppState>>,
    input: TutorSaveToNoteInput,
) -> AppResult<ArtifactDetail> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    save_tutor_to_note(&conn, input)
}

#[tauri::command]
pub fn flashcard_create(
    state: State<'_, Arc<AppState>>,
    input: CreateFlashcardInput,
) -> AppResult<FlashcardView> {
    let mut conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    learning::create_flashcard(&mut conn, input)
}

// M5-B: .ksskill Packaging

#[tauri::command]
pub fn skill_export_ksskill(
    state: State<'_, Arc<AppState>>,
    slug: String,
    output_path: String,
) -> AppResult<SkillPackageExportResult> {
    skills::export_ksskill(state.inner(), &slug, &output_path)
}

#[tauri::command]
pub fn skill_import_ksskill(
    state: State<'_, Arc<AppState>>,
    archive_path: String,
    overwrite: Option<bool>,
) -> AppResult<SkillPackageImportResult> {
    skills::import_ksskill_with_options(state.inner(), &archive_path, overwrite.unwrap_or(false))
}

#[tauri::command]
pub fn skill_import_folder(
    state: State<'_, Arc<AppState>>,
    folder_path: String,
    overwrite: Option<bool>,
) -> AppResult<SkillPackageImportResult> {
    skills::import_skill_folder(state.inner(), &folder_path, overwrite.unwrap_or(false))
}

#[tauri::command]
pub async fn skill_import_from_url(
    state: State<'_, Arc<AppState>>,
    url: String,
    options: Option<SkillImportMdOptions>,
) -> AppResult<SkillPackageImportResult> {
    skills::import_skill_from_url(state.inner(), &url, options).await
}

#[tauri::command]
pub fn skill_export_custom_bundle(
    state: State<'_, Arc<AppState>>,
    output_path: String,
) -> AppResult<SkillBatchBackupResult> {
    skills::export_custom_skills_bundle(state.inner(), &output_path)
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

// R1-R5: Research Hub Commands

#[tauri::command]
pub fn research_project_list(state: State<'_, Arc<AppState>>) -> AppResult<Vec<ResearchProjectView>> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    research::research_project_list(&conn)
}

#[tauri::command]
pub fn research_project_upsert(
    state: State<'_, Arc<AppState>>,
    input: ResearchProjectInput,
) -> AppResult<ResearchProjectView> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    research::research_project_upsert(&conn, input)
}

#[tauri::command]
pub fn research_project_delete(state: State<'_, Arc<AppState>>, id: String) -> AppResult<()> {
    let mut conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    research::research_project_delete(&mut conn, &id)
}

#[tauri::command]
pub fn research_project_add_paper(
    state: State<'_, Arc<AppState>>,
    project_id: String,
    paper_id: String,
    role: Option<String>,
) -> AppResult<()> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    research::research_project_add_paper(&conn, &project_id, &paper_id, role.as_deref())
}

#[tauri::command]
pub fn research_project_remove_paper(
    state: State<'_, Arc<AppState>>,
    project_id: String,
    paper_id: String,
) -> AppResult<()> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    research::research_project_remove_paper(&conn, &project_id, &paper_id)
}

#[tauri::command]
pub fn research_paper_list(
    state: State<'_, Arc<AppState>>,
    filter: Option<PaperListFilter>,
) -> AppResult<PaperListResponse> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    research::research_paper_list(&conn, filter)
}

#[tauri::command]
pub fn research_paper_get(state: State<'_, Arc<AppState>>, id: String) -> AppResult<PaperView> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    research::research_paper_get(&conn, &id)
}

#[tauri::command]
pub fn research_paper_get_by_material(
    state: State<'_, Arc<AppState>>,
    material_id: String,
) -> AppResult<Option<PaperView>> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    research::research_paper_get_by_material(&conn, &material_id)
}

#[tauri::command]
pub fn research_paper_create(
    state: State<'_, Arc<AppState>>,
    input: PaperCreateInput,
) -> AppResult<PaperView> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    research::research_paper_create(&conn, input)
}

#[tauri::command]
pub fn research_paper_update(
    state: State<'_, Arc<AppState>>,
    input: PaperUpdateInput,
) -> AppResult<PaperView> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    research::research_paper_update(&conn, input)
}

#[tauri::command]
pub fn research_paper_delete(state: State<'_, Arc<AppState>>, id: String) -> AppResult<()> {
    let mut conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    research::research_paper_delete(&mut conn, &id)
}

#[tauri::command]
pub fn research_paper_link_material(
    state: State<'_, Arc<AppState>>,
    paper_id: String,
    material_id: String,
) -> AppResult<PaperView> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    research::research_paper_link_material(&conn, &paper_id, &material_id)
}

#[tauri::command]
pub async fn research_paper_search(
    state: State<'_, Arc<AppState>>,
    input: PaperSearchInput,
) -> AppResult<PaperSearchResponse> {
    research::research_paper_search(state.inner(), input).await
}

#[tauri::command]
pub async fn research_paper_ingest_pdf(
    state: State<'_, Arc<AppState>>,
    paper_id: String,
    pdf_url: Option<String>,
    enable_vision: Option<bool>,
    on_event: Channel<PaperIngestEvent>,
) -> AppResult<PaperView> {
    research::research_paper_ingest_pdf(
        state.inner(),
        &paper_id,
        pdf_url,
        enable_vision,
        move |ev| {
            let _ = on_event.send(ev);
        },
    )
    .await
}

#[tauri::command]
pub async fn research_paper_import_local_pdf(
    state: State<'_, Arc<AppState>>,
    path: String,
    project_id: Option<String>,
    paper_id: Option<String>,
    enable_vision: Option<bool>,
    on_event: Channel<PaperIngestEvent>,
) -> AppResult<PaperView> {
    research::research_paper_import_local_pdf(
        state.inner(),
        &path,
        project_id,
        paper_id,
        enable_vision,
        move |ev| {
            let _ = on_event.send(ev);
        },
    )
    .await
}

#[tauri::command]
pub async fn research_paper_import_by_identifier(
    state: State<'_, Arc<AppState>>,
    identifier: String,
    project_id: Option<String>,
    download_pdf: Option<bool>,
    on_event: Channel<PaperIngestEvent>,
) -> AppResult<PaperView> {
    research::research_paper_import_by_identifier(
        state.inner(),
        &identifier,
        project_id,
        download_pdf,
        move |ev| {
            let _ = on_event.send(ev);
        },
    )
    .await
}

#[tauri::command]
pub async fn research_paper_import_bib(
    state: State<'_, Arc<AppState>>,
    input: BibImportInput,
) -> AppResult<BatchPaperImportResult> {
    research::research_paper_import_bib(state.inner(), input).await
}

#[tauri::command]
pub async fn research_zotero_inspect(
    state: State<'_, Arc<AppState>>,
    zotero_dir: Option<String>,
) -> AppResult<ZoteroInspectResult> {
    research::research_zotero_inspect(state.inner(), zotero_dir).await
}

#[tauri::command]
pub async fn research_zotero_scan_import(
    state: State<'_, Arc<AppState>>,
    input: ZoteroScanInput,
) -> AppResult<BatchPaperImportResult> {
    research::research_zotero_scan_import(state.inner(), input).await
}

#[tauri::command]
pub async fn research_zotero_push_papers(
    state: State<'_, Arc<AppState>>,
    input: ZoteroPushInput,
) -> AppResult<ZoteroPushResult> {
    research::research_zotero_push_papers(state.inner(), input).await
}

#[tauri::command]
pub fn research_citations_export(
    state: State<'_, Arc<AppState>>,
    input: CitationExportInput,
) -> AppResult<CitationExportResult> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    research::research_citations_export(&conn, input)
}

#[tauri::command]
pub fn research_note_list(
    state: State<'_, Arc<AppState>>,
    paper_id: String,
    note_kind: Option<String>,
) -> AppResult<Vec<PaperNoteView>> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    research::research_note_list(&conn, &paper_id, note_kind.as_deref())
}

#[tauri::command]
pub fn research_note_upsert(
    state: State<'_, Arc<AppState>>,
    input: PaperNoteUpsertInput,
) -> AppResult<PaperNoteView> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    research::research_note_upsert(&conn, input)
}

#[tauri::command]
pub fn research_note_delete(state: State<'_, Arc<AppState>>, id: String) -> AppResult<()> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    research::research_note_delete(&conn, &id)
}

#[tauri::command]
pub fn research_note_export_md(
    state: State<'_, Arc<AppState>>,
    paper_id: String,
    output_path: String,
) -> AppResult<crate::export::ExportResult> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    research::research_note_export_md(&conn, &paper_id, &output_path)
}

#[tauri::command]
pub fn research_citation_graph_get(
    state: State<'_, Arc<AppState>>,
    paper_id: Option<String>,
    project_id: Option<String>,
) -> AppResult<CitationGraphViewData> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    research::research_citation_graph_get(&conn, paper_id.as_deref(), project_id.as_deref())
}

#[tauri::command]
pub async fn research_citation_graph_fetch(
    state: State<'_, Arc<AppState>>,
    input: CitationGraphFetchInput,
) -> AppResult<CitationGraphViewData> {
    research::research_citation_graph_fetch(state.inner(), input).await
}

#[tauri::command]
pub fn research_artifacts_list(
    state: State<'_, Arc<AppState>>,
    project_id: Option<String>,
    paper_id: Option<String>,
) -> AppResult<Vec<ArtifactSummary>> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    tasks::research_artifacts_list(&conn, project_id.as_deref(), paper_id.as_deref())
}

#[tauri::command]
pub fn research_compare_matrix_export_csv(
    state: State<'_, Arc<AppState>>,
    artifact_id: String,
    output_path: String,
) -> AppResult<crate::export::ExportResult> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    research::research_compare_matrix_export_csv(&conn, &artifact_id, &output_path)
}

#[tauri::command]
pub fn research_s2_key_status(state: State<'_, Arc<AppState>>) -> AppResult<S2ApiKeyStatus> {
    research::research_s2_key_status(state.secrets.as_ref())
}

#[tauri::command]
pub fn research_s2_key_set(
    state: State<'_, Arc<AppState>>,
    api_key: Option<String>,
) -> AppResult<S2ApiKeyStatus> {
    research::research_s2_key_set(state.secrets.as_ref(), api_key)
}
