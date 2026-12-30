mod export;
mod learning;
mod materials;
mod review;
mod skills_tasks;
mod system;

use std::sync::Arc;

use tauri::Emitter;
use tauri::ipc::Channel;

use crate::state::AppState;
use crate::tasks::types::{AGENT_STREAM_EVENT_NAME, AgentStreamEmitter, AgentStreamPayload};
use crate::tasks::{self, TaskEmitter, TaskEvent};

pub use export::*;
pub use learning::*;
pub use materials::*;
pub use review::*;
pub use skills_tasks::*;
pub use system::*;

pub(crate) fn make_agent_stream_emitter(app: tauri::AppHandle) -> AgentStreamEmitter {
    Arc::new(move |payload: AgentStreamPayload| {
        let _ = app.emit(AGENT_STREAM_EVENT_NAME, &payload);
    })
}

pub(crate) fn make_task_emitter(
    app: tauri::AppHandle,
    state: Arc<AppState>,
    on_event: Channel<TaskEvent>,
) -> TaskEmitter {
    Arc::new(move |ev: TaskEvent| {
        if let Some(view) = dispatch_task_event(&state, &on_event, ev) {
            let _ = app.emit("task://updated", &view);
        }
    })
}

// A detached task drawer can drop its channel before the worker finishes.
// Global listeners still need the committed view, even after a failed send.
fn dispatch_task_event(
    state: &AppState,
    on_event: &Channel<TaskEvent>,
    ev: TaskEvent,
) -> Option<tasks::TaskView> {
    let _ = on_event.send(ev.clone());
    match &ev {
        TaskEvent::Started { task }
        | TaskEvent::Completed { task, .. }
        | TaskEvent::Failed { task, .. }
        | TaskEvent::Cancelled { task } => Some(task.clone()),
        TaskEvent::StepStarted { task_id, .. }
        | TaskEvent::StepCompleted { task_id, .. }
        | TaskEvent::StepFailed { task_id, .. } => state
            .db_read()
            .ok()
            .and_then(|conn| tasks::repo::get_task_view(&conn, task_id).ok()),
    }
}
