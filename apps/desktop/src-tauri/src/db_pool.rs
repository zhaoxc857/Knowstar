use std::collections::HashMap;
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, LockResult, Mutex, MutexGuard, OnceLock, RwLock, Weak};

use rusqlite::{Connection, OpenFlags};
use tokio_util::sync::CancellationToken;

use crate::error::{AppError, AppResult};

/// Default bounded reader concurrency for SQLite WAL file-backed databases.
pub fn default_read_pool_size() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get().clamp(4, 8))
        .unwrap_or(4)
}

/// Inspects `PRAGMA database_list` to find the file path of the `main` database.
/// Returns `None` for `:memory:` or temporary unnamed databases.
pub fn main_db_file_path(conn: &Connection) -> Option<PathBuf> {
    let mut stmt = conn.prepare("PRAGMA database_list").ok()?;
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, String>(1)?, r.get::<_, String>(2)?)))
        .ok()?;
    for row in rows.flatten() {
        if row.0 == "main" {
            let trimmed = row.1.trim();
            if trimmed.is_empty() || trimmed == ":memory:" {
                return None;
            }
            let path = PathBuf::from(trimmed);
            if path.is_file() {
                return Some(path);
            }
            return None;
        }
    }
    None
}

fn open_readonly_connection(path: &Path) -> AppResult<Connection> {
    crate::db::ensure_sqlite_vec();
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags(path, flags)?;
    conn.execute_batch(
        "PRAGMA query_only = ON;
         PRAGMA busy_timeout = 5000;
         PRAGMA cache_size = -16000;
         PRAGMA temp_store = MEMORY;
         PRAGMA mmap_size = 268435456;",
    )?;
    Ok(conn)
}

struct ReadPoolInner {
    idle: Vec<Connection>,
    checked_out: usize,
    max_readers: usize,
    quiescing: bool,
}

/// Drop guard that releases a reserved reader slot if opening a connection fails or unwinds.
struct SlotReservation<'a> {
    inner: &'a (Mutex<ReadPoolInner>, Condvar),
    armed: bool,
}

impl<'a> SlotReservation<'a> {
    fn new(inner: &'a (Mutex<ReadPoolInner>, Condvar)) -> Self {
        Self { inner, armed: true }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for SlotReservation<'_> {
    fn drop(&mut self) {
        if self.armed
            && let Ok(mut guard) = self.inner.0.lock()
        {
            guard.checked_out = guard.checked_out.saturating_sub(1);
            self.inner.1.notify_all();
        }
    }
}

/// Bounded pool of read-only SQLite connections for concurrent WAL queries.
pub struct DbReadPool {
    path: PathBuf,
    inner: Arc<(Mutex<ReadPoolInner>, Condvar)>,
}

impl DbReadPool {
    /// Creates a bounded read-only pool for `path`, validating and warming one reader eagerly.
    pub fn open(path: &Path, max_readers: usize) -> AppResult<Self> {
        let cap = max_readers.max(1);
        let warm_conn = open_readonly_connection(path)?;
        let mut idle = Vec::with_capacity(cap);
        idle.push(warm_conn);
        Ok(Self {
            path: path.to_path_buf(),
            inner: Arc::new((
                Mutex::new(ReadPoolInner {
                    idle,
                    checked_out: 0,
                    max_readers: cap,
                    quiescing: false,
                }),
                Condvar::new(),
            )),
        })
    }

    /// Borrows a read-only SQLite connection, blocking only when `max_readers` are simultaneously busy.
    pub fn acquire(&self) -> AppResult<DbReadConn> {
        let (lock, cvar) = &*self.inner;
        let mut guard = lock
            .lock()
            .map_err(|_| AppError::db("DB read pool lock poisoned"))?;
        loop {
            if guard.quiescing {
                return Err(AppError::backup_busy(
                    "Database read pool is quiescing for workspace restore",
                ));
            }
            if let Some(conn) = guard.idle.pop() {
                guard.checked_out += 1;
                drop(guard);
                return Ok(DbReadConn {
                    conn: Some(conn),
                    pool: Arc::clone(&self.inner),
                });
            }
            if guard.checked_out < guard.max_readers {
                guard.checked_out += 1;
                drop(guard);
                let mut reservation = SlotReservation::new(&self.inner);
                let conn = open_readonly_connection(&self.path)?;
                reservation.disarm();
                return Ok(DbReadConn {
                    conn: Some(conn),
                    pool: Arc::clone(&self.inner),
                });
            }
            guard = cvar
                .wait(guard)
                .map_err(|_| AppError::db("DB read pool lock poisoned"))?;
        }
    }

