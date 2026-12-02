pub mod commands;
pub mod db;
pub mod error;
pub mod llm;
pub mod materials;
pub mod providers;
pub mod rag;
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
        .plugin(tauri_plugin_dialog::init())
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
            if let Ok(recovered) = materials::recover_interrupted_imports(&conn)
                && recovered > 0
            {
                log::warn!("Recovered {recovered} interrupted material import(s) on startup");
            }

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
            commands::course_list,
            commands::course_create,
            commands::course_update,
            commands::course_delete,
            commands::course_promote,
            commands::material_import,
            commands::material_list,
            commands::material_get,
            commands::material_delete,
            commands::material_move_to_course,
            commands::material_read_bytes,
            commands::material_read_slide_image,
            commands::rag_search,
            commands::plan_list,
            commands::plan_upsert,
            commands::plan_delete,
            commands::usage_summary,
            commands::provider_balance,
            commands::material_reindex,
            commands::material_generate_outline,
        ])
        .build(tauri::generate_context!())
        .expect("error while building KnowStar application")
        .run(|app_handle, event| {
            if let tauri::RunEvent::Exit = event
                && let Some(state) = app_handle.try_state::<Arc<AppState>>()
            {
                let sidecar = Arc::clone(&state.sidecar);
                if tokio::runtime::Handle::try_current().is_ok() {
                    tauri::async_runtime::spawn(async move {
                        let _ = sidecar.shutdown().await;
                    });
                } else {
                    tauri::async_runtime::block_on(async move {
                        let _ = sidecar.shutdown().await;
                    });
                }
            }
        });
}
