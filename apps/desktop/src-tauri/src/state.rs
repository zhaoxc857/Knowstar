use std::cell::Cell;
use std::collections::HashMap;
use std::future::Future;
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, RwLock, Weak};
use std::time::{Duration, Instant};

use rusqlite::Connection;
use tokio_util::sync::CancellationToken;

use crate::db_pool::{
    self, DbReadGuard, StatePoolKey, default_read_pool_size, has_state_read_pool,
    quiesce_and_drain_state_read_pool, read_for_state, register_state_read_pool, state_pool_key,
    unquiesce_state_read_pool, unregister_state_read_pool,
};
use crate::error::{AppError, AppResult};
use crate::llm::gateway::LlmGateway;
use crate::secrets::SecretStore;
use crate::sidecar::SidecarClient;

pub const DEFAULT_MAINTENANCE_DRAIN_TIMEOUT: Duration = Duration::from_secs(15);

tokio::task_local! {
    static LEASE_GENERATION_ASYNC: u64;
}

thread_local! {
    static LEASE_GENERATION_SYNC: Cell<Option<u64>> = const { Cell::new(None) };
}

fn current_scoped_generation() -> Option<u64> {
    LEASE_GENERATION_ASYNC
        .try_with(|g| *g)
        .ok()
        .or_else(|| LEASE_GENERATION_SYNC.with(Cell::get))
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum WorkspaceLifecycle {
    Open,
    Draining,
    Restoring,
    RollbackIncomplete { message: String },
}

struct MaintenanceState {
    lifecycle: WorkspaceLifecycle,
    generation: u64,
    active_leases: usize,
    active_db_ops: usize,
    drain_cancel: CancellationToken,
}

pub(crate) struct WorkspaceMaintenanceBarrier {
    lock: Mutex<MaintenanceState>,
    cvar: Condvar,
}

impl WorkspaceMaintenanceBarrier {
    fn new() -> Self {
        Self {
            lock: Mutex::new(MaintenanceState {
                lifecycle: WorkspaceLifecycle::Open,
                generation: 0,
                active_leases: 0,
                active_db_ops: 0,
                drain_cancel: CancellationToken::new(),
            }),
            cvar: Condvar::new(),
        }
    }

    fn lock_state(&self) -> MutexGuard<'_, MaintenanceState> {
        match self.lock.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }
}

type StateWitness = Mutex<HashMap<String, CancellationToken>>;

struct StateMaintenanceEntry {
    witness: Weak<StateWitness>,
    barrier: Arc<WorkspaceMaintenanceBarrier>,
}

static APP_STATE_MAINTENANCE: OnceLock<RwLock<HashMap<StatePoolKey, StateMaintenanceEntry>>> =
    OnceLock::new();

fn maintenance_registry() -> &'static RwLock<HashMap<StatePoolKey, StateMaintenanceEntry>> {
    APP_STATE_MAINTENANCE.get_or_init(|| RwLock::new(HashMap::new()))
}

fn get_or_register_maintenance_barrier(
    key: StatePoolKey,
    witness: &Arc<StateWitness>,
) -> Arc<WorkspaceMaintenanceBarrier> {
    let weak = Arc::downgrade(witness);
    if let Ok(map) = maintenance_registry().read()
        && let Some(entry) = map.get(&key)
        && entry.witness.ptr_eq(&weak)
    {
        return Arc::clone(&entry.barrier);
    }

    let mut map = match maintenance_registry().write() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    map.retain(|_, entry| entry.witness.strong_count() > 0);
    if let Some(entry) = map.get(&key)
        && entry.witness.ptr_eq(&weak)
    {
        return Arc::clone(&entry.barrier);
    }
    let barrier = Arc::new(WorkspaceMaintenanceBarrier::new());
    map.insert(
        key,
        StateMaintenanceEntry {
            witness: weak,
            barrier: Arc::clone(&barrier),
        },
    );
    barrier
}

fn unregister_state_maintenance(key: StatePoolKey) {
    if let Ok(mut map) = maintenance_registry().write() {
        map.remove(&key);
    }
}

