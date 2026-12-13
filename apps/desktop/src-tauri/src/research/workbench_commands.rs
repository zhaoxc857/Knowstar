use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tauri::{Emitter, State, ipc::Channel};
use uuid::Uuid;

use crate::db::now_millis;
use crate::error::{AppError, AppResult};
use crate::export::preprocess::normalize_knowstar_markdown;
use crate::research::agents_runner::{
    ApproveScoutCheckpointInput, ApproveScoutCheckpointResult, ClaimAuditorRunResult,
    DatasetArchitectRunResult, DesignAdvisorRunResult, ExperimentAnalystRunResult,
    LiteratureScoutRunResult, ManuscriptDrafterRunResult, PolishManuscriptSectionInput,
    PolishManuscriptSectionResult, RunClaimAuditorInput, RunDatasetArchitectInput,
    RunDesignAdvisorInput, RunExperimentAnalystInput, RunLiteratureScoutInput,
    RunManuscriptDrafterInput, approve_literature_scout_checkpoint,
    polish_manuscript_section_guarded, run_claim_citation_auditor_with_stream,
    run_dataset_architect_with_stream, run_design_advisor_with_stream,
    run_experiment_analyst_with_stream, run_literature_scout_with_stream,
    run_manuscript_drafter_with_stream,
};
use crate::research::epistemic::{
    EpistemicValidateInput, EpistemicValidationReport, validate_epistemic_output,
};
use crate::research::library::{list_papers_unbounded, research_project_get};
use crate::research::linter::{ManuscriptLintReport, run_manuscript_linters};
use crate::research::workbench::{
    ClaimAudit, ManuscriptSection, ManuscriptSectionStatus, ManuscriptSectionUpsertInput,
    PaperEvidence, PaperEvidenceUpsertInput, ResearchCharter, ResearchCharterUpsertInput,
    ResearchDatasetSpec, ResearchDatasetSpecUpsertInput, ResearchExperimentPlan,
    ResearchExperimentPlanUpsertInput, ResearchScreening, ResultFact, ResultFactImportReport,
    ResultFactStatus, ResultFactUpsertInput, ScreeningDecisionItem, ScreeningStage,
    batch_decide_screening, delete_dataset_spec, delete_experiment_plan, ensure_project_exists,
    get_charter, import_result_facts_from_csv, import_result_facts_from_file,
    import_result_facts_from_json, list_claim_audits, list_dataset_specs, list_experiment_plans,
    list_manuscript_sections, list_paper_evidence, list_result_facts, list_screening,
    upsert_charter, upsert_dataset_spec, upsert_experiment_plan, upsert_manuscript_section,
    upsert_paper_evidence, upsert_result_fact,
};
use crate::settings;
use crate::skills::template::resolve_out_lang;
use crate::state::AppState;
use crate::tasks::types::{AGENT_STREAM_EVENT_NAME, AgentStreamEmitter, AgentStreamPayload};
use crate::tasks::{ArtifactDetail, TaskEmitter, TaskEvent, artifact_get};

fn make_workbench_stream_emitter(app: tauri::AppHandle) -> AgentStreamEmitter {
    Arc::new(move |payload: AgentStreamPayload| {
        let _ = app.emit(AGENT_STREAM_EVENT_NAME, &payload);
    })
}

fn make_workbench_task_emitter(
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
                .and_then(|conn| crate::tasks::repo::get_task_view(&conn, task_id).ok()),
        };
        if let Some(view) = task_view_opt {
            let _ = app.emit("task://updated", &view);
        }
    })
}

// ============================================================================
// Pure-DB Helpers (Delete Section + Compile Manuscript to Exportable Artifact)
// ============================================================================

pub fn delete_manuscript_section(
    conn: &Connection,
    project_id: &str,
    section_id: &str,
) -> AppResult<bool> {
    use rusqlite::OptionalExtension;

    let pid = project_id.trim();
    let sid = section_id.trim();
    if pid.is_empty() || sid.is_empty() {
        return Err(AppError::invalid_input(
            "projectId and sectionId cannot be empty",
        ));
    }
    ensure_project_exists(conn, pid)?;
    if let Some((owner_pid, slug, status_raw)) = conn
        .query_row(
            "SELECT project_id, slug, status FROM manuscript_section WHERE id = ?1",
            [sid],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            },
        )
        .optional()?
    {
        if owner_pid != pid {
            return Err(AppError::invalid_input(format!(
                "Manuscript section '{sid}' belongs to a different research project"
            )));
        }
        if ManuscriptSectionStatus::from_db(&status_raw)? == ManuscriptSectionStatus::Locked {
            return Err(AppError::invalid_input(format!(
                "manuscript_section_locked: Manuscript section '{slug}' is locked and cannot be deleted until unlocked"
            )));
        }
    }
    let deleted = conn.execute(
        "DELETE FROM manuscript_section WHERE id = ?1 AND project_id = ?2",
        params![sid, pid],
    )?;
    Ok(deleted > 0)
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompileManuscriptInput {
    pub project_id: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub resolve_facts: Option<bool>,
    #[serde(default)]
    pub include_glossary: Option<bool>,
}

