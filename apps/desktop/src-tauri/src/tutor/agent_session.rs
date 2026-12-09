use std::sync::Arc;

use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::agents::{AgentDomain, AgentManifest, AgentMode, AgentRegistry, LocalizedText};
use crate::db::now_millis;
use crate::error::{AppError, AppResult};
use crate::learning::mastery::compute_kp_mastery_for_ids;
use crate::learning::practice::question_get;
use crate::llm::{
    ChatProvider, ToolChatMessage, ToolChoice, ToolCompletionRequest, ToolResult, Usage,
};
use crate::providers;
use crate::settings::{self, ModelRole};
use crate::skills::executor::resolve_role_target;
use crate::state::AppState;
use crate::tools::{ToolContext, ToolRegistry};
use crate::tutor::citations::{normalize_tutor_citations, resolve_and_serialize_citations};
use crate::tutor::repo::{
    InsertAgentMessageParams, StoredAgentSessionRow, agent_message_insert,
    agent_messages_list_visible, agent_session_create, agent_session_get_row,
    agent_session_list_recent, agent_session_update_state, normalize_opt, now_iso,
};
use crate::tutor::types::{CreateTutorSessionInput, TutorMessage, TutorSession};

const MAX_TOOL_ROUNDS_PER_TURN: usize = 6;
const SOCRATIC_MAX_HINT_LEVEL: u32 = 4;
const SOCRATIC_REVEAL_UNLOCK_MIN_HINTS: u32 = 3;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AgentManifestSummary {
    pub id: String,
    pub version: String,
    pub domain: AgentDomain,
    pub mode: AgentMode,
    pub name: LocalizedText,
    pub description: LocalizedText,
    pub allowed_tools: Vec<String>,
}

impl From<&AgentManifest> for AgentManifestSummary {
    fn from(m: &AgentManifest) -> Self {
        Self {
            id: m.id.clone(),
            version: m.version.clone(),
            domain: m.domain,
            mode: m.mode,
            name: m.name.clone(),
            description: m.description.clone(),
            allowed_tools: m.allowed_tools.clone(),
        }
    }
}

pub fn list_builtin_agent_manifests() -> Vec<AgentManifestSummary> {
    let registry = AgentRegistry::builtin();
    registry
        .list()
        .into_iter()
        .map(AgentManifestSummary::from)
        .collect()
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
    pub target_title: Option<String>,
    #[serde(default)]
    pub target_prompt_text: Option<String>,
    #[serde(default)]
    pub learner_draft: Option<String>,
    #[serde(default)]
    pub selected_text: Option<String>,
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
    pub selected_text: Option<String>,
    #[serde(default)]
    pub learner_draft: Option<String>,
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
    pub out_lang: Option<String>,
}

