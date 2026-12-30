use super::*;
use crate::agents::AgentBudgets;
use crate::skills::executor::resolve_role_target;
use crate::tasks::agent_loop::{AgentLoopOutcome, AgentLoopRequest, run_agent_loop};
use crate::tools::{AgentTool, ToolAccess, ToolContext, ToolOutput, ToolRegistry};
use std::sync::Mutex;
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

#[path = "history.rs"]
mod history;

static SLOTS: Semaphore = Semaphore::const_new(2);

/// Only this per-attempt, in-memory proposal sink is registered for the model.
/// Neither approval nor any business writer is an AgentTool.
#[derive(Default)]
struct ProposalTool(Mutex<Option<Value>>);
#[async_trait::async_trait]
impl AgentTool for ProposalTool {
    fn name(&self) -> &'static str {
        "workspace_propose"
    }
    fn description(&self) -> &'static str {
        "Draft one study plan, note patch, practice item or flashcard for review. Never execute."
    }
    fn access(&self) -> ToolAccess {
        ToolAccess::ProposeWrite
    }
    fn parameters_schema(&self) -> Value {
        json!({"type":"object","additionalProperties":false,"required":["kind"],"properties":{
            "kind":{"type":"string","enum":["plan","note","addNote","practice","flashcard","read"]},
            "title":{"type":"string"},"startDay":{"type":"string","format":"date","description":"First local day of a plan, YYYY-MM-DD. Resolve relative dates using reference.localDay."},
            "minutes":{"type":"array","items":{"type":"integer","minimum":1,"maximum":1440},"minItems":1,"maxItems":90,
                "description":"One integer per consecutive day, starting on startDay."},
            "focusKpIds":{"type":"array","items":{"type":"string"},
                "description":"Only explicit weakKps IDs requested by the learner. Omit for a whole course."},
            "expectedRevision":{"type":"integer"},"blocks":{"type":"array","items":{"type":"object","additionalProperties":false,
                "required":["id","before","after"],"properties":{"id":{"type":"string"},"before":{"type":"string"},"after":{"type":"string"}}}},
            "front":{"type":"string"},"back":{"type":"string"},"text":{"type":"string"},"mistakeId":{"type":"string"}
        }})
    }
    async fn execute(&self, ctx: &ToolContext, args: Value) -> AppResult<ToolOutput> {
        if ctx.agent_id != "workspace-agent"
            || ctx.task_id.is_none()
            || ctx.session_id.is_none()
            || args.to_string().len() > 160_000
        {
            return Err(err("tool_access_denied"));
        }
        let mut captured = self.0.lock().map_err(|_| err("persist_failed"))?;
        if captured.is_some() {
            return Err(err("tool_access_denied"));
        }
        *captured = Some(args);
        Ok(ToolOutput::text("Draft received for validation"))
    }
}

/// This is a local, read-only check. It does not create a task, reserve
/// tokens, contact the provider, or expose its credentials/endpoint.
pub(super) fn estimate(
    db: &Connection,
    state: &AppState,
    role: ModelRole,
    max: u64,
) -> AppResult<Value> {
    if !(1024..=32768).contains(&max) {
        return Err(err("budget_exceeded"));
    }
    let target = resolve_role_target(db, state.secrets.as_ref(), role)?;
    if role != target.role {
        return Err(err("provider_unavailable"));
    }
    let kind = target.config.kind.as_str();
    let model = &target.model;
    let output = (max / 3).min(2048);
    // For a fixed total budget the maximum linear price is at one endpoint.
    // Consider both peak and off-peak rates for a job that might wait in queue.
    let now = now_millis();
    let worst = (0..=90)
        .map(|hour| now + hour * 3_600_000)
        .map(|ts| {
            let price =
                |n| crate::providers::estimate_usage_cost_cny(Some(kind), model, max - n, n, ts);
            price(0).max(price(output))
        })
        .fold(0.0_f64, f64::max);
    let local = crate::providers::budget_exempt(&target.config);
    // Explicit loopback fixture convention. A model name alone can never
    // bypass pricing, reservations or role checks.
    let fixture = local
        && model.starts_with("ks-")
        && model.ends_with("-mock")
        && reqwest::Url::parse(&target.config.base_url)
            .ok()
            .is_some_and(|url| matches!(url.host_str(), Some("127.0.0.1" | "[::1]")));
    let mode = if fixture {
        "mock"
    } else if local {
        "local"
    } else if kind == "chatgpt" {
        "subscription"
    } else {
        "provider"
    };
    Ok(json!({
        "target":model_key(db, &target.config, model)?, "model":model, "mode":mode,
        "estimatedCostCny":(worst > 0.).then_some(worst), "maxTokens":max
    }))
}