struct DbOpGuard {
    barrier: Arc<WorkspaceMaintenanceBarrier>,
}

impl Drop for DbOpGuard {
    fn drop(&mut self) {
        let mut st = self.barrier.lock_state();
        st.active_db_ops = st.active_db_ops.saturating_sub(1);
        if st.active_db_ops == 0 {
            self.barrier.cvar.notify_all();
        }
    }
}

/// Exclusive writer connection guard returned by [`AppState::db_write`] and
/// [`AppState::db_write_in_generation`].
pub struct DbWriteGuard<'a> {
    // Field order matters: `guard` drops FIRST (releasing `AppState.db`),
    // and `_op` drops SECOND (notifying the workspace maintenance barrier).
    guard: MutexGuard<'a, Connection>,
    _op: DbOpGuard,
}

impl Deref for DbWriteGuard<'_> {
    type Target = Connection;

    fn deref(&self) -> &Self::Target {
        &self.guard
    }
}

impl DerefMut for DbWriteGuard<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.guard
    }
}

/// RAII operation lease tracking active long-lived background tasks, streams,
/// interactive agent turns, material imports, and backup/sync operations.
pub struct WorkspaceLease {
    barrier: Arc<WorkspaceMaintenanceBarrier>,
    generation: u64,
    cancel: CancellationToken,
}

impl WorkspaceLease {
    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn cancel_token(&self) -> CancellationToken {
        self.cancel.clone()
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }

    /// Runs an async operation with this lease's workspace generation bound in task-local context.
    pub async fn scope<F: Future>(&self, fut: F) -> F::Output {
        LEASE_GENERATION_ASYNC.scope(self.generation, fut).await
    }
}

impl Drop for WorkspaceLease {
    fn drop(&mut self) {
        let mut st = self.barrier.lock_state();
        st.active_leases = st.active_leases.saturating_sub(1);
        self.barrier.cvar.notify_all();
    }
}

struct SyncGenerationScopeGuard {
    prev: Option<u64>,
    barrier: Arc<WorkspaceMaintenanceBarrier>,
}

impl Drop for SyncGenerationScopeGuard {
    fn drop(&mut self) {
        LEASE_GENERATION_SYNC.with(|c| c.set(self.prev));
        let mut st = self.barrier.lock_state();
        st.active_leases = st.active_leases.saturating_sub(1);
        self.barrier.cvar.notify_all();
    }
}

pub struct AppState {
    pub db: Mutex<Connection>,
    pub secrets: Arc<dyn SecretStore>,
    pub http: reqwest::Client,
    pub llm: Arc<LlmGateway>,
    pub streams: Arc<Mutex<HashMap<String, CancellationToken>>>,
    pub tasks: Arc<Mutex<HashMap<String, CancellationToken>>>,
    pub import_locks: Arc<Mutex<HashMap<String, std::sync::Weak<tokio::sync::Mutex<()>>>>>,
    pub sidecar: Arc<dyn SidecarClient>,
    pub data_dir: PathBuf,
    pub resource_dir: Option<PathBuf>,
    pub app_version: String,
}

impl AppState {
    fn maintenance_barrier(&self) -> Arc<WorkspaceMaintenanceBarrier> {
        let key = state_pool_key(&self.streams, &self.tasks);
        get_or_register_maintenance_barrier(key, &self.streams)
    }

    fn cancel_active_streams_and_tasks(&self) {
        let stream_tokens: Vec<CancellationToken> = self
            .streams
            .lock()
            .map(|m| m.values().cloned().collect())
            .unwrap_or_default();
        for tok in stream_tokens {
            tok.cancel();
        }
        let task_tokens: Vec<CancellationToken> = self
            .tasks
            .lock()
            .map(|m| m.values().cloned().collect())
            .unwrap_or_default();
        for tok in task_tokens {
            tok.cancel();
        }
    }

