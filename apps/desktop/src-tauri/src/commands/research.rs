use std::sync::Arc;

use tauri::State;
use tauri::ipc::Channel;

use crate::error::{AppError, AppResult};
use crate::research::{
    self, BatchPaperImportResult, BibImportInput, CitationExportInput, CitationExportResult,
    CitationGraphFetchInput, CitationGraphViewData, PaperCreateInput, PaperIngestEvent,
    PaperListFilter, PaperListResponse, PaperNoteUpsertInput, PaperNoteView, PaperSearchInput,
    PaperSearchResponse, PaperUpdateInput, PaperView, ResearchProjectInput, ResearchProjectView,
    S2ApiKeyStatus, ZoteroInspectResult, ZoteroPushInput, ZoteroPushResult, ZoteroScanInput,
};
use crate::state::AppState;
use crate::tasks::{self, ArtifactSummary};

// R1-R5: Research Hub Commands

#[tauri::command]
pub fn research_project_list(state: State<'_, Arc<AppState>>) -> AppResult<Vec<ResearchProjectView>> {
    let conn = state.db_read()?;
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
    let conn = state.db_read()?;
    research::research_paper_list(&conn, filter)
}

#[tauri::command]
pub fn research_paper_get(state: State<'_, Arc<AppState>>, id: String) -> AppResult<PaperView> {
    let conn = state.db_read()?;
    research::research_paper_get(&conn, &id)
}

#[tauri::command]
pub fn research_paper_get_by_material(
    state: State<'_, Arc<AppState>>,
    material_id: String,
) -> AppResult<Option<PaperView>> {
    let conn = state.db_read()?;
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
    let conn = state.db_read()?;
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
    let conn = state.db_read()?;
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
    let conn = state.db_read()?;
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
