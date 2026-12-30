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

mod process;
use process::{PendingDropGuard, ProcessState, WritePhase};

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
    pub ocr_staging_dir: Option<String>,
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
    #[serde(default)]
    pub pending_ocr_pages: Vec<crate::ocr::PendingOcrPage>,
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

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ReviewRender {
    #[default]
    Page,
    Detail,
}

impl ReviewRender {
    pub(crate) fn renderer(self) -> &'static str {
        match self {
            Self::Page => "pdf-page-v1",
            Self::Detail => "pdf-detail-v1",
        }
    }

    pub(crate) fn image_count(self) -> usize {
        match self {
            Self::Page => 1,
            Self::Detail => 5,
        }
    }

    fn decode(self, response: &serde_json::Value) -> AppResult<Vec<Vec<u8>>> {
        use base64::Engine;
        use base64::engine::general_purpose::STANDARD;
        let invalid = || AppError::parse_failed("Invalid rendered PDF page");
        let tiles: &[serde_json::Value] = match (self, response.get("tiles")) {
            (Self::Page, None) => &[],
            (Self::Detail, Some(serde_json::Value::Array(t)))
                if t.len() + 1 == self.image_count() =>
            {
                t
            }
            _ => return Err(invalid()),
        };
        let mut remaining = 16_usize * 1024 * 1024;
        std::iter::once(&response["png"])
            .chain(tiles)
            .map(|image| {
                let uri = image.as_str().ok_or_else(invalid)?;
                remaining = remaining.checked_sub(uri.len()).ok_or_else(invalid)?;
                let bytes = STANDARD.decode(uri).map_err(|_| invalid())?;
                crate::parsers::source_manifest::bitmap_mime(&bytes, "png")?;
                Ok(bytes)
            })
            .collect()
    }
}

pub trait SidecarClient: Send + Sync {
    fn ping(&self) -> BoxFuture<'_, AppResult<SidecarInfo>>;

    fn parse(
        &self,
        params: ParseParams,
        progress_tx: Option<mpsc::UnboundedSender<SidecarProgress>>,
    ) -> BoxFuture<'_, AppResult<DocTree>>;

    fn parse_with_pending_ocr(
        &self,
        params: ParseParams,
        progress_tx: Option<mpsc::UnboundedSender<SidecarProgress>>,
    ) -> BoxFuture<'_, AppResult<ParseResponse>> {
        Box::pin(async move {
            let doctree = self.parse(params, progress_tx).await?;
            Ok(ParseResponse {
                doctree,
                pending_ocr_pages: Vec::new(),
            })
        })
    }

    fn render_review_page(
        &self,
        _path: PathBuf,
        _sha256: String,
        _page: i32,
        _pages: i32,
        _mode: ReviewRender,
    ) -> BoxFuture<'_, AppResult<Vec<Vec<u8>>>> {
        Box::pin(async { Err(AppError::parse_failed("PDF rendering is unavailable")) })
    }

    fn lexical_only(&self) -> bool {
        false
    }

    fn embed(&self, params: EmbedParams) -> BoxFuture<'_, AppResult<EmbedResponse>>;

    fn embed_cache_epoch(&self) -> u64 {
        0
    }

    fn shutdown(&self) -> BoxFuture<'_, AppResult<()>> {
        Box::pin(async { Ok(()) })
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
    stdin: Arc<Mutex<ChildStdin>>,
    child: Child,
    pending: HashMap<u64, PendingEntry>,
    retire_when_idle: bool,
    #[cfg(windows)]
    _job: Option<win_job::WinJobHandle>,
}