    fn has_active_runtime_maps(&self) -> bool {
        let streams_busy = self.streams.lock().map(|m| !m.is_empty()).unwrap_or(false);
        if streams_busy {
            return true;
        }
        let tasks_busy = self.tasks.lock().map(|m| !m.is_empty()).unwrap_or(false);
        if tasks_busy {
            return true;
        }
        self.import_locks
            .lock()
            .map(|m| {
                m.values()
                    .any(|w| w.upgrade().is_some_and(|mtx| mtx.try_lock().is_err()))
            })
            .unwrap_or(false)
    }

    /// Fast-fails with `backup_busy` if a workspace restore is already draining or applying,
    /// or `backup_rollback_incomplete` if a previous restore left an incomplete rollback.
    pub fn ensure_restore_not_active(&self) -> AppResult<()> {
        let barrier = self.maintenance_barrier();
        let st = barrier.lock_state();
        match &st.lifecycle {
            WorkspaceLifecycle::Open => Ok(()),
            WorkspaceLifecycle::Draining | WorkspaceLifecycle::Restoring => {
                Err(AppError::backup_busy("Workspace restore already in progress"))
            }
            WorkspaceLifecycle::RollbackIncomplete { message } => {
                Err(AppError::backup_rollback_incomplete(message.clone()))
            }
        }
    }

    /// Admits a new background operation (`WorkspaceLease`), rejecting immediately with
    /// `backup_busy` if a workspace restore is draining/applying, or `backup_rollback_incomplete`
    /// if a previous restore left an incomplete rollback requiring manual recovery.
    pub fn begin_workspace_lease(&self) -> AppResult<WorkspaceLease> {
        let barrier = self.maintenance_barrier();
        let mut st = barrier.lock_state();
        match &st.lifecycle {
            WorkspaceLifecycle::RollbackIncomplete { message } => {
                return Err(AppError::backup_rollback_incomplete(message.clone()));
            }
            WorkspaceLifecycle::Draining | WorkspaceLifecycle::Restoring => {
                return Err(AppError::backup_busy(
                    "Workspace restore is in progress; please wait until restore finishes",
                ));
            }
            WorkspaceLifecycle::Open => {}
        }
        let generation = st.generation;
        let cancel = st.drain_cancel.clone();
        st.active_leases += 1;
        drop(st);
        Ok(WorkspaceLease {
            barrier,
            generation,
            cancel,
        })
    }

    /// Short-lived synchronous read lease for custom URI protocols (`ks-material://`, `ks-media://`).
    /// Blocks while a workspace restore is actively draining/swapping so WebView asset reads observe
    /// the post-restore DB + filesystem atomically and never hold open Windows file handles during directory replacement.
    pub fn with_uri_asset_read<R>(&self, f: impl FnOnce() -> R) -> R {
        let barrier = self.maintenance_barrier();
        let generation = {
            let mut st = barrier.lock_state();
            if current_scoped_generation().is_none() {
                while matches!(
                    st.lifecycle,
                    WorkspaceLifecycle::Draining | WorkspaceLifecycle::Restoring
                ) {
                    st = match barrier.cvar.wait(st) {
                        Ok(g) => g,
                        Err(p) => p.into_inner(),
                    };
                }
            }
            st.active_leases += 1;
            st.generation
        };
        let prev = LEASE_GENERATION_SYNC.with(|c| {
            let old = c.get();
            c.set(Some(generation));
            old
        });
        let _scope = SyncGenerationScopeGuard { prev, barrier };
        f()
    }

    /// Verifies that any ambient task-local workspace generation has not been superseded by a
    /// workspace restore, and blocks mutating operations if `RollbackIncomplete` is active.
    pub fn ensure_generation_active(&self, is_write: bool) -> AppResult<()> {
        let barrier = self.maintenance_barrier();
        let st = barrier.lock_state();
        if is_write
            && let WorkspaceLifecycle::RollbackIncomplete { ref message } = st.lifecycle
        {
            return Err(AppError::backup_rollback_incomplete(message.clone()));
        }
        if let Some(scoped_gen) = current_scoped_generation()
            && (st.generation != scoped_gen
                || matches!(st.lifecycle, WorkspaceLifecycle::Restoring))
        {
            return Err(AppError::cancelled(
                "Workspace restored during active operation",
            ));
        }
        Ok(())
    }