fn resolve_learning_manifest(agent_id: &str) -> AppResult<AgentManifest> {
    let clean = agent_id.trim();
    if !matches!(clean, "socratic-coach" | "feynman-examiner") {
        return Err(AppError::invalid_input(format!(
            "Unsupported interactive learning agent: '{agent_id}'. Expected 'socratic-coach' or 'feynman-examiner'."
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
        "Knowledge Point: {} (kp_id={}) — Mastery: {}% ({}), Attempts: {}, Open Mistakes: {}",
        m.title, m.kp_id, m.mastery_pct, m.tier, m.attempt_count, m.open_mistake_count
    )];
    if !m.summary.trim().is_empty() {
        lines.push(format!("KP Summary: {}", m.summary.trim()));
    }
    if !prereqs.is_empty() {
        let p_desc: Vec<String> = prereqs
            .iter()
            .map(|(pid, title)| {
                if let Some(pm) = prereq_metrics.get(pid) {
                    format!("{title} ({}%, {})", pm.mastery_pct, pm.tier)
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

fn hydrate_kp_ground_truth_chunks(conn: &Connection, kp_id: &str) -> AppResult<String> {
    let mut stmt = conn.prepare(
        "SELECT ch.id, m.title, COALESCE(s.title, ''), ch.page_start, ch.text
         FROM knowledge_point_chunk kpc
         JOIN chunk ch ON ch.id = kpc.chunk_id
         JOIN material m ON m.id = ch.material_id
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
    let mut material_id: Option<String> = None;
    let mut course_id: Option<String> = None;

    let question_id = normalize_opt(input.question_id.as_deref());
    let selected_text = normalize_opt(input.selected_text.as_deref());
    let learner_draft = normalize_opt(input.learner_draft.as_deref());

    let mut target_title: Option<String> = None;
    let mut target_prompt_text: Option<String> = None;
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
        }
        if let Some(ref cid) = course_id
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
        let resolved_kp_id = kp_id.clone().ok_or_else(|| {
            AppError::invalid_input("feynman-examiner requires a valid 'kpId'")
        })?;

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

        target_title = Some(kp_title.clone());
        target_prompt_text = Some(kp_title.clone());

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
    }

    let final_scope_type = match scope_type.as_deref() {
        Some("knowledge_point") => Some("kp".to_string()),
        Some(other) => Some(other.to_string()),
        None => {
            if kp_id.is_some() {
                Some("kp".to_string())
            } else if course_id.is_some() {
                Some("course".to_string())
            } else {
                Some("global".to_string())
            }
        }
    };
    let final_scope_id = scope_id.or_else(|| match final_scope_type.as_deref() {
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
        target_title: target_title.clone(),
        target_prompt_text,
        learner_draft,
        selected_text,
        private_answer_key,
        private_explanation,
        private_rubric,
        private_ground_truth,
        pre_hydrated_context,
        tool_calls_used: 0,
        tool_events: Vec::new(),
        summary: None,
    };

    let create_input = CreateTutorSessionInput {
        title: target_title,
        scope_type: final_scope_type,
        scope_id: final_scope_id,
        material_id,
        kp_id,
        mistake_id: None,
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
) -> AppResult<(String, String)> {
    let mut pre_hydrated = state.pre_hydrated_context.clone().unwrap_or_default();

    let mut entity_lines = Vec::new();
    if let Some(ref kp_id) = state.kp_id {
        entity_lines.push(format!("- kp_id: `{kp_id}`"));
    }
    if let Some(ref qid) = state.question_id {
        entity_lines.push(format!("- question_id: `{qid}`"));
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

    if manifest.id == "socratic-coach" {
        let mut guardrail = String::new();
        if state.reveal_unlocked {
            guardrail.push_str(
                "\n\n### Runtime Hint-Ladder Guardrail [REVEAL UNLOCKED — L4]\n\
                 The learner has progressed through the hint ladder and explicitly unlocked the targeted reveal. \
                 Explain the blocked step clearly, connect it to the invariant rule, invite the learner to verify the remaining step, \
                 and call `log_scaffolding_session` (plus `queue_variant_drill` if `hints_used >= 2`).",
            );
        } else {
            guardrail.push_str(&format!(
                "\n\n### Runtime Hint-Ladder Guardrail [STRICT ANTI-SPOILER ACTIVE — Tier L{}/{}]\n\
                 `reveal_unlocked` is FALSE. You MUST NOT reveal the final answer, final numerical/symbolic result, \
                 or full derivation. Follow phase `{}` strictly and ask ONE focused guiding question.",
                state.hint_level, state.max_hint_level, state.phase
            ));
        }

        let mut private_ref = Vec::new();
        if let Some(ref ans) = state.private_answer_key {
            private_ref.push(format!("Private Answer Key (NEVER leak while reveal_unlocked=false): {ans}"));
        }
        if let Some(ref rubric) = state.private_rubric {
            private_ref.push(format!("Private Rubric: {rubric}"));
        }
        if let Some(ref expl) = state.private_explanation {
            private_ref.push(format!("Private Explanation: {expl}"));
        }
        if !private_ref.is_empty() {
            guardrail.push_str("\n\n### Private Server-Side Reference (For Diagnosis Only)\n");
            guardrail.push_str(&private_ref.join("\n"));
        }
        pre_hydrated.push_str(&guardrail);
    } else if manifest.id == "feynman-examiner" {
        let phase_directive = match state.phase.as_str() {
            "elicit_explanation" => {
                "Phase is `elicit_explanation`: warmly invite the learner to explain the target knowledge point in plain language without leaking textbook text."
            }
            "probe_mechanism" => {
                "Phase is `probe_mechanism`: act as a curious peer and ask ONE sharp follow-up question probing a mechanism or skipped causal link. NEVER leak ground-truth text."
            }
            "stress_test_edge_case" => {
                "Phase is `stress_test_edge_case`: pose ONE focused edge case, boundary condition, or counterexample test without leaking the answer."
            }
            "rubric_audit" | "debrief" => {
                "Phase is `rubric_audit`: perform the hidden rubric audit against the pre-hydrated ground-truth chunks NOW. \
                 Call `record_teachback_evidence` with calibrated score/sub-scores; call `create_gap_flashcards` for any gaps; \
                 call `create_mistake_record` if a clear misconception surfaced. Then deliver the structured debrief with verbatim [[cite:<chunkId>|p.<page>]] citations."
            }
            _ => "Follow the dual-role examination protocol.",
        };
        pre_hydrated.push_str(&format!("\n\n### Runtime Phase Directive\n{phase_directive}"));
    }

    let ctx = if manifest.id == "socratic-coach" {
        json!({
            "state": {
                "phase": state.phase,
                "hint_tier": state.hint_level,
                "attempts": state.turn_count,
                "reveal_unlocked": state.reveal_unlocked,
            },
            "preHydratedContext": pre_hydrated,
            "targetQuestion": state.target_prompt_text,
            "learnerInput": latest_learner_input,
        })
    } else {
        json!({
            "state": {
                "phase": state.phase,
                "probe_count": state.probe_count,
            },
            "preHydratedContext": pre_hydrated,
            "targetKnowledgePoint": state.target_title,
            "learnerInput": latest_learner_input,
        })
    };

    let rendered = manifest.render_prompt(&state.out_lang, &ctx)?;
    Ok(split_rendered_prompt(&rendered))
}

fn resolve_agent_provider(
    state: &Arc<AppState>,
    session: &TutorSession,
    manifest: &AgentManifest,
) -> AppResult<(String, String, ModelRole, Arc<dyn ChatProvider>)> {
    let conn = state
        .db
        .lock()
        .map_err(|_| AppError::db("DB lock poisoned"))?;
    let role = manifest.default_role;

    let explicit_provider = normalize_opt(session.provider_id.as_deref());
    let explicit_model = normalize_opt(session.model_id.as_deref());

    let (provider_id, model, cfg, caps) = match (explicit_provider, explicit_model) {
        (Some(pid), Some(mid)) => {
            let cfg = providers::get_provider_config(&conn, state.secrets.as_ref(), &pid)?;
            let caps = providers::load_model_caps_map(&conn, &pid)?;
            (pid, mid, cfg, caps)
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
                target.config,
                target.model_caps,
            )
        }
    };
    let provider = state.llm.provider_for(&cfg, caps);
    Ok((provider_id, model, role, provider))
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
            match (is_zh, pct) {
                (true, Some(p)) => format!("已记录费曼互教证据（最新掌握度 {p}%）"),
                (false, Some(p)) => format!("Recorded teach-back evidence (mastery {p}%)"),
                (true, None) => "已记录费曼互教证据".to_string(),
                (false, None) => "Recorded teach-back evidence".to_string(),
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
    }
}

async fn execute_agent_llm_turn(
    state: &Arc<AppState>,
    row: &StoredAgentSessionRow,
    manifest: &AgentManifest,
    session_state: &mut AgentSessionState,
    latest_learner_input: Option<&str>,
    is_opening: bool,
) -> AppResult<AgentSessionSnapshot> {
    let (provider_id, model, role, provider) =
        resolve_agent_provider(state, &row.session, manifest)?;
    let (system_prompt, rendered_user_section) =
        render_agent_prompts(manifest, session_state, latest_learner_input)?;

    let prior_visible = {
        let conn = state
            .db
            .lock()
            .map_err(|_| AppError::db("DB lock poisoned"))?;
        agent_messages_list_visible(&conn, &row.session.id)?
    };

    let mut messages: Vec<ToolChatMessage> = Vec::new();
    messages.push(ToolChatMessage::system(system_prompt));

    if is_opening {
        let opening_prompt = if !rendered_user_section.trim().is_empty() {
            rendered_user_section
        } else if manifest.id == "socratic-coach" {
            if session_state.out_lang.starts_with("zh") {
                "请先简短肯定我的准备情况，不要剧透答案，直接提出 1 个最关键的诊断性引导问题开始。".to_string()
            } else {
                "Start our Socratic session cleanly without spoiling the answer: ask 1 focused diagnostic question.".to_string()
            }
        } else if session_state.out_lang.starts_with("zh") {
            "请以好奇同伴的身份简短开场，邀请我用通俗语言从零讲解该知识点。".to_string()
        } else {
            "Open the Feynman teach-back warmly as a curious peer and invite me to explain the target knowledge point in plain language.".to_string()
        };
        messages.push(ToolChatMessage::user(opening_prompt));
    } else {
        let total = prior_visible.len();
        for (idx, msg) in prior_visible.iter().enumerate() {
            let is_last = idx + 1 == total;
            match msg.role.as_str() {
                "user" => {
                    if is_last && !rendered_user_section.trim().is_empty() {
                        messages.push(ToolChatMessage::user(rendered_user_section.clone()));
                    } else {
                        messages.push(ToolChatMessage::user(msg.content.clone()));
                    }
                }
                "assistant" => {
                    messages.push(ToolChatMessage::assistant(msg.content.clone()));
                }
                _ => {}
            }
        }
    }

    let tool_registry = ToolRegistry::with_learning_tools();
    let allowed_tool_defs = tool_registry.tool_defs_for_allowlist(&manifest.allowed_tools);
    let tool_ctx = ToolContext {
        state: Arc::clone(state),
        scope_kind: row.session.scope_type.clone(),
        scope_id: row.session.scope_id.clone().unwrap_or_default(),
        session_id: Some(row.session.id.clone()),
        task_id: None,
        agent_id: manifest.id.clone(),
    };

    let cancel = CancellationToken::new();
    let mut total_usage = Usage::default();
    let mut final_text = String::new();
    let mut logged_scaffolding = false;
    let mut recorded_teachback = false;
    let mut debrief_highlights: Vec<String> = Vec::new();

    for round in 0..=MAX_TOOL_ROUNDS_PER_TURN {
        let remaining_budget = manifest
            .budgets
            .max_tool_calls
            .saturating_sub(session_state.tool_calls_used);
        let allow_tools_this_round =
            round < MAX_TOOL_ROUNDS_PER_TURN && remaining_budget > 0 && !allowed_tool_defs.is_empty();

        let req = ToolCompletionRequest {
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

        let resp = state
            .llm
            .complete_with_tools(provider.as_ref(), req, cancel.clone())
            .await?;

        total_usage.prompt_tokens = total_usage
            .prompt_tokens
            .saturating_add(resp.usage.prompt_tokens);
        total_usage.completion_tokens = total_usage
            .completion_tokens
            .saturating_add(resp.usage.completion_tokens);

        if (resp.usage.prompt_tokens > 0 || resp.usage.completion_tokens > 0)
            && let Ok(conn) = state.db.lock()
        {
            let _ = providers::record_usage(&conn, &provider_id, &model, role, &resp.usage);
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
            let conn = state
                .db
                .lock()
                .map_err(|_| AppError::db("DB lock poisoned"))?;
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
        messages.push(ToolChatMessage::assistant_tool_calls(
            resp.content.unwrap_or_default(),
            resp.tool_calls.clone(),
        ));

        for call in &resp.tool_calls {
            let tool_result = if session_state.tool_calls_used >= manifest.budgets.max_tool_calls {
                let msg = format!(
                    "Tool call budget exhausted ({}/{})",
                    session_state.tool_calls_used, manifest.budgets.max_tool_calls
                );
                session_state.tool_events.push(AgentToolEvent {
                    tool_name: call.name.clone(),
                    summary: summarize_tool_event(
                        &call.name,
                        None,
                        &session_state.out_lang,
                        true,
                        &msg,
                    ),
                    is_error: true,
                });
                ToolResult {
                    call_id: call.id.clone(),
                    name: call.name.clone(),
                    content: msg,
                    is_error: true,
                }
            } else {
                session_state.tool_calls_used = session_state.tool_calls_used.saturating_add(1);
                match tool_registry
                    .dispatch_allowed(&manifest.allowed_tools, call, &tool_ctx)
                    .await
                {
                    Ok(output) => {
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
                            } else if matches!(
                                call.name.as_str(),
                                "create_gap_flashcards"
                                    | "create_mistake_record"
                                    | "queue_variant_drill"
                            ) {
                                debrief_highlights.push(summary.clone());
                            }
                        }
                        session_state.tool_events.push(AgentToolEvent {
                            tool_name: call.name.clone(),
                            summary,
                            is_error: output.is_error,
                        });
                        output.to_tool_result(call)
                    }
                    Err(err) => {
                        let summary = summarize_tool_event(
                            &call.name,
                            None,
                            &session_state.out_lang,
                            true,
                            &err.message,
                        );
                        session_state.tool_events.push(AgentToolEvent {
                            tool_name: call.name.clone(),
                            summary,
                            is_error: true,
                        });
                        ToolResult {
                            call_id: call.id.clone(),
                            name: call.name.clone(),
                            content: format!("[{}] {}", err.code, err.message),
                            is_error: true,
                        }
                    }
                }
            };

            let tool_msg_id = Uuid::now_v7().to_string();
            let tool_msg_ts = now_iso();
            {
                let conn = state
                    .db
                    .lock()
                    .map_err(|_| AppError::db("DB lock poisoned"))?;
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
            messages.push(ToolChatMessage::from_tool_result(&tool_result));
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
    if !debrief_highlights.is_empty() {
        session_state.summary = Some(debrief_highlights.join(" · "));
    }

    let normalized_content = normalize_tutor_citations(final_text.trim());
    let final_msg_id = Uuid::now_v7().to_string();
    let final_ts = now_iso();
    let updated_state_json = serde_json::to_string(session_state)?;

    let snapshot = {
        let conn = state
            .db
            .lock()
            .map_err(|_| AppError::db("DB lock poisoned"))?;
        let (_, citations_json) = resolve_and_serialize_citations(&conn, &normalized_content)
            .unwrap_or_else(|_| (Vec::new(), "[]".to_string()));
        agent_message_insert(
            &conn,
            InsertAgentMessageParams {
                id: &final_msg_id,
                session_id: &row.session.id,
                role: "assistant",
                content: &normalized_content,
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
        let refreshed_row = agent_session_get_row(&conn, &row.session.id)?;
        build_snapshot(&conn, &refreshed_row, manifest, session_state)?
    };

    Ok(snapshot)
}

pub async fn agent_session_start(
    state: Arc<AppState>,
    input: AgentSessionStartInput,
) -> AppResult<AgentSessionSnapshot> {
    let manifest = resolve_learning_manifest(&input.agent_id)?;
    let generate_opening = input.generate_opening.unwrap_or(true);

    let (row, mut session_state, has_visible_messages) = {
        let conn = state
            .db
            .lock()
            .map_err(|_| AppError::db("DB lock poisoned"))?;

        if let Some(sid) = normalize_opt(input.session_id.as_deref()) {
            let existing = agent_session_get_row(&conn, &sid)?;
            if existing.agent_id != manifest.id {
                return Err(AppError::invalid_input(format!(
                    "Session '{}' belongs to agent '{}', not '{}'",
                    sid, existing.agent_id, manifest.id
                )));
            }
            let parsed = parse_session_state(&existing.state_json, &manifest)?;
            let vis = agent_messages_list_visible(&conn, &existing.session.id)?;
            (existing, parsed, !vis.is_empty())
        } else {
            let mut resumed: Option<(StoredAgentSessionRow, AgentSessionState, bool)> = None;
            if input.resume_existing.unwrap_or(false) {
                let target_qid = normalize_opt(input.question_id.as_deref());
                let target_kp = normalize_opt(input.kp_id.as_deref());
                let recent = agent_session_list_recent(
                    &conn,
                    &manifest.id,
                    None,
                    None,
                    target_kp.as_deref(),
                    10,
                )?;
                for candidate in recent {
                    if let Ok(parsed) = parse_session_state(&candidate.state_json, &manifest)
                        && !parsed.completed
                        && parsed.question_id == target_qid
                        && (target_kp.is_none() || parsed.kp_id == target_kp)
                    {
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
                let created =
                    agent_session_create(&conn, init.create_input, &manifest.id, &state_json)?;
                (created, init.state, false)
            }
        }
    };

    if generate_opening && !has_visible_messages {
        execute_agent_llm_turn(&state, &row, &manifest, &mut session_state, None, true).await
    } else {
        let conn = state
            .db
            .lock()
            .map_err(|_| AppError::db("DB lock poisoned"))?;
        build_snapshot(&conn, &row, &manifest, &session_state)
    }
}

pub fn agent_session_get(state: &AppState, session_id: &str) -> AppResult<AgentSessionSnapshot> {
    let conn = state
        .db
        .lock()
        .map_err(|_| AppError::db("DB lock poisoned"))?;
    let row = agent_session_get_row(&conn, session_id)?;
    let manifest = resolve_learning_manifest(&row.agent_id)?;
    let session_state = parse_session_state(&row.state_json, &manifest)?;
    build_snapshot(&conn, &row, &manifest, &session_state)
}

pub async fn agent_session_send_turn(
    state: Arc<AppState>,
    input: AgentSessionSendInput,
) -> AppResult<AgentSessionSnapshot> {
    let trimmed_content = input.content.trim().to_string();
    if trimmed_content.is_empty() {
        return Err(AppError::invalid_input("Message content cannot be empty"));
    }

    let request_reveal = input.request_reveal.unwrap_or(false);
    let finish_audit = input.finish_audit.unwrap_or(false);

    let (row, manifest, mut session_state) = {
        let conn = state
            .db
            .lock()
            .map_err(|_| AppError::db("DB lock poisoned"))?;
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

        if session_state.turn_count >= manifest.budgets.max_turns {
            return Err(AppError::new(
                "agent_turn_budget_exceeded",
                format!(
                    "Agent '{}' reached max turns ({})",
                    manifest.id, manifest.budgets.max_turns
                ),
            ));
        }

        advance_state_before_turn(&manifest, &mut session_state, request_reveal, finish_audit);

        let user_msg_id = Uuid::now_v7().to_string();
        let user_ts = now_iso();
        agent_message_insert(
            &conn,
            InsertAgentMessageParams {
                id: &user_msg_id,
                session_id: &row.session.id,
                role: "user",
                content: &trimmed_content,
                citations_json: None,
                context_snippet: None,
                token_in: 0,
                token_out: 0,
                created_at: &user_ts,
                tool_calls_json: None,
                tool_call_id: None,
                visibility: "visible",
            },
        )?;

        let pre_state_json = serde_json::to_string(&session_state)?;
        agent_session_update_state(&conn, &row.session.id, &pre_state_json, &user_ts)?;
        (row, manifest, session_state)
    };

    execute_agent_llm_turn(
        &state,
        &row,
        &manifest,
        &mut session_state,
        Some(&trimmed_content),
        false,
    )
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
        let http = reqwest::Client::new();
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
                                "content": format!("Great intuition on geometric scaling! One gap to remember: SVD works for every rectangular $m \\times n$ matrix [[cite:{chunk_id}|p.4]]. I saved 1 gap flashcard and 1 misconception record.")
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
        let manifests = list_builtin_agent_manifests();
        assert!(manifests.iter().any(|m| m.id == "socratic-coach"));
        assert!(manifests.iter().any(|m| m.id == "feynman-examiner"));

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
}