pub(super) fn lock_target(tx: &Transaction, state: &AppState, run: &mut Run) -> AppResult<()> {
    let role: ModelRole = serde_json::from_value(run.payload["modelRole"].clone())
        .map_err(|_| err("provider_unavailable"))?;
    let max = run.payload["maxTokens"]
        .as_u64()
        .ok_or_else(|| err("budget_exceeded"))?;
    let quote = estimate(tx, state, role, max)?;
    if run.payload["target"] != quote["target"] {
        return Err(err("provider_unavailable"));
    }
    if let Some(cap) = run.payload["maxCostCny"].as_f64()
        && !matches!(quote["mode"].as_str(), Some("local" | "mock"))
        && quote["estimatedCostCny"]
            .as_f64()
            .is_none_or(|price| price > cap)
    {
        return Err(err("budget_exceeded"));
    }
    let day = local_day();
    let used = tx.query_row(
        "SELECT coalesce(sum(reserved_tokens),0) FROM wa_run WHERE local_day=?",
        [&day],
        |r| r.get::<_, i64>(0),
    )?;
    if (used as u64).saturating_add(max) > preferences::get(tx)?.daily_tokens {
        return Err(err("budget_exceeded"));
    }
    // Uncertain usage after timeout/crash retains its reservation until midnight.
    tx.execute("UPDATE wa_run SET reserved_tokens=CASE WHEN local_day=?1 THEN reserved_tokens+?2 ELSE ?2 END, local_day=?1 WHERE task_id=?3",
        params![day,max as i64,run.id])?;
    for field in ["model", "mode", "estimatedCostCny"] {
        run.payload[field] = quote[field].clone();
    }
    run.payload["attemptNumber"] = json!(run.payload["attemptNumber"].as_u64().unwrap_or(0) + 1);
    // Never show numbers from the preceding attempt against this request.
    for key in [
        "costCny",
        "estimatedInputTokens",
        "tokens",
        "promptTokens",
        "completionTokens",
    ] {
        run.payload[key] = Value::Null;
    }
    run.payload["usageSource"] = json!("unknown");
    Ok(())
}