    /// Registers a bounded SQLite WAL read-only connection pool for this `AppState`.
    /// Call once on startup after opening the file-backed database.
    pub fn init_read_pool(&self, db_path: &Path) -> AppResult<()> {
        let key = state_pool_key(&self.streams, &self.tasks);
        register_state_read_pool(key, &self.streams, db_path, default_read_pool_size())
    }

    /// Borrows a concurrent read-only WAL connection for file-backed DBs (never touching
    /// the writer mutex on the hot path), transparently falling back to `self.db.lock()`
    /// for `:memory:` test databases. Blocks while a workspace restore is draining/applying.
    pub fn db_read(&self) -> AppResult<DbReadGuard<'_>> {
        let barrier = self.maintenance_barrier();
        let scoped_gen = current_scoped_generation();
        {
            let mut st = barrier.lock_state();
            if let Some(g) = scoped_gen {
                if st.generation != g || matches!(st.lifecycle, WorkspaceLifecycle::Restoring) {
                    return Err(AppError::cancelled(
                        "Workspace restored during active operation",
                    ));
                }
            } else {
                while matches!(
                    st.lifecycle,
                    WorkspaceLifecycle::Draining | WorkspaceLifecycle::Restoring
                ) {
                    st = match barrier.cvar.wait(st) {
                        Ok(g) => g,
                        Err(p) => p.into_inner(),
                    };
                }
            }
            st.active_db_ops += 1;
        }
        let op_guard = DbOpGuard { barrier };
        let key = state_pool_key(&self.streams, &self.tasks);
        let guard = read_for_state(key, &self.streams, &self.db)?;
        Ok(guard.with_release_hook(move || drop(op_guard)))
    }

    /// Acquires the exclusive SQLite writer connection lock, blocking while a workspace
    /// restore is draining/applying and refusing writes if an incomplete rollback occurred
    /// or if called from a superseded task-local workspace generation.
    pub fn db_write(&self) -> AppResult<DbWriteGuard<'_>> {
        let barrier = self.maintenance_barrier();
        let scoped_gen = current_scoped_generation();
        {
            let mut st = barrier.lock_state();
            if let Some(g) = scoped_gen {
                if let WorkspaceLifecycle::RollbackIncomplete { ref message } = st.lifecycle {
                    return Err(AppError::backup_rollback_incomplete(message.clone()));
                }
                if st.generation != g || matches!(st.lifecycle, WorkspaceLifecycle::Restoring) {
                    return Err(AppError::cancelled(
                        "Workspace restored during active operation",
                    ));
                }
            } else {
                while matches!(
                    st.lifecycle,
                    WorkspaceLifecycle::Draining | WorkspaceLifecycle::Restoring
                ) {
                    st = match barrier.cvar.wait(st) {
                        Ok(g) => g,
                        Err(p) => p.into_inner(),
                    };
                }
                if let WorkspaceLifecycle::RollbackIncomplete { ref message } = st.lifecycle {
                    return Err(AppError::backup_rollback_incomplete(message.clone()));
                }
            }
            st.active_db_ops += 1;
        }
        let op_guard = DbOpGuard { barrier };
        let guard = self
            .db
            .lock()
            .map_err(|_| AppError::db("DB lock poisoned"))?;
        Ok(DbWriteGuard {
            guard,
            _op: op_guard,
        })
    }

    /// Acquires the exclusive SQLite writer connection lock strictly for `generation`,
    /// refusing late write-backs if a workspace restore has occurred since `generation` was issued.
    pub fn db_write_in_generation(&self, generation: u64) -> AppResult<DbWriteGuard<'_>> {
        let barrier = self.maintenance_barrier();
        {
            let mut st = barrier.lock_state();
            if let WorkspaceLifecycle::RollbackIncomplete { ref message } = st.lifecycle {
                return Err(AppError::backup_rollback_incomplete(message.clone()));
            }
            if st.generation != generation || matches!(st.lifecycle, WorkspaceLifecycle::Restoring)
            {
                return Err(AppError::cancelled(
                    "Workspace restored during task execution",
                ));
            }
            st.active_db_ops += 1;
        }
        let op_guard = DbOpGuard { barrier };
        let guard = self
            .db
            .lock()
            .map_err(|_| AppError::db("DB lock poisoned"))?;
        Ok(DbWriteGuard {
            guard,
            _op: op_guard,
        })
    }

    /// Executes an atomic workspace restore inside the unified maintenance barrier:
    /// 1. Mutual exclusion (`backup_busy` on concurrent contenders; `backup_rollback_incomplete` if poisoned).
    /// 2. Cancels & drains active tasks, streams, imports, and `WorkspaceLease`s without holding `self.db`.
    /// 3. Quiesces & closes all `DbReadPool` handles and drains active DB operations.
    /// 4. Advances `generation`, swaps files & SQLite under exclusive writer lock, invalidates all
    ///    in-memory caches, and re-opens `DbReadPool` BEFORE reopening the workspace to waiting readers.
    pub(crate) fn run_workspace_restore_maintenance<T, F>(
        &self,
        drain_timeout: Duration,
        apply_fn: F,
    ) -> AppResult<T>
    where
        F: FnOnce(&mut Connection) -> AppResult<T>,
    {
        let key = state_pool_key(&self.streams, &self.tasks);
        let barrier = self.maintenance_barrier();

        // Step 2: Enter `Draining` with strict mutual exclusion.
        let drain_token = {
            let mut st = barrier.lock_state();
            match &st.lifecycle {
                WorkspaceLifecycle::RollbackIncomplete { message } => {
                    return Err(AppError::backup_rollback_incomplete(message.clone()));
                }
                WorkspaceLifecycle::Draining | WorkspaceLifecycle::Restoring => {
                    return Err(AppError::backup_busy(
                        "Workspace restore is already in progress",
                    ));
                }
                WorkspaceLifecycle::Open => {
                    st.lifecycle = WorkspaceLifecycle::Draining;
                    st.drain_cancel.clone()
                }
            }
        };

        // Step 3a: Cancel active operations & drain `WorkspaceLease`s / task & stream maps / import locks
        // WITHOUT holding `self.db`!
        drain_token.cancel();
        let deadline = Instant::now() + drain_timeout;
        loop {
            self.cancel_active_streams_and_tasks();
            let runtime_busy = self.has_active_runtime_maps();
            let mut st = barrier.lock_state();
            if st.active_leases == 0 && !runtime_busy {
                break;
            }
            let now = Instant::now();
            if now >= deadline {
                st.lifecycle = WorkspaceLifecycle::Open;
                st.drain_cancel = CancellationToken::new();
                barrier.cvar.notify_all();
                return Err(AppError::backup_busy(
                    "Timed out waiting for active workspace operations to finish",
                ));
            }
            let slice = (deadline - now).min(Duration::from_millis(15));
            let _ = barrier.cvar.wait_timeout(st, slice);
        }

        // Step 3b: Quiesce `DbReadPool` (closing all idle and returning read-only handles)
        // and drain any remaining short unleased DB operations.
        if !quiesce_and_drain_state_read_pool(key, &self.streams, deadline) {
            unquiesce_state_read_pool(key, &self.streams);
            let mut st = barrier.lock_state();
            st.lifecycle = WorkspaceLifecycle::Open;
            st.drain_cancel = CancellationToken::new();
            barrier.cvar.notify_all();
            return Err(AppError::backup_busy(
                "Timed out waiting for active database readers to finish",
            ));
        }

        loop {
            let runtime_busy = self.has_active_runtime_maps();
            let mut st = barrier.lock_state();
            if st.active_leases == 0 && st.active_db_ops == 0 && !runtime_busy {
                st.generation = st.generation.wrapping_add(1);
                st.lifecycle = WorkspaceLifecycle::Restoring;
                st.drain_cancel = CancellationToken::new();
                break;
            }
            let now = Instant::now();
            if now >= deadline {
                drop(st);
                unquiesce_state_read_pool(key, &self.streams);
                let mut st2 = barrier.lock_state();
                st2.lifecycle = WorkspaceLifecycle::Open;
                st2.drain_cancel = CancellationToken::new();
                barrier.cvar.notify_all();
                return Err(AppError::backup_busy(
                    "Timed out waiting for active workspace operations to finish",
                ));
            }
            let slice = (deadline - now).min(Duration::from_millis(15));
            let _ = barrier.cvar.wait_timeout(st, slice);
        }

        unregister_state_read_pool(key);

        // Panic safety guard: if anything unwinds during Restoring, reopen lifecycle so waiters never hang.
        struct RestoringPanicGuard<'a> {
            barrier: &'a WorkspaceMaintenanceBarrier,
            armed: bool,
        }
        impl Drop for RestoringPanicGuard<'_> {
            fn drop(&mut self) {
                if self.armed {
                    let mut st = self.barrier.lock_state();
                    st.lifecycle = WorkspaceLifecycle::Open;
                    self.barrier.cvar.notify_all();
                }
            }
        }
        let mut panic_guard = RestoringPanicGuard {
            barrier: &barrier,
            armed: true,
        };

        let invalidate_all_caches = |conn: &Connection| {
            crate::settings::invalidate_settings_cache(conn);
            crate::settings::clear_all_settings_caches();
            crate::appearance::invalidate_appearance_cache(conn);
            crate::appearance::clear_all_appearance_caches();
            crate::appearance::clear_workshop_asset_cache();
            crate::rag::search::clear_rag_caches();
            crate::parsers::clear_vision_image_cache();
        };

        // Step 4: Acquire exclusive writer lock and execute restore + cache invalidation + read-pool reopen.
        let mut writer = match self.db.lock() {
            Ok(guard) => guard,
            Err(_) => {
                panic_guard.armed = false;
                let mut st = barrier.lock_state();
                st.lifecycle = WorkspaceLifecycle::Open;
                barrier.cvar.notify_all();
                return Err(AppError::db("DB lock poisoned"));
            }
        };

        match apply_fn(&mut writer) {
            Ok(res) => {
                invalidate_all_caches(&writer);
                let db_path_opt = db_pool::main_db_file_path(&writer);
                drop(writer);
                if let Some(ref db_path) = db_path_opt {
                    let _ = self.init_read_pool(db_path);
                }
                panic_guard.armed = false;
                let mut st = barrier.lock_state();
                st.lifecycle = WorkspaceLifecycle::Open;
                barrier.cvar.notify_all();
                Ok(res)
            }
            Err(err) => {
                if err.code == "backup_rollback_incomplete" {
                    // Defense-in-depth: lock the SQLite writer connection itself into read-only mode
                    // in addition to poisoning the maintenance lifecycle.
                    let _ = writer.execute_batch("PRAGMA query_only = ON;");
                    drop(writer);
                    panic_guard.armed = false;
                    let mut st = barrier.lock_state();
                    st.lifecycle = WorkspaceLifecycle::RollbackIncomplete {
                        message: err.message.clone(),
                    };
                    barrier.cvar.notify_all();
                    Err(err)
                } else {
                    invalidate_all_caches(&writer);
                    let db_path_opt = db_pool::main_db_file_path(&writer);
                    drop(writer);
                    if let Some(ref db_path) = db_path_opt {
                        let _ = self.init_read_pool(db_path);
                    }
                    panic_guard.armed = false;
                    let mut st = barrier.lock_state();
                    st.lifecycle = WorkspaceLifecycle::Open;
                    barrier.cvar.notify_all();
                    Err(err)
                }
            }
        }
    }

    /// Returns true if a file-backed WAL read pool is currently registered for this `AppState`.
    pub fn has_read_pool(&self) -> bool {
        let key = state_pool_key(&self.streams, &self.tasks);
        has_state_read_pool(key, &self.streams)
    }
}

impl Drop for AppState {
    fn drop(&mut self) {
        let key = db_pool::state_pool_key(&self.streams, &self.tasks);
        unregister_state_read_pool(key);
        unregister_state_maintenance(key);
    }
}
