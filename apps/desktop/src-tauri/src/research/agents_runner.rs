use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::agents::{AgentBudgets, AgentRegistry, is_prose_write_tool};
use crate::db::now_millis;
use crate::error::{AppError, AppResult};
use crate::llm::{ChatMessage, TextCompletionRequest, Usage};
use crate::providers;
use crate::research::bibtex::build_academic_bibliography;
use crate::research::epistemic::{EpistemicMode, EpistemicValidationReport};
use crate::research::library::{
    create_or_dedup_paper, normalize_arxiv_id, normalize_doi, research_note_list,
    research_paper_list, research_project_add_paper, research_project_get,
};
use crate::research::linter::{ManuscriptLintReport, run_manuscript_linters};
use crate::research::types::{
    PaperCreateInput, PaperListFilter, PaperNoteView, PaperView, ProjectPaperRole,
};
use crate::research::workbench::{
    CharterStatus, ClaimAudit, ClaimAuditStatus, ManuscriptSection, ManuscriptSectionStatus,
    PaperEvidence, PaperEvidenceUpsertInput, ResearchCharter, ResearchDatasetSpec,
    ResearchExperimentPlan, ResearchScreening, ResultFact, ScreeningDecisionItem, ScreeningStage,
    batch_decide_screening, ensure_project_exists, get_charter, list_claim_audits,
    list_dataset_specs, list_experiment_plans, list_manuscript_sections, list_paper_evidence,
    list_result_facts, list_screening, sha256_hex, upsert_paper_evidence,
};
use crate::settings::{self, ModelRole};
use crate::skills::executor::resolve_role_target;
use crate::skills::template::resolve_out_lang;
use crate::state::AppState;
use crate::tasks::agent_loop::{
    AgentLiveEmitter, AgentLoopLiveEvent, AgentLoopOutcome, AgentLoopRequest,
    run_agent_loop_with_events,
};
use crate::tasks::repo::{
    NewTaskStep, checkpoint_step_awaiting_approval, checkpoint_step_completed,
    checkpoint_step_failed, checkpoint_step_running, checkpoint_step_skipped,
    create_task_with_steps, finalize_task_completed, finalize_task_failed, get_task_view,
    mark_task_cancelled,
};
use crate::tasks::runner::{
    register_resume_token, task_approve_checkpoint, unregister_task_token,
};
use crate::tasks::types::{
    AgentStreamEmitter, AgentStreamPayload, TaskEmitter, TaskEvent, TaskStatus, TaskView,
};
use crate::tools::ToolRegistry;
use crate::tools::research_tools::{
    extract_explicit_claims_from_markdown, take_proposed_charter_patch,
};

