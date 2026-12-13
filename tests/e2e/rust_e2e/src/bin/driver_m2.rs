#![allow(dead_code, unused_imports)]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use knowstar_lib::db::now_millis;
use knowstar_lib::llm::ModelCaps;
use knowstar_lib::materials::course_create;
use knowstar_lib::providers::{
    ProviderInput, ProviderKind, save_fetched_models, set_model_caps, upsert_provider,
};
use knowstar_lib::settings::{AppSettings, ModelRef, ModelRole, Theme, get_settings, set_settings};
use knowstar_lib::skills::{seed_builtin_skills, skill_list};
use knowstar_lib::state::AppState;
use knowstar_lib::tasks::{
    RunSkillRequest, TaskStatus, TaskStepStatus, artifact_delete, artifacts_list,
    estimate_skill_cost, knowledge_points_list, recover_interrupted_tasks,
    resume_task_to_completion, retry_failed_task_to_completion, run_skill_task_to_completion,
    task_get, task_list, artifact_get,
};
use rusqlite::{Connection, params};
use uuid::Uuid;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

use super::BridgePatch;

#[cfg(any(feature = "m2_b", feature = "m2"))]
mod m2_impl {
    use super::*;
    #[cfg(feature = "m2_d")]
    use knowstar_lib::export::{
        ExportArtifactRequest, ExportFormat, export_artifact, export_check_tools,
    };

    struct SeqResponder {
        calls: Arc<AtomicUsize>,
        bodies: Vec<(u16, Option<&'static str>, String)>,
    }

    impl Respond for SeqResponder {
        fn respond(&self, _req: &Request) -> ResponseTemplate {
            let idx = self.calls.fetch_add(1, Ordering::SeqCst);
            let (status, retry_after, body) = self
                .bodies
                .get(idx)
                .unwrap_or_else(|| self.bodies.last().unwrap());
            let mut tpl = ResponseTemplate::new(*status).set_body_string(body.clone());
            if let Some(ra) = retry_after {
                tpl = tpl.insert_header("Retry-After", *ra);
            }
            tpl
        }
    }

    fn openai_body(content: &str, pt: u64, ct: u64) -> String {
        serde_json::json!({
            "choices": [{"message": {"content": content}}],
            "usage": {"prompt_tokens": pt, "completion_tokens": ct}
        })
        .to_string()
    }

    fn anthropic_body(content: &str, pt: u64, ct: u64) -> String {
        serde_json::json!({
            "content": [{"type": "text", "text": content}],
            "usage": {"input_tokens": pt, "output_tokens": ct}
        })
        .to_string()
    }

    fn gemini_body(content: &str, pt: u64, ct: u64) -> String {
        serde_json::json!({
            "candidates": [{"content": {"parts": [{"text": content}]}}],
            "usageMetadata": {"promptTokenCount": pt, "candidatesTokenCount": ct}
        })
        .to_string()
    }

    struct SeededBook {
        course_id: String,
        material_id: String,
        section_ids: Vec<String>,
        chunk_ids: Vec<String>,
    }

    fn ensure_pdf_file(
        data_dir: &Path,
        material_id: &str,
        fixtures: &HashMap<String, PathBuf>,
    ) -> Result<PathBuf, String> {
        let materials_dir = data_dir.join("materials");
        std::fs::create_dir_all(&materials_dir).map_err(|e| e.to_string())?;
        let dest = materials_dir.join(format!("{material_id}.pdf"));
        if let Some(p) = fixtures.get("textbook_200p_pdf")
            && p.is_file()
        {
            std::fs::copy(p, &dest).map_err(|e| e.to_string())?;
            return Ok(dest);
        }
        std::fs::write(&dest, b"%PDF-1.4\n%Fallback\n%%EOF\n").map_err(|e| e.to_string())?;
        Ok(dest)
    }

    fn seed_book(
        conn: &Connection,
        data_dir: &Path,
        fixtures: &HashMap<String, PathBuf>,
        chapters: usize,
    ) -> Result<SeededBook, String> {
        seed_builtin_skills(conn).map_err(|e| e.to_string())?;
        let course = course_create(conn, "Engineering Mathematics", Some("200p Textbook"))
            .map_err(|e| e.to_string())?;
        let now = now_millis();
        let material_id = Uuid::now_v7().to_string();
        let pdf_path = ensure_pdf_file(data_dir, &material_id, fixtures)?;

        conn.execute(
            "INSERT INTO material (
                id, course_id, kind, title, file_path, sha256, page_count,
                parse_status, lang, vision_used, warnings_json, created_at, updated_at
             ) VALUES (?1, ?2, 'pdf', 'Textbook 200p', ?3, ?4, 200, 'ready', 'en', 0, '[]', ?5, ?5)",
            params![
                material_id,
                course.id,
                pdf_path.to_string_lossy().to_string(),
                Uuid::now_v7().to_string(),
                now
            ],
        )
        .map_err(|e| e.to_string())?;

        let mut section_ids = Vec::with_capacity(chapters);
        let mut chunk_ids = Vec::with_capacity(chapters);
        for ch in 0..chapters {
            let sid = Uuid::now_v7().to_string();
            let p_start = (ch * 20 + 1) as i32;
            let p_end = ((ch + 1) * 20) as i32;
            let title = format!("Chapter {}: Topic {}", ch + 1, ch + 1);
            conn.execute(
                "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
                 VALUES (?1, ?2, NULL, ?3, 1, ?4, ?5, ?6)",
                params![sid, material_id, ch as i64, title, p_start, p_end],
            )
            .map_err(|e| e.to_string())?;

            let cid = Uuid::now_v7().to_string();
            let bbox = serde_json::json!([{"page": p_start, "bbox": [54, 140, 494, 232]}]).to_string();
            let text = format!(
                "KS_TB200_CH{:02}_P{:03} Core theorem det(A - lambda I) = 0 and Taylor series f(x+h) = f(x) + h f'(x).",
                ch + 1,
                p_start
            );
            conn.execute(
                "INSERT INTO chunk (id, material_id, section_id, ord, page_start, page_end, bbox_json, text, token_count)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 220)",
                params![cid, material_id, sid, ch as i64, p_start, p_end, bbox, text],
            )
            .map_err(|e| e.to_string())?;
            section_ids.push(sid);
            chunk_ids.push(cid);
        }

        Ok(SeededBook {
            course_id: course.id,
            material_id,
            section_ids,
            chunk_ids,
        })
    }