    /// Drops all idle connections immediately, marks the pool quiescent so returning
    /// connections close instead of pooling, and waits up to `deadline` for active
    /// checked-out readers to reach zero.
    pub(crate) fn quiesce_and_wait(&self, deadline: std::time::Instant) -> bool {
        let (lock, cvar) = &*self.inner;
        let mut guard = match lock.lock() {
            Ok(g) => g,
            Err(e) => e.into_inner(),
        };
        guard.quiescing = true;
        let idle_conns = std::mem::take(&mut guard.idle);
        cvar.notify_all();
        drop(guard);
        drop(idle_conns);

        let mut guard = match lock.lock() {
            Ok(g) => g,
            Err(e) => e.into_inner(),
        };
        while guard.checked_out > 0 {
            let now = std::time::Instant::now();
            if now >= deadline {
                return false;
            }
            guard = match cvar.wait_timeout(guard, deadline - now) {
                Ok((g, _)) => g,
                Err(e) => e.into_inner().0,
            };
        }
        let trailing_idle = std::mem::take(&mut guard.idle);
        drop(guard);
        drop(trailing_idle);
        true
    }

    pub(crate) fn unquiesce(&self) {
        let (lock, cvar) = &*self.inner;
        let mut guard = match lock.lock() {
            Ok(g) => g,
            Err(e) => e.into_inner(),
        };
        guard.quiescing = false;
        cvar.notify_all();
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn max_readers(&self) -> usize {
        self.inner
            .0
            .lock()
            .map(|g| g.max_readers)
            .unwrap_or(0)
    }

    pub fn active_readers(&self) -> usize {
        self.inner
            .0
            .lock()
            .map(|g| g.checked_out)
            .unwrap_or(0)
    }

    pub fn idle_readers(&self) -> usize {
        self.inner
            .0
            .lock()
            .map(|g| g.idle.len())
            .unwrap_or(0)
    }
}

/// RAII handle to a read-only pooled SQLite connection; returns to the pool on drop.
pub struct DbReadConn {
    conn: Option<Connection>,
    pool: Arc<(Mutex<ReadPoolInner>, Condvar)>,
}

impl Deref for DbReadConn {
    type Target = Connection;

    fn deref(&self) -> &Self::Target {
        self.conn
            .as_ref()
            .expect("DbReadConn connection is present until drop")
    }
}

impl Drop for DbReadConn {
    fn drop(&mut self) {
        let conn = self.conn.take();
        let (lock, cvar) = &*self.pool;
        if let Ok(mut guard) = lock.lock() {
            if !guard.quiescing && conn.is_some() && guard.idle.len() < guard.max_readers {
                guard.checked_out = guard.checked_out.saturating_sub(1);
                if let Some(c) = conn {
                    guard.idle.push(c);
                }
                cvar.notify_all();
            } else {
                // Close the SQLite file handle BEFORE decrementing checked_out to 0
                // so a waiting restore barrier knows all OS file locks are released.
                drop(guard);
                drop(conn);
                if let Ok(mut g2) = lock.lock() {
                    g2.checked_out = g2.checked_out.saturating_sub(1);
                    cvar.notify_all();
                }
            }
        }
    }
}

enum DbReadGuardInner<'a> {
    Pooled(DbReadConn),
    Writer(MutexGuard<'a, Connection>),
}

struct ReleaseHook(Option<Box<dyn FnOnce() + Send>>);

impl Drop for ReleaseHook {
    fn drop(&mut self) {
        if let Some(hook) = self.0.take() {
            hook();
        }
    }
}

/// Unified read guard returned by [`DbPool::read`] and [`crate::state::AppState::db_read`].
/// Uses a pooled WAL read-only connection for file-backed DBs and falls back transparently
/// to the writer `MutexGuard<Connection>` for `:memory:` DBs.
pub struct DbReadGuard<'a> {
    // Field order matters: `inner` drops FIRST (releasing the SQLite connection),
    // and `_release_hook` drops SECOND (notifying the workspace maintenance barrier).
    inner: DbReadGuardInner<'a>,
    _release_hook: ReleaseHook,
}

impl<'a> DbReadGuard<'a> {
    fn pooled(conn: DbReadConn) -> Self {
        Self {
            inner: DbReadGuardInner::Pooled(conn),
            _release_hook: ReleaseHook(None),
        }
    }

