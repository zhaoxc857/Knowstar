use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock};

use rusqlite::{Connection, OptionalExtension, params_from_iter, types::Value as SqlValue};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::agents::{AgentManifest, AgentRegistry};
use crate::db::now_millis;
use crate::error::{AppError, AppResult};
use crate::learning::mastery::compute_kp_mastery_for_ids;
use crate::learning::practice::question_get;
use crate::llm::{
    ChatProvider, ChatRole, ToolCall, ToolChatMessage, ToolChoice, ToolCompletionRequest,
    ToolResult, ToolStreamEvent, Usage,
};
use crate::providers;
use crate::rag::chunker::estimate_tokens;
use crate::epistemic::{
    EpistemicMode, LintSeverity, build_epistemic_contract_block, validate_epistemic_output,
};
use crate::settings::{self, ModelRole};
use crate::skills::executor::resolve_role_target;
use crate::state::AppState;
use crate::tasks::agent_loop::AgentLoopLiveEvent;
use crate::tasks::types::{AgentStreamEmitter, AgentStreamPayload};
use crate::tools::{ToolAccess, ToolContext, ToolOutput, ToolRegistry};
use crate::tutor::citations::{finalize_citations, normalize_tutor_citations, semantic};
use crate::tutor::repo::{
    InsertAgentMessageParams, StoredAgentSessionRow, agent_message_insert,
    agent_messages_list_visible, agent_session_create, agent_session_get_row,
    agent_session_list_recent, agent_session_update_state, normalize_opt, now_iso,
};
use crate::tutor::types::{CreateTutorSessionInput, TutorMessage, TutorSession};

const MAX_TOOL_ROUNDS_PER_TURN: usize = 6;
const SOCRATIC_MAX_HINT_LEVEL: u32 = 4;
const SOCRATIC_REVEAL_UNLOCK_MIN_HINTS: u32 = 3;

static AGENT_SESSION_TURN_LOCKS: LazyLock<
    std::sync::Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
> = LazyLock::new(|| std::sync::Mutex::new(HashMap::new()));

pub(super) fn acquire_session_turn_mutex(session_id: &str) -> Arc<tokio::sync::Mutex<()>> {
    let key = session_id.trim().to_string();
    let mut guard = AGENT_SESSION_TURN_LOCKS
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if guard.len() > 256 {
        guard.retain(|_, arc| Arc::strong_count(arc) > 1);
    }
    Arc::clone(
        guard
            .entry(key)
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(()))),
    )
}

fn truncate_for_token_budget(text: &str, max_tokens: usize) -> String {
    if max_tokens == 0 || estimate_tokens(text) <= max_tokens {
        return text.to_string();
    }
    let char_indices: Vec<(usize, char)> = text.char_indices().collect();
    let mut lo = 0usize;
    let mut hi = char_indices.len().min(max_tokens.saturating_mul(6).max(32));
    while lo < hi {
        let mid = lo + (hi - lo).div_ceil(2);
        let byte_end = if mid >= char_indices.len() {
            text.len()
        } else {
            char_indices[mid].0
        };
        if estimate_tokens(&text[..byte_end]) <= max_tokens {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    let cut_byte = if lo >= char_indices.len() {
        text.len()
    } else {
        char_indices[lo].0
    };
    format!(
        "{}… [truncated for context budget]",
        text[..cut_byte].trim_end()
    )
}

fn select_budgeted_prior_history(
    prior_visible: &[TutorMessage],
    history_token_budget: usize,
    per_msg_cap: usize,
) -> Vec<ToolChatMessage> {
    if history_token_budget == 0 || prior_visible.is_empty() {
        return Vec::new();
    }
    let eligible: Vec<&TutorMessage> = prior_visible
        .iter()
        .filter(|m| matches!(m.role.as_str(), "user" | "assistant"))
        .collect();
    if eligible.is_empty() {
        return Vec::new();
    }

    let mut kept_rev: Vec<ToolChatMessage> = Vec::new();
    let mut used_tokens = 0usize;
    for msg in eligible.iter().rev() {
        let clamped = truncate_for_token_budget(&msg.content, per_msg_cap);
        let tok = estimate_tokens(&clamped).max(1);
        if !kept_rev.is_empty() && used_tokens + tok > history_token_budget {
            break;
        }
        let final_content = if kept_rev.is_empty() && tok > history_token_budget {
            truncate_for_token_budget(&clamped, history_token_budget)
        } else {
            clamped
        };
        used_tokens = used_tokens.saturating_add(estimate_tokens(&final_content).max(1));
        if msg.role == "assistant" {
            kept_rev.push(ToolChatMessage::assistant(final_content));
        } else {
            kept_rev.push(ToolChatMessage::user(final_content));
        }
    }

    let dropped_older = kept_rev.len() < eligible.len();
    kept_rev.reverse();
    if dropped_older
        && kept_rev
            .first()
            .is_some_and(|m| m.role == ChatRole::Assistant)
    {
        kept_rev.remove(0);
    }
    kept_rev
}

fn replace_token_outside_fenced_code(text: &str, needle: &str, replacement: &str) -> String {
    if needle.is_empty() || !text.contains(needle) {
        return text.to_string();
    }
    let mut out_lines = Vec::new();
    let mut in_fence = false;
    let mut fence_ch = '`';
    let mut fence_len = 0usize;
    for line in text.split('\n') {
        let trimmed = line.trim_start();
        if let Some(fc) = trimmed.chars().next().filter(|&c| c == '`' || c == '~') {
            let fl = trimmed.chars().take_while(|&c| c == fc).count();
            if fl >= 3 {
                if !in_fence && (fc != '`' || !trimmed[fl..].contains('`')) {
                    in_fence = true;
                    fence_ch = fc;
                    fence_len = fl;
                    out_lines.push(line.to_string());
                    continue;
                } else if in_fence
                    && fc == fence_ch
                    && fl >= fence_len
                    && trimmed[fl..].trim().is_empty()
                {
                    in_fence = false;
                    out_lines.push(line.to_string());
                    continue;
                }
            }
        }
        if in_fence {
            out_lines.push(line.to_string());
        } else {
            out_lines.push(line.replace(needle, replacement));
        }
    }
    out_lines.join("\n")
}

fn apply_epistemic_guard_to_output(
    conn: &Connection,
    row: &StoredAgentSessionRow,
    session_state: &mut AgentSessionState,
    normalized_content: &str,
    observed_tool_outputs: &[String],
) -> AppResult<String> {
    let Some(mode) = session_state.epistemic_mode else {
        return Ok(normalized_content.to_string());
    };
    let (resolved_scope, resolved_scope_id) =
        crate::tutor::memory::resolve_memory_scope_for_context(
            conn,
            &row.session.scope_type,
            row.session.scope_id.as_deref().unwrap_or(""),
        );
    let project_id_opt = (resolved_scope == crate::tutor::memory::AgentMemoryScope::ResearchProject
        && !resolved_scope_id.trim().is_empty())
    .then_some(resolved_scope_id.as_str());

    let tool_refs: Vec<&str> = observed_tool_outputs.iter().map(String::as_str).collect();
    let report = validate_epistemic_output(
        conn,
        project_id_opt,
        mode,
        normalized_content,
        &tool_refs,
        &session_state.out_lang,
    )?;

    let is_zh = session_state.out_lang.to_ascii_lowercase().starts_with("zh");
    match mode {
        EpistemicMode::Exploration => {
            if report.error_count > 0 {
                let summary = if is_zh {
                    format!(
                        "探索态学术防火墙：已拦截 {} 处未核实 DOI / 引用标识",
                        report.error_count
                    )
                } else {
                    format!(
                        "Exploration epistemic guard: blocked {} unverified identifier(s)",
                        report.error_count
                    )
                };
                session_state.tool_events.push(AgentToolEvent {
                    tool_name: "epistemic_guard".to_string(),
                    summary,
                    is_error: true,
                });
            }
            Ok(report.sanitized_text)
        }
        EpistemicMode::Grounded => {
            if report.passed {
                return Ok(normalized_content.to_string());
            }
            let mut scrubbed = normalized_content.to_string();
            for v in &report.violations {
                if v.severity == LintSeverity::Error
                    && matches!(
                        v.code.as_str(),
                        "unresolved_grounded_citation" | "unresolved_or_pending_fact"
                    )
                    && let Some(raw_tok) = v.raw.as_deref().filter(|s| !s.is_empty())
                {
                    let label = v.token.as_deref().unwrap_or(raw_tok);
                    let replacement = if is_zh {
                        format!("[拦截未核实引用: {label}]")
                    } else {
                        format!("[Blocked Unverified Citation: {label}]")
                    };
                    scrubbed = replace_token_outside_fenced_code(&scrubbed, raw_tok, &replacement);
                }
            }
            let note = if is_zh {
                format!(
                    "\n\n> [严谨态事实核验提示] 检测到 {} 处未绑定数据库证据的引用或指标，已自动拦截或标注待核实。",
                    report.error_count
                )
            } else {
                format!(
                    "\n\n> [Grounded Epistemic Audit] Intercepted {} unverified citation(s) or unbound empirical claim(s).",
                    report.error_count
                )
            };
            scrubbed.push_str(&note);
            let summary = if is_zh {
                format!(
                    "严谨态事实核验：拦截 {} 处未绑定证据的引用或指标",
                    report.error_count
                )
            } else {
                format!(
                    "Grounded epistemic guard: intercepted {} unverified citation(s)/claim(s)",
                    report.error_count
                )
            };
            session_state.tool_events.push(AgentToolEvent {
                tool_name: "epistemic_guard".to_string(),
                summary,
                is_error: true,
            });
            Ok(scrubbed)
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AgentToolEvent {
    pub tool_name: String,
    pub summary: String,
    #[serde(default)]
    pub is_error: bool,
}

/// Server-side persisted state for an interactive specialized learning agent session.
///
/// Private fields (`private_answer_key`, `private_explanation`, `private_rubric`,
/// `private_ground_truth`, `pre_hydrated_context`) stay strictly in SQLite `state_json`
/// and are NEVER serialized into `AgentSessionSnapshot`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentSessionState {
    pub phase: String,
    pub hint_level: u32,
    pub max_hint_level: u32,
    pub turn_count: u32,
    #[serde(default)]
    pub probe_count: u32,
    #[serde(default)]
    pub completed: bool,
    #[serde(default)]
    pub reveal_unlocked: bool,
    pub out_lang: String,
    #[serde(default)]
    pub course_id: Option<String>,
    #[serde(default)]
    pub question_id: Option<String>,
    #[serde(default)]
    pub kp_id: Option<String>,
    #[serde(default)]
    pub mistake_id: Option<String>,
    #[serde(default)]
    pub target_title: Option<String>,
    #[serde(default)]
    pub target_prompt_text: Option<String>,
    #[serde(default)]
    pub learner_draft: Option<String>,
    #[serde(default)]
    pub selected_text: Option<String>,
    #[serde(default)]
    pub flawed_rule: Option<String>,
    #[serde(default)]
    pub invariant_rule: Option<String>,
    #[serde(default)]
    pub mistake_error_type: Option<String>,
    #[serde(default)]
    pub mistake_resolved: bool,
    #[serde(default)]
    pub verified_by_attempt_id: Option<String>,
    #[serde(default)]
    pub defense_mode: bool,
    #[serde(default)]
    pub transfer_context: Option<String>,
    #[serde(default)]
    pub private_answer_key: Option<String>,
    #[serde(default)]
    pub private_explanation: Option<String>,
    #[serde(default)]
    pub private_rubric: Option<String>,
    #[serde(default)]
    pub private_ground_truth: Option<String>,
    #[serde(default)]
    pub pre_hydrated_context: Option<String>,
    #[serde(default)]
    pub tool_calls_used: u32,
    #[serde(default)]
    pub tool_events: Vec<AgentToolEvent>,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub epistemic_mode: Option<crate::epistemic::EpistemicMode>,
}

/// Sanitized frontend-safe view of a specialized agent session.
///
/// Guarantees:
/// - NEVER contains `private_answer_key`, `private_explanation`, `private_rubric`,
///   `private_ground_truth`, `pre_hydrated_context`, or raw `state_json`.
/// - `messages` contains strictly `visibility = 'visible'` user/assistant turns.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AgentSessionSnapshot {
    pub session: TutorSession,
    pub agent_id: String,
    pub agent_name: String,
    pub messages: Vec<TutorMessage>,
    pub phase: String,
    pub phase_title: String,
    pub hint_level: u32,
    pub max_hint_level: u32,
    pub turn_count: u32,
    pub completed: bool,
    pub reveal_unlocked: bool,
    pub can_unlock_reveal: bool,
    pub tool_events: Vec<AgentToolEvent>,
    pub summary: Option<String>,
    pub mistake_id: Option<String>,
    pub flawed_rule: Option<String>,
    pub invariant_rule: Option<String>,
    pub mistake_error_type: Option<String>,
    pub mistake_resolved: bool,
    pub verified_by_attempt_id: Option<String>,
    pub defense_mode: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub epistemic_mode: Option<crate::epistemic::EpistemicMode>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentSessionStartInput {
    pub agent_id: String,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub scope_kind: Option<String>,
    #[serde(default)]
    pub scope_id: Option<String>,
    #[serde(default)]
    pub question_id: Option<String>,
    #[serde(default)]
    pub kp_id: Option<String>,
    #[serde(default)]
    pub mistake_id: Option<String>,
    #[serde(default)]
    pub selected_text: Option<String>,
    #[serde(default)]
    pub learner_draft: Option<String>,
    #[serde(default)]
    pub defense_mode: Option<bool>,
    #[serde(default)]
    pub transfer_context: Option<String>,
    #[serde(default)]
    pub epistemic_mode: Option<crate::epistemic::EpistemicMode>,
    #[serde(default)]
    pub out_lang: Option<String>,
    #[serde(default)]
    pub provider_id: Option<String>,
    #[serde(default)]
    pub model_id: Option<String>,
    #[serde(default)]
    pub resume_existing: Option<bool>,
    #[serde(default)]
    pub generate_opening: Option<bool>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentSessionSendInput {
    pub session_id: String,
    pub content: String,
    #[serde(default)]
    pub request_reveal: Option<bool>,
    #[serde(default)]
    pub finish_audit: Option<bool>,
    #[serde(default)]
    pub epistemic_mode: Option<crate::epistemic::EpistemicMode>,
    #[serde(default)]
    pub out_lang: Option<String>,
}

fn resolve_learning_manifest(agent_id: &str) -> AppResult<AgentManifest> {
    let clean = agent_id.trim();
    if !matches!(
        clean,
        "socratic-coach" | "feynman-examiner" | "misconception-diagnostician"
    ) {
        return Err(AppError::invalid_input(format!(
            "Unsupported interactive learning agent: '{agent_id}'. Expected 'socratic-coach', 'feynman-examiner', or 'misconception-diagnostician'."
        )));
    }
    let registry = AgentRegistry::builtin();
    registry.get(clean).cloned().ok_or_else(|| {
        AppError::new(
            "agent_manifest_missing",
            format!("Built-in agent manifest '{clean}' not found"),
        )
    })
}

fn resolve_out_lang(conn: &Connection, explicit: Option<&str>) -> AppResult<String> {
    if let Some(lang) = normalize_opt(explicit) {
        if lang.to_ascii_lowercase().starts_with("zh") {
            return Ok("zh-CN".to_string());
        }
        return Ok("en-US".to_string());
    }
    let app_settings = settings::get_settings(conn)?;
    let lang = app_settings.output_lang.unwrap_or(app_settings.ui_lang);
    if lang.to_ascii_lowercase().starts_with("zh") {
        Ok("zh-CN".to_string())
    } else {
        Ok("en-US".to_string())
    }
}

fn parse_session_state(raw: &str, manifest: &AgentManifest) -> AppResult<AgentSessionState> {
    serde_json::from_str::<AgentSessionState>(raw).map_err(|e| {
        AppError::db(format!(
            "Corrupt agent session state_json for '{}': {e}",
            manifest.id
        ))
    })
}

fn phase_title_for(manifest: &AgentManifest, phase_id: &str, lang: &str) -> String {
    manifest
        .state_machine
        .iter()
        .find(|p| p.id == phase_id)
        .map(|p| p.title.resolve(lang).to_string())
        .unwrap_or_else(|| phase_id.to_string())
}

fn build_snapshot(
    conn: &Connection,
    row: &StoredAgentSessionRow,
    manifest: &AgentManifest,
    state: &AgentSessionState,
) -> AppResult<AgentSessionSnapshot> {
    let messages = agent_messages_list_visible(conn, &row.session.id)?;
    let can_unlock_reveal = manifest.id == "socratic-coach"
        && !state.completed
        && !state.reveal_unlocked
        && (state.hint_level >= SOCRATIC_REVEAL_UNLOCK_MIN_HINTS
            || state.turn_count >= SOCRATIC_REVEAL_UNLOCK_MIN_HINTS);

    let mut flawed_rule = state.flawed_rule.clone();
    let mut invariant_rule = state.invariant_rule.clone();
    let mut mistake_error_type = state.mistake_error_type.clone();
    let mut mistake_resolved = state.mistake_resolved;
    let mut verified_by_attempt_id = state.verified_by_attempt_id.clone();

    if let Some(ref mid) = state.mistake_id
        && let Ok(Some((status, error_type, db_flawed, db_invariant, db_verified))) = conn
            .query_row(
                "SELECT status, error_type, flawed_rule, invariant_rule, verified_by_attempt_id
                 FROM mistake
                 WHERE id = ?1 AND deleted_at IS NULL",
                [mid],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, Option<String>>(2)?,
                        r.get::<_, Option<String>>(3)?,
                        r.get::<_, Option<String>>(4)?,
                    ))
                },
            )
            .optional()
    {
        mistake_resolved = status == "resolved";
        mistake_error_type = Some(error_type);
        if db_flawed.as_deref().is_some_and(|s| !s.trim().is_empty()) {
            flawed_rule = db_flawed;
        }
        if db_invariant.as_deref().is_some_and(|s| !s.trim().is_empty()) {
            invariant_rule = db_invariant;
        }
        if db_verified.as_deref().is_some_and(|s| !s.trim().is_empty()) {
            verified_by_attempt_id = db_verified;
        }
    }

    Ok(AgentSessionSnapshot {
        session: row.session.clone(),
        agent_id: manifest.id.clone(),
        agent_name: manifest.name.resolve(&state.out_lang).to_string(),
        messages,
        phase: state.phase.clone(),
        phase_title: phase_title_for(manifest, &state.phase, &state.out_lang),
        hint_level: state.hint_level,
        max_hint_level: state.max_hint_level,
        turn_count: state.turn_count,
        completed: state.completed,
        reveal_unlocked: state.reveal_unlocked,
        can_unlock_reveal,
        tool_events: state.tool_events.clone(),
        summary: state.summary.clone(),
        mistake_id: state.mistake_id.clone(),
        flawed_rule,
        invariant_rule,
        mistake_error_type,
        mistake_resolved,
        verified_by_attempt_id,
        defense_mode: state.defense_mode,
        epistemic_mode: state.epistemic_mode,
    })
}

fn hydrate_kp_mastery_block(conn: &Connection, kp_id: &str) -> AppResult<Option<String>> {
    let metrics = compute_kp_mastery_for_ids(conn, &[kp_id.to_string()], now_millis())?;
    let Some(m) = metrics.get(kp_id) else {
        return Ok(None);
    };

    let mut prereq_stmt = conn.prepare(
        "SELECT pkp.id, pkp.title
         FROM knowledge_point_prereq kpp
         JOIN knowledge_point pkp ON pkp.id = kpp.prereq_kp_id
         JOIN course pc ON pc.id = pkp.course_id
         LEFT JOIN material pm ON pm.id = pkp.material_id
         WHERE kpp.kp_id = ?1
           AND kpp.prereq_kp_id != kpp.kp_id
           AND pkp.deleted_at IS NULL
           AND pc.deleted_at IS NULL
           AND (pkp.material_id IS NULL OR pm.deleted_at IS NULL)
         ORDER BY kpp.strength DESC, pkp.title ASC",
    )?;
    let prereqs: Vec<(String, String)> = prereq_stmt
        .query_map([kp_id], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<Vec<_>, _>>()?;

    let prereq_ids: Vec<String> = prereqs.iter().map(|(id, _)| id.clone()).collect();
    let prereq_metrics = if prereq_ids.is_empty() {
        Default::default()
    } else {
        compute_kp_mastery_for_ids(conn, &prereq_ids, now_millis())?
    };

    let mut lines = vec![format!(
        "Knowledge Point: {} (kp_id={}) — Mastery: {}, Attempts: {}, Open Mistakes: {}",
        m.title,
        m.kp_id,
        m.mastery_label(),
        m.attempt_count,
        m.open_mistake_count
    )];
    lines.push(format!(
        "Optional teaching approach within the current phase: {} {}",
        m.guidance.advice(false),
        m.profile.summary(false)
    ));
    let causes = m.root_cause_summary(false);
    if !causes.is_empty() {
        lines.push(causes);
    }
    if let Some(rec) = crate::learning::adaptive::recommend(std::slice::from_ref(m)) {
        lines.push(format!("For the next practice set only, if requested without constraints, suggest {} {} questions. {}", rec.count, rec.difficulty, rec.guidance(false)));
    }
    if !m.summary.trim().is_empty() {
        lines.push(format!("KP Summary: {}", m.summary.trim()));
    }
    if !prereqs.is_empty() {
        let p_desc: Vec<String> = prereqs
            .iter()
            .map(|(pid, title)| {
                if let Some(pm) = prereq_metrics.get(pid) {
                    format!("{title} ({})", pm.mastery_label())
                } else {
                    title.clone()
                }
            })
            .collect();
        lines.push(format!("Prerequisites: {}", p_desc.join("; ")));
    }

    let mut mk_stmt = conn.prepare(
        "SELECT stem, COALESCE(diagnosis, ''), COALESCE(flawed_rule, ''), COALESCE(invariant_rule, '')
         FROM mistake
         WHERE kp_id = ?1 AND status = 'open' AND deleted_at IS NULL
         ORDER BY updated_at DESC
         LIMIT 5",
    )?;
    let mistakes: Vec<(String, String, String, String)> = mk_stmt
        .query_map([kp_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<Result<Vec<_>, _>>()?;
    if !mistakes.is_empty() {
        lines.push("Recent Open Mistakes on this KP:".to_string());
        for (stem, diag, flawed, inv) in mistakes {
            let mut item = format!("- Stem: {}", stem.trim());
            if !diag.trim().is_empty() {
                item.push_str(&format!(" | Diagnosis: {}", diag.trim()));
            }
            if !flawed.trim().is_empty() {
                item.push_str(&format!(" | Flawed rule: {}", flawed.trim()));
            }
            if !inv.trim().is_empty() {
                item.push_str(&format!(" | Invariant: {}", inv.trim()));
            }
            lines.push(item);
        }
    }

    Ok(Some(lines.join("\n")))
}

fn hydrate_course_outline_block(conn: &Connection, course_id: &str) -> AppResult<Option<String>> {
    let course_title: Option<String> = conn
        .query_row(
            "SELECT title FROM course WHERE id = ?1 AND deleted_at IS NULL",
            [course_id],
            |r| r.get(0),
        )
        .optional()?;
    let Some(title) = course_title else {
        return Ok(None);
    };
    let mut stmt = conn.prepare(
        "SELECT title FROM material
         WHERE course_id = ?1 AND deleted_at IS NULL
         ORDER BY created_at ASC LIMIT 8",
    )?;
    let mats: Vec<String> = stmt
        .query_map([course_id], |r| r.get(0))?
        .collect::<Result<Vec<_>, _>>()?;
    if mats.is_empty() {
        Ok(Some(format!("Course: {title} (course_id={course_id})")))
    } else {
        Ok(Some(format!(
            "Course: {title} (course_id={course_id}) | Materials: {}",
            mats.join(", ")
        )))
    }
}

fn hydrate_candidate_kps_block(
    conn: &Connection,
    material_id: Option<&str>,
    course_id: Option<&str>,
) -> AppResult<Option<String>> {
    let mut rows: Vec<(String, String, i32)> = Vec::new();
    if let Some(mid) = material_id.map(str::trim).filter(|s| !s.is_empty()) {
        let mut stmt = conn.prepare(
            "SELECT DISTINCT kp.id, kp.title, kp.difficulty
             FROM knowledge_point kp
             JOIN course c ON c.id = kp.course_id
             LEFT JOIN knowledge_point_chunk kpc ON kpc.kp_id = kp.id
             LEFT JOIN chunk ch ON ch.id = kpc.chunk_id
             WHERE (kp.material_id = ?1 OR ch.material_id = ?1)
               AND kp.deleted_at IS NULL
               AND c.deleted_at IS NULL
               AND c.is_implicit != 2
             ORDER BY kp.importance DESC, kp.updated_at DESC
             LIMIT 12",
        )?;
        rows = stmt
            .query_map([mid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<Vec<_>, _>>()?;
    }

    if rows.is_empty()
        && let Some(cid) = course_id.map(str::trim).filter(|s| !s.is_empty())
        && cid != crate::db::RESEARCH_LIBRARY_COURSE_ID
    {
        let mut stmt = conn.prepare(
            "SELECT kp.id, kp.title, kp.difficulty
             FROM knowledge_point kp
             JOIN course c ON c.id = kp.course_id
             LEFT JOIN material m ON m.id = kp.material_id
             WHERE kp.course_id = ?1
               AND kp.deleted_at IS NULL
               AND c.deleted_at IS NULL
               AND c.is_implicit != 2
               AND (kp.material_id IS NULL OR m.deleted_at IS NULL)
             ORDER BY kp.importance DESC, kp.updated_at DESC
             LIMIT 12",
        )?;
        rows = stmt
            .query_map([cid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<Vec<_>, _>>()?;
    }

    if rows.is_empty() {
        return Ok(None);
    }

    let kp_ids: Vec<String> = rows.iter().map(|(id, _, _)| id.clone()).collect();
    let metrics = compute_kp_mastery_for_ids(conn, &kp_ids, now_millis())?;

    let mut lines = vec![
        "Candidate Knowledge Points (use an exact `kp_id` below when recording evidence or queuing drills):"
            .to_string(),
    ];
    for (id, title, difficulty) in rows {
        if let Some(m) = metrics.get(&id) {
            lines.push(format!(
                "- {title} (kp_id={id}, difficulty={difficulty}, mastery={})",
                m.mastery_label()
            ));
        } else {
            lines.push(format!("- {title} (kp_id={id}, difficulty={difficulty})"));
        }
    }

    Ok(Some(lines.join("\n")))
}

fn hydrate_kp_ground_truth_chunks(conn: &Connection, kp_id: &str) -> AppResult<String> {
    let mut stmt = conn.prepare(
        "SELECT ch.id, m.title, COALESCE(s.title, ''), ch.page_start, ch.text
         FROM knowledge_point_chunk kpc
         JOIN knowledge_point kp ON kp.id = kpc.kp_id AND kp.deleted_at IS NULL
         JOIN chunk ch ON ch.id = kpc.chunk_id
         JOIN material m ON m.id = ch.material_id AND m.course_id = kp.course_id
         LEFT JOIN section s ON s.id = ch.section_id
         WHERE kpc.kp_id = ?1 AND m.deleted_at IS NULL
         ORDER BY kpc.relevance DESC, ch.ord ASC
         LIMIT 8",
    )?;
    let rows = stmt.query_map([kp_id], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, i32>(3)?,
            r.get::<_, String>(4)?,
        ))
    })?;

    let mut blocks = Vec::new();
    for row in rows {
        let (cid, mat_title, sec_title, page_start, raw_text) = row?;
        let page = page_start.max(1);
        let excerpt: String = raw_text.trim().chars().take(1200).collect();
        blocks.push(format!(
            "[[cite:{cid}|p.{page}]] ({mat_title} / {sec_title}, p.{page})\n{excerpt}"
        ));
    }
    Ok(blocks.join("\n\n---\n\n"))
}

fn hydrate_prereq_chain_block(conn: &Connection, kp_id: &str) -> AppResult<Option<String>> {
    let mut visited: HashSet<String> = HashSet::new();
    visited.insert(kp_id.to_string());

    let mut hop1: Vec<(String, f64)> = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT kpp.prereq_kp_id, kpp.strength
             FROM knowledge_point_prereq kpp
             JOIN knowledge_point pkp ON pkp.id = kpp.prereq_kp_id
             JOIN course pc ON pc.id = pkp.course_id
             LEFT JOIN material pm ON pm.id = pkp.material_id
             WHERE kpp.kp_id = ?1
               AND kpp.prereq_kp_id != kpp.kp_id
               AND pkp.deleted_at IS NULL
               AND pc.deleted_at IS NULL
               AND (pkp.material_id IS NULL OR pm.deleted_at IS NULL)
             ORDER BY kpp.strength DESC, pkp.title ASC",
        )?;
        let rows = stmt.query_map([kp_id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1)?)))?;
        for row in rows {
            let (pid, strength) = row?;
            if visited.insert(pid.clone()) {
                hop1.push((pid, strength));
            }
        }
    }

    if hop1.is_empty() {
        return Ok(None);
    }

    let mut hop2: Vec<(String, String, f64)> = Vec::new();
    {
        const HOP2_BATCH_SIZE: usize = 200;
        let hop1_ids: Vec<String> = hop1.iter().map(|(pid, _)| pid.clone()).collect();
        let mut hop2_by_parent: HashMap<String, Vec<(String, f64)>> = HashMap::new();
        for batch in hop1_ids.chunks(HOP2_BATCH_SIZE) {
            let placeholders = vec!["?"; batch.len()].join(", ");
            let sql = format!(
                "SELECT kpp.kp_id, kpp.prereq_kp_id, kpp.strength
                 FROM knowledge_point_prereq kpp
                 JOIN knowledge_point pkp ON pkp.id = kpp.prereq_kp_id
                 JOIN course pc ON pc.id = pkp.course_id
                 LEFT JOIN material pm ON pm.id = pkp.material_id
                 WHERE kpp.kp_id IN ({placeholders})
                   AND kpp.prereq_kp_id != kpp.kp_id
                   AND pkp.deleted_at IS NULL
                   AND pc.deleted_at IS NULL
                   AND (pkp.material_id IS NULL OR pm.deleted_at IS NULL)
                 ORDER BY kpp.strength DESC, pkp.title ASC, pkp.id ASC"
            );
            let bind: Vec<SqlValue> = batch.iter().cloned().map(SqlValue::Text).collect();
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(params_from_iter(bind), |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, f64>(2)?,
                ))
            })?;
            for row in rows {
                let (parent_id, grand_id, strength) = row?;
                hop2_by_parent
                    .entry(parent_id)
                    .or_default()
                    .push((grand_id, strength));
            }
        }
        for (parent_id, _) in &hop1 {
            if let Some(children) = hop2_by_parent.get(parent_id) {
                for (grand_id, strength) in children {
                    if visited.insert(grand_id.clone()) {
                        hop2.push((parent_id.clone(), grand_id.clone(), *strength));
                    }
                }
            }
        }
    }

    let all_ids: Vec<String> = hop1
        .iter()
        .map(|(id, _)| id.clone())
        .chain(hop2.iter().map(|(_, id, _)| id.clone()))
        .collect();
    let metrics = compute_kp_mastery_for_ids(conn, &all_ids, now_millis())?;

    let mut lines = vec!["Prerequisite Chain Mastery (check weak upstream foundations):".to_string()];
    for (pid, strength) in &hop1 {
        if let Some(m) = metrics.get(pid) {
            lines.push(format!(
                "- [Direct] {} (kp_id={}): mastery={}, openMistakes={}, strength={:.2}",
                m.title,
                m.kp_id,
                m.mastery_label(),
                m.open_mistake_count,
                strength
            ));
        }
    }
    for (parent_id, gid, strength) in &hop2 {
        if let Some(m) = metrics.get(gid) {
            let parent_title = metrics
                .get(parent_id)
                .map(|p| p.title.as_str())
                .unwrap_or(parent_id.as_str());
            lines.push(format!(
                "  - [Upstream of {parent_title}] {} (kp_id={}): mastery={}, openMistakes={}, strength={:.2}",
                m.title, m.kp_id, m.mastery_label(), m.open_mistake_count, strength
            ));
        }
    }

    Ok(Some(lines.join("\n")))
}

