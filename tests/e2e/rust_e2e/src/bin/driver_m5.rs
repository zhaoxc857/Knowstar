use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use knowstar_lib::export::{ExportArtifactRequest, ExportFormat, export_artifact};
use knowstar_lib::llm::ModelCaps;
use knowstar_lib::materials::course_create;
use knowstar_lib::materials::import::import_material;
use knowstar_lib::providers::{
    ProviderInput, ProviderKind, save_fetched_models, set_model_caps, upsert_provider,
};
use knowstar_lib::settings::{AppSettings, ModelRef, ModelRole, Theme, set_settings};
use knowstar_lib::skills::{
    SaveCustomSkillInput, get_skill_bundle, seed_builtin_skills, skill_delete_custom, skill_get,
    skill_import_md, skill_list, skill_save_custom, skill_toggle,
};
use knowstar_lib::state::AppState;
use knowstar_lib::tasks::{
    RunSkillRequest, TaskStatus, artifact_get, artifacts_list, noop_emitter,
    run_skill_task_to_completion, task_get, task_list,
};
use rusqlite::params;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::{BridgePatch, fixture_str};

fn openai_chat_json(content: &str) -> serde_json::Value {
    serde_json::json!({
        "id": "chatcmpl-driver-m5",
        "object": "chat.completion",
        "choices": [{
            "index": 0,
            "message": { "role": "assistant", "content": content },
            "finish_reason": "stop"
        }],
        "usage": { "prompt_tokens": 110, "completion_tokens": 48, "total_tokens": 158 }
    })
}

async fn setup_mock_llm_for_driver(state: &Arc<AppState>) -> MockServer {
    let server = MockServer::start().await;
    let mut conn = state.db.lock().unwrap();
    seed_builtin_skills(&conn).unwrap();
    let prov = upsert_provider(
        &conn,
        state.secrets.as_ref(),
        ProviderInput {
            id: None,
            name: "DriverM5Mock".to_string(),
            kind: ProviderKind::OpenaiCompatible,
            base_url: server.uri(),
            api_key: Some("sk-driver-m5".to_string()),
        },
    )
    .unwrap();
    save_fetched_models(&mut conn, &prov.id, &["mock-main".to_string()]).unwrap();
    set_model_caps(
        &conn,
        &prov.id,
        "mock-main",
        &ModelCaps {
            vision: false,
            json: true,
            tools: true,
            reasoning: false,
            context_window: Some(64_000),
        },
    )
    .unwrap();
    let mut roles = HashMap::new();
    roles.insert(
        ModelRole::Main,
        ModelRef {
            provider_id: prov.id,
            model: "mock-main".to_string(),
        },
    );
    set_settings(
        &conn,
        &AppSettings {
            ui_lang: "en-US".to_string(),
            output_lang: Some("en-US".to_string()),
            theme: Theme::Light,
            roles,
            pandoc_path: None,
            typst_path: None,
            onboarding_completed: false,
            ..AppSettings::default()
        },
    )
    .unwrap();
    server
}

fn find_chunk_id_on_page(state: &Arc<AppState>, material_id: &str, page: i32) -> Result<String, String> {
    let conn = state.db.lock().map_err(|_| "db lock".to_string())?;
    conn.query_row(
        "SELECT id FROM chunk WHERE material_id = ?1 AND page_start <= ?2 AND page_end >= ?2 ORDER BY ord ASC LIMIT 1",
        params![material_id, page],
        |r| r.get::<_, String>(0),
    )
    .map_err(|e| format!("Failed to find chunk on page {page} for {material_id}: {e}"))
}

