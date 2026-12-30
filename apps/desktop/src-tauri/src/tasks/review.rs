mod cache;
mod cards;
mod local;
mod ordered;
pub(super) mod manifest;
mod personal;
pub(super) mod quote;
pub(super) mod run;

mod publish;

use crate::{
    error::AppResult,
    materials::review_source::resolve_sources,
    review_contract::{ReviewDraft, ReviewQuote, ReviewStart},
    secrets::SecretStore,
    state::AppState,
    tasks::{TaskEmitter, TaskView},
};
use std::sync::Arc;

pub fn estimate(
    conn: &rusqlite::Connection,
    secrets: &dyn SecretStore,
    req: &ReviewDraft,
) -> AppResult<ReviewQuote> {
    quote::estimate_with(conn, secrets, req, resolve_sources)
}

pub fn start(state: Arc<AppState>, req: ReviewStart, emit: TaskEmitter) -> AppResult<TaskView> {
    run::start(state, req, emit)
}

/// The caller must explicitly confirm the current attempt of the failed step.
pub async fn retry_uncertain(
    state: Arc<AppState>,
    task_id: String,
    step_id: String,
    attempts: i64,
    emit: TaskEmitter,
) -> AppResult<TaskView> {
    run::retry_uncertain(state, task_id, step_id, attempts, emit)
        .map_err(crate::error::AppError::for_review)
}
