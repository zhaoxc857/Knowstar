use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use futures_util::future::BoxFuture;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{Mutex, Notify, mpsc, oneshot};

use crate::error::{AppError, AppResult};

const DEFAULT_RPC_TIMEOUT: Duration = Duration::from_secs(30);
const LONG_RPC_IDLE_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SidecarInfo {
    pub version: String,
    pub python: String,
    #[serde(default, alias = "models_dir", skip_serializing_if = "Option::is_none")]
    pub models_dir: Option<String>,
    #[serde(default, alias = "bge_m3_ready", skip_serializing_if = "Option::is_none")]
    pub bge_m3_ready: Option<bool>,
    #[serde(default, alias = "rapidocr_ready", skip_serializing_if = "Option::is_none")]
    pub rapidocr_ready: Option<bool>,
    #[serde(default, alias = "reranker_ready", skip_serializing_if = "Option::is_none")]
    pub reranker_ready: Option<bool>,
    #[serde(default, alias = "execution_provider", skip_serializing_if = "Option::is_none")]
    pub execution_provider: Option<String>,
    #[serde(default, alias = "searched_model_paths", skip_serializing_if = "Option::is_none")]
    pub searched_model_paths: Option<Vec<String>>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ModelDownloadResult {
    #[serde(alias = "models_dir")]
    pub models_dir: String,
    pub only: String,
    #[serde(default, alias = "bge_m3_ready")]
    pub bge_m3_ready: bool,
    #[serde(default, alias = "rapidocr_ready")]
    pub rapidocr_ready: bool,
    #[serde(default)]
    pub files: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreparedVisionImage {
    pub data_base64: String,
    pub mime: String,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    #[serde(default)]
    pub downscaled: bool,
}

fn deserialize_rpc_id<'de, D>(deserializer: D) -> Result<u64, D::Error>
where
    D: Deserializer<'de>,
{
    let val = Value::deserialize(deserializer)?;
    parse_rpc_id(&val).ok_or_else(|| serde::de::Error::custom("expected u64 or numeric string id"))
}

fn parse_rpc_id(val: &Value) -> Option<u64> {
    match val {
        Value::Number(n) => n.as_u64(),
        Value::String(s) => s.trim().parse::<u64>().ok(),
        _ => None,
    }
}

fn default_page_one() -> i32 {
    1
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarProgress {
    #[serde(deserialize_with = "deserialize_rpc_id")]
    pub id: u64,
    pub stage: String,
    pub done: u64,
    pub total: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ParseParams {
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ocr: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub render_slides: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slides_out_dir: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub images_out_dir: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title_hint: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocBlock {
    #[serde(rename = "type")]
    pub block_type: String,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default = "default_page_one")]
    pub page: i32,
    #[serde(default)]
    pub bbox: Option<[f64; 4]>,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub image_path: Option<String>,
    #[serde(default)]
    pub slide_image_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocSection {
    pub title: String,
    pub level: i32,
    #[serde(default = "default_page_one")]
    pub page_start: i32,
    #[serde(default = "default_page_one")]
    pub page_end: i32,
    #[serde(default)]
    pub blocks: Vec<DocBlock>,
    #[serde(default)]
    pub children: Vec<DocSection>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocTree {
    pub title: String,
    pub kind: String,
    #[serde(default)]
    pub lang: Option<String>,
    #[serde(default)]
    pub page_count: i32,
    #[serde(default)]
    pub sections: Vec<DocSection>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParseResponse {
    pub doctree: DocTree,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OcrImageInput {
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page: Option<i32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OcrParams {
    pub images: Vec<OcrImageInput>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrBlock {
    pub text: String,
    pub bbox: [f64; 4],
    pub confidence: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrPageResult {
    #[serde(default)]
    pub page: Option<i32>,
    pub text: String,
    #[serde(default)]
    pub blocks: Vec<OcrBlock>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrResponse {
    pub results: Vec<OcrPageResult>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmbedParams {
    pub texts: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub batch_size: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EmbedResponse {
    pub embeddings: Vec<Vec<f32>>,
    pub dim: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RerankParams {
    pub query: String,
    pub documents: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RerankResponse {
    pub scores: Vec<f64>,
    #[serde(default)]
    pub used_model: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportAnkiCard {
    pub front: String,
    pub back: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deck: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportAnkiParams {
    pub title: String,
    pub cards: Vec<ExportAnkiCard>,
    pub output_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportAnkiResponse {
    pub path: String,
    pub card_count: usize,
}

pub trait SidecarClient: Send + Sync {
    fn ping(&self) -> BoxFuture<'_, AppResult<SidecarInfo>>;

    fn parse(
        &self,
        params: ParseParams,
        progress_tx: Option<mpsc::UnboundedSender<SidecarProgress>>,
    ) -> BoxFuture<'_, AppResult<DocTree>>;

    fn ocr(&self, params: OcrParams) -> BoxFuture<'_, AppResult<OcrResponse>>;

    fn embed(&self, params: EmbedParams) -> BoxFuture<'_, AppResult<EmbedResponse>>;

    fn rerank(&self, _params: RerankParams) -> BoxFuture<'_, AppResult<RerankResponse>> {
        Box::pin(async {
            Ok(RerankResponse {
                scores: Vec::new(),
                used_model: false,
            })
        })
    }

    fn export_anki(&self, params: ExportAnkiParams) -> BoxFuture<'_, AppResult<ExportAnkiResponse>>;

    fn embed_cache_epoch(&self) -> u64 {
        0
    }

    fn prepare_vision_image(
        &self,
        _path: String,
        _max_dim: u32,
    ) -> BoxFuture<'_, AppResult<Option<PreparedVisionImage>>> {
        Box::pin(async { Ok(None) })
    }

    fn shutdown(&self) -> BoxFuture<'_, AppResult<()>> {
        Box::pin(async { Ok(()) })
    }

    fn download_models(
        &self,
        _only: Option<String>,
        _force: bool,
        _progress_tx: Option<mpsc::UnboundedSender<SidecarProgress>>,
    ) -> BoxFuture<'_, AppResult<ModelDownloadResult>> {
        Box::pin(async {
            Err(AppError::sidecar_unavailable(
                "download_models is not supported by mock SidecarClient",
            ))
        })
    }
}

#[cfg(windows)]
mod win_job {
    use std::os::windows::io::RawHandle;

    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    };

    pub struct WinJobHandle(HANDLE);

    // Job object kernel handle is safe to move and close from any thread.
    unsafe impl Send for WinJobHandle {}
    unsafe impl Sync for WinJobHandle {}

    impl WinJobHandle {
        pub fn attach_child(raw_handle: RawHandle) -> Result<Self, String> {
            // SAFETY: null security attributes and null name create an anonymous job object.
            let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            if job.is_null() {
                return Err(format!(
                    "CreateJobObjectW failed: {}",
                    std::io::Error::last_os_error()
                ));
            }
            // SAFETY: JOBOBJECT_EXTENDED_LIMIT_INFORMATION is a plain C struct where zeroed is valid.
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let set_ok = unsafe {
                SetInformationJobObject(
                    job,
                    JobObjectExtendedLimitInformation,
                    (&raw const info).cast(),
                    std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                )
            };
            if set_ok == 0 {
                let err = std::io::Error::last_os_error();
                // SAFETY: job is a valid handle returned by CreateJobObjectW.
                unsafe {
                    CloseHandle(job);
                }
                return Err(format!("SetInformationJobObject failed: {err}"));
            }
            // SAFETY: job and raw_handle are valid Windows kernel handles.
            let assign_ok = unsafe { AssignProcessToJobObject(job, raw_handle as HANDLE) };
            if assign_ok == 0 {
                let err = std::io::Error::last_os_error();
                // SAFETY: job is a valid handle returned by CreateJobObjectW.
                unsafe {
                    CloseHandle(job);
                }
                return Err(format!("AssignProcessToJobObject failed: {err}"));
            }
            Ok(Self(job))
        }
    }

    impl Drop for WinJobHandle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: self.0 is an owned Windows Job Object handle.
                unsafe {
                    CloseHandle(self.0);
                }
                self.0 = std::ptr::null_mut();
            }
        }
    }
}

struct SidecarProcess {
    generation: u64,
    stdin: ChildStdin,
    child: Child,
    #[cfg(windows)]
    _job: Option<win_job::WinJobHandle>,
}

struct PendingEntry {
    generation: u64,
    method: String,
    tx: oneshot::Sender<AppResult<Value>>,
    progress_tx: Option<mpsc::UnboundedSender<SidecarProgress>>,
    activity: Arc<Notify>,
}

#[derive(Debug, Deserialize)]
struct RpcResponse {
    id: Option<Value>,
    result: Option<Value>,
    error: Option<RpcError>,
    method: Option<String>,
    params: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct RpcError {
    code: i64,
    message: String,
    #[serde(default)]
    data: Option<Value>,
}

#[cfg(test)]
type CommandBuilder = Box<dyn Fn() -> AppResult<Command> + Send + Sync>;

pub struct SidecarManager {
    #[cfg_attr(debug_assertions, allow(dead_code))]
    resource_dir: Option<PathBuf>,
    #[cfg_attr(debug_assertions, allow(dead_code))]
    data_dir: Option<PathBuf>,
    #[cfg(test)]
    command_builder: Option<CommandBuilder>,
    active: Arc<Mutex<Option<SidecarProcess>>>,
    pending: Arc<Mutex<HashMap<u64, PendingEntry>>>,
    next_id: AtomicU64,
    next_gen: AtomicU64,
    embed_epoch: AtomicU64,
}

fn map_rpc_error(method: &str, err: RpcError) -> AppError {
    let error_code = err
        .data
        .as_ref()
        .and_then(|d| d.get("error_code"))
        .and_then(|v| v.as_str());

    match error_code {
        Some("legacy_format_needs_libreoffice") => {
            return AppError::legacy_format_needs_libreoffice(err.message);
        }
        Some("unsupported_format") => return AppError::unsupported_format(err.message),
        Some("parse_failed") => return AppError::parse_failed(err.message),
        Some("ocr_failed") => return AppError::ocr_failed(err.message),
        Some("embed_failed") => return AppError::embed_failed(err.message),
        Some("file_not_found") => return AppError::file_not_found(&err.message),
        Some("invalid_input") => return AppError::invalid_input(err.message),
        _ => {}
    }

    if err.code == -32010 {
        return AppError::legacy_format_needs_libreoffice(err.message);
    }
    if err.code == -32602 {
        return AppError::invalid_input(err.message);
    }

    let detail = format!("RPC error {}: {}", err.code, err.message);
    match method {
        "parse" => AppError::parse_failed(detail),
        "ocr" => AppError::ocr_failed(detail),
        "embed" => AppError::embed_failed(detail),
        "export_anki" => AppError::export_failed(detail),
        _ => AppError::sidecar_unavailable(detail),
    }
}

fn classify_sidecar_stderr_line(line: &str, in_traceback: &mut bool) -> Option<log::Level> {
    let trimmed_end = line.trim_end_matches(['\r', '\n']);
    let trimmed = trimmed_end.trim();
    if trimmed.is_empty() {
        *in_traceback = false;
        return None;
    }

    if trimmed.contains("Traceback") {
        *in_traceback = true;
        return Some(log::Level::Error);
    }

    if *in_traceback {
        if trimmed_end.starts_with(' ')
            || trimmed_end.starts_with('\t')
            || trimmed.starts_with("During handling of")
            || trimmed.starts_with("The above exception")
        {
            return Some(log::Level::Error);
        }
        if !trimmed.starts_with('[') {
            *in_traceback = false;
            return Some(log::Level::Error);
        }
        *in_traceback = false;
    }

    if trimmed.contains("ERROR") || trimmed.contains("CRITICAL") || trimmed.contains("FATAL") {
        Some(log::Level::Error)
    } else if trimmed.contains("WARNING") || trimmed.contains("WARN") {
        Some(log::Level::Warn)
    } else {
        Some(log::Level::Debug)
    }
}

struct PendingDropGuard<'a> {
    pending: &'a Mutex<HashMap<u64, PendingEntry>>,
    id: u64,
    armed: bool,
}

impl Drop for PendingDropGuard<'_> {
    fn drop(&mut self) {
        if self.armed
            && let Ok(mut guard) = self.pending.try_lock()
        {
            guard.remove(&self.id);
        }
    }
}

impl SidecarManager {
    pub fn new(resource_dir: Option<PathBuf>) -> Self {
        Self::with_dirs(resource_dir, None)
    }

    pub fn with_dirs(resource_dir: Option<PathBuf>, data_dir: Option<PathBuf>) -> Self {
        Self {
            resource_dir,
            data_dir,
            #[cfg(test)]
            command_builder: None,
            active: Arc::new(Mutex::new(None)),
            pending: Arc::new(Mutex::new(HashMap::new())),
            next_id: AtomicU64::new(1),
            next_gen: AtomicU64::new(1),
            embed_epoch: AtomicU64::new(0),
        }
    }

    #[cfg(test)]
    pub fn with_command_builder(builder: CommandBuilder) -> Self {
        Self {
            resource_dir: None,
            data_dir: None,
            command_builder: Some(builder),
            active: Arc::new(Mutex::new(None)),
            pending: Arc::new(Mutex::new(HashMap::new())),
            next_id: AtomicU64::new(1),
            next_gen: AtomicU64::new(1),
            embed_epoch: AtomicU64::new(0),
        }
    }

    pub async fn ping(&self) -> AppResult<SidecarInfo> {
        let val = self.call("ping", Value::Object(Default::default())).await?;
        serde_json::from_value(val).map_err(|e| {
            AppError::sidecar_unavailable(format!("Invalid sidecar ping response: {e}"))
        })
    }

    pub async fn download_models(
        &self,
        only: Option<String>,
        force: bool,
        progress_tx: Option<mpsc::UnboundedSender<SidecarProgress>>,
    ) -> AppResult<ModelDownloadResult> {
        let target_only = only
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "all".to_string());
        if !matches!(target_only.as_str(), "all" | "bge-m3" | "rapidocr") {
            return Err(AppError::invalid_input(format!(
                "Invalid model target '{target_only}': expected 'all', 'bge-m3', or 'rapidocr'"
            )));
        }
        let models_dir = self
            .data_dir
            .as_ref()
            .map(|d| d.join("models").to_string_lossy().to_string());
        let params = serde_json::json!({
            "models_dir": models_dir,
            "only": target_only,
            "force": force,
        });
        let val = self
            .call_with_options("download_models", params, LONG_RPC_IDLE_TIMEOUT, progress_tx)
            .await?;
        self.embed_epoch.fetch_add(1, Ordering::Relaxed);
        serde_json::from_value(val).map_err(|e| {
            AppError::sidecar_unavailable(format!("Invalid sidecar download_models response: {e}"))
        })
    }

    pub async fn call(&self, method: &str, params: Value) -> AppResult<Value> {
        self.call_with_options(method, params, DEFAULT_RPC_TIMEOUT, None)
            .await
    }

    pub async fn call_with_options(
        &self,
        method: &str,
        params: Value,
        idle_timeout: Duration,
        progress_tx: Option<mpsc::UnboundedSender<SidecarProgress>>,
    ) -> AppResult<Value> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let request = serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        let mut line = serde_json::to_string(&request)?;
        line.push('\n');

        let (tx, mut rx) = oneshot::channel();
        let activity = Arc::new(Notify::new());

        let (proc_generation, write_result) = {
            let mut guard = self.active.lock().await;
            if guard.is_none() {
                match self.spawn_locked() {
                    Ok(proc) => *guard = Some(proc),
                    Err(err) => {
                        return Err(err);
                    }
                }
            }

            let proc = guard.as_mut().expect("sidecar process initialized");
            let proc_generation = proc.generation;
            {
                let mut pending = self.pending.lock().await;
                pending.insert(
                    id,
                    PendingEntry {
                        generation: proc_generation,
                        method: method.to_string(),
                        tx,
                        progress_tx,
                        activity: Arc::clone(&activity),
                    },
                );
            }

            let res = match proc.stdin.write_all(line.as_bytes()).await {
                Ok(()) => proc.stdin.flush().await,
                Err(e) => Err(e),
            }
            .map_err(|e| AppError::sidecar_unavailable(format!("Failed writing to sidecar: {e}")));
            (proc_generation, res)
        };

        if let Err(err) = write_result {
            self.reset_process(proc_generation, &err.message).await;
            return Err(err);
        }

        let mut drop_guard = PendingDropGuard {
            pending: &self.pending,
            id,
            armed: true,
        };

        let start = tokio::time::Instant::now();
        let max_total = idle_timeout.saturating_mul(10);

        loop {
            let elapsed = start.elapsed();
            if elapsed >= max_total {
                drop_guard.armed = false;
                let has_other_active = {
                    let mut pending_guard = self.pending.lock().await;
                    pending_guard.remove(&id);
                    pending_guard.retain(|_, e| !e.tx.is_closed());
                    pending_guard
                        .values()
                        .any(|e| e.generation == proc_generation)
                };
                let msg = format!("Sidecar RPC '{method}' exceeded maximum duration");
                if !has_other_active {
                    self.reset_process(proc_generation, &msg).await;
                } else {
                    log::warn!("{msg}; keeping sidecar alive because other RPCs are active");
                }
                return Err(AppError::sidecar_unavailable(msg));
            }
            let step = idle_timeout.min(max_total - elapsed);
            let notified = activity.notified();
            tokio::pin!(notified);
            let timer = tokio::time::sleep(step);
            tokio::pin!(timer);

            tokio::select! {
                biased;
                res = &mut rx => {
                    drop_guard.armed = false;
                    return match res {
                        Ok(inner) => inner,
                        Err(_) => {
                            let msg = "Sidecar closed before responding";
                            self.reset_process(proc_generation, msg).await;
                            Err(AppError::sidecar_unavailable(msg))
                        }
                    };
                }
                _ = &mut notified => {
                    continue;
                }
                _ = &mut timer => {
                    drop_guard.armed = false;
                    let has_other_active = {
                        let mut pending_guard = self.pending.lock().await;
                        pending_guard.remove(&id);
                        pending_guard.retain(|_, e| !e.tx.is_closed());
                        pending_guard
                            .values()
                            .any(|e| e.generation == proc_generation)
                    };
                    let msg = format!("Sidecar RPC '{method}' timed out");
                    if !has_other_active {
                        self.reset_process(proc_generation, &msg).await;
                    } else {
                        log::warn!("{msg}; keeping sidecar alive because other RPCs are active");
                    }
                    return Err(AppError::sidecar_unavailable(msg));
                }
            }
        }
    }

    pub async fn shutdown(&self) -> AppResult<()> {
        let gen_opt = {
            let guard = self.active.lock().await;
            guard.as_ref().map(|p| p.generation)
        };
        let Some(generation) = gen_opt else {
            return Ok(());
        };
        let _ = self
            .call_with_options(
                "shutdown",
                Value::Object(Default::default()),
                Duration::from_secs(2),
                None,
            )
            .await;
        self.reset_process(generation, "Sidecar shutting down").await;
        Ok(())
    }

    async fn reset_process(&self, expected_generation: u64, reason: &str) {
        self.embed_epoch.fetch_add(1, Ordering::Relaxed);
        let removed = {
            let mut guard = self.active.lock().await;
            if guard
                .as_ref()
                .is_some_and(|p| p.generation == expected_generation)
            {
                guard.take()
            } else {
                None
            }
        };
        {
            let mut pending_guard = self.pending.lock().await;
            let matching_ids: Vec<u64> = pending_guard
                .iter()
                .filter(|(_, e)| e.generation == expected_generation)
                .map(|(&id, _)| id)
                .collect();
            for pid in matching_ids {
                if let Some(entry) = pending_guard.remove(&pid) {
                    let _ = entry.tx.send(Err(AppError::sidecar_unavailable(reason)));
                }
            }
        }
        if let Some(mut proc) = removed {
            drop(proc.stdin);
            if tokio::time::timeout(Duration::from_millis(300), proc.child.wait())
                .await
                .is_err()
            {
                let _ = proc.child.kill().await;
            }
        }
    }

    fn spawn_locked(&self) -> AppResult<SidecarProcess> {
        let mut cmd = self.build_command()?;
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env("PYTHONUTF8", "1")
            .env("PYTHONIOENCODING", "utf-8")
            .kill_on_drop(true);

        // Prevent OpenBLAS from pre-committing ~750 MB of unused thread-local buffers
        // when numpy loads on high-core Windows hosts; ONNX Runtime uses its own pool.
        if std::env::var_os("OPENBLAS_NUM_THREADS").is_none() {
            cmd.env("OPENBLAS_NUM_THREADS", "1");
        }

        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = cmd.spawn().map_err(|e| {
            AppError::sidecar_unavailable(format!("Failed to spawn sidecar: {e}"))
        })?;

        #[cfg(windows)]
        let job = match child.raw_handle() {
            Some(raw_handle) => match win_job::WinJobHandle::attach_child(raw_handle) {
                Ok(handle) => Some(handle),
                Err(err) => {
                    log::warn!("Failed to attach sidecar child to Windows Job Object: {err}");
                    None
                }
            },
            None => None,
        };

        let stdin = child.stdin.take().ok_or_else(|| {
            AppError::sidecar_unavailable("Failed to open sidecar stdin")
        })?;
        let stdout = child.stdout.take().ok_or_else(|| {
            AppError::sidecar_unavailable("Failed to open sidecar stdout")
        })?;
        let stderr = child.stderr.take().ok_or_else(|| {
            AppError::sidecar_unavailable("Failed to open sidecar stderr")
        })?;

        let generation = self.next_gen.fetch_add(1, Ordering::Relaxed);
        self.embed_epoch.fetch_add(1, Ordering::Relaxed);
        let active = Arc::clone(&self.active);
        let pending = Arc::clone(&self.pending);

        tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            let mut in_traceback = false;
            while let Ok(Some(line)) = lines.next_line().await {
                if let Some(level) = classify_sidecar_stderr_line(&line, &mut in_traceback) {
                    let redacted = crate::diagnostics::redact_secrets(line.trim_end());
                    match level {
                        log::Level::Error => log::error!("[sidecar stderr] {redacted}"),
                        log::Level::Warn => log::warn!("[sidecar stderr] {redacted}"),
                        log::Level::Info => log::info!("[sidecar stderr] {redacted}"),
                        log::Level::Debug | log::Level::Trace => {
                            log::debug!("[sidecar stderr] {redacted}");
                        }
                    }
                }
            }
        });

        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            loop {
                match lines.next_line().await {
                    Ok(Some(line)) => {
                        let trimmed = line.trim();
                        if trimmed.is_empty() {
                            continue;
                        }
                        match serde_json::from_str::<RpcResponse>(trimmed) {
                            Ok(msg) => {
                                if let Some(id) = msg.id.as_ref().and_then(parse_rpc_id) {
                                    let entry = pending.lock().await.remove(&id);
                                    if let Some(entry) = entry {
                                        if let Some(err) = msg.error {
                                            let app_err = map_rpc_error(&entry.method, err);
                                            let _ = entry.tx.send(Err(app_err));
                                        } else {
                                            let _ = entry
                                                .tx
                                                .send(Ok(msg.result.unwrap_or(Value::Null)));
                                        }
                                    }
                                } else if msg.method.as_deref() == Some("progress")
                                    && let Some(params) = msg.params
                                {
                                    match serde_json::from_value::<SidecarProgress>(params) {
                                        Ok(progress) => {
                                            let (progress_tx, activity) = {
                                                let guard = pending.lock().await;
                                                if let Some(entry) = guard.get(&progress.id) {
                                                    (
                                                        entry.progress_tx.clone(),
                                                        Some(Arc::clone(&entry.activity)),
                                                    )
                                                } else {
                                                    (None, None)
                                                }
                                            };
                                            if let Some(act) = activity {
                                                act.notify_one();
                                            }
                                            if let Some(ptx) = progress_tx {
                                                let _ = ptx.send(progress);
                                            }
                                        }
                                        Err(err) => {
                                            log::debug!("Ignoring malformed progress params: {err}");
                                        }
                                    }
                                }
                            }
                            Err(err) => {
                                log::warn!("Malformed sidecar stdout JSON ({err}): {trimmed}");
                            }
                        }
                    }
                    Ok(None) => {
                        log::warn!("Sidecar stdout EOF; resetting process handle");
                        break;
                    }
                    Err(err) => {
                        log::warn!("Sidecar stdout read error ({err}); resetting process handle");
                        break;
                    }
                }
            }

            {
                let mut guard = active.lock().await;
                if guard.as_ref().is_some_and(|p| p.generation == generation) {
                    *guard = None;
                }
            }
            let mut pending_guard = pending.lock().await;
            let matching_ids: Vec<u64> = pending_guard
                .iter()
                .filter(|(_, e)| e.generation == generation)
                .map(|(&id, _)| id)
                .collect();
            for pid in matching_ids {
                if let Some(entry) = pending_guard.remove(&pid) {
                    let _ = entry.tx.send(Err(AppError::sidecar_unavailable(
                        "Sidecar process exited unexpectedly",
                    )));
                }
            }
        });

        Ok(SidecarProcess {
            generation,
            stdin,
            child,
            #[cfg(windows)]
            _job: job,
        })
    }

    fn build_command(&self) -> AppResult<Command> {
        #[cfg(test)]
        if let Some(builder) = &self.command_builder {
            return builder();
        }

        #[cfg(debug_assertions)]
        {
            let sidecar_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../..")
                .join("sidecar");
            let mut cmd = Command::new("uv");
            cmd.arg("run")
                .arg("--project")
                .arg(&sidecar_dir)
                .arg("python")
                .arg("-m")
                .arg("ks_sidecar")
                .current_dir(&sidecar_dir);
            if std::env::var_os("KNOWSTAR_MODELS_DIR").is_none()
                && let Some(ref data_dir) = self.data_dir
            {
                let data_models = data_dir.join("models");
                if data_models.is_dir() && !sidecar_dir.join("models").is_dir() {
                    cmd.env("KNOWSTAR_MODELS_DIR", &data_models);
                }
            }
            Ok(cmd)
        }

        #[cfg(not(debug_assertions))]
        {
            let res_dir = self.resource_dir.as_ref().ok_or_else(|| {
                AppError::sidecar_unavailable("Application resource directory unavailable")
            })?;
            let bin_name = if cfg!(windows) {
                "ks-sidecar.exe"
            } else {
                "ks-sidecar"
            };
            let direct = res_dir.join("sidecar").join(bin_name);
            let nested = res_dir.join("sidecar").join("ks-sidecar").join(bin_name);
            let exe = if direct.is_file() {
                direct
            } else if nested.is_file() {
                nested
            } else {
                return Err(AppError::sidecar_unavailable(format!(
                    "Bundled sidecar executable not found under {}",
                    res_dir.join("sidecar").display()
                )));
            };
            let mut cmd = Command::new(&exe);
            if let Some(parent) = exe.parent() {
                cmd.current_dir(parent);
            }
            let has_override = std::env::var_os("KNOWSTAR_MODELS_DIR").is_some();
            let exe_models = exe.parent().map(|p| p.join("models"));
            let parent_models = exe.parent().and_then(|p| p.parent()).map(|p| p.join("models"));
            let data_models = self.data_dir.as_ref().map(|d| d.join("models"));
            let exe_models_ok = exe_models.as_ref().is_some_and(|p| p.is_dir());
            let parent_models_ok = parent_models.as_ref().is_some_and(|p| p.is_dir());
            let data_models_ok = data_models.as_ref().is_some_and(|p| p.is_dir());

            if !has_override && !exe_models_ok && !parent_models_ok {
                if let Some(ref dm) = data_models {
                    cmd.env("KNOWSTAR_MODELS_DIR", dm);
                }
                if !data_models_ok {
                    let searched: Vec<String> = [exe_models, parent_models, data_models]
                        .into_iter()
                        .flatten()
                        .map(|p| p.display().to_string())
                        .collect();
                    log::warn!(
                        "Sidecar models directory not yet present in release paths ({}); models can be downloaded into data_dir/models in Settings",
                        searched.join(", ")
                    );
                }
            }
            Ok(cmd)
        }
    }
}

impl Drop for SidecarManager {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.active.try_lock()
            && let Some(mut proc) = guard.take()
        {
            let _ = proc.child.start_kill();
        }
    }
}

impl SidecarClient for SidecarManager {
    fn ping(&self) -> BoxFuture<'_, AppResult<SidecarInfo>> {
        Box::pin(async move { SidecarManager::ping(self).await })
    }

    fn shutdown(&self) -> BoxFuture<'_, AppResult<()>> {
        Box::pin(async move { SidecarManager::shutdown(self).await })
    }

    fn download_models(
        &self,
        only: Option<String>,
        force: bool,
        progress_tx: Option<mpsc::UnboundedSender<SidecarProgress>>,
    ) -> BoxFuture<'_, AppResult<ModelDownloadResult>> {
        Box::pin(async move { SidecarManager::download_models(self, only, force, progress_tx).await })
    }

    fn parse(
        &self,
        params: ParseParams,
        progress_tx: Option<mpsc::UnboundedSender<SidecarProgress>>,
    ) -> BoxFuture<'_, AppResult<DocTree>> {
        Box::pin(async move {
            let val = serde_json::to_value(params)?;
            let res = self
                .call_with_options("parse", val, LONG_RPC_IDLE_TIMEOUT, progress_tx)
                .await?;
            let parsed: ParseResponse = serde_json::from_value(res).map_err(|e| {
                AppError::parse_failed(format!("Invalid sidecar parse response: {e}"))
            })?;
            Ok(parsed.doctree)
        })
    }

    fn ocr(&self, params: OcrParams) -> BoxFuture<'_, AppResult<OcrResponse>> {
        Box::pin(async move {
            let val = serde_json::to_value(params)?;
            let res = self
                .call_with_options("ocr", val, LONG_RPC_IDLE_TIMEOUT, None)
                .await?;
            serde_json::from_value(res)
                .map_err(|e| AppError::ocr_failed(format!("Invalid sidecar ocr response: {e}")))
        })
    }

    fn embed(&self, params: EmbedParams) -> BoxFuture<'_, AppResult<EmbedResponse>> {
        Box::pin(async move {
            let val = serde_json::to_value(params)?;
            let res = self
                .call_with_options("embed", val, LONG_RPC_IDLE_TIMEOUT, None)
                .await?;
            serde_json::from_value(res)
                .map_err(|e| AppError::embed_failed(format!("Invalid sidecar embed response: {e}")))
        })
    }

    fn rerank(&self, params: RerankParams) -> BoxFuture<'_, AppResult<RerankResponse>> {
        Box::pin(async move {
            let val = serde_json::to_value(params)?;
            let res = self
                .call_with_options("rerank", val, Duration::from_secs(60), None)
                .await?;
            serde_json::from_value(res).map_err(|e| {
                AppError::sidecar_unavailable(format!("Invalid sidecar rerank response: {e}"))
            })
        })
    }

    fn export_anki(&self, params: ExportAnkiParams) -> BoxFuture<'_, AppResult<ExportAnkiResponse>> {
        Box::pin(async move {
            let val = serde_json::to_value(params)?;
            let res = self
                .call_with_options("export_anki", val, LONG_RPC_IDLE_TIMEOUT, None)
                .await?;
            serde_json::from_value(res).map_err(|e| {
                AppError::export_failed(format!("Invalid sidecar export_anki response: {e}"))
            })
        })
    }

    fn embed_cache_epoch(&self) -> u64 {
        self.embed_epoch.load(Ordering::Relaxed)
    }

    fn prepare_vision_image(
        &self,
        path: String,
        max_dim: u32,
    ) -> BoxFuture<'_, AppResult<Option<PreparedVisionImage>>> {
        Box::pin(async move {
            let val = serde_json::json!({
                "path": path,
                "max_dim": max_dim,
            });
            let res = self.call("prepare_image", val).await?;
            let parsed: PreparedVisionImage = serde_json::from_value(res).map_err(|e| {
                AppError::sidecar_unavailable(format!("Invalid sidecar prepare_image response: {e}"))
            })?;
            Ok(Some(parsed))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn python_executable() -> &'static str {
        #[cfg(windows)]
        {
            "python"
        }
        #[cfg(not(windows))]
        {
            "python3"
        }
    }

    fn python_script_command(script: &str) -> Command {
        let mut cmd = Command::new(python_executable());
        cmd.arg("-u").arg("-c").arg(script);
        cmd
    }

    #[tokio::test]
    async fn progress_notifications_reset_timeout_and_forward_events() {
        let script = r#"
import sys, json, time
for line in sys.stdin:
    req = json.loads(line)
    rid = req["id"]
    if req["method"] == "ping":
        print(json.dumps({"jsonrpc":"2.0","id":rid,"result":{"version":"0.1.0","python":"3.12"}}), flush=True)
        continue
    # Emit string-encoded progress id and numeric progress id across idle boundary
    for i, raw_id in enumerate([str(rid), rid, str(rid)], start=1):
        time.sleep(0.15)
        print(json.dumps({"jsonrpc":"2.0","method":"progress","params":{"id":raw_id,"stage":"ocr","done":i,"total":3}}), flush=True)
    time.sleep(0.15)
    print(json.dumps({"jsonrpc":"2.0","id":rid,"result":{"doctree":{"title":"Test","kind":"pdf","lang":"en","page_count":3,"sections":[],"warnings":[]}}}), flush=True)
"#;
        let script_owned = script.to_string();
        let mgr = SidecarManager::with_command_builder(Box::new(move || {
            Ok(python_script_command(&script_owned))
        }));

        // Warm up the persistent sidecar process so cold Python startup does not skew idle timeout
        let info = mgr.ping().await.unwrap();
        assert_eq!(info.version, "0.1.0");

        let (ptx, mut prx) = mpsc::unbounded_channel();
        // Total runtime ~600ms exceeds idle_timeout=350ms, so only progress reset keeps it alive
        let val = mgr
            .call_with_options(
                "parse",
                serde_json::json!({"path": "a.pdf"}),
                Duration::from_millis(350),
                Some(ptx),
            )
            .await
            .expect("progress notifications should reset idle timeout");

        let parsed: ParseResponse = serde_json::from_value(val).unwrap();
        assert_eq!(parsed.doctree.title, "Test");

        let p1 = prx.recv().await.unwrap();
        let p2 = prx.recv().await.unwrap();
        let p3 = prx.recv().await.unwrap();
        assert_eq!(p1.stage, "ocr");
        assert_eq!(p1.done, 1);
        assert_eq!(p2.done, 2);
        assert_eq!(p3.done, 3);
        assert_eq!(p1.id, p2.id);
        assert_eq!(p2.id, p3.id);
    }

    #[tokio::test]
    async fn rpc_error_maps_legacy_libreoffice_and_timeout_triggers() {
        let script = r#"
import sys, json, time
for line in sys.stdin:
    req = json.loads(line)
    rid = req["id"]
    method = req["method"]
    if method == "parse":
        print(json.dumps({
            "jsonrpc": "2.0",
            "id": str(rid),
            "error": {
                "code": -32010,
                "message": "LibreOffice is required for .ppt/.doc",
                "data": {"error_code": "legacy_format_needs_libreoffice"}
            }
        }), flush=True)
    else:
        time.sleep(0.5)
"#;
        let script_owned = script.to_string();
        let mgr = SidecarManager::with_command_builder(Box::new(move || {
            Ok(python_script_command(&script_owned))
        }));

        let err = mgr
            .parse(
                ParseParams {
                    path: "old.ppt".to_string(),
                    ..Default::default()
                },
                None,
            )
            .await
            .unwrap_err();
        assert_eq!(err.code, "legacy_format_needs_libreoffice");
        assert!(err.message.contains("LibreOffice"));

        let timeout_err = mgr
            .call_with_options(
                "slow",
                serde_json::json!({}),
                Duration::from_millis(80),
                None,
            )
            .await
            .unwrap_err();
        assert_eq!(timeout_err.code, "sidecar_unavailable");
        assert!(timeout_err.message.contains("timed out"));
    }

    #[tokio::test]
    async fn timeout_kills_hung_process_and_respawns_for_subsequent_calls() {
        use std::sync::atomic::AtomicUsize;

        let script = r#"
import sys, json, time
for line in sys.stdin:
    req = json.loads(line)
    rid = req["id"]
    if req["method"] == "ping":
        print(json.dumps({"jsonrpc":"2.0","id":rid,"result":{"version":"0.1.0","python":"3.12"}}), flush=True)
    elif req["method"] == "hang":
        time.sleep(5)
"#;
        let script_owned = script.to_string();
        let spawn_count = Arc::new(AtomicUsize::new(0));
        let spawn_count_cb = Arc::clone(&spawn_count);
        let mgr = SidecarManager::with_command_builder(Box::new(move || {
            spawn_count_cb.fetch_add(1, Ordering::SeqCst);
            Ok(python_script_command(&script_owned))
        }));

        let info1 = mgr.ping().await.unwrap();
        assert_eq!(info1.version, "0.1.0");
        assert_eq!(spawn_count.load(Ordering::SeqCst), 1);

        let err = mgr
            .call_with_options(
                "hang",
                serde_json::json!({}),
                Duration::from_millis(80),
                None,
            )
            .await
            .unwrap_err();
        assert_eq!(err.code, "sidecar_unavailable");
        assert!(err.message.contains("timed out"));

        let info2 = mgr.ping().await.unwrap();
        assert_eq!(info2.version, "0.1.0");
        assert_eq!(spawn_count.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn shutdown_when_idle_does_not_spawn_and_stops_active_process() {
        use std::sync::atomic::AtomicUsize;

        let script = r#"
import sys, json
for line in sys.stdin:
    req = json.loads(line)
    rid = req["id"]
    if req["method"] == "ping":
        print(json.dumps({"jsonrpc":"2.0","id":rid,"result":{"version":"0.1.0","python":"3.12"}}), flush=True)
    elif req["method"] == "shutdown":
        print(json.dumps({"jsonrpc":"2.0","id":rid,"result":{"ok":True}}), flush=True)
        break
"#;
        let script_owned = script.to_string();
        let spawn_count = Arc::new(AtomicUsize::new(0));
        let spawn_count_cb = Arc::clone(&spawn_count);
        let mgr = SidecarManager::with_command_builder(Box::new(move || {
            spawn_count_cb.fetch_add(1, Ordering::SeqCst);
            Ok(python_script_command(&script_owned))
        }));

        mgr.shutdown().await.unwrap();
        assert_eq!(spawn_count.load(Ordering::SeqCst), 0);

        mgr.ping().await.unwrap();
        assert_eq!(spawn_count.load(Ordering::SeqCst), 1);

        mgr.shutdown().await.unwrap();
        mgr.ping().await.unwrap();
        assert_eq!(spawn_count.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn ping_timeout_does_not_kill_active_long_rpc() {
        use std::sync::atomic::AtomicUsize;

        let script = r#"
import sys, json, time, threading
lock = threading.Lock()
def handle(req):
    rid = req["id"]
    m = req["method"]
    if m == "parse":
        with lock:
            print(json.dumps({"jsonrpc":"2.0","method":"progress","params":{"id":rid,"stage":"parse","done":0,"total":1}}), flush=True)
        time.sleep(0.40)
        res = {"doctree":{"title":"LongDoc","kind":"pdf","lang":"en","page_count":1,"sections":[],"warnings":[]}}
    else:
        time.sleep(0.40)
        res = {"version":"0.1.0","python":"3.12"}
    with lock:
        print(json.dumps({"jsonrpc":"2.0","id":rid,"result":res}), flush=True)

for line in sys.stdin:
    req = json.loads(line)
    threading.Thread(target=handle, args=(req,), daemon=True).start()
"#;
        let script_owned = script.to_string();
        let spawn_count = Arc::new(AtomicUsize::new(0));
        let spawn_count_cb = Arc::clone(&spawn_count);
        let mgr = Arc::new(SidecarManager::with_command_builder(Box::new(move || {
            spawn_count_cb.fetch_add(1, Ordering::SeqCst);
            Ok(python_script_command(&script_owned))
        })));

        let (ptx, mut prx) = mpsc::unbounded_channel();
        let mgr_parse = Arc::clone(&mgr);
        let parse_fut = tokio::spawn(async move {
            mgr_parse
                .call_with_options(
                    "parse",
                    serde_json::json!({"path": "slow.pdf"}),
                    Duration::from_secs(15),
                    Some(ptx),
                )
                .await
        });

        // Wait until the Python child process has started and confirmed it is actively inside `parse`.
        let started = tokio::time::timeout(Duration::from_secs(10), prx.recv())
            .await
            .expect("parse progress handshake timed out")
            .expect("parse progress channel closed unexpectedly");
        assert_eq!(started.stage, "parse");

        let ping_err = mgr
            .call_with_options("ping", serde_json::json!({}), Duration::from_millis(60), None)
            .await
            .unwrap_err();
        assert_eq!(ping_err.code, "sidecar_unavailable");
        assert!(ping_err.message.contains("timed out"));

        let parse_val = parse_fut.await.unwrap().expect("active parse should survive ping timeout");
        let parsed: ParseResponse = serde_json::from_value(parse_val).unwrap();
        assert_eq!(parsed.doctree.title, "LongDoc");
        assert_eq!(spawn_count.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn short_non_ping_rpc_timeout_does_not_kill_active_long_parse() {
        use std::sync::atomic::AtomicUsize;

        let script = r#"
import sys, json, time, threading
lock = threading.Lock()
def handle(req):
    rid = req["id"]
    m = req["method"]
    if m == "prepare_image":
        time.sleep(0.45)
        return
    with lock:
        print(json.dumps({"jsonrpc":"2.0","method":"progress","params":{"id":rid,"stage":"parse","done":0,"total":50}}), flush=True)
    time.sleep(0.40)
    res = {"doctree":{"title":"50PageAcademicPdf","kind":"pdf","lang":"en","page_count":50,"sections":[],"warnings":[]}}
    with lock:
        print(json.dumps({"jsonrpc":"2.0","id":rid,"result":res}), flush=True)

for line in sys.stdin:
    req = json.loads(line)
    threading.Thread(target=handle, args=(req,), daemon=True).start()
"#;
        let script_owned = script.to_string();
        let spawn_count = Arc::new(AtomicUsize::new(0));
        let spawn_count_cb = Arc::clone(&spawn_count);
        let mgr = Arc::new(SidecarManager::with_command_builder(Box::new(move || {
            spawn_count_cb.fetch_add(1, Ordering::SeqCst);
            Ok(python_script_command(&script_owned))
        })));

        let (ptx, mut prx) = mpsc::unbounded_channel();
        let mgr_parse = Arc::clone(&mgr);
        let parse_fut = tokio::spawn(async move {
            mgr_parse
                .call_with_options(
                    "parse",
                    serde_json::json!({"path": "50pages.pdf"}),
                    Duration::from_secs(15),
                    Some(ptx),
                )
                .await
        });

        let started = tokio::time::timeout(Duration::from_secs(10), prx.recv())
            .await
            .expect("parse progress handshake timed out")
            .expect("parse progress channel closed unexpectedly");
        assert_eq!(started.stage, "parse");

        let prep_err = mgr
            .call_with_options(
                "prepare_image",
                serde_json::json!({"path": "huge.png", "max_dim": 1280}),
                Duration::from_millis(60),
                None,
            )
            .await
            .unwrap_err();
        assert_eq!(prep_err.code, "sidecar_unavailable");
        assert!(prep_err.message.contains("timed out"));

        let parse_val = parse_fut
            .await
            .unwrap()
            .expect("active 50-page parse must survive prepare_image timeout");
        let parsed: ParseResponse = serde_json::from_value(parse_val).unwrap();
        assert_eq!(parsed.doctree.title, "50PageAcademicPdf");
        assert_eq!(spawn_count.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn map_rpc_error_maps_invalid_input_and_stderr_classifier_grades_lines() {
        let structured = map_rpc_error(
            "export_anki",
            RpcError {
                code: -32602,
                message: "cards must not be empty".to_string(),
                data: Some(serde_json::json!({"error_code": "invalid_input"})),
            },
        );
        assert_eq!(structured.code, "invalid_input");

        let bare_invalid_params = map_rpc_error(
            "embed",
            RpcError {
                code: -32602,
                message: "batch_size must be positive".to_string(),
                data: None,
            },
        );
        assert_eq!(bare_invalid_params.code, "invalid_input");

        let mut in_tb = false;
        assert_eq!(
            classify_sidecar_stderr_line("[ks-sidecar] WARNING OCR fallback", &mut in_tb),
            Some(log::Level::Warn)
        );
        assert_eq!(
            classify_sidecar_stderr_line("[ks-sidecar] ERROR Unhandled exception", &mut in_tb),
            Some(log::Level::Error)
        );
        assert_eq!(
            classify_sidecar_stderr_line("Traceback (most recent call last):", &mut in_tb),
            Some(log::Level::Error)
        );
        assert!(in_tb);
        assert_eq!(
            classify_sidecar_stderr_line("  File \"parsers.py\", line 42, in parse", &mut in_tb),
            Some(log::Level::Error)
        );
        assert_eq!(
            classify_sidecar_stderr_line("RuntimeError: model failed", &mut in_tb),
            Some(log::Level::Error)
        );
        assert!(!in_tb);
        assert_eq!(
            classify_sidecar_stderr_line("[ks-sidecar] INFO ready", &mut in_tb),
            Some(log::Level::Debug)
        );
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn windows_job_object_kills_grandchild_on_drop() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("grandchild.pid");
        let pid_file_str = pid_file.to_string_lossy().replace('\\', "\\\\");
        let script = format!(
            r#"
import subprocess, sys, json, time
child = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(30)"])
with open(r"{pid_file_str}", "w", encoding="utf-8") as f:
    f.write(str(child.pid))
for line in sys.stdin:
    req = json.loads(line)
    print(json.dumps({{"jsonrpc":"2.0","id":req["id"],"result":{{"version":"0.1.0","python":"3.12"}}}}), flush=True)
"#
        );
        let mgr = SidecarManager::with_command_builder(Box::new(move || {
            Ok(python_script_command(&script))
        }));
        mgr.ping().await.unwrap();

        let grandchild_pid: u32 = std::fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        drop(mgr);

        // Give Windows a brief moment to reap the job object's processes.
        let mut alive = true;
        for _ in 0..20 {
            let out = std::process::Command::new("tasklist")
                .args(["/NH", "/FO", "CSV", "/FI", &format!("PID eq {grandchild_pid}")])
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&out.stdout);
            if !stdout.contains(&format!("\"{grandchild_pid}\"")) {
                alive = false;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(!alive, "Grandchild PID {grandchild_pid} survived Job Object close");
    }

    #[tokio::test]
    async fn ping_parses_execution_provider_and_rerank_rpc_roundtrips() {
        let script = r#"
import sys, json
for line in sys.stdin:
    req = json.loads(line)
    rid = req["id"]
    m = req["method"]
    if m == "ping":
        res = {
            "version": "0.1.0",
            "python": "3.12",
            "execution_provider": "DmlExecutionProvider",
            "reranker_ready": True
        }
        print(json.dumps({"jsonrpc": "2.0", "id": rid, "result": res}), flush=True)
    elif m == "rerank":
        docs = req["params"]["documents"]
        scores = [0.95 if "eigen" in d else 0.12 for d in docs]
        print(json.dumps({"jsonrpc": "2.0", "id": rid, "result": {"scores": scores, "used_model": True}}), flush=True)
"#;
        let script_owned = script.to_string();
        let mgr = SidecarManager::with_command_builder(Box::new(move || {
            Ok(python_script_command(&script_owned))
        }));

        let info = mgr.ping().await.unwrap();
        assert_eq!(info.execution_provider.as_deref(), Some("DmlExecutionProvider"));
        assert_eq!(info.reranker_ready, Some(true));

        let rr = SidecarClient::rerank(
            &mgr,
            RerankParams {
                query: "eigenvalue".to_string(),
                documents: vec!["unrelated".to_string(), "eigenvalue proof".to_string()],
            },
        )
        .await
        .unwrap();
        assert!(rr.used_model);
        assert_eq!(rr.scores, vec![0.12, 0.95]);
    }
}
