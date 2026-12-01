use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{Mutex, oneshot};

use crate::error::{AppError, AppResult};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SidecarInfo {
    pub version: String,
    pub python: String,
}

struct SidecarProcess {
    generation: u64,
    stdin: ChildStdin,
    _child: Child,
}

#[derive(Debug, Deserialize)]
struct RpcResponse {
    id: Option<u64>,
    result: Option<Value>,
    error: Option<RpcError>,
    method: Option<String>,
    params: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct RpcError {
    code: i64,
    message: String,
}

pub struct SidecarManager {
    #[cfg_attr(debug_assertions, allow(dead_code))]
    resource_dir: Option<PathBuf>,
    active: Arc<Mutex<Option<SidecarProcess>>>,
    pending: Arc<Mutex<HashMap<u64, oneshot::Sender<AppResult<Value>>>>>,
    next_id: AtomicU64,
    next_gen: AtomicU64,
}

impl SidecarManager {
    pub fn new(resource_dir: Option<PathBuf>) -> Self {
        Self {
            resource_dir,
            active: Arc::new(Mutex::new(None)),
            pending: Arc::new(Mutex::new(HashMap::new())),
            next_id: AtomicU64::new(1),
            next_gen: AtomicU64::new(1),
        }
    }

    pub async fn ping(&self) -> AppResult<SidecarInfo> {
        let val = self.call("ping", Value::Object(Default::default())).await?;
        serde_json::from_value(val).map_err(|e| {
            AppError::sidecar_unavailable(format!("Invalid sidecar ping response: {e}"))
        })
    }

    pub async fn call(&self, method: &str, params: Value) -> AppResult<Value> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let request = serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        let mut line = serde_json::to_string(&request)?;
        line.push('\n');

        let (tx, rx) = oneshot::channel();
        {
            let mut pending = self.pending.lock().await;
            pending.insert(id, tx);
        }

        let write_result = {
            let mut guard = self.active.lock().await;
            if guard.is_none() {
                match self.spawn_locked() {
                    Ok(proc) => *guard = Some(proc),
                    Err(err) => {
                        self.pending.lock().await.remove(&id);
                        return Err(err);
                    }
                }
            }

            let proc = guard.as_mut().expect("sidecar process initialized");
            match proc.stdin.write_all(line.as_bytes()).await {
                Ok(()) => proc.stdin.flush().await,
                Err(e) => Err(e),
            }
            .map_err(|e| AppError::sidecar_unavailable(format!("Failed writing to sidecar: {e}")))
        };

        if let Err(err) = write_result {
            *self.active.lock().await = None;
            self.pending.lock().await.remove(&id);
            return Err(err);
        }

        match tokio::time::timeout(Duration::from_secs(30), rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(AppError::sidecar_unavailable(
                "Sidecar closed before responding",
            )),
            Err(_) => {
                self.pending.lock().await.remove(&id);
                Err(AppError::sidecar_unavailable(format!(
                    "Sidecar RPC '{method}' timed out"
                )))
            }
        }
    }

    fn spawn_locked(&self) -> AppResult<SidecarProcess> {
        let mut cmd = self.build_command()?;
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = cmd.spawn().map_err(|e| {
            AppError::sidecar_unavailable(format!("Failed to spawn sidecar: {e}"))
        })?;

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
        let active = Arc::clone(&self.active);
        let pending = Arc::clone(&self.pending);

        tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                log::debug!("[sidecar stderr] {line}");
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
                                if let Some(id) = msg.id {
                                    let tx = pending.lock().await.remove(&id);
                                    if let Some(tx) = tx {
                                        if let Some(err) = msg.error {
                                            let _ = tx.send(Err(AppError::sidecar_unavailable(
                                                format!("RPC error {}: {}", err.code, err.message),
                                            )));
                                        } else {
                                            let _ = tx.send(Ok(msg.result.unwrap_or(Value::Null)));
                                        }
                                    }
                                } else if msg.method.as_deref() == Some("progress") {
                                    log::info!("[sidecar progress] {:?}", msg.params);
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
            for (_, tx) in pending_guard.drain() {
                let _ = tx.send(Err(AppError::sidecar_unavailable(
                    "Sidecar process exited unexpectedly",
                )));
            }
        });

        Ok(SidecarProcess {
            generation,
            stdin,
            _child: child,
        })
    }

    fn build_command(&self) -> AppResult<Command> {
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
            Ok(cmd)
        }
    }
}
