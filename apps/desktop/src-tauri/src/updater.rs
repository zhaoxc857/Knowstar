use std::sync::atomic::{AtomicBool, Ordering};

use serde::Serialize;
use tauri_plugin_updater::UpdaterExt;

use crate::error::{AppError, AppResult};

static UPDATER_REGISTERED: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCheckResult {
    pub status: String,
    pub current_version: String,
    pub latest_version: Option<String>,
    pub notes: Option<String>,
    pub message: Option<String>,
}

impl UpdateCheckResult {
    pub fn unconfigured(current_version: impl Into<String>) -> Self {
        Self {
            status: "unconfigured".to_string(),
            current_version: current_version.into(),
            latest_version: None,
            notes: None,
            message: Some("Online updates are not enabled in this build".to_string()),
        }
    }
}

pub fn has_updater_config(config: &tauri::Config) -> bool {
    let Some(updater_cfg) = config.plugins.0.get("updater") else {
        return false;
    };
    let has_pubkey = updater_cfg
        .get("pubkey")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .is_some_and(|s| !s.is_empty());
    let has_endpoints = updater_cfg
        .get("endpoints")
        .and_then(|v| v.as_array())
        .is_some_and(|arr| {
            arr.iter()
                .any(|item| item.as_str().map(str::trim).is_some_and(|s| !s.is_empty()))
        });
    has_pubkey && has_endpoints
}

pub fn is_updater_configured(app: &tauri::AppHandle) -> bool {
    has_updater_config(app.config())
}

pub fn register_updater_if_configured<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
) -> AppResult<bool> {
    if !has_updater_config(app.config()) {
        log::info!("Updater pubkey/endpoints not configured; skipping updater plugin registration");
        return Ok(false);
    }

    app.plugin(tauri_plugin_updater::Builder::new().build())
        .map_err(|e| AppError::unknown(format!("Failed to register updater plugin: {e}")))?;
    UPDATER_REGISTERED.store(true, Ordering::Relaxed);
    Ok(true)
}

pub async fn check_for_updates(app: &tauri::AppHandle) -> AppResult<UpdateCheckResult> {
    let current_version = app.package_info().version.to_string();
    if !is_updater_configured(app) || !UPDATER_REGISTERED.load(Ordering::Relaxed) {
        return Ok(UpdateCheckResult::unconfigured(current_version));
    }

    let updater = match app.updater() {
        Ok(u) => u,
        Err(err) => {
            return Ok(UpdateCheckResult {
                status: "error".to_string(),
                current_version,
                latest_version: None,
                notes: None,
                message: Some(err.to_string()),
            });
        }
    };

    match updater.check().await {
        Ok(Some(update)) => Ok(UpdateCheckResult {
            status: "available".to_string(),
            current_version,
            latest_version: Some(update.version),
            notes: update.body,
            message: None,
        }),
        Ok(None) => Ok(UpdateCheckResult {
            status: "up_to_date".to_string(),
            current_version,
            latest_version: None,
            notes: None,
            message: Some("Application is up to date".to_string()),
        }),
        Err(err) => Ok(UpdateCheckResult {
            status: "error".to_string(),
            current_version,
            latest_version: None,
            notes: None,
            message: Some(err.to_string()),
        }),
    }
}