    fn writer(guard: MutexGuard<'a, Connection>) -> Self {
        Self {
            inner: DbReadGuardInner::Writer(guard),
            _release_hook: ReleaseHook(None),
        }
    }

    pub(crate) fn with_release_hook(mut self, hook: impl FnOnce() + Send + 'static) -> Self {
        self._release_hook = ReleaseHook(Some(Box::new(hook)));
        self
    }

    pub fn is_pooled(&self) -> bool {
        matches!(self.inner, DbReadGuardInner::Pooled(_))
    }
}

impl Deref for DbReadGuard<'_> {
    type Target = Connection;

    fn deref(&self) -> &Self::Target {
        match &self.inner {
            DbReadGuardInner::Pooled(conn) => conn,
            DbReadGuardInner::Writer(guard) => guard,
        }
    }
}

/// Single-writer + bounded multi-reader SQLite WAL pool.
///
/// - `lock()` preserves `Mutex<Connection>::lock()` semantics for serialized writes.
/// - `read()` borrows a concurrent `SQLITE_OPEN_READ_ONLY` connection on file-backed WAL DBs
///   without touching the writer mutex, and transparently falls back to the writer connection
///   for `:memory:` databases.
pub struct DbPool {
    writer: Mutex<Connection>,
    read_pool: Option<Arc<DbReadPool>>,
}

impl DbPool {
    /// Creates a `DbPool` from an existing connection, automatically enabling a read pool
    /// if the connection points to a file-backed database.
    pub fn new(conn: Connection) -> Self {
        let read_pool = main_db_file_path(&conn)
            .and_then(|path| DbReadPool::open(&path, default_read_pool_size()).ok())
            .map(Arc::new);
        Self {
            writer: Mutex::new(conn),
            read_pool,
        }
    }

    /// Alias for [`DbPool::new`].
    pub fn from_connection(conn: Connection) -> Self {
        Self::new(conn)
    }

    /// Creates a `DbPool` with an explicit file-backed WAL read pool.
    pub fn from_path(db_path: &Path, conn: Connection) -> AppResult<Self> {
        Self::from_path_with_size(db_path, conn, default_read_pool_size())
    }

    /// Creates a `DbPool` with an explicit file-backed WAL read pool of size `max_readers`.
    pub fn from_path_with_size(
        db_path: &Path,
        conn: Connection,
        max_readers: usize,
    ) -> AppResult<Self> {
        let read_pool = Arc::new(DbReadPool::open(db_path, max_readers)?);
        Ok(Self {
            writer: Mutex::new(conn),
            read_pool: Some(read_pool),
        })
    }

    /// Acquires the exclusive writer lock (drop-in compatible with `Mutex<Connection>::lock()`).
    pub fn lock(&self) -> LockResult<MutexGuard<'_, Connection>> {
        self.writer.lock()
    }

    /// Acquires the exclusive writer lock, mapping poison errors to [`AppError`].
    pub fn write(&self) -> AppResult<MutexGuard<'_, Connection>> {
        self.writer
            .lock()
            .map_err(|_| AppError::db("DB lock poisoned"))
    }

    /// Acquires a concurrent read-only connection (or falls back to the writer on `:memory:` DBs).
    pub fn read(&self) -> AppResult<DbReadGuard<'_>> {
        if let Some(pool) = &self.read_pool {
            return Ok(DbReadGuard::pooled(pool.acquire()?));
        }
        Ok(DbReadGuard::writer(self.write()?))
    }

    pub fn is_pooled(&self) -> bool {
        self.read_pool.is_some()
    }

    pub fn read_pool(&self) -> Option<&Arc<DbReadPool>> {
        self.read_pool.as_ref()
    }
}