// ============================================================================
// Request / Response Types
// ============================================================================

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunLiteratureScoutInput {
    pub project_id: String,
    #[serde(default)]
    pub task_goal: Option<String>,
    #[serde(default)]
    pub custom_prompt: Option<String>,
    #[serde(default)]
    pub epistemic_mode: Option<EpistemicMode>,
    #[serde(default)]
    pub out_lang: Option<String>,
    #[serde(default)]
    pub max_turns: Option<u32>,
    #[serde(default)]
    pub max_tool_calls: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiteratureScoutRunResult {
    pub task: TaskView,
    pub outcome: AgentLoopOutcome,
    pub candidates: Vec<ResearchScreening>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApproveScoutCheckpointInput {
    pub task_id: String,
    pub project_id: String,
    pub decisions: Vec<ScreeningDecisionItem>,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApproveScoutCheckpointResult {
    pub task: TaskView,
    pub updated_screenings: Vec<ResearchScreening>,
    pub seeded_evidence: Vec<PaperEvidence>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunClaimAuditorInput {
    pub project_id: String,
    #[serde(default)]
    pub section_ids: Option<Vec<String>>,
    #[serde(default)]
    pub force_recheck: bool,
    #[serde(default)]
    pub custom_prompt: Option<String>,
    #[serde(default)]
    pub epistemic_mode: Option<EpistemicMode>,
    #[serde(default)]
    pub out_lang: Option<String>,
    #[serde(default)]
    pub max_turns: Option<u32>,
    #[serde(default)]
    pub max_tool_calls: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ExtractedManuscriptClaim {
    pub section_id: String,
    pub section_title: String,
    pub claim_code: String,
    pub claim_text: String,
    pub claim_hash: String,
    pub explicit_marker: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaimAuditorRunResult {
    pub task: TaskView,
    pub lint_report: ManuscriptLintReport,
    pub extracted_claims_count: usize,
    pub skipped_claims_count: usize,
    pub delta_claims_count: usize,
    pub llm_called: bool,
    pub outcome: Option<AgentLoopOutcome>,
    pub audits: Vec<ClaimAudit>,
}

// ============================================================================
// Context Formatters
// ============================================================================

fn format_charter_context(project_title: &str, charter: Option<&ResearchCharter>) -> String {
    let Some(c) = charter else {
        return format!(
            "Project: {project_title}\nNo formal research_charter saved yet; infer initial scope from project title and user goal.\nTarget venue: neurips"
        );
    };
    let mut lines = vec![
        format!("Project: {project_title}"),
        format!("Target Venue: {}", c.target_venue),
        format!("Charter Status: {}", c.status.as_str()),
    ];
    if let Some(ref rq) = c.rq {
        lines.push(format!("Research Question (RQ): {rq}"));
    }
    if !c.sub_questions.is_empty() {
        lines.push("Sub-questions:".to_string());
        for (i, sq) in c.sub_questions.iter().enumerate() {
            lines.push(format!("  {}. {sq}", i + 1));
        }
    }
    if let Some(ref s_in) = c.scope_in {
        lines.push(format!("Scope In: {s_in}"));
    }
    if let Some(ref s_out) = c.scope_out {
        lines.push(format!("Scope Out: {s_out}"));
    }
    if !c.screening_criteria.is_null() && c.screening_criteria != json!({}) {
        lines.push(format!(
            "Screening Criteria JSON: {}",
            serde_json::to_string(&c.screening_criteria).unwrap_or_default()
        ));
    }
    lines.join("\n")
}

fn format_existing_papers_context(
    project_papers: &[crate::research::types::PaperView],
    library_papers: &[crate::research::types::PaperView],
    existing_screening: &[ResearchScreening],
) -> String {
    let mut lines = Vec::new();
    lines.push(format!(
        "Project papers already attached ({}):",
        project_papers.len()
    ));
    for p in project_papers.iter().take(60) {
        let id_hint = p
            .doi
            .as_deref()
            .map(|d| format!("doi:{d}"))
            .or_else(|| p.arxiv_id.as_deref().map(|a| format!("arxiv:{a}")))
            .unwrap_or_else(|| p.id.clone());
        lines.push(format!(
            "- [{}] {} ({:?}, paperId={})",
            id_hint, p.title, p.year, p.id
        ));
    }

    let proj_ids: HashSet<&str> = project_papers.iter().map(|p| p.id.as_str()).collect();
    let other_lib: Vec<_> = library_papers
        .iter()
        .filter(|p| !proj_ids.contains(p.id.as_str()))
        .take(40)
        .collect();
    if !other_lib.is_empty() {
        lines.push(format!(
            "\nOther papers already in local library ({}):",
            other_lib.len()
        ));
        for p in other_lib {
            let id_hint = p
                .doi
                .as_deref()
                .map(|d| format!("doi:{d}"))
                .or_else(|| p.arxiv_id.as_deref().map(|a| format!("arxiv:{a}")))
                .unwrap_or_else(|| p.id.clone());
            lines.push(format!(
                "- [{}] {} ({:?}, paperId={})",
                id_hint, p.title, p.year, p.id
            ));
        }
    }

    if !existing_screening.is_empty() {
        lines.push(format!(
            "\nExisting screening pool entries ({}):",
            existing_screening.len()
        ));
        for s in existing_screening.iter().take(80) {
            lines.push(format!(
                "- [stage={}, decided_by={}, ext={:?}] {} ({:?})",
                s.stage.as_str(),
                s.decided_by,
                s.external_id,
                s.title,
                s.year
            ));
        }
    }

    lines.join("\n")
}

fn format_result_facts_summary(facts: &[ResultFact]) -> String {
    if facts.is_empty() {
        return "No deterministic result_fact rows registered yet.".to_string();
    }
    let mut lines = Vec::with_capacity(facts.len() + 1);
    lines.push(format!("Registered result_fact rows ({}):", facts.len()));
    for f in facts.iter().take(100) {
        let unc = f
            .uncertainty
            .as_deref()
            .map(|u| format!(" {u}"))
            .unwrap_or_default();
        let unit = f.unit.as_deref().unwrap_or("");
        let cond = f
            .condition
            .as_deref()
            .map(|c| format!(" [cond: {c}]"))
            .unwrap_or_default();
        lines.push(format!(
            "- {{{{fact:{}}}}}: {} = {}{}{} (status={}){}",
            f.fact_code,
            f.metric,
            f.value,
            unc,
            unit,
            f.status.as_str(),
            cond
        ));
    }
    lines.join("\n")
}

// ============================================================================
// 1. LiteratureScoutAgent Orchestrator + HITL PRISMA Checkpoint Approval
// ============================================================================

fn make_research_agent_live_emitter(
    on_stream: &Option<AgentStreamEmitter>,
    task_id: &str,
    step_id: &str,
    agent_id: &str,
) -> Option<AgentLiveEmitter> {
    let emitter = on_stream.as_ref()?.clone();
    let tid = task_id.to_string();
    let sid = step_id.to_string();
    let aid = agent_id.to_string();
    Some(Arc::new(move |event: AgentLoopLiveEvent| {
        emitter(AgentStreamPayload {
            session_id: None,
            task_id: Some(tid.clone()),
            step_id: Some(sid.clone()),
            agent_id: aid.clone(),
            event,
        });
    }))
}

pub async fn run_literature_scout(
    state: &Arc<AppState>,
    req: RunLiteratureScoutInput,
    emit: TaskEmitter,
) -> AppResult<LiteratureScoutRunResult> {
    run_literature_scout_with_stream(state, req, emit, None).await
}

pub async fn run_literature_scout_with_stream(
    state: &Arc<AppState>,
    req: RunLiteratureScoutInput,
    emit: TaskEmitter,
    on_stream: Option<AgentStreamEmitter>,
) -> AppResult<LiteratureScoutRunResult> {
    let tools = ToolRegistry::with_research_tools();
    run_literature_scout_with_tools_and_stream(state, req, &tools, emit, on_stream).await
}

pub async fn run_literature_scout_with_tools(
    state: &Arc<AppState>,
    req: RunLiteratureScoutInput,
    tool_registry: &ToolRegistry,
    emit: TaskEmitter,
) -> AppResult<LiteratureScoutRunResult> {
    run_literature_scout_with_tools_and_stream(state, req, tool_registry, emit, None).await
}

pub async fn run_literature_scout_with_tools_and_stream(
    state: &Arc<AppState>,
    req: RunLiteratureScoutInput,
    tool_registry: &ToolRegistry,
    emit: TaskEmitter,
    on_stream: Option<AgentStreamEmitter>,
) -> AppResult<LiteratureScoutRunResult> {
    let project_id = req.project_id.trim().to_string();
    if project_id.is_empty() {
        return Err(AppError::invalid_input("projectId cannot be empty"));
    }

    // 1. Pre-hydrate charter, existing papers, and existing screening pool (short-lived DB lock)
    let (project_title, out_lang, charter_ctx, existing_papers_ctx, task_view, agent_step_id, cp_step_id) = {
        let mut conn = state
            .db
            .lock()
            .map_err(|_| AppError::db("DB lock poisoned"))?;
        let project = research_project_get(&conn, &project_id)?;
        let app_settings = settings::get_settings(&conn)?;
        let out_lang = resolve_out_lang(req.out_lang.as_deref(), &app_settings)?;
        let charter = get_charter(&conn, &project_id)?;
        let project_papers = research_paper_list(
            &conn,
            Some(PaperListFilter {
                project_id: Some(project_id.clone()),
                limit: Some(200),
                ..Default::default()
            }),
        )?
        .items;
        let library_papers = research_paper_list(
            &conn,
            Some(PaperListFilter {
                limit: Some(200),
                ..Default::default()
            }),
        )?
        .items;
        let existing_screening = list_screening(&conn, &project_id, None)?;

        let charter_ctx = format_charter_context(&project.title, charter.as_ref());
        let existing_papers_ctx =
            format_existing_papers_context(&project_papers, &library_papers, &existing_screening);

        let task_id = Uuid::now_v7().to_string();
        let agent_step_id = Uuid::now_v7().to_string();
        let cp_step_id = Uuid::now_v7().to_string();
        let params_json = serde_json::to_string(&json!({
            "agentId": "literature-scout",
            "projectId": &project_id,
            "outLang": &out_lang,
            "taskGoal": &req.task_goal,
            "customPrompt": &req.custom_prompt,
        }))?;
        let steps = vec![
            NewTaskStep {
                id: agent_step_id.clone(),
                step_key: "literature_scout".to_string(),
                ord: 0,
                title: "Literature Scout".to_string(),
                step_kind: "agent_loop".to_string(),
                input_json: json!({ "agentId": "literature-scout", "projectId": &project_id })
                    .to_string(),
            },
            NewTaskStep {
                id: cp_step_id.clone(),
                step_key: "hitl_screening_approval".to_string(),
                ord: 1,
                title: "PRISMA Screening Approval".to_string(),
                step_kind: "checkpoint".to_string(),
                input_json: json!({ "kind": "prisma_screening_approval", "projectId": &project_id })
                    .to_string(),
            },
        ];

        let title = format!("Literature Scout · {}", project.title);
        let task_view = create_task_with_steps(
            &mut conn,
            &task_id,
            "agent",
            Some("literature-scout"),
            "research_project",
            &project_id,
            &title,
            &params_json,
            4_000,
            2_000,
            0.0,
            &steps,
        )?;
        (
            project.title,
            out_lang,
            charter_ctx,
            existing_papers_ctx,
            task_view,
            agent_step_id,
            cp_step_id,
        )
    };

    let task_id = task_view.id.clone();
    let cancel = register_resume_token(state, &task_id)?;
    emit(TaskEvent::Started {
        task: task_view.clone(),
    });

    // 2. Mark agent_loop step running
    {
        let conn = state
            .db
            .lock()
            .map_err(|_| AppError::db("DB lock poisoned"))?;
        checkpoint_step_running(&conn, &task_id, &agent_step_id)?;
    }
    emit(TaskEvent::StepStarted {
        task_id: task_id.clone(),
        step_id: agent_step_id.clone(),
        step_key: "literature_scout".to_string(),
        title: "Literature Scout".to_string(),
        completed_steps: 0,
        total_steps: 2,
    });

    let budgets_override = if req.max_turns.is_some() || req.max_tool_calls.is_some() {
        Some(AgentBudgets {
            max_turns: req.max_turns.unwrap_or(0),
            max_tool_calls: req.max_tool_calls.unwrap_or(0),
            max_total_tokens: 0,
        })
    } else {
        None
    };

    let task_goal = req.task_goal.clone().unwrap_or_else(|| {
        format!(
            "Discover relevant literature for project '{project_title}', perform citation snowballing on top seeds, and log PRISMA screening proposals."
        )
    });

    let live_cb = make_research_agent_live_emitter(
        &on_stream,
        &task_id,
        &agent_step_id,
        "literature-scout",
    );
    let loop_res = run_agent_loop_with_events(
        state,
        AgentLoopRequest {
            agent_id: "literature-scout".to_string(),
            scope_kind: "research_project".to_string(),
            scope_id: project_id.clone(),
            task_id: Some(task_id.clone()),
            step_id: Some(agent_step_id.clone()),
            session_id: None,
            role_override: None,
            out_lang,
            prompt_context: json!({
                "charterContext": charter_ctx,
                "existingPapersContext": existing_papers_ctx,
                "taskGoal": task_goal,
                "customPrompt": req.custom_prompt,
            }),
            budgets_override,
            temperature: Some(0.2),
            max_tokens_per_turn: None,
            epistemic_mode: req.epistemic_mode,
        },
        tool_registry,
        &cancel,
        live_cb,
    )
    .await;

    let outcome = match loop_res {
        Ok(o) => o,
        Err(err) => {
            unregister_task_token(state, &task_id);
            if err.code == "cancelled" || cancel.is_cancelled() {
                let view = {
                    let mut conn = state
                        .db
                        .lock()
                        .map_err(|_| AppError::db("DB lock poisoned"))?;
                    mark_task_cancelled(&mut conn, &task_id)?
                };
                emit(TaskEvent::Cancelled { task: view });
            } else {
                let view = {
                    let mut conn = state
                        .db
                        .lock()
                        .map_err(|_| AppError::db("DB lock poisoned"))?;
                    let _ = checkpoint_step_failed(
                        &mut conn,
                        &task_id,
                        &agent_step_id,
                        err.code,
                        &err.message,
                    );
                    finalize_task_failed(&conn, &task_id, err.code, &err.message)?
                };
                emit(TaskEvent::Failed {
                    task: view,
                    code: err.code.to_string(),
                    message: err.message.clone(),
                });
            }
            return Err(err);
        }
    };

    // 3. Persist agent_loop step completion & pause at HITL Checkpoint (`awaiting_approval`)
    let outcome_json = serde_json::to_string(&outcome)?;
    let (done_cnt, total_cnt, candidates, awaiting_view) = {
        let mut conn = state
            .db
            .lock()
            .map_err(|_| AppError::db("DB lock poisoned"))?;
        let (done_cnt, total_cnt) = checkpoint_step_completed(
            &mut conn,
            &task_id,
            &agent_step_id,
            &outcome_json,
            outcome.prompt_tokens,
            outcome.completion_tokens,
            outcome.cost_cny,
        )?;
        let candidates = list_screening(&conn, &project_id, None)?;
        let mut counts = HashMap::<&'static str, usize>::new();
        for c in &candidates {
            *counts.entry(c.stage.as_str()).or_insert(0) += 1;
        }
        let payload_json = serde_json::to_string(&json!({
            "stepId": "hitl_screening_approval",
            "kind": "prisma_screening_approval",
            "agentId": "literature-scout",
            "projectId": &project_id,
            "summary": &outcome.final_text,
            "stopReason": &outcome.stop_reason,
            "turnsUsed": outcome.turns_used,
            "toolCallsUsed": outcome.tool_calls_used,
            "candidateCount": candidates.len(),
            "stageCounts": counts,
            "candidates": &candidates,
        }))?;
        let awaiting_view =
            checkpoint_step_awaiting_approval(&mut conn, &task_id, &cp_step_id, &payload_json)?;
        (done_cnt, total_cnt, candidates, awaiting_view)
    };

    unregister_task_token(state, &task_id);

    emit(TaskEvent::StepCompleted {
        task_id: task_id.clone(),
        step_id: agent_step_id,
        step_key: "literature_scout".to_string(),
        completed_steps: done_cnt,
        total_steps: total_cnt,
    });
    emit(TaskEvent::StepStarted {
        task_id: task_id.clone(),
        step_id: cp_step_id,
        step_key: "hitl_screening_approval".to_string(),
        title: "PRISMA Screening Approval".to_string(),
        completed_steps: awaiting_view.completed_steps,
        total_steps: awaiting_view.total_steps,
    });

    Ok(LiteratureScoutRunResult {
        task: awaiting_view,
        outcome,
        candidates,
    })
}

/// Applies human PRISMA screening decisions (`decided_by = "human"`), seeds library papers &
/// `paper_evidence` matrix rows for approved entries (`ta_in` / `ft_in`), and approves the
/// paused HITL checkpoint via `task_approve_checkpoint`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct ClassifiedExternalId {
    doi: Option<String>,
    arxiv_id: Option<String>,
    openalex_id: Option<String>,
    s2_id: Option<String>,
}

fn is_strict_doi_core(s: &str) -> bool {
    let Some(after_10) = s.strip_prefix("10.") else {
        return false;
    };
    let Some((registrant, suffix)) = after_10.split_once('/') else {
        return false;
    };
    (4..=9).contains(&registrant.len())
        && registrant.chars().all(|c| c.is_ascii_digit())
        && !suffix.trim().is_empty()
        && !suffix.chars().any(|c| c.is_whitespace() || c.is_control())
}

fn is_strict_arxiv_core(s: &str) -> bool {
    if let Some((left, right)) = s.split_once('.') {
        return left.len() == 4
            && left.chars().all(|c| c.is_ascii_digit())
            && (4..=5).contains(&right.len())
            && right.chars().all(|c| c.is_ascii_digit());
    }
    if let Some((arch, num)) = s.split_once('/') {
        let valid_arch = if let Some((cat, subj)) = arch.split_once('.') {
            (2..=16).contains(&cat.len())
                && cat.chars().all(|c| c.is_ascii_lowercase() || c == '-')
                && subj.len() == 2
                && subj.chars().all(|c| c.is_ascii_lowercase())
        } else {
            (2..=16).contains(&arch.len())
                && arch.chars().all(|c| c.is_ascii_lowercase() || c == '-')
        };
        return valid_arch && num.len() == 7 && num.chars().all(|c| c.is_ascii_digit());
    }
    false
}

fn classify_screening_external_id(raw: Option<&str>) -> ClassifiedExternalId {
    let Some(trimmed) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return ClassifiedExternalId::default();
    };
    let lower = trimmed.to_ascii_lowercase();

    // 1. Explicit DOI URL / `doi:` prefix / bare `10.<4-9 digits>/...`
    if lower.starts_with("https://doi.org/")
        || lower.starts_with("http://doi.org/")
        || lower.starts_with("https://dx.doi.org/")
        || lower.starts_with("http://dx.doi.org/")
        || lower.starts_with("doi:")
        || lower.starts_with("10.")
    {
        if let Some(norm_doi) = normalize_doi(Some(trimmed))
            && is_strict_doi_core(&norm_doi)
        {
            return ClassifiedExternalId {
                doi: Some(norm_doi),
                ..Default::default()
            };
        }
        return ClassifiedExternalId::default();
    }

    // 2. Explicit arXiv URL / `arxiv:` prefix
    if lower.starts_with("https://arxiv.org/abs/")
        || lower.starts_with("http://arxiv.org/abs/")
        || lower.starts_with("https://arxiv.org/pdf/")
        || lower.starts_with("http://arxiv.org/pdf/")
        || lower.starts_with("arxiv:")
    {
        if let Some(norm_ax) = normalize_arxiv_id(Some(trimmed))
            && is_strict_arxiv_core(&norm_ax)
        {
            return ClassifiedExternalId {
                arxiv_id: Some(norm_ax),
                ..Default::default()
            };
        }
        return ClassifiedExternalId::default();
    }

    // 3. OpenAlex Work ID (`https://openalex.org/W...`, `openalex:W...`, or bare `W<digits>`)
    if lower.starts_with("https://openalex.org/w") || lower.starts_with("http://openalex.org/w") {
        let tail = trimmed.rsplit('/').next().unwrap_or("");
        if tail.len() >= 2
            && (tail.starts_with('W') || tail.starts_with('w'))
            && tail[1..].chars().all(|c| c.is_ascii_digit())
        {
            return ClassifiedExternalId {
                openalex_id: Some(format!("https://openalex.org/W{}", &tail[1..])),
                ..Default::default()
            };
        }
        return ClassifiedExternalId::default();
    }
    if let Some(after_oa) = lower.strip_prefix("openalex:") {
        let rest = after_oa.trim();
        if let Some(digits) = rest.strip_prefix('w')
            && !digits.is_empty()
            && digits.chars().all(|c| c.is_ascii_digit())
        {
            return ClassifiedExternalId {
                openalex_id: Some(format!("W{digits}")),
                ..Default::default()
            };
        }
        return ClassifiedExternalId::default();
    }
    if (trimmed.starts_with('W') || trimmed.starts_with('w'))
        && trimmed.len() >= 2
        && trimmed[1..].chars().all(|c| c.is_ascii_digit())
    {
        return ClassifiedExternalId {
            openalex_id: Some(format!("W{}", &trimmed[1..])),
            ..Default::default()
        };
    }

    // 4. Bare arXiv ID (`YYMM.NNNN(N)(vD)?` or `<archive>/YYMMNNN(vD)?`)
    if let Some(norm_ax) = normalize_arxiv_id(Some(trimmed))
        && is_strict_arxiv_core(&norm_ax)
    {
        return ClassifiedExternalId {
            arxiv_id: Some(norm_ax),
            ..Default::default()
        };
    }

    // 5. Semantic Scholar 40-hex SHA-1 / `s2:...` / `CorpusId:...`
    if trimmed.len() == 40 && trimmed.chars().all(|c| c.is_ascii_hexdigit()) {
        return ClassifiedExternalId {
            s2_id: Some(trimmed.to_ascii_lowercase()),
            ..Default::default()
        };
    }
    if let Some(s2_rest) = lower.strip_prefix("s2:") {
        let s2_clean = s2_rest.trim();
        if !s2_clean.is_empty() {
            return ClassifiedExternalId {
                s2_id: Some(s2_clean.to_string()),
                ..Default::default()
            };
        }
    }
    if lower.starts_with("corpusid:") {
        return ClassifiedExternalId {
            s2_id: Some(trimmed.to_string()),
            ..Default::default()
        };
    }

    ClassifiedExternalId::default()
}

pub async fn approve_literature_scout_checkpoint(
    state: &Arc<AppState>,
    req: ApproveScoutCheckpointInput,
    emit: TaskEmitter,
) -> AppResult<ApproveScoutCheckpointResult> {
    let task_id = req.task_id.trim().to_string();
    let project_id = req.project_id.trim().to_string();
    if task_id.is_empty() || project_id.is_empty() {
        return Err(AppError::invalid_input(
            "taskId and projectId cannot be empty",
        ));
    }

    let (updated_screenings, seeded_evidence, decision_json) = {
        let mut conn = state
            .db
            .lock()
            .map_err(|_| AppError::db("DB lock poisoned"))?;
        let task = get_task_view(&conn, &task_id)?;
        if task.status != TaskStatus::AwaitingApproval {
            return Err(AppError::task_invalid_state(format!(
                "Scout task '{task_id}' is not awaiting approval (status: {})",
                task.status.as_str()
            )));
        }
        if task.scope_id != project_id {
            return Err(AppError::invalid_input(format!(
                "Scout task '{task_id}' belongs to scope '{}', not project '{project_id}'",
                task.scope_id
            )));
        }

        // Enforce human authorship on all decisions
        let human_decisions: Vec<ScreeningDecisionItem> = req
            .decisions
            .iter()
            .map(|d| ScreeningDecisionItem {
                screening_id: d.screening_id.clone(),
                stage: d.stage,
                reason: d.reason.clone(),
                decided_by: Some("human".to_string()),
            })
            .collect();

        let mut updated = batch_decide_screening(&mut conn, &project_id, &human_decisions)?;

        // Seed library paper & paper_evidence for approved (`ta_in` | `ft_in`) screenings
        let existing_evidence_paper_ids: HashSet<String> = list_paper_evidence(&conn, &project_id)?
            .into_iter()
            .map(|e| e.paper_id)
            .collect();
        let mut seeded_evidence: Vec<PaperEvidence> = Vec::new();
        let mut seeded_paper_ids: Vec<String> = Vec::new();

        for rec in &mut updated {
            if !matches!(rec.stage, ScreeningStage::TaIn | ScreeningStage::FtIn) {
                continue;
            }
            let paper_id = if let Some(ref existing_pid) = rec.paper_id {
                let _ = research_project_add_paper(
                    &conn,
                    &project_id,
                    existing_pid,
                    Some(ProjectPaperRole::Related.as_str()),
                );
                existing_pid.clone()
            } else {
                let classified = classify_screening_external_id(rec.external_id.as_deref());
                let (paper, _) = create_or_dedup_paper(
                    &conn,
                    PaperCreateInput {
                        project_id: Some(project_id.clone()),
                        role: Some(ProjectPaperRole::Related),
                        title: rec.title.clone(),
                        authors: if rec.authors.is_empty() {
                            None
                        } else {
                            Some(rec.authors.clone())
                        },
                        year: rec.year,
                        venue: rec.venue.clone(),
                        doi: classified.doi,
                        arxiv_id: classified.arxiv_id,
                        openalex_id: classified.openalex_id,
                        s2_id: classified.s2_id,
                        source_provider: Some("literature_scout".to_string()),
                        ..Default::default()
                    },
                )?;
                conn.execute(
                    "UPDATE research_screening SET paper_id = ?1 WHERE id = ?2",
                    params![&paper.id, &rec.id],
                )?;
                rec.paper_id = Some(paper.id.clone());
                paper.id
            };

            seeded_paper_ids.push(paper_id.clone());

            if !existing_evidence_paper_ids.contains(&paper_id) {
                let ev = upsert_paper_evidence(
                    &conn,
                    PaperEvidenceUpsertInput {
                        id: None,
                        project_id: project_id.clone(),
                        paper_id: paper_id.clone(),
                        problem: rec.reason.clone(),
                        verified_by_human: Some(false),
                        ..Default::default()
                    },
                )?;
                seeded_evidence.push(ev);
            }
        }

        let approved_count = updated
            .iter()
            .filter(|r| matches!(r.stage, ScreeningStage::TaIn | ScreeningStage::FtIn))
            .count();
        let excluded_count = updated
            .iter()
            .filter(|r| matches!(r.stage, ScreeningStage::TaOut | ScreeningStage::FtOut))
            .count();
        let decision_json = serde_json::to_string(&json!({
            "approved": true,
            "decidedBy": "human",
            "approvedCount": approved_count,
            "excludedCount": excluded_count,
            "seededPaperIds": seeded_paper_ids,
            "note": req.note,
            "decisions": &human_decisions,
        }))?;
        (updated, seeded_evidence, decision_json)
    };

    let completed_task = task_approve_checkpoint(state, &task_id, &decision_json, emit).await?;

    Ok(ApproveScoutCheckpointResult {
        task: completed_task,
        updated_screenings,
        seeded_evidence,
    })
}

// ============================================================================
// 2. ClaimCitationAuditorAgent Orchestrator (Deterministic -> Delta -> Isolated)
// ============================================================================

fn line_has_evidence_binding(line: &str) -> bool {
    line.contains("[[cite:")
        || line.contains("{{fact:")
        || line.contains("\\cite{")
        || line.contains("\\citep{")
        || line.contains("\\citet{")
}

/// Deterministically extracts explicit `[claim:C#]` claims and key factual statements
/// citing `[[cite:...]]`, `\cite{...}`, or `{{fact:N###}}` from manuscript sections,
/// computing a canonical SHA-256 `claim_hash` for delta-only auditing.
pub fn extract_manuscript_claims(sections: &[ManuscriptSection]) -> Vec<ExtractedManuscriptClaim> {
    let mut out = Vec::new();
    let mut seen_explicit: HashSet<(String, String, String)> = HashSet::new();
    let mut seen_implicit: HashSet<(String, String)> = HashSet::new();
    let mut auto_seq: usize = 1;

    for sec in sections {
        let mut in_fence = false;
        for raw_line in sec.draft_md.lines() {
            let trimmed = raw_line.trim();
            if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
                in_fence = !in_fence;
                continue;
            }
            if in_fence || trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }

            let explicit_claims = extract_explicit_claims_from_markdown(trimmed);
            if !explicit_claims.is_empty() {
                for (code, clean, hash) in explicit_claims {
                    if seen_explicit.insert((sec.id.clone(), code.clone(), hash.clone())) {
                        out.push(ExtractedManuscriptClaim {
                            section_id: sec.id.clone(),
                            section_title: sec.title.clone(),
                            claim_code: code,
                            claim_text: clean,
                            claim_hash: hash,
                            explicit_marker: true,
                        });
                    }
                }
                continue;
            }

            if line_has_evidence_binding(trimmed) {
                let clean = trimmed
                    .trim_start_matches(['-', '*', '>'])
                    .trim()
                    .to_string();
                if !clean.is_empty() {
                    let hash = sha256_hex(clean.as_bytes());
                    if seen_implicit.insert((sec.id.clone(), hash.clone())) {
                        let code = format!("C{auto_seq:03}");
                        auto_seq += 1;
                        out.push(ExtractedManuscriptClaim {
                            section_id: sec.id.clone(),
                            section_title: sec.title.clone(),
                            claim_code: code,
                            claim_text: clean,
                            claim_hash: hash,
                            explicit_marker: false,
                        });
                    }
                }
            }
        }
    }

    out
}

pub async fn run_claim_citation_auditor(
    state: &Arc<AppState>,
    req: RunClaimAuditorInput,
    emit: TaskEmitter,
) -> AppResult<ClaimAuditorRunResult> {
    run_claim_citation_auditor_with_stream(state, req, emit, None).await
}

pub async fn run_claim_citation_auditor_with_stream(
    state: &Arc<AppState>,
    req: RunClaimAuditorInput,
    emit: TaskEmitter,
    on_stream: Option<AgentStreamEmitter>,
) -> AppResult<ClaimAuditorRunResult> {
    let tools = ToolRegistry::with_research_tools();
    run_claim_citation_auditor_with_tools_and_stream(state, req, &tools, emit, on_stream).await
}

pub async fn run_claim_citation_auditor_with_tools(
    state: &Arc<AppState>,
    req: RunClaimAuditorInput,
    tool_registry: &ToolRegistry,
    emit: TaskEmitter,
) -> AppResult<ClaimAuditorRunResult> {
    run_claim_citation_auditor_with_tools_and_stream(state, req, tool_registry, emit, None).await
}

pub async fn run_claim_citation_auditor_with_tools_and_stream(
    state: &Arc<AppState>,
    req: RunClaimAuditorInput,
    tool_registry: &ToolRegistry,
    emit: TaskEmitter,
    on_stream: Option<AgentStreamEmitter>,
) -> AppResult<ClaimAuditorRunResult> {
    let project_id = req.project_id.trim().to_string();
    if project_id.is_empty() {
        return Err(AppError::invalid_input("projectId cannot be empty"));
    }

    // Enforce zero prose-write tool isolation before running anything
    let auditor_manifest = AgentRegistry::builtin()
        .get("claim-citation-auditor")
        .cloned()
        .ok_or_else(|| {
            AppError::new("agent_not_found", "Missing built-in claim-citation-auditor")
        })?;
    if let Some(forbidden) = auditor_manifest
        .allowed_tools
        .iter()
        .find(|t| is_prose_write_tool(t))
    {
        return Err(AppError::new(
            "tool_access_denied",
            format!("Auditor manifest contains forbidden prose-write tool '{forbidden}'"),
        ));
    }

    // Step 1 (100% free & deterministic) + Step 2 (Delta-only claim extraction)
    let (
        out_lang,
        lint_report,
        charter_ctx,
        result_facts_summary,
        all_claims,
        delta_claims,
        skipped_claims_count,
        all_sections_empty,
        sections_snapshot,
        task_view,
        lint_step_id,
        audit_step_id,
    ) = {
        let mut conn = state
            .db
            .lock()
            .map_err(|_| AppError::db("DB lock poisoned"))?;
        let project = research_project_get(&conn, &project_id)?;
        let app_settings = settings::get_settings(&conn)?;
        let out_lang = resolve_out_lang(req.out_lang.as_deref(), &app_settings)?;
        let charter = get_charter(&conn, &project_id)?;
        let facts = list_result_facts(&conn, &project_id)?;
        let lint_report = run_manuscript_linters(&conn, &project_id)?;

        let mut sections = list_manuscript_sections(&conn, &project_id)?;
        if let Some(ref filter_ids) = req.section_ids
            && !filter_ids.is_empty()
        {
            let allowed_set: HashSet<&str> = filter_ids.iter().map(String::as_str).collect();
            sections.retain(|s| allowed_set.contains(s.id.as_str()));
        }

        let all_sections_empty = sections.iter().all(|s| s.draft_md.trim().is_empty());

        let existing_audits = list_claim_audits(&conn, &project_id, None)?;
        let existing_hashes: HashSet<(String, String)> = existing_audits
            .iter()
            .filter(|a| a.audit_status != ClaimAuditStatus::Unverified)
            .filter_map(|a| {
                a.section_id
                    .as_ref()
                    .map(|sid| (sid.clone(), a.claim_hash.clone()))
            })
            .collect();

        let all_claims = extract_manuscript_claims(&sections);
        let mut delta_claims = Vec::new();
        let mut skipped = 0usize;
        for claim in &all_claims {
            if !req.force_recheck
                && existing_hashes.contains(&(claim.section_id.clone(), claim.claim_hash.clone()))
            {
                skipped += 1;
            } else {
                delta_claims.push(claim.clone());
            }
        }

        let sections_snapshot = sections
            .iter()
            .map(|s| {
                format!(
                    "### Section '{}' (id={}, slug={}, status={}, v{})\n{}",
                    s.title,
                    s.id,
                    s.slug,
                    s.status.as_str(),
                    s.version,
                    s.draft_md
                )
            })
            .collect::<Vec<_>>()
            .join("\n\n");

        let charter_ctx = format_charter_context(&project.title, charter.as_ref());
        let result_facts_summary = format_result_facts_summary(&facts);

        let task_id = Uuid::now_v7().to_string();
        let lint_step_id = Uuid::now_v7().to_string();
        let audit_step_id = Uuid::now_v7().to_string();
        let steps = vec![
            NewTaskStep {
                id: lint_step_id.clone(),
                step_key: "deterministic_lint".to_string(),
                ord: 0,
                title: "Deterministic Manuscript Linters".to_string(),
                step_kind: "validate".to_string(),
                input_json: json!({ "projectId": &project_id }).to_string(),
            },
            NewTaskStep {
                id: audit_step_id.clone(),
                step_key: "claim_citation_audit".to_string(),
                ord: 1,
                title: "Isolated Claim & Citation Audit".to_string(),
                step_kind: "agent_loop".to_string(),
                input_json: json!({
                    "agentId": "claim-citation-auditor",
                    "projectId": &project_id,
                    "forceRecheck": req.force_recheck,
                    "deltaClaimsCount": delta_claims.len(),
                    "skippedClaimsCount": skipped,
                })
                .to_string(),
            },
        ];

        let title = format!("Claim & Citation Auditor · {}", project.title);
        let params_json = serde_json::to_string(&json!({
            "agentId": "claim-citation-auditor",
            "projectId": &project_id,
            "forceRecheck": req.force_recheck,
            "outLang": &out_lang,
        }))?;
        let task_view = create_task_with_steps(
            &mut conn,
            &task_id,
            "agent",
            Some("claim-citation-auditor"),
            "research_project",
            &project_id,
            &title,
            &params_json,
            0,
            0,
            0.0,
            &steps,
        )?;

        let lint_json = serde_json::to_string(&lint_report)?;
        let _ = checkpoint_step_completed(
            &mut conn,
            &task_id,
            &lint_step_id,
            &lint_json,
            0,
            0,
            0.0,
        )?;

        (
            out_lang,
            lint_report,
            charter_ctx,
            result_facts_summary,
            all_claims,
            delta_claims,
            skipped,
            all_sections_empty,
            sections_snapshot,
            task_view,
            lint_step_id,
            audit_step_id,
        )
    };

    let task_id = task_view.id.clone();
    emit(TaskEvent::Started {
        task: task_view.clone(),
    });
    emit(TaskEvent::StepCompleted {
        task_id: task_id.clone(),
        step_id: lint_step_id,
        step_key: "deterministic_lint".to_string(),
        completed_steps: 1,
        total_steps: 2,
    });

    // Delta-only short-circuit: skip LLM ONLY when delta_claims is empty AND
    // either (we have unchanged audited claims and !force_recheck) OR all targeted sections are empty.
    // If all_claims is empty but non-empty prose exists, fall through to unannotated-prose audit.
    if delta_claims.is_empty()
        && ((!all_claims.is_empty() && !req.force_recheck) || all_sections_empty)
    {
        let (completed_view, audits) = {
            let mut conn = state
                .db
                .lock()
                .map_err(|_| AppError::db("DB lock poisoned"))?;
            let _ = checkpoint_step_skipped(&mut conn, &task_id, &audit_step_id)?;
            let view = finalize_task_completed(&conn, &task_id, None)?;
            let audits = list_claim_audits(&conn, &project_id, None)?;
            (view, audits)
        };
        emit(TaskEvent::Completed {
            task: completed_view.clone(),
            artifact_id: None,
        });
        return Ok(ClaimAuditorRunResult {
            task: completed_view,
            lint_report,
            extracted_claims_count: all_claims.len(),
            skipped_claims_count,
            delta_claims_count: 0,
            llm_called: false,
            outcome: None,
            audits,
        });
    }

    // Step 3: Isolated Adversarial Audit (fresh context, role: reasoner, zero prose-write tools)
    let cancel = register_resume_token(state, &task_id)?;
    {
        let conn = state
            .db
            .lock()
            .map_err(|_| AppError::db("DB lock poisoned"))?;
        checkpoint_step_running(&conn, &task_id, &audit_step_id)?;
    }
    emit(TaskEvent::StepStarted {
        task_id: task_id.clone(),
        step_id: audit_step_id.clone(),
        step_key: "claim_citation_audit".to_string(),
        title: "Isolated Claim & Citation Audit".to_string(),
        completed_steps: 1,
        total_steps: 2,
    });

    let delta_claims_block = if delta_claims.is_empty() {
        "No explicit [claim:C#] markers or inline evidence bindings were detected; audit any empirical statements in the manuscript snapshot.".to_string()
    } else {
        let mut lines = vec![format!(
            "Delta claims requiring fresh adversarial verification ({} changed/unverified; {} unchanged skipped):",
            delta_claims.len(),
            skipped_claims_count
        )];
        for c in &delta_claims {
            lines.push(format!(
                "- claimCode={} | sectionId={} ({}) | claimHash={} | claimText={}",
                c.claim_code, c.section_id, c.section_title, c.claim_hash, c.claim_text
            ));
        }
        lines.join("\n")
    };

    let lint_summary = format!(
        "Deterministic Rust linter results (venue={}, errors={}, warnings={}, info={}):\n{}",
        lint_report.target_venue,
        lint_report.error_count,
        lint_report.warning_count,
        lint_report.info_count,
        serde_json::to_string_pretty(&lint_report.issues).unwrap_or_default()
    );

    let audit_scope = format!(
        "{delta_claims_block}\n\n{lint_summary}\n\nFor each delta claim above, verify cited chunks via fetch_chunks_by_id, numeric values via lookup_result_facts, and DOIs via verify_doi_metadata, then call record_claim_audit with the exact sectionId, claimCode, claimText, and claimHash."
    );

    let budgets_override = if req.max_turns.is_some() || req.max_tool_calls.is_some() {
        Some(AgentBudgets {
            max_turns: req.max_turns.unwrap_or(0),
            max_tool_calls: req.max_tool_calls.unwrap_or(0),
            max_total_tokens: 0,
        })
    } else {
        None
    };

    let live_cb = make_research_agent_live_emitter(
        &on_stream,
        &task_id,
        &audit_step_id,
        "claim-citation-auditor",
    );
    let loop_res = run_agent_loop_with_events(
        state,
        AgentLoopRequest {
            agent_id: "claim-citation-auditor".to_string(),
            scope_kind: "research_project".to_string(),
            scope_id: project_id.clone(),
            task_id: Some(task_id.clone()),
            step_id: Some(audit_step_id.clone()),
            session_id: None,
            role_override: Some(ModelRole::Reasoner),
            out_lang,
            prompt_context: json!({
                "charterContext": charter_ctx,
                "manuscriptContext": sections_snapshot,
                "resultFactsSummary": result_facts_summary,
                "auditScope": audit_scope,
                "customPrompt": req.custom_prompt,
            }),
            budgets_override,
            temperature: Some(0.0),
            max_tokens_per_turn: None,
            epistemic_mode: req.epistemic_mode.or(Some(EpistemicMode::Grounded)),
        },
        tool_registry,
        &cancel,
        live_cb,
    )
    .await;

    let outcome = match loop_res {
        Ok(o) => o,
        Err(err) => {
            unregister_task_token(state, &task_id);
            if err.code == "cancelled" || cancel.is_cancelled() {
                let view = {
                    let mut conn = state
                        .db
                        .lock()
                        .map_err(|_| AppError::db("DB lock poisoned"))?;
                    mark_task_cancelled(&mut conn, &task_id)?
                };
                emit(TaskEvent::Cancelled { task: view });
            } else {
                let view = {
                    let mut conn = state
                        .db
                        .lock()
                        .map_err(|_| AppError::db("DB lock poisoned"))?;
                    let _ = checkpoint_step_failed(
                        &mut conn,
                        &task_id,
                        &audit_step_id,
                        err.code,
                        &err.message,
                    );
                    finalize_task_failed(&conn, &task_id, err.code, &err.message)?
                };
                emit(TaskEvent::Failed {
                    task: view,
                    code: err.code.to_string(),
                    message: err.message.clone(),
                });
            }
            return Err(err);
        }
    };

    unregister_task_token(state, &task_id);

    let outcome_json = serde_json::to_string(&outcome)?;
    let (done_cnt, total_cnt, completed_view, audits) = {
        let mut conn = state
            .db
            .lock()
            .map_err(|_| AppError::db("DB lock poisoned"))?;
        let (done_cnt, total_cnt) = checkpoint_step_completed(
            &mut conn,
            &task_id,
            &audit_step_id,
            &outcome_json,
            outcome.prompt_tokens,
            outcome.completion_tokens,
            outcome.cost_cny,
        )?;
        let completed_view = finalize_task_completed(&conn, &task_id, None)?;
        let audits = list_claim_audits(&conn, &project_id, None)?;
        (done_cnt, total_cnt, completed_view, audits)
    };

    emit(TaskEvent::StepCompleted {
        task_id: task_id.clone(),
        step_id: audit_step_id,
        step_key: "claim_citation_audit".to_string(),
        completed_steps: done_cnt,
        total_steps: total_cnt,
    });
    emit(TaskEvent::Completed {
        task: completed_view.clone(),
        artifact_id: None,
    });

    Ok(ClaimAuditorRunResult {
        task: completed_view,
        lint_report,
        extracted_claims_count: all_claims.len(),
        skipped_claims_count,
        delta_claims_count: delta_claims.len(),
        llm_called: true,
        outcome: Some(outcome),
        audits,
    })
}

// ============================================================================
// P2 Research Writing & Design Types
// ============================================================================

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunManuscriptDrafterInput {
    pub project_id: String,
    pub section_id: String,
    #[serde(default)]
    pub user_focus: Option<String>,
    #[serde(default)]
    pub custom_prompt: Option<String>,
    #[serde(default)]
    pub epistemic_mode: Option<EpistemicMode>,
    #[serde(default)]
    pub out_lang: Option<String>,
    #[serde(default)]
    pub max_turns: Option<u32>,
    #[serde(default)]
    pub max_tool_calls: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManuscriptDrafterRunResult {
    pub task: TaskView,
    pub outcome: AgentLoopOutcome,
    pub section: ManuscriptSection,
    pub lint_report: ManuscriptLintReport,
    pub unverified_claims: Vec<ClaimAudit>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PolishInvariantViolation {
    pub category: String,
    pub kind: String,
    pub token: String,
    pub before_count: usize,
    pub after_count: usize,
    pub message: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PolishInvariantCounts {
    pub chunk_citations: usize,
    pub bib_citations: usize,
    pub fact_markers: usize,
    pub claim_markers: usize,
    pub math_formulas: usize,
    pub numeric_tokens: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PolishInvariantReport {
    pub passed: bool,
    pub before_counts: PolishInvariantCounts,
    pub after_counts: PolishInvariantCounts,
    pub violations: Vec<PolishInvariantViolation>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PolishManuscriptSectionInput {
    pub project_id: String,
    pub section_id: String,
    #[serde(default)]
    pub target_venue: Option<String>,
    #[serde(default)]
    pub custom_prompt: Option<String>,
    #[serde(default)]
    pub out_lang: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PolishManuscriptSectionResult {
    pub applied: bool,
    pub retries_used: u32,
    pub section: ManuscriptSection,
    pub original_text: String,
    pub candidate_text: String,
    pub invariants: PolishInvariantReport,
    pub violations: Vec<PolishInvariantViolation>,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub cost_cny: f64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DesignAdvisorMode {
    #[default]
    Scoping,
    RedTeam,
}

impl DesignAdvisorMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Scoping => "scoping",
            Self::RedTeam => "red_team",
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunDesignAdvisorInput {
    pub project_id: String,
    #[serde(default)]
    pub mode: DesignAdvisorMode,
    #[serde(default)]
    pub question: Option<String>,
    #[serde(default)]
    pub custom_prompt: Option<String>,
    #[serde(default)]
    pub epistemic_mode: Option<EpistemicMode>,
    #[serde(default)]
    pub out_lang: Option<String>,
    #[serde(default)]
    pub max_turns: Option<u32>,
    #[serde(default)]
    pub max_tool_calls: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesignAdvisorRunResult {
    pub task: TaskView,
    pub mode: DesignAdvisorMode,
    pub role_used: ModelRole,
    pub outcome: AgentLoopOutcome,
    pub charter: Option<ResearchCharter>,
    pub charter_locked: bool,
    pub patch_applied: bool,
    pub proposed_patch: Option<serde_json::Value>,
}

// ============================================================================
// P2 Pre-Hydration Formatters
// ============================================================================

fn truncate_text(raw: &str, max_chars: usize) -> String {
    let mut chars = raw.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

fn format_full_charter_context(project_title: &str, charter: Option<&ResearchCharter>) -> String {
    let mut base = format_charter_context(project_title, charter);
    if let Some(c) = charter {
        if !c.hypotheses.is_null() && c.hypotheses != json!([]) && c.hypotheses != json!({}) {
            base.push_str(&format!(
                "\nHypotheses JSON: {}",
                serde_json::to_string(&c.hypotheses).unwrap_or_default()
            ));
        }
        if !c.protocol.is_null() && c.protocol != json!({}) {
            base.push_str(&format!(
                "\nExperimental Protocol JSON: {}",
                serde_json::to_string(&c.protocol).unwrap_or_default()
            ));
        }
    }
    base
}

fn build_ordered_sections(sections: &[ManuscriptSection]) -> Vec<ManuscriptSection> {
    let known: HashSet<&str> = sections.iter().map(|s| s.id.as_str()).collect();
    let mut by_parent: HashMap<Option<String>, Vec<&ManuscriptSection>> = HashMap::new();
    for sec in sections {
        let pid = sec
            .parent_id
            .as_deref()
            .filter(|id| known.contains(id))
            .map(ToOwned::to_owned);
        by_parent.entry(pid).or_default().push(sec);
    }
    for kids in by_parent.values_mut() {
        kids.sort_by(|a, b| a.ord.cmp(&b.ord).then_with(|| a.id.cmp(&b.id)));
    }

    let mut ordered = Vec::with_capacity(sections.len());
    let mut visited = HashSet::new();

    fn walk(
        parent_id: Option<&str>,
        by_parent: &HashMap<Option<String>, Vec<&ManuscriptSection>>,
        visited: &mut HashSet<String>,
        out: &mut Vec<ManuscriptSection>,
    ) {
        let key = parent_id.map(ToOwned::to_owned);
        if let Some(children) = by_parent.get(&key) {
            for sec in children {
                if visited.insert(sec.id.clone()) {
                    out.push((*sec).clone());
                    walk(Some(&sec.id), by_parent, visited, out);
                }
            }
        }
    }

    walk(None, &by_parent, &mut visited, &mut ordered);
    for sec in sections {
        if visited.insert(sec.id.clone()) {
            ordered.push(sec.clone());
        }
    }
    ordered
}

fn format_canonical_glossary(
    sections: &[ManuscriptSection],
    target_section: &ManuscriptSection,
) -> String {
    let mut merged: BTreeMap<String, String> = BTreeMap::new();
    for sec in sections {
        for (k, v) in &sec.glossary {
            merged.entry(k.clone()).or_insert_with(|| v.clone());
        }
    }
    for (k, v) in &target_section.glossary {
        merged.insert(k.clone(), v.clone());
    }
    if merged.is_empty() {
        return "No canonical glossary entries defined yet.".to_string();
    }
    let json_str = serde_json::to_string_pretty(&merged).unwrap_or_else(|_| "{}".to_string());
    format!("Canonical glossary_json ({} entries):\n{json_str}", merged.len())
}

fn format_target_section_and_neighbors(
    ordered: &[ManuscriptSection],
    target_idx: usize,
) -> (String, String) {
    let target = &ordered[target_idx];
    let target_outline = serde_json::to_string_pretty(&target.outline).unwrap_or_else(|_| "[]".to_string());
    let target_ctx = format!(
        "Target Section ID: {}\nSlug: {}\nTitle: {}\nStatus: {} (v{})\nOutline JSON:\n{}\n\nCurrent Draft Markdown:\n{}",
        target.id,
        target.slug,
        target.title,
        target.status.as_str(),
        target.version,
        target_outline,
        if target.draft_md.trim().is_empty() {
            "(empty — draft from scratch based on outline and pre-hydrated evidence)".to_string()
        } else {
            target.draft_md.clone()
        }
    );

    let mut neighbor_blocks = Vec::new();
    if let Some(ref pid) = target.parent_id
        && let Some(parent) = ordered.iter().find(|s| s.id == *pid)
    {
        neighbor_blocks.push(format!(
            "### Parent Section: '{}' (slug={})\nOutline: {}\nExcerpt:\n{}",
            parent.title,
            parent.slug,
            serde_json::to_string(&parent.outline).unwrap_or_default(),
            truncate_text(&parent.draft_md, 1_000)
        ));
    }
    if target_idx > 0 {
        let prev = &ordered[target_idx - 1];
        neighbor_blocks.push(format!(
            "### Immediate Previous Section: '{}' (slug={})\nOutline: {}\nExcerpt:\n{}",
            prev.title,
            prev.slug,
            serde_json::to_string(&prev.outline).unwrap_or_default(),
            truncate_text(&prev.draft_md, 1_400)
        ));
    }
    if target_idx + 1 < ordered.len() {
        let next = &ordered[target_idx + 1];
        neighbor_blocks.push(format!(
            "### Immediate Next Section: '{}' (slug={})\nOutline: {}\nExcerpt:\n{}",
            next.title,
            next.slug,
            serde_json::to_string(&next.outline).unwrap_or_default(),
            truncate_text(&next.draft_md, 1_400)
        ));
    }

    let neighbor_ctx = if neighbor_blocks.is_empty() {
        "No neighboring manuscript sections exist yet.".to_string()
    } else {
        neighbor_blocks.join("\n\n")
    };
    (target_ctx, neighbor_ctx)
}

fn format_bibliography_context(papers: &[PaperView]) -> String {
    if papers.is_empty() {
        return "No project papers linked yet.".to_string();
    }
    let bib = build_academic_bibliography(papers);
    let mut lines = vec![format!(
        "Project papers with valid LaTeX/Pandoc citekeys ({}):",
        papers.len()
    )];
    for paper in papers.iter().take(80) {
        let key = bib
            .paper_to_citekey
            .get(&paper.id)
            .map(String::as_str)
            .unwrap_or(&paper.id);
        let first_author = paper
            .authors
            .first()
            .map(String::as_str)
            .unwrap_or("Unknown");
        let year = paper
            .year
            .map(|y| y.to_string())
            .unwrap_or_else(|| "n.d.".to_string());
        let venue = paper.venue.as_deref().unwrap_or("Unknown venue");
        lines.push(format!(
            "- \\cite{{{key}}} / @{key} — \"{}\" ({first_author}, {year}, {venue}; paperId={})",
            paper.title, paper.id
        ));
    }
    lines.join("\n")
}

fn format_paper_evidence_context(
    papers: &[PaperView],
    evidence: &[PaperEvidence],
    notes_by_paper: &HashMap<String, Vec<PaperNoteView>>,
    include_notes_inline: bool,
) -> String {
    let paper_map: HashMap<&str, &PaperView> = papers.iter().map(|p| (p.id.as_str(), p)).collect();
    let bib = build_academic_bibliography(papers);
    let mut blocks = Vec::new();

    if !evidence.is_empty() {
        blocks.push(format!("Structured paper_evidence rows ({}):", evidence.len()));
        for ev in evidence.iter().take(60) {
            let title = paper_map
                .get(ev.paper_id.as_str())
                .map(|p| p.title.as_str())
                .unwrap_or(&ev.paper_id);
            let citekey = bib
                .paper_to_citekey
                .get(&ev.paper_id)
                .map(|k| format!(" [\\cite{{{k}}}]"))
                .unwrap_or_default();
            let mut fields = vec![format!(
                "- Paper: \"{title}\"{citekey} (paperId={}, humanVerified={})",
                ev.paper_id, ev.verified_by_human
            )];
            if let Some(ref s) = ev.problem {
                fields.push(format!("  - Problem: {s}"));
            }
            if let Some(ref s) = ev.method {
                fields.push(format!("  - Method: {s}"));
            }
            if let Some(ref s) = ev.assumptions {
                fields.push(format!("  - Assumptions: {s}"));
            }
            if let Some(ref s) = ev.datasets {
                fields.push(format!("  - Datasets: {s}"));
            }
            if let Some(ref s) = ev.baselines {
                fields.push(format!("  - Baselines: {s}"));
            }
            if !ev.metrics.is_null() && ev.metrics != json!([]) && ev.metrics != json!({}) {
                fields.push(format!(
                    "  - Metrics: {}",
                    serde_json::to_string(&ev.metrics).unwrap_or_default()
                ));
            }
            if let Some(ref s) = ev.limitations {
                fields.push(format!("  - Limitations: {s}"));
            }
            if let Some(ref s) = ev.risk_of_bias {
                fields.push(format!("  - Risk of Bias: {s}"));
            }
            blocks.push(fields.join("\n"));
        }
    } else {
        blocks.push("No structured paper_evidence matrix rows recorded yet.".to_string());
    }

    if include_notes_inline && !notes_by_paper.is_empty() {
        let mut note_lines = Vec::new();
        for paper in papers.iter().take(50) {
            if let Some(notes) = notes_by_paper.get(&paper.id)
                && !notes.is_empty()
            {
                note_lines.push(format!("Notes for \"{}\":", paper.title));
                for n in notes.iter().take(6) {
                    let quote = n
                        .quote_text
                        .as_deref()
                        .map(|q| format!(" | quote=\"{}\"", truncate_text(q, 140)))
                        .unwrap_or_default();
                    note_lines.push(format!(
                        "  - [p.{} | {}] {}{}",
                        n.page_number,
                        n.note_kind.as_str(),
                        truncate_text(&n.content_md, 240),
                        quote
                    ));
                }
            }
        }
        if !note_lines.is_empty() {
            blocks.push(format!("Paper Reading Notes:\n{}", note_lines.join("\n")));
        }
    }

    blocks.join("\n\n")
}

fn format_paper_notes_context(
    papers: &[PaperView],
    notes_by_paper: &HashMap<String, Vec<PaperNoteView>>,
) -> String {
    let mut lines = Vec::new();
    for paper in papers.iter().take(60) {
        if let Some(notes) = notes_by_paper.get(&paper.id)
            && !notes.is_empty()
        {
            lines.push(format!(
                "### Paper: \"{}\" (paperId={})",
                paper.title, paper.id
            ));
            for n in notes.iter().take(8) {
                let quote = n
                    .quote_text
                    .as_deref()
                    .map(|q| format!(" | quote=\"{}\"", truncate_text(q, 160)))
                    .unwrap_or_default();
                lines.push(format!(
                    "- [p.{} | {}] {}{}",
                    n.page_number,
                    n.note_kind.as_str(),
                    truncate_text(&n.content_md, 280),
                    quote
                ));
            }
        }
    }
    if lines.is_empty() {
        "No paper reading notes recorded yet.".to_string()
    } else {
        lines.join("\n")
    }
}

// ============================================================================
// 3. ManuscriptDrafterAgent Orchestrator (Pre-Hydrated Grounded Section Drafter)
// ============================================================================

pub async fn run_manuscript_drafter(
    state: &Arc<AppState>,
    req: RunManuscriptDrafterInput,
    emit: TaskEmitter,
) -> AppResult<ManuscriptDrafterRunResult> {
    run_manuscript_drafter_with_stream(state, req, emit, None).await
}

pub async fn run_manuscript_drafter_with_stream(
    state: &Arc<AppState>,
    req: RunManuscriptDrafterInput,
    emit: TaskEmitter,
    on_stream: Option<AgentStreamEmitter>,
) -> AppResult<ManuscriptDrafterRunResult> {
    let tools = ToolRegistry::with_research_tools();
    run_manuscript_drafter_with_tools_and_stream(state, req, &tools, emit, on_stream).await
}

pub async fn run_manuscript_drafter_with_tools(
    state: &Arc<AppState>,
    req: RunManuscriptDrafterInput,
    tool_registry: &ToolRegistry,
    emit: TaskEmitter,
) -> AppResult<ManuscriptDrafterRunResult> {
    run_manuscript_drafter_with_tools_and_stream(state, req, tool_registry, emit, None).await
}

pub async fn run_manuscript_drafter_with_tools_and_stream(
    state: &Arc<AppState>,
    req: RunManuscriptDrafterInput,
    tool_registry: &ToolRegistry,
    emit: TaskEmitter,
    on_stream: Option<AgentStreamEmitter>,
) -> AppResult<ManuscriptDrafterRunResult> {
    let project_id = req.project_id.trim().to_string();
    let section_id = req.section_id.trim().to_string();
    if project_id.is_empty() || section_id.is_empty() {
        return Err(AppError::invalid_input(
            "projectId and sectionId cannot be empty",
        ));
    }

    // Hard separation-of-powers invariant: drafter can NEVER self-approve claims!
    let drafter_manifest = AgentRegistry::builtin()
        .get("manuscript-drafter")
        .cloned()
        .ok_or_else(|| {
            AppError::new("agent_not_found", "Missing built-in manuscript-drafter")
        })?;
    if drafter_manifest.allows_tool("record_claim_audit") {
        return Err(AppError::new(
            "tool_access_denied",
            "manuscript-drafter manifest must NEVER include record_claim_audit",
        ));
    }

    // 1. Deterministically pre-hydrate ALL mandatory context in Rust before turn 1
    let (
        out_lang,
        charter_ctx,
        glossary_ctx,
        target_section_ctx,
        neighbor_sections_ctx,
        bibliography_ctx,
        paper_evidence_ctx,
        result_facts_summary,
        task_view,
        draft_step_id,
        lint_step_id,
    ) = {
        let mut conn = state
            .db
            .lock()
            .map_err(|_| AppError::db("DB lock poisoned"))?;
        let project = research_project_get(&conn, &project_id)?;
        let app_settings = settings::get_settings(&conn)?;
        let out_lang = resolve_out_lang(req.out_lang.as_deref(), &app_settings)?;
        let charter = get_charter(&conn, &project_id)?;
        let sections = list_manuscript_sections(&conn, &project_id)?;
        let ordered = build_ordered_sections(&sections);
        let target_idx = ordered
            .iter()
            .position(|s| s.id == section_id)
            .ok_or_else(|| {
                AppError::invalid_input(format!(
                    "Manuscript section '{section_id}' not found in project '{project_id}'"
                ))
            })?;
        let target_section = &ordered[target_idx];
        if target_section.status == ManuscriptSectionStatus::Locked {
            return Err(AppError::invalid_input(format!(
                "Manuscript section '{}' ({}) is locked and cannot be drafted",
                target_section.title, target_section.id
            )));
        }

        let project_papers = research_paper_list(
            &conn,
            Some(PaperListFilter {
                project_id: Some(project_id.clone()),
                limit: Some(200),
                ..Default::default()
            }),
        )?
        .items;
        let evidence = list_paper_evidence(&conn, &project_id)?;
        let mut notes_by_paper: HashMap<String, Vec<PaperNoteView>> = HashMap::new();
        for p in project_papers.iter().take(60) {
            if let Ok(notes) = research_note_list(&conn, &p.id, None)
                && !notes.is_empty()
            {
                notes_by_paper.insert(p.id.clone(), notes);
            }
        }
        let facts = list_result_facts(&conn, &project_id)?;

        let charter_ctx = format_full_charter_context(&project.title, charter.as_ref());
        let glossary_ctx = format_canonical_glossary(&ordered, target_section);
        let (target_section_ctx, neighbor_sections_ctx) =
            format_target_section_and_neighbors(&ordered, target_idx);
        let bibliography_ctx = format_bibliography_context(&project_papers);
        let paper_evidence_ctx =
            format_paper_evidence_context(&project_papers, &evidence, &notes_by_paper, true);
        let result_facts_summary = format_result_facts_summary(&facts);

        let task_id = Uuid::now_v7().to_string();
        let draft_step_id = Uuid::now_v7().to_string();
        let lint_step_id = Uuid::now_v7().to_string();
        let title = format!("Manuscript Drafter · {}", target_section.title);
        let params_json = serde_json::to_string(&json!({
            "agentId": "manuscript-drafter",
            "projectId": &project_id,
            "sectionId": &section_id,
            "userFocus": &req.user_focus,
            "outLang": &out_lang,
        }))?;
        let steps = vec![
            NewTaskStep {
                id: draft_step_id.clone(),
                step_key: "manuscript_draft".to_string(),
                ord: 0,
                title: format!("Draft Section: {}", target_section.title),
                step_kind: "agent_loop".to_string(),
                input_json: json!({
                    "agentId": "manuscript-drafter",
                    "projectId": &project_id,
                    "sectionId": &section_id,
                })
                .to_string(),
            },
            NewTaskStep {
                id: lint_step_id.clone(),
                step_key: "deterministic_lint".to_string(),
                ord: 1,
                title: "Deterministic Manuscript Linters".to_string(),
                step_kind: "validate".to_string(),
                input_json: json!({ "projectId": &project_id }).to_string(),
            },
        ];

        let task_view = create_task_with_steps(
            &mut conn,
            &task_id,
            "agent",
            Some("manuscript-drafter"),
            "research_project",
            &project_id,
            &title,
            &params_json,
            4_500,
            2_500,
            0.0,
            &steps,
        )?;

        (
            out_lang,
            charter_ctx,
            glossary_ctx,
            target_section_ctx,
            neighbor_sections_ctx,
            bibliography_ctx,
            paper_evidence_ctx,
            result_facts_summary,
            task_view,
            draft_step_id,
            lint_step_id,
        )
    };

    let task_id = task_view.id.clone();
    let cancel = register_resume_token(state, &task_id)?;
    emit(TaskEvent::Started {
        task: task_view.clone(),
    });

    {
        let conn = state
            .db
            .lock()
            .map_err(|_| AppError::db("DB lock poisoned"))?;
        checkpoint_step_running(&conn, &task_id, &draft_step_id)?;
    }
    emit(TaskEvent::StepStarted {
        task_id: task_id.clone(),
        step_id: draft_step_id.clone(),
        step_key: "manuscript_draft".to_string(),
        title: "Manuscript Section Drafter".to_string(),
        completed_steps: 0,
        total_steps: 2,
    });

    let budgets_override = if req.max_turns.is_some() || req.max_tool_calls.is_some() {
        Some(AgentBudgets {
            max_turns: req.max_turns.unwrap_or(0),
            max_tool_calls: req.max_tool_calls.unwrap_or(0),
            max_total_tokens: 0,
        })
    } else {
        None
    };

    let live_cb = make_research_agent_live_emitter(
        &on_stream,
        &task_id,
        &draft_step_id,
        "manuscript-drafter",
    );
    let loop_res = run_agent_loop_with_events(
        state,
        AgentLoopRequest {
            agent_id: "manuscript-drafter".to_string(),
            scope_kind: "research_project".to_string(),
            scope_id: project_id.clone(),
            task_id: Some(task_id.clone()),
            step_id: Some(draft_step_id.clone()),
            session_id: None,
            role_override: Some(ModelRole::Main),
            out_lang,
            prompt_context: json!({
                "charterContext": charter_ctx,
                "glossaryContext": glossary_ctx,
                "targetSectionContext": target_section_ctx,
                "neighborSectionsContext": neighbor_sections_ctx,
                "bibliographyContext": bibliography_ctx,
                "paperEvidenceContext": paper_evidence_ctx,
                "resultFactsSummary": result_facts_summary,
                "userFocus": req.user_focus,
                "customPrompt": req.custom_prompt,
            }),
            budgets_override,
            temperature: Some(0.25),
            max_tokens_per_turn: None,
            epistemic_mode: req.epistemic_mode.or(Some(EpistemicMode::Grounded)),
        },
        tool_registry,
        &cancel,
        live_cb,
    )
    .await;

    let outcome = match loop_res {
        Ok(o) => o,
        Err(err) => {
            unregister_task_token(state, &task_id);
            if err.code == "cancelled" || cancel.is_cancelled() {
                let view = {
                    let mut conn = state
                        .db
                        .lock()
                        .map_err(|_| AppError::db("DB lock poisoned"))?;
                    mark_task_cancelled(&mut conn, &task_id)?
                };
                emit(TaskEvent::Cancelled { task: view });
            } else {
                let view = {
                    let mut conn = state
                        .db
                        .lock()
                        .map_err(|_| AppError::db("DB lock poisoned"))?;
                    let _ = checkpoint_step_failed(
                        &mut conn,
                        &task_id,
                        &draft_step_id,
                        err.code,
                        &err.message,
                    );
                    finalize_task_failed(&conn, &task_id, err.code, &err.message)?
                };
                emit(TaskEvent::Failed {
                    task: view,
                    code: err.code.to_string(),
                    message: err.message.clone(),
                });
            }
            return Err(err);
        }
    };

    unregister_task_token(state, &task_id);

    // 2. Finalize draft step, run automatic zero-token Rust linter, and reload updated section + unverified claims
    let outcome_json = serde_json::to_string(&outcome)?;
    let (draft_done, total_steps, lint_report, updated_section, unverified_claims, completed_view) = {
        let mut conn = state
            .db
            .lock()
            .map_err(|_| AppError::db("DB lock poisoned"))?;
        let (draft_done, total_steps) = checkpoint_step_completed(
            &mut conn,
            &task_id,
            &draft_step_id,
            &outcome_json,
            outcome.prompt_tokens,
            outcome.completion_tokens,
            outcome.cost_cny,
        )?;
        let lint_report = run_manuscript_linters(&conn, &project_id)?;
        let lint_json = serde_json::to_string(&lint_report)?;
        let _ = checkpoint_step_completed(&mut conn, &task_id, &lint_step_id, &lint_json, 0, 0, 0.0)?;
        let completed_view = finalize_task_completed(&conn, &task_id, None)?;

        let sections = list_manuscript_sections(&conn, &project_id)?;
        let updated_section = sections
            .into_iter()
            .find(|s| s.id == section_id)
            .ok_or_else(|| {
                AppError::invalid_input(format!(
                    "Manuscript section '{section_id}' disappeared after drafting"
                ))
            })?;
        let unverified_claims = list_claim_audits(&conn, &project_id, Some(&section_id))?;

        (
            draft_done,
            total_steps,
            lint_report,
            updated_section,
            unverified_claims,
            completed_view,
        )
    };

    emit(TaskEvent::StepCompleted {
        task_id: task_id.clone(),
        step_id: draft_step_id,
        step_key: "manuscript_draft".to_string(),
        completed_steps: draft_done,
        total_steps,
    });
    emit(TaskEvent::StepCompleted {
        task_id: task_id.clone(),
        step_id: lint_step_id,
        step_key: "deterministic_lint".to_string(),
        completed_steps: total_steps,
        total_steps,
    });
    emit(TaskEvent::Completed {
        task: completed_view.clone(),
        artifact_id: None,
    });

    Ok(ManuscriptDrafterRunResult {
        task: completed_view,
        outcome,
        section: updated_section,
        lint_report,
        unverified_claims,
    })
}

// ============================================================================
// 4. Deterministic Invariant-Guarded De-AI Academic Polish
// ============================================================================

#[derive(Debug, Default)]
struct ExtractedPolishTokens {
    chunk_citations: BTreeMap<String, usize>,
    bib_citations: BTreeSet<String>,
    fact_markers: BTreeMap<String, usize>,
    claim_markers: BTreeMap<String, usize>,
    math_formulas: BTreeMap<String, usize>,
    numeric_tokens: BTreeMap<String, usize>,
}

impl ExtractedPolishTokens {
    fn counts(&self) -> PolishInvariantCounts {
        PolishInvariantCounts {
            chunk_citations: self.chunk_citations.values().sum(),
            bib_citations: self.bib_citations.len(),
            fact_markers: self.fact_markers.values().sum(),
            claim_markers: self.claim_markers.values().sum(),
            math_formulas: self.math_formulas.values().sum(),
            numeric_tokens: self.numeric_tokens.values().sum(),
        }
    }
}

fn strip_code_fences_and_inline_code(md: &str) -> String {
    let mut lines_out = Vec::new();
    let mut in_fence = false;
    let mut fence_char = '`';
    let mut fence_len = 0usize;

    for line in md.lines() {
        let trimmed = line.trim_start();
        if let Some(first) = trimmed.chars().next()
            && (first == '`' || first == '~')
        {
            let count = trimmed.chars().take_while(|&c| c == first).count();
            if count >= 3 {
                if !in_fence {
                    in_fence = true;
                    fence_char = first;
                    fence_len = count;
                    lines_out.push(String::new());
                    continue;
                } else if first == fence_char
                    && count >= fence_len
                    && trimmed[count..].trim().is_empty()
                {
                    in_fence = false;
                    lines_out.push(String::new());
                    continue;
                }
            }
        }
        if in_fence {
            lines_out.push(String::new());
            continue;
        }
        // Strip inline backtick code spans
        let chars: Vec<char> = line.chars().collect();
        let mut out = String::with_capacity(line.len());
        let mut i = 0usize;
        while i < chars.len() {
            if chars[i] == '`' {
                let mut ticks = 0usize;
                while i + ticks < chars.len() && chars[i + ticks] == '`' {
                    ticks += 1;
                }
                let mut j = i + ticks;
                let mut found_end = None;
                while j < chars.len() {
                    if chars[j] == '`' {
                        let mut end_ticks = 0usize;
                        while j + end_ticks < chars.len() && chars[j + end_ticks] == '`' {
                            end_ticks += 1;
                        }
                        if end_ticks == ticks {
                            found_end = Some(j + end_ticks);
                            break;
                        }
                        j += end_ticks;
                        continue;
                    }
                    j += 1;
                }
                if let Some(end_idx) = found_end {
                    out.push(' ');
                    i = end_idx;
                    continue;
                }
            }
            out.push(chars[i]);
            i += 1;
        }
        lines_out.push(out);
    }

    lines_out.join("\n")
}

fn extract_and_mask_math(text: &str, out_formulas: &mut BTreeMap<String, usize>) -> String {
    let mut masked = String::with_capacity(text.len());
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;

    while i < len {
        if bytes[i] == b'\\' && i + 1 < len && bytes[i + 1] == b'$' {
            masked.push_str("\\$");
            i += 2;
            continue;
        }
        if bytes[i] == b'$' {
            let is_display = i + 1 < len && bytes[i + 1] == b'$';
            let delim_len = if is_display { 2 } else { 1 };
            let mut j = i + delim_len;
            let mut closed = None;
            while j < len {
                if bytes[j] == b'\\' && j + 1 < len {
                    j += 2;
                    continue;
                }
                if is_display {
                    if j + 1 < len && bytes[j] == b'$' && bytes[j + 1] == b'$' {
                        closed = Some((j, j + 2));
                        break;
                    }
                } else {
                    if j + 1 < len && bytes[j] == b'\n' && bytes[j + 1] == b'\n' {
                        break;
                    }
                    if bytes[j] == b'$' {
                        closed = Some((j, j + 1));
                        break;
                    }
                }
                j += 1;
            }
            if let Some((body_end, span_end)) = closed {
                let raw_body = &text[i + delim_len..body_end];
                let norm = raw_body.split_whitespace().collect::<Vec<_>>().join(" ");
                if !norm.is_empty() {
                    let canonical = if is_display {
                        format!("$${norm}$$")
                    } else {
                        format!("${norm}$")
                    };
                    *out_formulas.entry(canonical).or_insert(0) += 1;
                }
                masked.push(' ');
                i = span_end;
                continue;
            }
        }
        let ch = text[i..].chars().next().unwrap();
        masked.push(ch);
        i += ch.len_utf8();
    }

    masked
}

fn extract_and_mask_bracket_marker(
    text: &str,
    open: &str,
    close: &str,
    mut on_match: impl FnMut(&str),
) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(idx) = rest.find(open) {
        out.push_str(&rest[..idx]);
        let after = &rest[idx + open.len()..];
        if let Some(end) = after.find(close) {
            on_match(&after[..end]);
            out.push(' ');
            rest = &after[end + close.len()..];
        } else {
            out.push_str(open);
            rest = after;
            break;
        }
    }
    out.push_str(rest);
    out
}

fn scan_polish_citekey_ident(rest: &str) -> Option<&str> {
    let mut chars = rest.char_indices();
    let (_, first) = chars.next()?;
    if !first.is_ascii_alphabetic() {
        return None;
    }
    let mut end = first.len_utf8();
    for (idx, ch) in chars {
        if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | ':' | '.') {
            end = idx + ch.len_utf8();
        } else {
            break;
        }
    }
    let token = rest[..end].trim_end_matches(['.', ':', '-']);
    if token.len() < 2 { None } else { Some(token) }
}

fn is_polish_crossref_key(token: &str) -> bool {
    let lower = token.to_ascii_lowercase();
    lower.starts_with("fig:")
        || lower.starts_with("tbl:")
        || lower.starts_with("sec:")
        || lower.starts_with("eq:")
        || lower.starts_with("lst:")
        || lower.starts_with("alg:")
        || lower.starts_with("thm:")
        || lower.starts_with("app:")
}

fn looks_like_polish_citekey(token: &str) -> bool {
    if is_polish_crossref_key(token) {
        return false;
    }
    let lower = token.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "override"
            | "param"
            | "return"
            | "returns"
            | "author"
            | "todo"
            | "deprecated"
            | "dataclass"
            | "property"
            | "staticmethod"
            | "classmethod"
            | "abstractmethod"
            | "all"
            | "here"
            | "channel"
            | "media"
            | "import"
            | "keyframes"
    ) {
        return false;
    }
    let bytes = token.as_bytes();
    for w in bytes.windows(4) {
        if w.iter().all(u8::is_ascii_digit)
            && ((w[0] == b'1' && w[1] == b'9') || (w[0] == b'2' && w[1] == b'0'))
        {
            return true;
        }
    }
    let has_alpha = token.chars().any(|c| c.is_ascii_alphabetic());
    let digit_count = token.chars().filter(|c| c.is_ascii_digit()).count();
    has_alpha && digit_count >= 2 && !token.contains('.')
}

fn extract_and_mask_bib_citations(text: &str, out_keys: &mut BTreeSet<String>) -> String {
    const CMDS: &[&str] = &[
        "\\citep",
        "\\citet",
        "\\citealt",
        "\\citealp",
        "\\citeauthor",
        "\\citeyear",
        "\\autocite",
        "\\textcite",
        "\\cite",
    ];
    let mut out = String::with_capacity(text.len());
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut bracket_depth = 0usize;

    while i < len {
        if bytes[i] == b'\\' {
            let tail = &text[i..];
            let matched = CMDS.iter().copied().find(|cmd| {
                tail.strip_prefix(cmd).is_some_and(|after| {
                    after
                        .chars()
                        .next()
                        .is_some_and(|c| matches!(c, '{' | '[' | '*' | ' '))
                })
            });
            if let Some(cmd) = matched {
                let mut pos = i + cmd.len();
                if pos < len && bytes[pos] == b'*' {
                    pos += 1;
                }
                for _ in 0..2 {
                    while pos < len && bytes[pos].is_ascii_whitespace() {
                        pos += 1;
                    }
                    if pos < len && bytes[pos] == b'[' {
                        if let Some(rel_end) = text[pos + 1..].find(']') {
                            pos = pos + 1 + rel_end + 1;
                        } else {
                            break;
                        }
                    } else {
                        break;
                    }
                }
                while pos < len && bytes[pos].is_ascii_whitespace() {
                    pos += 1;
                }
                if pos < len
                    && bytes[pos] == b'{'
                    && let Some(rel_end) = text[pos + 1..].find('}')
                {
                    let inner = &text[pos + 1..pos + 1 + rel_end];
                    for raw_key in inner.split(',') {
                        let k = raw_key.trim();
                        if !k.is_empty() {
                            out_keys.insert(k.to_string());
                        }
                    }
                    out.push(' ');
                    i = pos + 1 + rel_end + 1;
                    continue;
                }
            }
        }

        if bytes[i] == b'[' {
            bracket_depth += 1;
        } else if bytes[i] == b']' {
            bracket_depth = bracket_depth.saturating_sub(1);
        } else if bytes[i] == b'@' {
            let prev_char = if i > 0 {
                text[..i].chars().next_back()
            } else {
                None
            };
            let boundary_ok = match prev_char {
                None => true,
                Some(c) => {
                    !c.is_ascii_alphanumeric()
                        && !matches!(c, '.' | '_' | '%' | '+' | '-' | '\\')
                }
            };
            if boundary_ok && let Some(ident) = scan_polish_citekey_ident(&text[i + 1..]) {
                let in_pandoc_bracket = bracket_depth > 0
                    && matches!(prev_char, Some('[' | ';' | ' ' | '\t' | ','));
                if !is_polish_crossref_key(ident)
                    && (in_pandoc_bracket || looks_like_polish_citekey(ident))
                {
                    out_keys.insert(ident.to_string());
                    out.push(' ');
                    i += 1 + ident.len();
                    continue;
                }
            }
        }

        let ch = text[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }

    out
}

fn extract_experimental_numeric_tokens(text: &str, out_nums: &mut BTreeMap<String, usize>) {
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;

    while i < len {
        // Optional leading UTF-8 `±` (0xC2 0xB1) or ASCII `+`/`-`
        let (has_sign, sign_bytes) = if i + 2 < len
            && bytes[i] == 0xC2
            && bytes[i + 1] == 0xB1
            && bytes[i + 2].is_ascii_digit()
        {
            (true, 2usize)
        } else if (bytes[i] == b'+' || bytes[i] == b'-')
            && i + 1 < len
            && bytes[i + 1].is_ascii_digit()
        {
            (true, 1usize)
        } else if bytes[i].is_ascii_digit() {
            (false, 0usize)
        } else {
            i += 1;
            continue;
        };

        // Left boundary: skip digits glued inside identifiers (e.g., `v2.1`, `GPT-4.0`, `Llama-3.1`)
        if i > 0 {
            let prev = bytes[i - 1];
            if prev.is_ascii_alphanumeric() || matches!(prev, b'_' | b'/' | b':') {
                i += 1;
                continue;
            }
            if prev == b'-' && i >= 2 && bytes[i - 2].is_ascii_alphabetic() {
                i += 1;
                continue;
            }
        }

        let start = i;
        i += sign_bytes;
        while i < len && bytes[i].is_ascii_digit() {
            i += 1;
        }
        let mut dot_count = 0usize;
        while i + 1 < len && bytes[i] == b'.' && bytes[i + 1].is_ascii_digit() {
            dot_count += 1;
            i += 1;
            while i < len && bytes[i].is_ascii_digit() {
                i += 1;
            }
        }
        // Skip semver like `3.10.2`
        if dot_count > 1 {
            continue;
        }

        let mut is_sci = false;
        if i < len && (bytes[i] == b'e' || bytes[i] == b'E') {
            let mut j = i + 1;
            if j < len && (bytes[j] == b'+' || bytes[j] == b'-') {
                j += 1;
            }
            if j < len && bytes[j].is_ascii_digit() {
                while j < len && bytes[j].is_ascii_digit() {
                    j += 1;
                }
                i = j;
                is_sci = true;
            }
        }

        let is_percent = i < len && bytes[i] == b'%';
        let end = if is_percent {
            i += 1;
            i
        } else {
            i
        };

        // Reject if immediately followed by letter/underscore (e.g. `16GB`, `32B`, `4k`) unless `%`
        if !is_percent && end < len && (bytes[end].is_ascii_alphabetic() || bytes[end] == b'_') {
            continue;
        }

        let has_decimal = dot_count == 1;
        let is_signed_delta = has_sign && (has_decimal || is_percent);
        if is_percent || has_decimal || is_sci || is_signed_delta {
            let token = text[start..end].to_string();
            *out_nums.entry(token).or_insert(0) += 1;
        }
    }
}

fn extract_polish_tokens(md: &str) -> ExtractedPolishTokens {
    let mut tokens = ExtractedPolishTokens::default();
    let no_code = strip_code_fences_and_inline_code(md);

    // 1. Extract & mask inline `$...$` and display `$$...$$` math formulas first
    let no_math = extract_and_mask_math(&no_code, &mut tokens.math_formulas);

    // 2. Extract & mask `[[cite:<chunkId>|p.<N>]]` markers
    let no_chunk_cites = extract_and_mask_bracket_marker(&no_math, "[[cite:", "]]", |inner| {
        let normalized = inner
            .split('|')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("|");
        if !normalized.is_empty() {
            *tokens
                .chunk_citations
                .entry(format!("[[cite:{normalized}]]"))
                .or_insert(0) += 1;
        }
    });

    // 3. Extract & mask `{{fact:N###}}` markers
    let no_facts = extract_and_mask_bracket_marker(&no_chunk_cites, "{{fact:", "}}", |inner| {
        let code = inner.trim().to_ascii_uppercase();
        if !code.is_empty() {
            *tokens
                .fact_markers
                .entry(format!("{{{{fact:{code}}}}}"))
                .or_insert(0) += 1;
        }
    });

    // 4. Extract & mask `[claim:C#]` markers
    let no_claims = extract_and_mask_bracket_marker(&no_facts, "[claim:", "]", |inner| {
        let code = inner.trim();
        if !code.is_empty() {
            *tokens
                .claim_markers
                .entry(format!("[claim:{code}]"))
                .or_insert(0) += 1;
        }
    });

    // 5. Extract & mask `@citekey` and `\cite*` bibliography keys
    let prose_only = extract_and_mask_bib_citations(&no_claims, &mut tokens.bib_citations);

    // 6. Extract experimental numeric tokens (percentages, decimals, scientific notation)
    extract_experimental_numeric_tokens(&prose_only, &mut tokens.numeric_tokens);

    tokens
}

fn diff_multiset(
    category: &str,
    before: &BTreeMap<String, usize>,
    after: &BTreeMap<String, usize>,
    violations: &mut Vec<PolishInvariantViolation>,
) {
    let mut keys: BTreeSet<&str> = BTreeSet::new();
    for k in before.keys() {
        keys.insert(k.as_str());
    }
    for k in after.keys() {
        keys.insert(k.as_str());
    }
    for key in keys {
        let bc = before.get(key).copied().unwrap_or(0);
        let ac = after.get(key).copied().unwrap_or(0);
        if bc != ac {
            let (kind, message) = if ac == 0 {
                (
                    "missing",
                    format!("Dropped {category} token '{key}' (expected {bc}, found 0)"),
                )
            } else if bc == 0 {
                (
                    "added",
                    format!("Unexpectedly introduced {category} token '{key}' (expected 0, found {ac})"),
                )
            } else {
                (
                    "count_mismatch",
                    format!("{category} token '{key}' count changed from {bc} to {ac}"),
                )
            };
            violations.push(PolishInvariantViolation {
                category: category.to_string(),
                kind: kind.to_string(),
                token: key.to_string(),
                before_count: bc,
                after_count: ac,
                message,
            });
        }
    }
}

fn diff_set(
    category: &str,
    before: &BTreeSet<String>,
    after: &BTreeSet<String>,
    violations: &mut Vec<PolishInvariantViolation>,
) {
    for key in before.difference(after) {
        violations.push(PolishInvariantViolation {
            category: category.to_string(),
            kind: "missing".to_string(),
            token: key.clone(),
            before_count: 1,
            after_count: 0,
            message: format!("Dropped {category} key '{key}'"),
        });
    }
    for key in after.difference(before) {
        violations.push(PolishInvariantViolation {
            category: category.to_string(),
            kind: "added".to_string(),
            token: key.clone(),
            before_count: 0,
            after_count: 1,
            message: format!("Unexpectedly introduced {category} key '{key}'"),
        });
    }
}

/// Pure-Rust Token Conservation Invariant Checker for De-AI Academic Polishing.
/// Extracts and compares multisets/sets of:
/// - `[[cite:<chunkId>|p.<N>]]` markers
/// - `@citekey` and `\cite{...}` / `\citep{...}` / `\citet{...}` keys
/// - `{{fact:N###}}` markers
/// - `[claim:C#]` markers
/// - Inline `$...$` and display `$$...$$` math formulas
/// - Experimental numeric tokens (percentages/decimals/scientific notation)
pub fn check_polish_invariants(before: &str, after: &str) -> PolishInvariantReport {
    let b = extract_polish_tokens(before);
    let a = extract_polish_tokens(after);
    let mut violations = Vec::new();

    diff_multiset(
        "chunk_citation",
        &b.chunk_citations,
        &a.chunk_citations,
        &mut violations,
    );
    diff_set(
        "bib_citation",
        &b.bib_citations,
        &a.bib_citations,
        &mut violations,
    );
    diff_multiset(
        "fact_marker",
        &b.fact_markers,
        &a.fact_markers,
        &mut violations,
    );
    diff_multiset(
        "claim_marker",
        &b.claim_markers,
        &a.claim_markers,
        &mut violations,
    );
    diff_multiset(
        "math_formula",
        &b.math_formulas,
        &a.math_formulas,
        &mut violations,
    );
    diff_multiset(
        "numeric_token",
        &b.numeric_tokens,
        &a.numeric_tokens,
        &mut violations,
    );

    PolishInvariantReport {
        passed: violations.is_empty(),
        before_counts: b.counts(),
        after_counts: a.counts(),
        violations,
    }
}

fn unwrap_accidental_markdown_fence(original: &str, candidate: &str) -> String {
    let trimmed = candidate.trim();
    if original.trim_start().starts_with("```") {
        return trimmed.to_string();
    }
    if let Some(rest) = trimmed.strip_prefix("```")
        && let Some(first_nl) = rest.find('\n')
    {
        let lang_hint = rest[..first_nl].trim().to_ascii_lowercase();
        let body_and_tail = &rest[first_nl + 1..];
        if (lang_hint.is_empty()
            || lang_hint == "markdown"
            || lang_hint == "md"
            || lang_hint == "latex"
            || lang_hint == "tex")
            && let Some(stripped) = body_and_tail.trim_end().strip_suffix("```")
        {
            return stripped.trim().to_string();
        }
    }
    trimmed.to_string()
}

pub async fn polish_manuscript_section_guarded(
    state: &Arc<AppState>,
    req: PolishManuscriptSectionInput,
) -> AppResult<PolishManuscriptSectionResult> {
    let project_id = req.project_id.trim().to_string();
    let section_id = req.section_id.trim().to_string();
    if project_id.is_empty() || section_id.is_empty() {
        return Err(AppError::invalid_input(
            "projectId and sectionId cannot be empty",
        ));
    }

    // 1. Load target section, venue, locale, and ModelRole::Main target (short-lived DB lock)
    let (section, target_venue, out_lang, target) = {
        let conn = state
            .db
            .lock()
            .map_err(|_| AppError::db("DB lock poisoned"))?;
        let app_settings = settings::get_settings(&conn)?;
        let out_lang = resolve_out_lang(req.out_lang.as_deref(), &app_settings)?;
        let charter = get_charter(&conn, &project_id)?;
        let target_venue = req
            .target_venue
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_ascii_uppercase)
            .or_else(|| {
                charter
                    .as_ref()
                    .map(|c| c.target_venue.trim().to_ascii_uppercase())
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or_else(|| "NEURIPS".to_string());

        let sections = list_manuscript_sections(&conn, &project_id)?;
        let section = sections
            .into_iter()
            .find(|s| s.id == section_id)
            .ok_or_else(|| {
                AppError::invalid_input(format!(
                    "Manuscript section '{section_id}' not found in project '{project_id}'"
                ))
            })?;
        if section.status == ManuscriptSectionStatus::Locked {
            return Err(AppError::invalid_input(format!(
                "Manuscript section '{}' ({}) is locked and cannot be polished",
                section.title, section.id
            )));
        }
        if section.draft_md.trim().is_empty() {
            return Err(AppError::invalid_input(
                "Cannot polish an empty manuscript section draft",
            ));
        }
        let target = resolve_role_target(&conn, state.secrets.as_ref(), ModelRole::Main)?;
        (section, target_venue, out_lang, target)
    };

    let original_text = section.draft_md.clone();
    let is_zh = out_lang.to_ascii_lowercase().starts_with("zh");
    let sys_prompt = if is_zh {
        format!(
            "你是 {target_venue} 计算机顶会资深学术文字编辑。请将下方手稿章节润色为紧凑、清晰、客观的顶会学术文风，彻底消除 AI 套话（如“深入探讨”“日新月异”“值得注意的是”“扮演至关重要的角色”等空洞修辞），绝不改变事实含义。\n\
             【绝对守恒红线】以下所有标记与数值必须原封不动、一个不漏、一个不增地保留：\n\
             1. 所有分块引用 `[[cite:<chunkId>|p.<N>]]`\n\
             2. 所有文献引用键 `@citekey`、`\\cite{{...}}`、`\\citep{{...}}`、`\\citet{{...}}`\n\
             3. 所有实验事实占位符 `{{{{fact:N###}}}}`\n\
             4. 所有论断标记 `[claim:C#]`\n\
             5. 所有行内 `$...$` 与行间 `$$...$$` 数学公式\n\
             6. 所有实验数字（百分比、小数、科学计数法）\n\
             仅输出润色后的 Markdown/LaTeX 正文，不要添加解释说明或外层代码块围栏。"
        )
    } else {
        format!(
            "You are a senior {target_venue} copy-editor. Tighten the manuscript section below into crisp, active, publication-grade CS academic prose, eliminating AI-isms (e.g. 'delve into', 'tapestry', 'testament to', 'in the ever-evolving landscape', 'pivotal', 'it is worth noting that', filler transitions) without altering scientific claims.\n\
             STRICT TOKEN CONSERVATION CONTRACT — You MUST preserve EVERY SINGLE ONE of the following verbatim (zero drops, zero alterations, zero additions):\n\
             1. All chunk citations `[[cite:<chunkId>|p.<N>]]`\n\
             2. All bibliography citation keys `@citekey`, `\\cite{{...}}`, `\\citep{{...}}`, `\\citet{{...}}`\n\
             3. All experiment fact placeholders `{{{{fact:N###}}}}`\n\
             4. All explicit claim tags `[claim:C#]`\n\
             5. All inline `$...$` and display `$$...$$` math formulas\n\
             6. All experimental numeric tokens (percentages, decimals, scientific notation)\n\
             Output ONLY the polished Markdown/LaTeX section text with no preamble or surrounding code fences."
        )
    };

    let mut user_prompt = format!(
        "Section title: {}\nTarget venue: {}\n\nOriginal section draft:\n{}",
        section.title, target_venue, original_text
    );
    if let Some(extra) = req.custom_prompt.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        user_prompt.push_str(&format!("\n\nAdditional polishing instructions:\n{extra}"));
    }

    let provider = state
        .llm
        .provider_for(&target.config, target.model_caps.clone());
    let cancel = CancellationToken::new();

    let mut messages = vec![
        ChatMessage::system(sys_prompt),
        ChatMessage::user(user_prompt),
    ];

    let mut prompt_tokens: u64 = 0;
    let mut completion_tokens: u64 = 0;
    let mut cost_cny: f64 = 0.0;

    let mut record_call_usage = |usage_opt: Option<&Usage>| {
        if let Some(u) = usage_opt {
            prompt_tokens = prompt_tokens.saturating_add(u.prompt_tokens);
            completion_tokens = completion_tokens.saturating_add(u.completion_tokens);
            cost_cny += providers::estimate_usage_cost_cny(
                Some(target.config.kind.as_str()),
                &target.model,
                u.prompt_tokens,
                u.completion_tokens,
                now_millis(),
            );
            if (u.prompt_tokens > 0 || u.completion_tokens > 0)
                && let Ok(conn) = state.db.lock()
            {
                let _ = providers::record_usage_for_task(
                    &conn,
                    &target.config.id,
                    &target.model,
                    target.role,
                    u,
                    None,
                    None,
                );
            }
        }
    };

    // Attempt 1
    let resp1 = provider
        .complete_text(
            TextCompletionRequest {
                model: target.model.clone(),
                messages: messages.clone(),
                json_mode: false,
                temperature: Some(0.2),
                max_tokens: None,
            },
            cancel.clone(),
        )
        .await?;
    record_call_usage(resp1.usage.as_ref());

    let mut candidate_text = unwrap_accidental_markdown_fence(&original_text, &resp1.content);
    let mut report = check_polish_invariants(&original_text, &candidate_text);
    let mut retries_used = 0u32;

    // Automatic strict repair retry (at most 1 retry) if any invariant failed
    if !report.passed || candidate_text.trim().is_empty() {
        retries_used = 1;
        let violation_lines = if report.violations.is_empty() {
            "- Output was empty; return the full polished section.".to_string()
        } else {
            report
                .violations
                .iter()
                .map(|v| format!("- [{}] {}", v.category, v.message))
                .collect::<Vec<_>>()
                .join("\n")
        };
        messages.push(ChatMessage::assistant(candidate_text.clone()));
        messages.push(ChatMessage::user(format!(
            "INVARIANT CHECK FAILED. Your polished draft violated strict token conservation:\n\
             {violation_lines}\n\n\
             Repair your polished draft now so EVERY citation, `{{{{fact:N###}}}}`, `[claim:C#]`, math formula, and numeric token from the original draft is preserved verbatim with ZERO drops and ZERO additions. Output ONLY the repaired Markdown/LaTeX section text."
        )));

        let resp2 = provider
            .complete_text(
                TextCompletionRequest {
                    model: target.model.clone(),
                    messages,
                    json_mode: false,
                    temperature: Some(0.0),
                    max_tokens: None,
                },
                cancel,
            )
            .await?;
        record_call_usage(resp2.usage.as_ref());

        candidate_text = unwrap_accidental_markdown_fence(&original_text, &resp2.content);
        report = check_polish_invariants(&original_text, &candidate_text);
    }

    // Final hard gate: NEVER overwrite manuscript_section.draft_md if invariants fail,
    // and guard writeback against TOCTOU version/lock changes while invalidating stale audits!
    if report.passed && !candidate_text.trim().is_empty() {
        let updated_section = {
            let mut conn = state
                .db
                .lock()
                .map_err(|_| AppError::db("DB lock poisoned"))?;
            ensure_project_exists(&conn, &project_id)?;
            let expected_version = section.version;
            let new_version = expected_version + 1;
            let was_audited = section.status == ManuscriptSectionStatus::Audited;
            let new_status = match section.status {
                ManuscriptSectionStatus::Outline | ManuscriptSectionStatus::Audited => {
                    ManuscriptSectionStatus::Draft
                }
                other => other,
            };
            let now = now_millis();
            let tx = conn.transaction()?;
            let changed = tx.execute(
                "UPDATE manuscript_section
                 SET draft_md = ?1, version = ?2, status = ?3, updated_at = ?4
                 WHERE id = ?5 AND project_id = ?6 AND version = ?7 AND status != 'locked'",
                params![
                    &candidate_text,
                    new_version,
                    new_status.as_str(),
                    now,
                    &section.id,
                    &project_id,
                    expected_version,
                ],
            )?;
            if changed == 0 {
                use rusqlite::OptionalExtension;
                let current_state: Option<(i64, String)> = tx
                    .query_row(
                        "SELECT version, status FROM manuscript_section WHERE id = ?1 AND project_id = ?2",
                        params![&section.id, &project_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                return Err(match current_state {
                    Some((_, st)) if st.eq_ignore_ascii_case("locked") => {
                        AppError::invalid_input(format!(
                            "manuscript_section_locked: Manuscript section '{}' ({}) was locked during polishing",
                            section.title, section.id
                        ))
                    }
                    Some((cur_ver, _)) => AppError::invalid_input(format!(
                        "manuscript_section_version_conflict: Manuscript section '{}' ({}) changed concurrently (expected version {}, found {})",
                        section.title, section.id, expected_version, cur_ver
                    )),
                    None => AppError::invalid_input(format!(
                        "Manuscript section '{}' not found in project '{}'",
                        section.id, project_id
                    )),
                });
            }
            if was_audited
                || tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM claim_audit WHERE project_id = ?1 AND section_id = ?2 AND audit_status != 'unverified')",
                    params![&project_id, &section.id],
                    |r| r.get::<_, i64>(0),
                )? != 0
            {
                tx.execute(
                    "UPDATE claim_audit
                     SET audit_status = 'unverified', updated_at = ?1
                     WHERE project_id = ?2 AND section_id = ?3",
                    params![now, &project_id, &section.id],
                )?;
            }
            tx.commit()?;
            ManuscriptSection {
                draft_md: candidate_text.clone(),
                version: new_version,
                status: new_status,
                updated_at: now,
                ..section
            }
        };

        Ok(PolishManuscriptSectionResult {
            applied: true,
            retries_used,
            section: updated_section,
            original_text,
            candidate_text,
            violations: Vec::new(),
            invariants: report,
            prompt_tokens,
            completion_tokens,
            cost_cny,
        })
    } else {
        let violations = report.violations.clone();
        Ok(PolishManuscriptSectionResult {
            applied: false,
            retries_used,
            section,
            original_text,
            candidate_text,
            invariants: report,
            violations,
            prompt_tokens,
            completion_tokens,
            cost_cny,
        })
    }
}

// ============================================================================
// 5. ResearchDesignAdvisorAgent Orchestrator (Scoping + Red-Team Protocol Critic)
// ============================================================================

pub async fn run_design_advisor(
    state: &Arc<AppState>,
    req: RunDesignAdvisorInput,
    emit: TaskEmitter,
) -> AppResult<DesignAdvisorRunResult> {
    run_design_advisor_with_stream(state, req, emit, None).await
}

pub async fn run_design_advisor_with_stream(
    state: &Arc<AppState>,
    req: RunDesignAdvisorInput,
    emit: TaskEmitter,
    on_stream: Option<AgentStreamEmitter>,
) -> AppResult<DesignAdvisorRunResult> {
    let tools = ToolRegistry::with_research_tools();
    run_design_advisor_with_tools_and_stream(state, req, &tools, emit, on_stream).await
}

pub async fn run_design_advisor_with_tools(
    state: &Arc<AppState>,
    req: RunDesignAdvisorInput,
    tool_registry: &ToolRegistry,
    emit: TaskEmitter,
) -> AppResult<DesignAdvisorRunResult> {
    run_design_advisor_with_tools_and_stream(state, req, tool_registry, emit, None).await
}

pub async fn run_design_advisor_with_tools_and_stream(
    state: &Arc<AppState>,
    req: RunDesignAdvisorInput,
    tool_registry: &ToolRegistry,
    emit: TaskEmitter,
    on_stream: Option<AgentStreamEmitter>,
) -> AppResult<DesignAdvisorRunResult> {
    let project_id = req.project_id.trim().to_string();
    if project_id.is_empty() {
        return Err(AppError::invalid_input("projectId cannot be empty"));
    }

    let role_used = match req.mode {
        DesignAdvisorMode::Scoping => ModelRole::Main,
        DesignAdvisorMode::RedTeam => ModelRole::Reasoner,
    };
    let temperature = match req.mode {
        DesignAdvisorMode::Scoping => Some(0.3),
        DesignAdvisorMode::RedTeam => Some(0.15),
    };

    // 1. Pre-hydrate current research_charter, all paper_evidence (baselines & limitations!), and paper_notes
    let (
        out_lang,
        charter_before,
        charter_ctx,
        paper_evidence_ctx,
        paper_notes_ctx,
        task_view,
        advisor_step_id,
    ) = {
        let mut conn = state
            .db
            .lock()
            .map_err(|_| AppError::db("DB lock poisoned"))?;
        let project = research_project_get(&conn, &project_id)?;
        let app_settings = settings::get_settings(&conn)?;
        let out_lang = resolve_out_lang(req.out_lang.as_deref(), &app_settings)?;
        let charter = get_charter(&conn, &project_id)?;
        let project_papers = research_paper_list(
            &conn,
            Some(PaperListFilter {
                project_id: Some(project_id.clone()),
                limit: Some(200),
                ..Default::default()
            }),
        )?
        .items;
        let evidence = list_paper_evidence(&conn, &project_id)?;
        let mut notes_by_paper: HashMap<String, Vec<PaperNoteView>> = HashMap::new();
        for p in project_papers.iter().take(60) {
            if let Ok(notes) = research_note_list(&conn, &p.id, None)
                && !notes.is_empty()
            {
                notes_by_paper.insert(p.id.clone(), notes);
            }
        }

        let charter_ctx = format_full_charter_context(&project.title, charter.as_ref());
        let paper_evidence_ctx =
            format_paper_evidence_context(&project_papers, &evidence, &notes_by_paper, false);
        let paper_notes_ctx = format_paper_notes_context(&project_papers, &notes_by_paper);

        let task_id = Uuid::now_v7().to_string();
        let advisor_step_id = Uuid::now_v7().to_string();
        let mode_label = match req.mode {
            DesignAdvisorMode::Scoping => "RQ Scoping",
            DesignAdvisorMode::RedTeam => "Red-Team Protocol Critic",
        };
        let title = format!("Design Advisor ({mode_label}) · {}", project.title);
        let params_json = serde_json::to_string(&json!({
            "agentId": "research-design-advisor",
            "projectId": &project_id,
            "mode": req.mode.as_str(),
            "roleUsed": role_used,
            "question": &req.question,
            "outLang": &out_lang,
        }))?;
        let steps = vec![NewTaskStep {
            id: advisor_step_id.clone(),
            step_key: "design_advisor".to_string(),
            ord: 0,
            title: format!("Research Design Advisor ({mode_label})"),
            step_kind: "agent_loop".to_string(),
            input_json: json!({
                "agentId": "research-design-advisor",
                "projectId": &project_id,
                "mode": req.mode.as_str(),
            })
            .to_string(),
        }];

        let task_view = create_task_with_steps(
            &mut conn,
            &task_id,
            "agent",
            Some("research-design-advisor"),
            "research_project",
            &project_id,
            &title,
            &params_json,
            3_500,
            2_000,
            0.0,
            &steps,
        )?;

        (
            out_lang,
            charter,
            charter_ctx,
            paper_evidence_ctx,
            paper_notes_ctx,
            task_view,
            advisor_step_id,
        )
    };

    let task_id = task_view.id.clone();
    let cancel = register_resume_token(state, &task_id)?;
    emit(TaskEvent::Started {
        task: task_view.clone(),
    });

    {
        let conn = state
            .db
            .lock()
            .map_err(|_| AppError::db("DB lock poisoned"))?;
        checkpoint_step_running(&conn, &task_id, &advisor_step_id)?;
    }
    emit(TaskEvent::StepStarted {
        task_id: task_id.clone(),
        step_id: advisor_step_id.clone(),
        step_key: "design_advisor".to_string(),
        title: "Research Design Advisor".to_string(),
        completed_steps: 0,
        total_steps: 1,
    });

    let budgets_override = if req.max_turns.is_some() || req.max_tool_calls.is_some() {
        Some(AgentBudgets {
            max_turns: req.max_turns.unwrap_or(0),
            max_tool_calls: req.max_tool_calls.unwrap_or(0),
            max_total_tokens: 0,
        })
    } else {
        None
    };

    let default_question = match req.mode {
        DesignAdvisorMode::Scoping => {
            "Review the research charter for falsifiability, novelty against prior art, and crisp scope_in/scope_out boundaries; ask Socratic scoping questions and propose concrete charter refinements."
                .to_string()
        }
        DesignAdvisorMode::RedTeam => {
            "Act as a strict top-venue Reviewer #2 / Area Chair and red-team our hypotheses, baselines, datasets, ablations, leakage risks, and statistical controls."
                .to_string()
        }
    };
    let user_question = req
        .question
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or(default_question);

    let live_cb = make_research_agent_live_emitter(
        &on_stream,
        &task_id,
        &advisor_step_id,
        "research-design-advisor",
    );
    let loop_res = run_agent_loop_with_events(
        state,
        AgentLoopRequest {
            agent_id: "research-design-advisor".to_string(),
            scope_kind: "research_project".to_string(),
            scope_id: project_id.clone(),
            task_id: Some(task_id.clone()),
            step_id: Some(advisor_step_id.clone()),
            session_id: None,
            role_override: Some(role_used),
            out_lang,
            prompt_context: json!({
                "advisorMode": req.mode.as_str(),
                "charterContext": charter_ctx,
                "paperEvidenceContext": paper_evidence_ctx,
                "paperNotesContext": paper_notes_ctx,
                "userQuestion": user_question,
                "customPrompt": req.custom_prompt,
            }),
            budgets_override,
            temperature,
            max_tokens_per_turn: None,
            epistemic_mode: req.epistemic_mode,
        },
        tool_registry,
        &cancel,
        live_cb,
    )
    .await;

    let outcome = match loop_res {
        Ok(o) => o,
        Err(err) => {
            let _ = take_proposed_charter_patch(&task_id);
            unregister_task_token(state, &task_id);
            if err.code == "cancelled" || cancel.is_cancelled() {
                let view = {
                    let mut conn = state
                        .db
                        .lock()
                        .map_err(|_| AppError::db("DB lock poisoned"))?;
                    mark_task_cancelled(&mut conn, &task_id)?
                };
                emit(TaskEvent::Cancelled { task: view });
            } else {
                let view = {
                    let mut conn = state
                        .db
                        .lock()
                        .map_err(|_| AppError::db("DB lock poisoned"))?;
                    let _ = checkpoint_step_failed(
                        &mut conn,
                        &task_id,
                        &advisor_step_id,
                        err.code,
                        &err.message,
                    );
                    finalize_task_failed(&conn, &task_id, err.code, &err.message)?
                };
                emit(TaskEvent::Failed {
                    task: view,
                    code: err.code.to_string(),
                    message: err.message.clone(),
                });
            }
            return Err(err);
        }
    };

    unregister_task_token(state, &task_id);
    let recorded_patch = take_proposed_charter_patch(&task_id);

    let outcome_json = serde_json::to_string(&outcome)?;
    let (done_cnt, total_cnt, completed_view, charter_after) = {
        let mut conn = state
            .db
            .lock()
            .map_err(|_| AppError::db("DB lock poisoned"))?;
        let (done_cnt, total_cnt) = checkpoint_step_completed(
            &mut conn,
            &task_id,
            &advisor_step_id,
            &outcome_json,
            outcome.prompt_tokens,
            outcome.completion_tokens,
            outcome.cost_cny,
        )?;
        let completed_view = finalize_task_completed(&conn, &task_id, None)?;
        let charter_after = get_charter(&conn, &project_id)?;
        (done_cnt, total_cnt, completed_view, charter_after)
    };

    let charter_locked = charter_after
        .as_ref()
        .is_some_and(|c| c.status == CharterStatus::Locked);
    let patch_applied = recorded_patch
        .as_ref()
        .map(|r| r.applied)
        .unwrap_or_else(|| charter_after != charter_before);
    let proposed_patch = recorded_patch.map(|r| {
        if let Some(rationale) = r.rationale {
            json!({
                "patch": r.patch,
                "rationale": rationale,
                "applied": r.applied,
                "locked": r.locked,
            })
        } else {
            r.patch
        }
    });

    emit(TaskEvent::StepCompleted {
        task_id: task_id.clone(),
        step_id: advisor_step_id,
        step_key: "design_advisor".to_string(),
        completed_steps: done_cnt,
        total_steps: total_cnt,
    });
    emit(TaskEvent::Completed {
        task: completed_view.clone(),
        artifact_id: None,
    });

    Ok(DesignAdvisorRunResult {
        task: completed_view,
        mode: req.mode,
        role_used,
        outcome,
        charter: charter_after,
        charter_locked,
        patch_applied,
        proposed_patch,
    })
}

// ============================================================================
// 6. DatasetArchitectAgent & ExperimentAnalystAgent Orchestrators (R6)
// ============================================================================

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunDatasetArchitectInput {
    pub project_id: String,
    #[serde(default)]
    pub focus: Option<String>,
    #[serde(default)]
    pub task_goal: Option<String>,
    #[serde(default)]
    pub dataset_name: Option<String>,
    #[serde(default)]
    pub custom_prompt: Option<String>,
    #[serde(default)]
    pub epistemic_mode: Option<EpistemicMode>,
    #[serde(default)]
    pub out_lang: Option<String>,
    #[serde(default)]
    pub max_turns: Option<u32>,
    #[serde(default)]
    pub max_tool_calls: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DatasetArchitectRunResult {
    pub task: TaskView,
    pub role_used: ModelRole,
    pub outcome: AgentLoopOutcome,
    pub specs: Vec<ResearchDatasetSpec>,
    pub epistemic_report: Option<EpistemicValidationReport>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunExperimentAnalystInput {
    pub project_id: String,
    #[serde(default)]
    pub plan_id: Option<String>,
    #[serde(default)]
    pub focus: Option<String>,
    #[serde(default)]
    pub task_goal: Option<String>,
    #[serde(default)]
    pub custom_prompt: Option<String>,
    #[serde(default)]
    pub epistemic_mode: Option<EpistemicMode>,
    #[serde(default)]
    pub out_lang: Option<String>,
    #[serde(default)]
    pub max_turns: Option<u32>,
    #[serde(default)]
    pub max_tool_calls: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExperimentAnalystRunResult {
    pub task: TaskView,
    pub role_used: ModelRole,
    pub outcome: AgentLoopOutcome,
    pub plans: Vec<ResearchExperimentPlan>,
    pub epistemic_report: Option<EpistemicValidationReport>,
}

fn format_dataset_specs_summary(specs: &[ResearchDatasetSpec]) -> String {
    if specs.is_empty() {
        return "No dataset specifications registered yet in research_dataset_spec.".to_string();
    }
    let mut lines = Vec::with_capacity(specs.len() + 1);
    lines.push(format!("Registered dataset specs ({}):", specs.len()));
    for s in specs.iter().take(40) {
        lines.push(format!(
            "- [id={} | role={} | status={}] {} | provenance={} | sampleTarget={} | license={}\n  schema={}\n  split={}\n  leakageChecks={}",
            s.id,
            s.role.as_str(),
            s.status.as_str(),
            s.name,
            s.source_provenance.as_deref().unwrap_or("-"),
            s.sample_size_target.as_deref().unwrap_or("-"),
            s.license.as_deref().unwrap_or("-"),
            truncate_text(&s.schema_json, 300),
            truncate_text(&s.split_strategy_json, 300),
            truncate_text(&s.leakage_checks_json, 300),
        ));
    }
    lines.join("\n")
}

fn format_experiment_plans_summary(plans: &[ResearchExperimentPlan]) -> String {
    if plans.is_empty() {
        return "No experiment plans registered yet in research_experiment_plan.".to_string();
    }
    let mut lines = Vec::with_capacity(plans.len() + 1);
    lines.push(format!("Registered experiment plans ({}):", plans.len()));
    for p in plans.iter().take(30) {
        lines.push(format!(
            "- [id={} | status={}] {} | hypothesis={} | boundFactCodes=[{}]\n  baselines={}\n  ablations={}\n  metrics={}\n  stats={}",
            p.id,
            p.status.as_str(),
            p.title,
            p.hypothesis_ref.as_deref().unwrap_or("-"),
            p.bound_fact_codes.join(", "),
            truncate_text(&p.baselines_json, 240),
            truncate_text(&p.ablations_json, 240),
            truncate_text(&p.metrics_json, 240),
            truncate_text(&p.statistical_tests_json, 240),
        ));
    }
    lines.join("\n")
}

pub async fn run_dataset_architect(
    state: &Arc<AppState>,
    req: RunDatasetArchitectInput,
    emit: TaskEmitter,
) -> AppResult<DatasetArchitectRunResult> {
    run_dataset_architect_with_stream(state, req, emit, None).await
}

pub async fn run_dataset_architect_with_stream(
    state: &Arc<AppState>,
    req: RunDatasetArchitectInput,
    emit: TaskEmitter,
    on_stream: Option<AgentStreamEmitter>,
) -> AppResult<DatasetArchitectRunResult> {
    let tools = ToolRegistry::with_research_tools();
    run_dataset_architect_with_tools_and_stream(state, req, &tools, emit, on_stream).await
}

pub async fn run_dataset_architect_with_tools(
    state: &Arc<AppState>,
    req: RunDatasetArchitectInput,
    tool_registry: &ToolRegistry,
    emit: TaskEmitter,
) -> AppResult<DatasetArchitectRunResult> {
    run_dataset_architect_with_tools_and_stream(state, req, tool_registry, emit, None).await
}

pub async fn run_dataset_architect_with_tools_and_stream(
    state: &Arc<AppState>,
    req: RunDatasetArchitectInput,
    tool_registry: &ToolRegistry,
    emit: TaskEmitter,
    on_stream: Option<AgentStreamEmitter>,
) -> AppResult<DatasetArchitectRunResult> {
    let project_id = req.project_id.trim().to_string();
    if project_id.is_empty() {
        return Err(AppError::invalid_input("projectId cannot be empty"));
    }

    let role_used = ModelRole::Main;

    let (
        out_lang,
        effective_epistemic,
        charter_ctx,
        paper_evidence_ctx,
        dataset_specs_ctx,
        task_view,
        step_id,
    ) = {
        let mut conn = state
            .db
            .lock()
            .map_err(|_| AppError::db("DB lock poisoned"))?;
        let project = research_project_get(&conn, &project_id)?;
        let app_settings = settings::get_settings(&conn)?;
        let out_lang = resolve_out_lang(req.out_lang.as_deref(), &app_settings)?;
        let charter = get_charter(&conn, &project_id)?;
        let effective_epistemic = req
            .epistemic_mode
            .or_else(|| charter.as_ref().map(|c| c.epistemic_mode))
            .unwrap_or(EpistemicMode::Exploration);

        let project_papers = research_paper_list(
            &conn,
            Some(PaperListFilter {
                project_id: Some(project_id.clone()),
                limit: Some(200),
                ..Default::default()
            }),
        )?
        .items;
        let evidence = list_paper_evidence(&conn, &project_id)?;
        let specs = list_dataset_specs(&conn, &project_id)?;

        let charter_ctx = format_full_charter_context(&project.title, charter.as_ref());
        let notes_empty: HashMap<String, Vec<PaperNoteView>> = HashMap::new();
        let paper_evidence_ctx =
            format_paper_evidence_context(&project_papers, &evidence, &notes_empty, false);
        let dataset_specs_ctx = format_dataset_specs_summary(&specs);

        let task_id = Uuid::now_v7().to_string();
        let step_id = Uuid::now_v7().to_string();
        let title = format!("Dataset Architect · {}", project.title);
        let params_json = serde_json::to_string(&json!({
            "agentId": "dataset-architect",
            "projectId": &project_id,
            "epistemicMode": effective_epistemic.as_str(),
            "outLang": &out_lang,
        }))?;
        let steps = vec![NewTaskStep {
            id: step_id.clone(),
            step_key: "dataset_architect".to_string(),
            ord: 0,
            title: "Dataset Architect & Curation Specialist".to_string(),
            step_kind: "agent_loop".to_string(),
            input_json: json!({
                "agentId": "dataset-architect",
                "projectId": &project_id,
            })
            .to_string(),
        }];

        let task_view = create_task_with_steps(
            &mut conn,
            &task_id,
            "agent",
            Some("dataset-architect"),
            "research_project",
            &project_id,
            &title,
            &params_json,
            3_500,
            2_000,
            0.0,
            &steps,
        )?;

        (
            out_lang,
            effective_epistemic,
            charter_ctx,
            paper_evidence_ctx,
            dataset_specs_ctx,
            task_view,
            step_id,
        )
    };

    let task_id = task_view.id.clone();
    let cancel = register_resume_token(state, &task_id)?;
    emit(TaskEvent::Started {
        task: task_view.clone(),
    });

    {
        let conn = state
            .db
            .lock()
            .map_err(|_| AppError::db("DB lock poisoned"))?;
        checkpoint_step_running(&conn, &task_id, &step_id)?;
    }
    emit(TaskEvent::StepStarted {
        task_id: task_id.clone(),
        step_id: step_id.clone(),
        step_key: "dataset_architect".to_string(),
        title: "Dataset Architect".to_string(),
        completed_steps: 0,
        total_steps: 1,
    });

    let budgets_override = if req.max_turns.is_some() || req.max_tool_calls.is_some() {
        Some(AgentBudgets {
            max_turns: req.max_turns.unwrap_or(0),
            max_tool_calls: req.max_tool_calls.unwrap_or(0),
            max_total_tokens: 0,
        })
    } else {
        None
    };

    let mut goal = req
        .task_goal
        .as_deref()
        .or(req.focus.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| {
            "Design, verify, and audit primary/benchmark dataset schemas, train-val-test splits, decontamination leakage checks, and bias notes for the research charter, then persist specs via upsert_dataset_spec."
                .to_string()
        });
    if let Some(ds_name) = req
        .dataset_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        goal = format!("Target Dataset: {ds_name}\n{goal}");
    }

    let live_cb = make_research_agent_live_emitter(
        &on_stream,
        &task_id,
        &step_id,
        "dataset-architect",
    );
    let loop_res = run_agent_loop_with_events(
        state,
        AgentLoopRequest {
            agent_id: "dataset-architect".to_string(),
            scope_kind: "research_project".to_string(),
            scope_id: project_id.clone(),
            task_id: Some(task_id.clone()),
            step_id: Some(step_id.clone()),
            session_id: None,
            role_override: Some(role_used),
            out_lang,
            prompt_context: json!({
                "charterContext": charter_ctx,
                "paperEvidenceContext": paper_evidence_ctx,
                "datasetSpecsContext": dataset_specs_ctx,
                "taskGoal": goal,
                "customPrompt": req.custom_prompt,
            }),
            budgets_override,
            temperature: Some(0.25),
            max_tokens_per_turn: None,
            epistemic_mode: Some(effective_epistemic),
        },
        tool_registry,
        &cancel,
        live_cb,
    )
    .await;

    let outcome = match loop_res {
        Ok(o) => o,
        Err(err) => {
            unregister_task_token(state, &task_id);
            if err.code == "cancelled" || cancel.is_cancelled() {
                let view = {
                    let mut conn = state
                        .db
                        .lock()
                        .map_err(|_| AppError::db("DB lock poisoned"))?;
                    mark_task_cancelled(&mut conn, &task_id)?
                };
                emit(TaskEvent::Cancelled { task: view });
            } else {
                let view = {
                    let mut conn = state
                        .db
                        .lock()
                        .map_err(|_| AppError::db("DB lock poisoned"))?;
                    let _ = checkpoint_step_failed(
                        &mut conn,
                        &task_id,
                        &step_id,
                        err.code,
                        &err.message,
                    );
                    finalize_task_failed(&conn, &task_id, err.code, &err.message)?
                };
                emit(TaskEvent::Failed {
                    task: view,
                    code: err.code.to_string(),
                    message: err.message.clone(),
                });
            }
            return Err(err);
        }
    };

    unregister_task_token(state, &task_id);

    let outcome_json = serde_json::to_string(&outcome)?;
    let (done_cnt, total_cnt, completed_view, specs_after) = {
        let mut conn = state
            .db
            .lock()
            .map_err(|_| AppError::db("DB lock poisoned"))?;
        let (done_cnt, total_cnt) = checkpoint_step_completed(
            &mut conn,
            &task_id,
            &step_id,
            &outcome_json,
            outcome.prompt_tokens,
            outcome.completion_tokens,
            outcome.cost_cny,
        )?;
        let completed_view = finalize_task_completed(&conn, &task_id, None)?;
        let specs_after = list_dataset_specs(&conn, &project_id)?;
        (done_cnt, total_cnt, completed_view, specs_after)
    };

    emit(TaskEvent::StepCompleted {
        task_id: task_id.clone(),
        step_id,
        step_key: "dataset_architect".to_string(),
        completed_steps: done_cnt,
        total_steps: total_cnt,
    });
    emit(TaskEvent::Completed {
        task: completed_view.clone(),
        artifact_id: None,
    });

    let epistemic_report = outcome.epistemic_report.clone();
    Ok(DatasetArchitectRunResult {
        task: completed_view,
        role_used,
        outcome,
        specs: specs_after,
        epistemic_report,
    })
}

pub async fn run_experiment_analyst(
    state: &Arc<AppState>,
    req: RunExperimentAnalystInput,
    emit: TaskEmitter,
) -> AppResult<ExperimentAnalystRunResult> {
    run_experiment_analyst_with_stream(state, req, emit, None).await
}

pub async fn run_experiment_analyst_with_stream(
    state: &Arc<AppState>,
    req: RunExperimentAnalystInput,
    emit: TaskEmitter,
    on_stream: Option<AgentStreamEmitter>,
) -> AppResult<ExperimentAnalystRunResult> {
    let tools = ToolRegistry::with_research_tools();
    run_experiment_analyst_with_tools_and_stream(state, req, &tools, emit, on_stream).await
}

pub async fn run_experiment_analyst_with_tools(
    state: &Arc<AppState>,
    req: RunExperimentAnalystInput,
    tool_registry: &ToolRegistry,
    emit: TaskEmitter,
) -> AppResult<ExperimentAnalystRunResult> {
    run_experiment_analyst_with_tools_and_stream(state, req, tool_registry, emit, None).await
}

pub async fn run_experiment_analyst_with_tools_and_stream(
    state: &Arc<AppState>,
    req: RunExperimentAnalystInput,
    tool_registry: &ToolRegistry,
    emit: TaskEmitter,
    on_stream: Option<AgentStreamEmitter>,
) -> AppResult<ExperimentAnalystRunResult> {
    let project_id = req.project_id.trim().to_string();
    if project_id.is_empty() {
        return Err(AppError::invalid_input("projectId cannot be empty"));
    }

    let (
        out_lang,
        role_used,
        effective_epistemic,
        charter_ctx,
        dataset_specs_ctx,
        result_facts_summary,
        experiment_plans_ctx,
        task_view,
        step_id,
    ) = {
        let mut conn = state
            .db
            .lock()
            .map_err(|_| AppError::db("DB lock poisoned"))?;
        let project = research_project_get(&conn, &project_id)?;
        let app_settings = settings::get_settings(&conn)?;
        let out_lang = resolve_out_lang(req.out_lang.as_deref(), &app_settings)?;
        let role_used = if resolve_role_target(&conn, state.secrets.as_ref(), ModelRole::Reasoner).is_ok() {
            ModelRole::Reasoner
        } else {
            ModelRole::Main
        };
        let effective_epistemic = req.epistemic_mode.unwrap_or(EpistemicMode::Grounded);

        let charter = get_charter(&conn, &project_id)?;
        let specs = list_dataset_specs(&conn, &project_id)?;
        let facts = list_result_facts(&conn, &project_id)?;
        let plans = list_experiment_plans(&conn, &project_id)?;

        let charter_ctx = format_full_charter_context(&project.title, charter.as_ref());
        let dataset_specs_ctx = format_dataset_specs_summary(&specs);
        let result_facts_summary = format_result_facts_summary(&facts);
        let experiment_plans_ctx = format_experiment_plans_summary(&plans);

        let task_id = Uuid::now_v7().to_string();
        let step_id = Uuid::now_v7().to_string();
        let title = format!("Experiment Analyst · {}", project.title);
        let params_json = serde_json::to_string(&json!({
            "agentId": "experiment-analyst",
            "projectId": &project_id,
            "planId": &req.plan_id,
            "roleUsed": role_used,
            "epistemicMode": effective_epistemic.as_str(),
            "outLang": &out_lang,
        }))?;
        let steps = vec![NewTaskStep {
            id: step_id.clone(),
            step_key: "experiment_analyst".to_string(),
            ord: 0,
            title: "Experiment Matrix & Empirical Analyst".to_string(),
            step_kind: "agent_loop".to_string(),
            input_json: json!({
                "agentId": "experiment-analyst",
                "projectId": &project_id,
            })
            .to_string(),
        }];

        let task_view = create_task_with_steps(
            &mut conn,
            &task_id,
            "agent",
            Some("experiment-analyst"),
            "research_project",
            &project_id,
            &title,
            &params_json,
            3_500,
            2_000,
            0.0,
            &steps,
        )?;

        (
            out_lang,
            role_used,
            effective_epistemic,
            charter_ctx,
            dataset_specs_ctx,
            result_facts_summary,
            experiment_plans_ctx,
            task_view,
            step_id,
        )
    };

    let task_id = task_view.id.clone();
    let cancel = register_resume_token(state, &task_id)?;
    emit(TaskEvent::Started {
        task: task_view.clone(),
    });

    {
        let conn = state
            .db
            .lock()
            .map_err(|_| AppError::db("DB lock poisoned"))?;
        checkpoint_step_running(&conn, &task_id, &step_id)?;
    }
    emit(TaskEvent::StepStarted {
        task_id: task_id.clone(),
        step_id: step_id.clone(),
        step_key: "experiment_analyst".to_string(),
        title: "Experiment Analyst".to_string(),
        completed_steps: 0,
        total_steps: 1,
    });

    let budgets_override = if req.max_turns.is_some() || req.max_tool_calls.is_some() {
        Some(AgentBudgets {
            max_turns: req.max_turns.unwrap_or(0),
            max_tool_calls: req.max_tool_calls.unwrap_or(0),
            max_total_tokens: 0,
        })
    } else {
        None
    };

    let mut goal = req
        .task_goal
        .as_deref()
        .or(req.focus.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| {
            "Design compute-fair baseline and ablation matrices tied to charter hypotheses, verify SHA-256 result_fact metrics, specify statistical tests, attribute anomalies, and persist via upsert_experiment_plan."
                .to_string()
        });
    if let Some(pid) = req
        .plan_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        goal = format!("Target Experiment Plan ID: {pid}\n{goal}");
    }

    let live_cb = make_research_agent_live_emitter(
        &on_stream,
        &task_id,
        &step_id,
        "experiment-analyst",
    );
    let loop_res = run_agent_loop_with_events(
        state,
        AgentLoopRequest {
            agent_id: "experiment-analyst".to_string(),
            scope_kind: "research_project".to_string(),
            scope_id: project_id.clone(),
            task_id: Some(task_id.clone()),
            step_id: Some(step_id.clone()),
            session_id: None,
            role_override: Some(role_used),
            out_lang,
            prompt_context: json!({
                "charterContext": charter_ctx,
                "datasetSpecsContext": dataset_specs_ctx,
                "resultFactsSummary": result_facts_summary,
                "experimentPlansContext": experiment_plans_ctx,
                "taskGoal": goal,
                "customPrompt": req.custom_prompt,
            }),
            budgets_override,
            temperature: Some(0.15),
            max_tokens_per_turn: None,
            epistemic_mode: Some(effective_epistemic),
        },
        tool_registry,
        &cancel,
        live_cb,
    )
    .await;

    let outcome = match loop_res {
        Ok(o) => o,
        Err(err) => {
            unregister_task_token(state, &task_id);
            if err.code == "cancelled" || cancel.is_cancelled() {
                let view = {
                    let mut conn = state
                        .db
                        .lock()
                        .map_err(|_| AppError::db("DB lock poisoned"))?;
                    mark_task_cancelled(&mut conn, &task_id)?
                };
                emit(TaskEvent::Cancelled { task: view });
            } else {
                let view = {
                    let mut conn = state
                        .db
                        .lock()
                        .map_err(|_| AppError::db("DB lock poisoned"))?;
                    let _ = checkpoint_step_failed(
                        &mut conn,
                        &task_id,
                        &step_id,
                        err.code,
                        &err.message,
                    );
                    finalize_task_failed(&conn, &task_id, err.code, &err.message)?
                };
                emit(TaskEvent::Failed {
                    task: view,
                    code: err.code.to_string(),
                    message: err.message.clone(),
                });
            }
            return Err(err);
        }
    };

    unregister_task_token(state, &task_id);

    let outcome_json = serde_json::to_string(&outcome)?;
    let (done_cnt, total_cnt, completed_view, plans_after) = {
        let mut conn = state
            .db
            .lock()
            .map_err(|_| AppError::db("DB lock poisoned"))?;
        let (done_cnt, total_cnt) = checkpoint_step_completed(
            &mut conn,
            &task_id,
            &step_id,
            &outcome_json,
            outcome.prompt_tokens,
            outcome.completion_tokens,
            outcome.cost_cny,
        )?;
        let completed_view = finalize_task_completed(&conn, &task_id, None)?;
        let plans_after = list_experiment_plans(&conn, &project_id)?;
        (done_cnt, total_cnt, completed_view, plans_after)
    };

    emit(TaskEvent::StepCompleted {
        task_id: task_id.clone(),
        step_id,
        step_key: "experiment_analyst".to_string(),
        completed_steps: done_cnt,
        total_steps: total_cnt,
    });
    emit(TaskEvent::Completed {
        task: completed_view.clone(),
        artifact_id: None,
    });

    let epistemic_report = outcome.epistemic_report.clone();
    Ok(ExperimentAnalystRunResult {
        task: completed_view,
        role_used,
        outcome,
        plans: plans_after,
        epistemic_report,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    use serde_json::json;
    use tempfile::tempdir;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

    use super::*;
    use crate::db::{now_millis, open_memory};
    use crate::llm::ModelCaps;
    use crate::llm::gateway::{LlmGateway, RetryConfig};
    use crate::llm::transport::DirectHttpTransport;
    use crate::materials::course_create;
    use crate::providers::{ProviderInput, ProviderKind, set_model_caps, upsert_provider};
    use crate::research::library::research_project_upsert;
    use crate::research::providers::ProviderEndpoints;
    use crate::research::types::ResearchProjectInput;
    use crate::research::workbench::{
        ClaimAuditStatus, ClaimAuditUpsertInput, ManuscriptSectionUpsertInput,
        ResearchCharterUpsertInput, ResultFactStatus, ResultFactUpsertInput, upsert_charter,
        upsert_claim_audit, upsert_manuscript_section, upsert_result_fact,
    };
    use crate::secrets::MemoryStore;
    use crate::settings::{AppSettings, ModelRef, set_settings};
    use crate::sidecar::SidecarManager;
    use crate::tasks::{noop_emitter, task_get};

    struct SeqResponder {
        idx: Arc<AtomicUsize>,
        bodies: Vec<serde_json::Value>,
        captured_prompts: Arc<Mutex<Vec<String>>>,
    }

    impl Respond for SeqResponder {
        fn respond(&self, req: &Request) -> ResponseTemplate {
            let body_text = String::from_utf8_lossy(&req.body).to_string();
            self.captured_prompts.lock().unwrap().push(body_text);
            let i = self.idx.fetch_add(1, Ordering::SeqCst);
            let body = self
                .bodies
                .get(i)
                .unwrap_or_else(|| self.bodies.last().unwrap());
            ResponseTemplate::new(200).set_body_json(body.clone())
        }
    }

    fn build_agent_test_state(llm_uri: &str) -> (Arc<AppState>, tempfile::TempDir) {
        let dir = tempdir().unwrap();
        let conn = open_memory().unwrap();
        let http = reqwest::Client::new();
        let gateway = LlmGateway::with_transport(
            Arc::new(DirectHttpTransport::new(http.clone())),
            RetryConfig::no_retry(),
            4,
        );
        let state = Arc::new(AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http,
            llm: Arc::new(gateway),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(SidecarManager::new(None)),
            data_dir: dir.path().to_path_buf(),
            resource_dir: None,
            app_version: "0.1.0".to_string(),
        });

        {
            let conn = state.db.lock().unwrap();
            let prov = upsert_provider(
                &conn,
                state.secrets.as_ref(),
                ProviderInput {
                    id: None,
                    name: "Mock LLM".to_string(),
                    kind: ProviderKind::OpenaiCompatible,
                    base_url: llm_uri.to_string(),
                    api_key: Some("sk-test".to_string()),
                },
            )
            .unwrap();
            set_model_caps(
                &conn,
                &prov.id,
                "test-model",
                &ModelCaps {
                    vision: false,
                    json: true,
                    tools: true,
                    reasoning: true,
                    context_window: Some(64_000),
                },
            )
            .unwrap();
            let mut roles = HashMap::new();
            roles.insert(
                ModelRole::Main,
                ModelRef {
                    provider_id: prov.id.clone(),
                    model: "test-model".to_string(),
                },
            );
            roles.insert(
                ModelRole::Reasoner,
                ModelRef {
                    provider_id: prov.id,
                    model: "test-model".to_string(),
                },
            );
            set_settings(
                &conn,
                &AppSettings {
                    ui_lang: "en-US".to_string(),
                    output_lang: Some("en-US".to_string()),
                    roles,
                    ..AppSettings::default()
                },
            )
            .unwrap();
        }
        (state, dir)
    }

    #[tokio::test]
    async fn literature_scout_pauses_at_hitl_checkpoint_and_human_approval_seeds_evidence_matrix() {
        let llm_server = MockServer::start().await;
        let provider_server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/works"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "results": [
                    {
                        "id": "https://openalex.org/W101",
                        "title": "Speculative Decoding for Efficient Transformers",
                        "publication_year": 2024,
                        "doi": "https://doi.org/10.1000/spec.2024",
                        "cited_by_count": 310,
                        "authorships": [{ "author": { "display_name": "Yaniv Leviathan" } }],
                        "primary_location": { "source": { "display_name": "ICML" } }
                    },
                    {
                        "id": "https://openalex.org/W102",
                        "title": "Unrelated Cooking Recipes",
                        "publication_year": 2022,
                        "doi": "https://doi.org/10.1000/cook.2022",
                        "cited_by_count": 5
                    }
                ]
            })))
            .mount(&provider_server)
            .await;

        let captured = Arc::new(Mutex::new(Vec::new()));
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(SeqResponder {
                idx: Arc::new(AtomicUsize::new(0)),
                captured_prompts: Arc::clone(&captured),
                bodies: vec![
                    // Turn 1: Search academic providers
                    json!({
                        "choices": [{
                            "message": {
                                "role": "assistant",
                                "content": null,
                                "tool_calls": [{
                                    "id": "sc_1",
                                    "type": "function",
                                    "function": {
                                        "name": "search_academic_providers",
                                        "arguments": "{\"query\":\"speculative decoding\",\"providers\":[\"openalex\"]}"
                                    }
                                }]
                            },
                            "finish_reason": "tool_calls"
                        }],
                        "usage": { "prompt_tokens": 110, "completion_tokens": 30 }
                    }),
                    // Turn 2: Record two PRISMA screening proposals
                    json!({
                        "choices": [{
                            "message": {
                                "role": "assistant",
                                "content": null,
                                "tool_calls": [
                                    {
                                        "id": "sc_2",
                                        "type": "function",
                                        "function": {
                                            "name": "record_screening_candidate",
                                            "arguments": "{\"externalId\":\"doi:10.1000/spec.2024\",\"title\":\"Speculative Decoding for Efficient Transformers\",\"authors\":[\"Yaniv Leviathan\"],\"year\":2024,\"venue\":\"ICML\",\"queryProvenance\":\"openalex:speculative decoding\",\"stage\":\"ta_in\",\"reason\":\"Directly addresses inference speedup RQ\"}"
                                        }
                                    },
                                    {
                                        "id": "sc_3",
                                        "type": "function",
                                        "function": {
                                            "name": "record_screening_candidate",
                                            "arguments": "{\"externalId\":\"doi:10.1000/cook.2022\",\"title\":\"Unrelated Cooking Recipes\",\"year\":2022,\"queryProvenance\":\"openalex:speculative decoding\",\"stage\":\"ta_out\",\"reason\":\"Off-topic\"}"
                                        }
                                    }
                                ]
                            },
                            "finish_reason": "tool_calls"
                        }],
                        "usage": { "prompt_tokens": 180, "completion_tokens": 80 }
                    }),
                    // Turn 3: Emit PRISMA funnel summary
                    json!({
                        "choices": [{
                            "message": {
                                "role": "assistant",
                                "content": "PRISMA Funnel: 2 retrieved, 1 proposed ta_in, 1 proposed ta_out. Awaiting researcher approval."
                            },
                            "finish_reason": "stop"
                        }],
                        "usage": { "prompt_tokens": 220, "completion_tokens": 25 }
                    }),
                ],
            })
            .expect(3)
            .mount(&llm_server)
            .await;

        let (state, _dir) = build_agent_test_state(&llm_server.uri());
        let project_id = {
            let conn = state.db.lock().unwrap();
            let p = research_project_upsert(
                &conn,
                ResearchProjectInput {
                    title: "Fast LLM Inference".to_string(),
                    ..Default::default()
                },
            )
            .unwrap();
            upsert_charter(
                &conn,
                ResearchCharterUpsertInput {
                    project_id: p.id.clone(),
                    rq: Some("How does speculative decoding improve throughput?".to_string()),
                    target_venue: Some("neurips".to_string()),
                    ..Default::default()
                },
            )
            .unwrap();
            p.id
        };

        let tools = ToolRegistry::with_research_tools_and_endpoints(ProviderEndpoints {
            arxiv_base_url: format!("{}/arxiv", provider_server.uri()),
            openalex_base_url: format!("{}/works", provider_server.uri()),
            s2_base_url: format!("{}/s2", provider_server.uri()),
            crossref_base_url: format!("{}/crossref", provider_server.uri()),
            max_retry_wait_ms: 10,
        });

        let scout_res = run_literature_scout_with_tools(
            &state,
            RunLiteratureScoutInput {
                project_id: project_id.clone(),
                ..Default::default()
            },
            &tools,
            noop_emitter(),
        )
        .await
        .unwrap();

        assert_eq!(scout_res.task.status, TaskStatus::AwaitingApproval);
        assert_eq!(scout_res.candidates.len(), 2);
        assert!(scout_res.candidates.iter().all(|c| c.decided_by == "agent"));

        // Verify checkpoint payload persisted on paused checkpoint step
        {
            let conn = state.db.lock().unwrap();
            let detail = task_get(&conn, &scout_res.task.id).unwrap();
            let cp = detail
                .steps
                .iter()
                .find(|s| s.step_key == "hitl_screening_approval")
                .unwrap();
            assert!(cp.checkpoint_payload_json.is_some());
            assert!(
                cp.checkpoint_payload_json
                    .as_deref()
                    .unwrap()
                    .contains("Speculative Decoding")
            );
        }

        // Human approves the first candidate (`ft_in`) and excludes the second (`ta_out`)
        let in_cand = scout_res
            .candidates
            .iter()
            .find(|c| c.title.contains("Speculative"))
            .unwrap();
        let out_cand = scout_res
            .candidates
            .iter()
            .find(|c| c.title.contains("Cooking"))
            .unwrap();

        let approved = approve_literature_scout_checkpoint(
            &state,
            ApproveScoutCheckpointInput {
                task_id: scout_res.task.id.clone(),
                project_id: project_id.clone(),
                decisions: vec![
                    ScreeningDecisionItem {
                        screening_id: in_cand.id.clone(),
                        stage: ScreeningStage::FtIn,
                        reason: Some("Core baseline paper".to_string()),
                        decided_by: None,
                    },
                    ScreeningDecisionItem {
                        screening_id: out_cand.id.clone(),
                        stage: ScreeningStage::TaOut,
                        reason: Some("Excluded by human".to_string()),
                        decided_by: None,
                    },
                ],
                note: Some("PRISMA batch 1 approved".to_string()),
            },
            noop_emitter(),
        )
        .await
        .unwrap();

        assert_eq!(approved.task.status, TaskStatus::Completed);
        assert_eq!(approved.updated_screenings.len(), 2);
        assert!(
            approved
                .updated_screenings
                .iter()
                .all(|s| s.decided_by == "human")
        );
        assert_eq!(approved.seeded_evidence.len(), 1);

        let conn = state.db.lock().unwrap();
        let matrix = list_paper_evidence(&conn, &project_id).unwrap();
        assert_eq!(matrix.len(), 1);
    }

    #[tokio::test]
    async fn claim_auditor_delta_skips_unchanged_records_verdicts_and_never_mutates_prose() {
        let llm_server = MockServer::start().await;
        let call_count = Arc::new(AtomicUsize::new(0));
        let captured = Arc::new(Mutex::new(Vec::new()));

        let (state, _dir) = build_agent_test_state(&llm_server.uri());
        let original_draft = "[claim:C1] Our sparse kernel achieves {{fact:N001}} top-1 accuracy [[cite:ck_aud_1|p.4]].\n[claim:C2] Baseline latency is 12ms [[cite:ck_aud_1|p.4]].";

        let (project_id, section_id) = {
            let conn = state.db.lock().unwrap();
            let now = now_millis();
            let course = course_create(&conn, "Research Lib", None).unwrap();
            conn.execute(
                "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, warnings_json, created_at, updated_at)
                 VALUES ('mat_aud', ?1, 'pdf', 'Sparse Kernel Paper', '/tmp/s.pdf', 'sha_aud', 10, 'ready', '[]', ?2, ?2)",
                params![&course.id, now],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
                 VALUES ('sec_aud', 'mat_aud', NULL, 0, 1, 'Results', 1, 10)",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, token_count)
                 VALUES ('ck_aud_1', 'sec_aud', 'mat_aud', 0, 'Table 1 shows our sparse kernel reaches 94.2% accuracy with 12ms baseline latency.', 4, 4, 24)",
                [],
            )
            .unwrap();

            let p = research_project_upsert(
                &conn,
                ResearchProjectInput {
                    title: "Sparse Kernel Manuscript".to_string(),
                    ..Default::default()
                },
            )
            .unwrap();
            upsert_result_fact(
                &conn,
                ResultFactUpsertInput {
                    project_id: p.id.clone(),
                    fact_code: Some("N001".to_string()),
                    metric: "Top-1 Accuracy".to_string(),
                    value: "94.2".to_string(),
                    unit: Some("%".to_string()),
                    status: Some(ResultFactStatus::Observed),
                    ..Default::default()
                },
            )
            .unwrap();
            let sec = upsert_manuscript_section(
                &conn,
                ManuscriptSectionUpsertInput {
                    project_id: p.id.clone(),
                    slug: "results".to_string(),
                    title: "Results".to_string(),
                    draft_md: Some(original_draft.to_string()),
                    ..Default::default()
                },
            )
            .unwrap();
            // Pre-audit C2 with exact matching claim_hash so Run 1 skips C2!
            let c2_text = "Baseline latency is 12ms [[cite:ck_aud_1|p.4]].";
            upsert_claim_audit(
                &conn,
                ClaimAuditUpsertInput {
                    id: None,
                    project_id: p.id.clone(),
                    section_id: Some(sec.id.clone()),
                    claim_code: "C2".to_string(),
                    claim_text: c2_text.to_string(),
                    claim_hash: Some(sha256_hex(c2_text.as_bytes())),
                    evidence_links: Some(json!(["chunk:ck_aud_1"])),
                    audit_status: Some(ClaimAuditStatus::Supported),
                    auditor_note: Some("Pre-audited".to_string()),
                    review_items: None,
                },
            )
            .unwrap();
            (p.id, sec.id)
        };

        let c1_text = "Our sparse kernel achieves {{fact:N001}} top-1 accuracy [[cite:ck_aud_1|p.4]].";
        let c1_hash = sha256_hex(c1_text.as_bytes());
        let record_args = json!({
            "sectionId": section_id,
            "claimCode": "C1",
            "claimText": c1_text,
            "claimHash": c1_hash,
            "auditStatus": "supported",
            "evidenceLinks": ["chunk:ck_aud_1", "fact:N001"],
            "auditorNote": "Verified verbatim against chunk ck_aud_1 and fact N001."
        })
        .to_string();

        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(SeqResponder {
                idx: Arc::clone(&call_count),
                captured_prompts: Arc::clone(&captured),
                bodies: vec![
                    // Turn 1: Auditor fetches chunk + result fact + tries forbidden prose write
                    json!({
                        "choices": [{
                            "message": {
                                "role": "assistant",
                                "content": null,
                                "tool_calls": [
                                    {
                                        "id": "au_1",
                                        "type": "function",
                                        "function": {
                                            "name": "fetch_chunks_by_id",
                                            "arguments": "{\"chunkIds\":[\"ck_aud_1\"]}"
                                        }
                                    },
                                    {
                                        "id": "au_2",
                                        "type": "function",
                                        "function": {
                                            "name": "lookup_result_facts",
                                            "arguments": "{\"factCodes\":[\"N001\"]}"
                                        }
                                    },
                                    {
                                        "id": "au_3",
                                        "type": "function",
                                        "function": {
                                            "name": "edit_manuscript_section",
                                            "arguments": "{\"draft_md\":\"CORRUPTED\"}"
                                        }
                                    }
                                ]
                            },
                            "finish_reason": "tool_calls"
                        }],
                        "usage": { "prompt_tokens": 150, "completion_tokens": 45 }
                    }),
                    // Turn 2: Auditor records C1 verdict
                    json!({
                        "choices": [{
                            "message": {
                                "role": "assistant",
                                "content": null,
                                "tool_calls": [{
                                    "id": "au_4",
                                    "type": "function",
                                    "function": {
                                        "name": "record_claim_audit",
                                        "arguments": record_args
                                    }
                                }]
                            },
                            "finish_reason": "tool_calls"
                        }],
                        "usage": { "prompt_tokens": 220, "completion_tokens": 40 }
                    }),
                    // Turn 3: Final report
                    json!({
                        "choices": [{
                            "message": {
                                "role": "assistant",
                                "content": "Audit complete: C1 supported."
                            },
                            "finish_reason": "stop"
                        }],
                        "usage": { "prompt_tokens": 260, "completion_tokens": 15 }
                    }),
                ],
            })
            .expect(3)
            .mount(&llm_server)
            .await;

        let tools = ToolRegistry::with_research_tools();

        // Run 1: Delta-only (C2 skipped, C1 audited)
        let res1 = run_claim_citation_auditor_with_tools(
            &state,
            RunClaimAuditorInput {
                project_id: project_id.clone(),
                force_recheck: false,
                ..Default::default()
            },
            &tools,
            noop_emitter(),
        )
        .await
        .unwrap();

        assert_eq!(res1.task.status, TaskStatus::Completed);
        assert_eq!(res1.extracted_claims_count, 2);
        assert_eq!(res1.skipped_claims_count, 1);
        assert_eq!(res1.delta_claims_count, 1);
        assert!(res1.llm_called);
        assert_eq!(res1.outcome.as_ref().unwrap().denied_tool_calls, 1);
        assert_eq!(res1.audits.len(), 2);
        assert!(
            res1.audits
                .iter()
                .any(|a| a.claim_code == "C1" && a.audit_status == ClaimAuditStatus::Supported)
        );

        // Verify manuscript_section.draft_md was NEVER mutated!
        {
            let conn = state.db.lock().unwrap();
            let sections = list_manuscript_sections(&conn, &project_id).unwrap();
            assert_eq!(sections.len(), 1);
            assert_eq!(sections[0].draft_md, original_draft);
        }

        // Run 2: No changes & force_recheck=false -> ZERO LLM calls!
        let calls_before = call_count.load(Ordering::SeqCst);
        let res2 = run_claim_citation_auditor_with_tools(
            &state,
            RunClaimAuditorInput {
                project_id: project_id.clone(),
                force_recheck: false,
                ..Default::default()
            },
            &tools,
            noop_emitter(),
        )
        .await
        .unwrap();

        assert_eq!(call_count.load(Ordering::SeqCst), calls_before);
        assert!(!res2.llm_called);
        assert_eq!(res2.skipped_claims_count, 2);
        assert_eq!(res2.delta_claims_count, 0);
    }

    #[tokio::test]
    async fn manuscript_drafter_prehydrates_context_resets_claims_unverified_and_blocks_self_audit() {
        let llm_server = MockServer::start().await;
        let (state, _dir) = build_agent_test_state(&llm_server.uri());

        let (project_id, target_sec_id) = {
            let conn = state.db.lock().unwrap();
            let p = research_project_upsert(
                &conn,
                ResearchProjectInput {
                    title: "Sparse Flash Routing Study".to_string(),
                    ..Default::default()
                },
            )
            .unwrap();
            upsert_charter(
                &conn,
                ResearchCharterUpsertInput {
                    project_id: p.id.clone(),
                    rq: Some("Can block-sparse routing halve 128k prefill latency?".to_string()),
                    hypotheses: Some(json!([{"id": "H1", "statement": ">=2x speedup with <0.5% drop"}])),
                    target_venue: Some("iclr".to_string()),
                    status: Some(CharterStatus::Draft),
                    ..Default::default()
                },
            )
            .unwrap();
            let paper = crate::research::library::research_paper_create(
                &conn,
                PaperCreateInput {
                    project_id: Some(p.id.clone()),
                    title: "FlashAttention-3: Fast Attention".to_string(),
                    authors: Some(vec!["Jay Shah".to_string(), "Tri Dao".to_string()]),
                    year: Some(2024),
                    venue: Some("NeurIPS".to_string()),
                    ..Default::default()
                },
            )
            .unwrap();
            upsert_paper_evidence(
                &conn,
                PaperEvidenceUpsertInput {
                    project_id: p.id.clone(),
                    paper_id: paper.id.clone(),
                    problem: Some("Dense attention quadratic bottleneck".to_string()),
                    method: Some("Warp-specialized asynchronous GEMM".to_string()),
                    baselines: Some("FlashAttention-2, RingAttention".to_string()),
                    limitations: Some("Requires Hopper FP8 hardware".to_string()),
                    verified_by_human: Some(true),
                    ..Default::default()
                },
            )
            .unwrap();
            crate::research::library::research_note_upsert(
                &conn,
                crate::research::types::PaperNoteUpsertInput {
                    id: None,
                    paper_id: paper.id.clone(),
                    page_number: Some(6),
                    quote_text: Some("Up to 1.8x faster than FA-2 on H100".to_string()),
                    content_md: "Key baseline reference for prefill latency.".to_string(),
                    note_kind: Some(crate::research::types::PaperNoteKind::Method),
                },
            )
            .unwrap();
            upsert_result_fact(
                &conn,
                ResultFactUpsertInput {
                    project_id: p.id.clone(),
                    fact_code: Some("N001".to_string()),
                    metric: "Prefill Speedup".to_string(),
                    value: "2.15".to_string(),
                    unit: Some("x".to_string()),
                    condition: Some("128k context, H100".to_string()),
                    status: Some(ResultFactStatus::Observed),
                    ..Default::default()
                },
            )
            .unwrap();
            let mut intro_glossary = BTreeMap::new();
            intro_glossary.insert("BSR".to_string(), "Block-Sparse Routing".to_string());
            let _sec_prev = upsert_manuscript_section(
                &conn,
                ManuscriptSectionUpsertInput {
                    project_id: p.id.clone(),
                    ord: Some(0),
                    slug: "introduction".to_string(),
                    title: "Introduction".to_string(),
                    draft_md: Some("PRECEDING_SECTION_ANCHOR: We introduce BSR for long contexts.".to_string()),
                    glossary: Some(intro_glossary),
                    ..Default::default()
                },
            )
            .unwrap();
            let sec_target = upsert_manuscript_section(
                &conn,
                ManuscriptSectionUpsertInput {
                    project_id: p.id.clone(),
                    ord: Some(1),
                    slug: "experiments".to_string(),
                    title: "Experiments".to_string(),
                    outline: Some(json!(["Compare BSR against FlashAttention-3", "Report N001 speedup"])),
                    draft_md: Some("[claim:C1] Old approved draft.".to_string()),
                    status: Some(ManuscriptSectionStatus::Audited),
                    ..Default::default()
                },
            )
            .unwrap();
            let _sec_next = upsert_manuscript_section(
                &conn,
                ManuscriptSectionUpsertInput {
                    project_id: p.id.clone(),
                    ord: Some(2),
                    slug: "conclusion".to_string(),
                    title: "Conclusion".to_string(),
                    draft_md: Some("FOLLOWING_SECTION_ANCHOR: We summarize limitations and future work.".to_string()),
                    ..Default::default()
                },
            )
            .unwrap();
            // Pre-approve C1 to prove propose_section_draft strictly resets it to unverified!
            upsert_claim_audit(
                &conn,
                ClaimAuditUpsertInput {
                    id: None,
                    project_id: p.id.clone(),
                    section_id: Some(sec_target.id.clone()),
                    claim_code: "C1".to_string(),
                    claim_text: "Old approved draft.".to_string(),
                    claim_hash: None,
                    evidence_links: Some(json!(["fact:N001"])),
                    audit_status: Some(ClaimAuditStatus::Supported),
                    auditor_note: Some("Old approval".to_string()),
                    review_items: None,
                },
            )
            .unwrap();
            (p.id, sec_target.id)
        };

        let captured = Arc::new(Mutex::new(Vec::new()));
        let draft_args = json!({
            "sectionId": target_sec_id,
            "draftMd": "[claim:C1] BSR achieves a {{fact:N001}} prefill speedup over FlashAttention-3 \\cite{shah2024flashattention3}.\n[claim:C2] Unlike Hopper-only kernels, BSR generalizes across attention heads."
        })
        .to_string();

        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(SeqResponder {
                idx: Arc::new(AtomicUsize::new(0)),
                captured_prompts: Arc::clone(&captured),
                bodies: vec![
                    // Turn 1: Drafter calls propose_section_draft AND attempts forbidden record_claim_audit
                    json!({
                        "choices": [{
                            "message": {
                                "role": "assistant",
                                "content": null,
                                "tool_calls": [
                                    {
                                        "id": "dr_1",
                                        "type": "function",
                                        "function": {
                                            "name": "propose_section_draft",
                                            "arguments": draft_args
                                        }
                                    },
                                    {
                                        "id": "dr_2",
                                        "type": "function",
                                        "function": {
                                            "name": "record_claim_audit",
                                            "arguments": "{\"claimCode\":\"C1\",\"claimText\":\"Self approved\",\"auditStatus\":\"supported\"}"
                                        }
                                    }
                                ]
                            },
                            "finish_reason": "tool_calls"
                        }],
                        "usage": { "prompt_tokens": 320, "completion_tokens": 90 }
                    }),
                    // Turn 2: Final summary
                    json!({
                        "choices": [{
                            "message": {
                                "role": "assistant",
                                "content": "Drafted Experiments section binding {{fact:N001}} and tagged C1, C2 for independent audit."
                            },
                            "finish_reason": "stop"
                        }],
                        "usage": { "prompt_tokens": 410, "completion_tokens": 30 }
                    }),
                ],
            })
            .expect(2)
            .mount(&llm_server)
            .await;

        let tools = ToolRegistry::with_research_tools();
        let res = run_manuscript_drafter_with_tools(
            &state,
            RunManuscriptDrafterInput {
                project_id: project_id.clone(),
                section_id: target_sec_id.clone(),
                user_focus: Some("Highlight H1 speedup against FlashAttention-3".to_string()),
                ..Default::default()
            },
            &tools,
            noop_emitter(),
        )
        .await
        .unwrap();

        assert_eq!(res.task.status, TaskStatus::Completed);
        assert_eq!(res.outcome.denied_tool_calls, 1, "record_claim_audit must be denied by RBAC");
        assert_eq!(res.section.version, 2);
        assert_eq!(res.section.status, ManuscriptSectionStatus::Draft);
        assert!(res.section.draft_md.contains("{{fact:N001}}"));
        assert_eq!(res.lint_report.target_venue, "iclr");
        assert_eq!(res.unverified_claims.len(), 2);
        assert!(
            res.unverified_claims
                .iter()
                .all(|c| c.audit_status == ClaimAuditStatus::Unverified),
            "All drafted [claim:C#] markers must be strictly reset to unverified"
        );

        // Verify Turn 1 prompt was deterministically pre-hydrated with ALL mandatory context!
        let prompts = captured.lock().unwrap();
        let turn1 = &prompts[0];
        assert!(turn1.contains("Can block-sparse routing halve 128k prefill latency?"));
        assert!(turn1.contains("Block-Sparse Routing"));
        assert!(turn1.contains("PRECEDING_SECTION_ANCHOR"));
        assert!(turn1.contains("FOLLOWING_SECTION_ANCHOR"));
        assert!(turn1.contains("Warp-specialized asynchronous GEMM"));
        assert!(turn1.contains("Key baseline reference for prefill latency."));
        assert!(turn1.contains("{{fact:N001}}"));
        assert!(turn1.contains("Highlight H1 speedup against FlashAttention-3"));
    }

    #[test]
    fn check_polish_invariants_enforces_strict_conservation_across_all_token_categories() {
        let before = "[claim:C1] In the ever-evolving landscape, our method achieves {{fact:N001}} (94.2%) accuracy [[cite:ck_1|p.4]] with $O(n \\log n)$ complexity \\cite{vaswani2017attention} and @shah2024fast.\n\n$$\n\\mathcal{L}(\\theta) = \\sum_{i=1}^{N} \\ell_i\n$$\n\nLearning rate is 1e-4 with dropout 0.15.";

        // 1. Faithful academic tightening passes cleanly (even changing \cite -> \citep and rewrapping display math)
        let faithful_after = "[claim:C1] Our method achieves {{fact:N001}} (94.2%) accuracy [[cite:ck_1|p.4]] at $O(n \\log n)$ complexity \\citep{vaswani2017attention} and @shah2024fast.\n\n$$\\mathcal{L}(\\theta) = \\sum_{i=1}^{N} \\ell_i$$\n\nWe train with learning rate 1e-4 and dropout 0.15.";
        let ok_rep = check_polish_invariants(before, faithful_after);
        assert!(ok_rep.passed, "Faithful polish must pass: {:?}", ok_rep.violations);
        assert_eq!(ok_rep.before_counts.chunk_citations, 1);
        assert_eq!(ok_rep.before_counts.bib_citations, 2);
        assert_eq!(ok_rep.before_counts.fact_markers, 1);
        assert_eq!(ok_rep.before_counts.claim_markers, 1);
        assert_eq!(ok_rep.before_counts.math_formulas, 2);
        assert_eq!(ok_rep.before_counts.numeric_tokens, 3); // 94.2%, 1e-4, 0.15

        // 2. Dropped {{fact:N001}} -> rejected
        let dropped_fact = faithful_after.replace("{{fact:N001}}", "strong");
        let rep_fact = check_polish_invariants(before, &dropped_fact);
        assert!(!rep_fact.passed);
        assert!(rep_fact.violations.iter().any(|v| v.category == "fact_marker" && v.token == "{{fact:N001}}"));

        // 3. Dropped [[cite:ck_1|p.4]] -> rejected
        let dropped_cite = faithful_after.replace("[[cite:ck_1|p.4]]", "");
        let rep_cite = check_polish_invariants(before, &dropped_cite);
        assert!(!rep_cite.passed);
        assert!(rep_cite.violations.iter().any(|v| v.category == "chunk_citation"));

        // 4. Altered math formula -> rejected
        let altered_math = faithful_after.replace("$O(n \\log n)$", "$O(n^2)$");
        let rep_math = check_polish_invariants(before, &altered_math);
        assert!(!rep_math.passed);
        assert!(rep_math.violations.iter().any(|v| v.category == "math_formula"));

        // 5. Mutated numeric token 94.2% -> 95.8% -> rejected
        let mutated_num = faithful_after.replace("94.2%", "95.8%");
        let rep_num = check_polish_invariants(before, &mutated_num);
        assert!(!rep_num.passed);
        assert!(rep_num.violations.iter().any(|v| v.category == "numeric_token" && v.token == "94.2%"));

        // 6. Dropped [claim:C1] and hallucinated bib key -> rejected
        let bad_claim_bib = faithful_after
            .replace("[claim:C1]", "")
            .replace("@shah2024fast", "@hallucinated2025");
        let rep_cb = check_polish_invariants(before, &bad_claim_bib);
        assert!(!rep_cb.passed);
        assert!(rep_cb.violations.iter().any(|v| v.category == "claim_marker"));
        assert!(rep_cb.violations.iter().any(|v| v.category == "bib_citation" && v.kind == "added"));
    }

    #[tokio::test]
    async fn polish_manuscript_section_guarded_retries_once_and_hard_rejects_broken_invariants() {
        let llm_server = MockServer::start().await;
        let (state, _dir) = build_agent_test_state(&llm_server.uri());

        let original_draft = "[claim:C1] It is worth noting that we delve into sparse routing achieving {{fact:N001}} (94.2%) accuracy [[cite:ck_1|p.4]] with $O(n \\log n)$ complexity \\cite{vaswani2017}.";

        let (project_id, section_id) = {
            let conn = state.db.lock().unwrap();
            let p = research_project_upsert(
                &conn,
                ResearchProjectInput {
                    title: "Polish Guard Study".to_string(),
                    ..Default::default()
                },
            )
            .unwrap();
            let sec = upsert_manuscript_section(
                &conn,
                ManuscriptSectionUpsertInput {
                    project_id: p.id.clone(),
                    slug: "results".to_string(),
                    title: "Results".to_string(),
                    draft_md: Some(original_draft.to_string()),
                    status: Some(ManuscriptSectionStatus::Draft),
                    ..Default::default()
                },
            )
            .unwrap();
            (p.id, sec.id)
        };

        // Scenario 1: Attempt 1 drops {{fact:N001}}, Attempt 2 STILL mutates $O(n \log n)$ -> HARD REJECT!
        let captured_reject = Arc::new(Mutex::new(Vec::new()));
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(SeqResponder {
                idx: Arc::new(AtomicUsize::new(0)),
                captured_prompts: Arc::clone(&captured_reject),
                bodies: vec![
                    json!({
                        "choices": [{
                            "message": {
                                "role": "assistant",
                                "content": "[claim:C1] Sparse routing achieves 94.2% accuracy [[cite:ck_1|p.4]] with $O(n \\log n)$ complexity \\cite{vaswani2017}."
                            }
                        }],
                        "usage": { "prompt_tokens": 120, "completion_tokens": 40 }
                    }),
                    json!({
                        "choices": [{
                            "message": {
                                "role": "assistant",
                                "content": "[claim:C1] Sparse routing achieves {{fact:N001}} (94.2%) accuracy [[cite:ck_1|p.4]] with $O(n^2)$ complexity \\cite{vaswani2017}."
                            }
                        }],
                        "usage": { "prompt_tokens": 200, "completion_tokens": 42 }
                    }),
                ],
            })
            .expect(2)
            .mount(&llm_server)
            .await;

        let rejected = polish_manuscript_section_guarded(
            &state,
            PolishManuscriptSectionInput {
                project_id: project_id.clone(),
                section_id: section_id.clone(),
                target_venue: Some("neurips".to_string()),
                ..Default::default()
            },
        )
        .await
        .unwrap();

        assert!(!rejected.applied, "Broken math invariant MUST be hard-rejected");
        assert_eq!(rejected.retries_used, 1);
        assert!(rejected.violations.iter().any(|v| v.category == "math_formula"));
        assert!(rejected.candidate_text.contains("$O(n^2)$"));
        // Verify repair retry prompt specifically called out the dropped {{fact:N001}}!
        assert!(captured_reject.lock().unwrap()[1].contains("{{fact:N001}}"));

        // Verify SQLite draft_md & version were NEVER overwritten!
        {
            let conn = state.db.lock().unwrap();
            let stored = list_manuscript_sections(&conn, &project_id).unwrap();
            assert_eq!(stored[0].draft_md, original_draft);
            assert_eq!(stored[0].version, 1);
        }

        // Scenario 2: Attempt 1 drops [[cite:ck_1|p.4]], Attempt 2 repairs faithfully -> APPLIES CLEANLY!
        llm_server.reset().await;
        let faithful_polish = "[claim:C1] Sparse routing reaches {{fact:N001}} (94.2%) accuracy [[cite:ck_1|p.4]] at $O(n \\log n)$ complexity \\citep{vaswani2017}.";
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(SeqResponder {
                idx: Arc::new(AtomicUsize::new(0)),
                captured_prompts: Arc::new(Mutex::new(Vec::new())),
                bodies: vec![
                    json!({
                        "choices": [{
                            "message": {
                                "role": "assistant",
                                "content": "[claim:C1] Sparse routing reaches {{fact:N001}} (94.2%) accuracy at $O(n \\log n)$ complexity \\citep{vaswani2017}."
                            }
                        }],
                        "usage": { "prompt_tokens": 120, "completion_tokens": 35 }
                    }),
                    json!({
                        "choices": [{
                            "message": {
                                "role": "assistant",
                                "content": faithful_polish
                            }
                        }],
                        "usage": { "prompt_tokens": 190, "completion_tokens": 38 }
                    }),
                ],
            })
            .expect(2)
            .mount(&llm_server)
            .await;

        let applied = polish_manuscript_section_guarded(
            &state,
            PolishManuscriptSectionInput {
                project_id: project_id.clone(),
                section_id: section_id.clone(),
                ..Default::default()
            },
        )
        .await
        .unwrap();

        assert!(applied.applied);
        assert_eq!(applied.retries_used, 1);
        assert!(applied.violations.is_empty());
        assert!(applied.invariants.passed);
        assert_eq!(applied.section.version, 2);
        assert_eq!(applied.section.draft_md, faithful_polish);
    }

    #[tokio::test]
    async fn design_advisor_supports_scoping_and_red_team_roles_and_honors_locked_charter() {
        let llm_server = MockServer::start().await;
        let (state, _dir) = build_agent_test_state(&llm_server.uri());

        // Configure distinct model names for Main vs Reasoner so we verify exact role routing!
        let project_id = {
            let conn = state.db.lock().unwrap();
            let mut app_settings = settings::get_settings(&conn).unwrap();
            let prov_id = app_settings
                .roles
                .get(&ModelRole::Main)
                .unwrap()
                .provider_id
                .clone();
            set_model_caps(
                &conn,
                &prov_id,
                "main-scoping-model",
                &ModelCaps {
                    vision: false,
                    json: true,
                    tools: true,
                    reasoning: false,
                    context_window: Some(64_000),
                },
            )
            .unwrap();
            set_model_caps(
                &conn,
                &prov_id,
                "reasoner-redteam-model",
                &ModelCaps {
                    vision: false,
                    json: true,
                    tools: true,
                    reasoning: true,
                    context_window: Some(64_000),
                },
            )
            .unwrap();
            app_settings.roles.insert(
                ModelRole::Main,
                ModelRef {
                    provider_id: prov_id.clone(),
                    model: "main-scoping-model".to_string(),
                },
            );
            app_settings.roles.insert(
                ModelRole::Reasoner,
                ModelRef {
                    provider_id: prov_id,
                    model: "reasoner-redteam-model".to_string(),
                },
            );
            set_settings(&conn, &app_settings).unwrap();

            let p = research_project_upsert(
                &conn,
                ResearchProjectInput {
                    title: "Speculative Verification Protocol".to_string(),
                    ..Default::default()
                },
            )
            .unwrap();
            upsert_charter(
                &conn,
                ResearchCharterUpsertInput {
                    project_id: p.id.clone(),
                    rq: Some("Initial broad RQ on faster decoding".to_string()),
                    target_venue: Some("neurips".to_string()),
                    status: Some(CharterStatus::Draft),
                    ..Default::default()
                },
            )
            .unwrap();
            let paper = crate::research::library::research_paper_create(
                &conn,
                PaperCreateInput {
                    project_id: Some(p.id.clone()),
                    title: "Medusa: Multi-Head Speculative Decoding".to_string(),
                    year: Some(2024),
                    venue: Some("ICML".to_string()),
                    ..Default::default()
                },
            )
            .unwrap();
            upsert_paper_evidence(
                &conn,
                PaperEvidenceUpsertInput {
                    project_id: p.id.clone(),
                    paper_id: paper.id.clone(),
                    baselines: Some("EAGLE-2, Vanilla Speculative Decoding".to_string()),
                    limitations: Some("Degrades under high sampling temperature T>0.8".to_string()),
                    verified_by_human: Some(true),
                    ..Default::default()
                },
            )
            .unwrap();
            crate::research::library::research_note_upsert(
                &conn,
                crate::research::types::PaperNoteUpsertInput {
                    id: None,
                    paper_id: paper.id,
                    page_number: Some(8),
                    quote_text: None,
                    content_md: "Must match tree-attention compute budget fairly.".to_string(),
                    note_kind: Some(crate::research::types::PaperNoteKind::Critique),
                },
            )
            .unwrap();
            p.id
        };

        // 1. Run `scoping` mode (ModelRole::Main) on DRAFT charter -> applies charter patch!
        let captured_scoping = Arc::new(Mutex::new(Vec::new()));
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(SeqResponder {
                idx: Arc::new(AtomicUsize::new(0)),
                captured_prompts: Arc::clone(&captured_scoping),
                bodies: vec![
                    json!({
                        "choices": [{
                            "message": {
                                "role": "assistant",
                                "content": null,
                                "tool_calls": [{
                                    "id": "adv_1",
                                    "type": "function",
                                    "function": {
                                        "name": "propose_charter_patch",
                                        "arguments": "{\"rq\":\"Can adaptive tree verification improve lossless decoding throughput by >=1.4x at T=0.8?\",\"scopeOut\":\"Lossy quantization\",\"rationale\":\"Sharpen falsifiable threshold\"}"
                                    }
                                }]
                            },
                            "finish_reason": "tool_calls"
                        }],
                        "usage": { "prompt_tokens": 200, "completion_tokens": 60 }
                    }),
                    json!({
                        "choices": [{
                            "message": {
                                "role": "assistant",
                                "content": "Scoping complete: sharpened RQ with falsifiable 1.4x threshold at T=0.8."
                            },
                            "finish_reason": "stop"
                        }],
                        "usage": { "prompt_tokens": 260, "completion_tokens": 25 }
                    }),
                ],
            })
            .expect(2)
            .mount(&llm_server)
            .await;

        let tools = ToolRegistry::with_research_tools();
        let scoping_res = run_design_advisor_with_tools(
            &state,
            RunDesignAdvisorInput {
                project_id: project_id.clone(),
                mode: DesignAdvisorMode::Scoping,
                question: Some("Help narrow our RQ to be falsifiable".to_string()),
                ..Default::default()
            },
            &tools,
            noop_emitter(),
        )
        .await
        .unwrap();

        assert_eq!(scoping_res.mode, DesignAdvisorMode::Scoping);
        assert_eq!(scoping_res.role_used, ModelRole::Main);
        assert!(!scoping_res.charter_locked);
        assert!(scoping_res.patch_applied);
        assert!(scoping_res.proposed_patch.is_some());
        assert_eq!(
            scoping_res.charter.as_ref().unwrap().rq.as_deref(),
            Some("Can adaptive tree verification improve lossless decoding throughput by >=1.4x at T=0.8?")
        );
        let scoping_wire = captured_scoping.lock().unwrap()[0].clone();
        assert!(scoping_wire.contains("main-scoping-model"));
        assert!(scoping_wire.contains("EAGLE-2, Vanilla Speculative Decoding"));
        assert!(scoping_wire.contains("Must match tree-attention compute budget fairly."));

        // Lock charter before running Red-Team critic!
        {
            let conn = state.db.lock().unwrap();
            upsert_charter(
                &conn,
                ResearchCharterUpsertInput {
                    project_id: project_id.clone(),
                    status: Some(CharterStatus::Locked),
                    ..Default::default()
                },
            )
            .unwrap();
        }

        // 2. Run `red_team` mode (ModelRole::Reasoner) on LOCKED charter -> physically refuses DB mutation!
        llm_server.reset().await;
        let captured_redteam = Arc::new(Mutex::new(Vec::new()));
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(SeqResponder {
                idx: Arc::new(AtomicUsize::new(0)),
                captured_prompts: Arc::clone(&captured_redteam),
                bodies: vec![
                    json!({
                        "choices": [{
                            "message": {
                                "role": "assistant",
                                "content": null,
                                "tool_calls": [{
                                    "id": "rt_1",
                                    "type": "function",
                                    "function": {
                                        "name": "propose_charter_patch",
                                        "arguments": "{\"rq\":\"MUTATED_LOCKED_RQ\",\"protocol\":{\"requiredBaselines\":[\"EAGLE-2\",\"Medusa\"]},\"rationale\":\"Add EAGLE-2 baseline to avoid Reviewer #2 rejection\"}"
                                    }
                                }]
                            },
                            "finish_reason": "tool_calls"
                        }],
                        "usage": { "prompt_tokens": 250, "completion_tokens": 70 }
                    }),
                    json!({
                        "choices": [{
                            "message": {
                                "role": "assistant",
                                "content": "Red-Team Critique: Charter is locked; recommending EAGLE-2 baseline & 3-seed CI."
                            },
                            "finish_reason": "stop"
                        }],
                        "usage": { "prompt_tokens": 330, "completion_tokens": 30 }
                    }),
                ],
            })
            .expect(2)
            .mount(&llm_server)
            .await;

        let redteam_res = run_design_advisor_with_tools(
            &state,
            RunDesignAdvisorInput {
                project_id: project_id.clone(),
                mode: DesignAdvisorMode::RedTeam,
                question: Some("Attack our baselines and evaluation protocol".to_string()),
                ..Default::default()
            },
            &tools,
            noop_emitter(),
        )
        .await
        .unwrap();

        assert_eq!(redteam_res.mode, DesignAdvisorMode::RedTeam);
        assert_eq!(redteam_res.role_used, ModelRole::Reasoner);
        assert!(redteam_res.charter_locked);
        assert!(!redteam_res.patch_applied, "Locked charter must NEVER be mutated");
        assert!(redteam_res.proposed_patch.is_some());
        // Verify charter RQ in DB remained the locked scoping RQ, NOT MUTATED_LOCKED_RQ!
        assert_eq!(
            redteam_res.charter.as_ref().unwrap().rq.as_deref(),
            Some("Can adaptive tree verification improve lossless decoding throughput by >=1.4x at T=0.8?")
        );
        let rt_wire = captured_redteam.lock().unwrap()[0].clone();
        assert!(rt_wire.contains("reasoner-redteam-model"));
        assert!(rt_wire.contains("Degrades under high sampling temperature T>0.8"));
    }

    #[test]
    fn r2_07_extract_manuscript_claims_matches_tool_on_multi_claim_lines_and_keeps_sections_distinct() {
        let multi_line = "Preliminary framing: [claim:C1] Flash routing cuts latency by 2.1x {{fact:N001}}. [claim:C2] Accuracy remains within 0.2% [[cite:ck_1|p.3]].";
        let shared_claim = "[claim:C1] Identical empirical claim across two sections {{fact:N001}}.";

        let tool_pairs = extract_explicit_claims_from_markdown(multi_line);
        assert_eq!(tool_pairs.len(), 2);

        let sec_a = ManuscriptSection {
            id: "sec_a".to_string(),
            project_id: "proj_1".to_string(),
            parent_id: None,
            ord: 0,
            slug: "intro".to_string(),
            title: "Intro".to_string(),
            outline: json!([]),
            draft_md: format!("{multi_line}\n{shared_claim}"),
            glossary: BTreeMap::new(),
            version: 1,
            status: ManuscriptSectionStatus::Draft,
            updated_at: 0,
        };
        let sec_b = ManuscriptSection {
            id: "sec_b".to_string(),
            project_id: "proj_1".to_string(),
            parent_id: None,
            ord: 1,
            slug: "results".to_string(),
            title: "Results".to_string(),
            outline: json!([]),
            draft_md: shared_claim.to_string(),
            glossary: BTreeMap::new(),
            version: 1,
            status: ManuscriptSectionStatus::Draft,
            updated_at: 0,
        };

        let extracted = extract_manuscript_claims(&[sec_a, sec_b]);
        assert_eq!(extracted.len(), 4);

        // Multi-claim line matches extract_explicit_claims_from_markdown 1:1
        assert_eq!(extracted[0].claim_code, tool_pairs[0].0);
        assert_eq!(extracted[0].claim_text, tool_pairs[0].1);
        assert_eq!(extracted[0].claim_hash, tool_pairs[0].2);
        assert_eq!(extracted[1].claim_code, tool_pairs[1].0);
        assert_eq!(extracted[1].claim_text, tool_pairs[1].1);
        assert_eq!(extracted[1].claim_hash, tool_pairs[1].2);

        // Identical claim across sec_a and sec_b is NOT deduplicated away
        assert_eq!(extracted[2].section_id, "sec_a");
        assert_eq!(extracted[3].section_id, "sec_b");
        assert_eq!(extracted[2].claim_hash, extracted[3].claim_hash);
    }

    #[tokio::test]
    async fn r2_07_auditor_cross_section_isolation_and_unannotated_prose_fallback() {
        let llm_server = MockServer::start().await;
        let call_count = Arc::new(AtomicUsize::new(0));
        let captured = Arc::new(Mutex::new(Vec::new()));
        let (state, _dir) = build_agent_test_state(&llm_server.uri());

        let shared_line = "[claim:C1] Our sparse router cuts latency by 40% without accuracy loss.";
        let (project_id, sec_a_id, sec_b_id, empty_proj_id, unannotated_proj_id) = {
            let conn = state.db.lock().unwrap();
            // Project 1: two sections with identical claim text; only sec_a is already Supported
            let p1 = research_project_upsert(
                &conn,
                ResearchProjectInput {
                    title: "Cross-Section Audit".to_string(),
                    ..Default::default()
                },
            )
            .unwrap();
            let sa = upsert_manuscript_section(
                &conn,
                ManuscriptSectionUpsertInput {
                    project_id: p1.id.clone(),
                    ord: Some(0),
                    slug: "intro".to_string(),
                    title: "Intro".to_string(),
                    draft_md: Some(shared_line.to_string()),
                    ..Default::default()
                },
            )
            .unwrap();
            let sb = upsert_manuscript_section(
                &conn,
                ManuscriptSectionUpsertInput {
                    project_id: p1.id.clone(),
                    ord: Some(1),
                    slug: "discussion".to_string(),
                    title: "Discussion".to_string(),
                    draft_md: Some(shared_line.to_string()),
                    ..Default::default()
                },
            )
            .unwrap();
            let clean_shared = "Our sparse router cuts latency by 40% without accuracy loss.";
            upsert_claim_audit(
                &conn,
                ClaimAuditUpsertInput {
                    id: None,
                    project_id: p1.id.clone(),
                    section_id: Some(sa.id.clone()),
                    claim_code: "C1".to_string(),
                    claim_text: clean_shared.to_string(),
                    claim_hash: Some(sha256_hex(clean_shared.as_bytes())),
                    evidence_links: Some(json!([])),
                    audit_status: Some(ClaimAuditStatus::Supported),
                    auditor_note: Some("Audited in intro".to_string()),
                    review_items: None,
                },
            )
            .unwrap();

            // Project 2: all sections empty -> should short-circuit with llm_called=false
            let p2 = research_project_upsert(
                &conn,
                ResearchProjectInput {
                    title: "Empty Draft".to_string(),
                    ..Default::default()
                },
            )
            .unwrap();
            upsert_manuscript_section(
                &conn,
                ManuscriptSectionUpsertInput {
                    project_id: p2.id.clone(),
                    ord: Some(0),
                    slug: "intro".to_string(),
                    title: "Intro".to_string(),
                    draft_md: Some("   \n  ".to_string()),
                    ..Default::default()
                },
            )
            .unwrap();

            // Project 3: unannotated empirical prose (0 [claim:C#] tags, non-empty draft) -> must invoke LLM fallback!
            let p3 = research_project_upsert(
                &conn,
                ResearchProjectInput {
                    title: "Unannotated Prose".to_string(),
                    ..Default::default()
                },
            )
            .unwrap();
            upsert_manuscript_section(
                &conn,
                ManuscriptSectionUpsertInput {
                    project_id: p3.id.clone(),
                    ord: Some(0),
                    slug: "results".to_string(),
                    title: "Results".to_string(),
                    draft_md: Some("Our kernel outperforms all prior baselines on every dataset without citations.".to_string()),
                    ..Default::default()
                },
            )
            .unwrap();

            (p1.id, sa.id, sb.id, p2.id, p3.id)
        };

        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(SeqResponder {
                idx: Arc::clone(&call_count),
                captured_prompts: Arc::clone(&captured),
                bodies: vec![
                    json!({
                        "choices": [{
                            "message": {
                                "role": "assistant",
                                "content": "Audited delta claim in discussion section."
                            },
                            "finish_reason": "stop"
                        }],
                        "usage": { "prompt_tokens": 50, "completion_tokens": 15 }
                    }),
                ],
            })
            .mount(&llm_server)
            .await;

        let tools = ToolRegistry::with_research_tools();

        // 1. Empty sections short-circuit without calling LLM
        let empty_res = run_claim_citation_auditor_with_tools(
            &state,
            RunClaimAuditorInput {
                project_id: empty_proj_id,
                force_recheck: false,
                ..Default::default()
            },
            &tools,
            noop_emitter(),
        )
        .await
        .unwrap();
        assert!(!empty_res.llm_called);
        assert_eq!(call_count.load(Ordering::SeqCst), 0);

        // 2. Identical claim in sec_b is NOT skipped by sec_a's audit!
        let cross_res = run_claim_citation_auditor_with_tools(
            &state,
            RunClaimAuditorInput {
                project_id,
                force_recheck: false,
                ..Default::default()
            },
            &tools,
            noop_emitter(),
        )
        .await
        .unwrap();
        assert!(cross_res.llm_called);
        assert_eq!(cross_res.extracted_claims_count, 2);
        assert_eq!(cross_res.skipped_claims_count, 1);
        assert_eq!(cross_res.delta_claims_count, 1);
        let first_prompt = captured.lock().unwrap().first().unwrap().clone();
        assert!(first_prompt.contains(&sec_b_id));
        assert!(!first_prompt.contains(&format!("sectionId={sec_a_id}")));

        // 3. Unannotated non-empty prose reaches LLM fallback even when force_recheck=false
        let calls_before_unannotated = call_count.load(Ordering::SeqCst);
        let unannotated_res = run_claim_citation_auditor_with_tools(
            &state,
            RunClaimAuditorInput {
                project_id: unannotated_proj_id,
                force_recheck: false,
                ..Default::default()
            },
            &tools,
            noop_emitter(),
        )
        .await
        .unwrap();
        assert!(unannotated_res.llm_called);
        assert_eq!(unannotated_res.extracted_claims_count, 0);
        assert_eq!(call_count.load(Ordering::SeqCst), calls_before_unannotated + 1);
    }

    #[tokio::test]
    async fn r2_10_locked_section_blocks_drafter_and_polish_before_llm() {
        let llm_server = MockServer::start().await;
        let call_count = Arc::new(AtomicUsize::new(0));
        let captured = Arc::new(Mutex::new(Vec::new()));
        let (state, _dir) = build_agent_test_state(&llm_server.uri());

        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(SeqResponder {
                idx: Arc::clone(&call_count),
                captured_prompts: Arc::clone(&captured),
                bodies: vec![json!({
                    "choices": [{
                        "message": { "role": "assistant", "content": "should never run" },
                        "finish_reason": "stop"
                    }]
                })],
            })
            .mount(&llm_server)
            .await;

        let (project_id, locked_sec_id) = {
            let conn = state.db.lock().unwrap();
            let p = research_project_upsert(
                &conn,
                ResearchProjectInput {
                    title: "Locked Section Guard".to_string(),
                    ..Default::default()
                },
            )
            .unwrap();
            let sec = upsert_manuscript_section(
                &conn,
                ManuscriptSectionUpsertInput {
                    project_id: p.id.clone(),
                    ord: Some(0),
                    slug: "method".to_string(),
                    title: "Method".to_string(),
                    draft_md: Some("[claim:C1] Locked baseline prose.".to_string()),
                    status: Some(ManuscriptSectionStatus::Locked),
                    ..Default::default()
                },
            )
            .unwrap();
            (p.id, sec.id)
        };

        let tools = ToolRegistry::with_research_tools();
        let draft_err = run_manuscript_drafter_with_tools(
            &state,
            RunManuscriptDrafterInput {
                project_id: project_id.clone(),
                section_id: locked_sec_id.clone(),
                ..Default::default()
            },
            &tools,
            noop_emitter(),
        )
        .await
        .unwrap_err();
        assert_eq!(draft_err.code, "invalid_input");
        assert!(draft_err.message.contains("locked"));

        let polish_err = polish_manuscript_section_guarded(
            &state,
            PolishManuscriptSectionInput {
                project_id,
                section_id: locked_sec_id,
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
        assert_eq!(polish_err.code, "invalid_input");
        assert!(polish_err.message.contains("locked"));

        // Neither call reached the LLM
        assert_eq!(call_count.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn prisma_external_id_classifier_strictly_separates_doi_arxiv_openalex_s2_and_pubmed() {
        assert_eq!(
            classify_screening_external_id(Some("https://doi.org/10.1145/3442188.3445922")),
            ClassifiedExternalId {
                doi: Some("10.1145/3442188.3445922".to_string()),
                ..Default::default()
            }
        );
        assert_eq!(
            classify_screening_external_id(Some("10.48550/arXiv.2305.10601")),
            ClassifiedExternalId {
                doi: Some("10.48550/arxiv.2305.10601".to_string()),
                ..Default::default()
            }
        );
        assert_eq!(
            classify_screening_external_id(Some("arXiv:2305.10601v2")),
            ClassifiedExternalId {
                arxiv_id: Some("2305.10601".to_string()),
                ..Default::default()
            }
        );
        assert_eq!(
            classify_screening_external_id(Some("hep-th/9901001v1")),
            ClassifiedExternalId {
                arxiv_id: Some("hep-th/9901001".to_string()),
                ..Default::default()
            }
        );
        assert_eq!(
            classify_screening_external_id(Some("W2626778328")),
            ClassifiedExternalId {
                openalex_id: Some("W2626778328".to_string()),
                ..Default::default()
            }
        );
        assert_eq!(
            classify_screening_external_id(Some("https://openalex.org/W2626778328")),
            ClassifiedExternalId {
                openalex_id: Some("https://openalex.org/W2626778328".to_string()),
                ..Default::default()
            }
        );
        assert_eq!(
            classify_screening_external_id(Some("204e3073870fae3d05bcbc2f6a8e263d9b72e776")),
            ClassifiedExternalId {
                s2_id: Some("204e3073870fae3d05bcbc2f6a8e263d9b72e776".to_string()),
                ..Default::default()
            }
        );
        assert_eq!(
            classify_screening_external_id(Some("PMID:38123456")),
            ClassifiedExternalId::default()
        );
    }

    #[tokio::test]
    async fn polish_writeback_downgrades_audited_section_invalidates_claims_and_detects_toctou() {
        let llm_server = MockServer::start().await;
        let (state, _dir) = build_agent_test_state(&llm_server.uri());
        let draft = "[claim:C1] It is worth noting our kernel reaches {{fact:N001}} (94.2%) accuracy [[cite:ck_1|p.2]].";
        let polished = "[claim:C1] Our kernel reaches {{fact:N001}} (94.2%) accuracy [[cite:ck_1|p.2]].";

        let (project_id, audited_sec_id, race_sec_id) = {
            let conn = state.db.lock().unwrap();
            let p = research_project_upsert(
                &conn,
                ResearchProjectInput {
                    title: "Polish TOCTOU & Audit Reset".to_string(),
                    ..Default::default()
                },
            )
            .unwrap();
            let s_aud = upsert_manuscript_section(
                &conn,
                ManuscriptSectionUpsertInput {
                    project_id: p.id.clone(),
                    ord: Some(0),
                    slug: "results".to_string(),
                    title: "Results".to_string(),
                    draft_md: Some(draft.to_string()),
                    status: Some(ManuscriptSectionStatus::Audited),
                    ..Default::default()
                },
            )
            .unwrap();
            upsert_claim_audit(
                &conn,
                ClaimAuditUpsertInput {
                    project_id: p.id.clone(),
                    section_id: Some(s_aud.id.clone()),
                    claim_code: "C1".to_string(),
                    claim_text: "It is worth noting our kernel reaches 94.2% accuracy.".to_string(),
                    audit_status: Some(ClaimAuditStatus::Supported),
                    ..Default::default()
                },
            )
            .unwrap();
            let s_race = upsert_manuscript_section(
                &conn,
                ManuscriptSectionUpsertInput {
                    project_id: p.id.clone(),
                    ord: Some(1),
                    slug: "method".to_string(),
                    title: "Method".to_string(),
                    draft_md: Some(draft.to_string()),
                    status: Some(ManuscriptSectionStatus::Draft),
                    ..Default::default()
                },
            )
            .unwrap();
            (p.id, s_aud.id, s_race.id)
        };

        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "choices": [{
                    "message": { "role": "assistant", "content": polished },
                    "finish_reason": "stop"
                }],
                "usage": { "prompt_tokens": 80, "completion_tokens": 30 }
            })))
            .mount(&llm_server)
            .await;

        // 1. Audited section downgrades to Draft and resets section claim_audit to Unverified
        let res = polish_manuscript_section_guarded(
            &state,
            PolishManuscriptSectionInput {
                project_id: project_id.clone(),
                section_id: audited_sec_id.clone(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert!(res.applied);
        assert_eq!(res.section.status, ManuscriptSectionStatus::Draft);
        {
            let conn = state.db.lock().unwrap();
            let audits = list_claim_audits(&conn, &project_id, Some(&audited_sec_id)).unwrap();
            assert_eq!(audits.len(), 1);
            assert_eq!(audits[0].audit_status, ClaimAuditStatus::Unverified);
        }

        // 2. Simulate concurrent version bump during LLM call via custom responder
        llm_server.reset().await;
        struct ConcurrentBumpResponder {
            state: Arc<AppState>,
            sec_id: String,
            body: serde_json::Value,
        }
        impl wiremock::Respond for ConcurrentBumpResponder {
            fn respond(&self, _req: &wiremock::Request) -> ResponseTemplate {
                let conn = self.state.db.lock().unwrap();
                conn.execute(
                    "UPDATE manuscript_section SET draft_md = 'Concurrent human edit', version = version + 1 WHERE id = ?1",
                    [&self.sec_id],
                )
                .unwrap();
                ResponseTemplate::new(200).set_body_json(self.body.clone())
            }
        }
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(ConcurrentBumpResponder {
                state: Arc::clone(&state),
                sec_id: race_sec_id.clone(),
                body: json!({
                    "choices": [{
                        "message": { "role": "assistant", "content": polished },
                        "finish_reason": "stop"
                    }]
                }),
            })
            .mount(&llm_server)
            .await;

        let conflict_err = polish_manuscript_section_guarded(
            &state,
            PolishManuscriptSectionInput {
                project_id: project_id.clone(),
                section_id: race_sec_id.clone(),
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
        assert!(
            conflict_err
                .message
                .contains("manuscript_section_version_conflict")
        );
        {
            let conn = state.db.lock().unwrap();
            let sections = list_manuscript_sections(&conn, &project_id).unwrap();
            let raced = sections.iter().find(|s| s.id == race_sec_id).unwrap();
            assert_eq!(raced.draft_md, "Concurrent human edit");
        }
    }

    #[tokio::test]
    async fn run_literature_scout_with_tools_and_stream_forwards_task_scoped_live_events() {
        let llm_server = MockServer::start().await;
        let sse = concat!(
            "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"Reviewing charter scope.\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"Initial scout summary.\"}}],\"finish_reason\":\"stop\"}\n\n",
            "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":24,\"completion_tokens\":8}}\n\n",
            "data: [DONE]\n\n"
        );
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(sse),
            )
            .mount(&llm_server)
            .await;

        let (state, _dir) = build_agent_test_state(&llm_server.uri());
        let project_id = {
            let conn = state.db.lock().unwrap();
            research_project_upsert(
                &conn,
                ResearchProjectInput {
                    title: "Streaming Scout Project".to_string(),
                    ..Default::default()
                },
            )
            .unwrap()
            .id
        };

        let captured: Arc<Mutex<Vec<AgentStreamPayload>>> = Arc::new(Mutex::new(Vec::new()));
        let captured_clone = Arc::clone(&captured);
        let res = run_literature_scout_with_tools_and_stream(
            &state,
            RunLiteratureScoutInput {
                project_id,
                task_goal: Some("Stream test".to_string()),
                max_turns: Some(2),
                max_tool_calls: Some(2),
                ..Default::default()
            },
            &ToolRegistry::with_research_tools(),
            noop_emitter(),
            Some(Arc::new(move |payload| {
                captured_clone.lock().unwrap().push(payload);
            })),
        )
        .await
        .unwrap();

        assert_eq!(res.outcome.final_text, "Initial scout summary.");
        let payloads = captured.lock().unwrap().clone();
        assert!(!payloads.is_empty());
        assert!(payloads.iter().all(|p| {
            p.task_id.as_deref() == Some(res.task.id.as_str())
                && p.step_id.is_some()
                && p.agent_id == "literature-scout"
        }));
        assert!(payloads.iter().any(|p| matches!(
            &p.event,
            AgentLoopLiveEvent::ReasoningDelta { delta, .. } if delta == "Reviewing charter scope."
        )));
        assert!(payloads.iter().any(|p| matches!(
            &p.event,
            AgentLoopLiveEvent::TextDelta { delta, .. } if delta == "Initial scout summary."
        )));
    }
}
