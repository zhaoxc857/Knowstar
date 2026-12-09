use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::agents::{AgentBudgets, AgentRegistry, is_prose_write_tool};
use crate::db::now_millis;
use crate::error::{AppError, AppResult};
use crate::llm::{
    ChatRole, ToolChatMessage, ToolChoice, ToolCompletionRequest, Usage,
};
use crate::providers;
use crate::settings::ModelRole;
use crate::skills::executor::{ScopeContext, parse_model_role, resolve_role_target};
use crate::skills::loader::SkillStepDef;
use crate::skills::template::{render_inline_template, split_system_user_messages};
use crate::state::AppState;
use crate::tools::{ToolContext, ToolRegistry};

const MAX_TOOL_RESULT_CHARS_FOR_LLM: usize = 12_000;
const MAX_TRACE_ENTRIES: usize = 64;
const MAX_TRACE_ARGS_PREVIEW: usize = 180;
const MAX_TRACE_OUTPUT_PREVIEW: usize = 260;

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

#[derive(Debug, Clone)]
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
    if cancel.is_cancelled() {
        return Err(AppError::cancelled("Task cancelled"));
    }

    let registry = AgentRegistry::builtin();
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
            .find(|tool| is_prose_write_tool(tool))
    {
        return Err(AppError::new(
            "tool_access_denied",
            format!(
                "Isolated auditor '{}' cannot hold prose-write tool '{forbidden}'",
                manifest.id
            ),
        ));
    }

    let budgets = effective_budgets(manifest.budgets, req.budgets_override);
    let requested_role = req.role_override.unwrap_or(manifest.default_role);

    let target = {
        let conn = state
            .db
            .lock()
            .map_err(|_| AppError::db("DB lock poisoned"))?;
        resolve_role_target(&conn, state.secrets.as_ref(), requested_role)?
    };
    let provider = state
        .llm
        .provider_for(&target.config, target.model_caps.clone());

    let rendered = manifest.render_prompt(&req.out_lang, &req.prompt_context)?;
    let initial_plain = split_system_user_messages(&rendered);
    let mut messages: Vec<ToolChatMessage> = initial_plain
        .into_iter()
        .map(|m| match m.role {
            ChatRole::System => ToolChatMessage::system(m.content),
            ChatRole::User => ToolChatMessage::user(m.content),
            ChatRole::Assistant => ToolChatMessage::assistant(m.content),
            ChatRole::Tool => ToolChatMessage::user(m.content),
        })
        .collect();
    if messages.is_empty() {
        messages.push(ToolChatMessage::user(rendered));
    }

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

    for turn in 1..=budgets.max_turns {
        if cancel.is_cancelled() {
            return Err(AppError::cancelled("Task cancelled"));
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

        let resp = state
            .llm
            .complete_with_tools(
                provider.as_ref(),
                ToolCompletionRequest {
                    model: target.model.clone(),
                    messages: messages.clone(),
                    tools: turn_tools,
                    tool_choice: turn_choice,
                    temperature: req.temperature.or(Some(0.2)),
                    max_tokens: req.max_tokens_per_turn,
                },
                cancel.clone(),
            )
            .await?;

        turns_used = turn;
        let turn_usage = Usage {
            prompt_tokens: resp.usage.prompt_tokens,
            completion_tokens: resp.usage.completion_tokens,
        };
        prompt_tokens = prompt_tokens.saturating_add(turn_usage.prompt_tokens);
        completion_tokens = completion_tokens.saturating_add(turn_usage.completion_tokens);

        let turn_cost = providers::estimate_usage_cost_cny(
            Some(target.config.kind.as_str()),
            &target.model,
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
                &target.config.id,
                &target.model,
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

        messages.push(ToolChatMessage::assistant_tool_calls(
            assistant_text,
            resp.tool_calls.clone(),
        ));

        let mut hit_tool_budget = false;
        for call in &resp.tool_calls {
            if cancel.is_cancelled() {
                return Err(AppError::cancelled("Task cancelled"));
            }

            if tool_calls_used >= budgets.max_tool_calls {
                hit_tool_budget = true;
                let msg = format!(
                    "Tool call budget exceeded ({}/{}). Do not call more tools; emit your final summary.",
                    tool_calls_used, budgets.max_tool_calls
                );
                messages.push(ToolChatMessage::tool_result(
                    &call.id, &call.name, &msg, true,
                ));
                if tool_trace.len() < MAX_TRACE_ENTRIES {
                    tool_trace.push(AgentToolTraceEntry {
                        turn,
                        call_id: call.id.clone(),
                        tool_name: call.name.clone(),
                        arguments_preview: truncate_chars(
                            &call.arguments_json,
                            MAX_TRACE_ARGS_PREVIEW,
                        ),
                        is_error: true,
                        denied: false,
                        output_preview: truncate_chars(&msg, MAX_TRACE_OUTPUT_PREVIEW),
                    });
                }
                continue;
            }

            tool_calls_used += 1;
            match tool_registry
                .dispatch_allowed(&manifest.allowed_tools, call, &tool_ctx)
                .await
            {
                Ok(output) => {
                    let bounded = truncate_chars(&output.content, MAX_TOOL_RESULT_CHARS_FOR_LLM);
                    messages.push(ToolChatMessage::tool_result(
                        &call.id,
                        &call.name,
                        &bounded,
                        output.is_error,
                    ));
                    if tool_trace.len() < MAX_TRACE_ENTRIES {
                        tool_trace.push(AgentToolTraceEntry {
                            turn,
                            call_id: call.id.clone(),
                            tool_name: call.name.clone(),
                            arguments_preview: truncate_chars(
                                &call.arguments_json,
                                MAX_TRACE_ARGS_PREVIEW,
                            ),
                            is_error: output.is_error,
                            denied: false,
                            output_preview: truncate_chars(
                                &output.content,
                                MAX_TRACE_OUTPUT_PREVIEW,
                            ),
                        });
                    }
                }
                Err(err) => {
                    if err.code == "cancelled" {
                        return Err(err);
                    }
                    let denied = err.code == "tool_access_denied";
                    if denied {
                        denied_tool_calls += 1;
                    }
                    let err_msg = format!("Tool error [{}]: {}", err.code, err.message);
                    messages.push(ToolChatMessage::tool_result(
                        &call.id, &call.name, &err_msg, true,
                    ));
                    if tool_trace.len() < MAX_TRACE_ENTRIES {
                        tool_trace.push(AgentToolTraceEntry {
                            turn,
                            call_id: call.id.clone(),
                            tool_name: call.name.clone(),
                            arguments_preview: truncate_chars(
                                &call.arguments_json,
                                MAX_TRACE_ARGS_PREVIEW,
                            ),
                            is_error: true,
                            denied,
                            output_preview: truncate_chars(&err_msg, MAX_TRACE_OUTPUT_PREVIEW),
                        });
                    }
                }
            }
        }

        if prompt_tokens.saturating_add(completion_tokens) >= budgets.max_total_tokens {
            stop_reason = "max_total_tokens".to_string();
            break;
        }
        if hit_tool_budget {
            stop_reason = "max_tool_calls".to_string();
            break;
        }
        if turn == budgets.max_turns {
            stop_reason = "max_turns".to_string();
        }
    }

    if final_text.trim().is_empty() && !last_assistant_text.trim().is_empty() {
        final_text = last_assistant_text;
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
    };

    let tool_registry = ToolRegistry::with_research_tools();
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
            },
            &reg,
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(cap_tokens.stop_reason, "max_total_tokens");
        assert_eq!(cap_tokens.turns_used, 1);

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
            },
            &reg,
            &cancel,
        )
        .await
        .unwrap_err();
        assert_eq!(cancelled.code, "cancelled");
    }
}
