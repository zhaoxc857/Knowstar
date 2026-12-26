pub mod agents;
pub mod appearance;
pub mod backup;
pub mod binaries;
pub mod commands;
mod chatgpt;
pub mod db;
pub mod db_pool;
pub mod diagnostics;
#[cfg(test)]
mod domain_isolation_test;
pub mod epistemic;
pub mod error;
pub mod export;
pub mod home_summary;
pub mod interactive;
pub mod learning;
pub mod llm;
pub mod materials;
pub mod ocr;
pub mod parsers;
pub mod providers;
pub mod rag;
pub mod research;
pub mod secrets;
pub mod settings;
pub mod sidecar;
pub mod skills;
pub mod state;
pub mod tasks;
pub mod tools;
pub mod tutor;
pub mod updater;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tauri::Manager;

use crate::llm::gateway::LlmGateway;
use crate::secrets::KeyringStore;
use crate::sidecar::SidecarManager;
use crate::state::AppState;

/// Installs the `ring` rustls crypto provider idempotently for `reqwest` 0.13 (`rustls-no-provider`).
pub fn init_tls_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

/// Builds a default `reqwest::Client` after ensuring the rustls `ring` provider is installed.
pub fn http_client() -> reqwest::Client {
    init_tls_provider();
    reqwest::Client::new()
}