fn strip_claim_markers(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(idx) = rest.find("[claim:") {
        out.push_str(&rest[..idx]);
        let after = &rest[idx + "[claim:".len()..];
        if let Some(end) = after.find(']') {
            rest = after[end + 1..].trim_start_matches(' ');
        } else {
            out.push_str("[claim:");
            rest = after;
            break;
        }
    }
    out.push_str(rest);
    out
}

fn format_fact_replacement(fact: &ResultFact) -> String {
    match fact.status {
        ResultFactStatus::Observed => {
            let mut s = fact.value.clone();
            if let Some(ref unc) = fact.uncertainty
                && !unc.trim().is_empty()
            {
                s.push(' ');
                s.push_str(unc.trim());
            }
            if let Some(ref unit) = fact.unit
                && !unit.trim().is_empty()
            {
                let u = unit.trim();
                if u == "%" {
                    s.push('%');
                } else {
                    s.push(' ');
                    s.push_str(u);
                }
            }
            s
        }
        ResultFactStatus::Pending => format!("[TBD: {}]", fact.fact_code),
        ResultFactStatus::Null => "N/A".to_string(),
    }
}

fn resolve_fact_placeholders(raw: &str, facts_by_code: &HashMap<String, &ResultFact>) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(idx) = rest.find("{{fact:") {
        out.push_str(&rest[..idx]);
        let after = &rest[idx + "{{fact:".len()..];
        if let Some(end) = after.find("}}") {
            let code = after[..end].trim();
            if let Some(fact) = facts_by_code.get(&code.to_ascii_uppercase()) {
                out.push_str(&format_fact_replacement(fact));
            } else {
                out.push_str("{{fact:");
                out.push_str(code);
                out.push_str("}}");
            }
            rest = &after[end + 2..];
        } else {
            out.push_str("{{fact:");
            rest = after;
            break;
        }
    }
    out.push_str(rest);
    out
}

fn extract_cited_chunk_ids(md: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut rest = md;
    while let Some(idx) = rest.find("[[cite:") {
        let after = &rest[idx + "[[cite:".len()..];
        if let Some(end) = after.find("]]") {
            let inner = &after[..end];
            let chunk_id = inner.split('|').next().unwrap_or("").trim();
            if !chunk_id.is_empty() && seen.insert(chunk_id.to_string()) {
                out.push(chunk_id.to_string());
            }
            rest = &after[end + 2..];
        } else {
            break;
        }
    }
    out
}

fn append_ordered_sections(
    parent_id: Option<&str>,
    depth: usize,
    by_parent: &HashMap<Option<String>, Vec<&ManuscriptSection>>,
    visited: &mut HashSet<String>,
    facts_by_code: &HashMap<String, &ResultFact>,
    resolve_facts: bool,
    blocks: &mut Vec<String>,
) {
    let key = parent_id.map(ToOwned::to_owned);
    let Some(children) = by_parent.get(&key) else {
        return;
    };
    let hashes = "#".repeat((depth + 1).min(6));
    for sec in children {
        if !visited.insert(sec.id.clone()) {
            continue;
        }
        let cleaned = strip_claim_markers(&sec.draft_md);
        let body = if resolve_facts {
            resolve_fact_placeholders(&cleaned, facts_by_code)
        } else {
            cleaned
        };
        let mut block = format!("{hashes} {}\n", sec.title.trim());
        if !body.trim().is_empty() {
            block.push('\n');
            block.push_str(body.trim());
            block.push('\n');
        }
        blocks.push(block);
        append_ordered_sections(
            Some(&sec.id),
            depth + 1,
            by_parent,
            visited,
            facts_by_code,
            resolve_facts,
            blocks,
        );
    }
}

