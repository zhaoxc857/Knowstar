use std::collections::HashMap;
use std::sync::Arc;

use tauri::State;
use tauri::ipc::Channel;

use crate::binaries::export_tools::{
    ExportToolDownloadProgress, ExportToolKind, download_export_tools,
};
use crate::binaries::{JOB_EXPORT_TOOLS, cancel_download_job, register_download_job};
use crate::error::AppResult;
use crate::export::anki::{ExportAnkiRequest, ExportAnkiResult};
use crate::export::discovery::{
    probe_version, resolve_pandoc_with_data_dir, resolve_typst_with_data_dir,
};
use crate::export::mindmap::{ExportMindmapRequest, ExportMindmapResult};
use crate::export::obsidian::{ObsidianPushRequest, ObsidianPushResult};
use crate::settings::get_settings;
use crate::state::AppState;

#[tauri::command]
pub async fn export_artifact(
    state: State<'_, Arc<AppState>>,
    req: crate::export::ExportArtifactRequest,
    mermaid_images: Option<HashMap<String, String>>,
) -> AppResult<crate::export::ExportResult> {
    let _lease = state.begin_workspace_lease()?;
    crate::export::export_artifact_with_mermaid(state.inner(), req, mermaid_images.as_ref()).await
}

#[tauri::command]
pub async fn export_check_tools(
    state: State<'_, Arc<AppState>>,
) -> AppResult<crate::export::ExportToolsStatus> {
    crate::export::export_check_tools(state.inner()).await
}

#[tauri::command]
pub async fn export_download_tools(
    state: State<'_, Arc<AppState>>,
    tools: Option<Vec<String>>,
    force: Option<bool>,
    on_event: Channel<ExportToolDownloadProgress>,
) -> AppResult<crate::export::ExportToolsStatus> {
    export_download_tools_inner(state.inner(), tools, force.unwrap_or(false), move |ev| {
        let _ = on_event.send(ev);
    })
    .await
}

pub async fn export_download_tools_inner(
    state: &AppState,
    tools: Option<Vec<String>>,
    force: bool,
    on_progress: impl Fn(ExportToolDownloadProgress) + Send + Sync,
) -> AppResult<crate::export::ExportToolsStatus> {
    let requested = parse_requested_export_tools(tools)?;

    let to_download = if force {
        requested
    } else {
        let settings = {
            let conn = state.db_read()?;
            get_settings(&conn)?
        };
        let mut missing = Vec::with_capacity(requested.len());
        for kind in requested {
            let resolved = match kind {
                ExportToolKind::Pandoc => resolve_pandoc_with_data_dir(
                    &settings,
                    state.resource_dir.as_deref(),
                    Some(&state.data_dir),
                ),
                ExportToolKind::Typst => resolve_typst_with_data_dir(
                    &settings,
                    state.resource_dir.as_deref(),
                    Some(&state.data_dir),
                ),
            };
            let healthy = match resolved {
                Ok(path) => probe_version(&path).await.is_some(),
                Err(_) => false,
            };
            if !healthy {
                missing.push(kind);
            }
        }
        missing
    };

    if !to_download.is_empty() {
        let job = register_download_job(JOB_EXPORT_TOOLS);
        download_export_tools(&state.data_dir, to_download, force, job.token(), on_progress)
            .await?;
    }

    crate::export::export_check_tools(state).await
}

fn parse_requested_export_tools(tools: Option<Vec<String>>) -> AppResult<Vec<ExportToolKind>> {
    let Some(raw_list) = tools else {
        return Ok(vec![ExportToolKind::Pandoc, ExportToolKind::Typst]);
    };
    let mut out = Vec::new();
    for raw in raw_list {
        if raw.trim().is_empty() {
            continue;
        }
        let kind = ExportToolKind::parse(&raw)?;
        if !out.contains(&kind) {
            out.push(kind);
        }
    }
    if out.is_empty() {
        Ok(vec![ExportToolKind::Pandoc, ExportToolKind::Typst])
    } else {
        Ok(out)
    }
}

#[tauri::command]
pub async fn export_cancel_download(
    _state: State<'_, Arc<AppState>>,
) -> AppResult<bool> {
    Ok(cancel_download_job(JOB_EXPORT_TOOLS))
}

#[tauri::command]
pub fn obsidian_push_artifacts(
    state: State<'_, Arc<AppState>>,
    req: ObsidianPushRequest,
) -> AppResult<ObsidianPushResult> {
    let _lease = state.begin_workspace_lease()?;
    crate::export::obsidian::obsidian_push_artifacts(state.inner(), req)
}

#[tauri::command]
pub async fn export_anki(
    state: State<'_, Arc<AppState>>,
    req: ExportAnkiRequest,
) -> AppResult<ExportAnkiResult> {
    let _lease = state.begin_workspace_lease()?;
    crate::export::anki::export_anki(state.inner(), req).await
}

#[tauri::command]
pub fn export_mindmap(
    state: State<'_, Arc<AppState>>,
    req: ExportMindmapRequest,
    locale: Option<String>,
) -> AppResult<ExportMindmapResult> {
    let _lease = state.begin_workspace_lease()?;
    crate::export::mindmap::export_mindmap_with_locale(state.inner(), req, locale.as_deref())
}