    fn setup_providers(
        state: &AppState,
        main_kind: ProviderKind,
        main_url: &str,
        main_model: &str,
        reasoner: Option<(ProviderKind, &str, &str)>,
        ui_lang: &str,
        output_lang: Option<&str>,
    ) -> Result<(), String> {
        let mut conn = state.db.lock().map_err(|_| "db lock".to_string())?;
        let p_main = upsert_provider(
            &conn,
            state.secrets.as_ref(),
            ProviderInput {
                id: None,
                name: "DriverMain".to_string(),
                kind: main_kind,
                base_url: main_url.to_string(),
                api_key: Some("sk-driver-main".to_string()),
            },
        )
        .map_err(|e| e.to_string())?;
        save_fetched_models(&mut conn, &p_main.id, &[main_model.to_string()])
            .map_err(|e| e.to_string())?;
        set_model_caps(
            &conn,
            &p_main.id,
            main_model,
            &ModelCaps {
                vision: true,
                json: true,
                tools: true,
                reasoning: false,
                context_window: Some(200_000),
            },
        )
        .map_err(|e| e.to_string())?;

        let mut roles = HashMap::new();
        roles.insert(
            ModelRole::Main,
            ModelRef {
                provider_id: p_main.id.clone(),
                model: main_model.to_string(),
            },
        );

        if let Some((rk, rurl, rmodel)) = reasoner {
            let p_res = upsert_provider(
                &conn,
                state.secrets.as_ref(),
                ProviderInput {
                    id: None,
                    name: "DriverReasoner".to_string(),
                    kind: rk,
                    base_url: rurl.to_string(),
                    api_key: Some("sk-driver-reasoner".to_string()),
                },
            )
            .map_err(|e| e.to_string())?;
            save_fetched_models(&mut conn, &p_res.id, &[rmodel.to_string()])
                .map_err(|e| e.to_string())?;
            roles.insert(
                ModelRole::Reasoner,
                ModelRef {
                    provider_id: p_res.id,
                    model: rmodel.to_string(),
                },
            );
        }

        set_settings(
            &conn,
            &AppSettings {
                ui_lang: ui_lang.to_string(),
                output_lang: output_lang.map(ToOwned::to_owned),
                theme: Theme::Light,
                roles,
                pandoc_path: None,
                typst_path: None,
                onboarding_completed: false,
                ..AppSettings::default()
            },
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    fn write_sample_png(data_dir: &Path) -> Result<PathBuf, String> {
        std::fs::create_dir_all(data_dir).map_err(|e| e.to_string())?;
        let img_path = data_dir.join("diagram.png");
        if !img_path.is_file() {
            const VALID_1X1_PNG: &[u8] = &[
                0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48,
                0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00,
                0x00, 0x90, 0x77, 0x53, 0xde, 0x00, 0x00, 0x00, 0x0c, 0x49, 0x44, 0x41, 0x54, 0x78,
                0x9c, 0x63, 0xf8, 0xcf, 0xc0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0xc9, 0xfe, 0x92,
                0xef, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
            ];
            std::fs::write(&img_path, VALID_1X1_PNG).map_err(|e| e.to_string())?;
        }
        Ok(img_path)
    }

    #[cfg(feature = "m2_d")]
    async fn write_exports(
        state: &Arc<AppState>,
        out_dir: &Path,
        stem: &str,
        artifact_ids: &[String],
    ) -> Result<HashMap<String, String>, String> {
        std::fs::create_dir_all(out_dir).map_err(|e| e.to_string())?;
        let mut map = HashMap::new();

        let md_path = out_dir.join(format!("{stem}.md"));
        export_artifact(
            state.as_ref(),
            ExportArtifactRequest {
                format: ExportFormat::Markdown,
                artifact_ids: artifact_ids.to_vec(),
                output_path: md_path.to_string_lossy().to_string(),
                include_citations: true,
                title: None,
                venue: None,
                project_id: None,
            },
        )
        .await
        .map_err(|e| e.to_string())?;
        map.insert("markdown".to_string(), md_path.to_string_lossy().to_string());

        let zip_path = out_dir.join(format!("{stem}.zip"));
        export_artifact(
            state.as_ref(),
            ExportArtifactRequest {
                format: ExportFormat::MarkdownZip,
                artifact_ids: artifact_ids.to_vec(),
                output_path: zip_path.to_string_lossy().to_string(),
                include_citations: true,
                title: None,
                venue: None,
                project_id: None,
            },
        )
        .await
        .map_err(|e| e.to_string())?;
        map.insert(
            "markdown_zip".to_string(),
            zip_path.to_string_lossy().to_string(),
        );

        let tools = export_check_tools(state.as_ref())
            .await
            .map_err(|e| e.to_string())?;
        if tools.pandoc_available {
            let docx_path = out_dir.join(format!("{stem}.docx"));
            export_artifact(
                state.as_ref(),
                ExportArtifactRequest {
                    format: ExportFormat::Docx,
                    artifact_ids: artifact_ids.to_vec(),
                    output_path: docx_path.to_string_lossy().to_string(),
                    include_citations: true,
                    title: None,
                    venue: None,
                    project_id: None,
                },
            )
            .await
            .map_err(|e| e.to_string())?;
            map.insert("docx".to_string(), docx_path.to_string_lossy().to_string());

            if tools.typst_available {
                let pdf_path = out_dir.join(format!("{stem}.pdf"));
                export_artifact(
                    state.as_ref(),
                    ExportArtifactRequest {
                        format: ExportFormat::Pdf,
                        artifact_ids: artifact_ids.to_vec(),
                        output_path: pdf_path.to_string_lossy().to_string(),
                        include_citations: true,
                        title: None,
                        venue: None,
                        project_id: None,
                    },
                )
                .await
                .map_err(|e| e.to_string())?;
                map.insert("pdf".to_string(), pdf_path.to_string_lossy().to_string());
            }
        }

        Ok(map)
    }

    fn populate_bridge(conn: &Connection, patch: &mut BridgePatch) -> Result<(), String> {
        let skills = skill_list(conn).map_err(|e| e.to_string())?;
        patch.skills = Some(
            skills
                .into_iter()
                .map(|s| serde_json::to_value(s).unwrap())
                .collect(),
        );

        let tasks = task_list(conn, None, None).map_err(|e| e.to_string())?;
        let mut task_details = Vec::with_capacity(tasks.len());
        for t in tasks {
            let det = task_get(conn, &t.id).map_err(|e| e.to_string())?;
            task_details.push(serde_json::to_value(det).unwrap());
        }
        patch.tasks = Some(task_details);

        let kps = knowledge_points_list(conn, None, None).map_err(|e| e.to_string())?;
        patch.knowledge_points = Some(
            kps.into_iter()
                .map(|kp| serde_json::to_value(kp).unwrap())
                .collect(),
        );

        let summaries = artifacts_list(conn, None, None, None, None).map_err(|e| e.to_string())?;
        let mut art_vals = Vec::with_capacity(summaries.len());
        let mut resolved_map: HashMap<String, serde_json::Value> = HashMap::new();
        for s in summaries {
            let det = artifact_get(conn, &s.id).map_err(|e| e.to_string())?;
            for (cid, rc) in &det.citations {
                resolved_map.insert(cid.clone(), serde_json::to_value(rc).unwrap());
            }
            art_vals.push(serde_json::to_value(&det).unwrap());
        }
        patch.artifacts = Some(art_vals);
        patch.resolved_chunks = Some(resolved_map);
        Ok(())
    }

    pub async fn run(
        scenario: &str,
        state: &Arc<AppState>,
        fixtures: &HashMap<String, PathBuf>,
        patch: &mut BridgePatch,
    ) -> Result<bool, String> {
        let handled = match scenario {
            "T3-M2-01" | "T3-M2-02" | "T3-M2-03" | "T3-M2-04" | "T3-M2-05" | "T3-M2-06"
            | "T3-M2-07" | "T3-M2-08" | "T3-M2-09" | "T3-M2-10" | "T3-M2-11" | "T3-M2-12"
            | "T3-M2-13" | "T3-M2-14" | "T3-M2-15" => {
                run_tier3(scenario, state, fixtures, patch).await?;
                true
            }
            "T4-M2-01" | "T4-M2-02" | "T4-M2-03" | "T4-M2-04" | "T4-M2-05" | "T4-M2-06" => {
                run_tier4(scenario, state, fixtures, patch).await?;
                true
            }
            _ => false,
        };
        if handled {
            let conn = state.db.lock().map_err(|_| "db lock".to_string())?;
            populate_bridge(&conn, patch)?;
        }
        Ok(handled)
    }

    async fn run_tier3(
        scenario: &str,
        state: &Arc<AppState>,
        fixtures: &HashMap<String, PathBuf>,
        patch: &mut BridgePatch,
    ) -> Result<(), String> {
        let server = MockServer::start().await;
        let book = {
            let conn = state.db.lock().map_err(|_| "db lock".to_string())?;
            seed_book(&conn, &state.data_dir, fixtures, 3)?
        };

        match scenario {
            "T3-M2-01" | "T3-M2-02" => {
                let kp_json = serde_json::json!({
                    "knowledgePoints": [
                        {
                            "title": "Characteristic Polynomial",
                            "summary": "Roots of det(A - lambda I) = 0",
                            "difficulty": 3,
                            "importance": 5,
                            "tags": ["linear-algebra"],
                            "sectionId": book.section_ids[0],
                            "chunkIds": [book.chunk_ids[0]],
                            "prerequisites": []
                        },
                        {
                            "title": "Taylor Approximation",
                            "summary": "f(x+h) = f(x) + h f'(x)",
                            "difficulty": 4,
                            "importance": 5,
                            "tags": ["calculus"],
                            "sectionId": book.section_ids[1],
                            "chunkIds": [book.chunk_ids[1]],
                            "prerequisites": ["Characteristic Polynomial"]
                        }
                    ]
                })
                .to_string();
                let calls = Arc::new(AtomicUsize::new(0));
                Mock::given(method("POST"))
                    .and(path("/v1/messages"))
                    .respond_with(SeqResponder {
                        calls,
                        bodies: vec![
                            (429, Some("0"), "rate limit".to_string()),
                            (200, None, anthropic_body("{malformed", 10, 4)),
                            (200, None, anthropic_body(&kp_json, 40, 35)),
                        ],
                    })
                    .mount(&server)
                    .await;
                setup_providers(
                    state,
                    ProviderKind::Anthropic,
                    &server.uri(),
                    "claude-sonnet-4-20250514",
                    None,
                    "en-US",
                    None,
                )?;
                let view = run_skill_task_to_completion(
                    Arc::clone(state),
                    RunSkillRequest {
                        skill_id: "ks.learn.extract-kp".to_string(),
                        scope_kind: "material".to_string(),
                        scope_id: book.material_id.clone(),
                        section_ids: None,
                        detail: None,
                        out_lang: Some("en-US".to_string()),
                        custom_prompt: None,
                        title: None,
                    },
                    Arc::new(|_| {}),
                )
                .await
                .map_err(|e| e.to_string())?;
                assert_eq!(view.status, TaskStatus::Completed);
            }
            "T3-M2-03" | "T3-M2-15" => {
                Mock::given(method("POST"))
                    .and(path("/v1/messages"))
                    .respond_with(ResponseTemplate::new(200).set_body_string(anthropic_body(
                        &format!("# 第一章讲义\n\n核心定理 [[cite:{}|p.1]]。", book.chunk_ids[0]),
                        45,
                        30,
                    )))
                    .mount(&server)
                    .await;
                Mock::given(method("POST"))
                    .and(path("/v1beta/models/gemini-2.5-pro:generateContent"))
                    .respond_with(ResponseTemplate::new(200).set_body_string(gemini_body(
                        &format!(
                            "# 第一章核查讲义\n\n严格推导 $\\det(A - \\lambda I) = 0$ [[cite:{}|p.1]]。",
                            book.chunk_ids[0]
                        ),
                        55,
                        40,
                    )))
                    .mount(&server)
                    .await;
                setup_providers(
                    state,
                    ProviderKind::Anthropic,
                    &server.uri(),
                    "claude-sonnet-4-20250514",
                    Some((ProviderKind::Gemini, &server.uri(), "gemini-2.5-pro")),
                    "en-US",
                    Some("zh-CN"),
                )?;
                let est = {
                    let conn = state.db.lock().map_err(|_| "db lock".to_string())?;
                    estimate_skill_cost(
                        &conn,
                        state.secrets.as_ref(),
                        &RunSkillRequest {
                            skill_id: "ks.learn.lecture-notes".to_string(),
                            scope_kind: "material".to_string(),
                            scope_id: book.material_id.clone(),
                            section_ids: Some(vec![book.section_ids[0].clone()]),
                            detail: Some("deep".to_string()),
                            out_lang: None,
                            custom_prompt: Some("强调证明".to_string()),
                            title: None,
                        },
                    )
                    .map_err(|e| e.to_string())?
                };
                patch.extra.insert(
                    "estimatedCost".to_string(),
                    serde_json::to_value(&est).unwrap(),
                );
                let view = run_skill_task_to_completion(
                    Arc::clone(state),
                    RunSkillRequest {
                        skill_id: "ks.learn.lecture-notes".to_string(),
                        scope_kind: "material".to_string(),
                        scope_id: book.material_id.clone(),
                        section_ids: Some(vec![book.section_ids[0].clone()]),
                        detail: Some("deep".to_string()),
                        out_lang: None,
                        custom_prompt: Some("强调证明".to_string()),
                        title: None,
                    },
                    Arc::new(|_| {}),
                )
                .await
                .map_err(|e| e.to_string())?;
                assert_eq!(view.status, TaskStatus::Completed);
            }
            "T3-M2-08" | "T3-M2-14" => {
                let calls = Arc::new(AtomicUsize::new(0));
                let ch2_calls = Arc::new(AtomicUsize::new(0));
                struct Chapter2FailResponder {
                    calls: Arc<AtomicUsize>,
                    ch2_calls: Arc<AtomicUsize>,
                }
                impl Respond for Chapter2FailResponder {
                    fn respond(&self, req: &Request) -> ResponseTemplate {
                        self.calls.fetch_add(1, Ordering::SeqCst);
                        let body = String::from_utf8_lossy(&req.body);
                        if body.contains("Target Chapter: Chapter 2: Topic 2") {
                            let n = self.ch2_calls.fetch_add(1, Ordering::SeqCst);
                            if n < 4 {
                                return ResponseTemplate::new(500)
                                    .set_body_string(format!("crash ch2 attempt {n}"));
                            }
                            return ResponseTemplate::new(200)
                                .set_body_string(openai_body("# Ch2 Resumed", 20, 10));
                        }
                        if body.contains("Target Chapter: Chapter 3: Topic 3") {
                            return ResponseTemplate::new(200)
                                .set_body_string(openai_body("# Ch3", 20, 10));
                        }
                        ResponseTemplate::new(200).set_body_string(openai_body("# Ch1", 20, 10))
                    }
                }
                // LlmGateway::new has max_retries=3 (4 attempts on HTTP 500), so fail 4 times on ch2
                Mock::given(method("POST"))
                    .and(path("/chat/completions"))
                    .respond_with(Chapter2FailResponder {
                        calls: Arc::clone(&calls),
                        ch2_calls,
                    })
                    .mount(&server)
                    .await;
                setup_providers(
                    state,
                    ProviderKind::OpenaiCompatible,
                    &server.uri(),
                    "gpt-4o",
                    None,
                    "en-US",
                    None,
                )?;
                let _ = run_skill_task_to_completion(
                    Arc::clone(state),
                    RunSkillRequest {
                        skill_id: "ks.learn.lecture-notes".to_string(),
                        scope_kind: "material".to_string(),
                        scope_id: book.material_id.clone(),
                        section_ids: None,
                        detail: Some("brief".to_string()),
                        out_lang: Some("en-US".to_string()),
                        custom_prompt: None,
                        title: None,
                    },
                    Arc::new(|_| {}),
                )
                .await
                .unwrap_err();
                let tid = {
                    let conn = state.db.lock().map_err(|_| "db lock".to_string())?;
                    let tid = task_list(&conn, None, None).unwrap()[0].id.clone();
                    if scenario == "T3-M2-08" {
                        conn.execute("UPDATE task SET status = 'running' WHERE id = ?1", [&tid])
                            .unwrap();
                        conn.execute(
                            "UPDATE task_step SET status = 'running' WHERE task_id = ?1 AND status = 'failed'",
                            [&tid],
                        )
                        .unwrap();
                        recover_interrupted_tasks(&conn).unwrap();
                    }
                    tid
                };
                let done = if scenario == "T3-M2-08" {
                    resume_task_to_completion(Arc::clone(state), tid.clone(), Arc::new(|_| {})).await
                } else {
                    retry_failed_task_to_completion(Arc::clone(state), tid.clone(), Arc::new(|_| {})).await
                }
                .map_err(|e| e.to_string())?;
                assert_eq!(done.status, TaskStatus::Completed);
                let det = {
                    let conn = state.db.lock().map_err(|_| "db lock".to_string())?;
                    task_get(&conn, &tid).map_err(|e| e.to_string())?
                };
                let ch1_draft = det
                    .steps
                    .iter()
                    .find(|s| s.step_key == "chapters:0:draft")
                    .unwrap();
                assert_eq!(ch1_draft.attempts, 1, "completed ch1 must not re-run");
                patch.extra.insert(
                    "llmCalls".to_string(),
                    serde_json::json!(calls.load(Ordering::SeqCst)),
                );
            }
            "T3-M2-04" => {
                let reasoner_calls = Arc::new(AtomicUsize::new(0));
                struct ReasonerCounter {
                    calls: Arc<AtomicUsize>,
                    body: String,
                }
                impl Respond for ReasonerCounter {
                    fn respond(&self, _req: &Request) -> ResponseTemplate {
                        self.calls.fetch_add(1, Ordering::SeqCst);
                        ResponseTemplate::new(200).set_body_string(self.body.clone())
                    }
                }
                Mock::given(method("POST"))
                    .and(path("/v1/messages"))
                    .respond_with(ResponseTemplate::new(200).set_body_string(anthropic_body(
                        &format!("# Ch1 Draft\n\nIdentity [[cite:{}|p.1]].", book.chunk_ids[0]),
                        40,
                        25,
                    )))
                    .mount(&server)
                    .await;
                Mock::given(method("POST"))
                    .and(path("/v1beta/models/gemini-2.5-pro:generateContent"))
                    .respond_with(ReasonerCounter {
                        calls: Arc::clone(&reasoner_calls),
                        body: gemini_body(
                            &format!(
                                "# Ch1 Fact-Checked\n\nVerified $\\det(A - \\lambda I) = 0$ [[cite:{}|p.1]].",
                                book.chunk_ids[0]
                            ),
                            60,
                            35,
                        ),
                    })
                    .mount(&server)
                    .await;
                setup_providers(
                    state,
                    ProviderKind::Anthropic,
                    &server.uri(),
                    "claude-sonnet-4-20250514",
                    Some((ProviderKind::Gemini, &server.uri(), "gemini-2.5-pro")),
                    "en-US",
                    Some("en-US"),
                )?;

                let brief_view = run_skill_task_to_completion(
                    Arc::clone(state),
                    RunSkillRequest {
                        skill_id: "ks.learn.lecture-notes".to_string(),
                        scope_kind: "material".to_string(),
                        scope_id: book.material_id.clone(),
                        section_ids: Some(vec![book.section_ids[0].clone()]),
                        detail: Some("brief".to_string()),
                        out_lang: Some("en-US".to_string()),
                        custom_prompt: None,
                        title: Some("Brief Branch".to_string()),
                    },
                    Arc::new(|_| {}),
                )
                .await
                .map_err(|e| e.to_string())?;
                assert_eq!(brief_view.status, TaskStatus::Completed);
                let brief_det = {
                    let conn = state.db.lock().map_err(|_| "db lock".to_string())?;
                    task_get(&conn, &brief_view.id).map_err(|e| e.to_string())?
                };
                let brief_check = brief_det
                    .steps
                    .iter()
                    .find(|s| s.step_key == "chapters:0:check")
                    .unwrap();
                assert_eq!(brief_check.status, TaskStepStatus::Skipped);

                let deep_view = run_skill_task_to_completion(
                    Arc::clone(state),
                    RunSkillRequest {
                        skill_id: "ks.learn.lecture-notes".to_string(),
                        scope_kind: "material".to_string(),
                        scope_id: book.material_id.clone(),
                        section_ids: Some(vec![book.section_ids[0].clone()]),
                        detail: Some("deep".to_string()),
                        out_lang: Some("en-US".to_string()),
                        custom_prompt: None,
                        title: Some("Deep Fact-Checked".to_string()),
                    },
                    Arc::new(|_| {}),
                )
                .await
                .map_err(|e| e.to_string())?;
                assert_eq!(deep_view.status, TaskStatus::Completed);
                let deep_det = {
                    let conn = state.db.lock().map_err(|_| "db lock".to_string())?;
                    task_get(&conn, &deep_view.id).map_err(|e| e.to_string())?
                };
                let deep_check = deep_det
                    .steps
                    .iter()
                    .find(|s| s.step_key == "chapters:0:check")
                    .unwrap();
                assert_eq!(deep_check.status, TaskStepStatus::Completed);

                patch.extra.insert(
                    "deepTaskId".to_string(),
                    serde_json::json!(deep_view.id),
                );
                patch.extra.insert(
                    "briefTaskId".to_string(),
                    serde_json::json!(brief_view.id),
                );
                patch.extra.insert(
                    "deepCheckStatus".to_string(),
                    serde_json::json!("completed"),
                );
                patch.extra.insert(
                    "briefCheckStatus".to_string(),
                    serde_json::json!("skipped"),
                );
                patch.extra.insert(
                    "reasonerCalls".to_string(),
                    serde_json::json!(reasoner_calls.load(Ordering::SeqCst)),
                );
            }
            "T3-M2-05" => {
                Mock::given(method("POST"))
                    .and(path("/chat/completions"))
                    .respond_with(ResponseTemplate::new(200).set_body_string(openai_body(
                        &format!("# Cost Notes\n\nProof [[cite:{}|p.1]].", book.chunk_ids[0]),
                        42,
                        28,
                    )))
                    .mount(&server)
                    .await;
                setup_providers(
                    state,
                    ProviderKind::Deepseek,
                    &server.uri(),
                    "deepseek-chat",
                    None,
                    "en-US",
                    None,
                )?;
                let req = RunSkillRequest {
                    skill_id: "ks.learn.lecture-notes".to_string(),
                    scope_kind: "material".to_string(),
                    scope_id: book.material_id.clone(),
                    section_ids: Some(vec![book.section_ids[0].clone()]),
                    detail: Some("standard".to_string()),
                    out_lang: Some("en-US".to_string()),
                    custom_prompt: None,
                    title: Some("Cost Reconciliation".to_string()),
                };
                let est = {
                    let conn = state.db.lock().map_err(|_| "db lock".to_string())?;
                    estimate_skill_cost(&conn, state.secrets.as_ref(), &req)
                        .map_err(|e| e.to_string())?
                };
                patch.extra.insert(
                    "estimatedCost".to_string(),
                    serde_json::to_value(&est).unwrap(),
                );
                let view = run_skill_task_to_completion(
                    Arc::clone(state),
                    req,
                    Arc::new(|_| {}),
                )
                .await
                .map_err(|e| e.to_string())?;
                assert_eq!(view.status, TaskStatus::Completed);
                assert!(view.actual_cost_cny > 0.0);

                let (sum_pt, sum_ct): (i64, i64) = {
                    let conn = state.db.lock().map_err(|_| "db lock".to_string())?;
                    conn.query_row(
                        "SELECT COALESCE(SUM(prompt_tokens), 0), COALESCE(SUM(completion_tokens), 0)
                         FROM llm_usage WHERE task_id = ?1",
                        [&view.id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .map_err(|e| e.to_string())?
                };
                assert_eq!(sum_pt as u64, view.actual_prompt_tokens);
                assert_eq!(sum_ct as u64, view.actual_completion_tokens);
                patch.extra.insert(
                    "llmUsageTotals".to_string(),
                    serde_json::json!({
                        "promptTokens": sum_pt,
                        "completionTokens": sum_ct,
                    }),
                );
            }
            #[cfg(feature = "m2_d")]
            "T3-M2-12" => {
                Mock::given(method("POST"))
                    .and(path("/chat/completions"))
                    .respond_with(ResponseTemplate::new(200).set_body_string(openai_body(
                        &format!("# Tool Check Notes\n\nBody [[cite:{}|p.1]].", book.chunk_ids[0]),
                        25,
                        15,
                    )))
                    .mount(&server)
                    .await;
                setup_providers(
                    state,
                    ProviderKind::Deepseek,
                    &server.uri(),
                    "deepseek-chat",
                    None,
                    "en-US",
                    None,
                )?;
                let view = run_skill_task_to_completion(
                    Arc::clone(state),
                    RunSkillRequest {
                        skill_id: "ks.learn.lecture-notes".to_string(),
                        scope_kind: "material".to_string(),
                        scope_id: book.material_id.clone(),
                        section_ids: Some(vec![book.section_ids[0].clone()]),
                        detail: Some("brief".to_string()),
                        out_lang: Some("en-US".to_string()),
                        custom_prompt: None,
                        title: Some("Notes T3-M2-12".to_string()),
                    },
                    Arc::new(|_| {}),
                )
                .await
                .map_err(|e| e.to_string())?;
                let aid = view.artifact_id.clone().unwrap();

                let host_status = export_check_tools(state.as_ref())
                    .await
                    .map_err(|e| e.to_string())?;
                let original_settings = {
                    let conn = state.db.lock().map_err(|_| "db lock".to_string())?;
                    let cur = get_settings(&conn).map_err(|e| e.to_string())?;
                    let mut overridden = cur.clone();
                    overridden.pandoc_path = Some("/nonexistent/bin/pandoc".to_string());
                    overridden.typst_path = Some("/nonexistent/bin/typst".to_string());
                    set_settings(&conn, &overridden).map_err(|e| e.to_string())?;
                    cur
                };
                let missing_status = export_check_tools(state.as_ref())
                    .await
                    .map_err(|e| e.to_string())?;
                let missing_err = export_artifact(
                    state.as_ref(),
                    ExportArtifactRequest {
                        format: ExportFormat::Docx,
                        artifact_ids: vec![aid],
                        output_path: state
                            .data_dir
                            .join("exports")
                            .join("missing.docx")
                            .to_string_lossy()
                            .to_string(),
                        include_citations: true,
                        title: None,
                        venue: None,
                        project_id: None,
                    },
                )
                .await
                .unwrap_err();
                assert_eq!(missing_err.code, "export_tool_missing");
                {
                    let conn = state.db.lock().map_err(|_| "db lock".to_string())?;
                    set_settings(&conn, &original_settings).map_err(|e| e.to_string())?;
                }

                patch.extra.insert(
                    "hostToolsStatus".to_string(),
                    serde_json::to_value(&host_status).unwrap(),
                );
                patch.extra.insert(
                    "missingToolsStatus".to_string(),
                    serde_json::to_value(&missing_status).unwrap(),
                );
                patch.extra.insert(
                    "exportToolMissingCode".to_string(),
                    serde_json::json!(missing_err.code),
                );
            }
            #[cfg(not(feature = "m2_d"))]
            "T3-M2-12" => {
                return Err("Scenario T3-M2-12 requires `--features m2_d`".to_string());
            }
            _ => {
                let png_path = write_sample_png(&state.data_dir)?;
                let doc = format!(
                    concat!(
                        "# Lecture Notes\n\n",
                        "> [!NOTE]\n",
                        "> Eigenvalue identity [[cite:{c0}|p.1]].\n\n",
                        "Taylor theorem [[cite:{c1}|p.21]].\n\n",
                        "![Diagram]({img})\n\n",
                        "$$\\det(A - \\lambda I) = 0$$\n\n",
                        "```mermaid\ngraph TD;\n  A-->B;\n```\n\n",
                        "```ks-question\n{{\"stem\":\"Compute det(I)\",\"answer\":\"1\"}}\n```\n"
                    ),
                    c0 = book.chunk_ids[0],
                    c1 = book.chunk_ids[1],
                    img = png_path.display()
                );
                Mock::given(method("POST"))
                    .and(path("/chat/completions"))
                    .respond_with(ResponseTemplate::new(200).set_body_string(openai_body(&doc, 30, 20)))
                    .mount(&server)
                    .await;
                setup_providers(
                    state,
                    ProviderKind::Deepseek,
                    &server.uri(),
                    "deepseek-chat",
                    None,
                    "en-US",
                    None,
                )?;
                let view = run_skill_task_to_completion(
                    Arc::clone(state),
                    RunSkillRequest {
                        skill_id: "ks.learn.lecture-notes".to_string(),
                        scope_kind: "material".to_string(),
                        scope_id: book.material_id.clone(),
                        section_ids: Some(vec![book.section_ids[0].clone()]),
                        detail: Some("standard".to_string()),
                        out_lang: Some("en-US".to_string()),
                        custom_prompt: None,
                        title: Some(format!("Notes {scenario}")),
                    },
                    Arc::new(|_| {}),
                )
                .await
                .map_err(|e| e.to_string())?;
                let aid = view.artifact_id.clone().unwrap();

                if scenario == "T3-M2-13" {
                    let view2 = run_skill_task_to_completion(
                        Arc::clone(state),
                        RunSkillRequest {
                            skill_id: "ks.learn.lecture-notes".to_string(),
                            scope_kind: "material".to_string(),
                            scope_id: book.material_id.clone(),
                            section_ids: Some(vec![book.section_ids[1].clone()]),
                            detail: Some("brief".to_string()),
                            out_lang: Some("en-US".to_string()),
                            custom_prompt: None,
                            title: Some("SoftDeleted".to_string()),
                        },
                        Arc::new(|_| {}),
                    )
                    .await
                    .map_err(|e| e.to_string())?;
                    let del_id = view2.artifact_id.unwrap();
                    let conn = state.db.lock().map_err(|_| "db lock".to_string())?;
                    artifact_delete(&conn, &del_id).map_err(|e| e.to_string())?;
                    patch.extra.insert(
                        "softDeletedArtifactId".to_string(),
                        serde_json::json!(del_id),
                    );
                }

                if matches!(scenario, "T3-M2-09" | "T3-M2-10" | "T3-M2-11") {
                    #[cfg(feature = "m2_d")]
                    {
                        let exports = write_exports(
                            state,
                            &state.data_dir.join("exports"),
                            scenario,
                            &[aid],
                        )
                        .await?;
                        patch.export_paths = Some(exports);
                    }
                    #[cfg(not(feature = "m2_d"))]
                    {
                        let _ = aid;
                        return Err(format!("Scenario {scenario} requires `--features m2_d`"));
                    }
                }
            }
        }
        Ok(())
    }

    async fn run_tier4(
        scenario: &str,
        state: &Arc<AppState>,
        fixtures: &HashMap<String, PathBuf>,
        patch: &mut BridgePatch,
    ) -> Result<(), String> {
        let server = MockServer::start().await;
        let book = {
            let conn = state.db.lock().map_err(|_| "db lock".to_string())?;
            seed_book(&conn, &state.data_dir, fixtures, 10)?
        };

        match scenario {
            "T4-M2-01" => {
                // 200-page 10-chapter textbook across brief -> standard -> deep
                Mock::given(method("POST"))
                    .and(path("/chat/completions"))
                    .respond_with(ResponseTemplate::new(200).set_body_string(openai_body(
                        &format!(
                            "# Chapter Lecture\n\n> [!NOTE]\n> Proof [[cite:{}|p.1]] & [[cite:{}|p.181]].\n\n$$\\det(A - \\lambda I) = 0$$",
                            book.chunk_ids[0], book.chunk_ids[9]
                        ),
                        50,
                        40,
                    )))
                    .mount(&server)
                    .await;
                setup_providers(
                    state,
                    ProviderKind::Deepseek,
                    &server.uri(),
                    "deepseek-chat",
                    Some((ProviderKind::Deepseek, &server.uri(), "deepseek-reasoner")),
                    "en-US",
                    None,
                )?;
                for tier in ["brief", "standard", "deep"] {
                    let v = run_skill_task_to_completion(
                        Arc::clone(state),
                        RunSkillRequest {
                            skill_id: "ks.learn.lecture-notes".to_string(),
                            scope_kind: "material".to_string(),
                            scope_id: book.material_id.clone(),
                            section_ids: if tier == "deep" {
                                Some(vec![book.section_ids[0].clone(), book.section_ids[9].clone()])
                            } else {
                                Some(vec![book.section_ids[0].clone()])
                            },
                            detail: Some(tier.to_string()),
                            out_lang: Some("en-US".to_string()),
                            custom_prompt: None,
                            title: Some(format!("200p {tier}")),
                        },
                        Arc::new(|_| {}),
                    )
                    .await
                    .map_err(|e| e.to_string())?;
                    assert_eq!(v.status, TaskStatus::Completed);
                }
            }
            "T4-M2-02" => {
                // Crash mid 200-page textbook -> startup recover -> task_resume -> zero duplicates
                let calls = Arc::new(AtomicUsize::new(0));
                let ch6_calls = Arc::new(AtomicUsize::new(0));
                struct Chapter6CrashResponder {
                    calls: Arc<AtomicUsize>,
                    ch6_calls: Arc<AtomicUsize>,
                }
                impl Respond for Chapter6CrashResponder {
                    fn respond(&self, req: &Request) -> ResponseTemplate {
                        self.calls.fetch_add(1, Ordering::SeqCst);
                        let body = String::from_utf8_lossy(&req.body);
                        if body.contains("Target Chapter: Chapter 6: Topic 6") {
                            let n = self.ch6_calls.fetch_add(1, Ordering::SeqCst);
                            if n < 4 {
                                return ResponseTemplate::new(503)
                                    .set_body_string(format!("process killed attempt {n}"));
                            }
                            return ResponseTemplate::new(200)
                                .set_body_string(openai_body("# Ch 6 Resumed", 30, 20));
                        }
                        ResponseTemplate::new(200)
                            .set_body_string(openai_body("# Ch OK", 30, 20))
                    }
                }
                Mock::given(method("POST"))
                    .and(path("/chat/completions"))
                    .respond_with(Chapter6CrashResponder {
                        calls: Arc::clone(&calls),
                        ch6_calls,
                    })
                    .mount(&server)
                    .await;
                setup_providers(
                    state,
                    ProviderKind::Deepseek,
                    &server.uri(),
                    "deepseek-chat",
                    None,
                    "en-US",
                    None,
                )?;
                let _ = run_skill_task_to_completion(
                    Arc::clone(state),
                    RunSkillRequest {
                        skill_id: "ks.learn.lecture-notes".to_string(),
                        scope_kind: "material".to_string(),
                        scope_id: book.material_id.clone(),
                        section_ids: None,
                        detail: Some("brief".to_string()),
                        out_lang: Some("en-US".to_string()),
                        custom_prompt: None,
                        title: Some("200p Crash Recovery".to_string()),
                    },
                    Arc::new(|_| {}),
                )
                .await
                .unwrap_err();

                let tid = {
                    let conn = state.db.lock().map_err(|_| "db lock".to_string())?;
                    let tid = task_list(&conn, None, None).unwrap()[0].id.clone();
                    conn.execute("UPDATE task SET status = 'running' WHERE id = ?1", [&tid])
                        .unwrap();
                    conn.execute(
                        "UPDATE task_step SET status = 'running' WHERE task_id = ?1 AND status = 'failed'",
                        [&tid],
                    )
                    .unwrap();
                    let rec = recover_interrupted_tasks(&conn).unwrap();
                    assert_eq!(rec, 1);
                    tid
                };

                let resumed = resume_task_to_completion(Arc::clone(state), tid.clone(), Arc::new(|_| {}))
                    .await
                    .map_err(|e| e.to_string())?;
                assert_eq!(resumed.status, TaskStatus::Completed);
                let (det, usage_rows, sum_pt, sum_ct) = {
                    let conn = state.db.lock().map_err(|_| "db lock".to_string())?;
                    let det = task_get(&conn, &tid).map_err(|e| e.to_string())?;
                    let (rows, pt, ct): (i64, i64, i64) = conn
                        .query_row(
                            "SELECT COUNT(*), COALESCE(SUM(prompt_tokens), 0), COALESCE(SUM(completion_tokens), 0)
                             FROM llm_usage WHERE task_id = ?1",
                            [&tid],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                        )
                        .map_err(|e| e.to_string())?;
                    (det, rows, pt, ct)
                };
                let zero_dups = (0..5).all(|idx| {
                    det.steps
                        .iter()
                        .find(|s| s.step_key == format!("chapters:{idx}:draft"))
                        .is_some_and(|s| s.attempts == 1)
                });
                assert!(zero_dups, "completed chapters 1..5 must have attempts == 1");
                assert_eq!(usage_rows, 10, "expected exact 10 llm_usage rows without duplicate step runs");
                assert_eq!(sum_pt, 300, "expected 10 * 30 prompt_tokens in llm_usage");
                assert_eq!(sum_ct, 200, "expected 10 * 20 completion_tokens in llm_usage");
                assert_eq!(sum_pt as u64, resumed.actual_prompt_tokens);
                assert_eq!(sum_ct as u64, resumed.actual_completion_tokens);
                patch.extra.insert(
                    "zeroDuplicateCalls".to_string(),
                    serde_json::json!(zero_dups),
                );
                patch.extra.insert(
                    "llmUsageTotals".to_string(),
                    serde_json::json!({
                        "rows": usage_rows,
                        "promptTokens": sum_pt,
                        "completionTokens": sum_ct,
                    }),
                );
            }
            #[cfg(feature = "m2_d")]
            "T4-M2-03" | "T4-M2-06" => {
                let png_path = write_sample_png(&state.data_dir)?;
                let bilingual_md = format!(
                    concat!(
                        "# 线性代数与微积分讲义\n\n",
                        "> [!IMPORTANT]\n",
                        "> 特征方程 $\\det(A - \\lambda I) = 0$ [[cite:{c0}|p.1]]。\n\n",
                        "> [!TIP]\n",
                        "> Taylor 展开 $f(x+h) = f(x) + h f'(x)$ [[cite:{c1}|p.21]]。\n\n",
                        "![Diagram]({img})\n\n",
                        "| 概念 | 公式 |\n|---|---|\n| 特征值 | $Ax = \\lambda x$ |\n"
                    ),
                    c0 = book.chunk_ids[0],
                    c1 = book.chunk_ids[1],
                    img = png_path.display()
                );
                Mock::given(method("POST"))
                    .and(path("/v1/messages"))
                    .respond_with(
                        ResponseTemplate::new(200)
                            .set_body_string(anthropic_body(&bilingual_md, 60, 45)),
                    )
                    .mount(&server)
                    .await;
                Mock::given(method("POST"))
                    .and(path("/v1beta/models/gemini-2.5-pro:generateContent"))
                    .respond_with(
                        ResponseTemplate::new(200)
                            .set_body_string(gemini_body(&bilingual_md, 70, 50)),
                    )
                    .mount(&server)
                    .await;
                setup_providers(
                    state,
                    ProviderKind::Anthropic,
                    &server.uri(),
                    "claude-sonnet-4-20250514",
                    Some((ProviderKind::Gemini, &server.uri(), "gemini-2.5-pro")),
                    "en-US",
                    Some("zh-CN"),
                )?;
                let view = run_skill_task_to_completion(
                    Arc::clone(state),
                    RunSkillRequest {
                        skill_id: "ks.learn.lecture-notes".to_string(),
                        scope_kind: "material".to_string(),
                        scope_id: book.material_id.clone(),
                        section_ids: Some(vec![book.section_ids[0].clone()]),
                        detail: Some("deep".to_string()),
                        out_lang: Some("zh-CN".to_string()),
                        custom_prompt: None,
                        title: Some("双语讲义与公式".to_string()),
                    },
                    Arc::new(|_| {}),
                )
                .await
                .map_err(|e| e.to_string())?;
                assert_eq!(view.status, TaskStatus::Completed);
                let aid = view.artifact_id.clone().unwrap();
                let exports = write_exports(
                    state,
                    &state.data_dir.join("exports"),
                    scenario,
                    &[aid],
                )
                .await?;
                patch.export_paths = Some(exports);
            }
            #[cfg(not(feature = "m2_d"))]
            "T4-M2-03" | "T4-M2-06" => {
                return Err(format!("Scenario {scenario} requires `--features m2_d`"));
            }
            "T4-M2-04" => {
                let kp_json = serde_json::json!({
                    "knowledgePoints": [{
                        "title": "Resilient KP",
                        "summary": "Recovered after 429 and malformed JSON",
                        "difficulty": 3,
                        "importance": 4,
                        "chunkIds": [book.chunk_ids[0]]
                    }]
                })
                .to_string();
                let calls = Arc::new(AtomicUsize::new(0));
                Mock::given(method("POST"))
                    .and(path("/chat/completions"))
                    .respond_with(SeqResponder {
                        calls,
                        bodies: vec![
                            (429, Some("0"), "rate limited".to_string()),
                            (200, None, openai_body("{broken json", 10, 4)),
                            (200, None, openai_body(&kp_json, 25, 18)),
                            (
                                200,
                                None,
                                openai_body(
                                    "Missing cite [[cite:nonexistent-chunk|p.99]].\n\n```mermaid\nINVALID_MERMAID\n```\n",
                                    20,
                                    15,
                                ),
                            ),
                        ],
                    })
                    .mount(&server)
                    .await;
                setup_providers(
                    state,
                    ProviderKind::OpenaiCompatible,
                    &server.uri(),
                    "gpt-4o",
                    None,
                    "en-US",
                    None,
                )?;
                run_skill_task_to_completion(
                    Arc::clone(state),
                    RunSkillRequest {
                        skill_id: "ks.learn.extract-kp".to_string(),
                        scope_kind: "material".to_string(),
                        scope_id: book.material_id.clone(),
                        section_ids: Some(vec![book.section_ids[0].clone()]),
                        detail: None,
                        out_lang: Some("en-US".to_string()),
                        custom_prompt: None,
                        title: None,
                    },
                    Arc::new(|_| {}),
                )
                .await
                .map_err(|e| e.to_string())?;
                run_skill_task_to_completion(
                    Arc::clone(state),
                    RunSkillRequest {
                        skill_id: "ks.learn.lecture-notes".to_string(),
                        scope_kind: "material".to_string(),
                        scope_id: book.material_id.clone(),
                        section_ids: Some(vec![book.section_ids[0].clone()]),
                        detail: Some("brief".to_string()),
                        out_lang: Some("en-US".to_string()),
                        custom_prompt: None,
                        title: Some("Resilient Doc".to_string()),
                    },
                    Arc::new(|_| {}),
                )
                .await
                .map_err(|e| e.to_string())?;
                patch.extra.insert(
                    "missingChunkId".to_string(),
                    serde_json::json!("nonexistent-chunk"),
                );
            }
            "T4-M2-05" => {
                // Selective chapters + soft-delete lifecycle + citation integrity
                Mock::given(method("POST"))
                    .and(path("/chat/completions"))
                    .respond_with(ResponseTemplate::new(200).set_body_string(openai_body(
                        &format!("# Selective Notes\n\nLink [[cite:{}|p.41]].", book.chunk_ids[2]),
                        25,
                        15,
                    )))
                    .mount(&server)
                    .await;
                setup_providers(
                    state,
                    ProviderKind::Deepseek,
                    &server.uri(),
                    "deepseek-chat",
                    None,
                    "en-US",
                    None,
                )?;
                let active = run_skill_task_to_completion(
                    Arc::clone(state),
                    RunSkillRequest {
                        skill_id: "ks.learn.lecture-notes".to_string(),
                        scope_kind: "material".to_string(),
                        scope_id: book.material_id.clone(),
                        section_ids: Some(vec![
                            book.section_ids[0].clone(),
                            book.section_ids[2].clone(),
                            book.section_ids[4].clone(),
                        ]),
                        detail: Some("brief".to_string()),
                        out_lang: Some("en-US".to_string()),
                        custom_prompt: None,
                        title: Some("Selected Ch 1,3,5".to_string()),
                    },
                    Arc::new(|_| {}),
                )
                .await
                .map_err(|e| e.to_string())?;
                let to_delete = run_skill_task_to_completion(
                    Arc::clone(state),
                    RunSkillRequest {
                        skill_id: "ks.learn.lecture-notes".to_string(),
                        scope_kind: "material".to_string(),
                        scope_id: book.material_id.clone(),
                        section_ids: Some(vec![book.section_ids[1].clone()]),
                        detail: Some("brief".to_string()),
                        out_lang: Some("en-US".to_string()),
                        custom_prompt: None,
                        title: Some("Deleted Artifact".to_string()),
                    },
                    Arc::new(|_| {}),
                )
                .await
                .map_err(|e| e.to_string())?;
                let del_aid = to_delete.artifact_id.unwrap();
                let conn = state.db.lock().map_err(|_| "db lock".to_string())?;
                artifact_delete(&conn, &del_aid).map_err(|e| e.to_string())?;
                patch.extra.insert(
                    "activeArtifactId".to_string(),
                    serde_json::json!(active.artifact_id),
                );
                patch
                    .extra
                    .insert("deletedArtifactId".to_string(), serde_json::json!(del_aid));
            }
            _ => {}
        }

        Ok(())
    }
}

pub(crate) async fn run_scenario(
    scenario: &str,
    state: &Arc<AppState>,
    fixtures: &HashMap<String, PathBuf>,
    patch: &mut BridgePatch,
) -> Result<bool, String> {
    #[cfg(any(feature = "m2_b", feature = "m2"))]
    {
        m2_impl::run(scenario, state, fixtures, patch).await
    }
    #[cfg(not(any(feature = "m2_b", feature = "m2")))]
    {
        let _ = (state, fixtures, patch);
        if scenario.starts_with("T3-M2-") || scenario.starts_with("T4-M2-") {
            return Err(format!("Scenario {scenario} requires `--features m2_b` or `m2`"));
        }
        Ok(false)
    }
}