/// Compiles the ordered `manuscript_section` tree + glossary + verified `result_fact` bindings
/// into a clean `artifact` record linked to `project_id` so the researcher can 1-click export
/// it via Wave 1's NeurIPS / ICLR / ACL / IEEE LaTeX+BibTeX `.zip` or Typst PDF exporter.
pub fn compile_manuscript_to_artifact(
    conn: &Connection,
    input: CompileManuscriptInput,
) -> AppResult<ArtifactDetail> {
    let project_id = input.project_id.trim().to_string();
    if project_id.is_empty() {
        return Err(AppError::invalid_input("projectId cannot be empty"));
    }

    let project = research_project_get(conn, &project_id)?;
    let charter = get_charter(conn, &project_id)?;
    let sections = list_manuscript_sections(conn, &project_id)?;
    if sections.is_empty() {
        return Err(AppError::invalid_input(
            "Cannot compile manuscript: project has no manuscript sections yet",
        ));
    }

    let facts = list_result_facts(conn, &project_id)?;
    let facts_by_code: HashMap<String, &ResultFact> = facts
        .iter()
        .map(|f| (f.fact_code.to_ascii_uppercase(), f))
        .collect();

    let known_ids: HashSet<&str> = sections.iter().map(|s| s.id.as_str()).collect();
    let mut by_parent: HashMap<Option<String>, Vec<&ManuscriptSection>> = HashMap::new();
    for sec in &sections {
        let effective_parent = sec
            .parent_id
            .as_deref()
            .filter(|pid| known_ids.contains(pid))
            .map(ToOwned::to_owned);
        by_parent.entry(effective_parent).or_default().push(sec);
    }
    for list in by_parent.values_mut() {
        list.sort_by(|a, b| a.ord.cmp(&b.ord).then_with(|| a.id.cmp(&b.id)));
    }

    let resolve_facts = input.resolve_facts.unwrap_or(true);
    let include_glossary = input.include_glossary.unwrap_or(true);

    let title = input
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| project.title.clone());

    let mut blocks: Vec<String> = Vec::new();
    let mut visited = HashSet::new();
    append_ordered_sections(
        None,
        0,
        &by_parent,
        &mut visited,
        &facts_by_code,
        resolve_facts,
        &mut blocks,
    );
    // Include any cycle-orphaned sections defensively
    for sec in &sections {
        if !visited.contains(&sec.id) {
            append_ordered_sections(
                sec.parent_id.as_deref(),
                0,
                &by_parent,
                &mut visited,
                &facts_by_code,
                resolve_facts,
                &mut blocks,
            );
        }
    }

    if include_glossary {
        let mut merged_glossary: BTreeMap<String, String> = BTreeMap::new();
        for sec in &sections {
            for (k, v) in &sec.glossary {
                let kt = k.trim();
                let vt = v.trim();
                if !kt.is_empty() && !vt.is_empty() {
                    merged_glossary
                        .entry(kt.to_string())
                        .or_insert_with(|| vt.to_string());
                }
            }
        }
        if !merged_glossary.is_empty() {
            let mut gl_lines = vec!["# Glossary & Acronyms\n".to_string()];
            for (abbr, def) in merged_glossary {
                gl_lines.push(format!("- **{abbr}**: {def}"));
            }
            blocks.push(gl_lines.join("\n"));
        }
    }

    let raw_md = blocks.join("\n");
    let normalized_md = normalize_knowstar_markdown(&raw_md);
    let cited_ids = extract_cited_chunk_ids(&normalized_md);

    let papers = list_papers_unbounded(conn, Some(&project_id))?;
    let paper_ids: Vec<String> = papers.into_iter().map(|p| p.id).collect();
    let target_venue = charter
        .as_ref()
        .map(|c| c.target_venue.clone())
        .unwrap_or_else(|| "neurips".to_string());

    let out_lang = settings::get_settings(conn)
        .ok()
        .and_then(|s| resolve_out_lang(None, &s).ok())
        .unwrap_or_else(|| "en-US".to_string());

    let metadata_json = serde_json::to_string(&json!({
        "researchProjectId": &project_id,
        "paperIds": &paper_ids,
        "targetVenue": &target_venue,
        "sectionCount": sections.len(),
        "compiledFromWorkbench": true,
        "citedChunkIds": &cited_ids,
        "citationCount": cited_ids.len(),
    }))?;

    let artifact_id = Uuid::now_v7().to_string();
    let now = now_millis();
    conn.execute(
        "INSERT INTO artifact (
            id, course_id, material_id, plan_id, task_id, skill_id, stage,
            output_type, title, content_md, out_lang, detail_tier, metadata_json,
            created_at, updated_at
         ) VALUES (?1, NULL, NULL, NULL, NULL, 'ks.research.manuscript', 'research', 'document', ?2, ?3, ?4, NULL, ?5, ?6, ?6)",
        params![&artifact_id, &title, &normalized_md, &out_lang, &metadata_json, now],
    )?;

    artifact_get(conn, &artifact_id)
}

