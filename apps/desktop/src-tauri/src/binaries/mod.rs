//! Neutral binary & offline model download manager (`{data_dir}/binaries/` and `{data_dir}/models/`).
//!
//! Provides streaming HTTP Range resume, full-file SHA-256 verification, multi-mirror fallback,
//! Zip-Slip-safe archive extraction for Pandoc & Typst, and a pure-Rust `bge-m3` model downloader.

pub mod export_tools;
pub mod http;
pub mod models;

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};

use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

pub const JOB_EXPORT_TOOLS: &str = "export_tools";
pub const JOB_MODELS: &str = "models";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BinaryDownloadProgress {
    pub job: String,
    pub item: String,
    pub stage: String,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub percent: u8,
}

struct ActiveJobEntry {
    generation: u64,
    token: CancellationToken,
}

static NEXT_JOB_GENERATION: AtomicU64 = AtomicU64::new(1);
static ACTIVE_DOWNLOAD_JOBS: LazyLock<Mutex<HashMap<String, ActiveJobEntry>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

pub struct DownloadJobGuard {
    job_kind: String,
    generation: u64,
    token: CancellationToken,
}

impl DownloadJobGuard {
    pub fn token(&self) -> CancellationToken {
        self.token.clone()
    }
}

impl Drop for DownloadJobGuard {
    fn drop(&mut self) {
        let mut map = ACTIVE_DOWNLOAD_JOBS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if map
            .get(&self.job_kind)
            .is_some_and(|entry| entry.generation == self.generation)
        {
            map.remove(&self.job_kind);
        }
    }
}

/// Registers an active download job under `job_kind` (`"export_tools"` or `"models"`),
/// cancelling any superseded in-flight token under the same key.
pub fn register_download_job(job_kind: impl Into<String>) -> DownloadJobGuard {
    let key = job_kind.into();
    let generation = NEXT_JOB_GENERATION.fetch_add(1, Ordering::Relaxed);
    let token = CancellationToken::new();

    let prev = {
        let mut map = ACTIVE_DOWNLOAD_JOBS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        map.insert(
            key.clone(),
            ActiveJobEntry {
                generation,
                token: token.clone(),
            },
        )
    };
    if let Some(old) = prev {
        old.token.cancel();
    }

    DownloadJobGuard {
        job_kind: key,
        generation,
        token,
    }
}

/// Cancels an active download job if one is currently registered under `job_kind`.
/// Returns `true` if an active job was found and cancelled, or `false` if idle.
pub fn cancel_download_job(job_kind: &str) -> bool {
    let token = {
        let map = ACTIVE_DOWNLOAD_JOBS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        map.get(job_kind).map(|entry| entry.token.clone())
    };
    if let Some(tok) = token {
        tok.cancel();
        true
    } else {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn job_registry_cancels_active_and_cleans_up_on_drop() {
        let key = "test_job_registry_lifecycle";
        assert!(!cancel_download_job(key));

        let guard1 = register_download_job(key);
        let tok1 = guard1.token();
        assert!(!tok1.is_cancelled());

        // Replacing with a new job cancels the previous token
        let guard2 = register_download_job(key);
        let tok2 = guard2.token();
        assert!(tok1.is_cancelled());
        assert!(!tok2.is_cancelled());

        // Dropping old guard1 must NOT remove guard2
        drop(guard1);
        assert!(cancel_download_job(key));
        assert!(tok2.is_cancelled());

        drop(guard2);
        assert!(!cancel_download_job(key));
    }
}