fn populate_skills_bridge(state: &Arc<AppState>, patch: &mut BridgePatch) -> Result<(), String> {
    let conn = state.db.lock().map_err(|_| "db lock".to_string())?;
    let skills = skill_list(&conn).map_err(|e| e.to_string())?;
    let mut skill_details = HashMap::new();
    for s in &skills {
        let det = skill_get(&conn, &s.id).map_err(|e| e.to_string())?;
        skill_details.insert(s.id.clone(), serde_json::to_value(det).unwrap());
    }
    patch.skills = Some(
        skills
            .into_iter()
            .map(|s| serde_json::to_value(s).unwrap())
            .collect(),
    );
    patch.skill_details = Some(skill_details);

    let tasks = task_list(&conn, None, None).map_err(|e| e.to_string())?;
    let mut task_vals = Vec::with_capacity(tasks.len());
    for t in tasks {
        let det = task_get(&conn, &t.id).map_err(|e| e.to_string())?;
        task_vals.push(serde_json::to_value(det).unwrap());
    }
    patch.tasks = Some(task_vals);

    let summaries = artifacts_list(&conn, None, None, None, None).map_err(|e| e.to_string())?;
    let mut art_vals = Vec::with_capacity(summaries.len());
    let mut resolved = patch.resolved_chunks.take().unwrap_or_default();
    for s in summaries {
        let det = artifact_get(&conn, &s.id).map_err(|e| e.to_string())?;
        for (cid, rc) in &det.citations {
            resolved.insert(cid.clone(), serde_json::to_value(rc).unwrap());
        }
        art_vals.push(serde_json::to_value(&det).unwrap());
    }
    patch.artifacts = Some(art_vals);
    if !resolved.is_empty() {
        patch.resolved_chunks = Some(resolved);
    }
    Ok(())
}

