use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use rusqlite::Connection;
use tokio_util::sync::CancellationToken;

use crate::db_pool::{
    self, DbReadGuard, default_read_pool_size, has_state_read_pool, read_for_state,
    register_state_read_pool, state_pool_key, unregister_state_read_pool,
};
use crate::error::{AppError, AppResult};
use crate::llm::gateway::LlmGateway;
use crate::secrets::SecretStore;
use crate::sidecar::SidecarClient;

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
    /// Registers a bounded SQLite WAL read-only connection pool for this `AppState`.
    /// Call once on startup after opening the file-backed database.
    pub fn init_read_pool(&self, db_path: &Path) -> AppResult<()> {
        let key = state_pool_key(&self.streams, &self.tasks);
        register_state_read_pool(key, &self.streams, db_path, default_read_pool_size())
    }

    /// Borrows a concurrent read-only WAL connection for file-backed DBs (never touching
    /// the writer mutex on the hot path), transparently falling back to `self.db.lock()`
    /// for `:memory:` test databases.
    pub fn db_read(&self) -> AppResult<DbReadGuard<'_>> {
        let key = state_pool_key(&self.streams, &self.tasks);
        read_for_state(key, &self.streams, &self.db)
    }

    /// Acquires the exclusive SQLite writer connection lock.
    pub fn db_write(&self) -> AppResult<MutexGuard<'_, Connection>> {
        self.db
            .lock()
            .map_err(|_| AppError::db("DB lock poisoned"))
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
    }
}