impl From<Connection> for DbPool {
    fn from(conn: Connection) -> Self {
        Self::new(conn)
    }
}

impl From<Mutex<Connection>> for DbPool {
    fn from(writer: Mutex<Connection>) -> Self {
        let read_pool = writer
            .lock()
            .ok()
            .and_then(|conn| main_db_file_path(&conn))
            .and_then(|path| DbReadPool::open(&path, default_read_pool_size()).ok())
            .map(Arc::new);
        Self { writer, read_pool }
    }
}

// ---------------------------------------------------------------------------
// Zero-churn AppState Read-Pool Registry
// ---------------------------------------------------------------------------
// Keeps `AppState` struct fields unchanged (preserving compatibility with 80+
// struct literals across the test suite) while giving every file-backed
// `AppState` lock-free hot-path access to its bounded `DbReadPool`.

type StateWitness = Mutex<HashMap<String, CancellationToken>>;
pub(crate) type StatePoolKey = (usize, usize);

enum StatePoolSlot {
    Pooled(Arc<DbReadPool>),
    MemoryFallback,
}

struct StatePoolEntry {
    witness: Weak<StateWitness>,
    slot: StatePoolSlot,
}

static APP_STATE_READ_POOLS: OnceLock<RwLock<HashMap<StatePoolKey, StatePoolEntry>>> =
    OnceLock::new();

fn registry() -> &'static RwLock<HashMap<StatePoolKey, StatePoolEntry>> {
    APP_STATE_READ_POOLS.get_or_init(|| RwLock::new(HashMap::new()))
}

pub(crate) fn state_pool_key(
    streams: &Arc<StateWitness>,
    tasks: &Arc<StateWitness>,
) -> StatePoolKey {
    (Arc::as_ptr(streams) as usize, Arc::as_ptr(tasks) as usize)
}

pub(crate) fn register_state_read_pool(
    key: StatePoolKey,
    witness: &Arc<StateWitness>,
    db_path: &Path,
    max_readers: usize,
) -> AppResult<()> {
    let pool = Arc::new(DbReadPool::open(db_path, max_readers)?);
    let mut map = registry()
        .write()
        .map_err(|_| AppError::db("DB read pool registry poisoned"))?;
    map.retain(|_, entry| entry.witness.strong_count() > 0);
    map.insert(
        key,
        StatePoolEntry {
            witness: Arc::downgrade(witness),
            slot: StatePoolSlot::Pooled(pool),
        },
    );
    Ok(())
}

pub(crate) fn unregister_state_read_pool(key: StatePoolKey) {
    if let Ok(mut map) = registry().write() {
        map.remove(&key);
    }
}

pub(crate) fn has_state_read_pool(key: StatePoolKey, witness: &Arc<StateWitness>) -> bool {
    let weak = Arc::downgrade(witness);
    registry()
        .read()
        .ok()
        .and_then(|map| {
            map.get(&key).map(|entry| {
                entry.witness.ptr_eq(&weak) && matches!(entry.slot, StatePoolSlot::Pooled(_))
            })
        })
        .unwrap_or(false)
}

pub(crate) fn quiesce_and_drain_state_read_pool(
    key: StatePoolKey,
    witness: &Arc<StateWitness>,
    deadline: std::time::Instant,
) -> bool {
    let weak = Arc::downgrade(witness);
    let pool_opt = registry().read().ok().and_then(|map| {
        map.get(&key).and_then(|entry| {
            if entry.witness.ptr_eq(&weak)
                && let StatePoolSlot::Pooled(pool) = &entry.slot
            {
                Some(Arc::clone(pool))
            } else {
                None
            }
        })
    });
    match pool_opt {
        Some(pool) => pool.quiesce_and_wait(deadline),
        None => true,
    }
}

pub(crate) fn unquiesce_state_read_pool(key: StatePoolKey, witness: &Arc<StateWitness>) {
    let weak = Arc::downgrade(witness);
    let pool_opt = registry().read().ok().and_then(|map| {
        map.get(&key).and_then(|entry| {
            if entry.witness.ptr_eq(&weak)
                && let StatePoolSlot::Pooled(pool) = &entry.slot
            {
                Some(Arc::clone(pool))
            } else {
                None
            }
        })
    });
    if let Some(pool) = pool_opt {
        pool.unquiesce();
    }
}

