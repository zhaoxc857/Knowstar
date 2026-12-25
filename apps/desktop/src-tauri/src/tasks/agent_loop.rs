use std::collections::HashMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::agents::{AgentBudgets, AgentDomain, AgentRegistry, is_auditor_forbidden_tool};
use crate::db::now_millis;
use crate::error::{AppError, AppResult};
use crate::llm::{
    ChatProvider, ChatRole, ToolCall, ToolChatMessage, ToolChoice, ToolCompletionRequest,
    ToolCompletionResponse, ToolStreamEvent, Usage,
};
use crate::providers;
use crate::research::epistemic::{
    EpistemicMode, EpistemicValidationReport, build_epistemic_contract_block,
    validate_epistemic_output,
};
use crate::settings::ModelRole;
use crate::skills::executor::{ScopeContext, parse_model_role, resolve_role_target};
use crate::skills::loader::SkillStepDef;
use crate::skills::template::{render_inline_template, split_system_user_messages};
use crate::state::AppState;
use crate::tools::{ToolAccess, ToolContext, ToolOutput, ToolRegistry};
use crate::tutor::memory::{
    AgentMemoryRecord, AgentMemoryScope, AgentMemoryUpsertInput, recall_relevant_memories,
    resolve_memory_scope_for_context, sync_memory_embedding_best_effort, upsert_agent_memory,
};

const MAX_TOOL_RESULT_CHARS_FOR_LLM: usize = 12_000;
const MAX_TRACE_ENTRIES: usize = 64;
const MAX_TRACE_ARGS_PREVIEW: usize = 180;
const MAX_TRACE_OUTPUT_PREVIEW: usize = 260;
const SCOPED_MEMORY_PROMPT_MAX_CHARS: usize = 3_200;
const HISTORY_COMPACT_MSG_THRESHOLD: usize = 14;
const HISTORY_COMPACT_CHAR_THRESHOLD: usize = 48_000;
const HISTORY_COMPACT_KEEP_TAIL: usize = 6;

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

fn canonicalize_json_value(val: &serde_json::Value) -> serde_json::Value {
    match val {
        serde_json::Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let mut sorted = serde_json::Map::with_capacity(map.len());
            for k in keys {
                sorted.insert(k.clone(), canonicalize_json_value(&map[k]));
            }
            serde_json::Value::Object(sorted)
        }
        serde_json::Value::Array(arr) => {
            serde_json::Value::Array(arr.iter().map(canonicalize_json_value).collect())
        }
        other => other.clone(),
    }
}

fn canonicalize_tool_args(raw_json: &str) -> Option<String> {
    let trimmed = raw_json.trim();
    if trimmed.is_empty() {
        return Some("{}".to_string());
    }
    let parsed: serde_json::Value = serde_json::from_str(trimmed).ok()?;
    if !parsed.is_object() {
        return None;
    }
    serde_json::to_string(&canonicalize_json_value(&parsed)).ok()
}

