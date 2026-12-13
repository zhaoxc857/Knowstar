use std::sync::Arc;

use tauri::{Emitter, State};

use crate::error::{AppError, AppResult};
use crate::state::AppState;
use crate::tasks::types::{AGENT_STREAM_EVENT_NAME, AgentStreamEmitter, AgentStreamPayload};
use crate::tutor::agent_session::{
    self, AgentManifestSummary, AgentSessionSendInput, AgentSessionSnapshot, AgentSessionStartInput,
};
use crate::tutor::memory::{
    self, AgentMemoryListFilter, AgentMemoryRecord, AgentMemoryUpsertInput,
};

fn make_learning_agent_stream_emitter(app: tauri::AppHandle) -> AgentStreamEmitter {
    Arc::new(move |payload: AgentStreamPayload| {
        let _ = app.emit(AGENT_STREAM_EVENT_NAME, &payload);
    })
}

#[tauri::command]
pub fn agent_list_manifests() -> AppResult<Vec<AgentManifestSummary>> {
    Ok(agent_session::list_builtin_agent_manifests())
}

#[tauri::command]
pub async fn agent_session_start(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    input: AgentSessionStartInput,
) -> AppResult<AgentSessionSnapshot> {
    let stream_emit = make_learning_agent_stream_emitter(app);
    agent_session::agent_session_start_with_events(
        Arc::clone(state.inner()),
        input,
        Some(stream_emit),
    )
    .await
}

#[tauri::command]
pub fn agent_session_get(
    state: State<'_, Arc<AppState>>,
    session_id: String,
) -> AppResult<AgentSessionSnapshot> {
    agent_session::agent_session_get(state.inner().as_ref(), &session_id)
}

#[tauri::command]
pub async fn agent_session_send(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    input: AgentSessionSendInput,
) -> AppResult<AgentSessionSnapshot> {
    let stream_emit = make_learning_agent_stream_emitter(app);
    agent_session::agent_session_send_turn_with_events(
        Arc::clone(state.inner()),
        input,
        Some(stream_emit),
    )
    .await
}

#[tauri::command]
pub fn agent_memories_list(
    state: State<'_, Arc<AppState>>,
    filter: Option<AgentMemoryListFilter>,
) -> AppResult<Vec<AgentMemoryRecord>> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    memory::list_agent_memories(&conn, filter)
}

#[tauri::command]
pub fn agent_memory_upsert(
    state: State<'_, Arc<AppState>>,
    input: AgentMemoryUpsertInput,
) -> AppResult<AgentMemoryRecord> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    memory::upsert_agent_memory(&conn, input)
}

#[tauri::command]
pub fn agent_memory_delete(state: State<'_, Arc<AppState>>, id: String) -> AppResult<bool> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    memory::delete_agent_memory(&conn, &id)
}

#[tauri::command]
pub fn agent_memories_clear(
    state: State<'_, Arc<AppState>>,
    scope_kind: String,
    scope_id: Option<String>,
    keep_pinned: Option<bool>,
) -> AppResult<usize> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    memory::clear_agent_memories(
        &conn,
        &scope_kind,
        scope_id.as_deref(),
        keep_pinned.unwrap_or(true),
    )
}
