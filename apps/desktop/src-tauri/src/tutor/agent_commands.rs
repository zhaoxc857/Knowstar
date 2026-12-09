use std::sync::Arc;

use tauri::State;

use crate::error::AppResult;
use crate::state::AppState;
use crate::tutor::agent_session::{
    self, AgentManifestSummary, AgentSessionSendInput, AgentSessionSnapshot, AgentSessionStartInput,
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
