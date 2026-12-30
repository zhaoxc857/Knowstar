//! Workspace learning actions. Only this coordinator owns proposal transitions.
//! The model and UI can request a draft. Only a matching immutable journal
//! entry, revalidated under BEGIN IMMEDIATE, can reach a domain writer.
use crate::{
    db::now_millis,
    error::{AppError, AppResult},
    settings::ModelRole,
    state::AppState,
};
use journal::Run;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use scope::{AgentSelection, AgentSelector};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use tauri::{Emitter, State};

mod guide;
mod journal;
mod policy;
pub mod preferences;
#[cfg(test)]
mod restore_tests;
mod scope;
#[cfg(test)]
mod tests;
mod worker;

fn err(code: &'static str) -> AppError {
    AppError::new(code, "")
}
fn uuid() -> String {
    uuid::Uuid::new_v4().to_string()
}
fn local_day() -> String {
    chrono::Local::now().date_naive().to_string()
}
fn hash(v: &impl Serialize) -> String {
    fn canonical(v: &mut Value) {
        match v {
            Value::Object(map) => {
                map.sort_keys();
                for val in map.values_mut() {
                    canonical(val)
                }
            }
            Value::Array(items) => items.iter_mut().for_each(canonical),
            _ => {}
        }
    }
    let mut data = json!(v);
    canonical(&mut data);
    format!("{:x}", Sha256::digest(data.to_string().as_bytes()))
}

