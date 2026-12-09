use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use crate::agents::{AgentBudgets, AgentRegistry, is_prose_write_tool};
use crate::error::{AppError, AppResult};
use crate::research::library::{
    create_or_dedup_paper, normalize_arxiv_id, normalize_doi, research_paper_list,
    research_project_add_paper, research_project_get,
};
use crate::research::linter::{ManuscriptLintReport, run_manuscript_linters};
use crate::research::types::{PaperCreateInput, PaperListFilter, ProjectPaperRole};
use crate::research::workbench::{
    ClaimAudit, ManuscriptSection, PaperEvidence, PaperEvidenceUpsertInput, ResearchCharter,
    ResearchScreening, ResultFact, ScreeningDecisionItem, ScreeningStage, batch_decide_screening,
    get_charter, list_claim_audits, list_manuscript_sections, list_paper_evidence,
    list_result_facts, list_screening, sha256_hex, upsert_paper_evidence,
};
use crate::settings::{self, ModelRole};
use crate::skills::template::resolve_out_lang;
use crate::state::AppState;
use crate::tasks::agent_loop::{AgentLoopOutcome, AgentLoopRequest, run_agent_loop};
use crate::tasks::repo::{
    NewTaskStep, checkpoint_step_awaiting_approval, checkpoint_step_completed,
    checkpoint_step_failed, checkpoint_step_running, checkpoint_step_skipped,
    create_task_with_steps, finalize_task_completed, finalize_task_failed, get_task_view,
    mark_task_cancelled,
};
use crate::tasks::runner::{
    register_resume_token, task_approve_checkpoint, unregister_task_token,
};
use crate::tasks::types::{TaskEmitter, TaskEvent, TaskStatus, TaskView};
use crate::tools::ToolRegistry;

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

pub async fn run_literature_scout(
    state: &Arc<AppState>,
    req: RunLiteratureScoutInput,
    emit: TaskEmitter,
) -> AppResult<LiteratureScoutRunResult> {
    let tools = ToolRegistry::with_research_tools();
    run_literature_scout_with_tools(state, req, &tools, emit).await
}

pub async fn run_literature_scout_with_tools(
    state: &Arc<AppState>,
    req: RunLiteratureScoutInput,
    tool_registry: &ToolRegistry,
    emit: TaskEmitter,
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

    let loop_res = run_agent_loop(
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
        },
        tool_registry,
        &cancel,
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
                let doi = rec
                    .external_id
                    .as_deref()
                    .and_then(|e| normalize_doi(Some(e)));
                let arxiv_id = rec
                    .external_id
                    .as_deref()
                    .and_then(|e| normalize_arxiv_id(Some(e)));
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
                        doi,
                        arxiv_id,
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

fn extract_explicit_claim_marker(line: &str) -> Option<(String, String)> {
    let start = line.find("[claim:")?;
    let after = &line[start + "[claim:".len()..];
    let end_rel = after.find(']')?;
    let code = after[..end_rel].trim();
    if code.is_empty() {
        return None;
    }
    let before_marker = line[..start].trim();
    let after_marker = after[end_rel + 1..].trim();
    let combined = match (before_marker.is_empty(), after_marker.is_empty()) {
        (true, false) => after_marker.to_string(),
        (false, true) => before_marker.to_string(),
        (false, false) => format!("{before_marker} {after_marker}"),
        (true, true) => line.trim().to_string(),
    };
    Some((code.to_string(), combined))
}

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
    let mut seen_hashes = HashSet::new();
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

            if let Some((code, claim_text)) = extract_explicit_claim_marker(trimmed) {
                let clean = claim_text.trim().to_string();
                if !clean.is_empty() {
                    let hash = sha256_hex(clean.as_bytes());
                    if seen_hashes.insert(hash.clone()) {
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
                    if seen_hashes.insert(hash.clone()) {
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
    let tools = ToolRegistry::with_research_tools();
    run_claim_citation_auditor_with_tools(state, req, &tools, emit).await
}

pub async fn run_claim_citation_auditor_with_tools(
    state: &Arc<AppState>,
    req: RunClaimAuditorInput,
    tool_registry: &ToolRegistry,
    emit: TaskEmitter,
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

        let existing_audits = list_claim_audits(&conn, &project_id, None)?;
        let existing_hashes: HashSet<String> = existing_audits
            .iter()
            .map(|a| a.claim_hash.clone())
            .collect();

        let all_claims = extract_manuscript_claims(&sections);
        let mut delta_claims = Vec::new();
        let mut skipped = 0usize;
        for claim in &all_claims {
            if !req.force_recheck && existing_hashes.contains(&claim.claim_hash) {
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

    // Delta-only short-circuit: if every extracted claim already matches its SHA-256 audit
    // and force_recheck is false, skip the LLM loop completely (zero tokens spent)!
    if delta_claims.is_empty() && (!all_claims.is_empty() || !req.force_recheck) {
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

    let loop_res = run_agent_loop(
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
        },
        tool_registry,
        &cancel,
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
}
