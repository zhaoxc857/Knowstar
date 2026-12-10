use std::sync::Arc;

use tauri::State;

use crate::error::{AppError, AppResult};
use crate::state::AppState;
use crate::tutor::agent_session::{
    self, AgentManifestSummary, AgentSessionSendInput, AgentSessionSnapshot, AgentSessionStartInput,
};
use crate::tutor::memory::{
    self, AgentMemoryListFilter, AgentMemoryRecord, AgentMemoryUpsertInput,
};

#[tauri::command]
pub fn agent_list_manifests() -> AppResult<Vec<AgentManifestSummary>> {
    Ok(agent_session::list_builtin_agent_manifests())
}

#[tauri::command]
pub async fn agent_session_start(
    state: State<'_, Arc<AppState>>,
    input: AgentSessionStartInput,
) -> AppResult<AgentSessionSnapshot> {
    agent_session::agent_session_start(Arc::clone(state.inner()), input).await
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
    state: State<'_, Arc<AppState>>,
    input: AgentSessionSendInput,
) -> AppResult<AgentSessionSnapshot> {
    agent_session::agent_session_send_turn(Arc::clone(state.inner()), input).await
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
