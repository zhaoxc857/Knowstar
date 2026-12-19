mod export;
mod learning;
mod materials;
mod research;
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
pub use research::*;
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
        let _ = on_event.send(ev.clone());
        let task_view_opt = match &ev {
            TaskEvent::Started { task }
            | TaskEvent::Completed { task, .. }
            | TaskEvent::Failed { task, .. }
            | TaskEvent::Cancelled { task } => Some(task.clone()),
            TaskEvent::StepStarted { task_id, .. }
            | TaskEvent::StepCompleted { task_id, .. }
            | TaskEvent::StepFailed { task_id, .. } => state
                .db
                .lock()
                .ok()
                .and_then(|conn| tasks::repo::get_task_view(&conn, task_id).ok()),
        };
        if let Some(view) = task_view_opt {
            let _ = app.emit("task://updated", &view);
        }
    })
}