fn hydrate_past_mistakes_block(
    conn: &Connection,
    kp_id: &str,
    exclude_mistake_id: &str,
) -> AppResult<Option<String>> {
    let mut stmt = conn.prepare(
        "SELECT m.id, m.status, m.error_type, m.stem,
                COALESCE(m.flawed_rule, ''), COALESCE(m.invariant_rule, ''), COALESCE(m.diagnosis, '')
         FROM mistake m
         JOIN course c ON c.id = m.course_id
         WHERE m.deleted_at IS NULL
           AND c.deleted_at IS NULL
           AND m.id != ?2
           AND (
             m.kp_id = ?1
             OR EXISTS (
               SELECT 1 FROM question_kp qk
               WHERE qk.question_id = m.question_id AND qk.kp_id = ?1
             )
           )
         ORDER BY m.updated_at DESC, m.created_at DESC
         LIMIT 8",
    )?;
    let rows = stmt.query_map(rusqlite::params![kp_id, exclude_mistake_id], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, String>(4)?,
            r.get::<_, String>(5)?,
            r.get::<_, String>(6)?,
        ))
    })?;

    let mut lines = Vec::new();
    for row in rows {
        let (id, status, err_type, stem, flawed, inv, diag) = row?;
        let stem_short: String = stem.trim().chars().take(120).collect();
        let mut entry = format!("- [{status}] ({err_type}) id={id}: {stem_short}");
        if !flawed.trim().is_empty() {
            entry.push_str(&format!(" | flawed_rule: {}", flawed.trim()));
        }
        if !inv.trim().is_empty() {
            entry.push_str(&format!(" | invariant_rule: {}", inv.trim()));
        }
        if !diag.trim().is_empty() {
            let d_short: String = diag.trim().chars().take(100).collect();
            entry.push_str(&format!(" | diagnosis: {d_short}"));
        }
        lines.push(entry);
    }

    if lines.is_empty() {
        Ok(None)
    } else {
        Ok(Some(format!(
            "Past Mistakes on Same KP (open & resolved, for recurring pattern detection):\n{}",
            lines.join("\n")
        )))
    }
}

fn hydrate_mistake_variant_attempts_block(
    conn: &Connection,
    mistake_id: &str,
) -> AppResult<Option<String>> {
    let mut stmt = conn.prepare(
        "SELECT mv.question_id, q.stem, a.id, a.is_correct, a.score, a.max_score
         FROM mistake_variant mv
         JOIN question q ON q.id = mv.question_id AND q.deleted_at IS NULL
         LEFT JOIN attempt a ON a.question_id = mv.question_id AND a.deleted_at IS NULL
         WHERE mv.mistake_id = ?1
         ORDER BY a.created_at DESC, mv.created_at DESC
         LIMIT 10",
    )?;
    let rows = stmt.query_map([mistake_id], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, Option<String>>(2)?,
            r.get::<_, Option<i64>>(3)?,
            r.get::<_, Option<f64>>(4)?,
            r.get::<_, Option<f64>>(5)?,
        ))
    })?;

    let mut lines = Vec::new();
    let mut has_passing = false;
    for row in rows {
        let (qid, stem, att_id, is_correct, score, max_score) = row?;
        let stem_short: String = stem.trim().chars().take(100).collect();
        match att_id {
            Some(aid) => {
                let ic = is_correct.unwrap_or(0);
                let sc = score.unwrap_or(0.0);
                let mx = max_score.unwrap_or(1.0);
                let passed = ic == 1 || (mx > 0.0 && sc + 1e-9 >= mx * 0.6);
                if passed {
                    has_passing = true;
                }
                lines.push(format!(
                    "- Variant q={qid} ({stem_short}) | attempt_id=`{aid}` | passed={passed} (is_correct={ic}, score={sc:.2}/{mx:.2})"
                ));
            }
            None => {
                lines.push(format!(
                    "- Variant q={qid} ({stem_short}) | no attempts yet"
                ));
            }
        }
    }

    if lines.is_empty() {
        Ok(Some(
            "Linked Variant Verification Gate Status: NO linked mistake_variant questions exist yet. You MUST NOT claim this mistake is resolved; call `queue_variant_drill` and guide the learner to pass a generated variant.".to_string(),
        ))
    } else {
        let gate_note = if has_passing {
            "A passing linked mistake_variant attempt exists above — you may call `resolve_mistake_guarded` with that exact `verified_by_attempt_id` once refutation repair is confirmed."
        } else {
            "No passing linked mistake_variant attempt exists yet — `resolve_mistake_guarded` will physically block resolution until the learner passes a linked variant."
        };
        Ok(Some(format!(
            "Linked Variant Verification Gate Status ({gate_note}):\n{}",
            lines.join("\n")
        )))
    }
}

struct HydratedInit {
    create_input: CreateTutorSessionInput,
    state: AgentSessionState,
}

fn pre_hydrate_session_init(
    conn: &Connection,
    manifest: &AgentManifest,
    input: &AgentSessionStartInput,
) -> AppResult<HydratedInit> {
    let out_lang = resolve_out_lang(conn, input.out_lang.as_deref())?;
    let initial_phase = manifest
        .initial_phase()
        .map(|p| p.id.clone())
        .unwrap_or_else(|| "diagnose".to_string());

    let mut scope_type = normalize_opt(input.scope_kind.as_deref());
    let mut scope_id = normalize_opt(input.scope_id.as_deref());
    let mut kp_id = normalize_opt(input.kp_id.as_deref());
    let mut mistake_id = normalize_opt(input.mistake_id.as_deref());
    let mut material_id: Option<String> = None;
    let mut course_id: Option<String> = None;

    let mut question_id = normalize_opt(input.question_id.as_deref());
    let selected_text = normalize_opt(input.selected_text.as_deref());
    let learner_draft = normalize_opt(input.learner_draft.as_deref());
    let transfer_context = normalize_opt(input.transfer_context.as_deref());
    let defense_mode = input.defense_mode.unwrap_or(false) || transfer_context.is_some();

    let mut target_title: Option<String> = None;
    let mut target_prompt_text: Option<String> = None;
    let mut flawed_rule: Option<String> = None;
    let mut invariant_rule: Option<String> = None;
    let mut mistake_error_type: Option<String> = None;
    let mut mistake_resolved = false;
    let mut verified_by_attempt_id: Option<String> = None;
    let mut private_answer_key: Option<String> = None;
    let mut private_explanation: Option<String> = None;
    let mut private_rubric: Option<String> = None;
    let mut private_ground_truth: Option<String> = None;
    let mut pre_hydrated_sections: Vec<String> = Vec::new();

    if manifest.id == "socratic-coach" {
        if let Some(ref qid) = question_id {
            let q = question_get(conn, qid)?;
            course_id = Some(q.course_id.clone());
            material_id = q.material_id.clone();
            if kp_id.is_none() {
                kp_id = q.kp_id.clone();
            }
            if scope_type.is_none() {
                scope_type = Some("course".to_string());
                scope_id = Some(q.course_id.clone());
            }

            let mut prompt_lines = vec![format!(
                "Question ({} / {}):\n{}",
                q.kind,
                q.difficulty,
                q.stem.trim()
            )];
            if !q.options.is_empty() {
                prompt_lines.push("Options:".to_string());
                for (idx, opt) in q.options.iter().enumerate() {
                    let letter = (b'A' + (idx.min(25) as u8)) as char;
                    prompt_lines.push(format!("{letter}. {}", opt.trim()));
                }
            }
            if let Some(ref draft) = learner_draft {
                prompt_lines.push(format!("\nLearner's current draft answer:\n{draft}"));
            }
            target_prompt_text = Some(prompt_lines.join("\n"));
            let stem_preview: String = q.stem.trim().chars().take(48).collect();
            target_title = Some(format!(
                "{}: {stem_preview}",
                manifest.name.resolve(&out_lang)
            ));

            if !q.answer_key.trim().is_empty() {
                private_answer_key = Some(q.answer_key);
            }
            private_explanation = q.explanation.filter(|s| !s.trim().is_empty());
            private_rubric = q.rubric.filter(|s| !s.trim().is_empty());
        } else if let Some(ref excerpt) = selected_text {
            let mut prompt_lines = vec![format!("Selected Passage / Excerpt:\n{excerpt}")];
            if let Some(ref draft) = learner_draft {
                prompt_lines.push(format!("\nLearner's current thoughts:\n{draft}"));
            }
            target_prompt_text = Some(prompt_lines.join("\n"));
            let preview: String = excerpt.chars().take(48).collect();
            target_title = Some(format!("{}: {preview}", manifest.name.resolve(&out_lang)));
        }

        if kp_id.is_none()
            && matches!(scope_type.as_deref(), Some("kp") | Some("knowledge_point"))
        {
            kp_id = scope_id.clone();
        }
        if course_id.is_none() && scope_type.as_deref() == Some("course") {
            course_id = scope_id.clone();
        }
        if material_id.is_none() && scope_type.as_deref() == Some("material") {
            material_id = scope_id.clone();
        }
        if scope_type.as_deref() == Some("material")
            && course_id.is_none()
            && let Some(ref mid) = material_id
            && let Some(mat_course) = conn
                .query_row(
                    "SELECT course_id FROM material WHERE id = ?1 AND deleted_at IS NULL",
                    [mid],
                    |r| r.get::<_, String>(0),
                )
                .optional()?
            && mat_course != crate::db::RESEARCH_LIBRARY_COURSE_ID
        {
            course_id = Some(mat_course);
        }
        if scope_type.as_deref() == Some("plan")
            && course_id.is_none()
            && let Some(ref pid) = scope_id
            && let Some(plan_course) = conn
                .query_row(
                    "SELECT course_id FROM study_plan WHERE id = ?1 AND deleted_at IS NULL",
                    [pid],
                    |r| r.get::<_, Option<String>>(0),
                )
                .optional()?
                .flatten()
            && plan_course != crate::db::RESEARCH_LIBRARY_COURSE_ID
        {
            course_id = Some(plan_course);
        }

        if let Some(ref kid) = kp_id {
            if let Some(kp_course) = conn
                .query_row(
                    "SELECT course_id FROM knowledge_point WHERE id = ?1 AND deleted_at IS NULL",
                    [kid],
                    |r| r.get::<_, String>(0),
                )
                .optional()?
                && course_id.is_none()
            {
                course_id = Some(kp_course);
            }
            if let Some(kp_block) = hydrate_kp_mastery_block(conn, kid)? {
                pre_hydrated_sections.push(kp_block);
            }
        } else if (material_id.is_some() || course_id.is_some())
            && let Some(kps_block) =
                hydrate_candidate_kps_block(conn, material_id.as_deref(), course_id.as_deref())?
        {
            pre_hydrated_sections.push(kps_block);
        }
        if let Some(ref cid) = course_id
            && cid != crate::db::RESEARCH_LIBRARY_COURSE_ID
            && let Some(outline) = hydrate_course_outline_block(conn, cid)?
        {
            pre_hydrated_sections.push(outline);
        }
    } else if manifest.id == "feynman-examiner" {
        if kp_id.is_none()
            && matches!(scope_type.as_deref(), Some("kp") | Some("knowledge_point"))
        {
            kp_id = scope_id.clone();
        }
        if kp_id.is_none() && !defense_mode {
            return Err(AppError::invalid_input(
                "feynman-examiner requires a valid 'kpId'",
            ));
        }

        if let Some(resolved_kp_id) = kp_id.clone() {
            let kp_row: Option<(String, String, String, Option<String>)> = conn
                .query_row(
                    "SELECT kp.title, kp.summary, kp.course_id, kp.material_id
                     FROM knowledge_point kp
                     JOIN course c ON c.id = kp.course_id
                     LEFT JOIN material m ON m.id = kp.material_id
                     WHERE kp.id = ?1
                       AND kp.deleted_at IS NULL
                       AND c.deleted_at IS NULL
                       AND (kp.material_id IS NULL OR m.deleted_at IS NULL)",
                    [&resolved_kp_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?;
            let (kp_title, kp_summary, kp_course_id, kp_material_id) = kp_row.ok_or_else(|| {
                AppError::invalid_input(format!("Knowledge point not found: {resolved_kp_id}"))
            })?;

            course_id = Some(kp_course_id);
            material_id = kp_material_id;
            if scope_type.is_none() {
                scope_type = Some("kp".to_string());
                scope_id = Some(resolved_kp_id.clone());
            }

            target_title = Some(if defense_mode {
                if out_lang.starts_with("zh") {
                    format!("迁移答辩：{kp_title}")
                } else {
                    format!("Transfer Defense: {kp_title}")
                }
            } else {
                kp_title.clone()
            });
            target_prompt_text = Some(kp_title);

            if let Some(kp_block) = hydrate_kp_mastery_block(conn, &resolved_kp_id)? {
                pre_hydrated_sections.push(kp_block);
            }
            let ground_truth = hydrate_kp_ground_truth_chunks(conn, &resolved_kp_id)?;
            let mut rubric_parts = Vec::new();
            if !kp_summary.trim().is_empty() {
                rubric_parts.push(format!("Authoritative KP Summary:\n{}", kp_summary.trim()));
            }
            if !ground_truth.trim().is_empty() {
                rubric_parts.push(format!(
                    "Authoritative Course Ground-Truth Chunks (cite verbatim in debrief):\n{ground_truth}"
                ));
            }
            if !rubric_parts.is_empty() {
                let joined = rubric_parts.join("\n\n");
                private_ground_truth = Some(joined.clone());
                pre_hydrated_sections.push(joined);
            }
        } else {
            // Transfer-defense mode without a single pinned kpId (course/material scope)
            if scope_type.as_deref() == Some("course") {
                course_id = scope_id.clone();
            } else if scope_type.as_deref() == Some("material")
                && let Some(ref mid) = scope_id
            {
                material_id = Some(mid.clone());
                course_id = conn
                    .query_row(
                        "SELECT course_id FROM material WHERE id = ?1 AND deleted_at IS NULL",
                        [mid],
                        |r| r.get(0),
                    )
                    .optional()?;
            }
            let fallback_title = if out_lang.starts_with("zh") {
                "跨知识点迁移与找错答辩".to_string()
            } else {
                "Cross-KP Transfer & Spot-the-Flaw Defense".to_string()
            };
            target_title = Some(fallback_title.clone());
            target_prompt_text = Some(fallback_title);
            if let Some(ref cid) = course_id
                && cid != crate::db::RESEARCH_LIBRARY_COURSE_ID
                && let Some(outline) = hydrate_course_outline_block(conn, cid)?
            {
                pre_hydrated_sections.push(outline);
            }
            if let Some(kps_block) =
                hydrate_candidate_kps_block(conn, material_id.as_deref(), course_id.as_deref())?
            {
                pre_hydrated_sections.push(kps_block);
            }
        }

        if let Some(ref tc) = transfer_context {
            pre_hydrated_sections.push(format!(
                "Cross-KP Transfer / Spot-the-Flaw Defense Context:\n{tc}"
            ));
            if target_prompt_text
                .as_deref()
                .is_none_or(|s| s.trim().is_empty())
            {
                target_prompt_text = Some(tc.clone());
            }
        }
    } else if manifest.id == "misconception-diagnostician" {
        if mistake_id.is_none() && scope_type.as_deref() == Some("mistake") {
            mistake_id = scope_id.clone();
        }
        let resolved_mistake_id = mistake_id.clone().ok_or_else(|| {
            AppError::invalid_input("misconception-diagnostician requires a valid 'mistakeId'")
        })?;

        #[allow(clippy::type_complexity)]
        let mistake_row: Option<(
            String,
            Option<String>,
            Option<String>,
            Option<String>,
            String,
            String,
            Option<String>,
            Option<String>,
            String,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
        )> = conn
            .query_row(
                "SELECT m.course_id, m.question_id, m.attempt_id, m.kp_id, m.status, m.error_type,
                        m.error_reason, m.diagnosis, m.stem, m.notes,
                        m.flawed_rule, m.invariant_rule, m.verified_by_attempt_id
                 FROM mistake m
                 JOIN course c ON c.id = m.course_id
                 WHERE m.id = ?1
                   AND m.deleted_at IS NULL
                   AND c.deleted_at IS NULL",
                [&resolved_mistake_id],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                        r.get(7)?,
                        r.get(8)?,
                        r.get(9)?,
                        r.get(10)?,
                        r.get(11)?,
                        r.get(12)?,
                    ))
                },
            )
            .optional()?;

        let (
            m_course_id,
            m_question_id,
            m_attempt_id,
            m_kp_id,
            m_status,
            m_error_type,
            m_error_reason,
            m_diagnosis,
            m_stem,
            m_notes,
            m_flawed_rule,
            m_invariant_rule,
            m_verified_by_attempt_id,
        ) = mistake_row.ok_or_else(|| {
            AppError::invalid_input(format!("Mistake not found: {resolved_mistake_id}"))
        })?;

        course_id = Some(m_course_id.clone());
        if question_id.is_none() {
            question_id = m_question_id.clone();
        }
        if kp_id.is_none() {
            kp_id = m_kp_id.clone();
        }
        mistake_error_type = Some(m_error_type.clone());
        flawed_rule = m_flawed_rule.filter(|s| !s.trim().is_empty());
        invariant_rule = m_invariant_rule.filter(|s| !s.trim().is_empty());
        mistake_resolved = m_status == "resolved";
        verified_by_attempt_id = m_verified_by_attempt_id.filter(|s| !s.trim().is_empty());

        let mut prompt_lines = vec![format!("Mistake Question Stem:\n{}", m_stem.trim())];

        // Load linked question for options + STRICTLY server-side private answer key / explanation / rubric
        if let Some(ref qid) = question_id
            && let Ok(q) = question_get(conn, qid)
        {
            if material_id.is_none() {
                material_id = q.material_id.clone();
            }
            if kp_id.is_none() {
                kp_id = q.kp_id.clone();
            }
            if !q.options.is_empty() {
                prompt_lines.push("Options:".to_string());
                for (idx, opt) in q.options.iter().enumerate() {
                    let letter = (b'A' + (idx.min(25) as u8)) as char;
                    prompt_lines.push(format!("{letter}. {}", opt.trim()));
                }
            }
            if !q.answer_key.trim().is_empty() {
                private_answer_key = Some(q.answer_key);
            }
            private_explanation = q.explanation.filter(|s| !s.trim().is_empty());
            private_rubric = q.rubric.filter(|s| !s.trim().is_empty());
        }

        // Load learner's wrong answer from the original attempt if available
        if let Some(ref aid) = m_attempt_id
            && let Ok(Some((ans_json, score, max_score, feedback))) = conn
                .query_row(
                    "SELECT answer_json, score, max_score, feedback
                     FROM attempt
                     WHERE id = ?1 AND deleted_at IS NULL",
                    [aid],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, f64>(1)?,
                            r.get::<_, f64>(2)?,
                            r.get::<_, String>(3)?,
                        ))
                    },
                )
                .optional()
        {
            let formatted_ans = serde_json::from_str::<serde_json::Value>(&ans_json)
                .ok()
                .map(|v| match v {
                    serde_json::Value::String(s) => s,
                    other => other.to_string(),
                })
                .unwrap_or(ans_json);
            prompt_lines.push(format!(
                "\nLearner's Original Wrong Answer (score {score:.2}/{max_score:.2}):\n{formatted_ans}"
            ));
            if !feedback.trim().is_empty() {
                pre_hydrated_sections.push(format!(
                    "Previous Grading Feedback (private clinical note): {}",
                    feedback.trim()
                ));
            }
        }
        if let Some(ref draft) = learner_draft {
            prompt_lines.push(format!("\nLearner's Additional Note/Reasoning:\n{draft}"));
        }

        let mut mistake_meta = vec![format!(
            "Mistake Record: id={resolved_mistake_id} | status={m_status} | error_type={m_error_type}"
        )];
        if let Some(ref reason) = m_error_reason
            && !reason.trim().is_empty()
        {
            mistake_meta.push(format!("Existing Error Reason: {}", reason.trim()));
        }
        if let Some(ref diag) = m_diagnosis
            && !diag.trim().is_empty()
        {
            mistake_meta.push(format!("Existing Diagnosis: {}", diag.trim()));
        }
        if let Some(ref notes) = m_notes
            && !notes.trim().is_empty()
        {
            mistake_meta.push(format!("Learner Notes: {}", notes.trim()));
        }
        if let Some(ref fr) = flawed_rule {
            mistake_meta.push(format!("Existing Flawed Rule: {fr}"));
        }
        if let Some(ref ir) = invariant_rule {
            mistake_meta.push(format!("Existing Invariant Rule: {ir}"));
        }
        pre_hydrated_sections.push(mistake_meta.join("\n"));

        if let Some(ref kid) = kp_id {
            if let Some(kp_block) = hydrate_kp_mastery_block(conn, kid)? {
                pre_hydrated_sections.push(kp_block);
            }
            if let Some(prereq_chain) = hydrate_prereq_chain_block(conn, kid)? {
                pre_hydrated_sections.push(prereq_chain);
            }
            if let Some(past_mistakes) =
                hydrate_past_mistakes_block(conn, kid, &resolved_mistake_id)?
            {
                pre_hydrated_sections.push(past_mistakes);
            }
        }
        if let Some(outline) = hydrate_course_outline_block(conn, &m_course_id)? {
            pre_hydrated_sections.push(outline);
        }

        if scope_type.is_none() {
            scope_type = Some("mistake".to_string());
            scope_id = Some(resolved_mistake_id.clone());
        }

        let stem_preview: String = m_stem.trim().chars().take(48).collect();
        target_title = Some(format!(
            "{}: {stem_preview}",
            manifest.name.resolve(&out_lang)
        ));
        target_prompt_text = Some(prompt_lines.join("\n"));
    }

    let final_scope_type = match scope_type.as_deref() {
        Some("knowledge_point") => Some("kp".to_string()),
        Some(other) => Some(other.to_string()),
        None => {
            if mistake_id.is_some() {
                Some("mistake".to_string())
            } else if kp_id.is_some() {
                Some("kp".to_string())
            } else if course_id.is_some() {
                Some("course".to_string())
            } else {
                Some("global".to_string())
            }
        }
    };
    let final_scope_id = scope_id.or_else(|| match final_scope_type.as_deref() {
        Some("mistake") => mistake_id.clone(),
        Some("kp") => kp_id.clone(),
        Some("course") => course_id.clone(),
        Some("material") => material_id.clone(),
        _ => None,
    });

    let pre_hydrated_context = if pre_hydrated_sections.is_empty() {
        None
    } else {
        Some(pre_hydrated_sections.join("\n\n"))
    };

    let max_hint_level = if manifest.id == "socratic-coach" {
        SOCRATIC_MAX_HINT_LEVEL
    } else {
        0
    };

    let state = AgentSessionState {
        phase: initial_phase,
        hint_level: 0,
        max_hint_level,
        turn_count: 0,
        probe_count: 0,
        completed: false,
        reveal_unlocked: false,
        out_lang,
        course_id,
        question_id,
        kp_id: kp_id.clone(),
        mistake_id: mistake_id.clone(),
        target_title: target_title.clone(),
        target_prompt_text,
        learner_draft,
        selected_text,
        flawed_rule,
        invariant_rule,
        mistake_error_type,
        mistake_resolved,
        verified_by_attempt_id,
        defense_mode,
        transfer_context,
        private_answer_key,
        private_explanation,
        private_rubric,
        private_ground_truth,
        pre_hydrated_context,
        tool_calls_used: 0,
        tool_events: Vec::new(),
        summary: None,
        epistemic_mode: input.epistemic_mode,
    };

    let create_input = CreateTutorSessionInput {
        title: target_title,
        scope_type: final_scope_type,
        scope_id: final_scope_id,
        paper_project_id: None,
        material_id,
        kp_id,
        mistake_id,
        artifact_id: None,
        provider_id: input.provider_id.clone(),
        model_id: input.model_id.clone(),
    };

    Ok(HydratedInit {
        create_input,
        state,
    })
}

