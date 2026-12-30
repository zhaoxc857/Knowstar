use std::sync::Arc;

use tauri::State;
use tauri::ipc::Channel;

use crate::error::{AppError, AppResult};
use super::review::{confirmation_required, local_import_vision};
use crate::materials::clipper::QuickClipInput;
use crate::materials::import::{import_material, reindex_material};
use crate::materials::obsidian_sync::{
    ObsidianVaultNoteEntry, ObsidianVaultSyncRequest, ObsidianVaultSyncResult,
};
use crate::materials::{
    self, Course, ImportEvent, Material, MaterialDetail, SectionNode, StudyPlan, StudyPlanInput,
};
use crate::rag::search::{self, SearchHit};
use crate::state::AppState;

#[tauri::command]
pub fn course_list(
    state: State<'_, Arc<AppState>>,
    include_implicit: Option<bool>,
) -> AppResult<Vec<Course>> {
    let conn = state.db_read()?;
    materials::course_list(&conn, include_implicit.unwrap_or(false))
}

#[tauri::command]
pub fn course_create(
    state: State<'_, Arc<AppState>>,
    title: String,
    description: Option<String>,
) -> AppResult<Course> {
    let conn = state.db_write()?;
    materials::course_create(&conn, &title, description.as_deref())
}

#[tauri::command]
pub fn course_update(
    state: State<'_, Arc<AppState>>,
    id: String,
    title: String,
    description: Option<String>,
) -> AppResult<Course> {
    let conn = state.db_write()?;
    materials::course_update(&conn, &id, &title, description.as_deref())
}

#[tauri::command]
pub fn course_delete(state: State<'_, Arc<AppState>>, id: String) -> AppResult<()> {
    let mut conn = state.db_write()?;
    materials::course_delete(&mut conn, &id)
}

#[tauri::command]
pub fn course_promote(
    state: State<'_, Arc<AppState>>,
    course_id: String,
    title: String,
    description: Option<String>,
) -> AppResult<Course> {
    let conn = state.db_write()?;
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
        local_import_vision(enable_vision),
        move |ev| {
            let _ = on_event.send(ev);
        },
    )
    .await
}

#[tauri::command]
pub async fn material_scan_paths(paths: Vec<String>) -> AppResult<Vec<String>> {
    // Network folders and chapter sorting must not block the webview thread.
    tokio::task::spawn_blocking(move || materials::material_scan_paths(&paths))
        .await
        .map_err(|e| AppError::unknown(format!("Material scan task failed: {e}")))?
}

#[tauri::command]
pub fn material_list(
    state: State<'_, Arc<AppState>>,
    course_id: Option<String>,
    only_implicit: Option<bool>,
) -> AppResult<Vec<Material>> {
    let conn = state.db_read()?;
    materials::material_list(&conn, course_id.as_deref(), only_implicit.unwrap_or(false))
}

#[tauri::command]
pub fn material_get(state: State<'_, Arc<AppState>>, id: String) -> AppResult<MaterialDetail> {
    let conn = state.db_read()?;
    materials::material_get(&conn, &id)
}

#[tauri::command]
pub fn material_rename(
    state: State<'_, Arc<AppState>>,
    material_id: String,
    title: String,
) -> AppResult<Material> {
    let mut conn = state.db_write()?;
    materials::material_rename(&mut conn, &material_id, &title)
}

#[tauri::command]
pub fn material_delete(state: State<'_, Arc<AppState>>, id: String) -> AppResult<()> {
    let mut conn = state.db_write()?;
    materials::material_delete(&mut conn, &id)
}

#[tauri::command]
pub fn material_move_to_course(
    state: State<'_, Arc<AppState>>,
    material_id: String,
    target_course_id: String,
) -> AppResult<Material> {
    let mut conn = state.db_write()?;
    materials::material_move_to_course(&mut conn, &material_id, &target_course_id)
}

#[tauri::command]
pub async fn material_read_bytes(
    state: State<'_, Arc<AppState>>,
    id: String,
) -> AppResult<tauri::ipc::Response> {
    let lease = state.begin_workspace_lease()?;
    let st = Arc::clone(state.inner());
    let bytes = tokio::task::spawn_blocking(move || {
        lease.scope_sync(|| materials::material_read_bytes_from_state(&st, &id))
    })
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
    let lease = state.begin_workspace_lease()?;
    let st = Arc::clone(state.inner());
    tokio::task::spawn_blocking(move || {
        lease.scope_sync(|| materials::material_read_slide_image_from_state(&st, &material_id, page))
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
    let _lease = state.begin_workspace_lease()?;
    search::rag_search(state.inner(), query, course_id, material_id, plan_id, limit).await
}

#[tauri::command]
pub fn plan_list(state: State<'_, Arc<AppState>>) -> AppResult<Vec<StudyPlan>> {
    let conn = state.db_read()?;
    materials::plan_list(&conn)
}

#[tauri::command]
pub fn plan_upsert(
    state: State<'_, Arc<AppState>>,
    input: StudyPlanInput,
) -> AppResult<StudyPlan> {
    let mut conn = state.db_write()?;
    materials::plan_upsert(&mut conn, input)
}

#[tauri::command]
pub fn plan_delete(state: State<'_, Arc<AppState>>, id: String) -> AppResult<()> {
    let mut conn = state.db_write()?;
    materials::plan_delete(&mut conn, &id)
}

#[tauri::command]
pub async fn material_reindex(
    state: State<'_, Arc<AppState>>,
    id: String,
    enable_vision: Option<bool>,
    on_event: Channel<ImportEvent>,
) -> AppResult<Material> {
    let _lease = state.begin_workspace_lease()?;
    reindex_material(state.inner(), id, local_import_vision(enable_vision), move |ev| {
        let _ = on_event.send(ev);
    })
    .await
}

#[tauri::command]
pub async fn material_repair_review_source(
    state: State<'_, Arc<AppState>>,
    id: String,
    sha256: String,
) -> AppResult<()> {
    let _lease = state.begin_workspace_lease()?;
    materials::import::repair_review_source(state.inner(), id, sha256).await
}

#[tauri::command]
pub async fn material_generate_outline(id: String) -> AppResult<Vec<SectionNode>> {
    let _ = id;
    Err(confirmation_required())
}

#[tauri::command]
pub fn obsidian_vault_list_notes(
    state: State<'_, Arc<AppState>>,
    vault_path: Option<String>,
    course_id: Option<String>,
) -> AppResult<Vec<ObsidianVaultNoteEntry>> {
    let _lease = state.begin_workspace_lease()?;
    crate::materials::obsidian_sync::obsidian_vault_list_notes(state.inner(), vault_path, course_id)
}

#[tauri::command]
pub async fn obsidian_vault_sync_notes(
    state: State<'_, Arc<AppState>>,
    req: ObsidianVaultSyncRequest,
) -> AppResult<ObsidianVaultSyncResult> {
    let req = ObsidianVaultSyncRequest {
        enable_vision: local_import_vision(req.enable_vision),
        ..req
    };
    crate::materials::obsidian_sync::obsidian_vault_sync_notes(state.inner(), req).await
}

#[tauri::command]
pub async fn material_quick_clip(
    state: State<'_, Arc<AppState>>,
    input: QuickClipInput,
) -> AppResult<Material> {
    let _lease = state.begin_workspace_lease()?;
    crate::materials::clipper::material_quick_clip(state.inner(), input).await
}