struct PendingEntry {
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
    resource_dir: Option<PathBuf>,
    data_dir: Option<PathBuf>,
    #[cfg(test)]
    command_builder: Option<CommandBuilder>,
    state: Arc<ProcessState>,
    next_id: AtomicU64,
    next_gen: AtomicU64,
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
            state: Arc::default(),
            next_id: AtomicU64::new(1),
            next_gen: AtomicU64::new(1),
        }
    }

    #[cfg(test)]
    pub fn with_command_builder(builder: CommandBuilder) -> Self {
        Self {
            command_builder: Some(builder),
            ..Self::new(None)
        }
    }

    pub async fn ping(&self) -> AppResult<SidecarInfo> {
        let val = self.call("ping", Value::Object(Default::default())).await?;
        serde_json::from_value(val).map_err(|e| {
            AppError::sidecar_unavailable(format!("Invalid sidecar ping response: {e}"))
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

        let (generation, stdin) = {
            let mut slot = self.state.lock();
            if slot.active.is_none() {
                slot.active = Some(self.spawn_locked()?);
                slot.embed_epoch = slot.embed_epoch.wrapping_add(1);
            }
            let process = slot.active.as_mut().expect("sidecar initialized");
            process.pending.insert(
                id,
                PendingEntry {
                    method: method.to_string(),
                    tx,
                    progress_tx,
                    activity: Arc::clone(&activity),
                },
            );
            (process.generation, Arc::clone(&process.stdin))
        };

        // Declare the writer first so cancellation retires a partial frame
        // before the next writer can acquire the same pipe.
        let mut writer;
        let mut guard = PendingDropGuard {
            state: &self.state,
            generation,
            id,
            phase: WritePhase::Queued,
        };
        let start = tokio::time::Instant::now();
        let write_timeout = || {
            AppError::sidecar_unavailable(format!("Sidecar RPC '{method}' timed out writing"))
        };
        writer = tokio::time::timeout(idle_timeout, stdin.lock())
            .await
            .map_err(|_| write_timeout())?;
        if self.state.lock().current(generation).is_none() {
            return Err(AppError::sidecar_unavailable("Sidecar stopped before writing"));
        }
        guard.phase = WritePhase::Writing;
        tokio::time::timeout(idle_timeout.saturating_sub(start.elapsed()), async {
            writer.write_all(line.as_bytes()).await?;
            writer.flush().await
        })
        .await
        .map_err(|_| write_timeout())?
        .map_err(|e| AppError::sidecar_unavailable(format!("Failed writing to sidecar: {e}")))?;
        guard.phase = WritePhase::Sent;
        drop(writer);

        let max_total = idle_timeout.saturating_mul(10);
        loop {
            let remaining = max_total.saturating_sub(start.elapsed());
            if remaining.is_zero() {
                return Err(AppError::sidecar_unavailable(format!(
                    "Sidecar RPC '{method}' exceeded maximum duration"
                )));
            }
            tokio::select! {
                biased;
                res = &mut rx => {
                    return res.unwrap_or_else(|_| {
                        Err(AppError::sidecar_unavailable("Sidecar closed before responding"))
                    });
                }
                _ = activity.notified() => continue,
                _ = tokio::time::sleep(idle_timeout.min(remaining)) => {
                    return Err(AppError::sidecar_unavailable(format!(
                        "Sidecar RPC '{method}' timed out"
                    )));
                }
            }
        }
    }

    pub async fn shutdown(&self) -> AppResult<()> {
        // Take exactly the current generation. A concurrent restart must not
        // receive an old shutdown request, and idle shutdown must never spawn.
        let Some(mut process) = self.state.lock().detach("Sidecar shutting down") else {
            return Ok(());
        };
        if let Ok(mut stdin) = process.stdin.try_lock() {
            let _ = tokio::time::timeout(Duration::from_secs(2), async {
                stdin
                    .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":0,\"method\":\"shutdown\"}\n")
                    .await?;
                stdin.flush().await?;
                process.child.wait().await
            })
            .await;
        }
        Ok(())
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
        // Reader tasks must not keep the manager (and its child) alive.
        let state = Arc::downgrade(&self.state);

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
                                    let entry = state.upgrade().and_then(|state| {
                                        state.lock().current(generation)?.pending.remove(&id)
                                    });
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
                                            if let Some(state) = state.upgrade()
                                                && let Some(process) = state.lock().current(generation)
                                                && let Some(entry) = process.pending.get(&progress.id)
                                            {
                                                entry.activity.notify_one();
                                                if let Some(tx) = &entry.progress_tx {
                                                    let _ = tx.send(progress);
                                                }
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

            if let Some(state) = state.upgrade() {
                let mut slot = state.lock();
                if slot.current(generation).is_some() {
                    slot.detach("Sidecar process exited unexpectedly");
                }
            }
        });

        Ok(SidecarProcess {
            generation,
            stdin: Arc::new(Mutex::new(stdin)),
            child,
            pending: HashMap::new(),
            retire_when_idle: false,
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
        let mut cmd = {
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
            cmd
        };

        #[cfg(not(debug_assertions))]
        let mut cmd = {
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
            cmd
        };

        if let Some(dir) = crate::binaries::models::runtime_models_dir(
            self.data_dir.as_deref(),
            self.resource_dir.as_deref(),
        ) {
            cmd.env("KNOWSTAR_MODELS_DIR", dir);
        }
        Ok(cmd)
    }
}


impl SidecarClient for SidecarManager {
    fn ping(&self) -> BoxFuture<'_, AppResult<SidecarInfo>> {
        Box::pin(async move { SidecarManager::ping(self).await })
    }

    fn shutdown(&self) -> BoxFuture<'_, AppResult<()>> {
        Box::pin(async move { SidecarManager::shutdown(self).await })
    }

    fn parse(
        &self,
        params: ParseParams,
        progress_tx: Option<mpsc::UnboundedSender<SidecarProgress>>,
    ) -> BoxFuture<'_, AppResult<DocTree>> {
        Box::pin(async move {
            let parsed = self.parse_with_pending_ocr(params, progress_tx).await?;
            Ok(parsed.doctree)
        })
    }

    fn parse_with_pending_ocr(
        &self,
        params: ParseParams,
        progress_tx: Option<mpsc::UnboundedSender<SidecarProgress>>,
    ) -> BoxFuture<'_, AppResult<ParseResponse>> {
        Box::pin(async move {
            let val = serde_json::to_value(params)?;
            let res = self
                .call_with_options("parse", val, LONG_RPC_IDLE_TIMEOUT, progress_tx)
                .await?;
            serde_json::from_value(res)
                .map_err(|e| AppError::parse_failed(format!("Invalid sidecar parse response: {e}")))
        })
    }

    fn render_review_page(
        &self,
        path: PathBuf,
        sha256: String,
        page: i32,
        pages: i32,
        mode: ReviewRender,
    ) -> BoxFuture<'_, AppResult<Vec<Vec<u8>>>> {
        Box::pin(async move {
            let params = serde_json::json!({
                "path":path, "sha256":sha256, "page":page, "pages":pages,
                "renderer":mode.renderer(),
            });
            // Rasterization is local, idempotent and precedes the provider send.
            // A broken worker or transient read can recover once. Never re-send
            // inference, retry a rejected file, or reuse unverified output.
            let response = match self.call("render_review_page", params.clone()).await {
                Err(err) if err.code == "sidecar_unavailable" => {
                    self.call("render_review_page", params).await?
                }
                other => other?,
            };
            if response["page"] != page || response["sha256"] != sha256 {
                return Err(AppError::parse_failed("Mismatched rendered PDF page"));
            }
            mode.decode(&response)
        })
    }

    fn lexical_only(&self) -> bool {
        std::env::var("KNOWSTAR_LEXICAL_ONLY").as_deref() == Ok("1")
    }

    fn embed(&self, params: EmbedParams) -> BoxFuture<'_, AppResult<EmbedResponse>> {
        Box::pin(async move {
            if self.lexical_only() {
                return Err(AppError::embed_failed("Lexical search only"));
            }
            let val = serde_json::to_value(params)?;
            let res = self
                .call_with_options("embed", val, LONG_RPC_IDLE_TIMEOUT, None)
                .await?;
            serde_json::from_value(res)
                .map_err(|e| AppError::embed_failed(format!("Invalid sidecar embed response: {e}")))
        })
    }

    fn embed_cache_epoch(&self) -> u64 {
        self.state.lock().embed_epoch
    }
}

