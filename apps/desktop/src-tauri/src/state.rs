use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use rusqlite::Connection;
use tokio_util::sync::CancellationToken;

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