// ============================================================================
// Tauri Command Inputs
// ============================================================================

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScreeningListInput {
    pub project_id: String,
    #[serde(default)]
    pub stage: Option<ScreeningStage>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScreeningDecideInput {
    pub project_id: String,
    pub decisions: Vec<ScreeningDecisionItem>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportResultFactsFileInput {
    pub project_id: String,
    pub file_path: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportResultFactsTextInput {
    pub project_id: String,
    pub format: String, // "csv" | "tsv" | "json" | "auto"
    pub text: String,
    #[serde(default)]
    pub source_file: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaimAuditsListInput {
    pub project_id: String,
    #[serde(default)]
    pub section_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteSectionResult {
    pub deleted: bool,
}

// ============================================================================
// Tauri Commands (19 Workbench & Agent Commands)
// ============================================================================

// --- Charter ---

#[tauri::command]
pub fn research_charter_get(
    state: State<'_, Arc<AppState>>,
    project_id: String,
) -> AppResult<Option<ResearchCharter>> {
    let conn = state
        .db
        .lock()
        .map_err(|_| AppError::db("DB lock poisoned"))?;
    get_charter(&conn, &project_id)
}

#[tauri::command]
pub fn research_charter_upsert(
    state: State<'_, Arc<AppState>>,
    input: ResearchCharterUpsertInput,
) -> AppResult<ResearchCharter> {
    let conn = state
        .db
        .lock()
        .map_err(|_| AppError::db("DB lock poisoned"))?;
    upsert_charter(&conn, input)
}

// --- Screening & Literature Scout ---

#[tauri::command]
pub fn research_screening_list(
    state: State<'_, Arc<AppState>>,
    input: ScreeningListInput,
) -> AppResult<Vec<ResearchScreening>> {
    let conn = state
        .db
        .lock()
        .map_err(|_| AppError::db("DB lock poisoned"))?;
    list_screening(&conn, &input.project_id, input.stage)
}

#[tauri::command]
pub fn research_screening_decide(
    state: State<'_, Arc<AppState>>,
    input: ScreeningDecideInput,
) -> AppResult<Vec<ResearchScreening>> {
    let mut conn = state
        .db
        .lock()
        .map_err(|_| AppError::db("DB lock poisoned"))?;
    batch_decide_screening(&mut conn, &input.project_id, &input.decisions)
}

#[tauri::command]
pub async fn research_run_literature_scout(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    input: RunLiteratureScoutInput,
    on_event: Channel<TaskEvent>,
) -> AppResult<LiteratureScoutRunResult> {
    let state_arc = Arc::clone(state.inner());
    let stream_emit = make_workbench_stream_emitter(app.clone());
    let emit = make_workbench_task_emitter(app, Arc::clone(&state_arc), on_event);
    run_literature_scout_with_stream(&state_arc, input, emit, Some(stream_emit)).await
}

#[tauri::command]
pub async fn research_approve_scout_checkpoint(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    input: ApproveScoutCheckpointInput,
    on_event: Channel<TaskEvent>,
) -> AppResult<ApproveScoutCheckpointResult> {
    let state_arc = Arc::clone(state.inner());
    let emit = make_workbench_task_emitter(app, Arc::clone(&state_arc), on_event);
    approve_literature_scout_checkpoint(&state_arc, input, emit).await
}

// --- Evidence Matrix ---

#[tauri::command]
pub fn research_evidence_list(
    state: State<'_, Arc<AppState>>,
    project_id: String,
) -> AppResult<Vec<PaperEvidence>> {
    let conn = state
        .db
        .lock()
        .map_err(|_| AppError::db("DB lock poisoned"))?;
    list_paper_evidence(&conn, &project_id)
}

#[tauri::command]
pub fn research_evidence_upsert(
    state: State<'_, Arc<AppState>>,
    input: PaperEvidenceUpsertInput,
) -> AppResult<PaperEvidence> {
    let conn = state
        .db
        .lock()
        .map_err(|_| AppError::db("DB lock poisoned"))?;
    upsert_paper_evidence(&conn, input)
}

// --- Result Facts ---

#[tauri::command]
pub fn research_result_facts_list(
    state: State<'_, Arc<AppState>>,
    project_id: String,
) -> AppResult<Vec<ResultFact>> {
    let conn = state
        .db
        .lock()
        .map_err(|_| AppError::db("DB lock poisoned"))?;
    list_result_facts(&conn, &project_id)
}

#[tauri::command]
pub fn research_result_facts_upsert(
    state: State<'_, Arc<AppState>>,
    input: ResultFactUpsertInput,
) -> AppResult<ResultFact> {
    let conn = state
        .db
        .lock()
        .map_err(|_| AppError::db("DB lock poisoned"))?;
    upsert_result_fact(&conn, input)
}

#[tauri::command]
pub fn research_result_facts_import_file(
    state: State<'_, Arc<AppState>>,
    input: ImportResultFactsFileInput,
) -> AppResult<ResultFactImportReport> {
    let path = PathBuf::from(input.file_path.trim());
    let mut conn = state
        .db
        .lock()
        .map_err(|_| AppError::db("DB lock poisoned"))?;
    import_result_facts_from_file(&mut conn, &input.project_id, &path)
}

#[tauri::command]
pub fn research_result_facts_import_text(
    state: State<'_, Arc<AppState>>,
    input: ImportResultFactsTextInput,
) -> AppResult<ResultFactImportReport> {
    let trimmed = input.text.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid_input("Import text cannot be empty"));
    }
    let fmt = input.format.trim().to_ascii_lowercase();
    let is_json = match fmt.as_str() {
        "json" => true,
        "csv" | "tsv" => false,
        _ => trimmed.starts_with('{') || trimmed.starts_with('['),
    };
    let source_file = input
        .source_file
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| {
            if is_json {
                "pasted-results.json".to_string()
            } else {
                "pasted-results.csv".to_string()
            }
        });

    let mut conn = state
        .db
        .lock()
        .map_err(|_| AppError::db("DB lock poisoned"))?;
    if is_json {
        import_result_facts_from_json(&mut conn, &input.project_id, &source_file, trimmed.as_bytes())
    } else {
        import_result_facts_from_csv(&mut conn, &input.project_id, &source_file, trimmed.as_bytes())
    }
}

// --- Manuscript & Claim Audit ---

#[tauri::command]
pub fn research_manuscript_list(
    state: State<'_, Arc<AppState>>,
    project_id: String,
) -> AppResult<Vec<ManuscriptSection>> {
    let conn = state
        .db
        .lock()
        .map_err(|_| AppError::db("DB lock poisoned"))?;
    list_manuscript_sections(&conn, &project_id)
}

#[tauri::command]
pub fn research_manuscript_upsert(
    state: State<'_, Arc<AppState>>,
    input: ManuscriptSectionUpsertInput,
) -> AppResult<ManuscriptSection> {
    let conn = state
        .db
        .lock()
        .map_err(|_| AppError::db("DB lock poisoned"))?;
    upsert_manuscript_section(&conn, input)
}

#[tauri::command]
pub fn research_manuscript_delete(
    state: State<'_, Arc<AppState>>,
    project_id: String,
    section_id: String,
) -> AppResult<DeleteSectionResult> {
    let conn = state
        .db
        .lock()
        .map_err(|_| AppError::db("DB lock poisoned"))?;
    let deleted = delete_manuscript_section(&conn, &project_id, &section_id)?;
    Ok(DeleteSectionResult { deleted })
}

#[tauri::command]
pub fn research_manuscript_lint(
    state: State<'_, Arc<AppState>>,
    project_id: String,
) -> AppResult<ManuscriptLintReport> {
    let conn = state
        .db
        .lock()
        .map_err(|_| AppError::db("DB lock poisoned"))?;
    run_manuscript_linters(&conn, &project_id)
}

#[tauri::command]
pub fn research_claim_audits_list(
    state: State<'_, Arc<AppState>>,
    input: ClaimAuditsListInput,
) -> AppResult<Vec<ClaimAudit>> {
    let conn = state
        .db
        .lock()
        .map_err(|_| AppError::db("DB lock poisoned"))?;
    list_claim_audits(&conn, &input.project_id, input.section_id.as_deref())
}

#[tauri::command]
pub async fn research_run_claim_auditor(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    input: RunClaimAuditorInput,
    on_event: Channel<TaskEvent>,
) -> AppResult<ClaimAuditorRunResult> {
    let state_arc = Arc::clone(state.inner());
    let stream_emit = make_workbench_stream_emitter(app.clone());
    let emit = make_workbench_task_emitter(app, Arc::clone(&state_arc), on_event);
    run_claim_citation_auditor_with_stream(&state_arc, input, emit, Some(stream_emit)).await
}

#[tauri::command]
pub fn research_manuscript_compile_artifact(
    state: State<'_, Arc<AppState>>,
    input: CompileManuscriptInput,
) -> AppResult<ArtifactDetail> {
    let conn = state
        .db
        .lock()
        .map_err(|_| AppError::db("DB lock poisoned"))?;
    compile_manuscript_to_artifact(&conn, input)
}

// --- P2 Research Writing & Design ---

#[tauri::command]
pub async fn research_run_manuscript_drafter(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    input: RunManuscriptDrafterInput,
    on_event: Channel<TaskEvent>,
) -> AppResult<ManuscriptDrafterRunResult> {
    let state_arc = Arc::clone(state.inner());
    let stream_emit = make_workbench_stream_emitter(app.clone());
    let emit = make_workbench_task_emitter(app, Arc::clone(&state_arc), on_event);
    run_manuscript_drafter_with_stream(&state_arc, input, emit, Some(stream_emit)).await
}

#[tauri::command]
pub async fn research_polish_manuscript_section(
    state: State<'_, Arc<AppState>>,
    input: PolishManuscriptSectionInput,
) -> AppResult<PolishManuscriptSectionResult> {
    let state_arc = Arc::clone(state.inner());
    polish_manuscript_section_guarded(&state_arc, input).await
}

#[tauri::command]
pub async fn research_run_design_advisor(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    input: RunDesignAdvisorInput,
    on_event: Channel<TaskEvent>,
) -> AppResult<DesignAdvisorRunResult> {
    let state_arc = Arc::clone(state.inner());
    let stream_emit = make_workbench_stream_emitter(app.clone());
    let emit = make_workbench_task_emitter(app, Arc::clone(&state_arc), on_event);
    run_design_advisor_with_stream(&state_arc, input, emit, Some(stream_emit)).await
}

// --- Stage 3: Dataset Curation Blackboard & Dataset Architect ---

#[tauri::command]
pub fn research_dataset_specs_list(
    state: State<'_, Arc<AppState>>,
    project_id: String,
) -> AppResult<Vec<ResearchDatasetSpec>> {
    let conn = state
        .db
        .lock()
        .map_err(|_| AppError::db("DB lock poisoned"))?;
    list_dataset_specs(&conn, &project_id)
}

#[tauri::command]
pub fn research_dataset_spec_upsert(
    state: State<'_, Arc<AppState>>,
    input: ResearchDatasetSpecUpsertInput,
) -> AppResult<ResearchDatasetSpec> {
    let conn = state
        .db
        .lock()
        .map_err(|_| AppError::db("DB lock poisoned"))?;
    upsert_dataset_spec(&conn, input)
}

#[tauri::command]
pub fn research_dataset_spec_delete(
    state: State<'_, Arc<AppState>>,
    project_id: String,
    id: String,
) -> AppResult<bool> {
    let conn = state
        .db
        .lock()
        .map_err(|_| AppError::db("DB lock poisoned"))?;
    delete_dataset_spec(&conn, &project_id, &id)
}

#[tauri::command]
pub async fn research_run_dataset_architect(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    input: RunDatasetArchitectInput,
    on_event: Channel<TaskEvent>,
) -> AppResult<DatasetArchitectRunResult> {
    let state_arc = Arc::clone(state.inner());
    let stream_emit = make_workbench_stream_emitter(app.clone());
    let emit = make_workbench_task_emitter(app, Arc::clone(&state_arc), on_event);
    run_dataset_architect_with_stream(&state_arc, input, emit, Some(stream_emit)).await
}

// --- Stage 4: Experiment Matrix Blackboard & Experiment Analyst ---

#[tauri::command]
pub fn research_experiment_plans_list(
    state: State<'_, Arc<AppState>>,
    project_id: String,
) -> AppResult<Vec<ResearchExperimentPlan>> {
    let conn = state
        .db
        .lock()
        .map_err(|_| AppError::db("DB lock poisoned"))?;
    list_experiment_plans(&conn, &project_id)
}

#[tauri::command]
pub fn research_experiment_plan_upsert(
    state: State<'_, Arc<AppState>>,
    input: ResearchExperimentPlanUpsertInput,
) -> AppResult<ResearchExperimentPlan> {
    let conn = state
        .db
        .lock()
        .map_err(|_| AppError::db("DB lock poisoned"))?;
    upsert_experiment_plan(&conn, input)
}

#[tauri::command]
pub fn research_experiment_plan_delete(
    state: State<'_, Arc<AppState>>,
    project_id: String,
    id: String,
) -> AppResult<bool> {
    let conn = state
        .db
        .lock()
        .map_err(|_| AppError::db("DB lock poisoned"))?;
    delete_experiment_plan(&conn, &project_id, &id)
}

#[tauri::command]
pub async fn research_run_experiment_analyst(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    input: RunExperimentAnalystInput,
    on_event: Channel<TaskEvent>,
) -> AppResult<ExperimentAnalystRunResult> {
    let state_arc = Arc::clone(state.inner());
    let stream_emit = make_workbench_stream_emitter(app.clone());
    let emit = make_workbench_task_emitter(app, Arc::clone(&state_arc), on_event);
    run_experiment_analyst_with_stream(&state_arc, input, emit, Some(stream_emit)).await
}

// --- Dual-Track Epistemic Guard Validator ---

#[tauri::command]
pub fn research_validate_epistemic(
    state: State<'_, Arc<AppState>>,
    input: EpistemicValidateInput,
) -> AppResult<EpistemicValidationReport> {
    let conn = state
        .db
        .lock()
        .map_err(|_| AppError::db("DB lock poisoned"))?;
    let app_settings = settings::get_settings(&conn)?;
    let out_lang = resolve_out_lang(input.out_lang.as_deref(), &app_settings)?;
    let obs_refs: Vec<&str> = input
        .observed_identifiers
        .iter()
        .map(String::as_str)
        .collect();
    validate_epistemic_output(
        &conn,
        input.project_id.as_deref(),
        input.mode,
        &input.text,
        &obs_refs,
        &out_lang,
    )
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, HashMap};
    use std::io::Read;
    use std::sync::{Arc, Mutex};

    use tempfile::tempdir;

    use super::*;
    use crate::db::open_memory;
    use crate::export::{AcademicVenue, ExportArtifactRequest, ExportFormat, export_artifact};
    use crate::llm::gateway::LlmGateway;
    use crate::research::library::{research_paper_create, research_project_upsert};
    use crate::research::types::{PaperCreateInput, ResearchProjectInput};
    use crate::research::workbench::{ResearchCharterUpsertInput, upsert_charter};
    use crate::secrets::MemoryStore;
    use crate::sidecar::SidecarManager;

    fn make_state() -> (Arc<AppState>, tempfile::TempDir) {
        let dir = tempdir().unwrap();
        let conn = open_memory().unwrap();
        let http = reqwest::Client::new();
        let llm = Arc::new(LlmGateway::new(http.clone()));
        let state = Arc::new(AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http,
            llm,
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(SidecarManager::new(None)),
            data_dir: dir.path().to_path_buf(),
            resource_dir: None,
            app_version: "0.1.0".to_string(),
        });
        (state, dir)
    }

    #[tokio::test]
    async fn compiles_manuscript_tree_and_exports_to_neurips_and_ieee_latex_zip() {
        let (state, dir) = make_state();

        let (project_id, artifact) = {
            let conn = state.db.lock().unwrap();
            let proj = research_project_upsert(
                &conn,
                ResearchProjectInput {
                    title: "Efficient Sparse Attention".to_string(),
                    ..Default::default()
                },
            )
            .unwrap();
            upsert_charter(
                &conn,
                ResearchCharterUpsertInput {
                    project_id: proj.id.clone(),
                    target_venue: Some("neurips".to_string()),
                    ..Default::default()
                },
            )
            .unwrap();
            let _paper = research_paper_create(
                &conn,
                PaperCreateInput {
                    project_id: Some(proj.id.clone()),
                    title: "Attention Is All You Need".to_string(),
                    authors: Some(vec!["Ashish Vaswani".to_string()]),
                    year: Some(2017),
                    venue: Some("NeurIPS".to_string()),
                    doi: Some("10.48550/arXiv.1706.03762".to_string()),
                    ..Default::default()
                },
            )
            .unwrap();
            upsert_result_fact(
                &conn,
                ResultFactUpsertInput {
                    project_id: proj.id.clone(),
                    fact_code: Some("N001".to_string()),
                    metric: "Top-1 Accuracy".to_string(),
                    value: "94.2".to_string(),
                    uncertainty: Some("±0.3".to_string()),
                    unit: Some("%".to_string()),
                    status: Some(ResultFactStatus::Observed),
                    ..Default::default()
                },
            )
            .unwrap();

            let mut glossary = BTreeMap::new();
            glossary.insert("SFA".to_string(), "Sparse Flash Attention".to_string());
            let intro = upsert_manuscript_section(
                &conn,
                ManuscriptSectionUpsertInput {
                    project_id: proj.id.clone(),
                    ord: Some(0),
                    slug: "intro".to_string(),
                    title: "Introduction".to_string(),
                    draft_md: Some(
                        "[claim:C1] Transformers rely on quadratic self-attention \\cite{vaswani2017attention}."
                            .to_string(),
                    ),
                    glossary: Some(glossary),
                    status: Some(ManuscriptSectionStatus::Audited),
                    ..Default::default()
                },
            )
            .unwrap();
            upsert_manuscript_section(
                &conn,
                ManuscriptSectionUpsertInput {
                    project_id: proj.id.clone(),
                    parent_id: Some(intro.id),
                    ord: Some(1),
                    slug: "results-sub".to_string(),
                    title: "Main Empirical Results".to_string(),
                    draft_md: Some(
                        "Our SFA kernel reaches {{fact:N001}} top-1 accuracy.".to_string(),
                    ),
                    status: Some(ManuscriptSectionStatus::Draft),
                    ..Default::default()
                },
            )
            .unwrap();

            let compiled = compile_manuscript_to_artifact(
                &conn,
                CompileManuscriptInput {
                    project_id: proj.id.clone(),
                    title: None,
                    resolve_facts: Some(true),
                    include_glossary: Some(true),
                },
            )
            .unwrap();
            (proj.id, compiled)
        };

        assert!(artifact.content_md.contains("# Introduction"));
        assert!(artifact.content_md.contains("## Main Empirical Results"));
        assert!(artifact.content_md.contains("94.2 ±0.3%"));
        assert!(!artifact.content_md.contains("[claim:C1]"));
        assert!(artifact.content_md.contains("Sparse Flash Attention"));

        // Export compiled artifact to both NeurIPS and IEEE LaTeX+BibTeX `.zip` bundles
        for (venue, filename, expected_marker) in [
            (AcademicVenue::Neurips, "paper_neurips.zip", "neurips"),
            (AcademicVenue::Ieee, "paper_ieee.zip", "IEEEtran"),
        ] {
            let out_path = dir.path().join(filename);
            let export_res = export_artifact(
                &state,
                ExportArtifactRequest {
                    artifact_ids: vec![artifact.summary.id.clone()],
                    format: ExportFormat::LatexZip,
                    output_path: out_path.display().to_string(),
                    include_citations: true,
                    title: None,
                    venue: Some(venue),
                    project_id: Some(project_id.clone()),
                },
            )
            .await
            .unwrap();
            assert!(export_res.bytes_written > 0);

            let file = std::fs::File::open(&out_path).unwrap();
            let mut archive = zip::ZipArchive::new(file).unwrap();
            let mut main_tex = String::new();
            archive
                .by_name("main.tex")
                .unwrap()
                .read_to_string(&mut main_tex)
                .unwrap();
            assert!(
                main_tex.contains(expected_marker),
                "expected '{expected_marker}' in main.tex for {filename}"
            );
            assert!(main_tex.contains("94.2"));
            assert!(main_tex.contains("\\section{Introduction}"));
            assert!(main_tex.contains("\\subsection{Main Empirical Results}"));

            let mut refs_bib = String::new();
            archive
                .by_name("references.bib")
                .unwrap()
                .read_to_string(&mut refs_bib)
                .unwrap();
            assert!(refs_bib.contains("Attention Is All You Need"));
        }
    }

    #[test]
    fn compile_manuscript_includes_over_500_paper_ids_and_delete_blocks_locked_section() {
        let conn = open_memory().unwrap();
        let proj = research_project_upsert(
            &conn,
            ResearchProjectInput {
                title: "Compile Over 500".to_string(),
                ..Default::default()
            },
        )
        .unwrap();
        let now = now_millis();
        for idx in 1..=515 {
            let pid = format!("p_comp_{idx:04}");
            conn.execute(
                "INSERT INTO paper (id, title, authors_json, year, created_at, updated_at)
                 VALUES (?1, ?2, '[\"Ada\"]', 2025, ?3, ?3)",
                params![pid, format!("Compile Paper {idx}"), now + idx],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO research_project_paper (project_id, paper_id, role, added_at)
                 VALUES (?1, ?2, 'related', ?3)",
                params![&proj.id, pid, now + idx],
            )
            .unwrap();
        }
        let sec = upsert_manuscript_section(
            &conn,
            ManuscriptSectionUpsertInput {
                project_id: proj.id.clone(),
                ord: Some(0),
                slug: "intro".to_string(),
                title: "Introduction".to_string(),
                draft_md: Some("Locked intro body.".to_string()),
                status: Some(ManuscriptSectionStatus::Locked),
                ..Default::default()
            },
        )
        .unwrap();

        let err = delete_manuscript_section(&conn, &proj.id, &sec.id).unwrap_err();
        assert!(err.message.contains("manuscript_section_locked"));

        let compiled = compile_manuscript_to_artifact(
            &conn,
            CompileManuscriptInput {
                project_id: proj.id.clone(),
                title: None,
                resolve_facts: Some(true),
                include_glossary: Some(false),
            },
        )
        .unwrap();
        let meta: serde_json::Value =
            serde_json::from_str(&compiled.metadata_json).unwrap();
        assert_eq!(meta["paperIds"].as_array().unwrap().len(), 515);
    }
}