#[derive(Debug, Clone, Default)]
pub struct AgentLoopRequest {
    pub agent_id: String,
    pub scope_kind: String,
    pub scope_id: String,
    pub task_id: Option<String>,
    pub step_id: Option<String>,
    pub session_id: Option<String>,
    pub role_override: Option<ModelRole>,
    pub out_lang: String,
    pub prompt_context: serde_json::Value,
    pub budgets_override: Option<AgentBudgets>,
    pub temperature: Option<f32>,
    pub max_tokens_per_turn: Option<u32>,
    pub epistemic_mode: Option<EpistemicMode>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AgentToolTraceEntry {
    pub turn: u32,
    pub call_id: String,
    pub tool_name: String,
    pub arguments_preview: String,
    pub is_error: bool,
    pub denied: bool,
    pub output_preview: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AgentLoopOutcome {
    pub agent_id: String,
    pub text: String,
    pub final_text: String,
    pub stop_reason: String,
    pub turns_used: u32,
    pub tool_calls_used: u32,
    pub denied_tool_calls: u32,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub total_tokens: u64,
    pub cost_cny: f64,
    pub tool_trace: Vec<AgentToolTraceEntry>,
    #[serde(default)]
    pub epistemic_report: Option<EpistemicValidationReport>,
}

fn build_static_mode_only_context(full_ctx: &serde_json::Value) -> serde_json::Value {
    let Some(obj) = full_ctx.as_object() else {
        return serde_json::json!({});
    };
    let mut static_map = serde_json::Map::new();
    for key in ["advisorMode", "defenseMode"] {
        if let Some(val) = obj.get(key) {
            static_map.insert(key.to_string(), val.clone());
        }
    }
    serde_json::Value::Object(static_map)
}

/// Stabilizes `messages[0]` (`ChatRole::System`) so it contains ONLY deterministic static agent
/// instructions (zero timestamps, zero mutable counters, zero dynamic blackboard blobs) for 100%
/// LLM server-side KV-cache hits across turns and sessions, while relocating `<epistemic_contract>`,
/// `<scoped_agent_memories>`, and dynamic pre-hydrated context cleanly into `messages[1]` (`ChatRole::User`).
pub fn build_stabilized_initial_messages(
    registry: &AgentRegistry,
    agent_id: &str,
    out_lang: &str,
    prompt_context: &serde_json::Value,
    epistemic_mode: Option<EpistemicMode>,
    scoped_memories_block: &str,
) -> AppResult<Vec<ToolChatMessage>> {
    let full_rendered = registry.render_prompt(agent_id, out_lang, prompt_context)?;
    let full_parts = split_system_user_messages(&full_rendered);

    let static_ctx = build_static_mode_only_context(prompt_context);
    let static_rendered = registry
        .render_prompt(agent_id, out_lang, &static_ctx)
        .unwrap_or_default();
    let static_parts = split_system_user_messages(&static_rendered);

    let full_sys = full_parts
        .iter()
        .find(|m| m.role == ChatRole::System)
        .map(|m| m.content.as_str())
        .unwrap_or("");
    let static_sys = static_parts
        .iter()
        .find(|m| m.role == ChatRole::System)
        .map(|m| m.content.trim_end())
        .unwrap_or("");

    let full_user_joined: String = full_parts
        .iter()
        .filter(|m| m.role != ChatRole::System)
        .map(|m| m.content.as_str())
        .collect::<Vec<_>>()
        .join("\n\n");

    let (system_content, relocated_dynamic_context) =
        if !static_sys.is_empty() && full_sys.starts_with(static_sys) {
            let tail = full_sys[static_sys.len()..].trim();
            (static_sys.to_string(), tail.to_string())
        } else if !full_sys.is_empty() {
            (full_sys.to_string(), String::new())
        } else {
            (String::new(), String::new())
        };

    let mut user_sections: Vec<String> = Vec::new();
    if let Some(mode) = epistemic_mode {
        user_sections.push(build_epistemic_contract_block(mode, out_lang));
    }
    if !scoped_memories_block.trim().is_empty() {
        user_sections.push(format!(
            "<scoped_agent_memories>\n{}\n</scoped_agent_memories>",
            scoped_memories_block.trim()
        ));
    }
    if !relocated_dynamic_context.is_empty() {
        user_sections.push(relocated_dynamic_context);
    }
    if !full_user_joined.trim().is_empty() {
        user_sections.push(full_user_joined.trim().to_string());
    } else if system_content.is_empty() && !full_rendered.trim().is_empty() {
        user_sections.push(full_rendered.trim().to_string());
    }

    let mut messages = Vec::with_capacity(2);
    if !system_content.is_empty() {
        messages.push(ToolChatMessage::system(system_content));
    }
    let user_body = if user_sections.is_empty() {
        "Proceed with the assigned task.".to_string()
    } else {
        user_sections.join("\n\n")
    };
    messages.push(ToolChatMessage::user(user_body));
    Ok(messages)
}

fn estimate_messages_char_len(messages: &[ToolChatMessage]) -> usize {
    messages
        .iter()
        .map(|m| {
            let calls_len = m
                .tool_calls
                .as_ref()
                .map(|calls| {
                    calls
                        .iter()
                        .map(|c| c.name.len() + c.arguments_json.len() + 16)
                        .sum::<usize>()
                })
                .unwrap_or(0);
            m.content.len() + calls_len
        })
        .sum()
}

/// Deterministic middle-turn history compaction:
/// Preserves strictly leading non-tool-call `System`/`User` prefix messages (`[System, User]`,
/// `[System]`, `[User]`, or `[]` when starting directly on tool turns) and the tool-group-aligned
/// last `>= 6` messages verbatim, compacting middle `(Assistant tool_call + Tool result)` turns
/// into a single deterministic digest message without ever leaving an orphan `Assistant(tool_calls)`
/// or orphan `ChatRole::Tool` message.
pub fn compact_agent_history(messages: &mut Vec<ToolChatMessage>) -> bool {
    let total_chars = estimate_messages_char_len(messages);
    if messages.len() <= HISTORY_COMPACT_MSG_THRESHOLD
        && total_chars <= HISTORY_COMPACT_CHAR_THRESHOLD
    {
        return false;
    }
    let mut keep_head = match (messages.first(), messages.get(1)) {
        (Some(m0), Some(m1))
            if m0.role == ChatRole::System
                && m0.tool_calls.as_ref().is_none_or(Vec::is_empty)
                && m1.role == ChatRole::User
                && m1.tool_calls.as_ref().is_none_or(Vec::is_empty) =>
        {
            2
        }
        (Some(m0), _)
            if matches!(m0.role, ChatRole::System | ChatRole::User)
                && m0.tool_calls.as_ref().is_none_or(Vec::is_empty) =>
        {
            1
        }
        _ => 0,
    };
    while keep_head > 0
        && messages[keep_head - 1]
            .tool_calls
            .as_ref()
            .is_some_and(|calls| !calls.is_empty())
    {
        keep_head -= 1;
    }
    if messages.len() <= keep_head + HISTORY_COMPACT_KEEP_TAIL {
        return false;
    }

    let mut tail_start = messages.len().saturating_sub(HISTORY_COMPACT_KEEP_TAIL);
    // If an unexpected leading `ChatRole::Tool` sits right at `keep_head`, keep `keep_head` before
    // it so the middle digest absorbs it, while ensuring `tail_start` never splits an
    // `(Assistant tool_calls -> Tool result*)` block.
    while tail_start > keep_head && messages[tail_start].role == ChatRole::Tool {
        tail_start -= 1;
    }
    if tail_start <= keep_head + 1 {
        return false;
    }

    let mut call_args_by_id: HashMap<String, (String, String)> = HashMap::new();
    let mut digest_lines: Vec<String> = Vec::new();

    for msg in &messages[keep_head..tail_start] {
        match msg.role {
            ChatRole::Assistant => {
                if let Some(ref calls) = msg.tool_calls {
                    for c in calls {
                        call_args_by_id.insert(
                            c.id.clone(),
                            (c.name.clone(), truncate_chars(&c.arguments_json, 96)),
                        );
                    }
                }
                if !msg.content.trim().is_empty() {
                    digest_lines.push(format!(
                        "- assistant_note: {}",
                        truncate_chars(&msg.content.replace('\n', " "), 140)
                    ));
                }
            }
            ChatRole::Tool => {
                let cid = msg.tool_call_id.as_deref().unwrap_or("");
                let (tname, args_prev) = call_args_by_id
                    .get(cid)
                    .cloned()
                    .unwrap_or_else(|| {
                        (
                            msg.name.clone().unwrap_or_else(|| "tool".to_string()),
                            "{}".to_string(),
                        )
                    });
                let status = if msg.is_error == Some(true) {
                    "error"
                } else {
                    "ok"
                };
                let head = truncate_chars(&msg.content.replace('\n', " "), 140);
                digest_lines.push(format!("- {tname}({args_prev}) -> {status}: {head}"));
            }
            ChatRole::User => {
                if !msg.content.trim().is_empty() {
                    digest_lines.push(format!(
                        "- prior_digest: {}",
                        truncate_chars(&msg.content.replace('\n', " "), 160)
                    ));
                }
            }
            ChatRole::System => {}
        }
    }

    let digest_text = format!(
        "[Compacted Prior Tool Turns ({} messages)]\n{}",
        tail_start - keep_head,
        digest_lines.join("\n")
    );

    let mut compacted = Vec::with_capacity(keep_head + 1 + (messages.len() - tail_start));
    if keep_head > 0 && messages[keep_head - 1].role == ChatRole::User {
        compacted.extend_from_slice(&messages[..keep_head - 1]);
        let mut merged_user = messages[keep_head - 1].clone();
        const COMPACT_SECTION_MARKER: &str = "\n\n[Compacted Prior Tool Turns";
        let (base_user, prior_lines) =
            if let Some((base, rest)) = merged_user.content.split_once(COMPACT_SECTION_MARKER) {
                let old_body = rest
                    .split_once('\n')
                    .map(|(_, body)| body.trim())
                    .unwrap_or("");
                (base.trim_end().to_string(), old_body.to_string())
            } else {
                (merged_user.content.trim_end().to_string(), String::new())
            };
        let combined_lines = if prior_lines.is_empty() {
            digest_lines.join("\n")
        } else {
            truncate_chars(&format!("{prior_lines}\n{}", digest_lines.join("\n")), 4_000)
        };
        let merged_digest = format!(
            "[Compacted Prior Tool Turns ({} messages)]\n{}",
            tail_start - keep_head,
            combined_lines
        );
        merged_user.content = if base_user.is_empty() {
            merged_digest
        } else {
            format!("{base_user}\n\n{merged_digest}")
        };
        compacted.push(merged_user);
    } else {
        compacted.extend_from_slice(&messages[..keep_head]);
        compacted.push(ToolChatMessage::user(digest_text));
    }
    compacted.extend_from_slice(&messages[tail_start..]);
    *messages = compacted;
    true
}

fn extract_memory_query_from_context(ctx: &serde_json::Value) -> String {
    let Some(obj) = ctx.as_object() else {
        return ctx
            .as_str()
            .map(|s| truncate_chars(s.trim(), 512))
            .unwrap_or_default();
    };
    const PRIORITY_KEYS: &[&str] = &[
        "userMessage",
        "question",
        "query",
        "topic",
        "goal",
        "sectionTitle",
        "focus",
        "manuscriptSection",
        "title",
        "problem",
        "prompt",
        "draft",
    ];
    let mut parts: Vec<String> = Vec::new();
    for key in PRIORITY_KEYS {
        if let Some(s) = obj
            .get(*key)
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            parts.push(truncate_chars(s, 220));
            if parts.len() >= 3 {
                break;
            }
        }
    }
    if parts.is_empty() {
        for val in obj.values() {
            if let Some(s) = val.as_str().map(str::trim).filter(|s| s.len() >= 4) {
                parts.push(truncate_chars(s, 180));
                if parts.len() >= 2 {
                    break;
                }
            }
        }
    }
    truncate_chars(&parts.join(" "), 512)
}

fn distill_post_run_memories(
    conn: &rusqlite::Connection,
    agent_id: &str,
    raw_scope_kind: &str,
    raw_scope_id: &str,
    structured_outputs: &[(String, serde_json::Value)],
) -> Vec<AgentMemoryRecord> {
    let mut saved_records: Vec<AgentMemoryRecord> = Vec::new();
    let (scope, scope_id) = resolve_memory_scope_for_context(conn, raw_scope_kind, raw_scope_id);
    let scope_id_opt = if scope == AgentMemoryScope::Global {
        None
    } else {
        Some(scope_id)
    };

    for (tool_name, val) in structured_outputs {
        match (agent_id, tool_name.as_str()) {
            ("research-design-advisor", "propose_charter_patch") => {
                if val.get("applied").and_then(|v| v.as_bool()) == Some(true)
                    && let Some(hyps) = val
                        .get("proposedPatch")
                        .and_then(|p| p.get("hypotheses"))
                    && !hyps.is_null()
                {
                    let summary = truncate_chars(
                        &serde_json::to_string(hyps).unwrap_or_default(),
                        900,
                    );
                    if !summary.is_empty() && summary != "[]"
                        && let Ok(rec) = upsert_agent_memory(
                            conn,
                            AgentMemoryUpsertInput {
                                id: None,
                                scope_kind: scope.as_str().to_string(),
                                scope_id: scope_id_opt.clone(),
                                category: Some("hypothesis".to_string()),
                                memory_key: Some("charter_hypotheses".to_string()),
                                content: format!("Active Charter Hypotheses: {summary}"),
                                source_agent_id: Some(agent_id.to_string()),
                                confidence: Some(0.9),
                                pinned: None,
                            },
                        )
                    {
                        saved_records.push(rec);
                    }
                }
            }
            ("dataset-architect", "upsert_dataset_spec") => {
                if let Some(spec) = val.get("spec") {
                    let status = spec
                        .get("status")
                        .and_then(|v| v.as_str())
                        .unwrap_or("draft");
                    let name = spec
                        .get("name")
                        .and_then(|v| v.as_str())
                        .unwrap_or("dataset");
                    if matches!(status, "validated" | "frozen")
                        && let Some(spec_id) = spec
                            .get("id")
                            .and_then(|v| v.as_str())
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                    {
                        let role = spec
                            .get("role")
                            .and_then(|v| v.as_str())
                            .unwrap_or("primary");
                        let split = spec
                            .get("splitStrategy")
                            .map(|s| serde_json::to_string(s).unwrap_or_default())
                            .unwrap_or_default();
                        if let Ok(rec) = upsert_agent_memory(
                            conn,
                            AgentMemoryUpsertInput {
                                id: None,
                                scope_kind: scope.as_str().to_string(),
                                scope_id: scope_id_opt.clone(),
                                category: Some("dataset_spec".to_string()),
                                memory_key: Some(format!("dataset_{spec_id}")),
                                content: truncate_chars(
                                    &format!(
                                        "Dataset '{name}' (role={role}, status={status}): split={split}"
                                    ),
                                    900,
                                ),
                                source_agent_id: Some(agent_id.to_string()),
                                confidence: Some(0.92),
                                pinned: None,
                            },
                        ) {
                            saved_records.push(rec);
                        }
                    }
                }
            }
            (_, "update_mistake_root_cause") => {
                let flawed = val
                    .get("flawedRule")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim();
                let inv = val
                    .get("invariantRule")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim();
                if !flawed.is_empty() || !inv.is_empty() {
                    let mid = val
                        .get("mistakeId")
                        .and_then(|v| v.as_str())
                        .unwrap_or("mistake");
                    if let Ok(rec) = upsert_agent_memory(
                        conn,
                        AgentMemoryUpsertInput {
                            id: None,
                            scope_kind: scope.as_str().to_string(),
                            scope_id: scope_id_opt.clone(),
                            category: Some("weakness_profile".to_string()),
                            memory_key: Some(format!("mistake_rule_{mid}")),
                            content: truncate_chars(
                                &format!("Flawed rule: {flawed} | Invariant rule: {inv}"),
                                900,
                            ),
                            source_agent_id: Some(agent_id.to_string()),
                            confidence: Some(0.9),
                            pinned: None,
                        },
                    ) {
                        saved_records.push(rec);
                    }
                }
            }
            _ => {}
        }
    }
    saved_records
}

fn effective_budgets(base: AgentBudgets, override_opt: Option<AgentBudgets>) -> AgentBudgets {
    match override_opt {
        Some(o) => AgentBudgets {
            max_turns: if o.max_turns > 0 {
                o.max_turns
            } else {
                base.max_turns
            },
            max_tool_calls: if o.max_tool_calls > 0 {
                o.max_tool_calls
            } else {
                base.max_tool_calls
            },
            max_total_tokens: if o.max_total_tokens > 0 {
                o.max_total_tokens
            } else {
                base.max_total_tokens
            },
        },
        None => base,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", rename_all_fields = "camelCase")]
pub enum AgentLoopLiveEvent {
    TurnStarted {
        turn: u32,
    },
    ReasoningDelta {
        turn: u32,
        delta: String,
    },
    TextDelta {
        turn: u32,
        delta: String,
    },
    ToolStarted {
        turn: u32,
        call_id: String,
        tool_name: String,
        args_preview: String,
    },
    ToolFinished {
        turn: u32,
        call_id: String,
        tool_name: String,
        is_error: bool,
        denied: bool,
        output_preview: String,
    },
}

pub type AgentLiveEmitter = Arc<dyn Fn(AgentLoopLiveEvent) + Send + Sync>;

fn emit_live_event(on_event: &Option<AgentLiveEmitter>, ev: AgentLoopLiveEvent) {
    if let Some(cb) = on_event {
        cb(ev);
    }
}

#[allow(clippy::too_many_arguments)]
async fn stream_agent_turn(
    state: &Arc<AppState>,
    provider: &dyn ChatProvider,
    fallback: Option<(&dyn ChatProvider, &str)>,
    mut req: ToolCompletionRequest,
    remaining: u64,
    cancel: &CancellationToken,
    turn: u32,
    on_event: &Option<AgentLiveEmitter>,
) -> AppResult<(ToolCompletionResponse, bool)> {
    let mut window =
        providers::effective_context_window(&provider.capabilities(&req.model), &req.model);
    if let Some((fb, model)) = fallback {
        window = window.min(providers::effective_context_window(
            &fb.capabilities(model),
            model,
        ));
    }
    let estimated = crate::llm::fit_tool_request(&mut req, window, remaining)?;
    emit_live_event(on_event, AgentLoopLiveEvent::TurnStarted { turn });
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let fwd = async {
        while let Some(ev) = rx.recv().await {
            if let Some(cb) = on_event {
                match ev {
                    ToolStreamEvent::ReasoningDelta(delta) if !delta.is_empty() => {
                        cb(AgentLoopLiveEvent::ReasoningDelta { turn, delta });
                    }
                    ToolStreamEvent::TextDelta(delta) if !delta.is_empty() => {
                        cb(AgentLoopLiveEvent::TextDelta { turn, delta });
                    }
                    _ => {}
                }
            }
        }
    };
    let (res, ()) = tokio::join!(
        state
            .llm
            .stream_with_tools_with_failover(provider, fallback, req, cancel.clone(), tx),
        fwd
    );
    let (mut response, used_fallback) = res?;
    crate::llm::estimate_tool_response_usage(&mut response, estimated);
    Ok((response, used_fallback))
}

#[allow(clippy::too_many_arguments)]
fn apply_tool_dispatch_outcome(
    turn: u32,
    call: &ToolCall,
    dispatch_res: AppResult<ToolOutput>,
    messages: &mut Vec<ToolChatMessage>,
    tool_trace: &mut Vec<AgentToolTraceEntry>,
    observed_tool_outputs: &mut Vec<String>,
    structured_mutation_outputs: &mut Vec<(String, serde_json::Value)>,
    denied_tool_calls: &mut u32,
    on_event: &Option<AgentLiveEmitter>,
) -> AppResult<()> {
    match dispatch_res {
        Ok(output) => {
            let bounded = truncate_chars(&output.content, MAX_TOOL_RESULT_CHARS_FOR_LLM);
            if !output.is_error {
                observed_tool_outputs.push(bounded.clone());
                if let Some(ref st) = output.structured {
                    structured_mutation_outputs.push((call.name.clone(), st.clone()));
                }
            }
            messages.push(ToolChatMessage::tool_result(
                &call.id,
                &call.name,
                &bounded,
                output.is_error,
            ));
            let output_preview = truncate_chars(&output.content, MAX_TRACE_OUTPUT_PREVIEW);
            if tool_trace.len() < MAX_TRACE_ENTRIES {
                tool_trace.push(AgentToolTraceEntry {
                    turn,
                    call_id: call.id.clone(),
                    tool_name: call.name.clone(),
                    arguments_preview: truncate_chars(&call.arguments_json, MAX_TRACE_ARGS_PREVIEW),
                    is_error: output.is_error,
                    denied: false,
                    output_preview: output_preview.clone(),
                });
            }
            emit_live_event(
                on_event,
                AgentLoopLiveEvent::ToolFinished {
                    turn,
                    call_id: call.id.clone(),
                    tool_name: call.name.clone(),
                    is_error: output.is_error,
                    denied: false,
                    output_preview,
                },
            );
            Ok(())
        }
        Err(err) => {
            if err.code == "cancelled" {
                return Err(err);
            }
            let denied = err.code == "tool_access_denied";
            if denied {
                *denied_tool_calls += 1;
            }
            let err_msg = format!("Tool error [{}]: {}", err.code, err.message);
            messages.push(ToolChatMessage::tool_result(
                &call.id, &call.name, &err_msg, true,
            ));
            let output_preview = truncate_chars(&err_msg, MAX_TRACE_OUTPUT_PREVIEW);
            if tool_trace.len() < MAX_TRACE_ENTRIES {
                tool_trace.push(AgentToolTraceEntry {
                    turn,
                    call_id: call.id.clone(),
                    tool_name: call.name.clone(),
                    arguments_preview: truncate_chars(&call.arguments_json, MAX_TRACE_ARGS_PREVIEW),
                    is_error: true,
                    denied,
                    output_preview: output_preview.clone(),
                });
            }
            emit_live_event(
                on_event,
                AgentLoopLiveEvent::ToolFinished {
                    turn,
                    call_id: call.id.clone(),
                    tool_name: call.name.clone(),
                    is_error: true,
                    denied,
                    output_preview,
                },
            );
            Ok(())
        }
    }
}

/// Runs a bounded tool-calling agent loop for a named `agent_id` in `AgentRegistry::builtin()`.
///
/// Enforces:
/// - Hard RBAC via `ToolRegistry::dispatch_allowed(&manifest.allowed_tools, ...)`
/// - Adversarial isolation for `claim-citation-auditor` (zero prose-write tools)
/// - `AgentBudgets { max_turns, max_tool_calls, max_total_tokens }`
/// - `CancellationToken` responsiveness before every LLM and tool call
/// - Short-lived SQLite locks (never held across `.await`)
pub async fn run_agent_loop(
    state: &Arc<AppState>,
    req: AgentLoopRequest,
    tool_registry: &ToolRegistry,
    cancel: &CancellationToken,
) -> AppResult<AgentLoopOutcome> {
    run_agent_loop_with_events(state, req, tool_registry, cancel, None).await
}

/// Variant of `run_agent_loop` that streams live turn, reasoning, text, and tool execution events
/// to an optional callback while batching contiguous allowed `ToolAccess::ReadOnly` tool calls
/// concurrently via `futures_util::future::join_all`.
pub async fn run_agent_loop_with_events(
    state: &Arc<AppState>,
    req: AgentLoopRequest,
    tool_registry: &ToolRegistry,
    cancel: &CancellationToken,
    on_event: Option<AgentLiveEmitter>,
) -> AppResult<AgentLoopOutcome> {
    if cancel.is_cancelled() {
        return Err(AppError::cancelled("Task cancelled"));
    }

    let registry = AgentRegistry::shared();
    let manifest = registry.get(req.agent_id.trim()).ok_or_else(|| {
        AppError::new(
            "agent_not_found",
            format!("Unknown built-in agent '{}'", req.agent_id),
        )
    })?;

    if manifest.id == "claim-citation-auditor"
        && let Some(forbidden) = manifest
            .allowed_tools
            .iter()
            .find(|tool| is_auditor_forbidden_tool(tool))
    {
        return Err(AppError::new(
            "tool_access_denied",
            format!(
                "Isolated auditor '{}' cannot hold prose/memory-write tool '{forbidden}'",
                manifest.id
            ),
        ));
    }

    let budgets = effective_budgets(manifest.budgets, req.budgets_override);
    let requested_role = req.role_override.unwrap_or(manifest.default_role);

    let effective_epistemic_mode = req
        .epistemic_mode
        .or_else(|| EpistemicMode::default_for_research_agent(&manifest.id));

    let (target, fallback_target) = {
        let conn = state.db_read()?;
        let target = resolve_role_target(&conn, state.secrets.as_ref(), requested_role)?;
        if !providers::budget_exempt(&target.config) {
            providers::check_monthly_budget(&conn)?;
        }
        let fallback_target = providers::resolve_role_fallback_target(
            &conn,
            state.secrets.as_ref(),
            requested_role,
            &target.config.id,
            &target.model,
        )
        .ok()
        .flatten();
        (target, fallback_target)
    };
    let memory_query = extract_memory_query_from_context(&req.prompt_context);
    let scoped_memories_block = recall_relevant_memories(
        state,
        &req.scope_kind,
        &req.scope_id,
        &memory_query,
        SCOPED_MEMORY_PROMPT_MAX_CHARS,
    )
    .await
    .unwrap_or_default();

    let provider = state
        .llm
        .provider_for(&target.config, target.model_caps.clone());
    let fallback_provider = fallback_target
        .as_ref()
        .map(|fb| state.llm.provider_for(&fb.config, fb.model_caps.clone()));

    let mut messages = build_stabilized_initial_messages(
        registry,
        &manifest.id,
        &req.out_lang,
        &req.prompt_context,
        effective_epistemic_mode,
        &scoped_memories_block,
    )?;

    let tool_defs = tool_registry.tool_defs_for_allowlist(&manifest.allowed_tools);
    let tool_ctx = ToolContext {
        state: Arc::clone(state),
        scope_kind: req.scope_kind.clone(),
        scope_id: req.scope_id.clone(),
        session_id: req.session_id.clone(),
        task_id: req.task_id.clone(),
        agent_id: manifest.id.clone(),
    };

    let mut turns_used: u32 = 0;
    let mut tool_calls_used: u32 = 0;
    let mut denied_tool_calls: u32 = 0;
    let mut prompt_tokens: u64 = 0;
    let mut completion_tokens: u64 = 0;
    let mut cost_cny: f64 = 0.0;
    let mut tool_trace: Vec<AgentToolTraceEntry> = Vec::new();
    let mut final_text = String::new();
    let mut last_assistant_text = String::new();
    let mut stop_reason = "max_turns".to_string();
    let mut read_only_memo: HashMap<(String, String), ToolOutput> = HashMap::new();
    let mut observed_tool_outputs: Vec<String> = Vec::new();
    let mut structured_mutation_outputs: Vec<(String, serde_json::Value)> = Vec::new();

    for turn in 1..=budgets.max_turns {
        if cancel.is_cancelled() {
            return Err(AppError::cancelled("Task cancelled"));
        }

        if turn > 4 {
            compact_agent_history(&mut messages);
        }

        if prompt_tokens.saturating_add(completion_tokens) >= budgets.max_total_tokens {
            stop_reason = "max_total_tokens".to_string();
            break;
        }

        let tool_budget_exhausted = tool_calls_used >= budgets.max_tool_calls;
        let (turn_tools, turn_choice) = if tool_budget_exhausted || tool_defs.is_empty() {
            (Vec::new(), ToolChoice::None)
        } else {
            (tool_defs.clone(), ToolChoice::Auto)
        };

        let fallback_ref = match (&fallback_provider, &fallback_target) {
            (Some(fb_p), Some(fb_t)) => Some((fb_p.as_ref(), fb_t.model.as_str())),
            _ => None,
        };
        let (resp, used_fallback) = match stream_agent_turn(
            state,
            provider.as_ref(),
            fallback_ref,
            ToolCompletionRequest {
                model: target.model.clone(),
                messages: messages.clone(),
                tools: turn_tools,
                tool_choice: turn_choice,
                temperature: req.temperature.or(Some(0.2)),
                max_tokens: req.max_tokens_per_turn,
            },
            budgets
                .max_total_tokens
                .saturating_sub(prompt_tokens)
                .saturating_sub(completion_tokens),
            cancel,
            turn,
            &on_event,
        )
        .await
        {
            Ok(result) => result,
            Err(error) if error.code == "context_budget_exceeded" => {
                stop_reason = "max_total_tokens".to_string();
                break;
            }
            Err(error) => return Err(error),
        };

        turns_used = turn;
        let turn_usage = Usage {
            prompt_tokens: resp.usage.prompt_tokens,
            completion_tokens: resp.usage.completion_tokens,
        };
        prompt_tokens = prompt_tokens.saturating_add(turn_usage.prompt_tokens);
        completion_tokens = completion_tokens.saturating_add(turn_usage.completion_tokens);

        let (used_provider_id, used_provider_kind, used_model) =
            if used_fallback && let Some(ref fb_t) = fallback_target {
                (fb_t.config.id.as_str(), fb_t.config.kind.as_str(), fb_t.model.as_str())
            } else {
                (
                    target.config.id.as_str(),
                    target.config.kind.as_str(),
                    target.model.as_str(),
                )
            };

        let turn_cost = providers::estimate_usage_cost_cny(
            Some(used_provider_kind),
            used_model,
            turn_usage.prompt_tokens,
            turn_usage.completion_tokens,
            now_millis(),
        );
        cost_cny += turn_cost;

        if turn_usage.prompt_tokens > 0 || turn_usage.completion_tokens > 0 {
            let conn = state
                .db
                .lock()
                .map_err(|_| AppError::db("DB lock poisoned"))?;
            let _ = providers::record_usage_for_task(
                &conn,
                used_provider_id,
                used_model,
                target.role,
                &turn_usage,
                req.task_id.as_deref(),
                req.step_id.as_deref(),
            );
        }

        let assistant_text = resp.content.clone().unwrap_or_default();
        if !assistant_text.trim().is_empty() {
            last_assistant_text = assistant_text.clone();
        }

        if resp.tool_calls.is_empty() {
            final_text = assistant_text;
            stop_reason = if tool_budget_exhausted {
                "max_tool_calls".to_string()
            } else {
                "completed".to_string()
            };
            break;
        }

        if tool_budget_exhausted {
            if !assistant_text.trim().is_empty() {
                final_text = assistant_text;
            }
            stop_reason = "max_tool_calls".to_string();
            break;
        }

        messages.push(ToolChatMessage::assistant_tool_calls(
            assistant_text,
            resp.tool_calls.clone(),
        ));

        let is_allowed_read_only = |call: &ToolCall| -> bool {
            let requested_name = call.name.trim();
            !requested_name.is_empty()
                && manifest
                    .allowed_tools
                    .iter()
                    .any(|entry| entry.trim() == requested_name)
                && tool_registry
                    .get(requested_name)
                    .is_some_and(|t| t.access() == ToolAccess::ReadOnly)
        };

        let mut hit_tool_budget = false;
        let mut call_idx = 0usize;
        while call_idx < resp.tool_calls.len() {
            if cancel.is_cancelled() {
                return Err(AppError::cancelled("Task cancelled"));
            }

            if tool_calls_used >= budgets.max_tool_calls {
                hit_tool_budget = true;
                let call = &resp.tool_calls[call_idx];
                let args_preview = truncate_chars(&call.arguments_json, MAX_TRACE_ARGS_PREVIEW);
                emit_live_event(
                    &on_event,
                    AgentLoopLiveEvent::ToolStarted {
                        turn,
                        call_id: call.id.clone(),
                        tool_name: call.name.clone(),
                        args_preview: args_preview.clone(),
                    },
                );
                let msg = format!(
                    "Tool call budget exceeded ({}/{}). Do not call more tools; emit your final summary.",
                    tool_calls_used, budgets.max_tool_calls
                );
                messages.push(ToolChatMessage::tool_result(
                    &call.id, &call.name, &msg, true,
                ));
                let output_preview = truncate_chars(&msg, MAX_TRACE_OUTPUT_PREVIEW);
                if tool_trace.len() < MAX_TRACE_ENTRIES {
                    tool_trace.push(AgentToolTraceEntry {
                        turn,
                        call_id: call.id.clone(),
                        tool_name: call.name.clone(),
                        arguments_preview: args_preview,
                        is_error: true,
                        denied: false,
                        output_preview: output_preview.clone(),
                    });
                }
                emit_live_event(
                    &on_event,
                    AgentLoopLiveEvent::ToolFinished {
                        turn,
                        call_id: call.id.clone(),
                        tool_name: call.name.clone(),
                        is_error: true,
                        denied: false,
                        output_preview,
                    },
                );
                call_idx += 1;
                continue;
            }

            if is_allowed_read_only(&resp.tool_calls[call_idx]) {
                let remaining_budget = (budgets.max_tool_calls - tool_calls_used) as usize;
                let mut batch_end = call_idx;
                while batch_end < resp.tool_calls.len()
                    && (batch_end - call_idx) < remaining_budget
                    && is_allowed_read_only(&resp.tool_calls[batch_end])
                {
                    batch_end += 1;
                }
                let batch = &resp.tool_calls[call_idx..batch_end];
                tool_calls_used += batch.len() as u32;

                enum ReadBatchSlot {
                    Cached(ToolOutput),
                    Unique {
                        idx: usize,
                        memo_key: Option<(String, String)>,
                    },
                    Shared {
                        idx: usize,
                        memo_key: Option<(String, String)>,
                    },
                }

                let mut slots: Vec<ReadBatchSlot> = Vec::with_capacity(batch.len());
                let mut in_flight_keys: HashMap<(String, String), usize> = HashMap::new();
                let mut unique_calls: Vec<&ToolCall> = Vec::new();

                for call in batch {
                    let args_preview = truncate_chars(&call.arguments_json, MAX_TRACE_ARGS_PREVIEW);
                    emit_live_event(
                        &on_event,
                        AgentLoopLiveEvent::ToolStarted {
                            turn,
                            call_id: call.id.clone(),
                            tool_name: call.name.clone(),
                            args_preview,
                        },
                    );
                    let requested_name = call.name.trim();
                    let memo_key = canonicalize_tool_args(&call.arguments_json)
                        .map(|canon_args| (requested_name.to_string(), canon_args));

                    if let Some(ref key) = memo_key
                        && let Some(cached) = read_only_memo.get(key)
                    {
                        slots.push(ReadBatchSlot::Cached(cached.clone()));
                    } else if let Some(ref key) = memo_key
                        && let Some(&existing_idx) = in_flight_keys.get(key)
                    {
                        slots.push(ReadBatchSlot::Shared {
                            idx: existing_idx,
                            memo_key,
                        });
                    } else {
                        let uidx = unique_calls.len();
                        if let Some(ref key) = memo_key {
                            in_flight_keys.insert(key.clone(), uidx);
                        }
                        unique_calls.push(call);
                        slots.push(ReadBatchSlot::Unique {
                            idx: uidx,
                            memo_key,
                        });
                    }
                }

                let unique_results: Vec<AppResult<ToolOutput>> = if unique_calls.is_empty() {
                    Vec::new()
                } else {
                    let futs = unique_calls.iter().map(|call| {
                        let allowed = &manifest.allowed_tools;
                        let ctx = &tool_ctx;
                        async move {
                            if cancel.is_cancelled() {
                                return Err(AppError::cancelled("Task cancelled"));
                            }
                            tokio::select! {
                                biased;
                                _ = cancel.cancelled() => Err(AppError::cancelled("Task cancelled")),
                                res = tool_registry.dispatch_allowed(allowed, call, ctx) => res,
                            }
                        }
                    });
                    futures_util::future::join_all(futs).await
                };

                if cancel.is_cancelled()
                    || unique_results
                        .iter()
                        .any(|r| matches!(r, Err(e) if e.code == "cancelled"))
                {
                    return Err(AppError::cancelled("Task cancelled"));
                }

                for (call, slot) in batch.iter().zip(slots) {
                    let dispatch_res = match slot {
                        ReadBatchSlot::Cached(output) => Ok(output),
                        ReadBatchSlot::Unique { idx, memo_key } => {
                            let res = unique_results[idx].clone();
                            if let (Some(key), Ok(output)) = (memo_key, &res)
                                && !output.is_error
                            {
                                read_only_memo.insert(key, output.clone());
                            }
                            res
                        }
                        ReadBatchSlot::Shared { idx, memo_key } => {
                            if let Ok(output) = &unique_results[idx]
                                && !output.is_error
                            {
                                Ok(output.clone())
                            } else {
                                // Never memoize/share errored tool calls: re-execute fresh!
                                if cancel.is_cancelled() {
                                    return Err(AppError::cancelled("Task cancelled"));
                                }
                                let res = tokio::select! {
                                    biased;
                                    _ = cancel.cancelled() => Err(AppError::cancelled("Task cancelled")),
                                    r = tool_registry.dispatch_allowed(&manifest.allowed_tools, call, &tool_ctx) => r,
                                };
                                if let (Some(key), Ok(output)) = (memo_key, &res)
                                    && !output.is_error
                                {
                                    read_only_memo.insert(key, output.clone());
                                }
                                res
                            }
                        }
                    };
                    apply_tool_dispatch_outcome(
                        turn,
                        call,
                        dispatch_res,
                        &mut messages,
                        &mut tool_trace,
                        &mut observed_tool_outputs,
                        &mut structured_mutation_outputs,
                        &mut denied_tool_calls,
                        &on_event,
                    )?;
                }

                call_idx = batch_end;
                continue;
            }

            // Sequential barrier for ProposeWrite / MutateState / denied / unregistered calls
            let call = &resp.tool_calls[call_idx];
            tool_calls_used += 1;
            let requested_name = call.name.trim();
            let is_allowed = !requested_name.is_empty()
                && manifest
                    .allowed_tools
                    .iter()
                    .any(|entry| entry.trim() == requested_name);
            let tool_access = if is_allowed {
                tool_registry.get(requested_name).map(|t| t.access())
            } else {
                None
            };

            let args_preview = truncate_chars(&call.arguments_json, MAX_TRACE_ARGS_PREVIEW);
            emit_live_event(
                &on_event,
                AgentLoopLiveEvent::ToolStarted {
                    turn,
                    call_id: call.id.clone(),
                    tool_name: call.name.clone(),
                    args_preview,
                },
            );

            let dispatch_res = tokio::select! {
                biased;
                _ = cancel.cancelled() => Err(AppError::cancelled("Task cancelled")),
                res = tool_registry.dispatch_allowed(&manifest.allowed_tools, call, &tool_ctx) => res,
            };
            if matches!(
                tool_access,
                Some(ToolAccess::ProposeWrite | ToolAccess::MutateState)
            ) {
                read_only_memo.clear();
            }

            apply_tool_dispatch_outcome(
                turn,
                call,
                dispatch_res,
                &mut messages,
                &mut tool_trace,
                &mut observed_tool_outputs,
                &mut structured_mutation_outputs,
                &mut denied_tool_calls,
                &on_event,
            )?;
            call_idx += 1;
        }

        if prompt_tokens.saturating_add(completion_tokens) >= budgets.max_total_tokens {
            stop_reason = "max_total_tokens".to_string();
            break;
        }
        if hit_tool_budget {
            stop_reason = "max_tool_calls".to_string();
            if cancel.is_cancelled() {
                return Err(AppError::cancelled("Task cancelled"));
            }
            if prompt_tokens.saturating_add(completion_tokens) < budgets.max_total_tokens {
                if turns_used >= 4 {
                    compact_agent_history(&mut messages);
                }
                let synth_turn = turns_used.saturating_add(1);
                let fallback_ref = match (&fallback_provider, &fallback_target) {
                    (Some(fb_p), Some(fb_t)) => Some((fb_p.as_ref(), fb_t.model.as_str())),
                    _ => None,
                };
                let (synth_resp, synth_used_fallback) = match stream_agent_turn(
                    state,
                    provider.as_ref(),
                    fallback_ref,
                    ToolCompletionRequest {
                        model: target.model.clone(),
                        messages: messages.clone(),
                        tools: Vec::new(),
                        tool_choice: ToolChoice::None,
                        temperature: req.temperature.or(Some(0.2)),
                        max_tokens: req.max_tokens_per_turn,
                    },
                    budgets
                        .max_total_tokens
                        .saturating_sub(prompt_tokens)
                        .saturating_sub(completion_tokens),
                    cancel,
                    synth_turn,
                    &on_event,
                )
                .await
                {
                    Ok(result) => result,
                    Err(error) if error.code == "context_budget_exceeded" => {
                        stop_reason = "max_total_tokens".to_string();
                        break;
                    }
                    Err(error) => return Err(error),
                };
                turns_used = turns_used.saturating_add(1);
                let synth_usage = Usage {
                    prompt_tokens: synth_resp.usage.prompt_tokens,
                    completion_tokens: synth_resp.usage.completion_tokens,
                };
                prompt_tokens = prompt_tokens.saturating_add(synth_usage.prompt_tokens);
                completion_tokens = completion_tokens.saturating_add(synth_usage.completion_tokens);
                let (synth_pid, synth_pkind, synth_model) =
                    if synth_used_fallback && let Some(ref fb_t) = fallback_target {
                        (fb_t.config.id.as_str(), fb_t.config.kind.as_str(), fb_t.model.as_str())
                    } else {
                        (
                            target.config.id.as_str(),
                            target.config.kind.as_str(),
                            target.model.as_str(),
                        )
                    };
                cost_cny += providers::estimate_usage_cost_cny(
                    Some(synth_pkind),
                    synth_model,
                    synth_usage.prompt_tokens,
                    synth_usage.completion_tokens,
                    now_millis(),
                );
                if synth_usage.prompt_tokens > 0 || synth_usage.completion_tokens > 0 {
                    let conn = state
                        .db
                        .lock()
                        .map_err(|_| AppError::db("DB lock poisoned"))?;
                    let _ = providers::record_usage_for_task(
                        &conn,
                        synth_pid,
                        synth_model,
                        target.role,
                        &synth_usage,
                        req.task_id.as_deref(),
                        req.step_id.as_deref(),
                    );
                }
                if let Some(summary) = synth_resp.content
                    && !summary.trim().is_empty()
                {
                    final_text = summary;
                }
            }
            break;
        }
        if turn == budgets.max_turns {
            stop_reason = "max_turns".to_string();
        }
    }

    if final_text.trim().is_empty() && !last_assistant_text.trim().is_empty() {
        final_text = last_assistant_text;
    }

    let (epistemic_report, distilled_memories) = {
        let conn = state
            .db
            .lock()
            .map_err(|_| AppError::db("DB lock poisoned"))?;
        let distilled = if !structured_mutation_outputs.is_empty() {
            distill_post_run_memories(
                &conn,
                &manifest.id,
                &req.scope_kind,
                &req.scope_id,
                &structured_mutation_outputs,
            )
        } else {
            Vec::new()
        };
        let report = if let Some(mode) = effective_epistemic_mode {
            let pid_opt = if req.scope_kind.eq_ignore_ascii_case("research_project")
                && !req.scope_id.trim().is_empty()
            {
                Some(req.scope_id.trim())
            } else {
                None
            };
            let tool_refs: Vec<&str> = observed_tool_outputs.iter().map(String::as_str).collect();
            let report = validate_epistemic_output(
                &conn,
                pid_opt,
                mode,
                &final_text,
                &tool_refs,
                &req.out_lang,
            )?;
            if mode == EpistemicMode::Exploration && report.sanitized_text != final_text {
                final_text = report.sanitized_text.clone();
            }
            Some(report)
        } else {
            None
        };
        (report, distilled)
    };

    for rec in &distilled_memories {
        let _ = sync_memory_embedding_best_effort(state, rec).await;
    }

    let total_tokens = prompt_tokens.saturating_add(completion_tokens);
    Ok(AgentLoopOutcome {
        agent_id: manifest.id.clone(),
        text: final_text.clone(),
        final_text,
        stop_reason,
        turns_used,
        tool_calls_used,
        denied_tool_calls,
        prompt_tokens,
        completion_tokens,
        total_tokens,
        cost_cny,
        tool_trace,
        epistemic_report,
    })
}

fn resolve_scope_id_from_context(scope: &ScopeContext, ctx_val: &serde_json::Value) -> String {
    if let Some(id) = ctx_val
        .get("scopeId")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return id.to_string();
    }
    scope
        .research_project_id
        .clone()
        .or_else(|| scope.paper_id.clone())
        .or_else(|| scope.material_id.clone())
        .or_else(|| scope.plan_id.clone())
        .or_else(|| scope.course_id.clone())
        .unwrap_or_default()
}

fn render_step_with_value(
    val: &serde_json::Value,
    env: &minijinja::Environment<'_>,
    ctx_val: &serde_json::Value,
) -> serde_json::Value {
    match val {
        serde_json::Value::String(s) if s.contains("{{") || s.contains("{%") => {
            match render_inline_template(env, s, ctx_val) {
                Ok(r) => serde_json::Value::String(r),
                Err(_) => serde_json::Value::String(s.clone()),
            }
        }
        serde_json::Value::Array(arr) => serde_json::Value::Array(
            arr.iter()
                .map(|i| render_step_with_value(i, env, ctx_val))
                .collect(),
        ),
        serde_json::Value::Object(map) => {
            let mut out = serde_json::Map::with_capacity(map.len());
            for (k, v) in map {
                out.insert(k.clone(), render_step_with_value(v, env, ctx_val));
            }
            serde_json::Value::Object(out)
        }
        other => other.clone(),
    }
}

/// Adapter invoked by `TaskRunner` when executing a `StepKind::AgentLoop` step in a skill workflow.
#[allow(clippy::too_many_arguments)]
pub async fn execute_agent_loop_step(
    state: &Arc<AppState>,
    task_id: &str,
    step_id: &str,
    step: &SkillStepDef,
    scope: &ScopeContext,
    env: &minijinja::Environment<'_>,
    ctx_val: &serde_json::Value,
    cancel: &CancellationToken,
) -> AppResult<(serde_json::Value, u64, u64, f64)> {
    let raw_agent = step
        .with
        .get("agent")
        .or_else(|| step.with.get("agentId"))
        .or_else(|| step.with.get("agent_id"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            AppError::skill_invalid(format!(
                "AgentLoop step '{}' must specify 'with.agent' (agent manifest ID)",
                step.id
            ))
        })?;
    let agent_id = if raw_agent.contains("{{") {
        render_inline_template(env, raw_agent, ctx_val)?
    } else {
        raw_agent.to_string()
    };

    let role_override = match step.role.as_deref() {
        Some(r) if !r.trim().is_empty() => Some(parse_model_role(Some(r))?),
        _ => None,
    };

    let max_turns = step
        .with
        .get("maxTurns")
        .or_else(|| step.with.get("max_turns"))
        .and_then(|v| v.as_u64())
        .map(|n| n as u32);
    let max_tool_calls = step
        .with
        .get("maxToolCalls")
        .or_else(|| step.with.get("max_tool_calls"))
        .and_then(|v| v.as_u64())
        .map(|n| n as u32);
    let max_total_tokens = step
        .with
        .get("maxTotalTokens")
        .or_else(|| step.with.get("max_total_tokens"))
        .and_then(|v| v.as_u64());

    let budgets_override =
        if max_turns.is_some() || max_tool_calls.is_some() || max_total_tokens.is_some() {
            Some(AgentBudgets {
                max_turns: max_turns.unwrap_or(0),
                max_tool_calls: max_tool_calls.unwrap_or(0),
                max_total_tokens: max_total_tokens.unwrap_or(0),
            })
        } else {
            None
        };

    let out_lang = ctx_val
        .get("out_lang")
        .and_then(|v| v.as_str())
        .unwrap_or("en-US")
        .to_string();

    let mut prompt_ctx = ctx_val.clone();
    let rendered_with = render_step_with_value(&step.with, env, ctx_val);
    if let (Some(base_obj), Some(with_obj)) = (prompt_ctx.as_object_mut(), rendered_with.as_object())
    {
        for (k, v) in with_obj {
            if !matches!(
                k.as_str(),
                "agent"
                    | "agentId"
                    | "agent_id"
                    | "maxTurns"
                    | "max_turns"
                    | "maxToolCalls"
                    | "max_tool_calls"
                    | "maxTotalTokens"
                    | "max_total_tokens"
            ) {
                base_obj.insert(k.clone(), v.clone());
            }
        }
    }

    let scope_id = resolve_scope_id_from_context(scope, ctx_val);
    let req = AgentLoopRequest {
        agent_id,
        scope_kind: scope.scope_kind.clone(),
        scope_id,
        task_id: Some(task_id.to_string()),
        step_id: Some(step_id.to_string()),
        session_id: None,
        role_override,
        out_lang,
        prompt_context: prompt_ctx,
        budgets_override,
        temperature: None,
        max_tokens_per_turn: None,
        epistemic_mode: None,
    };

    let tool_registry = match AgentRegistry::shared().get(req.agent_id.trim()) {
        Some(manifest) if manifest.domain == AgentDomain::Learning => {
            ToolRegistry::with_learning_tools()
        }
        _ => ToolRegistry::with_research_tools(),
    };
    let outcome = run_agent_loop(state, req, &tool_registry, cancel).await?;
    let val = serde_json::to_value(&outcome)?;
    Ok((
        val,
        outcome.prompt_tokens,
        outcome.completion_tokens,
        outcome.cost_cny,
    ))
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
    use crate::db::open_memory;
    use crate::llm::ModelCaps;
    use crate::llm::gateway::{LlmGateway, RetryConfig};
    use crate::llm::transport::DirectHttpTransport;
    use crate::providers::{ProviderInput, ProviderKind, set_model_caps, upsert_provider};
    use crate::research::library::research_project_upsert;
    use crate::research::types::ResearchProjectInput;
    use crate::research::workbench::{
        ResultFactStatus, ResultFactUpsertInput, upsert_result_fact,
    };
    use crate::secrets::MemoryStore;
    use crate::settings::{AppSettings, ModelRef, set_settings};
    use crate::sidecar::SidecarManager;

    #[test]
    fn dataset_memory_tracks_stable_ids_across_chinese_names_and_renames() {
        let conn = open_memory().unwrap();
        let save = |id: &str, name: &str| {
            distill_post_run_memories(
                &conn,
                "dataset-architect",
                "research_project",
                "p",
                &[(
                    "upsert_dataset_spec".to_string(),
                    json!({"spec": {"id":id, "name":name, "status":"validated"}}),
                )],
            )
            .remove(0)
        };
        let train = save("x1", "训练集");
        let test = save("x2", "测试集");
        assert_ne!(train.id, test.id);
        let renamed = save("x1", "新名称");
        assert_eq!(renamed.id, train.id);
        assert!(renamed.content.contains("新名称"));
        assert_eq!(save("x2", "测试集").id, test.id);
    }

    struct SequenceJsonResponder {
        idx: Arc<AtomicUsize>,
        bodies: Vec<serde_json::Value>,
    }

    impl Respond for SequenceJsonResponder {
        fn respond(&self, _req: &Request) -> ResponseTemplate {
            let i = self.idx.fetch_add(1, Ordering::SeqCst);
            let body = self
                .bodies
                .get(i)
                .unwrap_or_else(|| self.bodies.last().unwrap());
            ResponseTemplate::new(200).set_body_json(body.clone())
        }
    }

    fn setup_state_with_llm(llm_uri: &str) -> (Arc<AppState>, tempfile::TempDir, String) {
        let dir = tempdir().unwrap();
        let conn = open_memory().unwrap();
        let http = crate::http_client();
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

        let project_id = {
            let conn = state.db.lock().unwrap();
            let prov = upsert_provider(
                &conn,
                state.secrets.as_ref(),
                ProviderInput {
                    id: None,
                    name: "Mock OpenAI".to_string(),
                    kind: ProviderKind::OpenaiCompatible,
                    base_url: llm_uri.to_string(),
                    api_key: Some("sk-test".to_string()),
                },
            )
            .unwrap();
            set_model_caps(
                &conn,
                &prov.id,
                "gpt-test",
                &ModelCaps {
                    vision: false,
                    json: true,
                    tools: true,
                    reasoning: false,
                    context_window: Some(64_000),
                },
            )
            .unwrap();
            let mut roles = HashMap::new();
            roles.insert(
                ModelRole::Main,
                ModelRef {
                    provider_id: prov.id.clone(),
                    model: "gpt-test".to_string(),
                },
            );
            roles.insert(
                ModelRole::Reasoner,
                ModelRef {
                    provider_id: prov.id,
                    model: "gpt-test".to_string(),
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

            let proj = research_project_upsert(
                &conn,
                ResearchProjectInput {
                    title: "AgentLoop Test Project".to_string(),
                    ..Default::default()
                },
            )
            .unwrap();
            upsert_result_fact(
                &conn,
                ResultFactUpsertInput {
                    project_id: proj.id.clone(),
                    fact_code: Some("N001".to_string()),
                    metric: "BLEU".to_string(),
                    value: "32.4".to_string(),
                    status: Some(ResultFactStatus::Observed),
                    ..Default::default()
                },
            )
            .unwrap();
            proj.id
        };

        (state, dir, project_id)
    }

    #[tokio::test]
    async fn agent_loop_enforces_rbac_denial_and_completes_cleanly() {
        let server = MockServer::start().await;
        let idx = Arc::new(AtomicUsize::new(0));
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(SequenceJsonResponder {
                idx: Arc::clone(&idx),
                bodies: vec![
                    // Turn 1: Auditor tries BOTH an allowed tool and a forbidden prose-write tool
                    json!({
                        "choices": [{
                            "message": {
                                "role": "assistant",
                                "content": null,
                                "tool_calls": [
                                    {
                                        "id": "call_ok_1",
                                        "type": "function",
                                        "function": {
                                            "name": "lookup_result_facts",
                                            "arguments": "{\"factCodes\":[\"N001\"]}"
                                        }
                                    },
                                    {
                                        "id": "call_denied_2",
                                        "type": "function",
                                        "function": {
                                            "name": "write_manuscript_section",
                                            "arguments": "{\"draft\":\"hacked\"}"
                                        }
                                    }
                                ]
                            },
                            "finish_reason": "tool_calls"
                        }],
                        "usage": { "prompt_tokens": 120, "completion_tokens": 35 }
                    }),
                    // Turn 2: Auditor finishes with structured summary
                    json!({
                        "choices": [{
                            "message": {
                                "role": "assistant",
                                "content": "Verified N001 = 32.4. Prose editing correctly denied."
                            },
                            "finish_reason": "stop"
                        }],
                        "usage": { "prompt_tokens": 200, "completion_tokens": 25 }
                    }),
                ],
            })
            .expect(2)
            .mount(&server)
            .await;

        let (state, _dir, project_id) = setup_state_with_llm(&server.uri());
        let reg = ToolRegistry::with_research_tools();
        let cancel = CancellationToken::new();

        let outcome = run_agent_loop(
            &state,
            AgentLoopRequest {
                agent_id: "claim-citation-auditor".to_string(),
                scope_kind: "research_project".to_string(),
                scope_id: project_id,
                task_id: None,
                step_id: None,
                session_id: None,
                role_override: Some(ModelRole::Reasoner),
                out_lang: "en-US".to_string(),
                prompt_context: json!({ "auditScope": "Check N001" }),
                budgets_override: None,
                temperature: Some(0.0),
                max_tokens_per_turn: None,
                epistemic_mode: None,
            },
            &reg,
            &cancel,
        )
        .await
        .unwrap();

        assert_eq!(outcome.stop_reason, "completed");
        assert_eq!(outcome.turns_used, 2);
        assert_eq!(outcome.tool_calls_used, 2);
        assert_eq!(outcome.denied_tool_calls, 1);
        assert_eq!(outcome.prompt_tokens, 320);
        assert_eq!(outcome.completion_tokens, 60);
        assert!(outcome.final_text.contains("32.4"));
        assert!(!outcome.tool_trace[0].denied);
        assert!(outcome.tool_trace[1].denied);
        assert!(outcome.tool_trace[1].output_preview.contains("tool_access_denied"));
    }

    #[tokio::test]
    async fn agent_loop_enforces_max_tool_calls_and_max_turns_and_token_budgets() {
        // 1. max_tool_calls cap
        let server = MockServer::start().await;
        let idx = Arc::new(AtomicUsize::new(0));
        let infinite_tool_call = json!({
            "choices": [{
                "message": {
                    "role": "assistant",
                    "content": "Calling lookup again",
                    "tool_calls": [
                        {
                            "id": "call_a",
                            "type": "function",
                            "function": {
                                "name": "lookup_result_facts",
                                "arguments": "{}"
                            }
                        },
                        {
                            "id": "call_b",
                            "type": "function",
                            "function": {
                                "name": "lookup_result_facts",
                                "arguments": "{}"
                            }
                        }
                    ]
                },
                "finish_reason": "tool_calls"
            }],
            "usage": { "prompt_tokens": 50, "completion_tokens": 15 }
        });
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(SequenceJsonResponder {
                idx: Arc::clone(&idx),
                bodies: vec![infinite_tool_call],
            })
            .mount(&server)
            .await;

        let (state, _dir, project_id) = setup_state_with_llm(&server.uri());
        let reg = ToolRegistry::with_research_tools();

        let cap_tools = run_agent_loop(
            &state,
            AgentLoopRequest {
                agent_id: "claim-citation-auditor".to_string(),
                scope_kind: "research_project".to_string(),
                scope_id: project_id.clone(),
                task_id: None,
                step_id: None,
                session_id: None,
                role_override: None,
                out_lang: "en-US".to_string(),
                prompt_context: json!({}),
                budgets_override: Some(AgentBudgets {
                    max_turns: 5,
                    max_tool_calls: 1,
                    max_total_tokens: 50_000,
                }),
                temperature: None,
                max_tokens_per_turn: None,
                epistemic_mode: None,
            },
            &reg,
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(cap_tools.stop_reason, "max_tool_calls");
        assert_eq!(cap_tools.tool_calls_used, 1);

        // 2. max_total_tokens cap
        let cap_tokens = run_agent_loop(
            &state,
            AgentLoopRequest {
                agent_id: "claim-citation-auditor".to_string(),
                scope_kind: "research_project".to_string(),
                scope_id: project_id.clone(),
                task_id: None,
                step_id: None,
                session_id: None,
                role_override: None,
                out_lang: "en-US".to_string(),
                prompt_context: json!({}),
                budgets_override: Some(AgentBudgets {
                    max_turns: 5,
                    max_tool_calls: 10,
                    max_total_tokens: 40,
                }),
                temperature: None,
                max_tokens_per_turn: None,
                epistemic_mode: None,
            },
            &reg,
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(cap_tokens.stop_reason, "max_total_tokens");
        assert_eq!(cap_tokens.turns_used, 0);
        assert_eq!(cap_tokens.total_tokens, 0);

        // 3. Cancellation check
        let cancel = CancellationToken::new();
        cancel.cancel();
        let cancelled = run_agent_loop(
            &state,
            AgentLoopRequest {
                agent_id: "claim-citation-auditor".to_string(),
                scope_kind: "research_project".to_string(),
                scope_id: project_id,
                task_id: None,
                step_id: None,
                session_id: None,
                role_override: None,
                out_lang: "en-US".to_string(),
                prompt_context: json!({}),
                budgets_override: None,
                temperature: None,
                max_tokens_per_turn: None,
                epistemic_mode: None,
            },
            &reg,
            &cancel,
        )
        .await
        .unwrap_err();
        assert_eq!(cancelled.code, "cancelled");
    }

    #[tokio::test]
    async fn agent_loop_memoizes_readonly_tools_counts_budget_skips_errors_and_invalidates_on_mutations() {
        use crate::tools::{AgentTool, ToolAccess, ToolContext, ToolOutput};

        let read_calls = Arc::new(AtomicUsize::new(0));
        let fail_calls = Arc::new(AtomicUsize::new(0));
        let mutate_calls = Arc::new(AtomicUsize::new(0));
        let propose_calls = Arc::new(AtomicUsize::new(0));

        struct CountingReadTool(Arc<AtomicUsize>);
        #[async_trait::async_trait]
        impl AgentTool for CountingReadTool {
            fn name(&self) -> &'static str {
                "lookup_result_facts"
            }
            fn description(&self) -> &'static str {
                "ReadOnly counting tool"
            }
            fn parameters_schema(&self) -> serde_json::Value {
                json!({"type": "object"})
            }
            fn access(&self) -> ToolAccess {
                ToolAccess::ReadOnly
            }
            async fn execute(
                &self,
                _ctx: &ToolContext,
                _args: serde_json::Value,
            ) -> AppResult<ToolOutput> {
                let n = self.0.fetch_add(1, Ordering::SeqCst) + 1;
                Ok(ToolOutput::text(format!("read-result-{n}")))
            }
        }

        struct FailingReadTool(Arc<AtomicUsize>);
        #[async_trait::async_trait]
        impl AgentTool for FailingReadTool {
            fn name(&self) -> &'static str {
                "fetch_chunks_by_id"
            }
            fn description(&self) -> &'static str {
                "ReadOnly failing tool"
            }
            fn parameters_schema(&self) -> serde_json::Value {
                json!({"type": "object"})
            }
            fn access(&self) -> ToolAccess {
                ToolAccess::ReadOnly
            }
            async fn execute(
                &self,
                _ctx: &ToolContext,
                _args: serde_json::Value,
            ) -> AppResult<ToolOutput> {
                let n = self.0.fetch_add(1, Ordering::SeqCst) + 1;
                Ok(ToolOutput::error(format!("transient-err-{n}")))
            }
        }

        struct MutateTool(Arc<AtomicUsize>);
        #[async_trait::async_trait]
        impl AgentTool for MutateTool {
            fn name(&self) -> &'static str {
                "record_claim_audit"
            }
            fn description(&self) -> &'static str {
                "MutateState tool"
            }
            fn parameters_schema(&self) -> serde_json::Value {
                json!({"type": "object"})
            }
            fn access(&self) -> ToolAccess {
                ToolAccess::MutateState
            }
            async fn execute(
                &self,
                _ctx: &ToolContext,
                _args: serde_json::Value,
            ) -> AppResult<ToolOutput> {
                self.0.fetch_add(1, Ordering::SeqCst);
                Ok(ToolOutput::text("mutated"))
            }
        }

        struct ProposeTool(Arc<AtomicUsize>);
        #[async_trait::async_trait]
        impl AgentTool for ProposeTool {
            fn name(&self) -> &'static str {
                "run_manuscript_linters"
            }
            fn description(&self) -> &'static str {
                "ProposeWrite tool for testing invalidation"
            }
            fn parameters_schema(&self) -> serde_json::Value {
                json!({"type": "object"})
            }
            fn access(&self) -> ToolAccess {
                ToolAccess::ProposeWrite
            }
            async fn execute(
                &self,
                _ctx: &ToolContext,
                _args: serde_json::Value,
            ) -> AppResult<ToolOutput> {
                self.0.fetch_add(1, Ordering::SeqCst);
                Ok(ToolOutput::text("proposed"))
            }
        }

        let mut reg = ToolRegistry::new();
        reg.register(Arc::new(CountingReadTool(Arc::clone(&read_calls))));
        reg.register(Arc::new(FailingReadTool(Arc::clone(&fail_calls))));
        reg.register(Arc::new(MutateTool(Arc::clone(&mutate_calls))));
        reg.register(Arc::new(ProposeTool(Arc::clone(&propose_calls))));

        let server = MockServer::start().await;
        let idx = Arc::new(AtomicUsize::new(0));
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(SequenceJsonResponder {
                idx: Arc::clone(&idx),
                bodies: vec![
                    // Turn 1: 2 canonical-equivalent ReadOnly calls + 2 failing ReadOnly calls + MutateState + ReadOnly + ProposeWrite + ReadOnly
                    json!({
                        "choices": [{
                            "message": {
                                "role": "assistant",
                                "content": null,
                                "tool_calls": [
                                    {
                                        "id": "c1",
                                        "type": "function",
                                        "function": {
                                            "name": "lookup_result_facts",
                                            "arguments": "{\"b\":2,\"nested\":{\"z\":9,\"a\":1},\"a\":1}"
                                        }
                                    },
                                    {
                                        "id": "c2",
                                        "type": "function",
                                        "function": {
                                            "name": "lookup_result_facts",
                                            "arguments": "{\"a\":1,\"nested\":{\"a\":1,\"z\":9},\"b\":2}"
                                        }
                                    },
                                    {
                                        "id": "c3",
                                        "type": "function",
                                        "function": {
                                            "name": "fetch_chunks_by_id",
                                            "arguments": "{\"chunkIds\":[\"x\"]}"
                                        }
                                    },
                                    {
                                        "id": "c4",
                                        "type": "function",
                                        "function": {
                                            "name": "fetch_chunks_by_id",
                                            "arguments": "{\"chunkIds\":[\"x\"]}"
                                        }
                                    },
                                    {
                                        "id": "c5",
                                        "type": "function",
                                        "function": {
                                            "name": "record_claim_audit",
                                            "arguments": "{}"
                                        }
                                    },
                                    {
                                        "id": "c6",
                                        "type": "function",
                                        "function": {
                                            "name": "lookup_result_facts",
                                            "arguments": "{\"a\":1,\"nested\":{\"a\":1,\"z\":9},\"b\":2}"
                                        }
                                    },
                                    {
                                        "id": "c7",
                                        "type": "function",
                                        "function": {
                                            "name": "run_manuscript_linters",
                                            "arguments": "{}"
                                        }
                                    },
                                    {
                                        "id": "c8",
                                        "type": "function",
                                        "function": {
                                            "name": "lookup_result_facts",
                                            "arguments": "{\"a\":1,\"nested\":{\"a\":1,\"z\":9},\"b\":2}"
                                        }
                                    }
                                ]
                            },
                            "finish_reason": "tool_calls"
                        }],
                        "usage": { "prompt_tokens": 100, "completion_tokens": 30 }
                    }),
                    // Turn 2: Final response
                    json!({
                        "choices": [{
                            "message": {
                                "role": "assistant",
                                "content": "Done"
                            },
                            "finish_reason": "stop"
                        }],
                        "usage": { "prompt_tokens": 150, "completion_tokens": 10 }
                    }),
                ],
            })
            .mount(&server)
            .await;

        let (state, _dir, project_id) = setup_state_with_llm(&server.uri());
        let outcome = run_agent_loop(
            &state,
            AgentLoopRequest {
                agent_id: "claim-citation-auditor".to_string(),
                scope_kind: "research_project".to_string(),
                scope_id: project_id.clone(),
                task_id: None,
                step_id: None,
                session_id: None,
                role_override: None,
                out_lang: "en-US".to_string(),
                prompt_context: json!({ "auditScope": "memo test" }),
                budgets_override: Some(AgentBudgets {
                    max_turns: 5,
                    max_tool_calls: 10,
                    max_total_tokens: 50_000,
                }),
                temperature: Some(0.0),
                max_tokens_per_turn: None,
                epistemic_mode: None,
            },
            &reg,
            &CancellationToken::new(),
        )
        .await
        .unwrap();

        // c1 executes (read_calls=1), c2 hits memo (read_calls still 1),
        // c3 & c4 both execute because is_error==true is NEVER cached (fail_calls=2),
        // c5 MutateState invalidates memo (mutate_calls=1), c6 executes fresh (read_calls=2),
        // c7 ProposeWrite invalidates memo (propose_calls=1), c8 executes fresh (read_calls=3).
        assert_eq!(read_calls.load(Ordering::SeqCst), 3);
        assert_eq!(fail_calls.load(Ordering::SeqCst), 2);
        assert_eq!(mutate_calls.load(Ordering::SeqCst), 1);
        assert_eq!(propose_calls.load(Ordering::SeqCst), 1);
        // Memoized hit c2 STILL counts against budgets.max_tool_calls -> 8 total
        assert_eq!(outcome.tool_calls_used, 8);
        assert_eq!(outcome.tool_trace[0].output_preview, "read-result-1");
        assert_eq!(outcome.tool_trace[1].output_preview, "read-result-1");
        assert_eq!(outcome.tool_trace[5].output_preview, "read-result-2");
        assert_eq!(outcome.tool_trace[7].output_preview, "read-result-3");
    }

    #[test]
    fn kv_cache_prefix_stabilization_and_middle_history_compaction_preserve_invariants() {
        let reg = AgentRegistry::shared();

        // Session A and Session B have completely different dynamic blackboard contexts
        let msgs_a = build_stabilized_initial_messages(
            reg,
            "research-design-advisor",
            "en-US",
            &json!({
                "advisorMode": "red_team",
                "charterContext": "Project Alpha: Quantum Graph Routing",
                "paperEvidenceContext": "Baseline Alpha-1",
                "userQuestion": "Audit Alpha"
            }),
            Some(EpistemicMode::Exploration),
            "- [global:preference] (notation) Use Dirac bra-ket notation",
        )
        .unwrap();

        let msgs_b = build_stabilized_initial_messages(
            reg,
            "research-design-advisor",
            "en-US",
            &json!({
                "advisorMode": "red_team",
                "charterContext": "Project Beta: Sparse MoE Prefill",
                "paperEvidenceContext": "Baseline Beta-99",
                "userQuestion": "Audit Beta"
            }),
            Some(EpistemicMode::Grounded),
            "- [research_project:hypothesis] (h1) MoE load balance",
        )
        .unwrap();

        // messages[0] MUST be 100% byte-for-byte identical across both sessions for KV-cache hits!
        assert_eq!(msgs_a[0].role, ChatRole::System);
        assert_eq!(msgs_a[0].content, msgs_b[0].content);
        assert!(!msgs_a[0].content.contains("Project Alpha"));

        // Dynamic contracts, memories, and blackboard payloads live in messages[1]
        assert_eq!(msgs_a[1].role, ChatRole::User);
        assert!(msgs_a[1].content.contains("<epistemic_contract mode=\"exploration\">"));
        assert!(msgs_a[1].content.contains("<scoped_agent_memories>"));
        assert!(msgs_a[1].content.contains("Project Alpha: Quantum Graph Routing"));

        // Test deterministic middle-turn history compaction (>14 messages, tool-group safe)
        let mut history = msgs_a;
        for i in 1..=8 {
            let cid = format!("call_{i}");
            history.push(ToolChatMessage::assistant_tool_calls(
                "",
                vec![crate::llm::ToolCall {
                    id: cid.clone(),
                    name: "lookup_result_facts".to_string(),
                    arguments_json: format!("{{\"turn\":{i}}}"),
                }],
            ));
            history.push(ToolChatMessage::tool_result(
                &cid,
                "lookup_result_facts",
                format!("Fact output for turn {i}"),
                false,
            ));
        }
        assert_eq!(history.len(), 18);
        assert!(compact_agent_history(&mut history));
        assert!(history.len() < 14);
        assert_eq!(history[0].role, ChatRole::System);
        assert_eq!(history[1].role, ChatRole::User);
        assert!(history[1].content.contains("Project Alpha: Quantum Graph Routing"));
        assert!(history[1].content.contains("[Compacted Prior Tool Turns"));
        // Tail slice must start cleanly at an Assistant message, never an adjacent User or orphaned Tool!
        assert_eq!(history[2].role, ChatRole::Assistant);
        assert!(
            history
                .windows(2)
                .all(|w| !(w[0].role == ChatRole::User && w[1].role == ChatRole::User)),
            "must never emit consecutive ChatRole::User messages"
        );
        assert_valid_tool_call_pairing(&history);
    }

    fn assert_valid_tool_call_pairing(messages: &[ToolChatMessage]) {
        let mut idx = 0usize;
        while idx < messages.len() {
            let msg = &messages[idx];
            assert_ne!(
                msg.role,
                ChatRole::Tool,
                "orphan ChatRole::Tool at index {idx} without preceding Assistant(tool_calls)"
            );
            if let Some(ref calls) = msg.tool_calls
                && !calls.is_empty()
            {
                assert_eq!(
                    msg.role,
                    ChatRole::Assistant,
                    "non-assistant message at index {idx} carries tool_calls"
                );
                let expected_ids: Vec<&str> = calls.iter().map(|c| c.id.as_str()).collect();
                assert!(
                    idx + expected_ids.len() < messages.len(),
                    "Assistant(tool_calls) at index {idx} missing trailing Tool results"
                );
                let mut actual_ids: Vec<&str> = Vec::with_capacity(expected_ids.len());
                for offset in 1..=expected_ids.len() {
                    let tool_msg = &messages[idx + offset];
                    assert_eq!(
                        tool_msg.role,
                        ChatRole::Tool,
                        "Assistant(tool_calls) at index {idx} not immediately followed by Tool at {}",
                        idx + offset
                    );
                    actual_ids.push(
                        tool_msg
                            .tool_call_id
                            .as_deref()
                            .expect("Tool message missing tool_call_id"),
                    );
                }
                assert_eq!(
                    actual_ids, expected_ids,
                    "Tool result call_ids after index {idx} did not match Assistant(tool_calls)"
                );
                idx += 1 + expected_ids.len();
            } else {
                idx += 1;
            }
        }
    }

    #[test]
    fn compact_agent_history_preserves_tool_pairing_on_system_and_systemless_histories() {
        // 1. Standard `[System, User, (Assistant(tool_calls) + Tool*)*]` history (including multi-call turn)
        let mut with_system = vec![
            ToolChatMessage::system("Static KV prefix"),
            ToolChatMessage::user("Dynamic user prompt"),
        ];
        for i in 1..=7 {
            let c_a = format!("sys_call_{i}_a");
            let c_b = format!("sys_call_{i}_b");
            with_system.push(ToolChatMessage::assistant_tool_calls(
                format!("Turn {i} dispatch"),
                vec![
                    crate::llm::ToolCall {
                        id: c_a.clone(),
                        name: "lookup_result_facts".to_string(),
                        arguments_json: format!("{{\"turn\":{i},\"slot\":\"a\"}}"),
                    },
                    crate::llm::ToolCall {
                        id: c_b.clone(),
                        name: "list_dataset_specs".to_string(),
                        arguments_json: format!("{{\"turn\":{i},\"slot\":\"b\"}}"),
                    },
                ],
            ));
            with_system.push(ToolChatMessage::tool_result(
                &c_a,
                "lookup_result_facts",
                format!("Fact result {i}a"),
                false,
            ));
            with_system.push(ToolChatMessage::tool_result(
                &c_b,
                "list_dataset_specs",
                format!("Dataset result {i}b"),
                false,
            ));
        }
        assert!(compact_agent_history(&mut with_system));
        assert_eq!(with_system[0].role, ChatRole::System);
        assert_eq!(with_system[1].role, ChatRole::User);
        assert!(with_system[1].content.contains("Dynamic user prompt"));
        assert!(with_system[1].content.contains("[Compacted Prior Tool Turns"));
        assert_eq!(with_system[2].role, ChatRole::Assistant);
        assert!(
            with_system
                .windows(2)
                .all(|w| !(w[0].role == ChatRole::User && w[1].role == ChatRole::User)),
            "must not construct adjacent User messages"
        );
        assert_valid_tool_call_pairing(&with_system);

        // 2. Systemless `[User, (Assistant(tool_calls) + Tool)*]` history (regression for DEFECT-2:
        //    messages[1] is Turn-1 Assistant(tool_calls) and MUST NOT be orphaned in keep_head!)
        let mut systemless = vec![ToolChatMessage::user("Initial user request without system prompt")];
        for i in 1..=8 {
            let cid = format!("nosys_call_{i}");
            systemless.push(ToolChatMessage::assistant_tool_calls(
                "",
                vec![crate::llm::ToolCall {
                    id: cid.clone(),
                    name: "lookup_result_facts".to_string(),
                    arguments_json: format!("{{\"turn\":{i}}}"),
                }],
            ));
            systemless.push(ToolChatMessage::tool_result(
                &cid,
                "lookup_result_facts",
                format!("Systemless fact output {i}"),
                false,
            ));
        }
        assert_eq!(systemless.len(), 17);
        assert!(compact_agent_history(&mut systemless));
        assert_eq!(systemless[0].role, ChatRole::User);
        assert!(
            systemless[0]
                .content
                .contains("Initial user request without system prompt")
        );
        assert!(systemless[0].content.contains("[Compacted Prior Tool Turns"));
        assert!(systemless[0].content.contains("lookup_result_facts"));
        assert_eq!(systemless[1].role, ChatRole::Assistant);
        assert!(
            systemless
                .windows(2)
                .all(|w| !(w[0].role == ChatRole::User && w[1].role == ChatRole::User)),
            "must not construct adjacent User messages in systemless history"
        );
        assert_valid_tool_call_pairing(&systemless);

        // 3. Prefixless `[(Assistant(tool_calls) + Tool)*]` history starting directly at index 0
        let mut tool_first = Vec::new();
        for i in 1..=8 {
            let cid = format!("direct_call_{i}");
            tool_first.push(ToolChatMessage::assistant_tool_calls(
                "",
                vec![crate::llm::ToolCall {
                    id: cid.clone(),
                    name: "lookup_result_facts".to_string(),
                    arguments_json: format!("{{\"turn\":{i}}}"),
                }],
            ));
            tool_first.push(ToolChatMessage::tool_result(
                &cid,
                "lookup_result_facts",
                format!("Direct fact output {i}"),
                false,
            ));
        }
        assert!(compact_agent_history(&mut tool_first));
        assert_eq!(tool_first[0].role, ChatRole::User);
        assert!(tool_first[0].content.contains("[Compacted Prior Tool Turns"));
        assert_valid_tool_call_pairing(&tool_first);
    }

    #[tokio::test]
    async fn hit_tool_budget_runs_final_tool_choice_none_synthesis_and_execute_step_supports_learning_agents() {
        let server = MockServer::start().await;
        let idx = Arc::new(AtomicUsize::new(0));
        let turn1_two_tools = json!({
            "choices": [{
                "message": {
                    "role": "assistant",
                    "content": "",
                    "tool_calls": [
                        {
                            "id": "call_1",
                            "type": "function",
                            "function": { "name": "get_kp_mastery_and_prereqs", "arguments": "{\"kp_id\":\"kp_1\"}" }
                        },
                        {
                            "id": "call_2",
                            "type": "function",
                            "function": { "name": "get_kp_mastery_and_prereqs", "arguments": "{\"kp_id\":\"kp_1\"}" }
                        }
                    ]
                },
                "finish_reason": "tool_calls"
            }],
            "usage": { "prompt_tokens": 40, "completion_tokens": 20 }
        });
        let turn2_final_summary = json!({
            "choices": [{
                "message": {
                    "role": "assistant",
                    "content": "Final synthesized diagnosis after tool budget cap."
                },
                "finish_reason": "stop"
            }],
            "usage": { "prompt_tokens": 60, "completion_tokens": 25 }
        });

        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(SequenceJsonResponder {
                idx: Arc::clone(&idx),
                bodies: vec![turn1_two_tools, turn2_final_summary],
            })
            .mount(&server)
            .await;

        let (state, _dir, _project_id) = setup_state_with_llm(&server.uri());
        let course_id = {
            let conn = state.db.lock().unwrap();
            let c = crate::materials::course_create(&conn, "Calculus 101", None).unwrap();
            let now = crate::db::now_millis();
            conn.execute(
                "INSERT INTO knowledge_point (id, course_id, title, summary, difficulty, importance, tags_json, created_at, updated_at)
                 VALUES ('kp_1', ?1, 'Chain Rule', 'Composite derivatives', 2, 4, '[]', ?2, ?2)",
                rusqlite::params![&c.id, now],
            )
            .unwrap();
            c.id
        };

        let step = SkillStepDef {
            id: "coach_loop".to_string(),
            step_use: crate::skills::loader::StepKind::AgentLoop,
            role: None,
            prompt: None,
            when: None,
            with: json!({
                "agent": "socratic-coach",
                "maxTurns": 3,
                "maxToolCalls": 1
            }),
            output: None,
            over: None,
            steps: Vec::new(),
        };
        let scope = ScopeContext {
            scope_kind: "course".to_string(),
            course_id: Some(course_id.clone()),
            material_id: None,
            plan_id: None,
            research_project_id: None,
            paper_id: None,
            paper_ids: Vec::new(),
            default_title: "Calculus 101".to_string(),
            materials: Vec::new(),
            sections: Vec::new(),
        };
        let env = minijinja::Environment::new();
        let (val, pt, ct, _cost) = execute_agent_loop_step(
            &state,
            "task-learn-1",
            "step-learn-1",
            &step,
            &scope,
            &env,
            &json!({ "out_lang": "en-US", "scopeId": course_id }),
            &CancellationToken::new(),
        )
        .await
        .unwrap();

        assert_eq!(val["stopReason"], "max_tool_calls");
        assert_eq!(val["toolCallsUsed"], 1);
        assert_eq!(val["deniedToolCalls"], 0);
        assert_eq!(
            val["finalText"],
            "Final synthesized diagnosis after tool budget cap."
        );
        assert_eq!(pt, 100);
        assert_eq!(ct, 45);
    }

    #[tokio::test]
    async fn run_agent_loop_with_events_streams_live_deltas_and_parallelizes_read_only_batches_with_write_barriers()
    {
        use crate::tools::AgentTool;

        struct ConcurrentReadTool {
            barrier: Arc<tokio::sync::Barrier>,
            in_flight: Arc<AtomicUsize>,
            peak_in_flight: Arc<AtomicUsize>,
            invocations: Arc<AtomicUsize>,
            order_log: Arc<Mutex<Vec<String>>>,
        }

        #[async_trait::async_trait]
        impl AgentTool for ConcurrentReadTool {
            fn name(&self) -> &'static str {
                "search_academic_providers"
            }
            fn description(&self) -> &'static str {
                "Concurrent read-only test tool"
            }
            fn parameters_schema(&self) -> serde_json::Value {
                json!({ "type": "object", "properties": { "query": { "type": "string" } } })
            }
            fn access(&self) -> ToolAccess {
                ToolAccess::ReadOnly
            }
            async fn execute(
                &self,
                _ctx: &ToolContext,
                args: serde_json::Value,
            ) -> AppResult<ToolOutput> {
                let q = args
                    .get("query")
                    .and_then(|v| v.as_str())
                    .unwrap_or("unknown")
                    .to_string();
                let call_no = self.invocations.fetch_add(1, Ordering::SeqCst);
                let cur = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                self.peak_in_flight.fetch_max(cur, Ordering::SeqCst);
                // First two distinct calls in batch 1 MUST meet at the barrier simultaneously!
                // If execution were sequential, this wait would time out and fail the test.
                if call_no < 2 {
                    tokio::time::timeout(
                        std::time::Duration::from_secs(2),
                        self.barrier.wait(),
                    )
                    .await
                    .expect("contiguous ReadOnly tools must execute concurrently");
                }
                self.in_flight.fetch_sub(1, Ordering::SeqCst);
                self.order_log.lock().unwrap().push(format!("read:{q}:{call_no}"));
                Ok(ToolOutput::text(format!("hit:{q}:{call_no}")))
            }
        }

        struct WriteBarrierTool {
            in_flight_reads: Arc<AtomicUsize>,
            order_log: Arc<Mutex<Vec<String>>>,
        }

        #[async_trait::async_trait]
        impl AgentTool for WriteBarrierTool {
            fn name(&self) -> &'static str {
                "record_screening_candidate"
            }
            fn description(&self) -> &'static str {
                "Sequential write barrier test tool"
            }
            fn parameters_schema(&self) -> serde_json::Value {
                json!({ "type": "object" })
            }
            fn access(&self) -> ToolAccess {
                ToolAccess::MutateState
            }
            async fn execute(
                &self,
                _ctx: &ToolContext,
                _args: serde_json::Value,
            ) -> AppResult<ToolOutput> {
                assert_eq!(
                    self.in_flight_reads.load(Ordering::SeqCst),
                    0,
                    "MutateState tool must act as a barrier with zero concurrent read tools active"
                );
                self.order_log.lock().unwrap().push("write:barrier".to_string());
                Ok(ToolOutput::text("written"))
            }
        }

        struct SequenceSseResponder {
            idx: Arc<AtomicUsize>,
            streams: Vec<String>,
        }

        impl Respond for SequenceSseResponder {
            fn respond(&self, _req: &Request) -> ResponseTemplate {
                let i = self.idx.fetch_add(1, Ordering::SeqCst);
                let body = self
                    .streams
                    .get(i)
                    .unwrap_or_else(|| self.streams.last().unwrap());
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(body.clone())
            }
        }

        let server = MockServer::start().await;
        // Turn 1: [read(alpha), read(beta), read(alpha) [in-batch dedup!], write_barrier, read(alpha) [cache invalidated!]]
        let turn1_sse = concat!(
            "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"Plan parallel reads\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[",
            "{\"index\":0,\"id\":\"c1\",\"type\":\"function\",\"function\":{\"name\":\"search_academic_providers\",\"arguments\":\"{\\\"query\\\":\\\"alpha\\\"}\"}},",
            "{\"index\":1,\"id\":\"c2\",\"type\":\"function\",\"function\":{\"name\":\"search_academic_providers\",\"arguments\":\"{\\\"query\\\":\\\"beta\\\"}\"}},",
            "{\"index\":2,\"id\":\"c3\",\"type\":\"function\",\"function\":{\"name\":\"search_academic_providers\",\"arguments\":\"{\\\"query\\\":\\\"alpha\\\"}\"}},",
            "{\"index\":3,\"id\":\"c4\",\"type\":\"function\",\"function\":{\"name\":\"record_screening_candidate\",\"arguments\":\"{}\"}},",
            "{\"index\":4,\"id\":\"c5\",\"type\":\"function\",\"function\":{\"name\":\"search_academic_providers\",\"arguments\":\"{\\\"query\\\":\\\"alpha\\\"}\"}}",
            "]},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":30,\"completion_tokens\":20}}\n\n",
            "data: [DONE]\n\n"
        )
        .to_string();
        let turn2_sse = concat!(
            "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"Synthesize\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"Streamed \"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"answer.\"}}],\"finish_reason\":\"stop\"}\n\n",
            "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":40,\"completion_tokens\":10}}\n\n",
            "data: [DONE]\n\n"
        )
        .to_string();

        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(SequenceSseResponder {
                idx: Arc::new(AtomicUsize::new(0)),
                streams: vec![turn1_sse, turn2_sse],
            })
            .mount(&server)
            .await;

        let (state, _dir, project_id) = setup_state_with_llm(&server.uri());
        let in_flight = Arc::new(AtomicUsize::new(0));
        let peak_in_flight = Arc::new(AtomicUsize::new(0));
        let invocations = Arc::new(AtomicUsize::new(0));
        let order_log = Arc::new(Mutex::new(Vec::<String>::new()));

        let mut reg = ToolRegistry::new();
        reg.register(Arc::new(ConcurrentReadTool {
            barrier: Arc::new(tokio::sync::Barrier::new(2)),
            in_flight: Arc::clone(&in_flight),
            peak_in_flight: Arc::clone(&peak_in_flight),
            invocations: Arc::clone(&invocations),
            order_log: Arc::clone(&order_log),
        }));
        reg.register(Arc::new(WriteBarrierTool {
            in_flight_reads: Arc::clone(&in_flight),
            order_log: Arc::clone(&order_log),
        }));

        let captured_events: Arc<Mutex<Vec<AgentLoopLiveEvent>>> = Arc::new(Mutex::new(Vec::new()));
        let cb_events = Arc::clone(&captured_events);
        let outcome = run_agent_loop_with_events(
            &state,
            AgentLoopRequest {
                agent_id: "literature-scout".to_string(),
                scope_kind: "research_project".to_string(),
                scope_id: project_id,
                out_lang: "en-US".to_string(),
                prompt_context: json!({ "taskGoal": "parallel test" }),
                budgets_override: Some(AgentBudgets {
                    max_turns: 4,
                    max_tool_calls: 10,
                    max_total_tokens: 20_000,
                }),
                ..Default::default()
            },
            &reg,
            &CancellationToken::new(),
            Some(Arc::new(move |ev| {
                cb_events.lock().unwrap().push(ev);
            })),
        )
        .await
        .unwrap();

        assert_eq!(outcome.final_text, "Streamed answer.");
        assert_eq!(outcome.tool_calls_used, 5);
        assert_eq!(
            peak_in_flight.load(Ordering::SeqCst),
            2,
            "Batch 1 read-only calls must overlap concurrently"
        );
        // c1 (alpha) + c2 (beta) run once; c3 (alpha) deduplicated in-batch; c4 clears memo; c5 (alpha) runs fresh -> 3 invocations total!
        assert_eq!(invocations.load(Ordering::SeqCst), 3);

        // Deterministic tool_trace ordering preserved: c1, c2, c3, c4, c5
        let trace_ids: Vec<&str> = outcome
            .tool_trace
            .iter()
            .map(|t| t.call_id.as_str())
            .collect();
        assert_eq!(trace_ids, vec!["c1", "c2", "c3", "c4", "c5"]);
        // c3 reused c1's output; c5 executed AFTER write barrier so got invocation #2!
        assert_eq!(outcome.tool_trace[0].output_preview, outcome.tool_trace[2].output_preview);
        assert_eq!(outcome.tool_trace[4].output_preview, "hit:alpha:2");

        // Write barrier strictly separated batch 1 from post-write read!
        let log = order_log.lock().unwrap().clone();
        assert_eq!(log.len(), 4);
        assert_eq!(log[2], "write:barrier");
        assert_eq!(log[3], "read:alpha:2");

        // Verify live event stream emitted TurnStarted, ReasoningDelta, TextDelta, ToolStarted, ToolFinished
        let events = captured_events.lock().unwrap().clone();
        assert!(events.contains(&AgentLoopLiveEvent::TurnStarted { turn: 1 }));
        assert!(events.contains(&AgentLoopLiveEvent::TurnStarted { turn: 2 }));
        assert!(events.contains(&AgentLoopLiveEvent::ReasoningDelta {
            turn: 1,
            delta: "Plan parallel reads".to_string(),
        }));
        assert!(events.contains(&AgentLoopLiveEvent::TextDelta {
            turn: 2,
            delta: "Streamed ".to_string(),
        }));
        assert!(events.contains(&AgentLoopLiveEvent::TextDelta {
            turn: 2,
            delta: "answer.".to_string(),
        }));
        let started_ids: Vec<String> = events
            .iter()
            .filter_map(|e| match e {
                AgentLoopLiveEvent::ToolStarted { call_id, .. } => Some(call_id.clone()),
                _ => None,
            })
            .collect();
        let finished_ids: Vec<String> = events
            .iter()
            .filter_map(|e| match e {
                AgentLoopLiveEvent::ToolFinished { call_id, .. } => Some(call_id.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(started_ids, vec!["c1", "c2", "c3", "c4", "c5"]);
        assert_eq!(finished_ids, vec!["c1", "c2", "c3", "c4", "c5"]);
    }

    #[tokio::test]
    async fn agent_loop_fails_over_on_primary_503_and_enforces_monthly_budget_hard_stop() {
        let primary_srv = MockServer::start().await;
        let backup_srv = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(ResponseTemplate::new(503).set_body_string("primary down"))
            .mount(&primary_srv)
            .await;

        let backup_sse = concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"Recovered via backup.\"},\"finish_reason\":\"stop\"}]}\n\n",
            "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":25,\"completion_tokens\":10}}\n\n",
            "data: [DONE]\n\n"
        );
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(backup_sse),
            )
            .mount(&backup_srv)
            .await;

        let (state, _dir, project_id) = setup_state_with_llm(&primary_srv.uri());

        // Add backup provider and register it as main role fallback
        let backup_prov = {
            let conn = state.db.lock().unwrap();
            let bp = crate::providers::upsert_provider(
                &conn,
                state.secrets.as_ref(),
                crate::providers::ProviderInput {
                    id: None,
                    name: "Backup".to_string(),
                    kind: crate::providers::ProviderKind::OpenaiCompatible,
                    base_url: backup_srv.uri(),
                    api_key: Some("sk-backup".to_string()),
                },
            )
            .unwrap();
            let mut s = crate::settings::get_settings(&conn).unwrap();
            s.role_fallbacks.insert(
                "main".to_string(),
                crate::settings::ModelRef {
                    provider_id: bp.id.clone(),
                    model: "gpt-4o".to_string(),
                },
            );
            crate::settings::set_settings(&conn, &s).unwrap();
            bp
        };

        let reg = ToolRegistry::new();
        let outcome = run_agent_loop(
            &state,
            AgentLoopRequest {
                agent_id: "literature-scout".to_string(),
                scope_kind: "research_project".to_string(),
                scope_id: project_id.clone(),
                role_override: Some(ModelRole::Main),
                out_lang: "en-US".to_string(),
                prompt_context: json!({ "topic": "failover verification" }),
                ..Default::default()
            },
            &reg,
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(outcome.final_text, "Recovered via backup.");

        // Confirm usage row was recorded against backup provider
        {
            let conn = state.db.lock().unwrap();
            let count: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM llm_usage WHERE provider_id = ?1",
                    [&backup_prov.id],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(count, 1);

            // Enable strict 0.0 CNY monthly budget hard stop -> next agent loop must return budget_exceeded
            let mut s = crate::settings::get_settings(&conn).unwrap();
            s.monthly_budget_cny = Some(0.0);
            s.budget_hard_stop = true;
            crate::settings::set_settings(&conn, &s).unwrap();
        }

        let err = run_agent_loop(
            &state,
            AgentLoopRequest {
                agent_id: "literature-scout".to_string(),
                scope_kind: "research_project".to_string(),
                scope_id: project_id,
                role_override: Some(ModelRole::Main),
                out_lang: "en-US".to_string(),
                prompt_context: json!({ "topic": "blocked by budget" }),
                ..Default::default()
            },
            &reg,
            &CancellationToken::new(),
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, "budget_exceeded");
    }
}