pub(crate) fn model_key(
    db: &Connection,
    config: &crate::providers::ProviderConfig,
    model: &str,
) -> AppResult<String> {
    // Include registration changes (including replacing an API key) without
    // deriving anything from a credential or exposing it in a prompt.
    let revision: i64 = db.query_row(
        "SELECT updated_at FROM provider WHERE id=?",
        [&config.id],
        |row| row.get(0),
    )?;
    Ok(hash(&(
        config.id.as_str(),
        config.kind.as_str(),
        config.base_url.as_str(),
        revision,
        model,
    )))
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct WorkspaceStart {
    pub session_id: String,
    pub client_request_id: String,
    pub user_text: String,
    pub course_ids: Vec<String>,
    pub material_id: Option<String>,
    pub material_revision: Option<String>,
    pub plan_id: Option<String>,
    pub page: Option<i64>,
    pub selection: Option<AgentSelection>,
    pub intent: Option<serde_json::Value>,
    pub model_role: Option<ModelRole>,
    pub expected_target: Option<String>,
    pub max_tokens: Option<u64>,
    pub max_cost_cny: Option<f64>,
    pub direct_add: Option<bool>,
    pub note_dirty: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct WorkspaceAction {
    pub task_id: String,
    pub action: String,
    pub revision: Option<i64>,
    pub digest: Option<String>,
    pub intent: Option<serde_json::Value>,
    pub user_text: Option<String>,
    pub note_dirty: Option<bool>,
}

fn start(
    tx: &Transaction,
    state: Option<&AppState>,
    input: &WorkspaceStart,
    generation: u64,
    now: i64,
) -> AppResult<(Run, bool)> {
    if !scope::valid_id(&input.client_request_id)
        || input.user_text.trim().is_empty()
        || input.user_text.len() > 16_000
        || input
            .intent
            .as_ref()
            .is_some_and(|i| i.to_string().len() > 160_000)
    {
        return Err(err("proposal_invalid"));
    }
    if input
        .max_tokens
        .is_some_and(|t| !(1024..=32768).contains(&t))
        || input
            .max_cost_cny
            .is_some_and(|n| !(0.0..=100.0).contains(&n))
    {
        return Err(err("budget_exceeded"));
    }
    let selector = AgentSelector {
        course_ids: input.course_ids.clone(),
        material_id: input.material_id.clone(),
        material_revision: input.material_revision.clone(),
        page: input.page,
        plan_id: input.plan_id.clone(),
        selection: input.selection.clone(),
    };
    let scope = scope::resolve(tx, &selector, Some(&input.session_id), generation)?;
    let request_hash = hash(input);
    if let Some((id, prior)) = tx
        .query_row(
            "SELECT task_id,input_digest FROM wa_run WHERE client_request_id=?",
            [&input.client_request_id],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()?
    {
        if prior != request_hash {
            return Err(err("proposal_invalid"));
        }
        return Ok((journal::load(tx, &id)?, false));
    }
    let mut run = Run::create(tx, input, scope, &request_hash, now)?;
    let generate = input.intent.is_none() && input.model_role.is_some();
    if input.note_dirty == Some(true)
        && (generate
            || input
                .intent
                .as_ref()
                .is_some_and(|v| matches!(v["kind"].as_str(), Some("addNote" | "note"))))
    {
        return Err(err("domain_conflict"));
    }
    if generate {
        let expected = input
            .expected_target
            .as_deref()
            .ok_or_else(|| err("approval_required"))?;
        run.payload["target"] = json!(expected);
        worker::lock_target(
            tx,
            state.ok_or_else(|| err("provider_unavailable"))?,
            &mut run,
        )?;
        run.checkpoint(tx, "queued", now)?;
    } else {
        let intent = match &input.intent {
            Some(intent) => intent.clone(),
            None => policy::local_plan(&input.user_text)?,
        };
        policy::propose(tx, &mut run, intent, input.direct_add == Some(true), now)?;
    }
    Ok((run, generate))
}

fn emit(app: &tauri::AppHandle, state: &AppState, id: &str) {
    if let Ok(db) = state.db_read()
        && let Ok(view) = crate::tasks::repo::get_task_view(&db, id)
    {
        let _ = app.emit("task://updated", view);
    }
}

#[tauri::command]
pub fn workspace_agent_estimate(
    state: State<'_, Arc<AppState>>,
    model_role: ModelRole,
    max_tokens: u64,
) -> AppResult<serde_json::Value> {
    let _lease = state.begin_workspace_lease()?;
    let db = state.db_read()?;
    worker::estimate(&db, &state, model_role, max_tokens).map_err(AppError::for_review)
}

#[tauri::command]
pub fn workspace_agent_context(
    state: State<'_, Arc<AppState>>,
    input: AgentSelector,
) -> AppResult<serde_json::Value> {
    let lease = state.begin_workspace_lease()?;
    let db = state.db_read()?;
    let tx = db.unchecked_transaction()?;
    let snapshot = scope::resolve(&tx, &input, None, lease.generation())?;
    scope::context(&tx, &snapshot).map_err(AppError::for_review)
}

#[tauri::command]
pub fn workspace_agent_get(
    state: State<'_, Arc<AppState>>,
    task_id: String,
) -> AppResult<serde_json::Value> {
    let _lease = state.begin_workspace_lease()?;
    let db = state.db_read()?;
    let tx = db.unchecked_transaction()?;
    journal::load(&tx, &task_id)?
        .view(&tx)
        .map_err(AppError::for_review)
}

#[tauri::command]
pub fn workspace_agent_sessions(state: State<'_, Arc<AppState>>) -> AppResult<Vec<String>> {
    let _lease = state.begin_workspace_lease()?;
    let db = state.db_read()?;
    let mut stmt = db.prepare(
        "SELECT session_id FROM wa_run JOIN tutor_session s ON s.id=session_id
         UNION SELECT session_id FROM wa_guide JOIN tutor_session s ON s.id=session_id",
    )?;
    Ok(stmt
        .query_map([], |r| r.get(0))?
        .collect::<Result<_, _>>()?)
}

#[tauri::command]
pub fn workspace_agent_list(
    state: State<'_, Arc<AppState>>,
    session_id: String,
) -> AppResult<Vec<serde_json::Value>> {
    let _lease = state.begin_workspace_lease()?;
    let db = state.db_read()?;
    let tx = db.unchecked_transaction()?;
    let ids=tx.prepare("SELECT task_id FROM wa_run WHERE session_id=? ORDER BY created_at DESC,task_id DESC LIMIT 100")?
        .query_map([session_id],|r|r.get::<_,String>(0))?.collect::<Result<Vec<_>,_>>()?;
    ids.iter()
        .rev()
        .map(|id| journal::load(&tx, id)?.view(&tx))
        .collect::<AppResult<_>>()
        .map_err(AppError::for_review)
}

pub(crate) fn revoke_on_restore(tx: &Transaction) -> AppResult<()> {
    // Restored receipts still describe the original immutable scope. Inverse
    // operations require a fresh preview and a new digest in this workspace.
    tx.execute(
        "INSERT OR REPLACE INTO kv(key,value,updated_at) VALUES('workspace_agent.epoch',?,?)",
        params![uuid(), now_millis()],
    )?;
    tx.execute(
        "DELETE FROM kv WHERE key='workspace_agent.preferences.v1'",
        [],
    )?;
    let ids=tx.prepare("SELECT task_id FROM wa_run WHERE phase IN ('running','queued','paused','failed','awaiting_approval','stale','undo_preview')")?
        .query_map([],|r|r.get::<_,String>(0))?.collect::<Result<Vec<_>,_>>()?;
    for id in ids {
        let mut run = journal::load(tx, &id)?;
        run.attempt = uuid();
        run.digest.clear();
        run.expires = None;
        if run.phase == "undo_preview" {
            run.checkpoint(tx, "applied", now_millis())?;
        } else {
            run.payload["errorCode"] = json!("workspace_changed");
            run.checkpoint(tx, "cancelled", now_millis())?;
        }
    }
    Ok(())
}

fn transition(
    state: &AppState,
    generation: u64,
    input: &WorkspaceAction,
) -> AppResult<(Run, bool)> {
    let mut db = state.db_write_in_generation(generation)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut run = journal::load(&tx, &input.task_id)?;
    let now = now_millis();
    let res = policy::action(&tx, &mut run, input, generation, now);
    if let Err(e) = res {
        // Roll back before marking a valid but obsolete approval as stale.
        tx.rollback()?;
        if input.action == "apply"
            && matches!(
                e.code,
                "proposal_stale"
                    | "approval_expired"
                    | "quick_note_conflict"
                    | "conflict"
                    | "agent_scope_denied"
            )
        {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let mut prior = journal::load(&tx, &input.task_id)?;
            if prior.phase == "awaiting_approval"
                && input.revision == Some(prior.revision)
                && input.digest.as_deref() == Some(prior.digest.as_str())
            {
                prior.payload["errorCode"] = json!(e.code);
                prior.checkpoint(&tx, "stale", now)?;
                tx.commit()?;
            }
        }
        return Err(e);
    }
    let generate = matches!(input.action.as_str(), "resume" | "retry");
    if generate {
        worker::lock_target(&tx, state, &mut run)?;
        run.checkpoint(&tx, "queued", now)?;
    }
    tx.commit()?;
    if matches!(input.action.as_str(), "cancel" | "pause") {
        worker::signal(state, &run.attempt);
    }
    Ok((run, generate))
}

#[tauri::command]
pub async fn workspace_agent_start(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    input: WorkspaceStart,
) -> AppResult<serde_json::Value> {
    let state = state.inner().clone();
    let lease = state.begin_workspace_lease()?;
    tauri::async_runtime::spawn_blocking(move || {
        let (run, generate, view) = {
            let mut db = state.db_write_in_generation(lease.generation())?;
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let (run, generate) =
                start(&tx, Some(&state), &input, lease.generation(), now_millis())?;
            let view = run.view(&tx)?;
            tx.commit()?;
            (run, generate, view)
        };
        emit(&app, &state, &run.id);
        if generate {
            worker::spawn(app, state, lease, run);
        }
        Ok(view)
    })
    .await
    .map_err(|_| err("persist_failed"))?
    .map_err(AppError::for_review)
}

#[tauri::command]
pub async fn workspace_agent_action(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    input: WorkspaceAction,
) -> AppResult<serde_json::Value> {
    let state = state.inner().clone();
    let lease = state.begin_workspace_lease()?;
    tauri::async_runtime::spawn_blocking(move || {
        let (run, generate) = transition(&state, lease.generation(), &input)?;
        let view = run.view(&*state.db_read()?)?;
        emit(&app, &state, &run.id);
        if generate {
            worker::spawn(app, state, lease, run);
        }
        Ok(view)
    })
    .await
    .map_err(|_| err("persist_failed"))?
    .map_err(AppError::for_review)
}

#[tauri::command]
pub fn workspace_agent_guides(
    state: State<'_, Arc<AppState>>,
    session_id: String,
) -> AppResult<Vec<crate::tasks::TaskView>> {
    let _lease = state.begin_workspace_lease()?;
    guide::list(&*state.db_read()?, &session_id).map_err(AppError::for_review)
}

#[tauri::command]
pub fn workspace_agent_bind_guide(
    state: State<'_, Arc<AppState>>,
    session_id: String,
    task_id: String,
) -> AppResult<()> {
    let lease = state.begin_workspace_lease()?;
    let mut db = state.db_write_in_generation(lease.generation())?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    guide::bind(&tx, &session_id, &task_id).map_err(AppError::for_review)?;
    tx.commit()?;
    Ok(())
}

#[tauri::command]
pub fn workspace_agent_pause_guide(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    session_id: String,
    task_id: String,
) -> AppResult<crate::tasks::TaskView> {
    let view = guide::pause(&state, &session_id, &task_id).map_err(AppError::for_review)?;
    let _ = app.emit("task://updated", &view);
    Ok(view)
}