pub(crate) fn read_for_state<'a>(
    key: StatePoolKey,
    witness: &Arc<StateWitness>,
    writer: &'a Mutex<Connection>,
) -> AppResult<DbReadGuard<'a>> {
    let weak = Arc::downgrade(witness);

    // Hot path: RwLock read lookup (never touches the writer mutex).
    if let Ok(map) = registry().read()
        && let Some(entry) = map.get(&key)
        && entry.witness.ptr_eq(&weak)
    {
        match &entry.slot {
            StatePoolSlot::Pooled(pool) => {
                let pool = Arc::clone(pool);
                drop(map);
                return Ok(DbReadGuard::pooled(pool.acquire()?));
            }
            StatePoolSlot::MemoryFallback => {
                drop(map);
                let guard = writer
                    .lock()
                    .map_err(|_| AppError::db("DB lock poisoned"))?;
                return Ok(DbReadGuard::writer(guard));
            }
        }
    }

    // Cold path (e.g., unit test constructed AppState without init_read_pool):
    // inspect the writer DB path once and cache the result.
    let writer_guard = writer
        .lock()
        .map_err(|_| AppError::db("DB lock poisoned"))?;
    let db_path_opt = main_db_file_path(&writer_guard);

    let Some(db_path) = db_path_opt else {
        if let Ok(mut map) = registry().write() {
            map.retain(|_, entry| entry.witness.strong_count() > 0);
            map.insert(
                key,
                StatePoolEntry {
                    witness: weak,
                    slot: StatePoolSlot::MemoryFallback,
                },
            );
        }
        return Ok(DbReadGuard::writer(writer_guard));
    };

    // Release writer lock before opening the read-only pool.
    drop(writer_guard);

    match DbReadPool::open(&db_path, default_read_pool_size()) {
        Ok(new_pool) => {
            let new_pool = Arc::new(new_pool);
            let active_pool = if let Ok(mut map) = registry().write() {
                map.retain(|_, entry| entry.witness.strong_count() > 0);
                if let Some(existing) = map.get(&key)
                    && existing.witness.ptr_eq(&weak)
                    && let StatePoolSlot::Pooled(existing_pool) = &existing.slot
                {
                    Arc::clone(existing_pool)
                } else {
                    map.insert(
                        key,
                        StatePoolEntry {
                            witness: weak,
                            slot: StatePoolSlot::Pooled(Arc::clone(&new_pool)),
                        },
                    );
                    new_pool
                }
            } else {
                new_pool
            };
            Ok(DbReadGuard::pooled(active_pool.acquire()?))
        }
        Err(_) => {
            let guard = writer
                .lock()
                .map_err(|_| AppError::db("DB lock poisoned"))?;
            Ok(DbReadGuard::writer(guard))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Barrier;
    use std::thread;

    use tempfile::tempdir;

    use super::*;
    use crate::db::{now_millis, open_db, open_memory};
    use crate::llm::gateway::LlmGateway;
    use crate::secrets::MemoryStore;
    use crate::sidecar::{
        DocTree, EmbedParams, EmbedResponse, ParseParams, SidecarClient, SidecarInfo,
        SidecarProgress,
    };
    use crate::state::AppState;
    use futures_util::future::BoxFuture;

    struct DummySidecar;
    impl SidecarClient for DummySidecar {
        fn ping(&self) -> BoxFuture<'_, AppResult<SidecarInfo>> {
            Box::pin(async { Ok(SidecarInfo::default()) })
        }
        fn parse(
            &self,
            _params: ParseParams,
            _progress_tx: Option<tokio::sync::mpsc::UnboundedSender<SidecarProgress>>,
        ) -> BoxFuture<'_, AppResult<DocTree>> {
            Box::pin(async { unreachable!() })
        }
        fn embed(&self, _params: EmbedParams) -> BoxFuture<'_, AppResult<EmbedResponse>> {
            Box::pin(async { unreachable!() })
        }
    }

    #[test]
    fn wal_file_pool_allows_four_simultaneous_readers_even_while_writer_locked() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("concurrent.db");
        let conn = open_db(&db_path).unwrap();
        let now = now_millis();

        conn.execute(
            "INSERT INTO course (id, title, is_implicit, created_at, updated_at)
             VALUES ('c1', 'Systems Programming', 0, ?1, ?1)",
            [now],
        )
        .unwrap();

        let pool = Arc::new(DbPool::from_path_with_size(&db_path, conn, 4).unwrap());
        assert!(pool.is_pooled());

        // Hold the exclusive writer lock across the entire concurrent read phase.
        // If readers touched the writer Mutex, this test would deadlock immediately.
        let writer_guard = pool.lock().unwrap();

        let barrier = Arc::new(Barrier::new(4));
        let mut handles = Vec::new();
        for idx in 0..4 {
            let pool_clone = Arc::clone(&pool);
            let barrier_clone = Arc::clone(&barrier);
            handles.push(thread::spawn(move || {
                let reader = pool_clone.read().expect("pooled read should succeed");
                assert!(reader.is_pooled(), "expected pooled read-only connection");

                // All 4 threads hold their own borrowed reader simultaneously at the barrier.
                barrier_clone.wait();

                let title: String = reader
                    .query_row("SELECT title FROM course WHERE id = 'c1'", [], |r| r.get(0))
                    .unwrap();
                assert_eq!(title, "Systems Programming");

                // Verify sqlite-vec extension is auto-loaded on every reader connection.
                let vec_ver: String = reader
                    .query_row("SELECT vec_version()", [], |r| r.get(0))
                    .expect("sqlite-vec must be active on pooled readers");
                assert!(vec_ver.starts_with('v'), "unexpected vec_version: {vec_ver}");

                // Verify read-only enforcement rejects writes.
                let write_res = reader.execute(
                    "INSERT INTO course (id, title, is_implicit, created_at, updated_at)
                     VALUES (?1, 'Bad', 0, 1, 1)",
                    [format!("ro-{idx}")],
                );
                assert!(write_res.is_err(), "pooled reader must reject writes");

                // Verify expected PRAGMAs.
                let query_only: i64 = reader
                    .query_row("PRAGMA query_only;", [], |r| r.get(0))
                    .unwrap();
                let busy_timeout: i64 = reader
                    .query_row("PRAGMA busy_timeout;", [], |r| r.get(0))
                    .unwrap();
                let cache_size: i64 = reader
                    .query_row("PRAGMA cache_size;", [], |r| r.get(0))
                    .unwrap();
                assert_eq!(query_only, 1);
                assert_eq!(busy_timeout, 5000);
                assert_eq!(cache_size, -16000);
            }));
        }

        for h in handles {
            h.join().expect("reader thread should finish cleanly");
        }
        drop(writer_guard);

        let rp = pool.read_pool().unwrap();
        assert_eq!(rp.active_readers(), 0);
        assert!(rp.idle_readers() >= 1 && rp.idle_readers() <= 4);
    }

    #[test]
    fn memory_db_pool_transparently_falls_back_to_writer() {
        let conn = open_memory().unwrap();
        let now = now_millis();
        conn.execute(
            "INSERT INTO course (id, title, is_implicit, created_at, updated_at)
             VALUES ('c_mem', 'In-Memory Math', 0, ?1, ?1)",
            [now],
        )
        .unwrap();

        let pool = DbPool::new(conn);
        assert!(!pool.is_pooled());

        let reader = pool.read().expect("memory fallback read should succeed");
        assert!(!reader.is_pooled());
        let title: String = reader
            .query_row("SELECT title FROM course WHERE id = 'c_mem'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(title, "In-Memory Math");
    }

    #[test]
    fn app_state_read_pool_supports_concurrent_wal_readers_and_memory_fallback() {
        // 1. File-backed WAL AppState with explicit init_read_pool
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("knowstar.db");
        let file_conn = open_db(&db_path).unwrap();
        let now = now_millis();
        file_conn
            .execute(
                "INSERT INTO course (id, title, is_implicit, created_at, updated_at)
                 VALUES ('c_file', 'WAL Course', 0, ?1, ?1)",
                [now],
            )
            .unwrap();

        let http = crate::http_client();
        let file_state = Arc::new(AppState {
            db: Mutex::new(file_conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http.clone())),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(DummySidecar),
            data_dir: dir.path().to_path_buf(),
            resource_dir: None,
            app_version: "0.3.0".to_string(),
        });
        file_state.init_read_pool(&db_path).unwrap();
        assert!(file_state.has_read_pool());

        // Hold writer lock while 4 concurrent readers query through AppState::db_read().
        let _writer = file_state.db.lock().unwrap();
        let barrier = Arc::new(Barrier::new(4));
        let mut handles = Vec::new();
        for _ in 0..4 {
            let st = Arc::clone(&file_state);
            let b = Arc::clone(&barrier);
            handles.push(thread::spawn(move || {
                let conn = st.db_read().unwrap();
                assert!(conn.is_pooled());
                b.wait();
                let title: String = conn
                    .query_row("SELECT title FROM course WHERE id = 'c_file'", [], |r| {
                        r.get(0)
                    })
                    .unwrap();
                assert_eq!(title, "WAL Course");
            }));
        }
        for h in handles {
            h.join().unwrap();
        }
        drop(_writer);
        drop(file_state);

        // 2. :memory: AppState transparently falls back without init_read_pool
        let mem_conn = open_memory().unwrap();
        mem_conn
            .execute(
                "INSERT INTO course (id, title, is_implicit, created_at, updated_at)
                 VALUES ('c_mem2', 'Mem Course', 0, ?1, ?1)",
                [now],
            )
            .unwrap();
        let mem_state = Arc::new(AppState {
            db: Mutex::new(mem_conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(DummySidecar),
            data_dir: dir.path().to_path_buf(),
            resource_dir: None,
            app_version: "0.3.0".to_string(),
        });
        let reader = mem_state.db_read().unwrap();
        assert!(!reader.is_pooled());
        let title: String = reader
            .query_row("SELECT title FROM course WHERE id = 'c_mem2'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(title, "Mem Course");
    }

    #[test]
    fn wal_read_pool_enforces_bound_and_lazy_detects_file_backed_app_state() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("bounded.db");
        let conn = open_db(&db_path).unwrap();
        let now = now_millis();
        conn.execute(
            "INSERT INTO course (id, title, is_implicit, created_at, updated_at)
             VALUES ('c_bnd', 'Bounded Pool Course', 0, ?1, ?1)",
            [now],
        )
        .unwrap();

        // 1. Bounded read pool of size 2 lets 2 readers run concurrently while a 3rd waits until drop.
        let read_pool = Arc::new(DbReadPool::open(&db_path, 2).unwrap());
        assert_eq!(read_pool.max_readers(), 2);
        let r1 = read_pool.acquire().unwrap();
        let r2 = read_pool.acquire().unwrap();
        assert_eq!(read_pool.active_readers(), 2);

        let rp_clone = Arc::clone(&read_pool);
        let acquired = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let acquired_clone = Arc::clone(&acquired);
        let waiter = thread::spawn(move || {
            let r3 = rp_clone.acquire().unwrap();
            acquired_clone.store(true, std::sync::atomic::Ordering::SeqCst);
            let title: String = r3
                .query_row("SELECT title FROM course WHERE id = 'c_bnd'", [], |r| {
                    r.get(0)
                })
                .unwrap();
            assert_eq!(title, "Bounded Pool Course");
        });

        thread::sleep(std::time::Duration::from_millis(30));
        assert!(
            !acquired.load(std::sync::atomic::Ordering::SeqCst),
            "3rd reader must block while 2/2 slots are occupied"
        );
        drop(r1);
        waiter.join().unwrap();
        assert!(acquired.load(std::sync::atomic::Ordering::SeqCst));
        drop(r2);
        assert_eq!(read_pool.active_readers(), 0);
        drop(read_pool);

        // 2. Lazy auto-detection on file-backed AppState without explicit init_read_pool
        let http = crate::http_client();
        let state = Arc::new(AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(DummySidecar),
            data_dir: dir.path().to_path_buf(),
            resource_dir: None,
            app_version: "0.3.0".to_string(),
        });
        assert!(!state.has_read_pool());
        let first_read = state.db_read().unwrap();
        assert!(first_read.is_pooled());
        assert!(state.has_read_pool());
        drop(first_read);
    }
}