fn split_rendered_prompt(rendered: &str) -> (String, String) {
    let cleaned = rendered.trim().strip_prefix("<!-- SYSTEM -->").unwrap_or(rendered);
    if let Some((sys, usr)) = cleaned.split_once("<!-- USER -->") {
        (sys.trim().to_string(), usr.trim().to_string())
    } else {
        (cleaned.trim().to_string(), String::new())
    }
}

fn render_agent_prompts(
    manifest: &AgentManifest,
    state: &AgentSessionState,
    latest_learner_input: Option<&str>,
    live_variant_status: Option<&str>,
) -> AppResult<(String, String)> {
    // Keep `pre_hydrated` strictly session-static so `messages[0]` (System) preserves a
    // byte-identical KV-cache prefix across every turn of the session.
    let mut pre_hydrated = state.pre_hydrated_context.clone().unwrap_or_default();

    let mut entity_lines = Vec::new();
    if let Some(ref kp_id) = state.kp_id {
        entity_lines.push(format!("- kp_id: `{kp_id}`"));
    }
    if let Some(ref qid) = state.question_id {
        entity_lines.push(format!("- question_id: `{qid}`"));
    }
    if let Some(ref mid) = state.mistake_id {
        entity_lines.push(format!("- mistake_id: `{mid}`"));
    }
    if let Some(ref cid) = state.course_id {
        entity_lines.push(format!("- course_id: `{cid}`"));
    }
    if !entity_lines.is_empty() {
        if !pre_hydrated.is_empty() {
            pre_hydrated.push_str("\n\n");
        }
        pre_hydrated.push_str("### Exact Entity IDs For Tool Calls\n");
        pre_hydrated.push_str(&entity_lines.join("\n"));
    }

    let mut dynamic_user_blocks: Vec<String> = Vec::new();

    if manifest.id == "socratic-coach" {
        let mut private_ref = Vec::new();
        if let Some(ref ans) = state.private_answer_key {
            private_ref.push(format!(
                "Private Answer Key (NEVER leak while reveal_unlocked=false): {ans}"
            ));
        }
        if let Some(ref rubric) = state.private_rubric {
            private_ref.push(format!("Private Rubric: {rubric}"));
        }
        if let Some(ref expl) = state.private_explanation {
            private_ref.push(format!("Private Explanation: {expl}"));
        }
        if !private_ref.is_empty() {
            if !pre_hydrated.is_empty() {
                pre_hydrated.push_str("\n\n");
            }
            pre_hydrated.push_str("### Private Server-Side Reference (For Diagnosis Only)\n");
            pre_hydrated.push_str(&private_ref.join("\n"));
        }

        dynamic_user_blocks.push(format!(
            "### Current Session State\n- Phase: `{}`\n- Hints Used Tier: `{}/{}`\n- Learner Attempts: `{}`\n- Reveal Unlocked: `{}`",
            state.phase, state.hint_level, state.max_hint_level, state.turn_count, state.reveal_unlocked
        ));
        if state.reveal_unlocked {
            dynamic_user_blocks.push(
                "### Runtime Hint-Ladder Guardrail [REVEAL UNLOCKED — L4]\n\
                 The learner has progressed through the hint ladder and explicitly unlocked the targeted reveal. \
                 Explain the blocked step clearly, connect it to the invariant rule, invite the learner to verify the remaining step, \
                 and call `log_scaffolding_session` (plus `queue_variant_drill` if `hints_used >= 2`)."
                    .to_string(),
            );
        } else {
            dynamic_user_blocks.push(format!(
                "### Runtime Hint-Ladder Guardrail [STRICT ANTI-SPOILER ACTIVE — Tier L{}/{}]\n\
                 `reveal_unlocked` is FALSE. You MUST NOT reveal the final answer, final numerical/symbolic result, \
                 or full derivation. Follow phase `{}` strictly and ask ONE focused guiding question.",
                state.hint_level, state.max_hint_level, state.phase
            ));
        }
    } else if manifest.id == "feynman-examiner" {
        let phase_directive = match state.phase.as_str() {
            "elicit_explanation" => {
                if state.defense_mode {
                    "Phase is `elicit_explanation` [TRANSFER DEFENSE MODE]: Invite the learner to present their cross-KP transfer modeling and 'Spot the Flaw' diagnosis without leaking the hidden answer key."
                } else {
                    "Phase is `elicit_explanation`: warmly invite the learner to explain the target knowledge point in plain language without leaking textbook text."
                }
            }
            "probe_mechanism" => {
                if state.defense_mode {
                    "Phase is `probe_mechanism` [TRANSFER DEFENSE MODE]: Probe why they chose those specific knowledge points, test their flaw localization, and challenge any hand-waved causal step."
                } else {
                    "Phase is `probe_mechanism`: act as a curious peer and ask ONE sharp follow-up question probing a mechanism or skipped causal link. NEVER leak ground-truth text."
                }
            }
            "stress_test_edge_case" => {
                "Phase is `stress_test_edge_case`: pose ONE focused edge case, boundary condition, or counterexample test without leaking the answer."
            }
            "rubric_audit" => {
                if state.defense_mode {
                    "Phase is `rubric_audit` [TRANSFER DEFENSE MODE]: Perform the rubric audit on the learner's transfer & Spot-the-Flaw defense NOW. \
                     Call `record_teachback_evidence` with `source_kind: \"transfer\"` and calibrated score/transfer_score; call `create_gap_flashcards` for any gaps; \
                     call `create_mistake_record` if a clear misconception surfaced. Then deliver the structured debrief with verbatim [[cite:<chunkId>|p.<page>]] citations."
                } else {
                    "Phase is `rubric_audit`: perform the hidden rubric audit against the pre-hydrated ground-truth chunks NOW. \
                     Call `record_teachback_evidence` with calibrated score/sub-scores; call `create_gap_flashcards` for any gaps; \
                     call `create_mistake_record` if a clear misconception surfaced. Then deliver the structured debrief with verbatim [[cite:<chunkId>|p.<page>]] citations."
                }
            }
            "debrief" => {
                if state.defense_mode {
                    "Phase is `debrief` [TRANSFER DEFENSE MODE]: The transfer defense rubric audit and evidence have ALREADY been recorded. \
                     Do NOT call `record_teachback_evidence` again. Synthesize any remaining rubric gaps, counterexample takeaways, or created flashcards, \
                     and answer the learner's follow-up questions with verbatim [[cite:<chunkId>|p.<page>]] citations."
                } else {
                    "Phase is `debrief`: The rubric audit and teach-back evidence have ALREADY been recorded. \
                     Do NOT call `record_teachback_evidence` again. Synthesize any remaining rubric gaps or created flashcards, \
                     and answer the learner's follow-up questions with verbatim [[cite:<chunkId>|p.<page>]] citations."
                }
            }
            _ => "Follow the dual-role examination protocol.",
        };
        dynamic_user_blocks.push(format!(
            "### Current Examination State\n- Phase: `{}`\n- Probing Rounds Completed: `{}`\n- Turn Count: `{}`\n- Defense Mode: `{}`",
            state.phase, state.probe_count, state.turn_count, state.defense_mode
        ));
        dynamic_user_blocks.push(format!("### Runtime Phase Directive\n{phase_directive}"));
    } else if manifest.id == "misconception-diagnostician" {
        let mut private_ref = Vec::new();
        if let Some(ref ans) = state.private_answer_key {
            private_ref.push(format!(
                "Private Answer Key (strictly server-side for diagnosis — NEVER dump verbatim during elicit_reasoning): {ans}"
            ));
        }
        if let Some(ref rubric) = state.private_rubric {
            private_ref.push(format!("Private Rubric: {rubric}"));
        }
        if let Some(ref expl) = state.private_explanation {
            private_ref.push(format!("Private Explanation: {expl}"));
        }
        if !private_ref.is_empty() {
            if !pre_hydrated.is_empty() {
                pre_hydrated.push_str("\n\n");
            }
            pre_hydrated
                .push_str("### Private Server-Side Reference (For Clinical Diagnosis Only)\n");
            pre_hydrated.push_str(&private_ref.join("\n"));
        }

        let phase_directive = match state.phase.as_str() {
            "elicit_reasoning" => {
                "Phase is `elicit_reasoning`: Warmly ask ONE clinical question inviting the learner to reconstruct the step or assumption behind their wrong answer. DO NOT reveal the private answer key or lecture the solution yet."
            }
            "diagnose_root_cause" => {
                "Phase is `diagnose_root_cause`: Call `list_past_mistakes_for_kp` (when `kp_id` is available) to detect recurring patterns, distill the exact `error_type`, `flawed_rule`, and `invariant_rule`, and call `update_mistake_root_cause` immediately."
            }
            "trace_prereq" => {
                "Phase is `trace_prereq`: Inspect the prerequisite chain mastery (calling `get_kp_mastery_and_prereqs` or `rag_search_scope` if helpful) to identify whether an upstream weak prerequisite explains the breakdown, and verify the learner's foundation."
            }
            "refutation_repair" => {
                "Phase is `refutation_repair`: Deliver a crisp Refutation-Text repair (validate intuition -> counterexample/boundary breakdown -> grounded `invariant_rule` with [[cite:<chunkId>|p.<page>]]). Call `update_mistake_root_cause` if rules were refined, and optionally `create_gap_flashcards`."
            }
            "gate_with_variant" => {
                "Phase is `gate_with_variant`: Enforce the deterministic Variant-Pass Resolution Guard. Only call `resolve_mistake_guarded` if a real passing linked `mistake_variant` attempt_id exists; otherwise call `queue_variant_drill` and tell the learner to pass a linked variant before resolution unlocks."
            }
            "conclude" => {
                "Phase is `conclude`: Deliver a concise clinical debrief summarizing the repaired `flawed_rule` -> `invariant_rule`, prerequisite findings, and verified resolution status."
            }
            _ => "Follow the clinical refutation diagnosis protocol.",
        };

        let mut state_lines = vec![
            "### Current Diagnostic State".to_string(),
            format!("- Phase: `{}`", state.phase),
            format!("- Turns Completed: `{}`", state.turn_count),
            format!("- Mistake Resolved: `{}`", state.mistake_resolved),
        ];
        if let Some(ref fr) = state.flawed_rule {
            state_lines.push(format!("- Diagnosed Flawed Rule: {fr}"));
        }
        if let Some(ref ir) = state.invariant_rule {
            state_lines.push(format!("- Repaired Invariant Rule: {ir}"));
        }
        dynamic_user_blocks.push(state_lines.join("\n"));
        dynamic_user_blocks.push(format!("### Runtime Phase Directive\n{phase_directive}"));

        if let Some(variant_status) = live_variant_status.map(str::trim).filter(|s| !s.is_empty()) {
            dynamic_user_blocks.push(format!(
                "### Live Variant Verification Gate Status\n{variant_status}"
            ));
        }
    } else {
        dynamic_user_blocks.push(format!(
            "### Current Session State\n- Phase: `{}`\n- Turn Count: `{}`",
            state.phase, state.turn_count
        ));
    }

    if let Some(ep_mode) = state.epistemic_mode {
        dynamic_user_blocks.push(build_epistemic_contract_block(ep_mode, &state.out_lang));
    }

    let ctx = if manifest.id == "socratic-coach" {
        json!({
            "state": serde_json::Value::Null,
            "preHydratedContext": pre_hydrated,
            "targetQuestion": state.target_prompt_text,
            "learnerInput": latest_learner_input,
        })
    } else if manifest.id == "misconception-diagnostician" {
        json!({
            "state": serde_json::Value::Null,
            "preHydratedContext": pre_hydrated,
            "targetMistake": state.target_prompt_text,
            "learnerInput": latest_learner_input,
        })
    } else {
        json!({
            "state": if state.defense_mode {
                json!({ "defense_mode": true })
            } else {
                serde_json::Value::Null
            },
            "preHydratedContext": pre_hydrated,
            "targetKnowledgePoint": if state.defense_mode {
                state.target_prompt_text.as_deref().or(state.target_title.as_deref())
            } else {
                state.target_title.as_deref()
            },
            "transferContext": if state.defense_mode {
                state.transfer_context.as_deref()
            } else {
                None
            },
            "learnerInput": latest_learner_input,
        })
    };

    let rendered = manifest.render_prompt(&state.out_lang, &ctx)?;
    let (mut sys, base_usr) = split_rendered_prompt(&rendered);
    if state.defense_mode {
        sys = sys
            .replace(
                "\n\n## Current Examination State\n- Phase: `elicit_explanation`\n- Probing Rounds Completed: `0`",
                "",
            )
            .replace(
                "\n\n## 当前费曼考核状态\n- 当前阶段：`elicit_explanation`\n- 已探测轮次：`0`",
                "",
            );
    }
    if !base_usr.is_empty() {
        dynamic_user_blocks.push(base_usr);
    }
    Ok((sys, dynamic_user_blocks.join("\n\n")))
}

fn effective_role_for_turn(manifest: &AgentManifest, session_state: &AgentSessionState) -> ModelRole {
    let should_escalate = match manifest.id.as_str() {
        "socratic-coach" => matches!(
            session_state.phase.as_str(),
            "hint_tier_4" | "verify_transfer"
        ),
        "feynman-examiner" => {
            session_state.defense_mode || session_state.phase.as_str() == "rubric_audit"
        }
        "misconception-diagnostician" => matches!(
            session_state.phase.as_str(),
            "diagnose_root_cause" | "refutation_repair"
        ),
        _ => false,
    };
    if should_escalate {
        manifest.escalation_role.unwrap_or(manifest.default_role)
    } else {
        manifest.default_role
    }
}

type ResolvedAgentProvider = (String, String, ModelRole, Arc<dyn ChatProvider>, u32, bool);

fn resolve_agent_provider(
    state: &Arc<AppState>,
    session: &TutorSession,
    manifest: &AgentManifest,
    session_state: &AgentSessionState,
) -> AppResult<ResolvedAgentProvider> {
    let conn = state.db_read()?;
    let role = effective_role_for_turn(manifest, session_state);

    let explicit_provider = normalize_opt(session.provider_id.as_deref());
    let explicit_model = normalize_opt(session.model_id.as_deref());

    let (provider_id, model, actual_role, cfg, caps) = match (explicit_provider, explicit_model) {
        (Some(pid), Some(mid)) => {
            let cfg = providers::get_provider_config(&conn, state.secrets.as_ref(), &pid)?;
            let caps = providers::load_model_caps_map(&conn, &pid)?;
            (pid, mid, role, cfg, caps)
        }
        _ => {
            let target = match resolve_role_target(&conn, state.secrets.as_ref(), role) {
                Ok(t) => t,
                Err(_) if role != ModelRole::Main => {
                    resolve_role_target(&conn, state.secrets.as_ref(), ModelRole::Main)?
                }
                Err(e) => return Err(e),
            };
            (
                target.config.id.clone(),
                target.model,
                target.role,
                target.config,
                target.model_caps,
            )
        }
    };
    let provider = state.llm.provider_for(&cfg, caps);
    let model_caps = provider.capabilities(&model);
    let effective_cw = providers::effective_context_window(&model_caps, &model);
    Ok((provider_id, model, actual_role, provider, effective_cw, semantic::enabled(&cfg)))
}

fn summarize_tool_event(
    tool_name: &str,
    structured: Option<&serde_json::Value>,
    out_lang: &str,
    is_error: bool,
    raw_content: &str,
) -> String {
    let is_zh = out_lang.to_ascii_lowercase().starts_with("zh");
    if is_error {
        if tool_name == "resolve_mistake_guarded"
            && raw_content.contains("variant_verification_required")
        {
            return if is_zh {
                "变式验证门控拦截：需先通过关联变式题作答才允许结案".to_string()
            } else {
                "Variant verification required before resolving mistake".to_string()
            };
        }
        let brief: String = raw_content.chars().take(80).collect();
        return if is_zh {
            format!("{tool_name} 执行受阻：{brief}")
        } else {
            format!("{tool_name} failed: {brief}")
        };
    }

    match tool_name {
        "get_kp_mastery_and_prereqs" => {
            let pct = structured
                .and_then(|v| v.get("masteryPct"))
                .and_then(|v| v.as_i64());
            match (is_zh, pct) {
                (true, Some(p)) => format!("已读取前置知识与掌握度（{p}%）"),
                (false, Some(p)) => format!("Checked mastery & prerequisites ({p}%)"),
                (true, None) => "已读取前置知识与掌握度".to_string(),
                (false, None) => "Checked KP mastery & prerequisites".to_string(),
            }
        }
        "get_kp_ground_truth_chunks" => {
            let count = structured
                .and_then(|v| v.get("chunks"))
                .and_then(|v| v.as_array())
                .map(|a| a.len())
                .unwrap_or(0);
            if is_zh {
                format!("已核对 {count} 条教材真值分块")
            } else {
                format!("Verified {count} ground-truth source chunk(s)")
            }
        }
        "rag_search_scope" => {
            let count = structured
                .and_then(|v| v.get("hits"))
                .and_then(|v| v.as_array())
                .map(|a| a.len())
                .unwrap_or(0);
            if is_zh {
                format!("已检索 {count} 条课程资料片段")
            } else {
                format!("Searched {count} course material chunk(s)")
            }
        }
        "log_scaffolding_session" => {
            if structured
                .and_then(|v| v.get("logged"))
                .and_then(|v| v.as_bool())
                == Some(false)
            {
                return if is_zh {
                    "已完成脚手架引导（当前资料暂无关联知识点，未写入掌握度记录）"
                        .to_string()
                } else {
                    "Completed scaffolding session (no linked KP yet; skipped mastery write)"
                        .to_string()
                };
            }
            let pct = structured
                .and_then(|v| v.get("updatedMasteryPct"))
                .and_then(|v| v.as_i64());
            match (is_zh, pct) {
                (true, Some(p)) => format!("已记录脚手架学习证据（最新掌握度 {p}%）"),
                (false, Some(p)) => format!("Logged scaffolding evidence (mastery {p}%)"),
                (true, None) => "已记录脚手架学习证据".to_string(),
                (false, None) => "Logged scaffolding evidence".to_string(),
            }
        }
        "queue_variant_drill" => {
            if is_zh {
                "已安排变式迁移巩固练习".to_string()
            } else {
                "Queued follow-up variant drill".to_string()
            }
        }
        "record_teachback_evidence" => {
            let pct = structured
                .and_then(|v| v.get("updatedMasteryPct"))
                .and_then(|v| v.as_i64());
            let is_transfer = structured
                .and_then(|v| v.get("sourceKind"))
                .and_then(|v| v.as_str())
                == Some("transfer");
            match (is_zh, is_transfer, pct) {
                (true, true, Some(p)) => format!("已记录跨知识点迁移答辩证据（最新掌握度 {p}%）"),
                (false, true, Some(p)) => format!("Recorded transfer defense evidence (mastery {p}%)"),
                (true, true, None) => "已记录跨知识点迁移答辩证据".to_string(),
                (false, true, None) => "Recorded transfer defense evidence".to_string(),
                (true, false, Some(p)) => format!("已记录费曼互教证据（最新掌握度 {p}%）"),
                (false, false, Some(p)) => format!("Recorded teach-back evidence (mastery {p}%)"),
                (true, false, None) => "已记录费曼互教证据".to_string(),
                (false, false, None) => "Recorded teach-back evidence".to_string(),
            }
        }
        "create_gap_flashcards" => {
            let count = structured
                .and_then(|v| v.get("createdCount"))
                .and_then(|v| v.as_u64())
                .unwrap_or(0);
            if is_zh {
                format!("已生成 {count} 张补盲闪卡")
            } else {
                format!("Created {count} gap flashcard(s)")
            }
        }
        "create_mistake_record" => {
            if is_zh {
                "已记录迷思概念错题档案".to_string()
            } else {
                "Created mistake record".to_string()
            }
        }
        "list_past_mistakes_for_kp" => {
            let count = structured
                .and_then(|v| v.get("totalReturned"))
                .and_then(|v| v.as_u64())
                .unwrap_or(0);
            if is_zh {
                format!("已检索同知识点历史错题（{count} 条）")
            } else {
                format!("Checked {count} past mistake(s) on same KP")
            }
        }
        "update_mistake_root_cause" => {
            if is_zh {
                "已更新错因根因与不变规律".to_string()
            } else {
                "Saved flawed-rule & invariant-rule diagnosis".to_string()
            }
        }
        "resolve_mistake_guarded" => {
            if is_zh {
                "变式验证通过：错题已受保护结案".to_string()
            } else {
                "Variant pass verified: mistake resolved".to_string()
            }
        }
        "recall_agent_memories" => {
            let count = structured
                .and_then(|v| v.get("count"))
                .and_then(|v| v.as_u64())
                .unwrap_or(0);
            if is_zh {
                format!("已检索跨会话记忆（{count} 条）")
            } else {
                format!("Recalled {count} scoped agent memor(ies)")
            }
        }
        "save_agent_memory" => {
            if is_zh {
                "已保存跨会话学习记忆".to_string()
            } else {
                "Saved cross-session agent memory".to_string()
            }
        }
        _ => {
            if is_zh {
                format!("已调用工具 {tool_name}")
            } else {
                format!("Executed {tool_name}")
            }
        }
    }
}

