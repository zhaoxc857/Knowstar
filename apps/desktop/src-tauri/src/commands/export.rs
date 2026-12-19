use std::collections::HashMap;
use std::sync::Arc;

use tauri::State;

use crate::error::AppResult;
use crate::export::anki::{ExportAnkiRequest, ExportAnkiResult};
use crate::export::mindmap::{ExportMindmapRequest, ExportMindmapResult};
use crate::export::obsidian::{ObsidianPushRequest, ObsidianPushResult};
use crate::state::AppState;

#[tauri::command]
pub async fn export_artifact(
    state: State<'_, Arc<AppState>>,
    req: crate::export::ExportArtifactRequest,
    mermaid_images: Option<HashMap<String, String>>,
) -> AppResult<crate::export::ExportResult> {
    crate::export::export_artifact_with_mermaid(state.inner(), req, mermaid_images.as_ref()).await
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
