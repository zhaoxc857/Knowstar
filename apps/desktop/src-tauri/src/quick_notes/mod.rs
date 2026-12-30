//! Local notes are independent of page annotations, tutoring and retrieval.
//! Only explicit user selections enter a note. Reading a material never creates a row.
pub(crate) mod agent;
mod assets;
pub(crate) use assets::decode_upload;
mod export;
mod repo;
#[cfg(test)]
pub(crate) mod tests;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tauri::{AppHandle, State};
use tauri_plugin_dialog::{DialogExt, FilePath};

use crate::error::{AppError, AppResult};
use crate::state::AppState;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum QuickNoteSourceStatus {
    Available,
    Missing,
    Changed,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum QuickNoteRefKind {
    Page,
    Quote,
    Image,
    Tutor,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QuickNoteRect {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QuickNoteRef {
    id: String,
    kind: QuickNoteRefKind,
    source_material_id: Option<String>,
    source_title_snapshot: Option<String>,
    page_start: Option<i32>,
    page_end: Option<i32>,
    quote_snapshot: Option<String>,
    conversation_id: Option<String>,
    message_id: Option<String>,
    citations_json: Option<String>,
    rect: Option<QuickNoteRect>,
    chunk_id: Option<String>,
    attachment_id: Option<String>,
    #[serde(skip_serializing)]
    png_base64: Option<String>,
    source_status: Option<QuickNoteSourceStatus>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Metadata {
    id: String,
    material_id: String,
    material_title_snapshot: String,
    course_id: String,
    course_title: String,
    source_status: QuickNoteSourceStatus,
    title: String,
    revision: i64,
    created_at: i64,
    updated_at: i64,
    deleted_at: Option<i64>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuickNote {
    #[serde(flatten)]
    meta: Metadata,
    body_markdown: String,
    refs: Vec<QuickNoteRef>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuickNoteSummary {
    #[serde(flatten)]
    meta: Metadata,
    excerpt: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QuickNoteSaveInput {
    material_id: String,
    #[serde(default)]
    edit_id: Option<String>,
    expected_revision: i64,
    title: String,
    body_markdown: String,
    #[serde(default)]
    refs: Vec<QuickNoteRef>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct QuickNoteListInput {
    query: Option<String>,
    material_id: Option<String>,
    course_id: Option<String>,
    deleted: bool,
    limit: Option<u32>,
    offset: Option<u32>,
}

#[tauri::command]
pub async fn quick_note_get(
    state: State<'_, Arc<AppState>>,
    material_id: String,
) -> AppResult<Option<QuickNote>> {
    let db = state.db_read()?;
    repo::get(&db, &material_id)
}

#[tauri::command]
pub async fn quick_note_list(
    state: State<'_, Arc<AppState>>,
    input: QuickNoteListInput,
) -> AppResult<Vec<QuickNoteSummary>> {
    let db = state.db_read()?;
    repo::list(&db, input)
}

#[tauri::command]
pub async fn quick_note_save(
    state: State<'_, Arc<AppState>>,
    input: QuickNoteSaveInput,
) -> AppResult<QuickNote> {
    let state = Arc::clone(state.inner());
    let lease = state.begin_workspace_lease()?;
    tokio::task::spawn_blocking(move || {
        let mut db = state.db_write_in_generation(lease.generation())?;
        repo::save(&mut db, &state.data_dir, input)
    })
    .await
    .map_err(|error| AppError::unknown(error.to_string()))?
}

#[tauri::command]
pub async fn quick_note_delete(
    state: State<'_, Arc<AppState>>,
    id: String,
    expected_revision: i64,
) -> AppResult<QuickNote> {
    let mut db = state.db_write()?;
    repo::set_deleted(&mut db, &id, expected_revision, true)
}

#[tauri::command]
pub async fn quick_note_restore(
    state: State<'_, Arc<AppState>>,
    id: String,
    expected_revision: i64,
) -> AppResult<QuickNote> {
    let mut db = state.db_write()?;
    repo::set_deleted(&mut db, &id, expected_revision, false)
}

#[tauri::command]
pub async fn quick_note_get_attachment(
    state: State<'_, Arc<AppState>>,
    note_id: String,
    attachment_id: String,
) -> AppResult<String> {
    let state = Arc::clone(state.inner());
    tokio::task::spawn_blocking(move || {
        let db = state.db_read()?;
        let png = assets::read(&db, &state.data_dir, &note_id, &attachment_id)?;
        Ok(format!("data:image/png;base64,{}", STANDARD.encode(png)))
    })
    .await
    .map_err(|error| AppError::unknown(error.to_string()))?
}

#[tauri::command]
pub async fn quick_note_export(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    id: String,
) -> AppResult<Option<String>> {
    let state = Arc::clone(state.inner());
    tokio::task::spawn_blocking(move || {
        let (generation, note) = {
            let db = state.db_read()?;
            (
                state.restore_preflight_generation()?,
                repo::get_by_id(&db, &id)?,
            )
        };
        let plan = export::prepare(&note);
        let ext = plan.extension();
        // Never accept an arbitrary output path from the webview. Hold no DB lock
        // or restore barrier while the native dialog awaits a decision.
        let target = app
            .dialog()
            .file()
            .add_filter(if ext == "md" { "Markdown" } else { "ZIP" }, &[ext])
            .set_file_name(format!("quick-note.{ext}"))
            .blocking_save_file();
        let mut path = match target {
            Some(FilePath::Path(path)) => path,
            Some(_) => return Err(AppError::invalid_input("Select a local file")),
            None => return Ok(None),
        };
        if path.extension().is_none() {
            path.set_extension(ext);
            if path.try_exists()? {
                return Err(AppError::invalid_input(
                    "Select the existing file to confirm replacement",
                ));
            }
        }
        let db = state.db_read()?;
        if generation != state.restore_preflight_generation()? {
            return Err(AppError::new(
                "conflict",
                "Workspace restored during export",
            ));
        }
        plan.write(&db, &state.data_dir, &path)?;
        Ok(Some(path.to_string_lossy().into_owned()))
    })
    .await
    .map_err(|error| AppError::unknown(error.to_string()))?
}
