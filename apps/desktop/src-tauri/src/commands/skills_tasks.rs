use std::sync::Arc;

use serde::Deserialize;
use tauri::{Emitter, State};
use tauri::ipc::Channel;

use crate::error::AppResult;
use crate::skills::{
    self, SaveCustomSkillInput, SkillBatchBackupResult, SkillDetail, SkillImportMdOptions,
    SkillPackageExportResult, SkillPackageImportResult, SkillView,
};
use crate::state::AppState;
use crate::tasks::{
    self, ArtifactDetail, ArtifactSummary, CostEstimate, KnowledgePointView, ResolvedChunk,
    RunSkillRequest, TaskDetailView, TaskEmitter, TaskEvent, TaskView,
};

use super::make_task_emitter;

#[tauri::command]
pub fn skill_list(state: State<'_, Arc<AppState>>) -> AppResult<Vec<SkillView>> {
    let conn = state.db_read()?;
    skills::skill_list(&conn)
}

#[tauri::command]
pub fn skill_get(state: State<'_, Arc<AppState>>, slug: String) -> AppResult<SkillDetail> {
    let conn = state.db_read()?;
    skills::skill_get(&conn, &slug)
}

#[tauri::command]
pub fn skill_toggle(
    state: State<'_, Arc<AppState>>,
    slug: String,
    enabled: bool,
) -> AppResult<SkillView> {
    let conn = state.db_write()?;
    skills::skill_toggle(&conn, &slug, enabled)
}

#[tauri::command]
pub fn skill_save_custom(
    state: State<'_, Arc<AppState>>,
    input: SaveCustomSkillInput,
) -> AppResult<SkillDetail> {
    let conn = state.db_write()?;
    skills::skill_save_custom(&conn, input)
}

#[tauri::command]
pub fn skill_import_md(
    state: State<'_, Arc<AppState>>,
    markdown: String,
    filename: Option<String>,
    options: Option<SkillImportMdOptions>,
) -> AppResult<SkillDetail> {
    let conn = state.db_write()?;
    skills::skill_import_md_with_options(&conn, &markdown, filename.as_deref(), options)
}

#[tauri::command]
pub fn skill_delete_custom(state: State<'_, Arc<AppState>>, slug: String) -> AppResult<()> {
    let conn = state.db_write()?;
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
    let conn = state.db_read()?;
    skills::recommend_review_skills(&conn, &req)
}

#[tauri::command]
pub fn skill_estimate_cost(
    state: State<'_, Arc<AppState>>,
    req: RunSkillCommandInput,
) -> AppResult<CostEstimate> {
    let conn = state.db_read()?;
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
    let conn = state.db_read()?;
    tasks::task_list(&conn, scope_kind.as_deref(), scope_id.as_deref())
}

#[tauri::command]
pub fn task_get(state: State<'_, Arc<AppState>>, task_id: String) -> AppResult<TaskDetailView> {
    let conn = state.db_read()?;
    tasks::task_get(&conn, &task_id)
}

#[tauri::command]
pub async fn task_approve_checkpoint(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    task_id: String,
    step_id: String,
    on_event: Channel<TaskEvent>,
) -> AppResult<TaskView> {
    let state = Arc::clone(state.inner());
    let emit = make_task_emitter(app, Arc::clone(&state), on_event);
    tasks::approve_skill_checkpoint_bg(state, task_id, step_id, emit).await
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
    let conn = state.db_read()?;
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
    let conn = state.db_read()?;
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
    let conn = state.db_read()?;
    tasks::artifact_get(&conn, &artifact_id)
}

#[tauri::command]
pub fn artifact_delete(state: State<'_, Arc<AppState>>, artifact_id: String) -> AppResult<()> {
    let conn = state.db_write()?;
    tasks::artifact_delete(&conn, &artifact_id)
}

#[tauri::command]
pub fn chunks_resolve(
    state: State<'_, Arc<AppState>>,
    chunk_ids: Vec<String>,
) -> AppResult<Vec<ResolvedChunk>> {
    let conn = state.db_read()?;
    tasks::chunks_resolve(&conn, &chunk_ids)
}

// M5-B: .ksskill Packaging

#[tauri::command]
pub fn skill_export_ksskill(
    state: State<'_, Arc<AppState>>,
    slug: String,
    output_path: String,
) -> AppResult<SkillPackageExportResult> {
    let _lease = state.begin_workspace_lease()?;
    skills::export_ksskill(state.inner(), &slug, &output_path)
}

#[tauri::command]
pub fn skill_import_ksskill(
    state: State<'_, Arc<AppState>>,
    archive_path: String,
    overwrite: Option<bool>,
) -> AppResult<SkillPackageImportResult> {
    let _lease = state.begin_workspace_lease()?;
    skills::import_ksskill_with_options(state.inner(), &archive_path, overwrite.unwrap_or(false))
}

#[tauri::command]
pub fn skill_import_folder(
    state: State<'_, Arc<AppState>>,
    folder_path: String,
    overwrite: Option<bool>,
) -> AppResult<SkillPackageImportResult> {
    let _lease = state.begin_workspace_lease()?;
    skills::import_skill_folder(state.inner(), &folder_path, overwrite.unwrap_or(false))
}

#[tauri::command]
pub async fn skill_import_from_url(
    state: State<'_, Arc<AppState>>,
    url: String,
    options: Option<SkillImportMdOptions>,
) -> AppResult<SkillPackageImportResult> {
    let _lease = state.begin_workspace_lease()?;
    skills::import_skill_from_url(state.inner(), &url, options).await
}

#[tauri::command]
pub fn skill_export_custom_bundle(
    state: State<'_, Arc<AppState>>,
    output_path: String,
) -> AppResult<SkillBatchBackupResult> {
    let _lease = state.begin_workspace_lease()?;
    skills::export_custom_skills_bundle(state.inner(), &output_path)
}
