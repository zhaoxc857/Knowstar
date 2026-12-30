use std::sync::Arc;

use serde::Deserialize;
use tauri::{Emitter, State};
use tauri::ipc::Channel;

use crate::error::{AppError, AppResult};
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
use super::review::{guard_legacy_skill, guard_confirmed_action, is_chapter_skill, LegacyAction};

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
    pub rewrite_guide_unit: Option<tasks::runner::guide::RewriteUnit>,
    #[serde(default)]
    pub chapter_quote_id: Option<String>,
}

impl RunSkillCommandInput {
    fn extra(&self) -> serde_json::Map<String, serde_json::Value> {
        let addon_ids = skills::normalize_addon_skill_ids(
            self.addon_skill_ids.as_deref(), Some(&self.base.skill_id),
        );
        let mut options = serde_json::Map::new();
        if let Some(target) = &self.rewrite_guide_unit {
            options.insert("rewriteGuideUnit".into(), serde_json::json!(target));
        }
        if !addon_ids.is_empty() {
            options.insert("addonSkillIds".into(), serde_json::json!(addon_ids));
        }
        options
    }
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
    let conn = state.db_write()?;
    let mut estimate = if let Some(target) = req.rewrite_guide_unit.clone() {
        tasks::runner::guide::estimate_rewrite(
            &conn, state.secrets.as_ref(), &req.base, target,
        )?
    } else {
        crate::tasks::estimator::estimate_skill_cost_with_addons(
            &conn, state.secrets.as_ref(), &req.base, req.addon_skill_ids.as_deref(),
        )?
    };
    if is_chapter_skill(&conn, &req.base.skill_id)? {
        tasks::runner::chapter_quote::issue(
            &conn, &req.base, &serde_json::Value::Object(req.extra()), &mut estimate,
        )?;
    }
    Ok(estimate)
}

#[tauri::command]
pub async fn task_start_skill(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    req: RunSkillCommandInput,
    on_event: Channel<TaskEvent>,
) -> AppResult<TaskView> {
    if req.chapter_quote_id.is_none() {
        let conn = state.db_read()?;
        guard_legacy_skill(&conn, &req.base.skill_id)?;
    }
    let state_arc = Arc::clone(state.inner());
    let emit = make_task_emitter(app, Arc::clone(&state_arc), on_event);
    let mut extra_map = req.extra();
    if let Some(id) = req.chapter_quote_id {
        extra_map.insert("chapterQuoteId".into(), id.into());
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
    confirm_chapter: Option<bool>,
    on_event: Channel<TaskEvent>,
) -> AppResult<TaskView> {
    let _admission = state.begin_workspace_lease()?;
    {
        let conn = state.db_read()?;
        guard_confirmed_action(&conn, &task_id, LegacyAction::Checkpoint, confirm_chapter)?;
    }
    let state = Arc::clone(state.inner());
    let emit = make_task_emitter(app, Arc::clone(&state), on_event);
    tasks::approve_skill_checkpoint_bg(state, task_id, step_id, emit).await
}

#[tauri::command]
pub async fn task_resume(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    task_id: String,
    confirm_chapter: Option<bool>,
    on_event: Channel<TaskEvent>,
) -> AppResult<TaskView> {
    // Keep the workspace stable from the legacy check to runner admission.
    let _admission = state.begin_workspace_lease()?;
    {
        let conn = state.db_read()?;
        guard_confirmed_action(&conn, &task_id, LegacyAction::Resume, confirm_chapter)?;
    }
    let state_arc = Arc::clone(state.inner());
    let emit = make_task_emitter(app, Arc::clone(&state_arc), on_event);
    tasks::resume_task_bg(state_arc, task_id, emit).await
}

#[tauri::command]
pub async fn task_retry_failed(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    task_id: String,
    review_step_id: Option<String>,
    review_attempts: Option<i64>,
    confirm_chapter: Option<bool>,
    on_event: Channel<TaskEvent>,
) -> AppResult<TaskView> {
    // Keep the workspace stable from the legacy check to runner admission.
    let _admission = state.begin_workspace_lease()?;
    {
        let conn = state.db_read()?;
        guard_confirmed_action(&conn, &task_id, LegacyAction::Resume, confirm_chapter)?;
    }
    let state_arc = Arc::clone(state.inner());
    let emit = make_task_emitter(app, Arc::clone(&state_arc), on_event);
    if let Some((step, attempts)) = super::review::retry_permission(review_step_id, review_attempts)? {
        return tasks::review::retry_uncertain(state_arc, task_id, step, attempts, emit).await;
    }
    tasks::retry_failed_task_bg(state_arc, task_id, emit).await
}

#[tauri::command]
pub fn task_cancel(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    task_id: String,
) -> AppResult<TaskView> {
    if crate::tasks::repo::get_task_view(&*state.db_read()?, &task_id)?.kind == "workspace_agent" {
        return Err(AppError::new("approval_required", "Use workspace_agent_action"));
    }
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
    let mut artifact = tasks::artifact_get(&conn, &artifact_id)?;
    tasks::runner::guide::attach_inspection(&conn, &mut artifact);
    Ok(artifact)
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