pub async fn install_update(app: &tauri::AppHandle) -> AppResult<UpdateCheckResult> {
    let current_version = app.package_info().version.to_string();
    if !is_updater_configured(app) || !UPDATER_REGISTERED.load(Ordering::Relaxed) {
        return Ok(UpdateCheckResult::unconfigured(current_version));
    }

    let updater = match app.updater() {
        Ok(u) => u,
        Err(err) => {
            return Ok(UpdateCheckResult {
                status: "error".to_string(),
                current_version,
                latest_version: None,
                notes: None,
                message: Some(err.to_string()),
            });
        }
    };

    match updater.check().await {
        Ok(Some(update)) => {
            let latest_version = update.version.clone();
            let notes = update.body.clone();
            match update.download_and_install(|_, _| {}, || {}).await {
                Ok(()) => Ok(UpdateCheckResult {
                    status: "installed".to_string(),
                    current_version,
                    latest_version: Some(latest_version),
                    notes,
                    message: None,
                }),
                Err(err) => Ok(UpdateCheckResult {
                    status: "error".to_string(),
                    current_version,
                    latest_version: Some(latest_version),
                    notes,
                    message: Some(err.to_string()),
                }),
            }
        }
        Ok(None) => Ok(UpdateCheckResult {
            status: "up_to_date".to_string(),
            current_version,
            latest_version: None,
            notes: None,
            message: Some("Application is up to date".to_string()),
        }),
        Err(err) => Ok(UpdateCheckResult {
            status: "error".to_string(),
            current_version,
            latest_version: None,
            notes: None,
            message: Some(err.to_string()),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unconfigured_tauri_conf_returns_unconfigured_status() {
        let conf: tauri::Config = serde_json::from_str(include_str!("../tauri.conf.json"))
            .expect("tauri.conf.json should parse as tauri::Config");
        assert!(!has_updater_config(&conf));

        let expected_version = env!("CARGO_PKG_VERSION");
        assert_eq!(conf.version.as_deref(), Some(expected_version));

        let res = UpdateCheckResult::unconfigured(
            conf.version.as_deref().unwrap_or(expected_version),
        );
        assert_eq!(res.status, "unconfigured");
        assert_eq!(res.current_version, expected_version);
        assert_eq!(res.latest_version, None);
        assert_eq!(res.notes, None);
        assert!(res.message.as_deref().is_some_and(|m| !m.is_empty()));
    }

    #[test]
    fn has_updater_config_requires_non_empty_pubkey_and_endpoints() {
        let missing_endpoints: tauri::Config = serde_json::from_str(
            r#"{
                "identifier": "dev.knowstar.app",
                "plugins": {
                    "updater": {
                        "pubkey": "dW50cnVzdGVkIGNvbW1lbnQ=",
                        "endpoints": []
                    }
                }
            }"#,
        )
        .unwrap();
        assert!(!has_updater_config(&missing_endpoints));

        let blank_pubkey: tauri::Config = serde_json::from_str(
            r#"{
                "identifier": "dev.knowstar.app",
                "plugins": {
                    "updater": {
                        "pubkey": "   ",
                        "endpoints": ["https://example.com/latest.json"]
                    }
                }
            }"#,
        )
        .unwrap();
        assert!(!has_updater_config(&blank_pubkey));

        let valid: tauri::Config = serde_json::from_str(
            r#"{
                "identifier": "dev.knowstar.app",
                "plugins": {
                    "updater": {
                        "pubkey": "dW50cnVzdGVkIGNvbW1lbnQ=",
                        "endpoints": ["https://example.com/latest.json"]
                    }
                }
            }"#,
        )
        .unwrap();
        assert!(has_updater_config(&valid));
    }

    fn rfc7396_merge(target: &mut serde_json::Value, patch: &serde_json::Value) {
        if let serde_json::Value::Object(patch_map) = patch {
            if !target.is_object() {
                *target = serde_json::Value::Object(serde_json::Map::new());
            }
            let target_map = target.as_object_mut().unwrap();
            for (k, v) in patch_map {
                if v.is_null() {
                    target_map.remove(k);
                } else {
                    let entry = target_map
                        .entry(k.clone())
                        .or_insert(serde_json::Value::Null);
                    rfc7396_merge(entry, v);
                }
            }
        } else {
            *target = patch.clone();
        }
    }

    #[test]
    fn merged_release_config_eliminates_duplicate_sidecar_resource_mapping() {
        let mut base: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let release_patch: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.release.conf.json")).unwrap();
        rfc7396_merge(&mut base, &release_patch);

        let res_obj = base["bundle"]["resources"]
            .as_object()
            .expect("merged bundle.resources must be a map");
        assert!(!res_obj.contains_key("sidecar"));
        assert_eq!(
            res_obj
                .get("../../../sidecar/dist/ks-sidecar/")
                .and_then(|v| v.as_str()),
            Some("sidecar/")
        );
        assert_eq!(
            res_obj.get("binaries/*").and_then(|v| v.as_str()),
            Some("binaries/")
        );

        let _parsed_cfg: tauri::Config = serde_json::from_value(base)
            .expect("merged release config must deserialize cleanly as tauri::Config");
    }
}
