use std::sync::{Mutex, MutexGuard};

use super::{AppError, SidecarProcess};

/// All routing decisions and process retirement are atomic with respect to
/// registration. Pipe I/O always happens outside this lock so Drop can clean up
/// cancelled futures synchronously, even when the worker has stopped reading.
#[derive(Default)]
pub(super) struct ProcessState(Mutex<Slot>);

impl ProcessState {
    pub(super) fn lock(&self) -> MutexGuard<'_, Slot> {
        self.0.lock().unwrap_or_else(|err| err.into_inner())
    }
}

#[derive(Default)]
pub(super) struct Slot {
    pub(super) active: Option<SidecarProcess>,
    pub(super) embed_epoch: u64,
}

impl Slot {
    pub(super) fn current(&mut self, generation: u64) -> Option<&mut SidecarProcess> {
        self.active.as_mut().filter(|p| p.generation == generation)
    }

    pub(super) fn detach(&mut self, reason: &str) -> Option<SidecarProcess> {
        let mut process = self.active.take()?;
        self.embed_epoch = self.embed_epoch.wrapping_add(1);
        for (_, entry) in process.pending.drain() {
            let _ = entry.tx.send(Err(AppError::sidecar_unavailable(reason)));
        }
        // Child is configured with kill_on_drop. Only graceful shutdown holds
        // the returned handle for a bounded wait before dropping it.
        Some(process)
    }
}

pub(super) enum WritePhase {
    Queued,
    Writing,
    Sent,
}

pub(super) struct PendingDropGuard<'a> {
    pub(super) state: &'a ProcessState,
    pub(super) generation: u64,
    pub(super) id: u64,
    pub(super) phase: WritePhase,
}

impl Drop for PendingDropGuard<'_> {
    fn drop(&mut self) {
        let mut slot = self.state.lock();
        let Some(process) = slot.current(self.generation) else {
            return;
        };
        let abandoned = process.pending.remove(&self.id).is_some();
        match self.phase {
            // Cancelling write_all can leave an unterminated JSON frame. Even
            // an otherwise healthy sibling cannot safely reuse this pipe.
            WritePhase::Writing => {
                slot.detach("Interrupted sidecar write");
                return;
            }
            // A response removes its own entry before waking the caller. An
            // entry still present here means timeout or task cancellation.
            WritePhase::Sent if abandoned => process.retire_when_idle = true,
            _ => {}
        }
        if process.retire_when_idle && process.pending.is_empty() {
            slot.detach("Sidecar RPC abandoned");
        }
    }
}
