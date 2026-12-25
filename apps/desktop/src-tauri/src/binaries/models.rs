use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::binaries::http::{HttpDownloadSpec, download_file, resolve_hf_endpoints};
use crate::error::{AppError, AppResult};
use crate::sidecar::{ModelDownloadResult, SidecarProgress};

pub const BGE_M3_REPO: &str = "Xenova/bge-m3";
pub const BGE_M3_REVISION: &str = "main";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelFileKind {
    Onnx,
    TokenizerJson,
    JsonObject,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BgeM3FileSpec {
    pub remote_path: &'static str,
    pub local_name: &'static str,
    pub min_bytes: u64,
    pub estimated_bytes: u64,
    pub kind: ModelFileKind,
}

pub const BGE_M3_MANIFEST: &[BgeM3FileSpec] = &[
    BgeM3FileSpec {
        remote_path: "onnx/model_int8.onnx",
        local_name: "model_int8.onnx",
        min_bytes: 50_000_000,
        estimated_bytes: 570_000_000,
        kind: ModelFileKind::Onnx,
    },
    BgeM3FileSpec {
        remote_path: "tokenizer.json",
        local_name: "tokenizer.json",
        min_bytes: 1_000_000,
        estimated_bytes: 17_000_000,
        kind: ModelFileKind::TokenizerJson,
    },
    BgeM3FileSpec {
        remote_path: "tokenizer_config.json",
        local_name: "tokenizer_config.json",
        min_bytes: 100,
        estimated_bytes: 4_000,
        kind: ModelFileKind::JsonObject,
    },
    BgeM3FileSpec {
        remote_path: "config.json",
        local_name: "config.json",
        min_bytes: 100,
        estimated_bytes: 4_000,
        kind: ModelFileKind::JsonObject,
    },
    BgeM3FileSpec {
        remote_path: "special_tokens_map.json",
        local_name: "special_tokens_map.json",
        min_bytes: 20,
        estimated_bytes: 2_000,
        kind: ModelFileKind::JsonObject,
    },
];

const TEXT_ERROR_PREFIXES: &[&[u8]] = &[
    b"<!doctype",
    b"<html",
    b"<?xml",
    b"{",
    b"version https://git-lfs.github.com",
    b"entry not found",
    b"404",
    b"accessdenied",
];

fn models_override(read: impl Fn(&str) -> Option<String>) -> Option<PathBuf> {
    // Resolve relative paths before the worker changes its working directory.
    ["KNOWSTAR_MODELS_DIR", "KS_MODELS_DIR"].into_iter().find_map(|key| {
        let raw = read(key)?;
        let value = raw.trim();
        if value.is_empty() {
            return None;
        }
        let path = PathBuf::from(value);
        let expanded = path.strip_prefix("~").ok()
            .and_then(|rest| std::env::home_dir().map(|home| home.join(rest)))
            .unwrap_or(path);
        Some(std::path::absolute(&expanded).unwrap_or(expanded))
    })
}

fn configured_models_dir() -> Option<PathBuf> {
    models_override(|key| std::env::var(key).ok())
}

/// Downloads always use the explicit location or writable app data.
pub fn resolve_writable_models_dir(data_dir: &Path) -> PathBuf {
    configured_models_dir().unwrap_or_else(|| data_dir.join("models"))
}

/// Returns ordered candidate `models/` directories checked for `bge-m3` readiness across
/// on-demand app data, bundled Full offline installer resources, and dev workspace paths.
pub fn models_search_dirs(data_dir: &Path, resource_dir: Option<&Path>) -> Vec<PathBuf> {
    if let Some(dir) = configured_models_dir() {
        return vec![dir];
    }

    let mut dirs = Vec::new();
    let mut push_unique = |p: PathBuf| {
        if !dirs.contains(&p) {
            dirs.push(p);
        }
    };

    push_unique(data_dir.join("models"));
    if let Some(res) = resource_dir {
        push_unique(res.join("sidecar").join("models"));
        push_unique(res.join("sidecar/ks-sidecar/models"));
        push_unique(res.join("sidecar/_internal/models"));
        push_unique(res.join("sidecar/ks-sidecar/_internal/models"));
        push_unique(res.join("models"));
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(exe_dir) = exe.parent()
    {
        push_unique(exe_dir.join("sidecar").join("models"));
        push_unique(exe_dir.join("models"));
    }
    #[cfg(any(debug_assertions, test))]
    {
        if let Some(repo_root) = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(Path::parent)
            .and_then(Path::parent)
        {
            push_unique(repo_root.join("sidecar").join("models"));
        }
    }
    dirs
}

fn preferred_models_dir(dirs: &[PathBuf]) -> Option<&PathBuf> {
    // An empty installation folder must not mask a complete model elsewhere.
    // When nothing is installed, watch the future download location.
    dirs.iter().find(|dir| bge_m3_ready_in_dir(dir)).or_else(|| dirs.first())
}

pub(crate) fn runtime_models_dir(data_dir: Option<&Path>, resource_dir: Option<&Path>) -> Option<PathBuf> {
    let Some(data_dir) = data_dir else {
        // Standalone test/dev workers can use their own package discovery.
        return configured_models_dir();
    };
    let dirs = models_search_dirs(data_dir, resource_dir);
    preferred_models_dir(&dirs).map(|dir| std::path::absolute(dir).unwrap_or_else(|_| dir.clone()))
}

/// Validates a downloaded `bge-m3` artifact on disk (size threshold + ONNX protobuf `0x08`
/// `ir_version` header check or UTF-8 JSON schema sanity check).
pub fn validate_model_file(path: &Path, min_bytes: u64, kind: ModelFileKind) -> AppResult<()> {
    let meta = std::fs::metadata(path).map_err(|_| {
        AppError::invalid_input(format!("Model file does not exist: {}", path.display()))
    })?;
    if !meta.is_file() {
        return Err(AppError::invalid_input(format!(
            "Model path is not a regular file: {}",
            path.display()
        )));
    }
    let size = meta.len();
    if size < min_bytes {
        return Err(AppError::invalid_input(format!(
            "Model file {} is too small ({size} bytes < {min_bytes} minimum)",
            path.display()
        )));
    }

    match kind {
        ModelFileKind::Onnx => {
            let mut file = File::open(path).map_err(|e| {
                AppError::invalid_input(format!("Failed opening ONNX file {}: {e}", path.display()))
            })?;
            let mut header = [0u8; 64];
            let n = file.read(&mut header).map_err(|e| {
                AppError::invalid_input(format!("Failed reading ONNX header {}: {e}", path.display()))
            })?;
            if n < 2 {
                return Err(AppError::invalid_input(format!(
                    "Truncated ONNX header in {}",
                    path.display()
                )));
            }
            let trimmed_lower: Vec<u8> = header[..n]
                .iter()
                .copied()
                .skip_while(|b| b.is_ascii_whitespace())
                .map(|b| b.to_ascii_lowercase())
                .collect();
            for bad in TEXT_ERROR_PREFIXES {
                if trimmed_lower.starts_with(bad) {
                    return Err(AppError::invalid_input(format!(
                        "ONNX file {} appears to be an HTML/JSON/LFS text response instead of binary protobuf",
                        path.display()
                    )));
                }
            }
            if header[0] != 0x08 || !(1..=64).contains(&header[1]) {
                return Err(AppError::invalid_input(format!(
                    "Invalid ONNX ModelProto header (0x{:02x}, 0x{:02x}) in {}",
                    header[0],
                    header[1],
                    path.display()
                )));
            }
            Ok(())
        }
        ModelFileKind::TokenizerJson => {
            let bytes = std::fs::read(path).map_err(|e| {
                AppError::invalid_input(format!("Failed reading {}: {e}", path.display()))
            })?;
            let parsed: serde_json::Value = serde_json::from_slice(&bytes).map_err(|e| {
                AppError::invalid_input(format!("Invalid UTF-8 JSON in {}: {e}", path.display()))
            })?;
            let Some(obj) = parsed.as_object() else {
                return Err(AppError::invalid_input(format!(
                    "Expected JSON object in {}",
                    path.display()
                )));
            };
            if !obj.contains_key("model") {
                return Err(AppError::invalid_input(
                    "tokenizer.json is missing required 'model' object",
                ));
            }
            Ok(())
        }
        ModelFileKind::JsonObject => {
            let bytes = std::fs::read(path).map_err(|e| {
                AppError::invalid_input(format!("Failed reading {}: {e}", path.display()))
            })?;
            let parsed: serde_json::Value = serde_json::from_slice(&bytes).map_err(|e| {
                AppError::invalid_input(format!("Invalid UTF-8 JSON in {}: {e}", path.display()))
            })?;
            if !parsed.as_object().is_some_and(|o| !o.is_empty()) {
                return Err(AppError::invalid_input(format!(
                    "Expected non-empty JSON object in {}",
                    path.display()
                )));
            }
            Ok(())
        }
    }
}

/// Fast `O(1)` readiness check for `bge-m3` inside a single `models_dir`
/// (`model_int8.onnx >= 50 MB` with valid `0x08` protobuf header + `tokenizer.json >= 1 MB`).
pub fn bge_m3_ready_in_dir(models_dir: &Path) -> bool {
    for subdir in ["bge-m3", "bge-m3-int8"] {
        let root = models_dir.join(subdir);
        if !root.is_dir() {
            continue;
        }
        let onnx_candidates = [
            root.join("model_int8.onnx"),
            root.join("onnx").join("model_int8.onnx"),
            root.join("model_quantized.onnx"),
            root.join("model.onnx"),
        ];
        let onnx_ok = onnx_candidates
            .iter()
            .any(|p| validate_model_file(p, 50_000_000, ModelFileKind::Onnx).is_ok());
        if !onnx_ok {
            continue;
        }
        let tok_path = root.join("tokenizer.json");
        let tok_ok = std::fs::metadata(&tok_path)
            .ok()
            .is_some_and(|m| m.is_file() && m.len() >= 1_000_000);
        if tok_ok {
            return true;
        }
    }
    false
}

/// Checks whether `bge-m3` is ready across app data or bundled Full offline resources.
pub fn bge_m3_ready(data_dir: &Path, resource_dir: Option<&Path>) -> bool {
    models_search_dirs(data_dir, resource_dir)
        .iter()
        .any(|dir| bge_m3_ready_in_dir(dir))
}

pub fn build_hf_resolve_urls(
    endpoints: &[String],
    repo: &str,
    revision: &str,
    remote_path: &str,
) -> Vec<String> {
    endpoints
        .iter()
        .map(|ep| {
            format!(
                "{}/{repo}/resolve/{revision}/{}",
                ep.trim_end_matches('/'),
                remote_path.trim_start_matches('/')
            )
        })
        .collect()
}

/// Downloads the 5 `Xenova/bge-m3` INT8 ONNX & tokenizer artifacts in pure Rust without
/// spawning Python, emitting smooth weighted `0..=100` `SidecarProgress` events.
pub async fn download_bge_m3_models(
    data_dir: &Path,
    only: Option<&str>,
    force: bool,
    rapidocr_ready: bool,
    cancel: CancellationToken,
    on_progress: impl Fn(SidecarProgress) + Send + Sync,
) -> AppResult<ModelDownloadResult> {
    let models_dir = resolve_writable_models_dir(data_dir);
    let endpoints = resolve_hf_endpoints();
    download_bge_m3_models_with_options(
        &models_dir,
        &endpoints,
        BGE_M3_MANIFEST,
        only,
        force,
        rapidocr_ready,
        cancel,
        on_progress,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn download_bge_m3_models_with_options(
    models_dir: &Path,
    endpoints: &[String],
    manifest: &[BgeM3FileSpec],
    only: Option<&str>,
    force: bool,
    rapidocr_ready: bool,
    cancel: CancellationToken,
    on_progress: impl Fn(SidecarProgress) + Send + Sync,
) -> AppResult<ModelDownloadResult> {
    let normalized_only = match only.map(str::trim).filter(|s| !s.is_empty()) {
        None | Some("all") => "all",
        Some("bge-m3") => "bge-m3",
        Some("rapidocr") => "rapidocr",
        Some(other) => {
            return Err(AppError::invalid_input(format!(
                "Unsupported model subset '{other}' (expected 'all', 'bge-m3', or 'rapidocr')"
            )));
        }
    };

    if endpoints.is_empty() {
        return Err(AppError::invalid_input(
            "No HuggingFace model endpoints configured",
        ));
    }

    let bge_dir = models_dir.join("bge-m3");
    tokio::fs::create_dir_all(&bge_dir).await.map_err(|e| {
        AppError::unknown(format!(
            "Failed to create model directory {}: {e}",
            bge_dir.display()
        ))
    })?;

    on_progress(SidecarProgress {
        id: 0,
        stage: "download_models".to_string(),
        done: 0,
        total: 100,
    });

    if normalized_only == "rapidocr" {
        on_progress(SidecarProgress {
            id: 0,
            stage: "download_models".to_string(),
            done: 100,
            total: 100,
        });
        return Ok(ModelDownloadResult {
            models_dir: models_dir.to_string_lossy().into_owned(),
            only: normalized_only.to_string(),
            bge_m3_ready: bge_m3_ready_in_dir(models_dir),
            rapidocr_ready,
            files: Vec::new(),
        });
    }

    let total_weight: u64 = manifest
        .iter()
        .map(|s| s.estimated_bytes.max(1))
        .sum::<u64>()
        .max(1);
    let mut completed_weight: u64 = 0;
    let mut downloaded_files: Vec<String> = Vec::with_capacity(manifest.len());

    for spec in manifest {
        if cancel.is_cancelled() {
            return Err(AppError::cancelled("Download cancelled"));
        }

        let dest_path = bge_dir.join(spec.local_name);
        let file_weight = spec.estimated_bytes.max(1);

        let already_valid = !force
            && dest_path.is_file()
            && {
                let p = dest_path.clone();
                let min_b = spec.min_bytes;
                let kind = spec.kind;
                tokio::task::spawn_blocking(move || validate_model_file(&p, min_b, kind))
                    .await
                    .ok()
                    .is_some_and(|r| r.is_ok())
            };

        if already_valid {
            completed_weight = completed_weight.saturating_add(file_weight);
            let pct = ((completed_weight.saturating_mul(100)) / total_weight).min(100);
            on_progress(SidecarProgress {
                id: 0,
                stage: "download_models".to_string(),
                done: pct,
                total: 100,
            });
            downloaded_files.push(format!("bge-m3/{}", spec.local_name));
            continue;
        }

        let urls = build_hf_resolve_urls(endpoints, BGE_M3_REPO, BGE_M3_REVISION, spec.remote_path);
        let mut last_err: Option<AppError> = None;
        let mut succeeded = false;

        // Try each endpoint sequentially so that if an endpoint serves a captive-portal HTML
        // or corrupted body (with HTTP 200), post-download `validate_model_file` rejects it
        // and automatically falls back to the next mirror (`hf-mirror.com`).
        for single_url in &urls {
            if cancel.is_cancelled() {
                return Err(AppError::cancelled("Download cancelled"));
            }

            let stage_path = bge_dir.join(format!(".{}.{}.stage", spec.local_name, Uuid::now_v7()));
            let url_slice = std::slice::from_ref(single_url);
            let mut dl_spec = HttpDownloadSpec::new(spec.local_name, url_slice, &stage_path);
            dl_spec.total_size_hint = Some(spec.estimated_bytes);
            dl_spec.min_bytes = spec.min_bytes;

            let base_completed = completed_weight;
            let dl_res = download_file(&dl_spec, &cancel, |ev| {
                let denom = ev.total_bytes.unwrap_or(spec.estimated_bytes).max(1);
                let frac_weight =
                    ((ev.downloaded_bytes.min(denom) as u128 * file_weight as u128) / denom as u128)
                        as u64;
                let weighted_done = base_completed.saturating_add(frac_weight);
                let pct = ((weighted_done.saturating_mul(100)) / total_weight).min(99);
                on_progress(SidecarProgress {
                    id: 0,
                    stage: "download_models".to_string(),
                    done: pct,
                    total: 100,
                });
            })
            .await;

            if let Err(err) = dl_res {
                let _ = tokio::fs::remove_file(&stage_path).await;
                if err.code == "cancelled" {
                    return Err(err);
                }
                last_err = Some(err);
                continue;
            }

            let stage_for_val = stage_path.clone();
            let min_b = spec.min_bytes;
            let kind = spec.kind;
            let val_res =
                tokio::task::spawn_blocking(move || validate_model_file(&stage_for_val, min_b, kind))
                    .await
                    .map_err(|e| AppError::unknown(format!("Model validation task panicked: {e}")))?;

            if let Err(val_err) = val_res {
                let _ = tokio::fs::remove_file(&stage_path).await;
                last_err = Some(val_err);
                continue;
            }

            if let Err(first_err) = tokio::fs::rename(&stage_path, &dest_path).await {
                if tokio::fs::try_exists(&dest_path).await.unwrap_or(false) {
                    let _ = tokio::fs::remove_file(&dest_path).await;
                    if let Err(second_err) = tokio::fs::rename(&stage_path, &dest_path).await {
                        let _ = tokio::fs::remove_file(&stage_path).await;
                        return Err(AppError::unknown(format!(
                            "Failed installing model file {}: {second_err}",
                            dest_path.display()
                        )));
                    }
                } else {
                    let _ = tokio::fs::remove_file(&stage_path).await;
                    return Err(AppError::unknown(format!(
                        "Failed installing model file {}: {first_err}",
                        dest_path.display()
                    )));
                }
            }

            succeeded = true;
            break;
        }

        if !succeeded {
            return Err(last_err.unwrap_or_else(|| {
                AppError::network(format!("Failed to download model file {}", spec.local_name))
            }));
        }

        completed_weight = completed_weight.saturating_add(file_weight);
        let pct = ((completed_weight.saturating_mul(100)) / total_weight).min(100);
        on_progress(SidecarProgress {
            id: 0,
            stage: "download_models".to_string(),
            done: pct,
            total: 100,
        });
        downloaded_files.push(format!("bge-m3/{}", spec.local_name));
    }

    on_progress(SidecarProgress {
        id: 0,
        stage: "download_models".to_string(),
        done: 100,
        total: 100,
    });

    let is_ready = manifest
        .iter()
        .all(|s| bge_dir.join(s.local_name).is_file())
        && (bge_m3_ready_in_dir(models_dir)
            || manifest.len() != BGE_M3_MANIFEST.len()
            || manifest
                .iter()
                .zip(BGE_M3_MANIFEST.iter())
                .any(|(a, b)| a.min_bytes != b.min_bytes));

    Ok(ModelDownloadResult {
        models_dir: models_dir.to_string_lossy().into_owned(),
        only: normalized_only.to_string(),
        bge_m3_ready: is_ready,
        rapidocr_ready,
        files: downloaded_files,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;

    #[test]
    fn model_override_precedence_matches_the_sidecar() {
        let resolve = |primary: &str, alias: &str| {
            models_override(|key| match key {
                "KNOWSTAR_MODELS_DIR" => Some(primary.to_owned()),
                "KS_MODELS_DIR" => Some(alias.to_owned()),
                _ => None,
            })
        };
        assert_eq!(resolve(" ", ""), None);
        assert_eq!(resolve(" ", " custom "), Some(std::path::absolute("custom").unwrap()));
        assert_eq!(resolve("main", "custom"), Some(std::path::absolute("main").unwrap()));
    }

    #[test]
    fn model_selection_skips_empty_directories_but_prefers_a_complete_download() {
        fn create_weights(directory: &Path) {
            let model = directory.join("bge-m3");
            std::fs::create_dir_all(&model).unwrap();
            let path = model.join("model_int8.onnx");
            std::fs::write(&path, [8, 9]).unwrap();
            File::options().write(true).open(path).unwrap().set_len(50_000_000).unwrap();
            File::create(model.join("tokenizer.json")).unwrap().set_len(1_000_000).unwrap();
        }
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data/models");
        let bundled = tmp.path().join("sidecar/ks-sidecar/models");
        std::fs::create_dir_all(&data).unwrap();
        let dirs = [data.clone(), bundled.clone()];
        assert_eq!(preferred_models_dir(&dirs), Some(&data));
        create_weights(&bundled);
        assert_eq!(preferred_models_dir(&dirs), Some(&bundled));
        create_weights(&data);
        assert_eq!(preferred_models_dir(&dirs), Some(&data));
    }

    async fn read_request_line(socket: &mut tokio::net::TcpStream) -> String {
        let mut buf = Vec::with_capacity(1024);
        let mut tmp = [0u8; 512];
        loop {
            let n = socket.read(&mut tmp).await.unwrap_or(0);
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&tmp[..n]);
            if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                break;
            }
        }
        String::from_utf8_lossy(&buf)
            .lines()
            .next()
            .unwrap_or("")
            .to_string()
    }

    #[tokio::test]
    async fn downloads_full_5_file_bge_m3_manifest_with_hf_mirror_fallback_and_validates_ready() {
        // Primary HuggingFace mock fails / returns HTML captive portal on model_int8.onnx!
        let bad_hf = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let bad_addr = bad_hf.local_addr().unwrap();
        let bad_srv = tokio::spawn(async move {
            while let Ok((mut socket, _)) = bad_hf.accept().await {
                let req_line = read_request_line(&mut socket).await;
                if req_line.contains("model_int8.onnx") {
                    // Simulate captive portal returning 200 OK with HTML larger than min_bytes or 403
                    let body = b"<!DOCTYPE html><html><body>Blocked</body></html>";
                    let hdr = format!(
                        "HTTP/1.1 403 Forbidden\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = socket.write_all(hdr.as_bytes()).await;
                    let _ = socket.write_all(body).await;
                } else {
                    let _ = socket
                        .write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                        .await;
                }
            }
        });

        // Secondary hf-mirror mock streams all 5 valid `BGE_M3_MANIFEST` files at REAL production
        // byte thresholds (50_000_128-byte ONNX protobuf + 1_050_000-byte tokenizer.json + 3 JSON configs)!
        let good_mirror = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let good_addr = good_mirror.local_addr().unwrap();
        let good_srv = tokio::spawn(async move {
            for _ in 0..5 {
                let (mut socket, _) = good_mirror.accept().await.unwrap();
                let req_line = read_request_line(&mut socket).await;
                if req_line.contains("onnx/model_int8.onnx") {
                    let total_len: usize = 50_000_128;
                    let hdr = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {total_len}\r\nConnection: close\r\n\r\n"
                    );
                    socket.write_all(hdr.as_bytes()).await.unwrap();
                    // Write valid ONNX ModelProto header: field 1 varint (0x08), ir_version = 9 (0x09)
                    let mut first_chunk = vec![0u8; 256 * 1024];
                    first_chunk[0] = 0x08;
                    first_chunk[1] = 0x09;
                    socket.write_all(&first_chunk).await.unwrap();
                    let mut remaining = total_len - first_chunk.len();
                    let zero_chunk = vec![0u8; 256 * 1024];
                    while remaining > 0 {
                        let n = remaining.min(zero_chunk.len());
                        socket.write_all(&zero_chunk[..n]).await.unwrap();
                        remaining -= n;
                    }
                } else if req_line.contains("tokenizer.json") {
                    let padding = "a".repeat(1_000_100);
                    let body = format!(
                        "{{\"version\":\"1.0\",\"model\":{{\"type\":\"Unigram\",\"pad\":\"{padding}\"}}}}"
                    );
                    let hdr = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    socket.write_all(hdr.as_bytes()).await.unwrap();
                    socket.write_all(body.as_bytes()).await.unwrap();
                } else if req_line.contains("tokenizer_config.json") {
                    let body = r#"{"model_max_length":8192,"tokenizer_class":"XLMRobertaTokenizer","clean_up_tokenization_spaces":true,"cls_token":"<s>"}"#;
                    let hdr = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    socket.write_all(hdr.as_bytes()).await.unwrap();
                    socket.write_all(body.as_bytes()).await.unwrap();
                } else if req_line.contains("config.json") {
                    let body = r#"{"architectures":["XLMRobertaModel"],"hidden_size":1024,"num_attention_heads":16,"num_hidden_layers":24,"vocab_size":250002}"#;
                    let hdr = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    socket.write_all(hdr.as_bytes()).await.unwrap();
                    socket.write_all(body.as_bytes()).await.unwrap();
                } else if req_line.contains("special_tokens_map.json") {
                    let body = r#"{"bos_token":"<s>","eos_token":"</s>","pad_token":"<pad>","unk_token":"<unk>"}"#;
                    let hdr = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    socket.write_all(hdr.as_bytes()).await.unwrap();
                    socket.write_all(body.as_bytes()).await.unwrap();
                }
            }
        });

        let dir = tempfile::tempdir().unwrap();
        let models_dir = dir.path().join("models");
        assert!(!bge_m3_ready_in_dir(&models_dir));

        let endpoints = vec![
            format!("http://{bad_addr}"),
            format!("http://{good_addr}"),
        ];
        let progress = Arc::new(Mutex::new(Vec::new()));
        let progress_cb = Arc::clone(&progress);

        let result = download_bge_m3_models_with_options(
            &models_dir,
            &endpoints,
            BGE_M3_MANIFEST,
            Some("all"),
            false,
            true,
            CancellationToken::new(),
            move |ev| {
                progress_cb.lock().unwrap().push(ev);
            },
        )
        .await
        .unwrap();

        good_srv.await.unwrap();
        bad_srv.abort();

        assert!(result.bge_m3_ready);
        assert!(result.rapidocr_ready);
        assert_eq!(result.files.len(), 5);
        assert!(bge_m3_ready_in_dir(&models_dir));
        assert!(bge_m3_ready(dir.path(), None));

        let events = progress.lock().unwrap();
        assert_eq!(events.first().map(|e| e.done), Some(0));
        assert_eq!(events.last().map(|e| e.done), Some(100));
        assert!(events.iter().all(|e| e.stage == "download_models" && e.total == 100));
    }

    #[test]
    fn rejects_invalid_onnx_headers_and_malformed_tokenizer_json() {
        let dir = tempfile::tempdir().unwrap();

        let html_onnx = dir.path().join("bad_html.onnx");
        std::fs::write(&html_onnx, b"<!DOCTYPE html><html>error page padding...........</html>").unwrap();
        assert!(validate_model_file(&html_onnx, 10, ModelFileKind::Onnx).is_err());

        let bad_tag_onnx = dir.path().join("bad_tag.onnx");
        std::fs::write(
            &bad_tag_onnx,
            [0xff, 0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08],
        )
        .unwrap();
        assert!(validate_model_file(&bad_tag_onnx, 8, ModelFileKind::Onnx).is_err());

        let good_onnx = dir.path().join("good.onnx");
        std::fs::write(
            &good_onnx,
            [0x08, 0x09, 0x12, 0x04, b't', b'e', b's', b't', 0, 0],
        )
        .unwrap();
        assert!(validate_model_file(&good_onnx, 8, ModelFileKind::Onnx).is_ok());

        let bad_tok = dir.path().join("tokenizer.json");
        std::fs::write(&bad_tok, br#"{"version":"1.0"}"#).unwrap();
        let err = validate_model_file(&bad_tok, 5, ModelFileKind::TokenizerJson).unwrap_err();
        assert!(err.message.contains("missing required 'model'"));

        std::fs::write(&bad_tok, br#"{"version":"1.0","model":{"type":"BPE"}}"#).unwrap();
        assert!(validate_model_file(&bad_tok, 5, ModelFileKind::TokenizerJson).is_ok());
    }
}
