pub mod commands;
pub mod db;
pub mod error;
pub mod llm;
pub mod providers;
pub mod secrets;
pub mod settings;
pub mod sidecar;
pub mod state;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tauri::Manager;

use crate::secrets::KeyringStore;
use crate::sidecar::SidecarManager;
use crate::state::AppState;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(
            tauri_plugin_log::Builder::default()
                .level(log::LevelFilter::Info)
                .build(),
        )
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.unminimize();
                let _ = window.set_focus();
            }
        }))
        .setup(|app| {
            let data_dir = app.path().app_data_dir()?;
            std::fs::create_dir_all(&data_dir)?;

            let db_path = data_dir.join("knowstar.db");
            let conn = db::open_db(&db_path)?;

            let resource_dir = app.path().resource_dir().ok();
            let http = reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(15))
                .build()?;

            let state = Arc::new(AppState {
                db: Mutex::new(conn),
                secrets: Arc::new(KeyringStore),
                http,
                streams: Arc::new(Mutex::new(HashMap::new())),
                sidecar: Arc::new(SidecarManager::new(resource_dir)),
                data_dir,
                app_version: app.package_info().version.to_string(),
            });

            app.manage(state);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::app_info,
            commands::settings_get,
            commands::settings_set,
            commands::providers_list,
            commands::provider_upsert,
            commands::provider_delete,
            commands::provider_test,
            commands::provider_fetch_models,
            commands::provider_set_model_caps,
            commands::chat_start,
            commands::chat_cancel,
            commands::sidecar_ping,
        ])
        .run(tauri::generate_context!())
        .expect("error while running KnowStar application");
}