fn advance_state_before_turn(
    manifest: &AgentManifest,
    state: &mut AgentSessionState,
    request_reveal: bool,
    finish_audit: bool,
) {
    state.turn_count = state.turn_count.saturating_add(1);

    if manifest.id == "socratic-coach" {
        if request_reveal
            && (state.hint_level >= SOCRATIC_REVEAL_UNLOCK_MIN_HINTS
                || state.turn_count > SOCRATIC_REVEAL_UNLOCK_MIN_HINTS)
        {
            state.reveal_unlocked = true;
            state.hint_level = SOCRATIC_MAX_HINT_LEVEL;
            state.phase = "hint_tier_4".to_string();
        } else if !state.completed {
            let next_level = (state.hint_level + 1).min(SOCRATIC_MAX_HINT_LEVEL);
            state.hint_level = next_level;
            state.phase = match next_level {
                0 => "diagnose".to_string(),
                1 => "hint_tier_1".to_string(),
                2 => "hint_tier_2".to_string(),
                3 => "hint_tier_3".to_string(),
                _ => "hint_tier_4".to_string(),
            };
        }
    } else if manifest.id == "feynman-examiner" && !state.completed {
        if finish_audit {
            state.phase = "rubric_audit".to_string();
        } else {
            state.phase = match state.phase.as_str() {
                "elicit_explanation" => {
                    state.probe_count = 1;
                    "probe_mechanism".to_string()
                }
                "probe_mechanism" if state.probe_count < 2 => {
                    state.probe_count += 1;
                    "probe_mechanism".to_string()
                }
                "probe_mechanism" => {
                    state.probe_count += 1;
                    "stress_test_edge_case".to_string()
                }
                "stress_test_edge_case" => "rubric_audit".to_string(),
                other => other.to_string(),
            };
        }
    } else if manifest.id == "misconception-diagnostician" && !state.completed {
        if finish_audit {
            state.phase = "gate_with_variant".to_string();
        } else {
            state.phase = match state.phase.as_str() {
                "elicit_reasoning" => "diagnose_root_cause".to_string(),
                "diagnose_root_cause" => "trace_prereq".to_string(),
                "trace_prereq" => "refutation_repair".to_string(),
                "refutation_repair" => "gate_with_variant".to_string(),
                other => other.to_string(),
            };
        }
    }
}

fn truncate_preview(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

// A provider may assign different call IDs when retrying a failed turn. Scope
// receipts to the learner's input, turn, tool and target, in invocation order.
struct TurnWrites {
    turn: String,
    counts: HashMap<String, usize>,
}

impl TurnWrites {
    fn new(turn: u32, input: Option<&str>) -> Self {
        let digest = Sha256::digest(input.unwrap_or_default().trim().as_bytes());
        Self {
            turn: format!("{turn}:{digest:x}"),
            counts: HashMap::new(),
        }
    }

    async fn dispatch(
        &mut self,
        registry: &ToolRegistry,
        allowed: &[String],
        call: &ToolCall,
        ctx: &ToolContext,
    ) -> AppResult<ToolOutput> {
        let name = call.name.trim();
        let Some(session) = ctx.session_id.as_deref().filter(|_| {
            allowed.iter().any(|entry| entry.trim() == name)
                && registry.get(name).is_some_and(|tool| tool.access() == ToolAccess::MutateState)
        }) else {
            return registry.dispatch_allowed(allowed, call, ctx).await;
        };
        let args = serde_json::from_str::<serde_json::Value>(&call.arguments_json).unwrap_or_default();
        let target = ["kp_id", "kpId", "question_id", "questionId", "mistake_id", "mistakeId"]
            .iter()
            .filter_map(|key| args.get(key)?.as_str())
            .collect::<Vec<_>>();
        let scope = serde_json::to_string(&(name, target))?;
        let index = self.counts.entry(scope.clone()).or_default();
        *index += 1;
        let key = format!("{}:{scope}:{index}", self.turn);
        let saved: Option<String> = ctx.state.db_write()?
            .query_row(
                "SELECT result_json FROM tutor_write_receipt WHERE session_id = ?1 AND action_key = ?2",
                (session, &key),
                |r| r.get(0),
            ).optional()?;
        if let Some(raw) = saved {
            return Ok(serde_json::from_str(&raw)?);
        }
        let output = registry.dispatch_allowed(allowed, call, ctx).await?;
        if !output.is_error {
            ctx.state.db_write()?.execute(
                "INSERT INTO tutor_write_receipt(session_id, action_key, result_json) VALUES (?1, ?2, ?3)",
                (session, &key, serde_json::to_string(&output)?),
            )?;
        }
        Ok(output)
    }
}

// Prose, including a retrieved passage itself, can contain arbitrary citation
// markers. Only accept the identifiers supplied by the read tool's typed rows.
fn record_tool_chunks(ids: &mut Vec<String>, tool: &str, output: &ToolOutput) {
    if output.is_error {
        return;
    }
    let field = match tool {
        "rag_search_scope" => "hits",
        "get_kp_ground_truth_chunks" | "fetch_chunks_by_id" => "chunks",
        _ => return,
    };
    if let Some(rows) = output.structured.as_ref().and_then(|v| v[field].as_array()) {
        ids.extend(rows.iter().filter_map(|row| {
            let id = row["chunkId"].as_str()?.trim();
            (!id.is_empty()).then(|| id.to_owned())
        }));
    }
}

// Recheck the current question/KP links and course boundary at commit time.
// This also covers a pre-hydrated Feynman session with no retrieval tool calls.
fn allowed_agent_chunks(
    conn: &Connection,
    row: &StoredAgentSessionRow,
    state: &AgentSessionState,
    tool_ids: &[String],
) -> AppResult<Vec<String>> {
    let session = &row.session;
    let mut stmt = conn.prepare(
        "WITH sources(id, course_id) AS (
             SELECT kpc.chunk_id, kp.course_id
             FROM knowledge_point kp
             JOIN knowledge_point_chunk kpc ON kpc.kp_id = kp.id
             LEFT JOIN material km ON km.id = kp.material_id
             WHERE kp.deleted_at IS NULL AND (kp.material_id IS NULL OR km.deleted_at IS NULL)
               AND kp.id IN (
                   SELECT ?1 UNION ALL
                   SELECT qk.kp_id FROM question_kp qk
                   JOIN question q ON q.id = qk.question_id AND q.deleted_at IS NULL
                   WHERE q.id = ?2 AND q.course_id = ?3
               )
             UNION ALL SELECT value, NULL FROM json_each(?4)
         )
         SELECT DISTINCT ch.id FROM sources src
         JOIN chunk ch ON ch.id = src.id
         JOIN material m ON m.id = ch.material_id AND m.deleted_at IS NULL
         JOIN course c ON c.id = m.course_id AND c.deleted_at IS NULL
         WHERE (src.course_id IS NULL OR src.course_id = c.id)
           AND (?3 IS NULL OR c.id = ?3)
           AND (?5 != 'course' OR c.id = ?6)
           AND (?5 != 'material' OR m.id = ?6)
           AND (?5 != 'plan' OR EXISTS (
               SELECT 1 FROM study_plan p WHERE p.id = ?6 AND p.deleted_at IS NULL
                 AND (EXISTS (SELECT 1 FROM plan_material pm WHERE pm.plan_id = p.id AND pm.material_id = m.id)
                   OR (p.course_id = c.id AND NOT EXISTS (SELECT 1 FROM plan_material pm WHERE pm.plan_id = p.id)))
           ))",
    )?;
    let question = state
        .question_id
        .as_deref()
        .filter(|_| row.agent_id != "feynman-examiner");
    let ids = stmt.query_map(
        rusqlite::params![
            state.kp_id,
            question,
            state.course_id,
            serde_json::to_string(tool_ids)?,
            session.scope_type,
            session.scope_id,
        ],
        |r| r.get(0),
    )?;
    Ok(ids.collect::<rusqlite::Result<_>>()?)
}

#[allow(clippy::too_many_arguments)]
async fn execute_agent_llm_turn(
    state: &Arc<AppState>,
    lease: &crate::state::WorkspaceLease,
    row: &StoredAgentSessionRow,
    manifest: &AgentManifest,
    session_state: &mut AgentSessionState,
    latest_learner_input: Option<&str>,
    is_opening: bool,
    on_stream: Option<AgentStreamEmitter>,
) -> AppResult<AgentSessionSnapshot> {
    let emit_live = |ev: AgentLoopLiveEvent| {
        if let Some(ref cb) = on_stream {
            cb(AgentStreamPayload {
                session_id: Some(row.session.id.clone()),
                task_id: None,
                step_id: None,
                agent_id: manifest.id.clone(),
                event: ev,
            });
        }
    };
    let turn_user_ts = now_iso();
    let (provider_id, model, actual_role, provider, effective_cw, verify_sources) =
        resolve_agent_provider(state, &row.session, manifest, session_state)?;

    let cw_usize = (effective_cw as usize).max(512);
    let memories_char_budget = (((cw_usize * 6) / 100) * 3).clamp(300, 2_400);
    let tool_output_token_cap = ((cw_usize * 15) / 100).clamp(64, 8_000);

    let (prior_visible, live_variant_status, scoped_memories_block, used_memory_ids) = {
        let conn = state.db_read()?;
        let visible = agent_messages_list_visible(&conn, &row.session.id)?;
        let variant_status = if manifest.id == "misconception-diagnostician" {
            if let Some(ref mid) = session_state.mistake_id {
                hydrate_mistake_variant_attempts_block(&conn, mid)?
            } else {
                None
            }
        } else {
            None
        };
        let (mem_block, mem_ids) = crate::tutor::memory::select_memories_for_prompt(
            &conn,
            &row.session.scope_type,
            row.session.scope_id.as_deref().unwrap_or(""),
            memories_char_budget,
        )
        .unwrap_or_default();
        (visible, variant_status, mem_block, mem_ids)
    };
    if !used_memory_ids.is_empty()
        && let Ok(wconn) = state.db_write()
    {
        let _ = crate::tutor::memory::touch_memory_access_counts(&wconn, &used_memory_ids);
    }

    let (system_prompt, mut rendered_user_section) = render_agent_prompts(
        manifest,
        session_state,
        latest_learner_input,
        live_variant_status.as_deref(),
    )?;
    if !scoped_memories_block.trim().is_empty() {
        rendered_user_section = format!(
            "<scoped_agent_memories>\n{}\n</scoped_agent_memories>\n\n{}",
            scoped_memories_block.trim(),
            rendered_user_section
        );
    }

    let fixed_tokens = estimate_tokens(&system_prompt)
        .saturating_add(estimate_tokens(&rendered_user_section))
        .saturating_add(2048.min(cw_usize / 4));
    let remaining_for_history = cw_usize.saturating_sub(fixed_tokens).max(64);
    let history_token_budget = ((cw_usize * 35) / 100)
        .min(remaining_for_history)
        .clamp(64, 48_000);
    let per_history_msg_cap = (history_token_budget / 2).max(48);

    let mut messages: Vec<ToolChatMessage> = Vec::new();
    messages.push(ToolChatMessage::system(system_prompt));

    if is_opening {
        let persona_opening = if manifest.id == "socratic-coach" {
            if session_state.out_lang.starts_with("zh") {
                "请先简短肯定我的准备情况，不要剧透答案，直接提出 1 个最关键的诊断性引导问题开始。".to_string()
            } else {
                "Start our Socratic session cleanly without spoiling the answer: ask 1 focused diagnostic question.".to_string()
            }
        } else if manifest.id == "misconception-diagnostician" {
            if session_state.out_lang.starts_with("zh") {
                "请不要直接讲标准答案，温和地向我提出 1 个诊断问题，帮我还原当时犯错的推理步骤与假设。".to_string()
            } else {
                "Without giving away the answer key, ask me 1 concise clinical question to help reconstruct the reasoning step behind my wrong answer.".to_string()
            }
        } else if session_state.defense_mode {
            if session_state.out_lang.starts_with("zh") {
                "请以严谨考官身份开启跨知识点迁移与找错答辩，邀请我先陈述我识别出的核心知识点与漏洞定位。".to_string()
            } else {
                "Open our cross-KP transfer & Spot-the-Flaw defense: invite me to state which concepts apply and where the subtle flaw lies.".to_string()
            }
        } else if session_state.out_lang.starts_with("zh") {
            "请以好奇同伴的身份简短开场，邀请我用通俗语言从零讲解该知识点。".to_string()
        } else {
            "Open the Feynman teach-back warmly as a curious peer and invite me to explain the target knowledge point in plain language.".to_string()
        };
        let user_ctx = rendered_user_section.trim();
        let opening_prompt = if user_ctx.is_empty() {
            persona_opening
        } else {
            format!("{user_ctx}\n\n{persona_opening}")
        };
        messages.push(ToolChatMessage::user(opening_prompt));
    } else {
        messages.extend(select_budgeted_prior_history(
            &prior_visible,
            history_token_budget,
            per_history_msg_cap,
        ));
        let current_user_msg = if rendered_user_section.trim().is_empty() {
            latest_learner_input.unwrap_or("").to_string()
        } else {
            rendered_user_section
        };
        messages.push(ToolChatMessage::user(current_user_msg));
    }

    let tool_registry = ToolRegistry::with_learning_tools();
    let mut writes = TurnWrites::new(session_state.turn_count, latest_learner_input);
    let allowed_tool_defs = tool_registry.tool_defs_for_allowlist(&manifest.allowed_tools);
    let tool_ctx = ToolContext {
        state: Arc::clone(state),
        scope_kind: row.session.scope_type.clone(),
        scope_id: row.session.scope_id.clone().unwrap_or_default(),
        session_id: Some(row.session.id.clone()),
        task_id: None,
        agent_id: manifest.id.clone(),
    };

    let cancel = lease.cancel_token();
    let generation = lease.generation();
    let mut total_usage = Usage::default();
    let mut final_text = String::new();
    let mut last_non_empty_assistant_text = String::new();
    let mut logged_scaffolding = false;
    let mut recorded_teachback = false;
    let mut resolved_mistake_verified = false;
    let mut queued_variant_in_turn = false;
    let mut debrief_highlights: Vec<String> = Vec::new();
    let mut turn_tool_summaries: Vec<String> = Vec::new();
    let mut observed_tool_outputs: Vec<String> = Vec::new();
    let mut tool_chunk_ids = Vec::new();
    let mut inserted_internal_msg_ids: Vec<String> = Vec::new();

    // Visible assistant turns already include their internal tool rounds.
    let mut remaining_tokens =
        prior_visible
            .iter()
            .fold(manifest.budgets.max_total_tokens, |left, msg| {
                left.saturating_sub(msg.token_in)
                    .saturating_sub(msg.token_out)
            });
    for round in 0..=MAX_TOOL_ROUNDS_PER_TURN {
        let turn = (round + 1) as u32;
        let remaining_budget = manifest
            .budgets
            .max_tool_calls
            .saturating_sub(session_state.tool_calls_used);
        let allow_tools_this_round =
            round < MAX_TOOL_ROUNDS_PER_TURN && remaining_budget > 0 && !allowed_tool_defs.is_empty();

        let mut req = ToolCompletionRequest {
            model: model.clone(),
            messages: messages.clone(),
            tools: if allow_tools_this_round {
                allowed_tool_defs.clone()
            } else {
                Vec::new()
            },
            tool_choice: if allow_tools_this_round {
                ToolChoice::Auto
            } else {
                ToolChoice::None
            },
            temperature: Some(0.4),
            max_tokens: Some(2048),
        };

        emit_live(AgentLoopLiveEvent::TurnStarted { turn });
        let (stream_tx, mut stream_rx) = tokio::sync::mpsc::unbounded_channel();
        let fwd_stream = async {
            while let Some(ev) = stream_rx.recv().await {
                match ev {
                    ToolStreamEvent::ReasoningDelta(delta) if !delta.is_empty() => {
                        emit_live(AgentLoopLiveEvent::ReasoningDelta { turn, delta });
                    }
                    ToolStreamEvent::TextDelta(delta) if !delta.is_empty() => {
                        emit_live(AgentLoopLiveEvent::TextDelta { turn, delta });
                    }
                    _ => {}
                }
            }
        };
        let request = async {
            let estimated = crate::llm::fit_tool_request(&mut req, effective_cw, remaining_tokens)?;
            let mut reply = state
                .llm
                .stream_with_tools(provider.as_ref(), req, cancel.clone(), stream_tx)
                .await?;
            crate::llm::estimate_tool_response_usage(&mut reply, estimated);
            Ok::<_, AppError>(reply)
        };
        let (stream_res, ()) = tokio::join!(request, fwd_stream);
        let resp = match stream_res {
            Ok(r) => r,
            Err(err) => {
                if !inserted_internal_msg_ids.is_empty()
                    && let Ok(conn) = state.db_write_in_generation(generation)
                {
                    for mid in &inserted_internal_msg_ids {
                        let _ = conn.execute("DELETE FROM tutor_message WHERE id = ?1", [mid]);
                    }
                }
                return Err(err);
            }
        };

        remaining_tokens = remaining_tokens
            .saturating_sub(resp.usage.prompt_tokens)
            .saturating_sub(resp.usage.completion_tokens);
        total_usage.prompt_tokens = total_usage
            .prompt_tokens
            .saturating_add(resp.usage.prompt_tokens);
        total_usage.completion_tokens = total_usage
            .completion_tokens
            .saturating_add(resp.usage.completion_tokens);

        if (resp.usage.prompt_tokens > 0 || resp.usage.completion_tokens > 0)
            && let Ok(conn) = state.db_write_in_generation(generation)
        {
            let _ = providers::record_usage(&conn, &provider_id, &model, actual_role, &resp.usage);
        }

        if let Some(ref content) = resp.content
            && !content.trim().is_empty()
        {
            last_non_empty_assistant_text = content.clone();
        }

        if resp.tool_calls.is_empty() || !allow_tools_this_round {
            final_text = resp.content.unwrap_or_default();
            break;
        }

        let assistant_tool_calls_json =
            serde_json::to_string(&resp.tool_calls).unwrap_or_else(|_| "[]".to_string());
        let internal_ast_id = Uuid::now_v7().to_string();
        let internal_ast_ts = now_iso();
        {
            let conn = state.db_write_in_generation(generation)?;
            agent_message_insert(
                &conn,
                InsertAgentMessageParams {
                    id: &internal_ast_id,
                    session_id: &row.session.id,
                    role: "assistant",
                    content: resp.content.as_deref().unwrap_or(""),
                    citations_json: None,
                    context_snippet: None,
                    token_in: resp.usage.prompt_tokens,
                    token_out: resp.usage.completion_tokens,
                    created_at: &internal_ast_ts,
                    tool_calls_json: Some(&assistant_tool_calls_json),
                    tool_call_id: None,
                    visibility: "internal",
                },
            )?;
        }
        inserted_internal_msg_ids.push(internal_ast_id);
        messages.push(ToolChatMessage::assistant_tool_calls(
            resp.content.unwrap_or_default(),
            resp.tool_calls.clone(),
        ));

        let is_allowed_read_only = |c: &ToolCall| -> bool {
            let name = c.name.trim();
            !name.is_empty()
                && manifest
                    .allowed_tools
                    .iter()
                    .any(|entry| entry.trim() == name)
                && tool_registry
                    .get(name)
                    .is_some_and(|t| t.access() == ToolAccess::ReadOnly)
        };

        let mut call_idx = 0usize;
        while call_idx < resp.tool_calls.len() {
            let mut batch_dispatches: Vec<(&ToolCall, Option<AppResult<ToolOutput>>)> = Vec::new();
            if session_state.tool_calls_used >= manifest.budgets.max_tool_calls {
                let call = &resp.tool_calls[call_idx];
                emit_live(AgentLoopLiveEvent::ToolStarted {
                    turn,
                    call_id: call.id.clone(),
                    tool_name: call.name.clone(),
                    args_preview: truncate_preview(&call.arguments_json, 180),
                });
                batch_dispatches.push((call, None));
                call_idx += 1;
            } else if is_allowed_read_only(&resp.tool_calls[call_idx]) {
                let remaining =
                    (manifest.budgets.max_tool_calls - session_state.tool_calls_used) as usize;
                let mut batch_end = call_idx;
                while batch_end < resp.tool_calls.len()
                    && (batch_end - call_idx) < remaining
                    && is_allowed_read_only(&resp.tool_calls[batch_end])
                {
                    batch_end += 1;
                }
                let batch = &resp.tool_calls[call_idx..batch_end];
                session_state.tool_calls_used = session_state
                    .tool_calls_used
                    .saturating_add(batch.len() as u32);
                for call in batch {
                    emit_live(AgentLoopLiveEvent::ToolStarted {
                        turn,
                        call_id: call.id.clone(),
                        tool_name: call.name.clone(),
                        args_preview: truncate_preview(&call.arguments_json, 180),
                    });
                }
                let futs = batch.iter().map(|call| {
                    tool_registry.dispatch_allowed(&manifest.allowed_tools, call, &tool_ctx)
                });
                let results = futures_util::future::join_all(futs).await;
                for (call, res) in batch.iter().zip(results) {
                    batch_dispatches.push((call, Some(res)));
                }
                call_idx = batch_end;
            } else {
                let call = &resp.tool_calls[call_idx];
                session_state.tool_calls_used = session_state.tool_calls_used.saturating_add(1);
                emit_live(AgentLoopLiveEvent::ToolStarted {
                    turn,
                    call_id: call.id.clone(),
                    tool_name: call.name.clone(),
                    args_preview: truncate_preview(&call.arguments_json, 180),
                });
                let res = writes
                    .dispatch(&tool_registry, &manifest.allowed_tools, call, &tool_ctx)
                    .await;
                batch_dispatches.push((call, Some(res)));
                call_idx += 1;
            }

            for (call, maybe_res) in batch_dispatches {
                let tool_result = match maybe_res {
                    None => {
                        let msg = format!(
                            "Tool call budget exhausted ({}/{})",
                            session_state.tool_calls_used, manifest.budgets.max_tool_calls
                        );
                        let summary = summarize_tool_event(
                            &call.name,
                            None,
                            &session_state.out_lang,
                            true,
                            &msg,
                        );
                        session_state.tool_events.push(AgentToolEvent {
                            tool_name: call.name.clone(),
                            summary: summary.clone(),
                            is_error: true,
                        });
                        emit_live(AgentLoopLiveEvent::ToolFinished {
                            turn,
                            call_id: call.id.clone(),
                            tool_name: call.name.clone(),
                            is_error: true,
                            denied: false,
                            output_preview: summary,
                        });
                        ToolResult {
                            call_id: call.id.clone(),
                            name: call.name.clone(),
                            content: msg,
                            is_error: true,
                        }
                    }
                    Some(Ok(output)) => {
                        let summary = summarize_tool_event(
                            &call.name,
                            output.structured.as_ref(),
                            &session_state.out_lang,
                            output.is_error,
                            &output.content,
                        );
                        if !output.is_error {
                            if call.name == "log_scaffolding_session" {
                                logged_scaffolding = true;
                                debrief_highlights.push(summary.clone());
                            } else if call.name == "record_teachback_evidence" {
                                recorded_teachback = true;
                                debrief_highlights.push(summary.clone());
                            } else if call.name == "update_mistake_root_cause" {
                                if let Some(ref val) = output.structured {
                                    if let Some(et) = val.get("errorType").and_then(|v| v.as_str()) {
                                        session_state.mistake_error_type = Some(et.to_string());
                                    }
                                    if let Some(fr) = val
                                        .get("flawedRule")
                                        .and_then(|v| v.as_str())
                                        .map(str::trim)
                                        .filter(|s| !s.is_empty())
                                    {
                                        session_state.flawed_rule = Some(fr.to_string());
                                    }
                                    if let Some(ir) = val
                                        .get("invariantRule")
                                        .and_then(|v| v.as_str())
                                        .map(str::trim)
                                        .filter(|s| !s.is_empty())
                                    {
                                        session_state.invariant_rule = Some(ir.to_string());
                                    }
                                    // Automatic cross-session memory distillation for misconception-diagnostician
                                    if (session_state.flawed_rule.is_some()
                                        || session_state.invariant_rule.is_some())
                                        && let Ok(conn) = state.db_write_in_generation(generation)
                                    {
                                        let (m_scope, m_scope_id) =
                                            crate::tutor::memory::resolve_memory_scope_for_context(
                                                &conn,
                                                &row.session.scope_type,
                                                row.session.scope_id.as_deref().unwrap_or(""),
                                            );
                                        let mid_key = session_state
                                            .mistake_id
                                            .as_deref()
                                            .unwrap_or(&row.session.id);
                                        let _ = crate::tutor::memory::upsert_agent_memory(
                                            &conn,
                                            crate::tutor::memory::AgentMemoryUpsertInput {
                                                id: None,
                                                scope_kind: m_scope.as_str().to_string(),
                                                scope_id: if m_scope
                                                    == crate::tutor::memory::AgentMemoryScope::Global
                                                {
                                                    None
                                                } else {
                                                    Some(m_scope_id)
                                                },
                                                category: Some("weakness_profile".to_string()),
                                                memory_key: Some(format!("mistake_rule_{mid_key}")),
                                                content: format!(
                                                    "Flawed rule: {} | Invariant rule: {}",
                                                    session_state
                                                        .flawed_rule
                                                        .as_deref()
                                                        .unwrap_or("-"),
                                                    session_state
                                                        .invariant_rule
                                                        .as_deref()
                                                        .unwrap_or("-")
                                                ),
                                                source_agent_id: Some(manifest.id.clone()),
                                                confidence: Some(0.9),
                                                pinned: None,
                                            },
                                        );
                                    }
                                }
                                debrief_highlights.push(summary.clone());
                            } else if call.name == "resolve_mistake_guarded" {
                                resolved_mistake_verified = true;
                                session_state.mistake_resolved = true;
                                if let Some(ref val) = output.structured
                                    && let Some(aid) = val
                                        .get("verifiedByAttemptId")
                                        .and_then(|v| v.as_str())
                                {
                                    session_state.verified_by_attempt_id = Some(aid.to_string());
                                }
                                debrief_highlights.push(summary.clone());
                            } else if call.name == "queue_variant_drill" {
                                queued_variant_in_turn = true;
                                debrief_highlights.push(summary.clone());
                            } else if matches!(
                                call.name.as_str(),
                                "create_gap_flashcards" | "create_mistake_record"
                            ) {
                                debrief_highlights.push(summary.clone());
                            }
                        } else if call.name == "resolve_mistake_guarded" {
                            session_state.mistake_resolved = false;
                            if manifest.id == "misconception-diagnostician" {
                                session_state.phase = "gate_with_variant".to_string();
                            }
                        }
                        session_state.tool_events.push(AgentToolEvent {
                            tool_name: call.name.clone(),
                            summary: summary.clone(),
                            is_error: output.is_error,
                        });
                        emit_live(AgentLoopLiveEvent::ToolFinished {
                            turn,
                            call_id: call.id.clone(),
                            tool_name: call.name.clone(),
                            is_error: output.is_error,
                            denied: false,
                            output_preview: summary.clone(),
                        });
                        record_tool_chunks(&mut tool_chunk_ids, &call.name, &output);
                        if !output.is_error {
                            observed_tool_outputs.push(output.content.clone());
                        }
                        turn_tool_summaries.push(summary);
                        output.to_tool_result(call)
                    }
                    Some(Err(err)) => {
                        let denied = err.code == "tool_access_denied";
                        let summary = summarize_tool_event(
                            &call.name,
                            None,
                            &session_state.out_lang,
                            true,
                            &err.message,
                        );
                        session_state.tool_events.push(AgentToolEvent {
                            tool_name: call.name.clone(),
                            summary: summary.clone(),
                            is_error: true,
                        });
                        emit_live(AgentLoopLiveEvent::ToolFinished {
                            turn,
                            call_id: call.id.clone(),
                            tool_name: call.name.clone(),
                            is_error: true,
                            denied,
                            output_preview: summary,
                        });
                        ToolResult {
                            call_id: call.id.clone(),
                            name: call.name.clone(),
                            content: format!("[{}] {}", err.code, err.message),
                            is_error: true,
                        }
                    }
                };

                let tool_msg_id = Uuid::now_v7().to_string();
                let tool_msg_ts = now_iso();
                {
                    let conn = state.db_write_in_generation(generation)?;
                    agent_message_insert(
                        &conn,
                        InsertAgentMessageParams {
                            id: &tool_msg_id,
                            session_id: &row.session.id,
                            role: "tool",
                            content: &tool_result.content,
                            citations_json: None,
                            context_snippet: None,
                            token_in: 0,
                            token_out: 0,
                            created_at: &tool_msg_ts,
                            tool_calls_json: None,
                            tool_call_id: Some(&tool_result.call_id),
                            visibility: "internal",
                        },
                    )?;
                }
                inserted_internal_msg_ids.push(tool_msg_id);
                let budgeted_tool_result = ToolResult {
                    call_id: tool_result.call_id,
                    name: tool_result.name,
                    content: truncate_for_token_budget(&tool_result.content, tool_output_token_cap),
                    is_error: tool_result.is_error,
                };
                messages.push(ToolChatMessage::from_tool_result(&budgeted_tool_result));
            }
        }
    }

    if logged_scaffolding && manifest.id == "socratic-coach" {
        session_state.phase = "verify_transfer".to_string();
        session_state.completed = true;
    }
    if recorded_teachback && manifest.id == "feynman-examiner" {
        session_state.phase = "debrief".to_string();
        session_state.completed = true;
    }
    if manifest.id == "misconception-diagnostician" {
        if resolved_mistake_verified {
            session_state.phase = "conclude".to_string();
            session_state.completed = true;
        } else if queued_variant_in_turn
            && matches!(
                session_state.phase.as_str(),
                "diagnose_root_cause" | "trace_prereq" | "refutation_repair"
            )
        {
            session_state.phase = "gate_with_variant".to_string();
        }
    }
    if !debrief_highlights.is_empty() {
        session_state.summary = Some(debrief_highlights.join(" · "));
    }

    if final_text.trim().is_empty() {
        if !last_non_empty_assistant_text.trim().is_empty() {
            final_text = last_non_empty_assistant_text;
        } else if !debrief_highlights.is_empty() {
            final_text = debrief_highlights.join(" · ");
        } else if !turn_tool_summaries.is_empty() {
            final_text = turn_tool_summaries.join(" · ");
        } else if session_state.out_lang.starts_with("zh") {
            final_text = "已完成本轮工具处理，请继续分享你的思路或提问。".to_string();
        } else {
            final_text =
                "Completed this step. Please share your next thought or question.".to_string();
        }
    }

    let raw_normalized_content = normalize_tutor_citations(final_text.trim());
    let user_msg_id = Uuid::now_v7().to_string();
    let final_msg_id = Uuid::now_v7().to_string();
    let final_ts = now_iso();

    let mut final_content = {
        let conn = state.db_write_in_generation(generation)?;
        apply_epistemic_guard_to_output(
            &conn,
            row,
            session_state,
            &raw_normalized_content,
            &observed_tool_outputs,
        )?
    };
    if verify_sources && final_content.contains("[cite:") {
        let batch = state.db_read().and_then(|conn| {
            let ids = allowed_agent_chunks(&conn, row, session_state, &tool_chunk_ids)?;
            semantic::prepare(&conn, &final_content, &ids, None)
        }).ok();
        let (checked, extra) = semantic::verify(
            semantic::Verifier {
                gateway: &state.llm,
                provider: provider.as_ref(),
                model: &model,
                window: effective_cw,
            },
            &cancel, final_content, batch, &session_state.out_lang,
        ).await;
        final_content = checked;
        if let Some(extra) = extra {
            total_usage.prompt_tokens = total_usage.prompt_tokens.saturating_add(extra.prompt_tokens);
            total_usage.completion_tokens = total_usage.completion_tokens.saturating_add(extra.completion_tokens);
            if let Ok(conn) = state.db_write_in_generation(generation) {
                let _ = providers::record_usage(&conn, &provider_id, &model, actual_role, &extra);
            }
        }
    }

    let snapshot = {
        let conn = state.db_write_in_generation(generation)?;
        // A source can be withdrawn while the verifier is running.
        let allowed_ids = if final_content.contains("[cite:") {
            allowed_agent_chunks(&conn, row, session_state, &tool_chunk_ids).unwrap_or_else(|err| {
                log::warn!("Agent citation source lookup failed: {}", err.code);
                Vec::new()
            })
        } else {
            Vec::new()
        };
        let (final_content, _, citations_json) = finalize_citations(
            &conn,
            &final_content,
            &allowed_ids,
            None,
            &session_state.out_lang,
        );
        let updated_state_json = serde_json::to_string(session_state)?;

        conn.execute_batch("SAVEPOINT sp_agent_turn_commit;")?;
        let commit_res: AppResult<()> = (|| {
            if !is_opening
                && let Some(user_text) = latest_learner_input
            {
                agent_message_insert(
                    &conn,
                    InsertAgentMessageParams {
                        id: &user_msg_id,
                        session_id: &row.session.id,
                        role: "user",
                        content: user_text,
                        citations_json: None,
                        context_snippet: None,
                        token_in: 0,
                        token_out: 0,
                        created_at: &turn_user_ts,
                        tool_calls_json: None,
                        tool_call_id: None,
                        visibility: "visible",
                    },
                )?;
            }
            agent_message_insert(
                &conn,
                InsertAgentMessageParams {
                    id: &final_msg_id,
                    session_id: &row.session.id,
                    role: "assistant",
                    content: &final_content,
                    citations_json: Some(&citations_json),
                    context_snippet: None,
                    token_in: total_usage.prompt_tokens,
                    token_out: total_usage.completion_tokens,
                    created_at: &final_ts,
                    tool_calls_json: None,
                    tool_call_id: None,
                    visibility: "visible",
                },
            )?;
            agent_session_update_state(&conn, &row.session.id, &updated_state_json, &final_ts)?;
            Ok(())
        })();
        match commit_res {
            Ok(()) => {
                conn.execute_batch("RELEASE SAVEPOINT sp_agent_turn_commit;")?;
            }
            Err(err) => {
                let _ = conn.execute_batch(
                    "ROLLBACK TO SAVEPOINT sp_agent_turn_commit; RELEASE SAVEPOINT sp_agent_turn_commit;",
                );
                return Err(err);
            }
        }

        let refreshed_row = agent_session_get_row(&conn, &row.session.id)?;
        build_snapshot(&conn, &refreshed_row, manifest, session_state)?
    };

    Ok(snapshot)
}

