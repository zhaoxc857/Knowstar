use std::sync::Arc;
use std::time::Instant;

use serde::Serialize;
use tauri::State;
use tauri::ipc::Channel;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::error::{AppError, AppResult};
use crate::llm::openai_compat::{self, DeepSeekBalance};
use crate::llm::outline;
use crate::llm::{ChatEvent, ChatMessage, ModelCaps, ModelInfo};
use crate::materials::import::{import_material, reindex_material};
use crate::materials::{
    self, Course, ImportEvent, Material, MaterialDetail, SectionNode, StudyPlan, StudyPlanInput,
};
use crate::providers::{self, ProviderInput, ProviderView, TestResult, UsageSummary};
use crate::rag::search::{self, SearchHit};
use crate::settings::{self, AppSettings, ModelRole};
use crate::sidecar::SidecarInfo;
use crate::state::AppState;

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
    let (base_url, api_key) = {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        providers::get_provider_credentials(&conn, state.secrets.as_ref(), &id)?
    };
    let start = Instant::now();
    let models = openai_compat::list_models(&state.http, &base_url, &api_key).await?;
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
    let (base_url, api_key) = {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        providers::get_provider_credentials(&conn, state.secrets.as_ref(), &id)?
    };
    let model_ids = openai_compat::list_models(&state.http, &base_url, &api_key).await?;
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

    let (provider_id, model, base_url, api_key) = {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        let app_settings = settings::get_settings(&conn)?;
        let model_ref = app_settings
            .roles
            .get(&role)
            .ok_or_else(|| AppError::role_not_configured(role.as_str()))?
            .clone();
        let (base_url, api_key) = providers::get_provider_credentials(
            &conn,
            state.secrets.as_ref(),
            &model_ref.provider_id,
        )?;
        (model_ref.provider_id, model_ref.model, base_url, api_key)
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
    tokio::spawn(async move {
        let result = openai_compat::chat_stream(
            &state_clone.http,
            &base_url,
            &api_key,
            &model,
            &messages,
            cancel,
            |ev| {
                let _ = on_event.send(ev);
            },
        )
        .await;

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
pub fn material_read_bytes(state: State<'_, Arc<AppState>>, id: String) -> AppResult<Vec<u8>> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    materials::material_read_bytes(&conn, &state.data_dir, &id)
}

#[tauri::command]
pub fn material_read_slide_image(
    state: State<'_, Arc<AppState>>,
    material_id: String,
    page: i32,
) -> AppResult<String> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    materials::material_read_slide_image(&conn, &state.data_dir, &material_id, page)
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
    let (base_url, api_key) = {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        providers::get_provider_credentials(&conn, state.secrets.as_ref(), &id)?
    };
    openai_compat::fetch_deepseek_balance(&state.http, &base_url, &api_key).await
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