pub(crate) async fn run_scenario(
    scenario: &str,
    state: &Arc<AppState>,
    fixtures: &HashMap<String, PathBuf>,
    patch: &mut BridgePatch,
) -> Result<bool, String> {
    match scenario {
        "T3-M5-01" => {
            let server = setup_mock_llm_for_driver(state).await;
            let pdf = fixture_str(fixtures, "calculus_pdf")?;
            let course = course_create(&state.db.lock().unwrap(), "M5 Skill Import Course", None)
                .map_err(|e| e.to_string())?;
            let mat = import_material(state, pdf, Some(course.id.clone()), Some(false), |_| {})
                .await
                .map_err(|e| e.to_string())?;
            let chunk_id = find_chunk_id_on_page(state, &mat.id, 5)?;

            let md = "---\nname: Formula Sheet\ndescription: Extract key equations with page citations\nstage: learn\nscope:\n  - material\n  - course\n---\n\n# Formula Sheet\n\nSummarize key formulas clearly.\n";
            let imported = skill_import_md(&state.db.lock().unwrap(), md, Some("formula-sheet.md"))
                .map_err(|e| e.to_string())?;

            Mock::given(method("POST"))
                .and(path("/chat/completions"))
                .respond_with(ResponseTemplate::new(200).set_body_json(openai_chat_json(&format!(
                    "# Formula Sheet\n\nTaylor expansion [[cite:{chunk_id}|p.5]]."
                ))))
                .mount(&server)
                .await;

            let tv = run_skill_task_to_completion(
                Arc::clone(state),
                RunSkillRequest {
                    skill_id: imported.id.clone(),
                    scope_kind: "material".to_string(),
                    scope_id: mat.id.clone(),
                    section_ids: None,
                    detail: None,
                    out_lang: Some("en-US".to_string()),
                    custom_prompt: None,
                    title: None,
                },
                noop_emitter(),
            )
            .await
            .map_err(|e| e.to_string())?;
            assert_eq!(tv.status, TaskStatus::Completed);
            let art_id = tv.artifact_id.ok_or("Missing artifact_id in T3-M5-01")?;

            patch.extra.insert("primaryCourseId".to_string(), serde_json::json!(course.id));
            patch.extra.insert("primaryMaterialId".to_string(), serde_json::json!(mat.id));
            patch.extra.insert("importedSkillId".to_string(), serde_json::json!(imported.id));
            patch.extra.insert("artifactId".to_string(), serde_json::json!(art_id));
            populate_skills_bridge(state, patch)?;
            Ok(true)
        }
        "T3-M5-02" => {
            let server = setup_mock_llm_for_driver(state).await;
            let pdf = fixture_str(fixtures, "calculus_pdf")?;
            let course = course_create(&state.db.lock().unwrap(), "M5 Toggle Gating", None)
                .map_err(|e| e.to_string())?;
            let mat = import_material(state, pdf, Some(course.id.clone()), Some(false), |_| {})
                .await
                .map_err(|e| e.to_string())?;
            let chunk_id = find_chunk_id_on_page(state, &mat.id, 5)?;

            let custom_slug = "custom.study-card-notes";
            {
                let conn = state.db.lock().unwrap();
                skill_save_custom(
                    &conn,
                    SaveCustomSkillInput {
                        slug: None,
                        id: Some(custom_slug.to_string()),
                        version: Some("1.0.0".to_string()),
                        stage: Some("learn".to_string()),
                        scope: Some(vec!["material".to_string(), "course".to_string()]),
                        name: Some(HashMap::from([
                            ("zh-CN".to_string(), "学习卡片笔记".to_string()),
                            ("en-US".to_string(), "Study Card Notes".to_string()),
                        ])),
                        description: Some(HashMap::from([
                            ("zh-CN".to_string(), "生成精简卡片".to_string()),
                            ("en-US".to_string(), "Generate compact study cards".to_string()),
                        ])),
                        detail_enabled: Some(false),
                        output_type: Some("document".to_string()),
                        definition_yaml: None,
                        prompt_templates: HashMap::from([
                            (
                                "prompts/main.zh-CN.md.j2".to_string(),
                                "<!-- KS_SYSTEM -->\n生成中文卡片\n<!-- KS_USER -->\n{{ ctx.output.formattedContext }}".to_string(),
                            ),
                            (
                                "prompts/main.en-US.md.j2".to_string(),
                                "<!-- KS_SYSTEM -->\nGenerate compact study cards.\n<!-- KS_USER -->\n{{ ctx.output.formattedContext }}".to_string(),
                            ),
                        ]),
                        enabled: Some(true),
                        skill_md: None,
                    },
                )
                .map_err(|e| e.to_string())?;

                let disabled = skill_toggle(&conn, custom_slug, false).map_err(|e| e.to_string())?;
                assert!(!disabled.enabled);
                let err = get_skill_bundle(&conn, custom_slug).unwrap_err();
                assert_eq!(err.code, "skill_invalid");
            }

            let runner_disabled = run_skill_task_to_completion(
                Arc::clone(state),
                RunSkillRequest {
                    skill_id: custom_slug.to_string(),
                    scope_kind: "material".to_string(),
                    scope_id: mat.id.clone(),
                    section_ids: None,
                    detail: None,
                    out_lang: Some("en-US".to_string()),
                    custom_prompt: None,
                    title: None,
                },
                noop_emitter(),
            )
            .await
            .unwrap_err();
            assert_eq!(runner_disabled.code, "skill_invalid");

            {
                let conn = state.db.lock().unwrap();
                let reenabled = skill_toggle(&conn, custom_slug, true).map_err(|e| e.to_string())?;
                assert!(reenabled.enabled);
            }

            Mock::given(method("POST"))
                .and(path("/chat/completions"))
                .respond_with(ResponseTemplate::new(200).set_body_json(openai_chat_json(&format!(
                    "# Study Cards\n\nCard 1 [[cite:{chunk_id}|p.5]]."
                ))))
                .mount(&server)
                .await;

            let tv = run_skill_task_to_completion(
                Arc::clone(state),
                RunSkillRequest {
                    skill_id: custom_slug.to_string(),
                    scope_kind: "material".to_string(),
                    scope_id: mat.id.clone(),
                    section_ids: None,
                    detail: None,
                    out_lang: Some("en-US".to_string()),
                    custom_prompt: None,
                    title: None,
                },
                noop_emitter(),
            )
            .await
            .map_err(|e| e.to_string())?;
            assert_eq!(tv.status, TaskStatus::Completed);

            patch.extra.insert("primaryCourseId".to_string(), serde_json::json!(course.id));
            patch.extra.insert("primaryMaterialId".to_string(), serde_json::json!(mat.id));
            patch.extra.insert("customSkillId".to_string(), serde_json::json!(custom_slug));
            patch.extra.insert("disabledSkillRejected".to_string(), serde_json::json!(true));
            patch.extra.insert("artifactId".to_string(), serde_json::json!(tv.artifact_id));
            populate_skills_bridge(state, patch)?;
            Ok(true)
        }
        "T4-M5-01" => {
            let server = setup_mock_llm_for_driver(state).await;
            let pdf = fixture_str(fixtures, "calculus_pdf")?;
            let course = course_create(&state.db.lock().unwrap(), "M5 Import Execute Export", None)
                .map_err(|e| e.to_string())?;
            let mat = import_material(state, pdf, Some(course.id.clone()), Some(false), |_| {})
                .await
                .map_err(|e| e.to_string())?;
            let chunk_id = find_chunk_id_on_page(state, &mat.id, 5)?;

            let md = "---\nname: Jinja Safe Theorems\ndescription: Summarize theorems preserving Jinja-like literals\nstage: learn\nscope:\n  - material\n  - course\n---\n\n# Theorem Notes\n\nPreserve syntax `{{ literal_expr }}` and `{% endraw %}` verbatim.\n";
            let imported = skill_import_md(&state.db.lock().unwrap(), md, Some("jinja-safe.md"))
                .map_err(|e| e.to_string())?;

            Mock::given(method("POST"))
                .and(path("/chat/completions"))
                .respond_with(ResponseTemplate::new(200).set_body_json(openai_chat_json(&format!(
                    "# Theorem Notes\n\nTaylor theorem [[cite:{chunk_id}|p.5]]."
                ))))
                .mount(&server)
                .await;

            let tv = run_skill_task_to_completion(
                Arc::clone(state),
                RunSkillRequest {
                    skill_id: imported.id.clone(),
                    scope_kind: "material".to_string(),
                    scope_id: mat.id.clone(),
                    section_ids: None,
                    detail: None,
                    out_lang: Some("en-US".to_string()),
                    custom_prompt: None,
                    title: None,
                },
                noop_emitter(),
            )
            .await
            .map_err(|e| e.to_string())?;
            assert_eq!(tv.status, TaskStatus::Completed);
            let art_id = tv.artifact_id.ok_or("Missing artifact_id in T4-M5-01")?;

            let reqs = server.received_requests().await.unwrap();
            let req_body = String::from_utf8_lossy(&reqs[0].body);
            assert!(
                req_body.contains("{{ literal_expr }}") && req_body.contains("{% endraw %}"),
                "Expected imported SKILL.md Jinja literals preserved in prompt"
            );

            let md_out = state.data_dir.join("t4_m5_01.md");
            export_artifact(
                state.as_ref(),
                ExportArtifactRequest {
                    format: ExportFormat::Markdown,
                    artifact_ids: vec![art_id.clone()],
                    output_path: md_out.to_string_lossy().to_string(),
                    include_citations: true,
                    title: Some("Imported Skill Export".to_string()),
                    venue: None,
                    project_id: None,
                },
            )
            .await
            .map_err(|e| e.to_string())?;

            let mut exports = HashMap::new();
            exports.insert("markdown".to_string(), md_out.to_string_lossy().to_string());
            patch.export_paths = Some(exports);
            patch.extra.insert("primaryCourseId".to_string(), serde_json::json!(course.id));
            patch.extra.insert("primaryMaterialId".to_string(), serde_json::json!(mat.id));
            patch.extra.insert("importedSkillId".to_string(), serde_json::json!(imported.id));
            patch.extra.insert("artifactId".to_string(), serde_json::json!(art_id));
            patch.extra.insert("jinjaTokensPreserved".to_string(), serde_json::json!(true));
            populate_skills_bridge(state, patch)?;
            Ok(true)
        }
        "T4-M5-02" => {
            let server = setup_mock_llm_for_driver(state).await;
            let pdf = fixture_str(fixtures, "calculus_pdf")?;
            let course = course_create(&state.db.lock().unwrap(), "M5 Builtin Duplicate Guardrails", None)
                .map_err(|e| e.to_string())?;
            let mat = import_material(state, pdf, Some(course.id.clone()), Some(false), |_| {})
                .await
                .map_err(|e| e.to_string())?;
            let chunk_id = find_chunk_id_on_page(state, &mat.id, 5)?;

            let dup_id = {
                let conn = state.db.lock().unwrap();
                let builtin = skill_get(&conn, "ks.learn.lecture-notes").map_err(|e| e.to_string())?;
                let reimported = skill_import_md(&conn, &builtin.skill_md, None)
                    .map_err(|e| e.to_string())?;

                let edited = skill_save_custom(
                    &conn,
                    SaveCustomSkillInput {
                        slug: Some(reimported.id.clone()),
                        id: Some(reimported.id.clone()),
                        version: Some("1.2.0".to_string()),
                        stage: Some("learn".to_string()),
                        scope: Some(vec!["material".to_string(), "course".to_string()]),
                        name: Some(HashMap::from([
                            ("zh-CN".to_string(), "定制讲义".to_string()),
                            ("en-US".to_string(), "Custom Lecture Notes".to_string()),
                        ])),
                        description: Some(HashMap::from([
                            ("zh-CN".to_string(), "由内置复制并编辑".to_string()),
                            ("en-US".to_string(), "Duplicated from builtin and customized".to_string()),
                        ])),
                        detail_enabled: Some(false),
                        output_type: Some("document".to_string()),
                        definition_yaml: None,
                        prompt_templates: HashMap::from([
                            (
                                "prompts/main.zh-CN.md.j2".to_string(),
                                "<!-- KS_SYSTEM -->\n定制中文讲义\n<!-- KS_USER -->\n{{ ctx.output.formattedContext }}".to_string(),
                            ),
                            (
                                "prompts/main.en-US.md.j2".to_string(),
                                "<!-- KS_SYSTEM -->\nCustom lecture notes instructions.\n<!-- KS_USER -->\n{{ ctx.output.formattedContext }}".to_string(),
                            ),
                        ]),
                        enabled: Some(true),
                        skill_md: None,
                    },
                )
                .map_err(|e| e.to_string())?;

                // Toggle builtin visibility off & verify builtin delete guardrail
                let toggled_builtin = skill_toggle(&conn, "ks.learn.lecture-notes", false)
                    .map_err(|e| e.to_string())?;
                assert!(!toggled_builtin.enabled);
                let del_builtin = skill_delete_custom(&conn, "ks.learn.lecture-notes").unwrap_err();
                assert_eq!(del_builtin.code, "skill_invalid");

                // Create & delete a disposable custom skill to exercise delete cleanup
                let temp = skill_save_custom(
                    &conn,
                    SaveCustomSkillInput {
                        slug: None,
                        id: Some("custom.temp-delete-check".to_string()),
                        version: Some("1.0.0".to_string()),
                        stage: Some("learn".to_string()),
                        scope: Some(vec!["material".to_string()]),
                        name: Some(HashMap::from([("en-US".to_string(), "Temp Delete".to_string())])),
                        description: None,
                        detail_enabled: Some(false),
                        output_type: Some("document".to_string()),
                        definition_yaml: None,
                        prompt_templates: HashMap::from([
                            ("prompts/main.zh-CN.md.j2".to_string(), "临时".to_string()),
                            ("prompts/main.en-US.md.j2".to_string(), "Temp".to_string()),
                        ]),
                        enabled: Some(true),
                        skill_md: None,
                    },
                )
                .map_err(|e| e.to_string())?;
                skill_delete_custom(&conn, &temp.id).map_err(|e| e.to_string())?;
                assert_eq!(skill_get(&conn, &temp.id).unwrap_err().code, "skill_not_found");

                edited.id
            };

            Mock::given(method("POST"))
                .and(path("/chat/completions"))
                .respond_with(ResponseTemplate::new(200).set_body_json(openai_chat_json(&format!(
                    "# Custom Lecture Notes\n\nCustomized notes [[cite:{chunk_id}|p.5]]."
                ))))
                .mount(&server)
                .await;

            let tv = run_skill_task_to_completion(
                Arc::clone(state),
                RunSkillRequest {
                    skill_id: dup_id.clone(),
                    scope_kind: "material".to_string(),
                    scope_id: mat.id.clone(),
                    section_ids: None,
                    detail: None,
                    out_lang: Some("en-US".to_string()),
                    custom_prompt: None,
                    title: None,
                },
                noop_emitter(),
            )
            .await
            .map_err(|e| e.to_string())?;
            assert_eq!(tv.status, TaskStatus::Completed);

            patch.extra.insert("primaryCourseId".to_string(), serde_json::json!(course.id));
            patch.extra.insert("primaryMaterialId".to_string(), serde_json::json!(mat.id));
            patch.extra.insert("customizedSkillId".to_string(), serde_json::json!(dup_id));
            patch.extra.insert("builtinDeleteRejected".to_string(), serde_json::json!(true));
            patch.extra.insert("tempDeleteCleaned".to_string(), serde_json::json!(true));
            patch.extra.insert("artifactId".to_string(), serde_json::json!(tv.artifact_id));
            populate_skills_bridge(state, patch)?;
            Ok(true)
        }
        _ => Ok(false),
    }
}