// A generic rewrite can refer to the open note. Naming a plan instead must
// keep note text private and leave the plan continuation path available.
fn prepare_note_context(info: &mut Value, instruction: &str) -> bool {
    let instruction = instruction.to_ascii_lowercase();
    let has_word = |words: &[&str]| {
        instruction
            .split(|c: char| !c.is_ascii_alphabetic())
            .any(|word| words.contains(&word))
    };
    let explicit_note =
        instruction.contains("笔记") || has_word(&["note", "notes", "notebook", "notebooks"]);
    let plan = ["计划", "规划", "日程", "时间表", "复习安排", "学习安排"]
        .iter()
        .any(|s| instruction.contains(s))
        || has_word(&[
            "plan",
            "plans",
            "planning",
            "schedule",
            "schedules",
            "timetable",
            "timetables",
        ]);
    let rewrite = ["改写", "润色", "rewrite"]
        .iter()
        .any(|s| instruction.contains(s));
    let note_request = explicit_note || (rewrite && !plan);
    if !note_request {
        info["note"] = Value::Null;
    } else if !info["note"].is_null() {
        let blocks = info["note"]["blocks"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        info["note"]["blocks"] = Value::Array(
            blocks
                .into_iter()
                .filter(|b| b["before"].as_str().is_some_and(|s| s.len() < 4000))
                .take(12)
                .collect(),
        );
    }
    note_request
}

fn request(db: &Connection, run: &mut Run, now: i64) -> AppResult<AgentLoopRequest> {
    let mut info = scope::context(db, &run.scope)?;
    info["localDay"] = json!(local_day());
    info["page"] = run.scope["page"].clone();
    info["selection"] = run.payload["selectionText"].clone();
    let instruction = run.payload["userText"].as_str().unwrap_or_default();
    let note_request = prepare_note_context(&mut info, instruction);
    history::prepare(db, run, &mut info, note_request, now)?;
    // JSON escapes keep reference data from closing the prompt's <reference>
    // element or inserting a role marker, without changing decoded values.
    let reference = info
        .to_string()
        .replace('<', r"\u003c")
        .replace('>', r"\u003e");
    let max = run.payload["maxTokens"].as_u64().unwrap_or_default();
    let language = crate::settings::get_settings(db)?.ui_lang;
    Ok(AgentLoopRequest {
        agent_id: "workspace-agent".into(),
        scope_kind: "course".into(),
        scope_id: run.scope["courseIds"][0]
            .as_str()
            .unwrap_or_default()
            .into(),
        task_id: Some(run.id.clone()),
        step_id: Some(db.query_row(
            "SELECT id FROM task_step WHERE task_id=? AND ord=1",
            [&run.id],
            |r| r.get(0),
        )?),
        session_id: run.scope["sessionId"].as_str().map(String::from),
        role_override: Some(
            serde_json::from_value(run.payload["modelRole"].clone())
                .map_err(|_| err("provider_unavailable"))?,
        ),
        out_lang: language,
        prompt_context: json!({"preHydratedContext":reference,"learnerInput":run.payload["userText"],"target":run.payload["target"]}),
        budgets_override: Some(AgentBudgets {
            max_turns: 1,
            max_tool_calls: 1,
            max_total_tokens: max,
        }),
        temperature: Some(0.1),
        max_tokens_per_turn: Some((max / 3).min(2048) as u32),
    })
}

pub(super) async fn generate(
    state: &Arc<AppState>,
    req: AgentLoopRequest,
    cancel: &CancellationToken,
) -> AppResult<(AgentLoopOutcome, Option<Value>)> {
    let tool = Arc::new(ProposalTool::default());
    let mut tools = ToolRegistry::new();
    tools.register(tool.clone());
    let outcome = tokio::select! {
        biased;
        _=cancel.cancelled()=>return Err(err("cancelled")),
        reply=tokio::time::timeout(std::time::Duration::from_secs(90),run_agent_loop(state,req,&tools,cancel))=>
            reply.map_err(|_|{cancel.cancel();err("workspace_timeout")})??,
    };
    let proposal = tool.0.lock().map_err(|_| err("persist_failed"))?.take();
    Ok((outcome, proposal))
}

pub(super) fn claim(
    state: &Arc<AppState>,
    id: &str,
    attempt: &str,
    generation: u64,
) -> AppResult<AgentLoopRequest> {
    let mut db = state.db_write_in_generation(generation)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut run = journal::load(&tx, id)?;
    if run.attempt != attempt || run.phase != "queued" {
        return Err(err("cancelled"));
    }
    scope::recheck(&tx, &run.scope, generation, true)?;
    let now = now_millis();
    let req = request(&tx, &mut run, now)?;
    run.checkpoint(&tx, "running", now)?;
    tx.commit()?;
    Ok(req)
}

pub(super) fn finish(
    state: &Arc<AppState>,
    id: &str,
    attempt: &str,
    generation: u64,
    result: AppResult<(AgentLoopOutcome, Option<Value>)>,
) -> AppResult<()> {
    let mut db = state.db_write_in_generation(generation)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut run = journal::load(&tx, id)?;
    if run.attempt != attempt || !matches!(run.phase.as_str(), "running" | "queued") {
        return Ok(());
    }
    let now = now_millis();
    let validated = result.and_then(|(out, intent)| {
        let max = run.payload["maxTokens"].as_u64().unwrap_or_default();
        if out.total_tokens > 0 {
            run.payload["tokens"] = json!(out.total_tokens);
            run.payload["estimatedInputTokens"] = json!(out.estimated_input_tokens);
            run.payload["usageSource"] = json!(if out.usage_estimated {
                "estimated"
            } else {
                "reported"
            });
            run.payload["promptTokens"] = json!(out.prompt_tokens);
            run.payload["completionTokens"] = json!(out.completion_tokens);
            if out.cost_cny > 0. && run.payload["estimatedCostCny"].is_number() {
                run.payload["costCny"] = json!(out.cost_cny);
            }
        }
        // Reconcile billed usage even when the response exceeds its limit.
        // Missing counters cannot release reserved tokens. Bound malformed
        // counters above every supported daily limit before writing SQLite.
        if out.total_tokens > 0 {
            let charged = if out.usage_estimated {
                out.total_tokens.max(max)
            } else {
                out.total_tokens
            };
            tx.execute(
                "UPDATE wa_run SET reserved_tokens=max(0,reserved_tokens-?+?) WHERE task_id=?",
                params![max as i64, charged.min(u32::MAX as u64) as i64, id],
            )?;
        }
        if out.total_tokens > max
            || out.stop_reason == "max_total_tokens"
            || run.payload["maxCostCny"]
                .as_f64()
                .is_some_and(|c| out.cost_cny > c)
        {
            return Err(err("budget_exceeded"));
        }
        scope::recheck(&tx, &run.scope, generation, true)?;
        if out.denied_tool_calls != 0 || out.tool_trace.iter().any(|t| t.is_error || t.denied) {
            return Err(err("tool_access_denied"));
        }
        history::remember(&mut run, intent.as_ref(), &out.final_text, now);
        if let Some(intent) = intent {
            let plan = intent["kind"] == "plan";
            policy::propose(&tx, &mut run, intent, false, now).map_err(|e| {
                if plan && e.code == "invalid_input" {
                    err("workspace_plan_invalid")
                } else {
                    e
                }
            })
        } else if history::is_clarification(&out.final_text) {
            run.payload["message"] = json!(out.final_text.chars().take(500).collect::<String>());
            run.checkpoint(&tx, "completed", now)
        } else {
            Err(err("proposal_invalid"))
        }
    });
    if let Err(e) = validated {
        // A failed proposal must not leave unvalidated date or budget fields
        // in the stored conversation. Keep the usage and the error.
        if let Some(payload) = run.payload.as_object_mut() {
            payload.remove("modelTurn");
        }
        run.payload["errorCode"] = json!(e.code);
        run.checkpoint(&tx, "failed", now)?;
    }
    tx.commit()?;
    Ok(())
}

pub(super) fn signal(state: &AppState, attempt: &str) {
    if let Ok(tasks) = state.tasks.lock()
        && let Some(token) = tasks.get(attempt)
    {
        token.cancel();
    }
}

pub(super) fn spawn(
    app: tauri::AppHandle,
    state: Arc<AppState>,
    lease: crate::state::WorkspaceLease,
    run: Run,
) {
    let cancel = lease.cancel_token().child_token();
    let id = run.id;
    let attempt = run.attempt;
    state
        .tasks
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(attempt.clone(), cancel.clone());
    tauri::async_runtime::spawn(async move {
        let generation = lease.generation();
        lease
            .scope(async {
                let result = async {
                    let _slot = tokio::select! {
                        _=cancel.cancelled()=>return Err(err("cancelled")),
                        permit=SLOTS.acquire()=>permit.map_err(|_|err("cancelled"))?
                    };
                    let req = claim(&state, &id, &attempt, generation)?;
                    emit(&app, &state, &id);
                    generate(&state, req, &cancel).await
                }
                .await;
                if let Err(e) = finish(&state, &id, &attempt, generation, result) {
                    log::warn!("Workspace checkpoint: {}", e.code);
                }
                emit(&app, &state, &id);
            })
            .await;
        if let Ok(mut tasks) = state.tasks.lock() {
            tasks.remove(&attempt);
        }
    });
}

#[test]
fn plan_rewrites_keep_notes_out_of_model_context_and_allow_history() {
    for instruction in [
        "改写刚才的复习计划",
        "润色上面的学习计划",
        "请改写今天的复习安排",
        "REWRITE the last study PLAN.",
        "Rewrite yesterday's revision schedule",
        "Polish the previous study plan",
    ] {
        let mut info = json!({"note":{"blocks":[{"before":"private"}]}});
        assert!(
            !prepare_note_context(&mut info, instruction),
            "{instruction}"
        );
        assert!(info["note"].is_null(), "{instruction}");
    }
}

#[test]
fn explicit_notes_and_generic_rewrites_still_use_the_open_note() {
    for instruction in [
        "请润色笔记中关于学习计划的段落",
        "请改写第一段",
        "润色一下",
        "Rewrite my notes on planning.",
        "Polish this NOTE.",
        "Rewrite the explanation in the second paragraph.",
    ] {
        let mut info = json!({"note":{"blocks":[{"before":"original"}]}});
        assert!(
            prepare_note_context(&mut info, instruction),
            "{instruction}"
        );
        assert_eq!(info["note"]["blocks"][0]["before"], "original");
    }
}

#[tokio::test]
async fn two_independent_generation_slots_queue_a_third_until_release() {
    let first = SLOTS.try_acquire().unwrap();
    let second = SLOTS.try_acquire().unwrap();
    let third = SLOTS.acquire();
    tokio::pin!(third);
    tokio::select! {
        biased;
        _ = &mut third => panic!("third generation bypassed queue"),
        _ = tokio::task::yield_now() => {}
    }
    drop(first);
    let admitted = tokio::time::timeout(std::time::Duration::from_secs(1), third)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(SLOTS.available_permits(), 0);
    drop((second, admitted));
}