/// Returns a `reqwest::ClientBuilder` after ensuring the rustls `ring` provider is installed.
pub fn http_client_builder() -> reqwest::ClientBuilder {
    init_tls_provider();
    reqwest::Client::builder()
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    init_tls_provider();
    let disable_single_instance = std::env::var("KNOWSTAR_DISABLE_SINGLE_INSTANCE")
        .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
        .unwrap_or(false);

    let mut builder = tauri::Builder::default()
        .plugin(
            tauri_plugin_log::Builder::default()
                .level(log::LevelFilter::Info)
                .build(),
        )
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init());

    if !disable_single_instance {
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.unminimize();
                let _ = window.set_focus();
            }
        }));
    }

    builder
        .setup(|app| {
            let data_dir = match std::env::var("KNOWSTAR_DATA_DIR") {
                Ok(raw) if !raw.trim().is_empty() => std::path::PathBuf::from(raw.trim()),
                _ => app.path().app_data_dir()?,
            };
            std::fs::create_dir_all(&data_dir)?;
            if let Err(err) = backup::snapshot::ensure_workspace_recovered(&data_dir) {
                use tauri_plugin_dialog::{DialogExt, MessageDialogKind};

                log::error!("{err}");
                if let Some(window) = app.get_webview_window("main") {
                    let _ = window.hide();
                }
                // Keep the event loop available for the native dialog. No
                // database, startup jobs, or workspace state are initialized.
                let handle = app.handle().clone();
                app.dialog()
                    .message(err.message)
                    .title("KnowStar · 工作区恢复 / Workspace recovery")
                    .kind(MessageDialogKind::Error)
                    .show(move |_| handle.exit(1));
                return Ok(());
            }
            diagnostics::install_panic_hook(data_dir.clone());
            let startup_app_log_dir = app.path().app_log_dir().ok();
            diagnostics::rotate_startup_logs(&data_dir, startup_app_log_dir.as_deref());

            let db_path = data_dir.join("knowstar.db");
            let conn = db::open_db(&db_path)?;
            if let Ok(recovered) = materials::recover_interrupted_imports(&conn)
                && recovered > 0
            {
                log::warn!("Recovered {recovered} interrupted material import(s) on startup");
            }
            if let Ok(recovered_tasks) = tasks::recover_interrupted_tasks(&conn)
                && recovered_tasks > 0
            {
                log::warn!("Recovered {recovered_tasks} interrupted task(s) on startup");
            }
            skills::seed_builtin_skills(&conn)?;
            interactive::seed_builtin_templates(&conn)?;
            skills::seed_community_skills(&conn)?;
            skills::seed_research_skills(&conn)?;

            let resource_dir = app.path().resource_dir().ok();
            let http = http_client_builder()
                .connect_timeout(Duration::from_secs(15))
                .build()?;
            let state = Arc::new_cyclic(|weak: &std::sync::Weak<AppState>| {
                let workspace = weak.clone();
                let secrets: Arc<dyn secrets::SecretStore> = Arc::new(KeyringStore);
                let llm = LlmGateway::new(http.clone())
                    .with_chatgpt_store(Arc::clone(&secrets))
                    .with_budget_check(move || {
                        let workspace = workspace
                            .upgrade()
                            .ok_or_else(|| crate::error::AppError::cancelled("Workspace closed"))?;
                        let conn = workspace.db_read()?;
                        providers::enforce_request_budget(&conn)
                    });
                AppState {
                    db: Mutex::new(conn),
                    secrets,
                    http,
                    llm: Arc::new(llm),
                    streams: Arc::new(Mutex::new(HashMap::new())),
                    tasks: Arc::new(Mutex::new(HashMap::new())),
                    import_locks: Arc::new(Mutex::new(HashMap::new())),
                    sidecar: Arc::new(SidecarManager::with_dirs(
                        resource_dir.clone(),
                        Some(data_dir.clone()),
                    )),
                    data_dir,
                    resource_dir,
                    app_version: app.package_info().version.to_string(),
                }
            });
            state.init_read_pool(&db_path)?;

            app.manage(state);
            if let Some(asset) = app
                .asset_resolver()
                .get("sandbox-libs/mermaid.js".to_string())
            {
                interactive::sandbox::init_embedded_mermaid_js(
                    String::from_utf8_lossy(asset.bytes()).into_owned(),
                );
            }
            updater::register_updater_if_configured(app.handle())?;
            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() == "main"
                && matches!(event, tauri::WindowEvent::Destroyed)
                && let Some(timer) = window.get_webview_window("pomodoro")
            {
                // The clock must not keep the app alive after the workspace exits.
                if timer.destroy().is_err() {
                    window.app_handle().exit(0);
                }
            }
        })
        .register_uri_scheme_protocol("ks-sandbox", |ctx, req| {
            let state = ctx.app_handle().state::<Arc<AppState>>();
            interactive::handle_ks_sandbox_request(state.inner(), &req.uri().to_string())
        })
        .register_uri_scheme_protocol("ks-media", |ctx, req| {
            let state = ctx.app_handle().state::<Arc<AppState>>();
            appearance::handle_ks_media_request(state.inner(), &req)
        })
        .register_uri_scheme_protocol("ks-material", |ctx, req| {
            let state = ctx.app_handle().state::<Arc<AppState>>();
            materials::annotations::handle_ks_material_request(state.inner(), &req)
        })
        .invoke_handler(tauri::generate_handler![
            commands::app_info,
            commands::pomodoro_window_set_visible,
            commands::settings_get,
            commands::settings_set,
            commands::appearance_get,
            commands::appearance_set,
            commands::wallpaper_list,
            commands::wallpaper_import,
            commands::wallpaper_delete,
            commands::wallpaper_read_bytes,
            commands::wallpaper_engine_scan,
            commands::providers_list,
            commands::chatgpt_sign_in,
            commands::chatgpt_cancel_login,
            commands::chatgpt_sign_out,
            commands::chatgpt_manage_usage,
            commands::provider_upsert,
            commands::provider_delete,
            commands::provider_test,
            commands::provider_fetch_models,
            commands::provider_set_model_caps,
            commands::sidecar_ping,
            commands::course_list,
            commands::course_create,
            commands::course_update,
            commands::course_delete,
            commands::course_promote,
            commands::material_import,
            commands::material_scan_paths,
            commands::material_list,
            commands::material_get,
            commands::material_rename,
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
            commands::skill_list,
            commands::skill_get,
            commands::skill_toggle,
            commands::skill_save_custom,
            commands::skill_import_md,
            commands::skill_delete_custom,
            commands::skill_recommend_for_review,
            commands::skill_estimate_cost,
            commands::task_start_skill,
            commands::task_list,
            commands::task_get,
            commands::task_resume,
            commands::task_approve_checkpoint,
            commands::task_retry_failed,
            commands::task_cancel,
            commands::knowledge_points_list,
            commands::artifacts_list,
            commands::artifact_get,
            commands::artifact_delete,
            commands::chunks_resolve,
            commands::export_artifact,
            commands::export_check_tools,
            commands::export_download_tools,
            commands::export_cancel_download,
            commands::obsidian_push_artifacts,
            commands::obsidian_vault_list_notes,
            commands::obsidian_vault_sync_notes,
            commands::material_quick_clip,
            commands::preview_prereq_check,
            commands::questions_list,
            commands::question_get,
            commands::question_delete,
            commands::question_submit_attempt,
            commands::attempt_appeal,
            commands::attempts_list,
            commands::practice_import_exam,
            commands::practice_generate,
            commands::mistakes_list,
            commands::mistake_create_from_image,
            commands::mistake_update_status,
            commands::mistake_read_image,
            commands::mistake_classify,
            commands::mistake_generate_variants,
            commands::mistake_export,
            commands::review_due_cards,
            commands::review_submit_rating,
            commands::flashcards_list,
            commands::knowledge_graph_get,
            commands::plan_generate_schedule,
            commands::plan_daily_tasks_list,
            commands::plan_daily_task_update_status,
            commands::home_today_tasks,
            commands::export_anki,
            commands::export_mindmap,
            commands::tutor_session_list,
            commands::tutor_session_create,
            commands::tutor_session_get,
            commands::tutor_session_delete,
            commands::tutor_send,
            commands::tutor_cancel,
            commands::interactive_template_list,
            commands::interactive_template_save,
            commands::interactive_template_delete,
            commands::interactive_artifact_create,
            commands::interactive_artifact_repair,
            commands::tutor_save_to_note,
            commands::flashcard_create,
            commands::skill_export_ksskill,
            commands::skill_import_ksskill,
            commands::skill_import_folder,
            commands::skill_import_from_url,
            commands::skill_export_custom_bundle,
            commands::diagnostics_export_bundle,
            commands::app_check_update,
            commands::app_install_update,
            commands::app_restart,
            commands::sidecar_download_models,
            commands::research_project_list,
            commands::research_project_upsert,
            commands::research_project_delete,
            commands::research_project_add_paper,
            commands::research_project_remove_paper,
            commands::research_paper_list,
            commands::research_paper_get,
            commands::research_paper_get_by_material,
            commands::research_paper_create,
            commands::research_paper_update,
            commands::research_paper_delete,
            commands::research_paper_search,
            commands::research_paper_ingest_pdf,
            commands::research_paper_import_local_pdf,
            commands::research_paper_import_by_identifier,
            commands::research_paper_import_bib,
            commands::research_zotero_inspect,
            commands::research_zotero_scan_import,
            commands::research_zotero_push_papers,
            commands::research_citations_export,
            commands::research_note_list,
            commands::research_note_upsert,
            commands::research_note_delete,
            commands::research_note_export_md,
            commands::research_citation_graph_get,
            commands::research_citation_graph_fetch,
            commands::research_artifacts_list,
            commands::research_compare_matrix_export_csv,
            commands::research_s2_key_status,
            commands::research_s2_key_set,
            // === P1 Learning Agents & Scoped Agent Memory ===
            tutor::agent_commands::agent_session_start,
            tutor::agent_commands::agent_session_send,
            tutor::agent_commands::agent_memories_list,
            tutor::agent_commands::agent_memory_upsert,
            tutor::agent_commands::agent_memory_delete,
            tutor::agent_commands::agent_memories_clear,
            // === P1 Research Workbench & Agents ===
            research::workbench_commands::research_charter_get,
            research::workbench_commands::research_charter_upsert,
            research::workbench_commands::research_screening_list,
            research::workbench_commands::research_screening_decide,
            research::workbench_commands::research_run_literature_scout,
            research::workbench_commands::research_approve_scout_checkpoint,
            research::workbench_commands::research_evidence_list,
            research::workbench_commands::research_evidence_upsert,
            research::workbench_commands::research_result_facts_list,
            research::workbench_commands::research_result_facts_upsert,
            research::workbench_commands::research_result_facts_import_file,
            research::workbench_commands::research_result_facts_import_text,
            research::workbench_commands::research_manuscript_list,
            research::workbench_commands::research_manuscript_upsert,
            research::workbench_commands::research_manuscript_delete,
            research::workbench_commands::research_manuscript_lint,
            research::workbench_commands::research_claim_audits_list,
            research::workbench_commands::research_run_claim_auditor,
            research::workbench_commands::research_manuscript_compile_artifact,
            // === P2 Research Writing & Design ===
            research::workbench_commands::research_run_manuscript_drafter,
            research::workbench_commands::research_polish_manuscript_section,
            research::workbench_commands::research_run_design_advisor,
            // === Stage 3/4 Research Lifecycle & Dual-Track Epistemic Guard ===
            research::workbench_commands::research_dataset_specs_list,
            research::workbench_commands::research_dataset_spec_upsert,
            research::workbench_commands::research_dataset_spec_delete,
            research::workbench_commands::research_dataset_spec_freeze,
            research::workbench_commands::research_dataset_spec_unfreeze,
            research::workbench_commands::research_run_dataset_architect,
            research::workbench_commands::research_experiment_plans_list,
            research::workbench_commands::research_experiment_plan_upsert,
            research::workbench_commands::research_experiment_plan_delete,
            research::workbench_commands::research_run_experiment_analyst,
            research::workbench_commands::research_validate_epistemic,
            // === P0-3 Home Summary & Spotlight ===
            commands::home_dashboard_summary,
            // === P0-2 Material Annotations ===
            materials::annotations::material_annotations_list,
            materials::annotations::material_annotation_create,
            materials::annotations::material_annotation_update,
            materials::annotations::material_annotation_delete,
            // === P1-4 Backup & Remote Sync ===
            backup::backup_export_snapshot,
            backup::backup_inspect_snapshot,
            backup::backup_restore_snapshot,
            backup::sync_config_get,
            backup::sync_config_set,
            backup::sync_test_connection,
            backup::sync_push_snapshot,
            backup::sync_pull_snapshot,
        ])
        .build(tauri::generate_context!())
        .expect("error while building KnowStar application")
        .run(|app_handle, event| {
            if let tauri::RunEvent::Exit = event
                && let Some(state) = app_handle.try_state::<Arc<AppState>>()
            {
                let sidecar = Arc::clone(&state.sidecar);
                if tokio::runtime::Handle::try_current().is_ok() {
                    let handle = std::thread::spawn(move || {
                        tauri::async_runtime::block_on(async move {
                            let _ = tokio::time::timeout(Duration::from_secs(3), sidecar.shutdown())
                                .await;
                        });
                    });
                    let _ = handle.join();
                } else {
                    tauri::async_runtime::block_on(async move {
                        let _ = tokio::time::timeout(Duration::from_secs(3), sidecar.shutdown())
                            .await;
                    });
                }
            }
        });
}