pub async fn agent_session_start(
    state: Arc<AppState>,
    input: AgentSessionStartInput,
) -> AppResult<AgentSessionSnapshot> {
    agent_session_start_with_events(state, input, None).await
}

pub async fn agent_session_start_with_events(
    state: Arc<AppState>,
    input: AgentSessionStartInput,
    on_stream: Option<AgentStreamEmitter>,
) -> AppResult<AgentSessionSnapshot> {
    let manifest = resolve_learning_manifest(&input.agent_id)?;
    let generate_opening = input.generate_opening.unwrap_or(true);
    let provider = normalize_opt(input.provider_id.as_deref());
    let model = normalize_opt(input.model_id.as_deref());
    if provider.is_some() != model.is_some() {
        return Err(AppError::invalid_input("Specify both provider and model"));
    }
    // Resuming a session also resumes its model binding. Never silently route
    // a newly pinned destination through an older or role-based session.
    let matches_target = |session: &TutorSession| {
        provider.is_none()
            || (session.provider_id.as_deref().map(str::trim) == provider.as_deref()
                && session.model_id.as_deref().map(str::trim) == model.as_deref())
    };

    let lease = state.begin_workspace_lease()?;
    let generation = lease.generation();

    lease
        .scope(async {
            let (mut row, mut session_state, has_visible_messages) = {
                let conn = state.db_write_in_generation(generation)?;

                if let Some(sid) = normalize_opt(input.session_id.as_deref()) {
                    let existing = agent_session_get_row(&conn, &sid)?;
                    if existing.agent_id != manifest.id {
                        return Err(AppError::invalid_input(format!(
                            "Session '{}' belongs to agent '{}', not '{}'",
                            sid, existing.agent_id, manifest.id
                        )));
                    }
                    if !matches_target(&existing.session) {
                        return Err(AppError::invalid_input(
                            "The selected provider and model do not match this session",
                        ));
                    }
                    let mut parsed = parse_session_state(&existing.state_json, &manifest)?;
                    if let Some(ep_mode) = input.epistemic_mode {
                        parsed.epistemic_mode = Some(ep_mode);
                    }
                    let vis = agent_messages_list_visible(&conn, &existing.session.id)?;
                    (existing, parsed, !vis.is_empty())
                } else {
                    let mut resumed: Option<(StoredAgentSessionRow, AgentSessionState, bool)> = None;
                    if input.resume_existing.unwrap_or(false) {
                        let target_qid = normalize_opt(input.question_id.as_deref());
                        let target_kp = normalize_opt(input.kp_id.as_deref());
                        let target_mistake = normalize_opt(input.mistake_id.as_deref());
                        let target_selection = normalize_opt(input.selected_text.as_deref());
                        let recent = agent_session_list_recent(
                            &conn,
                            &manifest.id,
                            input.scope_kind.as_deref(),
                            input.scope_id.as_deref(),
                            target_kp.as_deref(),
                            10,
                        )?;
                        for candidate in recent {
                            if matches_target(&candidate.session)
                                && let Ok(mut parsed) =
                                    parse_session_state(&candidate.state_json, &manifest)
                                && !parsed.completed
                                && parsed.question_id == target_qid
                                && parsed.mistake_id == target_mistake
                                && parsed.selected_text == target_selection
                                && parsed.defense_mode == input.defense_mode.unwrap_or(false)
                                && (target_kp.is_none() || parsed.kp_id == target_kp)
                            {
                                if let Some(ep_mode) = input.epistemic_mode {
                                    parsed.epistemic_mode = Some(ep_mode);
                                }
                                let vis = agent_messages_list_visible(&conn, &candidate.session.id)?;
                                resumed = Some((candidate, parsed, !vis.is_empty()));
                                break;
                            }
                        }
                    }

                    if let Some(found) = resumed {
                        found
                    } else {
                        let init = pre_hydrate_session_init(&conn, &manifest, &input)?;
                        let state_json = serde_json::to_string(&init.state)?;
                        let created = agent_session_create(
                            &conn,
                            init.create_input,
                            &manifest.id,
                            &state_json,
                        )?;
                        (created, init.state, false)
                    }
                }
            };

            if generate_opening && !has_visible_messages {
                let session_lock = acquire_session_turn_mutex(&row.session.id);
                let _turn_guard = session_lock.lock().await;
                let already_opened = {
                    let conn = state.db_read()?;
                    row = agent_session_get_row(&conn, &row.session.id)?;
                    let mut refreshed_state = parse_session_state(&row.state_json, &manifest)?;
                    if let Some(ep_mode) = input.epistemic_mode {
                        refreshed_state.epistemic_mode = Some(ep_mode);
                    }
                    session_state = refreshed_state;
                    !agent_messages_list_visible(&conn, &row.session.id)?.is_empty()
                };
                if already_opened {
                    let conn = state.db_read()?;
                    build_snapshot(&conn, &row, &manifest, &session_state)
                } else {
                    execute_agent_llm_turn(
                        &state,
                        &lease,
                        &row,
                        &manifest,
                        &mut session_state,
                        None,
                        true,
                        on_stream,
                    )
                    .await
                }
            } else if input.epistemic_mode.is_some() {
                let conn = state.db_write_in_generation(generation)?;
                let updated_json = serde_json::to_string(&session_state)?;
                agent_session_update_state(&conn, &row.session.id, &updated_json, &now_iso())?;
                row = agent_session_get_row(&conn, &row.session.id)?;
                build_snapshot(&conn, &row, &manifest, &session_state)
            } else {
                let conn = state.db_read()?;
                build_snapshot(&conn, &row, &manifest, &session_state)
            }
        })
        .await
}

#[cfg(test)]
fn agent_session_get(state: &AppState, session_id: &str) -> AppResult<AgentSessionSnapshot> {
    let conn = state.db_read()?;
    let row = agent_session_get_row(&conn, session_id)?;
    let manifest = resolve_learning_manifest(&row.agent_id)?;
    let session_state = parse_session_state(&row.state_json, &manifest)?;
    build_snapshot(&conn, &row, &manifest, &session_state)
}

pub async fn agent_session_send_turn(
    state: Arc<AppState>,
    input: AgentSessionSendInput,
) -> AppResult<AgentSessionSnapshot> {
    agent_session_send_turn_with_events(state, input, None).await
}