pub(crate) fn read_source_manifest(
    root: &std::path::Path,
) -> AppResult<crate::parsers::source_manifest::SourceManifest> {
    crate::parsers::source_manifest::SourceManifest::read(root)
}

#[cfg(test)]
mod lifecycle_tests;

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

    pub(super) fn python_script_command(script: &str) -> Command {
        let mut cmd = Command::new(python_executable());
        cmd.arg("-u").arg("-c").arg(script);
        cmd
    }

    #[tokio::test]
    async fn retry_only_the_verified_local_page_render_once_for_a_temporary_failure() {
        let script = r#"
import json, sys
calls = {}
for line in sys.stdin:
    r = json.loads(line)
    res = {"jsonrpc":"2.0","id":r["id"]}
    if r["method"] == "render_review_page":
        p = r["params"]
        key = str(p["page"])
        calls.setdefault(key, []).append(p)
        if key == "1" and len(calls[key]) == 2:
            assert calls[key][0] == p
            res["result"] = dict(page=p["page"],sha256=p["sha256"],png="iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC")
        elif key == "4":
            res["result"] = dict(page=p["page"],sha256="different",png="")
        else:
            code = "parse_failed" if key == "2" else "sidecar_unavailable"
            res["error"] = dict(code=-32002,message="cannot render",data={"error_code":code})
    elif r["method"] == "counts":
        res["result"] = {k:len(v) for k,v in calls.items()}
    else:
        res["result"] = {}
    print(json.dumps(res), flush=True)
"#;
        let mgr = SidecarManager::with_command_builder(Box::new(move || {
            Ok(python_script_command(script))
        }));
        let render = |n| {
            mgr.render_review_page(PathBuf::from("course.pdf"), "a".repeat(64), n, 4, ReviewRender::Page)
        };
        let images = render(1).await.unwrap();
        assert!(matches!(images.as_slice(), [png] if png.starts_with(b"\x89PNG")));
        assert_eq!(render(2).await.unwrap_err().code, "parse_failed");
        assert_eq!(render(3).await.unwrap_err().code, "sidecar_unavailable");
        assert_eq!(render(4).await.unwrap_err().code, "parse_failed");
        let counts = mgr.call("counts", serde_json::json!({})).await.unwrap();
        assert_eq!(counts, serde_json::json!({"1":2,"2":1,"3":2,"4":1}));
        mgr.shutdown().await.unwrap();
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
    async fn ping_parses_execution_provider_and_parse_pending_ocr_pages_roundtrips() {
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
    elif m == "parse":
        res = {
            "doctree": {"title": "ScanDoc", "kind": "pdf", "page_count": 1, "sections": [], "warnings": []},
            "pending_ocr_pages": [{
                "page": 1,
                "image_path": req["params"].get("ocr_staging_dir", "") + "/ocr_page_1.png",
                "page_width_pt": 595.0,
                "page_height_pt": 842.0,
                "pix_width": 1240,
                "pix_height": 1754,
                "replace_native_garbled": False
            }]
        }
        print(json.dumps({"jsonrpc": "2.0", "id": rid, "result": res}), flush=True)
"#;
        let script_owned = script.to_string();
        let mgr = SidecarManager::with_command_builder(Box::new(move || {
            Ok(python_script_command(&script_owned))
        }));

        let info = mgr.ping().await.unwrap();
        assert_eq!(info.execution_provider.as_deref(), Some("DmlExecutionProvider"));
        assert_eq!(info.reranker_ready, Some(true));

        let parsed = SidecarClient::parse_with_pending_ocr(
            &mgr,
            ParseParams {
                path: "scan.pdf".to_string(),
                ocr_staging_dir: Some("/tmp/stage".to_string()),
                ..Default::default()
            },
            None,
        )
        .await
        .unwrap();
        assert_eq!(parsed.doctree.title, "ScanDoc");
        assert_eq!(parsed.pending_ocr_pages.len(), 1);
        assert_eq!(parsed.pending_ocr_pages[0].page, 1);
    }
}