pub async fn agent_session_send_turn_with_events(
    state: Arc<AppState>,
    input: AgentSessionSendInput,
    on_stream: Option<AgentStreamEmitter>,
) -> AppResult<AgentSessionSnapshot> {
    let trimmed_content = input.content.trim().to_string();
    if trimmed_content.is_empty() {
        return Err(AppError::invalid_input("Message content cannot be empty"));
    }

    let lease = state.begin_workspace_lease()?;

    lease
        .scope(async {
            let session_lock = acquire_session_turn_mutex(&input.session_id);
            let _turn_guard = session_lock.lock().await;

            let request_reveal = input.request_reveal.unwrap_or(false);
            let finish_audit = input.finish_audit.unwrap_or(false);

            let (row, manifest, mut session_state) = {
                let conn = state.db_read()?;
                let row = agent_session_get_row(&conn, &input.session_id)?;
                let manifest = resolve_learning_manifest(&row.agent_id)?;
                let mut session_state = parse_session_state(&row.state_json, &manifest)?;

                if let Some(lang) = normalize_opt(input.out_lang.as_deref()) {
                    session_state.out_lang = if lang.to_ascii_lowercase().starts_with("zh") {
                        "zh-CN".to_string()
                    } else {
                        "en-US".to_string()
                    };
                }

                if let Some(ep_mode) = input.epistemic_mode {
                    session_state.epistemic_mode = Some(ep_mode);
                }

                if session_state.turn_count >= manifest.budgets.max_turns {
                    return Err(AppError::new(
                        "agent_turn_budget_exceeded",
                        format!(
                            "Agent '{}' reached max turns ({})",
                            manifest.id, manifest.budgets.max_turns
                        ),
                    ));
                }

                // Advance phase/turn_count strictly in memory; atomic persistence happens only
                // after the LLM turn (and any tool rounds) completes successfully.
                advance_state_before_turn(
                    &manifest,
                    &mut session_state,
                    request_reveal,
                    finish_audit,
                );
                (row, manifest, session_state)
            };

            execute_agent_llm_turn(
                &state,
                &lease,
                &row,
                &manifest,
                &mut session_state,
                Some(&trimmed_content),
                false,
                on_stream,
            )
            .await
        })
        .await
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::path::Path;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    use rusqlite::{Connection, params};
    use serde_json::json;
    use tempfile::tempdir;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

    use super::*;
    use crate::db::open_db;
    use crate::learning::evidence::list_learning_evidence_for_kp;
    use crate::learning::mastery::compute_kp_mastery_for_ids;
    use crate::learning::mistakes::mistakes_list;
    use crate::learning::review::flashcards_list;
    use crate::llm::ModelCaps;
    use crate::llm::gateway::{LlmGateway, RetryConfig};
    use crate::llm::transport::DirectHttpTransport;
    use crate::materials::course_create;
    use crate::providers::{ProviderInput, ProviderKind, set_model_caps, upsert_provider};
    use crate::secrets::MemoryStore;
    use crate::settings::{AppSettings, ModelRef, ModelRole, Theme, set_settings};
    use crate::sidecar::SidecarManager;
    use crate::tutor::repo::agent_messages_list_all;

    struct SequenceJsonResponder {
        calls: Arc<AtomicUsize>,
        bodies: Vec<serde_json::Value>,
    }

    impl Respond for SequenceJsonResponder {
        fn respond(&self, _req: &Request) -> ResponseTemplate {
            let idx = self.calls.fetch_add(1, Ordering::SeqCst);
            let body = self
                .bodies
                .get(idx)
                .unwrap_or_else(|| self.bodies.last().unwrap());
            ResponseTemplate::new(200).set_body_json(body)
        }
    }

    fn test_state(conn: Connection, data_dir: &Path) -> Arc<AppState> {
        let http = crate::http_client();
        let llm = LlmGateway::with_transport(
            Arc::new(DirectHttpTransport::new(http.clone())),
            RetryConfig::no_retry(),
            4,
        );
        Arc::new(AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http,
            llm: Arc::new(llm),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(SidecarManager::new(None)),
            data_dir: data_dir.to_path_buf(),
            resource_dir: None,
            app_version: "0.1.0-test".to_string(),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
        })
    }

    fn configure_mock_provider(state: &Arc<AppState>, base_url: &str) {
        let conn = state.db.lock().unwrap();
        let prov = upsert_provider(
            &conn,
            state.secrets.as_ref(),
            ProviderInput {
                id: None,
                name: "MockOpenAI".to_string(),
                kind: ProviderKind::OpenaiCompatible,
                base_url: base_url.to_string(),
                api_key: Some("sk-test".to_string()),
            },
        )
        .unwrap();
        set_model_caps(
            &conn,
            &prov.id,
            "mock-agent-model",
            &ModelCaps {
                vision: false,
                json: true,
                tools: true,
                reasoning: false,
                context_window: Some(32_000),
            },
        )
        .unwrap();
        let mut roles = HashMap::new();
        roles.insert(
            ModelRole::Main,
            ModelRef {
                provider_id: prov.id,
                model: "mock-agent-model".to_string(),
            },
        );
        set_settings(
            &conn,
            &AppSettings {
                ui_lang: "en-US".to_string(),
                output_lang: Some("en-US".to_string()),
                theme: Theme::Light,
                roles,
                pandoc_path: None,
                typst_path: None,
                onboarding_completed: true,
                ..AppSettings::default()
            },
        )
        .unwrap();
    }

    fn seed_course_kp_question(conn: &Connection) -> (String, String, String, String) {
        let now = now_millis();
        let course = course_create(conn, "Linear Algebra", None).unwrap();
        let mat_id = "mat_la_agent".to_string();
        let sec_id = "sec_la_agent".to_string();
        let chunk_id = "ck_svd_1".to_string();
        let kp_id = "kp_svd".to_string();
        let q_id = "q_svd_1".to_string();

        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
             VALUES (?1, ?2, 'pdf', 'SVD Lecture.pdf', '/tmp/svd.pdf', 'sha-svd', 18, 'ready', ?3, ?3)",
            params![&mat_id, &course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO section (id, material_id, title, level, ord, page_start, page_end)
             VALUES (?1, ?2, 'Singular Value Decomposition', 1, 1, 1, 10)",
            params![&sec_id, &mat_id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO chunk (id, material_id, section_id, ord, page_start, page_end, text, token_count)
             VALUES (?1, ?2, ?3, 1, 4, 4, 'Every real m x n matrix A factors as A = U Sigma V^T where U and V are orthogonal and singular values in Sigma are non-negative.', 28)",
            params![&chunk_id, &mat_id, &sec_id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, material_id, section_id, title, summary, difficulty, importance, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, 'Singular Value Decomposition', 'Factorization A = U Sigma V^T for any rectangular matrix.', 3, 5, ?5, ?5)",
            params![&kp_id, &course.id, &mat_id, &sec_id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point_chunk (kp_id, chunk_id, relevance) VALUES (?1, ?2, 1.0)",
            params![&kp_id, &chunk_id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO question (id, course_id, material_id, section_id, source, kind, difficulty, stem, options_json, answer_key, rubric, explanation, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, 'ai', 'short_answer', 'intermediate', 'Why are singular values of A always non-negative?', '[]', 'SECRET_KEY_SIGMA_SQRT_EIGEN_ATA', 'SECRET_RUBRIC_PSD_CHECK', 'SECRET_EXPL_ATA_IS_PSD', ?5, ?5)",
            params![&q_id, &course.id, &mat_id, &sec_id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO question_kp (question_id, kp_id, weight) VALUES (?1, ?2, 1.0)",
            params![&q_id, &kp_id],
        )
        .unwrap();

        (course.id, kp_id, q_id, chunk_id)
    }

    #[test]
    fn agent_sources_require_active_question_links_or_successful_structured_retrieval() {
        let conn = crate::db::open_memory().unwrap();
        let (_, kp_id, q_id, linked) = seed_course_kp_question(&conn);
        let manifest = resolve_learning_manifest("socratic-coach").unwrap();
        let init = pre_hydrate_session_init(
            &conn,
            &manifest,
            &AgentSessionStartInput {
                agent_id: manifest.id.clone(),
                question_id: Some(q_id),
                ..Default::default()
            },
        )
        .unwrap();
        let row = agent_session_create(&conn, init.create_input, &manifest.id, "{}").unwrap();
        let mut state = init.state;
        // A question can supply valid linked sources even without a pinned KP.
        state.kp_id = None;
        let other = course_create(&conn, "Biology", None).unwrap();
        conn.execute(
            "INSERT INTO material(id,course_id,kind,title,file_path,sha256,page_count,parse_status,created_at,updated_at)
             VALUES ('other',?1,'pdf','Other','other.pdf','sha-other',1,'ready',?2,?2)",
            params![other.id, now_millis()],
        ).unwrap();
        conn.execute_batch(
            "INSERT INTO section(id,material_id,title,level,ord,page_start,page_end)
             VALUES ('other','other','Other',1,1,1,1);
             INSERT INTO chunk(id,material_id,section_id,ord,page_start,page_end,text,token_count) VALUES
               ('foreign','other','other',1,1,1,'Other course',3),
               ('rag','mat_la_agent','sec_la_agent',2,5,5,'Search result',3),
               ('ground','mat_la_agent','sec_la_agent',3,6,6,'Other relevant topic',4),
               ('prose','mat_la_agent','sec_la_agent',4,7,7,'Not retrieved',3);",
        ).unwrap();
        conn.execute(
            "INSERT INTO knowledge_point_chunk(kp_id,chunk_id,relevance) VALUES (?1,'foreign',1.0)",
            [&kp_id],
        )
        .unwrap();
        assert!(
            !hydrate_kp_ground_truth_chunks(&conn, &kp_id)
                .unwrap()
                .contains("Other course")
        );
        assert_eq!(
            allowed_agent_chunks(&conn, &row, &state, &[]).unwrap(),
            std::slice::from_ref(&linked)
        );

        let mut ids = Vec::new();
        let mut result = ToolOutput::ok(
            "Quoted [[cite:prose|p.7]]",
            Some(json!({"hits":[{"chunkId":"rag"},{"chunkId":"foreign"}],
                        "chunks":[{"chunkId":"ground"}],"missingChunkIds":["prose"]})),
        );
        record_tool_chunks(&mut ids, "log_scaffolding_session", &result);
        result.is_error = true;
        record_tool_chunks(&mut ids, "rag_search_scope", &result);
        assert!(ids.is_empty());
        result.is_error = false;
        record_tool_chunks(&mut ids, "rag_search_scope", &result);
        record_tool_chunks(&mut ids, "get_kp_ground_truth_chunks", &result);
        let mut allowed = allowed_agent_chunks(&conn, &row, &state, &ids).unwrap();
        allowed.sort();
        assert_eq!(allowed, [linked, "ground".into(), "rag".into()]);
        conn.execute(
            "UPDATE knowledge_point SET deleted_at = 1 WHERE id = ?1",
            [&kp_id],
        )
        .unwrap();
        assert!(
            allowed_agent_chunks(&conn, &row, &state, &[])
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn socratic_coach_multiturn_hides_private_state_enforces_rbac_and_logs_scaffolding() {
        let dir = tempdir().unwrap();
        let conn = open_db(&dir.path().join("socratic.db")).unwrap();
        let (_course_id, kp_id, q_id, _chunk_id) = seed_course_kp_question(&conn);
        let state = test_state(conn, dir.path());

        let server = MockServer::start().await;
        configure_mock_provider(&state, &server.uri());

        let calls = Arc::new(AtomicUsize::new(0));
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(SequenceJsonResponder {
                calls: Arc::clone(&calls),
                bodies: vec![
                    // Call 0: Turn 1 — tries a disallowed tool (create_gap_flashcards) to prove RBAC blocks it!
                    json!({
                        "choices": [{
                            "message": {
                                "role": "assistant",
                                "content": null,
                                "tool_calls": [{
                                    "id": "call_forbidden",
                                    "type": "function",
                                    "function": {
                                        "name": "create_gap_flashcards",
                                        "arguments": json!({ "kp_id": kp_id, "cards": [{"front":"f","back":"b"}] }).to_string()
                                    }
                                }]
                            },
                            "finish_reason": "tool_calls"
                        }],
                        "usage": {"prompt_tokens": 50, "completion_tokens": 20}
                    }),
                    // Call 1: Turn 1 final reply after RBAC error fed back to model
                    json!({
                        "choices": [{
                            "message": {
                                "role": "assistant",
                                "content": "Think about how singular values relate to the eigenvalues of $A^T A$. What sign must $x^T A^T A x$ have?"
                            },
                            "finish_reason": "stop"
                        }],
                        "usage": {"prompt_tokens": 60, "completion_tokens": 25}
                    }),
                    // Call 2: Turn 2 — learner makes progress, coach calls log_scaffolding_session + queue_variant_drill
                    json!({
                        "choices": [{
                            "message": {
                                "role": "assistant",
                                "content": null,
                                "tool_calls": [
                                    {
                                        "id": "call_log_scaff",
                                        "type": "function",
                                        "function": {
                                            "name": "log_scaffolding_session",
                                            "arguments": json!({
                                                "kp_id": kp_id,
                                                "score": 0.85,
                                                "hints_used": 2,
                                                "breakpoint_step": "Connected sigma_i to norm ||Ax||^2 >= 0",
                                                "invariant_rule": "A^T A is positive semidefinite so singular values are >= 0"
                                            }).to_string()
                                        }
                                    },
                                    {
                                        "id": "call_queue_drill",
                                        "type": "function",
                                        "function": {
                                            "name": "queue_variant_drill",
                                            "arguments": json!({
                                                "kp_id": kp_id,
                                                "question_id": q_id,
                                                "focus_concept": "Prove PSD property of A^T A for rectangular matrices"
                                            }).to_string()
                                        }
                                    }
                                ]
                            },
                            "finish_reason": "tool_calls"
                        }],
                        "usage": {"prompt_tokens": 70, "completion_tokens": 35}
                    }),
                    // Call 3: Turn 2 final debrief reply
                    json!({
                        "choices": [{
                            "message": {
                                "role": "assistant",
                                "content": "Spot on! Because $\\|Ax\\|^2 = x^T A^T A x \\ge 0$, every eigenvalue of $A^T A$ is non-negative and so is its square root."
                            },
                            "finish_reason": "stop"
                        }],
                        "usage": {"prompt_tokens": 80, "completion_tokens": 30}
                    }),
                ],
            })
            .mount(&server)
            .await;

        // Start session without opening LLM call first to verify pure pre-hydration
        let started = agent_session_start(
            Arc::clone(&state),
            AgentSessionStartInput {
                agent_id: "socratic-coach".to_string(),
                question_id: Some(q_id.clone()),
                learner_draft: Some("Maybe because determinant is positive?".to_string()),
                out_lang: Some("en-US".to_string()),
                generate_opening: Some(false),
                ..Default::default()
            },
        )
        .await
        .unwrap();

        assert_eq!(started.phase, "diagnose");
        assert_eq!(started.hint_level, 0);
        assert_eq!(started.max_hint_level, 4);
        assert!(!started.reveal_unlocked);
        assert!(!started.can_unlock_reveal);

        // Verify snapshot JSON NEVER leaks private answer key / rubric / explanation
        let snap_json = serde_json::to_string(&started).unwrap();
        assert!(!snap_json.contains("SECRET_KEY_SIGMA_SQRT_EIGEN_ATA"));
        assert!(!snap_json.contains("SECRET_RUBRIC_PSD_CHECK"));
        assert!(!snap_json.contains("SECRET_EXPL_ATA_IS_PSD"));

        // Turn 1: premature request_reveal=true MUST be rejected (hint_level < 3)
        let t1 = agent_session_send_turn(
            Arc::clone(&state),
            AgentSessionSendInput {
                session_id: started.session.id.clone(),
                content: "Just give me the answer please".to_string(),
                request_reveal: Some(true),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(t1.hint_level, 1);
        assert_eq!(t1.phase, "hint_tier_1");
        assert!(!t1.reveal_unlocked, "premature reveal must be blocked");
        assert!(!t1.can_unlock_reveal);
        // Only user + final visible assistant message returned (internal tool msgs filtered out!)
        assert_eq!(t1.messages.len(), 2);
        assert!(t1.messages.iter().all(|m| m.role == "user" || m.role == "assistant"));
        // RBAC denied event recorded cleanly without crashing session
        assert_eq!(t1.tool_events.len(), 1);
        assert_eq!(t1.tool_events[0].tool_name, "create_gap_flashcards");
        assert!(t1.tool_events[0].is_error);

        // Verify internal messages ARE stored in DB with visibility='internal', never leaked in get()
        {
            let conn = state.db.lock().unwrap();
            let all_msgs = agent_messages_list_all(&conn, &started.session.id).unwrap();
            assert!(all_msgs.iter().any(|m| m.visibility == "internal" && m.message.role == "tool"));
        }
        let fetched = agent_session_get(state.as_ref(), &started.session.id).unwrap();
        assert_eq!(fetched.messages.len(), 2);
        let fetched_json = serde_json::to_string(&fetched).unwrap();
        assert!(!fetched_json.contains("SECRET_KEY_SIGMA_SQRT_EIGEN_ATA"));
        assert!(!fetched_json.contains("tool_access_denied"));

        // Turn 2: learner solves with scaffolding -> logs evidence + queues drill -> completes!
        let t2 = agent_session_send_turn(
            Arc::clone(&state),
            AgentSessionSendInput {
                session_id: started.session.id.clone(),
                content: "x^T A^T A x = ||Ax||^2 >= 0, so eigenvalues of A^T A are >= 0!".to_string(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert!(t2.completed);
        assert_eq!(t2.phase, "verify_transfer");
        assert_eq!(t2.messages.len(), 4);

        // Verify SQLite evidence, mastery update, and queued variant drill mistake!
        {
            let conn = state.db.lock().unwrap();
            let evs = list_learning_evidence_for_kp(&conn, &kp_id, None).unwrap();
            assert_eq!(evs.len(), 1);
            assert_eq!(evs[0].hints_used, 2);
            let mastery = compute_kp_mastery_for_ids(&conn, std::slice::from_ref(&kp_id), now_millis())
                .unwrap()
                .get(&kp_id)
                .unwrap()
                .mastery_score;
            assert!(mastery > 0.0, "scaffolding evidence must raise KP mastery");

            let open_mistakes = mistakes_list(
                &conn,
                &crate::learning::MistakeListFilter {
                    kp_id: Some(kp_id.clone()),
                    status: Some("open".to_string()),
                    ..Default::default()
                },
            )
            .unwrap();
            assert_eq!(open_mistakes.len(), 1);
            assert!(
                open_mistakes[0]
                    .notes
                    .as_deref()
                    .unwrap_or("")
                    .contains("[Variant Drill Queued]")
            );
        }
        assert_eq!(calls.load(Ordering::SeqCst), 4);
    }

    fn pinned_session_fixture(dir: &Path) -> (Arc<AppState>, AgentSessionStartInput) {
        let conn = open_db(&dir.join("pinned.db")).unwrap();
        let (_, _, question_id, _) = seed_course_kp_question(&conn);
        let input = AgentSessionStartInput {
            agent_id: "socratic-coach".into(),
            question_id: Some(question_id),
            provider_id: Some("provider-a".into()),
            model_id: Some("model-a".into()),
            resume_existing: Some(true),
            generate_opening: Some(false),
            ..Default::default()
        };
        (test_state(conn, dir), input)
    }

    #[tokio::test]
    async fn pinned_session_auto_resume_requires_the_same_provider_and_model() {
        let dir = tempdir().unwrap();
        let (state, input) = pinned_session_fixture(dir.path());
        let start = |req| agent_session_start(Arc::clone(&state), req);
        let first = start(input.clone()).await.unwrap().session;
        let mut other = input.clone();
        other.model_id = Some("model-b".into());
        let second = start(other).await.unwrap().session;
        assert_ne!(second.id, first.id);
        let mut other = input.clone();
        other.provider_id = Some("provider-b".into());
        let third = start(other).await.unwrap().session;
        assert_ne!(third.id, first.id);
        assert_ne!(third.id, second.id);
        assert_eq!(start(input).await.unwrap().session.id, first.id);
    }

    #[tokio::test]
    async fn pinned_session_rejects_conflicts_and_partial_targets_without_rebinding() {
        let dir = tempdir().unwrap();
        let (state, mut input) = pinned_session_fixture(dir.path());
        let start = |req| agent_session_start(Arc::clone(&state), req);
        let first = start(input.clone()).await.unwrap().session;
        input.session_id = Some(first.id.clone());
        for (provider_id, model_id) in [
            (Some("provider-b"), Some("model-a")),
            (Some("provider-a"), Some("model-b")),
            (Some("provider-a"), None),
            (None, Some("model-a")),
            (Some("  "), Some("model-a")),
        ] {
            let request = AgentSessionStartInput {
                provider_id: provider_id.map(str::to_owned),
                model_id: model_id.map(str::to_owned),
                ..input.clone()
            };
            assert_eq!(start(request).await.unwrap_err().code, "invalid_input");
        }
        assert_eq!(start(input.clone()).await.unwrap().session.id, first.id);
        input.provider_id = None;
        input.model_id = None;
        let resumed = start(input).await.unwrap().session;
        assert_eq!(resumed.id, first.id);
        assert_eq!(resumed.provider_id, first.provider_id);
        assert_eq!(resumed.model_id, first.model_id);
    }

    #[tokio::test]
    async fn retry_after_a_write_reuses_its_result_and_keeps_the_card_limit() {
        let dir = tempdir().unwrap();
        let conn = open_db(&dir.path().join("retry.db")).unwrap();
        let (course, kp, _, _) = seed_course_kp_question(&conn);
        let state = test_state(conn, dir.path());
        let session = agent_session_start(
            Arc::clone(&state),
            AgentSessionStartInput {
                agent_id: "feynman-examiner".into(),
                kp_id: Some(kp.clone()),
                generate_opening: Some(false),
                ..Default::default()
            },
        ).await.unwrap();
        let ctx = ToolContext {
            state: Arc::clone(&state),
            scope_kind: "course".into(),
            scope_id: course,
            session_id: Some(session.session.id),
            task_id: None,
            agent_id: "feynman-examiner".into(),
        };
        let registry = ToolRegistry::with_learning_tools();
        let allowed = vec!["create_gap_flashcards".to_string()];
        let mut call = ToolCall {
            id: "call_one".into(),
            name: allowed[0].clone(),
            arguments_json: json!({
                "kp_id": kp,
                "cards": [
                    {"front":"Question A","back":"Answer A"},
                    {"front":"Question B","back":"Answer B"},
                    {"front":"Question C","back":"Answer C"}
                ]
            }).to_string(),
        };
        let first = TurnWrites::new(1, Some("teach me"))
            .dispatch(&registry, &allowed, &call, &ctx).await.unwrap();
        // No assistant message is committed when the next model round fails.
        call.id = "retry_with_new_id".into();
        let retry = TurnWrites::new(1, Some("teach me"))
            .dispatch(&registry, &allowed, &call, &ctx).await.unwrap();
        assert_eq!(first, retry);
        let next = TurnWrites::new(2, Some("teach me"))
            .dispatch(&registry, &allowed, &call, &ctx).await.unwrap();
        assert_eq!(next.structured.unwrap()["createdCount"], 2);
        let count: i64 = state.db.lock().unwrap()
            .query_row("SELECT COUNT(*) FROM flashcard", [], |row| row.get(0)).unwrap();
        assert_eq!(count, 5);
    }

    #[tokio::test]
    async fn feynman_examiner_multiturn_records_teachback_flashcards_mistakes_and_resolves_citations() {
        let dir = tempdir().unwrap();
        let conn = open_db(&dir.path().join("feynman.db")).unwrap();
        let (course_id, kp_id, _q_id, chunk_id) = seed_course_kp_question(&conn);
        let state = test_state(conn, dir.path());

        let server = MockServer::start().await;
        configure_mock_provider(&state, &server.uri());

        let calls = Arc::new(AtomicUsize::new(0));
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(SequenceJsonResponder {
                calls: Arc::clone(&calls),
                bodies: vec![
                    // Call 0: Opening prompt on session start
                    json!({
                        "choices": [{
                            "message": {
                                "role": "assistant",
                                "content": "Hey! Could you teach me Singular Value Decomposition in your own words as if I've never seen it?"
                            },
                            "finish_reason": "stop"
                        }],
                        "usage": {"prompt_tokens": 45, "completion_tokens": 22}
                    }),
                    // Call 1: Turn 1 — curious peer probe
                    json!({
                        "choices": [{
                            "message": {
                                "role": "assistant",
                                "content": "Interesting! Does A have to be a square matrix for that decomposition to exist?"
                            },
                            "finish_reason": "stop"
                        }],
                        "usage": {"prompt_tokens": 55, "completion_tokens": 20}
                    }),
                    // Call 2: Turn 2 (finish_audit=true) -> calls record_teachback_evidence, create_gap_flashcards, create_mistake_record
                    json!({
                        "choices": [{
                            "message": {
                                "role": "assistant",
                                "content": null,
                                "tool_calls": [
                                    {
                                        "id": "call_tb_1",
                                        "type": "function",
                                        "function": {
                                            "name": "record_teachback_evidence",
                                            "arguments": json!({
                                                "kp_id": kp_id,
                                                "score": 0.88,
                                                "confidence": 4,
                                                "coverage_score": 0.9,
                                                "accuracy_score": 0.85,
                                                "boundary_score": 0.8,
                                                "misconceptions": ["Assumed matrix must be square"]
                                            }).to_string()
                                        }
                                    },
                                    {
                                        "id": "call_fc_1",
                                        "type": "function",
                                        "function": {
                                            "name": "create_gap_flashcards",
                                            "arguments": json!({
                                                "kp_id": kp_id,
                                                "cards": [{
                                                    "front": "Does SVD require a square matrix?",
                                                    "back": "No! SVD exists for every real or complex m x n rectangular matrix."
                                                }]
                                            }).to_string()
                                        }
                                    },
                                    {
                                        "id": "call_mk_1",
                                        "type": "function",
                                        "function": {
                                            "name": "create_mistake_record",
                                            "arguments": json!({
                                                "kp_id": kp_id,
                                                "stem": "Applicability domain of SVD",
                                                "diagnosis": "Confused SVD applicability with square eigendecomposition",
                                                "flawed_rule": "Only square matrices have an SVD",
                                                "invariant_rule": "Every m x n matrix admits A = U Sigma V^T"
                                            }).to_string()
                                        }
                                    }
                                ]
                            },
                            "finish_reason": "tool_calls"
                        }],
                        "usage": {"prompt_tokens": 90, "completion_tokens": 60}
                    }),
                    // Call 3: Final structured debrief citing ground-truth chunk
                    json!({
                        "choices": [{
                            "message": {
                                "role": "assistant",
                                "content": format!("Great intuition on geometric scaling! One gap to remember: SVD works for every rectangular $m \\times n$ matrix [[cite:{chunk_id}|p.99]]. Also [cite:invented|p.1]. I saved 1 gap flashcard and 1 misconception record.")
                            },
                            "finish_reason": "stop"
                        }],
                        "usage": {"prompt_tokens": 110, "completion_tokens": 45}
                    }),
                ],
            })
            .mount(&server)
            .await;

        let started = agent_session_start(
            Arc::clone(&state),
            AgentSessionStartInput {
                agent_id: "feynman-examiner".to_string(),
                kp_id: Some(kp_id.clone()),
                out_lang: Some("en-US".to_string()),
                generate_opening: Some(true),
                ..Default::default()
            },
        )
        .await
        .unwrap();

        assert_eq!(started.phase, "elicit_explanation");
        assert_eq!(started.messages.len(), 1);
        assert_eq!(started.messages[0].role, "assistant");
        // Ground-truth chunk text must NOT be leaked in snapshot metadata
        let start_json = serde_json::to_string(&started).unwrap();
        assert!(!start_json.contains("orthogonal and singular values"));

        // Turn 1: learner teaches back
        let t1 = agent_session_send_turn(
            Arc::clone(&state),
            AgentSessionSendInput {
                session_id: started.session.id.clone(),
                content: "SVD rotates, stretches along orthogonal axes, and rotates again.".to_string(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(t1.phase, "probe_mechanism");
        assert!(!t1.completed);
        assert_eq!(t1.messages.len(), 3);

        // Turn 2: learner answers and triggers rubric audit
        let t2 = agent_session_send_turn(
            Arc::clone(&state),
            AgentSessionSendInput {
                session_id: started.session.id.clone(),
                content: "Wait, I thought only square matrices work, let's grade my explanation.".to_string(),
                finish_audit: Some(true),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert!(t2.completed);
        assert_eq!(t2.phase, "debrief");
        assert_eq!(t2.messages.len(), 5);
        assert_eq!(t2.tool_events.len(), 3);
        assert!(t2.summary.is_some());
        // Final debrief assistant message resolved the [[cite:ck_svd_1|p.4]] citation!
        let last_msg = t2.messages.last().unwrap();
        assert_eq!(last_msg.citations.len(), 1);
        assert_eq!(last_msg.citations[0].chunk_id, chunk_id);
        assert!(last_msg.content.contains(&format!("[[cite:{chunk_id}|p.4]]")));
        assert!(last_msg.content.contains("(unverified source)"));
        assert!(!last_msg.content.contains("invented"));

        // Verify teachback evidence, flashcards, mistake record, and updated mastery
        {
            let conn = state.db.lock().unwrap();
            let evs = list_learning_evidence_for_kp(&conn, &kp_id, None).unwrap();
            assert_eq!(evs.len(), 1);
            assert!((evs[0].score - 0.88).abs() < 1e-6);

            let fcs = flashcards_list(&conn, Some(&course_id), None).unwrap();
            assert_eq!(fcs.len(), 1);
            assert!(fcs[0].front.contains("square matrix"));

            let mks = mistakes_list(
                &conn,
                &crate::learning::MistakeListFilter {
                    kp_id: Some(kp_id.clone()),
                    ..Default::default()
                },
            )
            .unwrap();
            assert_eq!(mks.len(), 1);

            let mastery = compute_kp_mastery_for_ids(&conn, std::slice::from_ref(&kp_id), now_millis())
                .unwrap()
                .get(&kp_id)
                .unwrap()
                .mastery_score;
            assert!(mastery > 0.5, "teachback score 0.88 should substantially raise mastery (got {mastery})");
        }
        assert_eq!(calls.load(Ordering::SeqCst), 4);
    }

    #[tokio::test]
    async fn socratic_hint_ladder_unlocks_reveal_only_after_three_tiers_and_manifests_list() {
        let registry = AgentRegistry::builtin();
        assert!(registry.get("socratic-coach").is_some());
        assert!(registry.get("feynman-examiner").is_some());

        let dir = tempdir().unwrap();
        let conn = open_db(&dir.path().join("ladder.db")).unwrap();
        let (_course_id, _kp_id, q_id, _chunk_id) = seed_course_kp_question(&conn);
        let state = test_state(conn, dir.path());

        let server = MockServer::start().await;
        configure_mock_provider(&state, &server.uri());

        let calls = Arc::new(AtomicUsize::new(0));
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(SequenceJsonResponder {
                calls: Arc::clone(&calls),
                bodies: vec![
                    json!({"choices":[{"message":{"role":"assistant","content":"Hint 1: concept signpost"},"finish_reason":"stop"}],"usage":{"prompt_tokens":10,"completion_tokens":10}}),
                    json!({"choices":[{"message":{"role":"assistant","content":"Hint 2: structural breakdown"},"finish_reason":"stop"}],"usage":{"prompt_tokens":10,"completion_tokens":10}}),
                    json!({"choices":[{"message":{"role":"assistant","content":"Hint 3: micro-example"},"finish_reason":"stop"}],"usage":{"prompt_tokens":10,"completion_tokens":10}}),
                    json!({"choices":[{"message":{"role":"assistant","content":"Hint 4: targeted reveal unlocked!"},"finish_reason":"stop"}],"usage":{"prompt_tokens":10,"completion_tokens":10}}),
                ],
            })
            .mount(&server)
            .await;

        let started = agent_session_start(
            Arc::clone(&state),
            AgentSessionStartInput {
                agent_id: "socratic-coach".to_string(),
                question_id: Some(q_id.clone()),
                generate_opening: Some(false),
                ..Default::default()
            },
        )
        .await
        .unwrap();

        // Resuming returns the same session id
        let resumed = agent_session_start(
            Arc::clone(&state),
            AgentSessionStartInput {
                agent_id: "socratic-coach".to_string(),
                question_id: Some(q_id),
                resume_existing: Some(true),
                generate_opening: Some(false),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(resumed.session.id, started.session.id);

        // Turns 1 & 2: reveal stays locked even if requested
        let t1 = agent_session_send_turn(
            Arc::clone(&state),
            AgentSessionSendInput {
                session_id: started.session.id.clone(),
                content: "Attempt 1".to_string(),
                request_reveal: Some(true),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(t1.hint_level, 1);
        assert!(!t1.reveal_unlocked);
        assert!(!t1.can_unlock_reveal);

        let t2 = agent_session_send_turn(
            Arc::clone(&state),
            AgentSessionSendInput {
                session_id: started.session.id.clone(),
                content: "Attempt 2".to_string(),
                request_reveal: Some(true),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(t2.hint_level, 2);
        assert!(!t2.reveal_unlocked);
        assert!(!t2.can_unlock_reveal);

        // Turn 3 reaches L3 -> can_unlock_reveal becomes true!
        let t3 = agent_session_send_turn(
            Arc::clone(&state),
            AgentSessionSendInput {
                session_id: started.session.id.clone(),
                content: "Attempt 3".to_string(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(t3.hint_level, 3);
        assert!(!t3.reveal_unlocked);
        assert!(t3.can_unlock_reveal);

        // Turn 4 with request_reveal=true unlocks L4!
        let t4 = agent_session_send_turn(
            Arc::clone(&state),
            AgentSessionSendInput {
                session_id: started.session.id.clone(),
                content: "Please unlock the blocked step".to_string(),
                request_reveal: Some(true),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(t4.hint_level, 4);
        assert_eq!(t4.phase, "hint_tier_4");
        assert!(t4.reveal_unlocked);
        assert!(!t4.can_unlock_reveal);
    }

    #[tokio::test]
    async fn misconception_diagnostician_hides_private_answer_blocks_unverified_and_resolves_on_variant_pass() {
        let dir = tempdir().unwrap();
        let conn = open_db(&dir.path().join("diagnostician.db")).unwrap();
        let (course_id, kp_id, q_id, _chunk_id) = seed_course_kp_question(&conn);
        let now = now_millis();

        // Seed 2-hop prerequisite chain: kp_svd -> kp_psd -> kp_quad_form
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, title, summary, difficulty, importance, created_at, updated_at)
             VALUES ('kp_psd', ?1, 'Positive Semidefinite Matrices', 'x^T M x >= 0', 3, 4, ?2, ?2)",
            params![&course_id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, title, summary, difficulty, importance, created_at, updated_at)
             VALUES ('kp_quad_form', ?1, 'Quadratic Forms', 'Scalar x^T M x representation', 2, 3, ?2, ?2)",
            params![&course_id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point_prereq (kp_id, prereq_kp_id, strength) VALUES (?1, 'kp_psd', 0.95)",
            params![&kp_id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point_prereq (kp_id, prereq_kp_id, strength) VALUES ('kp_psd', 'kp_quad_form', 0.85)",
            [],
        )
        .unwrap();

        // Seed original wrong attempt + historical mistake + target open mistake
        let wrong_att_id = "att_orig_wrong_1".to_string();
        conn.execute(
            "INSERT INTO attempt (id, question_id, answer_json, is_correct, score, max_score, feedback, created_at, updated_at)
             VALUES (?1, ?2, '\"Because determinant can be positive\"', 0, 0.0, 1.0, 'Determinant sign does not guarantee PSD', ?3, ?3)",
            params![&wrong_att_id, &q_id, now],
        )
        .unwrap();

        let past_mistake_id = "mis_past_svd".to_string();
        conn.execute(
            "INSERT INTO mistake (id, course_id, question_id, kp_id, status, error_type, stem, flawed_rule, invariant_rule, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, 'resolved', 'concept_unclear', 'Past SVD sign confusion', 'Singular values equal raw eigenvalues of A', 'Singular values are sqrt of eigenvalues of A^T A >= 0', ?5, ?5)",
            params![&past_mistake_id, &course_id, &q_id, &kp_id, now - 5000],
        )
        .unwrap();

        let target_mistake_id = "mis_target_svd".to_string();
        conn.execute(
            "INSERT INTO mistake (id, course_id, question_id, attempt_id, kp_id, status, error_type, stem, notes, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 'open', 'knowledge_gap', 'Why are singular values of A always non-negative?', 'Confused with eigenvalues', ?6, ?6)",
            params![&target_mistake_id, &course_id, &q_id, &wrong_att_id, &kp_id, now],
        )
        .unwrap();

        let variant_q_id = "q_var_svd_1".to_string();
        let variant_pass_att_id = "att_var_svd_pass".to_string();

        let state = test_state(conn, dir.path());
        let server = MockServer::start().await;
        configure_mock_provider(&state, &server.uri());

        let calls = Arc::new(AtomicUsize::new(0));
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(SequenceJsonResponder {
                calls: Arc::clone(&calls),
                bodies: vec![
                    // Call 0 (Turn 1): check past mistakes & save root cause
                    json!({
                        "choices": [{
                            "message": {
                                "role": "assistant",
                                "content": null,
                                "tool_calls": [
                                    {
                                        "id": "d_call_1",
                                        "type": "function",
                                        "function": {
                                            "name": "list_past_mistakes_for_kp",
                                            "arguments": json!({ "kp_id": kp_id, "exclude_mistake_id": target_mistake_id }).to_string()
                                        }
                                    },
                                    {
                                        "id": "d_call_2",
                                        "type": "function",
                                        "function": {
                                            "name": "update_mistake_root_cause",
                                            "arguments": json!({
                                                "mistake_id": target_mistake_id,
                                                "error_type": "concept_unclear",
                                                "flawed_rule": "Singular values can be negative whenever A has negative eigenvalues",
                                                "invariant_rule": "Singular values are sqrt(lambda_i(A^T A)) and x^T A^T A x = ||Ax||^2 >= 0",
                                                "diagnosis": "Conflated raw eigenvalues of A with singular values derived from PSD A^T A"
                                            }).to_string()
                                        }
                                    }
                                ]
                            },
                            "finish_reason": "tool_calls"
                        }],
                        "usage": {"prompt_tokens": 50, "completion_tokens": 35}
                    }),
                    // Call 1 (Turn 1 final reply)
                    json!({
                        "choices": [{
                            "message": {
                                "role": "assistant",
                                "content": "I spotted a recurring pattern: treating singular values like raw eigenvalues of $A$. Even for $A = -I$, $A^T A = I$ so singular values stay $+1$."
                            },
                            "finish_reason": "stop"
                        }],
                        "usage": {"prompt_tokens": 60, "completion_tokens": 30}
                    }),
                    // Call 2 (Turn 2): attempts premature resolve_mistake_guarded with wrong original attempt -> BLOCKED, plus queues drill
                    json!({
                        "choices": [{
                            "message": {
                                "role": "assistant",
                                "content": null,
                                "tool_calls": [
                                    {
                                        "id": "d_call_block",
                                        "type": "function",
                                        "function": {
                                            "name": "resolve_mistake_guarded",
                                            "arguments": json!({
                                                "mistake_id": target_mistake_id,
                                                "verified_by_attempt_id": wrong_att_id
                                            }).to_string()
                                        }
                                    },
                                    {
                                        "id": "d_call_drill",
                                        "type": "function",
                                        "function": {
                                            "name": "queue_variant_drill",
                                            "arguments": json!({
                                                "mistake_id": target_mistake_id,
                                                "kp_id": kp_id,
                                                "focus_concept": "Compute singular values of negative diagonal matrix -2I"
                                            }).to_string()
                                        }
                                    }
                                ]
                            },
                            "finish_reason": "tool_calls"
                        }],
                        "usage": {"prompt_tokens": 70, "completion_tokens": 40}
                    }),
                    // Call 3 (Turn 2 final reply after guard blocked resolution)
                    json!({
                        "choices": [{
                            "message": {
                                "role": "assistant",
                                "content": "Resolution stays locked until you pass a linked variant question. I queued a variant drill targeting $A^T A$ positivity."
                            },
                            "finish_reason": "stop"
                        }],
                        "usage": {"prompt_tokens": 80, "completion_tokens": 25}
                    }),
                    // Call 4 (Turn 3): resolves cleanly with real passing linked variant attempt!
                    json!({
                        "choices": [{
                            "message": {
                                "role": "assistant",
                                "content": null,
                                "tool_calls": [{
                                    "id": "d_call_ok",
                                    "type": "function",
                                    "function": {
                                        "name": "resolve_mistake_guarded",
                                        "arguments": json!({
                                            "mistake_id": target_mistake_id,
                                            "verified_by_attempt_id": variant_pass_att_id
                                        }).to_string()
                                    }
                                }]
                            },
                            "finish_reason": "tool_calls"
                        }],
                        "usage": {"prompt_tokens": 85, "completion_tokens": 25}
                    }),
                    // Call 5 (Turn 3 final debrief)
                    json!({
                        "choices": [{
                            "message": {
                                "role": "assistant",
                                "content": "Verified! Your passing variant attempt confirms the invariant rule is locked in. Mistake resolved."
                            },
                            "finish_reason": "stop"
                        }],
                        "usage": {"prompt_tokens": 90, "completion_tokens": 20}
                    }),
                ],
            })
            .mount(&server)
            .await;

        let started = agent_session_start(
            Arc::clone(&state),
            AgentSessionStartInput {
                agent_id: "misconception-diagnostician".to_string(),
                mistake_id: Some(target_mistake_id.clone()),
                out_lang: Some("en-US".to_string()),
                generate_opening: Some(false),
                ..Default::default()
            },
        )
        .await
        .unwrap();

        assert_eq!(started.phase, "elicit_reasoning");
        assert_eq!(started.mistake_id.as_deref(), Some(target_mistake_id.as_str()));
        assert!(!started.mistake_resolved);
        let snap_json = serde_json::to_string(&started).unwrap();
        assert!(!snap_json.contains("SECRET_KEY_SIGMA_SQRT_EIGEN_ATA"));
        assert!(!snap_json.contains("SECRET_RUBRIC_PSD_CHECK"));
        assert!(!snap_json.contains("SECRET_EXPL_ATA_IS_PSD"));

        // Turn 1: updates root cause -> surfaced cleanly in snapshot
        let t1 = agent_session_send_turn(
            Arc::clone(&state),
            AgentSessionSendInput {
                session_id: started.session.id.clone(),
                content: "I thought singular values could be negative if A has negative eigenvalues.".to_string(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(t1.phase, "diagnose_root_cause");
        assert!(!t1.mistake_resolved);
        assert!(
            t1.flawed_rule
                .as_deref()
                .unwrap_or("")
                .contains("negative eigenvalues")
        );
        assert!(
            t1.invariant_rule
                .as_deref()
                .unwrap_or("")
                .contains("||Ax||^2 >= 0")
        );

        // Turn 2: unverified resolve_mistake_guarded is PHYSICALLY BLOCKED!
        let t2 = agent_session_send_turn(
            Arc::clone(&state),
            AgentSessionSendInput {
                session_id: started.session.id.clone(),
                content: "Got it, please mark this mistake resolved now!".to_string(),
                finish_audit: Some(true),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert!(!t2.completed);
        assert!(!t2.mistake_resolved);
        assert_eq!(t2.phase, "gate_with_variant");
        assert!(t2.tool_events.iter().any(|ev| ev.tool_name == "resolve_mistake_guarded" && ev.is_error));

        // Simulate learner passing a linked mistake_variant question
        {
            let conn = state.db.lock().unwrap();
            let status_before: String = conn
                .query_row(
                    "SELECT status FROM mistake WHERE id = ?1",
                    [&target_mistake_id],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(status_before, "open");

            conn.execute(
                "INSERT INTO question (id, course_id, source, kind, difficulty, stem, options_json, answer_key, created_at, updated_at)
                 VALUES (?1, ?2, 'variant', 'short_answer', 'intermediate', 'Find singular values of -2I', '[]', '2', ?3, ?3)",
                params![&variant_q_id, &course_id, now],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO mistake_variant (mistake_id, question_id, created_at) VALUES (?1, ?2, ?3)",
                params![&target_mistake_id, &variant_q_id, now],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO attempt (id, question_id, answer_json, is_correct, score, max_score, created_at, updated_at)
                 VALUES (?1, ?2, '\"2\"', 1, 1.0, 1.0, ?3, ?3)",
                params![&variant_pass_att_id, &variant_q_id, now],
            )
            .unwrap();
        }

        // Turn 3: resolve_mistake_guarded succeeds with verified variant attempt!
        let t3 = agent_session_send_turn(
            Arc::clone(&state),
            AgentSessionSendInput {
                session_id: started.session.id.clone(),
                content: "I just passed the variant question (-2I has singular values 2)!".to_string(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert!(t3.completed);
        assert!(t3.mistake_resolved);
        assert_eq!(t3.phase, "conclude");
        assert_eq!(
            t3.verified_by_attempt_id.as_deref(),
            Some(variant_pass_att_id.as_str())
        );

        let fetched = agent_session_get(state.as_ref(), &started.session.id).unwrap();
        assert!(fetched.mistake_resolved);
        assert_eq!(
            fetched.verified_by_attempt_id.as_deref(),
            Some(variant_pass_att_id.as_str())
        );
        assert_eq!(calls.load(Ordering::SeqCst), 6);

        // Verify Turn 3 actually received LIVE variant-gate status (not stale pre-hydrated snapshot!)
        let recorded = server.received_requests().await.unwrap();
        assert_eq!(recorded.len(), 6);
        let turn1_body = String::from_utf8_lossy(&recorded[0].body);
        assert!(
            turn1_body.contains("NO linked mistake_variant questions exist yet"),
            "Turn 1 should see no linked variants yet"
        );
        assert!(!turn1_body.contains(&variant_pass_att_id));

        let turn3_body = String::from_utf8_lossy(&recorded[4].body);
        assert!(
            turn3_body.contains(&variant_pass_att_id),
            "Turn 3 system prompt must include newly passed variant attempt id '{variant_pass_att_id}'"
        );
        assert!(
            turn3_body.contains("passed=true"),
            "Turn 3 system prompt must reflect live passed=true variant status"
        );
        assert!(
            !turn3_body.contains("NO linked mistake_variant questions exist yet"),
            "Turn 3 must NOT contain stale frozen no-variant text"
        );
    }

    #[tokio::test]
    async fn feynman_examiner_transfer_defense_mode_records_transfer_evidence() {
        let dir = tempdir().unwrap();
        let conn = open_db(&dir.path().join("transfer_defense.db")).unwrap();
        let (_course_id, kp_id, _q_id, _chunk_id) = seed_course_kp_question(&conn);
        let state = test_state(conn, dir.path());

        let server = MockServer::start().await;
        configure_mock_provider(&state, &server.uri());

        let calls = Arc::new(AtomicUsize::new(0));
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(SequenceJsonResponder {
                calls: Arc::clone(&calls),
                bodies: vec![
                    // Call 0: Turn 1 (finish_audit) calls record_teachback_evidence WITHOUT explicit source_kind
                    // -> backend deterministically records source_kind = "transfer" because defenseMode == true!
                    json!({
                        "choices": [{
                            "message": {
                                "role": "assistant",
                                "content": null,
                                "tool_calls": [{
                                    "id": "td_1",
                                    "type": "function",
                                    "function": {
                                        "name": "record_teachback_evidence",
                                        "arguments": json!({
                                            "kp_id": kp_id,
                                            "score": 0.91,
                                            "transfer_score": 0.94,
                                            "confidence": 5
                                        }).to_string()
                                    }
                                }]
                            },
                            "finish_reason": "tool_calls"
                        }],
                        "usage": {"prompt_tokens": 50, "completion_tokens": 30}
                    }),
                    // Call 1: Final debrief
                    json!({
                        "choices": [{
                            "message": {
                                "role": "assistant",
                                "content": "Strong transfer defense! You caught the non-square assumption bug in Step 3."
                            },
                            "finish_reason": "stop"
                        }],
                        "usage": {"prompt_tokens": 60, "completion_tokens": 25}
                    }),
                ],
            })
            .mount(&server)
            .await;

        let started = agent_session_start(
            Arc::clone(&state),
            AgentSessionStartInput {
                agent_id: "feynman-examiner".to_string(),
                kp_id: Some(kp_id.clone()),
                defense_mode: Some(true),
                transfer_context: Some(
                    "Spot the Flaw Step 3 claimed every m x n matrix admits eigendecomposition.".to_string(),
                ),
                out_lang: Some("en-US".to_string()),
                generate_opening: Some(false),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert!(started.defense_mode);

        let finished = agent_session_send_turn(
            Arc::clone(&state),
            AgentSessionSendInput {
                session_id: started.session.id.clone(),
                content: "Step 3 is flawed because eigendecomposition requires square matrices; we need SVD for rectangular m x n matrices.".to_string(),
                finish_audit: Some(true),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert!(finished.completed);
        assert!(finished.defense_mode);
        assert!(
            finished
                .tool_events
                .iter()
                .any(|ev| ev.summary.contains("transfer defense"))
        );

        let conn = state.db.lock().unwrap();
        let evs = list_learning_evidence_for_kp(&conn, &kp_id, None).unwrap();
        assert_eq!(evs.len(), 1);
        assert_eq!(evs[0].source_kind.as_str(), "transfer");
    }

    #[tokio::test]
    async fn r2_01_opening_turns_combine_rendered_user_section_with_persona_opening() {
        let dir = tempdir().unwrap();
        let conn = open_db(&dir.path().join("r2_01.db")).unwrap();
        let (_course_id, kp_id, q_id, _chunk_id) = seed_course_kp_question(&conn);
        let mistake_id = "mis_r2_01".to_string();
        let now = now_millis();
        conn.execute(
            "INSERT INTO mistake (id, course_id, question_id, kp_id, status, error_type, error_reason, stem, created_at, updated_at)
             VALUES (?1, (SELECT course_id FROM question WHERE id = ?2), ?2, ?3, 'open', 'wrong_attempt', 'wrong_attempt', 'Why are singular values non-negative?', ?4, ?4)",
            params![&mistake_id, &q_id, &kp_id, now],
        )
        .unwrap();
        let state = test_state(conn, dir.path());
        let server = MockServer::start().await;
        configure_mock_provider(&state, &server.uri());

        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "choices": [{
                    "message": { "role": "assistant", "content": "Opening question." },
                    "finish_reason": "stop"
                }],
                "usage": { "prompt_tokens": 20, "completion_tokens": 10 }
            })))
            .mount(&server)
            .await;

        // 1. Socratic Coach with question_id (non-empty user section)
        agent_session_start(
            Arc::clone(&state),
            AgentSessionStartInput {
                agent_id: "socratic-coach".to_string(),
                question_id: Some(q_id.clone()),
                out_lang: Some("en-US".to_string()),
                generate_opening: Some(true),
                ..Default::default()
            },
        )
        .await
        .unwrap();

        // 2. Feynman Examiner standard mode with kp_id
        agent_session_start(
            Arc::clone(&state),
            AgentSessionStartInput {
                agent_id: "feynman-examiner".to_string(),
                kp_id: Some(kp_id.clone()),
                defense_mode: Some(false),
                out_lang: Some("en-US".to_string()),
                generate_opening: Some(true),
                ..Default::default()
            },
        )
        .await
        .unwrap();

        // 3. Feynman Examiner transfer defense mode
        agent_session_start(
            Arc::clone(&state),
            AgentSessionStartInput {
                agent_id: "feynman-examiner".to_string(),
                kp_id: Some(kp_id.clone()),
                defense_mode: Some(true),
                transfer_context: Some("Spot-the-Flaw Step 2 matrix inverse assumption".to_string()),
                out_lang: Some("en-US".to_string()),
                generate_opening: Some(true),
                ..Default::default()
            },
        )
        .await
        .unwrap();

        // 4. Misconception Diagnostician with mistake_id
        agent_session_start(
            Arc::clone(&state),
            AgentSessionStartInput {
                agent_id: "misconception-diagnostician".to_string(),
                mistake_id: Some(mistake_id),
                out_lang: Some("en-US".to_string()),
                generate_opening: Some(true),
                ..Default::default()
            },
        )
        .await
        .unwrap();

        let reqs = server.received_requests().await.unwrap();
        assert_eq!(reqs.len(), 4);
        let bodies: Vec<String> = reqs
            .iter()
            .map(|r| String::from_utf8_lossy(&r.body).to_string())
            .collect();

        assert!(bodies[0].contains("Why are singular values of A always non-negative?"));
        assert!(bodies[0].contains("Start our Socratic session cleanly without spoiling the answer"));

        assert!(bodies[1].contains("Singular Value Decomposition"));
        assert!(bodies[1].contains("Open the Feynman teach-back warmly as a curious peer"));

        assert!(bodies[2].contains("Spot-the-Flaw Step 2 matrix inverse assumption"));
        assert!(bodies[2].contains("Open our cross-KP transfer & Spot-the-Flaw defense"));

        assert!(bodies[3].contains("Why are singular values non-negative?"));
        assert!(bodies[3].contains("ask me 1 concise clinical question to help reconstruct"));
    }

    #[tokio::test]
    async fn r2_02_escalation_role_uses_reasoner_on_high_stakes_and_falls_back_to_main() {
        let registry = AgentRegistry::builtin();
        let socratic = registry.get("socratic-coach").unwrap();
        let feynman = registry.get("feynman-examiner").unwrap();
        let diag = registry.get("misconception-diagnostician").unwrap();

        let mut st = AgentSessionState {
            phase: "diagnose".to_string(),
            hint_level: 0,
            max_hint_level: 4,
            turn_count: 0,
            probe_count: 0,
            completed: false,
            reveal_unlocked: false,
            out_lang: "en-US".to_string(),
            course_id: None,
            kp_id: None,
            question_id: None,
            mistake_id: None,
            target_title: None,
            target_prompt_text: None,
            learner_draft: None,
            selected_text: None,
            flawed_rule: None,
            invariant_rule: None,
            mistake_error_type: None,
            mistake_resolved: false,
            verified_by_attempt_id: None,
            defense_mode: false,
            transfer_context: None,
            private_answer_key: None,
            private_explanation: None,
            private_rubric: None,
            private_ground_truth: None,
            pre_hydrated_context: None,
            tool_calls_used: 0,
            tool_events: Vec::new(),
            summary: None,
            epistemic_mode: None,
        };

        assert_eq!(effective_role_for_turn(socratic, &st), ModelRole::Main);
        st.phase = "hint_tier_4".to_string();
        assert_eq!(effective_role_for_turn(socratic, &st), ModelRole::Reasoner);
        st.phase = "verify_transfer".to_string();
        assert_eq!(effective_role_for_turn(socratic, &st), ModelRole::Reasoner);

        st.phase = "elicit_explanation".to_string();
        st.defense_mode = false;
        assert_eq!(effective_role_for_turn(feynman, &st), ModelRole::Main);
        st.phase = "rubric_audit".to_string();
        assert_eq!(effective_role_for_turn(feynman, &st), ModelRole::Reasoner);
        st.phase = "elicit_explanation".to_string();
        st.defense_mode = true;
        assert_eq!(effective_role_for_turn(feynman, &st), ModelRole::Reasoner);

        st.defense_mode = false;
        st.phase = "elicit_reasoning".to_string();
        assert_eq!(effective_role_for_turn(diag, &st), ModelRole::Main);
        st.phase = "diagnose_root_cause".to_string();
        assert_eq!(effective_role_for_turn(diag, &st), ModelRole::Reasoner);
        st.phase = "refutation_repair".to_string();
        assert_eq!(effective_role_for_turn(diag, &st), ModelRole::Reasoner);

        // Verify resolve_agent_provider falls back to Main when Reasoner is unconfigured,
        // and uses Reasoner when Reasoner IS configured.
        let dir = tempdir().unwrap();
        let conn = open_db(&dir.path().join("r2_02.db")).unwrap();
        let (_course_id, kp_id, _q_id, _chunk_id) = seed_course_kp_question(&conn);
        let state = test_state(conn, dir.path());
        configure_mock_provider(&state, "http://127.0.0.1:9");

        let started = agent_session_start(
            Arc::clone(&state),
            AgentSessionStartInput {
                agent_id: "feynman-examiner".to_string(),
                kp_id: Some(kp_id),
                defense_mode: Some(true),
                out_lang: Some("en-US".to_string()),
                generate_opening: Some(false),
                ..Default::default()
            },
        )
        .await
        .unwrap();

        let (row, parsed_state) = {
            let conn = state.db.lock().unwrap();
            let row = agent_session_get_row(&conn, &started.session.id).unwrap();
            let parsed = parse_session_state(&row.state_json, feynman).unwrap();
            (row, parsed)
        };

        // Only Main configured -> resolves Main's model cleanly and reports actual fallback role Main
        let (_pid1, model1, role1, _prov1, cw1, _) =
            resolve_agent_provider(&state, &row.session, feynman, &parsed_state).unwrap();
        assert_eq!(role1, ModelRole::Main);
        assert_eq!(model1, "mock-agent-model");
        assert_eq!(cw1, 32_000);

        // Configure distinct Reasoner model -> escalates to reasoner model
        {
            let conn = state.db.lock().unwrap();
            let mut app_settings = crate::settings::get_settings(&conn).unwrap();
            let main_ref = app_settings.roles.get(&ModelRole::Main).unwrap().clone();
            set_model_caps(
                &conn,
                &main_ref.provider_id,
                "reasoner-model-v2",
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
                ModelRole::Reasoner,
                ModelRef {
                    provider_id: main_ref.provider_id,
                    model: "reasoner-model-v2".to_string(),
                },
            );
            set_settings(&conn, &app_settings).unwrap();
        }
        let (_pid2, model2, role2, _prov2, cw2, _) =
            resolve_agent_provider(&state, &row.session, feynman, &parsed_state).unwrap();
        assert_eq!(role2, ModelRole::Reasoner);
        assert_eq!(model2, "reasoner-model-v2");
        assert_eq!(cw2, 64_000);
    }

    #[tokio::test]
    async fn r2_03_material_scope_socratic_hydrates_course_and_kps_and_ignores_research_library() {
        let dir = tempdir().unwrap();
        let conn = open_db(&dir.path().join("r2_03_sess.db")).unwrap();
        let (course_id, kp_id, _q_id, _chunk_id) = seed_course_kp_question(&conn);
        let now = now_millis();

        // Also seed a research library material that must NOT resolve course_id
        conn.execute(
            "INSERT OR IGNORE INTO course (id, title, is_implicit, created_at, updated_at)
             VALUES (?1, 'Research Library', 2, ?2, ?2)",
            params![crate::db::RESEARCH_LIBRARY_COURSE_ID, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
             VALUES ('mat_res_lib', ?1, 'pdf', 'Arxiv Paper.pdf', '/tmp/arx.pdf', 'sha-arx', 10, 'ready', ?2, ?2)",
            params![crate::db::RESEARCH_LIBRARY_COURSE_ID, now],
        )
        .unwrap();

        let state = test_state(conn, dir.path());
        let registry = AgentRegistry::builtin();
        let socratic = registry.get("socratic-coach").unwrap();

        let hydrated = {
            let conn = state.db.lock().unwrap();
            pre_hydrate_session_init(
                &conn,
                socratic,
                &AgentSessionStartInput {
                    agent_id: "socratic-coach".to_string(),
                    scope_kind: Some("material".to_string()),
                    scope_id: Some("mat_la_agent".to_string()),
                    selected_text: Some("Every real matrix admits an SVD.".to_string()),
                    out_lang: Some("en-US".to_string()),
                    ..Default::default()
                },
            )
            .unwrap()
        };

        assert_eq!(hydrated.create_input.material_id.as_deref(), Some("mat_la_agent"));
        assert_eq!(hydrated.state.course_id.as_deref(), Some(course_id.as_str()));
        let ctx = hydrated.state.pre_hydrated_context.as_deref().unwrap_or("");
        assert!(ctx.contains(&kp_id), "expected hydrated KP id in context: {ctx}");
        assert!(ctx.contains("Singular Value Decomposition"));
        assert!(ctx.contains("Course: Linear Algebra"));

        // Research library material must NOT hydrate __research_library__ as course_id
        let res_hydrated = {
            let conn = state.db.lock().unwrap();
            pre_hydrate_session_init(
                &conn,
                socratic,
                &AgentSessionStartInput {
                    agent_id: "socratic-coach".to_string(),
                    scope_kind: Some("material".to_string()),
                    scope_id: Some("mat_res_lib".to_string()),
                    selected_text: Some("Attention excerpt".to_string()),
                    out_lang: Some("en-US".to_string()),
                    ..Default::default()
                },
            )
            .unwrap()
        };
        assert!(res_hydrated.state.course_id.is_none());
        assert!(
            !res_hydrated
                .state
                .pre_hydrated_context
                .as_deref()
                .unwrap_or("")
                .contains("__research_library__")
        );
    }

    #[test]
    fn r2_04_course_scope_defense_hydrates_kps_and_feynman_templates_render_defense_mode() {
        let dir = tempdir().unwrap();
        let conn = open_db(&dir.path().join("r2_04.db")).unwrap();
        let (course_id, kp_id, _q_id, _chunk_id) = seed_course_kp_question(&conn);
        let registry = AgentRegistry::builtin();
        let feynman = registry.get("feynman-examiner").unwrap();

        let hydrated = pre_hydrate_session_init(
            &conn,
            feynman,
            &AgentSessionStartInput {
                agent_id: "feynman-examiner".to_string(),
                scope_kind: Some("course".to_string()),
                scope_id: Some(course_id.clone()),
                defense_mode: Some(true),
                transfer_context: Some("Spot the flaw in rank-1 SVD truncation".to_string()),
                out_lang: Some("en-US".to_string()),
                ..Default::default()
            },
        )
        .unwrap();

        assert!(hydrated.state.defense_mode);
        assert_eq!(hydrated.state.course_id.as_deref(), Some(course_id.as_str()));
        let pre = hydrated.state.pre_hydrated_context.as_deref().unwrap_or("");
        assert!(pre.contains(&kp_id), "expected course KP id in defense context: {pre}");
        assert!(pre.contains("Singular Value Decomposition"));

        for (lang, expected_defense_marker) in [
            ("en-US", "Transfer Defense"),
            ("zh-CN", "迁移答辩"),
        ] {
            let rendered_on = feynman
                .render_prompt(
                    lang,
                    &json!({
                        "state": { "phase": "elicit_explanation", "probe_count": 0, "defense_mode": true },
                        "preHydratedContext": pre,
                        "targetKnowledgePoint": "Cross-KP Defense",
                        "learnerInput": null,
                    }),
                )
                .unwrap();
            assert!(
                rendered_on.contains(expected_defense_marker),
                "expected defense_mode block in {lang} template"
            );

            let rendered_off = feynman
                .render_prompt(
                    lang,
                    &json!({
                        "state": { "phase": "elicit_explanation", "probe_count": 0, "defense_mode": false },
                        "preHydratedContext": pre,
                        "targetKnowledgePoint": "SVD",
                        "learnerInput": null,
                    }),
                )
                .unwrap();
            assert!(
                !rendered_off.contains(expected_defense_marker),
                "did not expect defense_mode block when defense_mode=false in {lang}"
            );
        }
    }

    #[tokio::test]
    async fn r2_05_debrief_directive_avoids_duplicate_record_and_empty_final_text_uses_fallback() {
        let registry = AgentRegistry::builtin();
        let feynman = registry.get("feynman-examiner").unwrap();

        let make_state = |phase: &str, defense_mode: bool| AgentSessionState {
            phase: phase.to_string(),
            hint_level: 0,
            max_hint_level: 0,
            turn_count: 3,
            probe_count: 2,
            completed: phase == "debrief",
            reveal_unlocked: false,
            out_lang: "en-US".to_string(),
            course_id: Some("c1".to_string()),
            kp_id: Some("kp_svd".to_string()),
            question_id: None,
            mistake_id: None,
            target_title: Some("SVD".to_string()),
            target_prompt_text: Some("SVD".to_string()),
            learner_draft: None,
            selected_text: None,
            flawed_rule: None,
            invariant_rule: None,
            mistake_error_type: None,
            mistake_resolved: false,
            verified_by_attempt_id: None,
            defense_mode,
            transfer_context: None,
            private_answer_key: None,
            private_explanation: None,
            private_rubric: None,
            private_ground_truth: None,
            pre_hydrated_context: None,
            tool_calls_used: 1,
            tool_events: Vec::new(),
            summary: None,
            epistemic_mode: None,
        };

        let (sys_audit, usr_audit) =
            render_agent_prompts(feynman, &make_state("rubric_audit", false), Some("Done"), None)
                .unwrap();
        assert!(usr_audit.contains("Call `record_teachback_evidence`"));
        assert!(!sys_audit.contains("Probing Rounds Completed"));

        for dm in [false, true] {
            let mut st_audit = make_state("rubric_audit", dm);
            let mut st_debrief = make_state("debrief", dm);
            if dm {
                st_audit.transfer_context =
                    Some("Part B Step 3 divides by det(A) without checking invertibility.".to_string());
                st_debrief.transfer_context = st_audit.transfer_context.clone();
            }
            let (sys_dm_audit, usr_dm_audit) =
                render_agent_prompts(feynman, &st_audit, Some("Done"), None).unwrap();
            let (sys_debrief, usr_debrief) = render_agent_prompts(
                feynman,
                &st_debrief,
                Some("Follow-up question about singular values?"),
                None,
            )
            .unwrap();
            assert_eq!(
                sys_dm_audit, sys_debrief,
                "System prompt (defense_mode={dm}) must remain byte-identical across phases for KV-cache reuse"
            );
            if dm {
                assert!(usr_dm_audit.contains("Part B Step 3 divides by det(A)"));
            } else {
                assert_eq!(sys_audit, sys_debrief);
                assert!(!usr_dm_audit.contains("Transfer Challenge Artifact Context"));
            }
            assert!(
                usr_debrief.contains("Do NOT call `record_teachback_evidence` again"),
                "debrief (defense_mode={dm}) must prohibit duplicate record_teachback_evidence"
            );
        }

        // Test empty final_text fallback in execute_agent_llm_turn:
        // Case A: round 0 has non-empty assistant text + tool call, round 1 stops with empty string -> keeps round 0 text
        // Case B: round 0 has null content + tool call, round 1 stops with whitespace -> falls back to tool summary
        let dir = tempdir().unwrap();
        let conn = open_db(&dir.path().join("r2_05.db")).unwrap();
        let (_course_id, kp_id, q_id, _chunk_id) = seed_course_kp_question(&conn);
        let state = test_state(conn, dir.path());
        let server = MockServer::start().await;
        configure_mock_provider(&state, &server.uri());

        let calls = Arc::new(AtomicUsize::new(0));
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(SequenceJsonResponder {
                calls: Arc::clone(&calls),
                bodies: vec![
                    // Case A Round 0: non-empty text + tool call
                    json!({
                        "choices": [{
                            "message": {
                                "role": "assistant",
                                "content": "Checking your prerequisite mastery before next hint.",
                                "tool_calls": [{
                                    "id": "tc_a1",
                                    "type": "function",
                                    "function": {
                                        "name": "get_kp_mastery_and_prereqs",
                                        "arguments": json!({ "kp_id": kp_id }).to_string()
                                    }
                                }]
                            },
                            "finish_reason": "tool_calls"
                        }],
                        "usage": { "prompt_tokens": 30, "completion_tokens": 20 }
                    }),
                    // Case A Round 1: empty stop
                    json!({
                        "choices": [{
                            "message": { "role": "assistant", "content": "   " },
                            "finish_reason": "stop"
                        }],
                        "usage": { "prompt_tokens": 40, "completion_tokens": 1 }
                    }),
                    // Case B Round 0: null content + log_scaffolding_session
                    json!({
                        "choices": [{
                            "message": {
                                "role": "assistant",
                                "content": null,
                                "tool_calls": [{
                                    "id": "tc_b1",
                                    "type": "function",
                                    "function": {
                                        "name": "log_scaffolding_session",
                                        "arguments": json!({ "kp_id": kp_id, "score": 0.88, "hints_used": 1 }).to_string()
                                    }
                                }]
                            },
                            "finish_reason": "tool_calls"
                        }],
                        "usage": { "prompt_tokens": 40, "completion_tokens": 20 }
                    }),
                    // Case B Round 1: empty stop
                    json!({
                        "choices": [{
                            "message": { "role": "assistant", "content": "" },
                            "finish_reason": "stop"
                        }],
                        "usage": { "prompt_tokens": 50, "completion_tokens": 0 }
                    }),
                ],
            })
            .mount(&server)
            .await;

        let started = agent_session_start(
            Arc::clone(&state),
            AgentSessionStartInput {
                agent_id: "socratic-coach".to_string(),
                question_id: Some(q_id),
                out_lang: Some("en-US".to_string()),
                generate_opening: Some(false),
                ..Default::default()
            },
        )
        .await
        .unwrap();

        let turn_a = agent_session_send_turn(
            Arc::clone(&state),
            AgentSessionSendInput {
                session_id: started.session.id.clone(),
                content: "Can you check my prereqs?".to_string(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        let last_a = turn_a.messages.last().unwrap();
        assert_eq!(last_a.role, "assistant");
        assert_eq!(
            last_a.content,
            "Checking your prerequisite mastery before next hint."
        );

        let turn_b = agent_session_send_turn(
            Arc::clone(&state),
            AgentSessionSendInput {
                session_id: started.session.id.clone(),
                content: "Got it, ||Ax||^2 >= 0!".to_string(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        let last_b = turn_b.messages.last().unwrap();
        assert_eq!(last_b.role, "assistant");
        assert!(
            !last_b.content.trim().is_empty(),
            "empty tool-only stop must persist non-empty fallback summary"
        );
        assert!(last_b.content.contains("Logged scaffolding evidence"));
    }

    #[tokio::test]
    async fn agent_session_llm_failure_leaves_phase_and_messages_uncorrupted() {
        let dir = tempdir().unwrap();
        let conn = open_db(&dir.path().join("atomic_rollback.db")).unwrap();
        let (_course_id, kp_id, q_id, _chunk_id) = seed_course_kp_question(&conn);
        let state = test_state(conn, dir.path());

        let server = MockServer::start().await;
        configure_mock_provider(&state, &server.uri());

        struct ToolThenFailResponder {
            calls: Arc<AtomicUsize>,
            kp_id: String,
        }
        impl Respond for ToolThenFailResponder {
            fn respond(&self, _req: &Request) -> ResponseTemplate {
                let idx = self.calls.fetch_add(1, Ordering::SeqCst);
                match idx {
                    // Round 0 returns a read-only tool call, then Round 1 fails with HTTP 500!
                    0 => ResponseTemplate::new(200).set_body_json(json!({
                        "choices": [{
                            "message": {
                                "role": "assistant",
                                "content": null,
                                "tool_calls": [{
                                    "id": "tc_fail_r0",
                                    "type": "function",
                                    "function": {
                                        "name": "get_kp_mastery_and_prereqs",
                                        "arguments": json!({ "kp_id": self.kp_id }).to_string()
                                    }
                                }]
                            },
                            "finish_reason": "tool_calls"
                        }],
                        "usage": { "prompt_tokens": 20, "completion_tokens": 10 }
                    })),
                    1 => ResponseTemplate::new(500).set_body_json(json!({
                        "error": { "message": "upstream gateway boom", "type": "server_error" }
                    })),
                    _ => ResponseTemplate::new(200).set_body_json(json!({
                        "choices": [{
                            "message": {
                                "role": "assistant",
                                "content": "Recovered cleanly on retry: what does positive semidefiniteness tell you?"
                            },
                            "finish_reason": "stop"
                        }],
                        "usage": { "prompt_tokens": 30, "completion_tokens": 18 }
                    })),
                }
            }
        }

        let calls = Arc::new(AtomicUsize::new(0));
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(ToolThenFailResponder {
                calls: Arc::clone(&calls),
                kp_id,
            })
            .mount(&server)
            .await;

        let started = agent_session_start(
            Arc::clone(&state),
            AgentSessionStartInput {
                agent_id: "socratic-coach".to_string(),
                question_id: Some(q_id),
                out_lang: Some("en-US".to_string()),
                generate_opening: Some(false),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(started.phase, "diagnose");
        assert_eq!(started.turn_count, 0);
        assert_eq!(started.hint_level, 0);

        // Failing turn MUST NOT advance persisted phase/turn_count/hint_level or leave orphan messages
        let err = agent_session_send_turn(
            Arc::clone(&state),
            AgentSessionSendInput {
                session_id: started.session.id.clone(),
                content: "My first attempt that hits upstream 500".to_string(),
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
        assert!(!err.message.is_empty());

        let after_fail = agent_session_get(state.as_ref(), &started.session.id).unwrap();
        assert_eq!(after_fail.phase, "diagnose");
        assert_eq!(after_fail.turn_count, 0);
        assert_eq!(after_fail.hint_level, 0);
        assert!(after_fail.messages.is_empty());
        {
            let conn = state.db.lock().unwrap();
            let all_msgs = agent_messages_list_all(&conn, &started.session.id).unwrap();
            assert!(
                all_msgs.is_empty(),
                "transient internal tool messages must be cleaned up on failed turn"
            );
        }

        // Subsequent retry starts cleanly from turn 1 / hint_tier_1
        let recovered = agent_session_send_turn(
            Arc::clone(&state),
            AgentSessionSendInput {
                session_id: started.session.id.clone(),
                content: "Retrying my first attempt".to_string(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(recovered.phase, "hint_tier_1");
        assert_eq!(recovered.turn_count, 1);
        assert_eq!(recovered.hint_level, 1);
        assert_eq!(recovered.messages.len(), 2);
    }

    #[tokio::test]
    async fn agent_session_kv_cache_prefix_concurrency_epistemic_and_context_budget() {
        let dir = tempdir().unwrap();
        let conn = open_db(&dir.path().join("kv_epistemic_budget.db")).unwrap();
        let (_course_id, _kp_id, q_id, chunk_id) = seed_course_kp_question(&conn);
        let state = test_state(conn, dir.path());

        let server = MockServer::start().await;
        configure_mock_provider(&state, &server.uri());
        // Configure a tight context window (900 tokens) to exercise sliding history trimming
        {
            let conn = state.db.lock().unwrap();
            let app_settings = crate::settings::get_settings(&conn).unwrap();
            let main_ref = app_settings.roles.get(&ModelRole::Main).unwrap();
            set_model_caps(
                &conn,
                &main_ref.provider_id,
                &main_ref.model,
                &ModelCaps {
                    vision: false,
                    json: true,
                    tools: true,
                    reasoning: false,
                    context_window: Some(900),
                },
            )
            .unwrap();
        }

        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_delay(std::time::Duration::from_millis(25))
                    .set_body_json(json!({
                        "choices": [{
                            "message": {
                                "role": "assistant",
                                "content": format!(
                                    "我们猜想奇异值分解满足非负约束 [[cite:{chunk_id}|p.4]]，但伪造引用 [cite:ck_hallucinated_999|p.1] 与 doi: 10.9999/fake-paper-2026 会被拦截。"
                                )
                            },
                            "finish_reason": "stop"
                        }],
                        "usage": { "prompt_tokens": 45, "completion_tokens": 30 }
                    })),
            )
            .mount(&server)
            .await;

        let started = agent_session_start(
            Arc::clone(&state),
            AgentSessionStartInput {
                agent_id: "socratic-coach".to_string(),
                question_id: Some(q_id),
                out_lang: Some("zh-CN".to_string()),
                epistemic_mode: Some(EpistemicMode::Exploration),
                generate_opening: Some(false),
                ..Default::default()
            },
        )
        .await
        .unwrap();

        // Fire two concurrent turns on the SAME session_id: per-session mutex must serialize them cleanly
        let s1 = Arc::clone(&state);
        let s2 = Arc::clone(&state);
        let sid1 = started.session.id.clone();
        let sid2 = started.session.id.clone();
        let long_msg_1 = format!("EARLY_TURN_MARKER_ALPHA {}", "矩阵奇异值推导分析 ".repeat(60));
        let long_msg_2 = format!("SECOND_TURN_MARKER_BETA {}", "正定对称矩阵特征值验证 ".repeat(60));
        let (r1, r2) = tokio::join!(
            agent_session_send_turn(
                s1,
                AgentSessionSendInput {
                    session_id: sid1,
                    content: long_msg_1,
                    ..Default::default()
                }
            ),
            agent_session_send_turn(
                s2,
                AgentSessionSendInput {
                    session_id: sid2,
                    content: long_msg_2,
                    ..Default::default()
                }
            )
        );
        let _ = r1.unwrap();
        let _ = r2.unwrap();

        // Send a 3rd turn so sliding window trims earliest turn under the 900-token context window
        let snap3 = agent_session_send_turn(
            Arc::clone(&state),
            AgentSessionSendInput {
                session_id: started.session.id.clone(),
                content: "LATEST_TURN_MARKER_GAMMA 请继续提示下一步".to_string(),
                ..Default::default()
            },
        )
        .await
        .unwrap();

        assert_eq!(snap3.turn_count, 3);
        assert_eq!(snap3.hint_level, 3);
        assert_eq!(snap3.phase, "hint_tier_3");
        assert_eq!(snap3.messages.len(), 6);

        // Verify Exploration epistemic_mode auto-tagged `[待验证假设]`, preserved real chunkId, and scrubbed fake chunkId & fake DOI!
        let last_reply = &snap3.messages.last().unwrap().content;
        assert!(
            last_reply.contains("[待验证假设]"),
            "Exploration mode should auto-badge speculative line: {last_reply}"
        );
        assert!(
            last_reply.contains(&format!("[[cite:{chunk_id}|p.4]]")),
            "Verified DB chunk citation must survive: {last_reply}"
        );
        assert!(
            !last_reply.contains("[[cite:ck_hallucinated_999"),
            "Fabricated chunkId must be scrubbed: {last_reply}"
        );
        assert!(
            last_reply.contains("[拦截未核实标识: 10.9999/fake-paper-2026]"),
            "Fabricated DOI must be blocked: {last_reply}"
        );
        assert!(
            snap3
                .tool_events
                .iter()
                .any(|e| e.tool_name == "epistemic_guard" && e.is_error)
        );

        // Inspect captured upstream requests:
        // (1) System message (`messages[0]`) is 100% byte-identical across all 3 turns (KV-cache prefix stability)
        // (2) Under the tight 900-token window, Turn 3 dropped `EARLY_TURN_MARKER_ALPHA` from prompt history
        let reqs = server.received_requests().await.unwrap();
        assert_eq!(reqs.len(), 3);
        let b0: serde_json::Value = serde_json::from_slice(&reqs[0].body).unwrap();
        let b1: serde_json::Value = serde_json::from_slice(&reqs[1].body).unwrap();
        let b2: serde_json::Value = serde_json::from_slice(&reqs[2].body).unwrap();
        let sys0 = b0["messages"][0]["content"].as_str().unwrap();
        let sys1 = b1["messages"][0]["content"].as_str().unwrap();
        let sys2 = b2["messages"][0]["content"].as_str().unwrap();
        assert_eq!(sys0, sys1);
        assert_eq!(sys1, sys2);

        let req3_str = String::from_utf8_lossy(&reqs[2].body);
        assert!(req3_str.contains("LATEST_TURN_MARKER_GAMMA"));
        assert!(
            !req3_str.contains("EARLY_TURN_MARKER_ALPHA"),
            "Sliding token budget should trim oldest turn from prompt under tight context_window"
        );
    }

    #[tokio::test]
    async fn agent_session_send_turn_with_events_streams_reasoning_text_and_tool_lifecycle() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("stream_session.sqlite");
        let conn = open_db(&db_path).unwrap();
        let (course_id, kp_id, _q_id, _chunk_id) = seed_course_kp_question(&conn);

        struct SeqSseResponder {
            calls: Arc<AtomicUsize>,
            streams: Vec<String>,
        }
        impl Respond for SeqSseResponder {
            fn respond(&self, _req: &Request) -> ResponseTemplate {
                let idx = self.calls.fetch_add(1, Ordering::SeqCst);
                let body = self
                    .streams
                    .get(idx)
                    .unwrap_or_else(|| self.streams.last().unwrap());
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(body.clone())
            }
        }

        let server = MockServer::start().await;
        let args_json = serde_json::json!({ "kpId": kp_id }).to_string();
        let chunk_reason = serde_json::json!({
            "choices": [{ "delta": { "reasoning_content": "Checking KP mastery first." } }]
        });
        let chunk_tool = serde_json::json!({
            "choices": [{
                "delta": {
                    "tool_calls": [{
                        "index": 0,
                        "id": "tc_kp_1",
                        "type": "function",
                        "function": {
                            "name": "get_kp_mastery_and_prereqs",
                            "arguments": args_json
                        }
                    }]
                },
                "finish_reason": "tool_calls"
            }]
        });
        let chunk_usage = serde_json::json!({
            "choices": [],
            "usage": { "prompt_tokens": 20, "completion_tokens": 10 }
        });
        let turn1_tool_sse = format!(
            "data: {chunk_reason}\n\ndata: {chunk_tool}\n\ndata: {chunk_usage}\n\ndata: [DONE]\n\n"
        );
        let turn2_answer_sse = concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"Great start! \"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"What happens if v = 0?\"}}],\"finish_reason\":\"stop\"}\n\n",
            "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":35,\"completion_tokens\":12}}\n\n",
            "data: [DONE]\n\n"
        )
        .to_string();

        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(SeqSseResponder {
                calls: Arc::new(AtomicUsize::new(0)),
                streams: vec![turn1_tool_sse, turn2_answer_sse],
            })
            .mount(&server)
            .await;

        let state = test_state(conn, dir.path());
        configure_mock_provider(&state, &server.uri());

        let started = agent_session_start(
            Arc::clone(&state),
            AgentSessionStartInput {
                agent_id: "socratic-coach".to_string(),
                scope_kind: Some("course".to_string()),
                scope_id: Some(course_id),
                kp_id: Some(kp_id),
                generate_opening: Some(false),
                out_lang: Some("en-US".to_string()),
                ..Default::default()
            },
        )
        .await
        .unwrap();

        let captured: Arc<Mutex<Vec<AgentStreamPayload>>> = Arc::new(Mutex::new(Vec::new()));
        let captured_clone = Arc::clone(&captured);
        let snap = agent_session_send_turn_with_events(
            Arc::clone(&state),
            AgentSessionSendInput {
                session_id: started.session.id.clone(),
                content: "I think eigenvectors scale along the same line.".to_string(),
                ..Default::default()
            },
            Some(Arc::new(move |payload| {
                captured_clone.lock().unwrap().push(payload);
            })),
        )
        .await
        .unwrap();

        assert_eq!(snap.messages.last().unwrap().content, "Great start! What happens if v = 0?");

        let payloads = captured.lock().unwrap().clone();
        assert!(!payloads.is_empty());
        assert!(payloads.iter().all(|p| {
            p.session_id.as_deref() == Some(started.session.id.as_str())
                && p.agent_id == "socratic-coach"
        }));
        assert!(payloads.iter().any(|p| matches!(
            &p.event,
            AgentLoopLiveEvent::ReasoningDelta { delta, .. } if delta == "Checking KP mastery first."
        )));
        assert!(payloads.iter().any(|p| matches!(
            &p.event,
            AgentLoopLiveEvent::ToolStarted { call_id, tool_name, .. }
                if call_id == "tc_kp_1" && tool_name == "get_kp_mastery_and_prereqs"
        )));
        assert!(payloads.iter().any(|p| matches!(
            &p.event,
            AgentLoopLiveEvent::ToolFinished { call_id, is_error: false, denied: false, .. }
                if call_id == "tc_kp_1"
        )));
        assert!(payloads.iter().any(|p| matches!(
            &p.event,
            AgentLoopLiveEvent::TextDelta { delta, .. } if delta == "Great start! "
        )));
    }
}
