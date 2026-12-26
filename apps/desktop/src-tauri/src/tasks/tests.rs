use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rusqlite::{Connection, params};
use tempfile::tempdir;
use tokio_util::sync::CancellationToken;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

use crate::db::{now_millis, open_db, open_memory};
use crate::llm::ModelCaps;
use crate::llm::gateway::{LlmGateway, RetryConfig};
use crate::llm::transport::DirectHttpTransport;
use crate::materials::course_create;
use crate::providers::{
    ProviderInput, ProviderKind, get_usage_summary, set_model_caps, upsert_provider,
};
use crate::secrets::MemoryStore;
use crate::settings::{AppSettings, ModelRef, ModelRole, set_settings};
use crate::sidecar::SidecarManager;
use crate::skills::executor::{
    execute_render_step, execute_validate_step, execute_vision_step, resolve_scope_context,
};
use crate::skills::loader::{
    SkillStepDef, StepKind, parse_and_validate_skill_yaml, seed_builtin_skills, skill_list,
};
use crate::skills::template::{
    build_jinja_env, eval_when, resolve_out_lang, split_system_user_messages,
};
use crate::state::AppState;
use crate::tasks::{
    RunSkillRequest, TaskEmitter, TaskEvent, TaskStatus, TaskStepStatus, artifact_delete,
    artifact_get, artifacts_list, cancel_task, chunks_resolve, estimate_skill_cost,
    knowledge_points_list, noop_emitter, recover_interrupted_tasks, resume_task_bg,
    resume_task_to_completion, retry_failed_task_bg, retry_failed_task_to_completion,
    run_skill_task_to_completion, start_skill_task_bg, task_approve_checkpoint, task_get,
    task_list,
};

fn build_state(conn: Connection, data_dir: &Path) -> Arc<AppState> {
    let http = crate::http_client();
    let gateway = LlmGateway::with_transport(
        Arc::new(DirectHttpTransport::new(http.clone())),
        RetryConfig {
            max_retries: 1,
            base_delay: Duration::from_millis(5),
            max_delay: Duration::from_millis(20),
            jitter_ratio: 0.1,
        },
        5,
    );
    Arc::new(AppState {
        db: Mutex::new(conn),
        secrets: Arc::new(MemoryStore::new()),
        http,
        llm: Arc::new(gateway),
        streams: Arc::new(Mutex::new(HashMap::new())),
        tasks: Arc::new(Mutex::new(HashMap::new())),
        sidecar: Arc::new(SidecarManager::new(None)),
        data_dir: data_dir.to_path_buf(),
        resource_dir: None,
        app_version: "0.1.0".to_string(),
        import_locks: Arc::new(Mutex::new(HashMap::new())),
    })
}

fn configure_deepseek_roles(
    state: &Arc<AppState>,
    main_uri: &str,
    reasoner_uri: Option<&str>,
    ui_lang: &str,
    output_lang: Option<&str>,
) {
    let conn = state.db.lock().unwrap();
    let main_prov = upsert_provider(
        &conn,
        state.secrets.as_ref(),
        ProviderInput {
            id: None,
            name: "DeepSeek Main".to_string(),
            kind: ProviderKind::Deepseek,
            base_url: main_uri.to_string(),
            api_key: Some("sk-main-test".to_string()),
        },
    )
    .unwrap();
    set_model_caps(
        &conn,
        &main_prov.id,
        "deepseek-chat",
        &ModelCaps {
            vision: true,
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
            provider_id: main_prov.id,
            model: "deepseek-chat".to_string(),
        },
    );

    if let Some(r_uri) = reasoner_uri {
        let r_prov = upsert_provider(
            &conn,
            state.secrets.as_ref(),
            ProviderInput {
                id: None,
                name: "DeepSeek Reasoner".to_string(),
                kind: ProviderKind::Deepseek,
                base_url: r_uri.to_string(),
                api_key: Some("sk-reasoner-test".to_string()),
            },
        )
        .unwrap();
        set_model_caps(
            &conn,
            &r_prov.id,
            "deepseek-reasoner",
            &ModelCaps {
                vision: false,
                json: true,
                tools: false,
                reasoning: true,
                context_window: Some(64_000),
            },
        )
        .unwrap();
        roles.insert(
            ModelRole::Reasoner,
            ModelRef {
                provider_id: r_prov.id,
                model: "deepseek-reasoner".to_string(),
            },
        );
    }

    set_settings(
        &conn,
        &AppSettings {
            ui_lang: ui_lang.to_string(),
            output_lang: output_lang.map(ToOwned::to_owned),
            roles,
            ..AppSettings::default()
        },
    )
    .unwrap();
}

fn seed_20_chapter_textbook(conn: &Connection) -> (String, String) {
    let now = now_millis();
    let course = course_create(conn, "Linear Algebra 200p", None).unwrap();
    let mat_id = "mat-200p".to_string();
    conn.execute(
        "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, warnings_json, created_at, updated_at)
         VALUES (?1, ?2, 'pdf', 'Linear Algebra Comprehensive', '/tmp/la200.pdf', 'sha-la-200', 200, 'ready', '[]', ?3, ?3)",
        params![&mat_id, &course.id, now],
    )
    .unwrap();

    let mut chunk_ord = 0i64;
    for ch in 1..=20 {
        let sec_id = format!("ch_{ch:02}");
        let p_start = (ch - 1) * 10 + 1;
        let p_end = ch * 10;
        conn.execute(
            "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
             VALUES (?1, ?2, NULL, ?3, 1, ?4, ?5, ?6)",
            params![
                &sec_id,
                &mat_id,
                (ch - 1) as i64,
                format!("Chapter {ch}: Topic {ch}"),
                p_start,
                p_end
            ],
        )
        .unwrap();

        for sub in 1..=2 {
            let ck_id = format!("ck_{ch:02}_{sub}");
            let page = p_start + (sub - 1) * 5;
            let text = format!(
                "Chapter {ch} core concept part {sub} covering theorem {ch}.{sub} on page {page}."
            );
            conn.execute(
                "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, bbox_json, token_count)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6, ?7, 45)",
                params![
                    &ck_id,
                    &sec_id,
                    &mat_id,
                    chunk_ord,
                    text,
                    page,
                    format!("[{{\"page\":{page},\"bbox\":[0.1,0.2,0.8,0.3]}}]")
                ],
            )
            .unwrap();
            chunk_ord += 1;
        }
    }

    (course.id, mat_id)
}

#[test]
fn skill_yaml_validation_and_template_helpers() {
    let conn = open_memory().unwrap();
    seed_builtin_skills(&conn).unwrap();
    let skills = skill_list(&conn).unwrap();
    assert_eq!(skills.len(), crate::skills::registry::BUILTIN_SKILLS.len());
    for id in [
        "ks.learn.extract-kp",
        "ks.learn.lecture-notes",
        "ks.preview.guide",
        "ks.preview.prereq-check",
        "ks.preview.diagnostic-quiz",
        "ks.practice.generate",
        "ks.practice.transfer-challenge",
        "ks.practice.parse-exam",
        "ks.practice.grade-subjective",
        "ks.mistakes.classify",
        "ks.mistakes.variant",
        "ks.review.cram-sheet",
        "ks.review.flashcards",
    ] {
        assert!(skills.iter().any(|s| s.id == id), "Missing skill {id}");
    }

    // Invalid YAML checks
    let bad_stage = r#"
id: ks.bad
version: "1.0.0"
name: { zh-CN: 测试, en-US: Test }
description: { zh-CN: 描述, en-US: Desc }
stage: unknown_stage
scope: [material]
steps:
  - id: s1
    use: retrieve
output:
  type: document
  from: "{{ s1.output }}"
"#;
    assert_eq!(
        parse_and_validate_skill_yaml(bad_stage).unwrap_err().code,
        "skill_invalid"
    );

    let dup_step = r#"
id: ks.dup
version: "1.0.0"
name: { zh-CN: 测试, en-US: Test }
description: { zh-CN: 描述, en-US: Desc }
stage: learn
scope: [material]
steps:
  - id: s1
    use: retrieve
  - id: s1
    use: validate
output:
  type: document
  from: "{{ s1.output }}"
"#;
    assert_eq!(
        parse_and_validate_skill_yaml(dup_step).unwrap_err().code,
        "skill_invalid"
    );

    // Template helpers
    let env = build_jinja_env(&HashMap::new()).unwrap();
    let ctx = serde_json::json!({ "detail": "deep" });
    assert!(eval_when(&env, "{{ detail == 'deep' }}", &ctx).unwrap());
    assert!(!eval_when(&env, "{{ detail == 'brief' }}", &ctx).unwrap());
    assert!(!eval_when(&env, "{{ missing_var }}", &ctx).unwrap());

    let settings = AppSettings {
        ui_lang: "zh-CN".to_string(),
        output_lang: Some("en-US".to_string()),
        ..AppSettings::default()
    };
    assert_eq!(resolve_out_lang(None, &settings).unwrap(), "en-US");
    assert_eq!(resolve_out_lang(Some("@ui"), &settings).unwrap(), "en-US");
    assert_eq!(resolve_out_lang(Some("zh-CN"), &settings).unwrap(), "zh-CN");
    assert_eq!(
        resolve_out_lang(Some("fr-FR"), &settings).unwrap_err().code,
        "invalid_input"
    );

    let msgs = split_system_user_messages("<!-- SYSTEM -->sys rule\n<!-- USER -->user prompt");
    assert_eq!(msgs.len(), 2);
    assert_eq!(msgs[0].content, "sys rule");
    assert_eq!(msgs[1].content, "user prompt");
}

#[tokio::test]
async fn extract_kp_persists_kps_chunks_prereqs_and_usage() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "choices": [{
                "message": {
                    "content": serde_json::json!({
                        "knowledgePoints": [
                            {
                                "title": "向量空间",
                                "summary": "满足加法与数乘八条公理的集合。",
                                "difficulty": 2,
                                "importance": 5,
                                "tags": ["线性代数", "基础"],
                                "sectionId": "s1",
                                "chunkIds": ["ch1", "ch2"],
                                "prerequisites": []
                            },
                            {
                                "title": "特征值分解",
                                "summary": "将方阵分解为特征向量与特征值对角矩阵的乘积。",
                                "difficulty": 4,
                                "importance": 5,
                                "tags": ["矩阵分解"],
                                "sectionId": "s2",
                                "chunkIds": ["ch3", "ch4", "nonexistent_chunk"],
                                "prerequisites": ["向量空间"]
                            }
                        ]
                    }).to_string()
                }
            }],
            "usage": { "prompt_tokens": 180, "completion_tokens": 95 }
        })))
        .expect(1)
        .mount(&server)
        .await;

    let dir = tempdir().unwrap();
    let conn = open_memory().unwrap();
    seed_builtin_skills(&conn).unwrap();

    let course = course_create(&conn, "线性代数", None).unwrap();
    let now = now_millis();
    conn.execute(
        "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, warnings_json, created_at, updated_at)
         VALUES ('m1', ?1, 'pdf', 'LA Textbook', '/tmp/la.pdf', 'sha-m1', 10, 'ready', '[]', ?2, ?2)",
        params![&course.id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
         VALUES ('s1', 'm1', NULL, 0, 1, 'Ch1 Vector Spaces', 1, 5),
                ('s2', 'm1', NULL, 1, 1, 'Ch2 Eigenvalues', 6, 10)",
        [],
    )
    .unwrap();
    for (i, (cid, sid, page, text)) in [
        ("ch1", "s1", 1, "Vector space axioms and linear combinations."),
        ("ch2", "s1", 3, "Basis and dimension of vector spaces."),
        ("ch3", "s2", 6, "Eigenvalues satisfy Av = lambda v."),
        ("ch4", "s2", 8, "Diagonalization via eigendecomposition."),
    ]
    .into_iter()
    .enumerate()
    {
        conn.execute(
            "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, token_count)
             VALUES (?1, ?2, 'm1', ?3, ?4, ?5, ?5, 25)",
            params![cid, sid, i as i64, text, page],
        )
        .unwrap();
    }

    let state = build_state(conn, dir.path());
    configure_deepseek_roles(&state, &server.uri(), None, "zh-CN", None);

    let view = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.learn.extract-kp".to_string(),
            scope_kind: "material".to_string(),
            scope_id: "m1".to_string(),
            section_ids: None,
            detail: None,
            out_lang: None,
            custom_prompt: None,
            title: None,
        },
        noop_emitter(),
    )
    .await
    .unwrap();

    assert_eq!(view.status, TaskStatus::Completed);
    assert_eq!(view.actual_prompt_tokens, 180);
    assert_eq!(view.actual_completion_tokens, 95);

    let reqs = server.received_requests().await.unwrap();
    assert_eq!(reqs.len(), 1);
    let body: serde_json::Value = serde_json::from_slice(&reqs[0].body).unwrap();
    let user_msg = body["messages"][1]["content"].as_str().unwrap();
    assert!(user_msg.contains("[chunk:ch1|p.1]"));
    assert!(user_msg.contains("Vector space axioms and linear combinations."));
    assert!(user_msg.contains("[chunk:ch2|p.3]"));
    assert!(user_msg.contains("Basis and dimension of vector spaces."));
    assert!(user_msg.contains("[chunk:ch3|p.6]"));
    assert!(user_msg.contains("Eigenvalues satisfy Av = lambda v."));
    assert!(user_msg.contains("[chunk:ch4|p.8]"));
    assert!(user_msg.contains("Diagonalization via eigendecomposition."));

    let conn = state.db.lock().unwrap();
    let kps = knowledge_points_list(&conn, Some(&course.id), Some("m1")).unwrap();
    assert_eq!(kps.len(), 2);

    let vs = kps.iter().find(|k| k.title == "向量空间").unwrap();
    let eig = kps.iter().find(|k| k.title == "特征值分解").unwrap();
    assert_eq!(vs.chunk_ids, vec!["ch1", "ch2"]);
    assert_eq!(eig.chunk_ids, vec!["ch3", "ch4"]);
    assert_eq!(eig.prereq_ids, vec![vs.id.clone()]);

    let usage = get_usage_summary(&conn, Some(0)).unwrap();
    assert_eq!(usage.total_requests, 1);
    assert_eq!(usage.total_prompt_tokens, 180);

    let linked_task_rows: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM llm_usage WHERE task_id = ?1 AND task_step_id IS NOT NULL",
            [&view.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(linked_task_rows, 1);
}

struct ChapterEchoResponder {
    mode: &'static str,
}

impl Respond for ChapterEchoResponder {
    fn respond(&self, req: &Request) -> ResponseTemplate {
        let body = String::from_utf8_lossy(&req.body);
        let payload: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
        let sys_txt = payload["messages"][0]["content"].as_str().unwrap_or("");
        let user_txt = payload["messages"][1]["content"].as_str().unwrap_or("");

        // Extract chapter number from "Target Chapter: Chapter N:" or "当前章节：Chapter N:"
        let ch_num = (1..=20)
            .rev()
            .find(|n| user_txt.contains(&format!("Chapter {n}:")))
            .expect("Expected Target Chapter title in user prompt");
        let ck_id = format!("ck_{ch_num:02}_1");
        let ck_id_2 = format!("ck_{ch_num:02}_2");
        let page = (ch_num - 1) * 10 + 1;
        let page_2 = page + 5;

        assert!(
            !sys_txt.contains(&format!("Chapter {ch_num}:")),
            "System prompt must remain static and not interpolate chapter title: {sys_txt}"
        );
        assert!(
            user_txt.contains(&format!("[chunk:{ck_id}|p.{page}]"))
                && user_txt.contains(&format!(
                    "Chapter {ch_num} core concept part 1 covering theorem {ch_num}.1 on page {page}."
                )),
            "Expected chunk 1 header and text in user prompt for chapter {ch_num}: {user_txt}"
        );
        assert!(
            user_txt.contains(&format!("[chunk:{ck_id_2}|p.{page_2}]"))
                && user_txt.contains(&format!(
                    "Chapter {ch_num} core concept part 2 covering theorem {ch_num}.2 on page {page_2}."
                )),
            "Expected chunk 2 header and text in user prompt for chapter {ch_num}: {user_txt}"
        );

        let md = match self.mode {
            "brief" => {
                assert!(
                    sys_txt.contains("Detail Tier: Brief"),
                    "Expected English brief partial in system prompt"
                );
                format!("# Chapter {ch_num}\n\n- Brief key point [[cite:{ck_id}|p.{page}]]")
            }
            "standard" => {
                assert!(
                    sys_txt.contains("Detail Tier: Standard"),
                    "Expected English standard partial in system prompt"
                );
                format!(
                    "# Chapter {ch_num}\n\n> [!WARNING]\n> Standard pitfall [[cite:{ck_id}|p.{page}]]"
                )
            }
            "deep_draft" => {
                assert!(sys_txt.contains("Detail Tier: Deep"));
                format!("# Chapter {ch_num} Draft\n\nDerivation draft [[cite:{ck_id}|p.{page}]]")
            }
            "deep_check" => {
                assert!(user_txt.contains("Draft lecture notes to audit:"));
                format!(
                    "# Chapter {ch_num} Verified\n\nFact-checked derivation $Ax = \\lambda x$ [[cite:{ck_id}|p.{page}]]"
                )
            }
            _ => unreachable!(),
        };

        ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "choices": [{ "message": { "content": md } }],
            "usage": { "prompt_tokens": 120, "completion_tokens": 60 }
        }))
    }
}

#[tokio::test]
async fn lecture_notes_20_chapters_brief_standard_deep_and_out_lang_override() {
    let main_server = MockServer::start().await;
    let reasoner_server = MockServer::start().await;

    let dir = tempdir().unwrap();
    let conn = open_memory().unwrap();
    seed_builtin_skills(&conn).unwrap();
    let (course_id, mat_id) = seed_20_chapter_textbook(&conn);
    let state = build_state(conn, dir.path());

    // ui_lang = zh-CN, output_lang = en-US -> tests out_lang != ui_lang routing
    configure_deepseek_roles(
        &state,
        &main_server.uri(),
        Some(&reasoner_server.uri()),
        "zh-CN",
        Some("en-US"),
    );

    // 1) Brief tier: 20 Main calls, 0 Reasoner calls
    {
        let _m = Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(ChapterEchoResponder { mode: "brief" })
            .expect(20)
            .mount_as_scoped(&main_server)
            .await;

        let task = run_skill_task_to_completion(
            Arc::clone(&state),
            RunSkillRequest {
                skill_id: "ks.learn.lecture-notes".to_string(),
                scope_kind: "material".to_string(),
                scope_id: mat_id.clone(),
                section_ids: None,
                detail: Some("brief".to_string()),
                out_lang: None,
                custom_prompt: Some("Focus on definitions".to_string()),
                title: None,
            },
            noop_emitter(),
        )
        .await
        .unwrap();

        assert_eq!(task.status, TaskStatus::Completed);
        assert!(reasoner_server.received_requests().await.unwrap().is_empty());

        let main_reqs = main_server.received_requests().await.unwrap();
        assert_eq!(main_reqs.len(), 20);
        let brief_sys: Vec<String> = main_reqs
            .iter()
            .map(|r| {
                let v: serde_json::Value = serde_json::from_slice(&r.body).unwrap();
                v["messages"][0]["content"].as_str().unwrap().to_string()
            })
            .collect();
        assert!(
            brief_sys.windows(2).all(|w| w[0] == w[1]),
            "Expected byte-identical system prompt across all 20 brief chapters"
        );

        let aid = task.artifact_id.unwrap();
        let conn = state.db.lock().unwrap();
        let detail = artifact_get(&conn, &aid).unwrap();
        assert_eq!(detail.summary.detail_tier.as_deref(), Some("brief"));
        assert_eq!(detail.summary.out_lang, "en-US");
        assert_eq!(detail.section_ids.len(), 20);
        assert!(detail.content_md.contains("# Chapter 1\n"));
        assert!(detail.content_md.contains("# Chapter 20\n"));
        assert!(detail.citations.contains_key("ck_01_1"));
        assert!(detail.citations.contains_key("ck_20_1"));

        let resolved = chunks_resolve(
            &conn,
            &["ck_01_1".to_string(), "missing_id".to_string(), "ck_20_1".to_string()],
        )
        .unwrap();
        assert_eq!(resolved.len(), 2);
        assert_eq!(resolved[0].page_start, 1);
        assert_eq!(resolved[1].page_start, 191);
    }

    // 2) Standard tier: 20 Main calls, 0 Reasoner calls
    {
        let _m = Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(ChapterEchoResponder { mode: "standard" })
            .expect(20)
            .mount_as_scoped(&main_server)
            .await;

        let task = run_skill_task_to_completion(
            Arc::clone(&state),
            RunSkillRequest {
                skill_id: "ks.learn.lecture-notes".to_string(),
                scope_kind: "material".to_string(),
                scope_id: mat_id.clone(),
                section_ids: None,
                detail: Some("standard".to_string()),
                out_lang: None,
                custom_prompt: None,
                title: None,
            },
            noop_emitter(),
        )
        .await
        .unwrap();

        assert_eq!(task.status, TaskStatus::Completed);
        assert!(reasoner_server.received_requests().await.unwrap().is_empty());

        let main_reqs = main_server.received_requests().await.unwrap();
        assert_eq!(main_reqs.len(), 40);
        let std_sys: Vec<String> = main_reqs[20..40]
            .iter()
            .map(|r| {
                let v: serde_json::Value = serde_json::from_slice(&r.body).unwrap();
                v["messages"][0]["content"].as_str().unwrap().to_string()
            })
            .collect();
        assert!(
            std_sys.windows(2).all(|w| w[0] == w[1]),
            "Expected byte-identical system prompt across all 20 standard chapters"
        );

        let aid = task.artifact_id.unwrap();
        let conn = state.db.lock().unwrap();
        let detail = artifact_get(&conn, &aid).unwrap();
        assert_eq!(detail.summary.detail_tier.as_deref(), Some("standard"));
        assert!(detail.content_md.contains("> [!WARNING]"));
    }

    // 3) Deep tier: 20 Main draft calls + 20 Reasoner fact-check calls
    {
        let _m_main = Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(ChapterEchoResponder { mode: "deep_draft" })
            .expect(20)
            .mount_as_scoped(&main_server)
            .await;
        let _m_reasoner = Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(ChapterEchoResponder { mode: "deep_check" })
            .expect(20)
            .mount_as_scoped(&reasoner_server)
            .await;

        let task = run_skill_task_to_completion(
            Arc::clone(&state),
            RunSkillRequest {
                skill_id: "ks.learn.lecture-notes".to_string(),
                scope_kind: "material".to_string(),
                scope_id: mat_id.clone(),
                section_ids: None,
                detail: Some("deep".to_string()),
                out_lang: None,
                custom_prompt: None,
                title: None,
            },
            noop_emitter(),
        )
        .await
        .unwrap();

        assert_eq!(task.status, TaskStatus::Completed);

        let main_reqs = main_server.received_requests().await.unwrap();
        assert_eq!(main_reqs.len(), 60);
        let deep_draft_sys: Vec<String> = main_reqs[40..60]
            .iter()
            .map(|r| {
                let v: serde_json::Value = serde_json::from_slice(&r.body).unwrap();
                v["messages"][0]["content"].as_str().unwrap().to_string()
            })
            .collect();
        assert!(
            deep_draft_sys.windows(2).all(|w| w[0] == w[1]),
            "Expected byte-identical system prompt across all 20 deep draft chapters"
        );
        let reasoner_reqs = reasoner_server.received_requests().await.unwrap();
        assert_eq!(reasoner_reqs.len(), 20);
        let deep_check_sys: Vec<String> = reasoner_reqs
            .iter()
            .map(|r| {
                let v: serde_json::Value = serde_json::from_slice(&r.body).unwrap();
                v["messages"][0]["content"].as_str().unwrap().to_string()
            })
            .collect();
        assert!(
            deep_check_sys.windows(2).all(|w| w[0] == w[1]),
            "Expected byte-identical system prompt across all 20 deep fact-check chapters"
        );

        let aid = task.artifact_id.unwrap();
        let conn = state.db.lock().unwrap();
        let detail = artifact_get(&conn, &aid).unwrap();
        assert_eq!(detail.summary.detail_tier.as_deref(), Some("deep"));
        assert!(detail.content_md.contains("Chapter 1 Verified"));
        assert!(detail.content_md.contains("Chapter 20 Verified"));
        let pos1 = detail.content_md.find("Chapter 1 Verified").unwrap();
        let pos20 = detail.content_md.find("Chapter 20 Verified").unwrap();
        assert!(pos1 < pos20);

        let list = artifacts_list(&conn, Some(&course_id), Some(&mat_id), None, Some("learn")).unwrap();
        assert_eq!(list.len(), 3);
        artifact_delete(&conn, &aid).unwrap();
        assert_eq!(artifact_get(&conn, &aid).unwrap_err().code, "artifact_not_found");
    }
}

#[tokio::test]
async fn task_crash_recovery_and_resume_skips_completed_chapters_with_zero_extra_llm_calls() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("knowstar.db");

    let task_id = "task-crash-20ch".to_string();
    {
        let conn = open_db(&db_path).unwrap();
        seed_builtin_skills(&conn).unwrap();
        let (_course_id, mat_id) = seed_20_chapter_textbook(&conn);
        let state = build_state(conn, dir.path());

        let server_unused = MockServer::start().await;
        configure_deepseek_roles(&state, &server_unused.uri(), None, "en-US", None);

        let mut conn = state.db.lock().unwrap();
        let now = now_millis();
        let req = RunSkillRequest {
            skill_id: "ks.learn.lecture-notes".to_string(),
            scope_kind: "material".to_string(),
            scope_id: mat_id.clone(),
            section_ids: None,
            detail: Some("brief".to_string()),
            out_lang: Some("en-US".to_string()),
            custom_prompt: None,
            title: Some("Crash Resume Notes".to_string()),
        };
        let params_json = serde_json::to_string(&serde_json::json!({
            "request": req,
            "outLang": "en-US",
            "detail": "brief",
            "customPrompt": null,
            "title": "Crash Resume Notes",
        }))
        .unwrap();

        let scope = resolve_scope_context(&conn, "material", &mat_id, None).unwrap();
        let tx = conn.transaction().unwrap();
        tx.execute(
            "INSERT INTO task (id, kind, skill_id, scope_kind, scope_id, title, status, params_json,
                               total_steps, completed_steps, progress_pct, created_at, updated_at)
             VALUES (?1, 'skill', 'ks.learn.lecture-notes', 'material', ?2, 'Crash Resume Notes', 'running', ?3, 61, 24, 39.3, ?4, ?4)",
            params![&task_id, &mat_id, &params_json, now],
        )
        .unwrap();

        let mut ord = 0i64;
        for (idx, sec) in scope.sections.iter().enumerate() {
            let item_val = serde_json::to_value(sec).unwrap();
            let ch_num = idx + 1;
            let page = idx * 10 + 1;
            let ck_id = format!("ck_{ch_num:02}_1");

            for sub_id in ["ctx", "draft", "check"] {
                let step_key = format!("chapters:{idx}:{sub_id}");
                let step_kind = if sub_id == "ctx" { "retrieve" } else { "llm" };
                let input_json = serde_json::json!({
                    "mapStepId": "chapters",
                    "subStepId": sub_id,
                    "itemIndex": idx,
                    "itemCount": 20,
                    "item": item_val,
                })
                .to_string();

                let (status, output_json): (&str, Option<String>) = if idx < 8 {
                    match sub_id {
                        "ctx" => (
                            "completed",
                            Some(serde_json::json!({ "formattedContext": "cached", "chunks": [] }).to_string()),
                        ),
                        "draft" => (
                            "completed",
                            Some(serde_json::json!({ "text": format!("# Chapter {ch_num}\n\nCached content [[cite:{ck_id}|p.{page}]]") }).to_string()),
                        ),
                        _ => ("skipped", None),
                    }
                } else if idx == 8 && sub_id == "ctx" {
                    (
                        "completed",
                        Some(serde_json::json!({
                            "formattedContext": "[chunk:ck_09_1|p.81] Chapter 9 core concept part 1 covering theorem 9.1 on page 81.\n\n[chunk:ck_09_2|p.86] Chapter 9 core concept part 2 covering theorem 9.2 on page 86.",
                            "chunks": []
                        }).to_string()),
                    )
                } else if idx == 8 && sub_id == "draft" {
                    ("running", None)
                } else {
                    ("pending", None)
                };

                tx.execute(
                    "INSERT INTO task_step (id, task_id, step_key, ord, title, step_kind, status, input_json, output_json, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10)",
                    params![
                        format!("step-{ord}"),
                        &task_id,
                        step_key,
                        ord,
                        sec.title,
                        step_kind,
                        status,
                        input_json,
                        output_json,
                        now
                    ],
                )
                .unwrap();
                ord += 1;
            }
        }

        tx.execute(
            "INSERT INTO task_step (id, task_id, step_key, ord, title, step_kind, status, input_json, output_json, created_at, updated_at)
             VALUES (?1, ?2, 'merge', ?3, 'merge', 'reduce', 'pending', '{}', NULL, ?4, ?4)",
            params![format!("step-{ord}"), &task_id, ord, now],
        )
        .unwrap();
        tx.commit().unwrap();
    }

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ChapterEchoResponder { mode: "brief" })
        .expect(12)
        .mount(&server)
        .await;

    let conn = open_db(&db_path).unwrap();
    let recovered = recover_interrupted_tasks(&conn).unwrap();
    assert_eq!(recovered, 1);

    let detail_after_recovery = task_get(&conn, &task_id).unwrap();
    assert_eq!(detail_after_recovery.task.status, TaskStatus::Paused);
    assert_eq!(
        detail_after_recovery.task.error_code.as_deref(),
        Some("task_interrupted")
    );
    let ch9_draft = detail_after_recovery
        .steps
        .iter()
        .find(|s| s.step_key == "chapters:8:draft")
        .unwrap();
    assert_eq!(ch9_draft.status, TaskStepStatus::Pending);

    let state = build_state(conn, dir.path());
    configure_deepseek_roles(&state, &server.uri(), None, "en-US", None);

    let resumed = resume_task_to_completion(Arc::clone(&state), task_id.clone(), noop_emitter())
        .await
        .unwrap();
    assert_eq!(resumed.status, TaskStatus::Completed);

    let aid = resumed.artifact_id.unwrap();
    let conn = state.db.lock().unwrap();
    let artifact = artifact_get(&conn, &aid).unwrap();
    assert!(artifact.content_md.contains("Cached content [[cite:ck_01_1|p.1]]"));
    assert!(artifact.content_md.contains("Cached content [[cite:ck_08_1|p.71]]"));
    assert!(artifact.content_md.contains("# Chapter 9\n\n- Brief key point [[cite:ck_09_1|p.81]]"));
    assert!(artifact.content_md.contains("# Chapter 20\n\n- Brief key point [[cite:ck_20_1|p.191]]"));
}

struct FailChapter5Responder {
    fail_ch5: Arc<AtomicBool>,
    calls: Arc<AtomicUsize>,
}

impl Respond for FailChapter5Responder {
    fn respond(&self, req: &Request) -> ResponseTemplate {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let body = String::from_utf8_lossy(&req.body);
        let payload: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
        let user_txt = payload["messages"][1]["content"].as_str().unwrap_or("");
        let ch_num = (1..=20)
            .rev()
            .find(|n| user_txt.contains(&format!("Chapter {n}:")))
            .unwrap_or(1);

        if ch_num == 5 && self.fail_ch5.load(Ordering::SeqCst) {
            return ResponseTemplate::new(400).set_body_string("Simulated chapter 5 error");
        }

        let ck_id = format!("ck_{ch_num:02}_1");
        let page = (ch_num - 1) * 10 + 1;
        ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "choices": [{
                "message": {
                    "content": format!("# Chapter {ch_num}\n\nRecovered body [[cite:{ck_id}|p.{page}]]")
                }
            }],
            "usage": { "prompt_tokens": 50, "completion_tokens": 25 }
        }))
    }
}

#[tokio::test]
async fn partial_step_failure_and_retry_failed_reruns_only_failed_step() {
    let server = MockServer::start().await;
    let fail_ch5 = Arc::new(AtomicBool::new(true));
    let calls = Arc::new(AtomicUsize::new(0));

    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(FailChapter5Responder {
            fail_ch5: Arc::clone(&fail_ch5),
            calls: Arc::clone(&calls),
        })
        .mount(&server)
        .await;

    let dir = tempdir().unwrap();
    let conn = open_memory().unwrap();
    seed_builtin_skills(&conn).unwrap();
    let (_course_id, mat_id) = seed_20_chapter_textbook(&conn);
    let state = build_state(conn, dir.path());
    configure_deepseek_roles(&state, &server.uri(), None, "en-US", None);

    let err = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.learn.lecture-notes".to_string(),
            scope_kind: "material".to_string(),
            scope_id: mat_id,
            section_ids: None,
            detail: Some("brief".to_string()),
            out_lang: None,
            custom_prompt: None,
            title: None,
        },
        noop_emitter(),
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "http");
    assert_eq!(calls.load(Ordering::SeqCst), 20);

    let failed_task_id = {
        let conn = state.db.lock().unwrap();
        let tasks = task_list(&conn, Some("material"), Some("mat-200p")).unwrap();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].status, TaskStatus::Failed);
        let detail = task_get(&conn, &tasks[0].id).unwrap();
        let failed_steps: Vec<_> = detail
            .steps
            .iter()
            .filter(|s| s.status == TaskStepStatus::Failed)
            .collect();
        assert_eq!(failed_steps.len(), 1);
        assert_eq!(failed_steps[0].step_key, "chapters:4:draft");
        tasks[0].id.clone()
    };

    fail_ch5.store(false, Ordering::SeqCst);
    calls.store(0, Ordering::SeqCst);

    let retried = retry_failed_task_to_completion(
        Arc::clone(&state),
        failed_task_id,
        noop_emitter(),
    )
    .await
    .unwrap();
    assert_eq!(retried.status, TaskStatus::Completed);
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    let conn = state.db.lock().unwrap();
    let artifact = artifact_get(&conn, &retried.artifact_id.unwrap()).unwrap();
    assert!(artifact.content_md.contains("# Chapter 5\n\nRecovered body"));
    assert!(artifact.content_md.contains("# Chapter 20\n\nRecovered body"));
}

#[tokio::test]
async fn cost_estimator_task_cancel_and_step_kinds_validate_render_vision() {
    let dir = tempdir().unwrap();
    let conn = open_memory().unwrap();
    seed_builtin_skills(&conn).unwrap();
    let (_course_id, mat_id) = seed_20_chapter_textbook(&conn);
    let state = build_state(conn, dir.path());

    {
        let conn = state.db.lock().unwrap();
        let oa = upsert_provider(
            &conn,
            state.secrets.as_ref(),
            ProviderInput {
                id: None,
                name: "OpenAI".to_string(),
                kind: ProviderKind::OpenaiCompatible,
                base_url: "https://api.openai.com/v1".to_string(),
                api_key: Some("sk-oa".to_string()),
            },
        )
        .unwrap();
        let mut roles = HashMap::new();
        roles.insert(
            ModelRole::Main,
            ModelRef {
                provider_id: oa.id,
                model: "gpt-4o".to_string(),
            },
        );
        set_settings(
            &conn,
            &AppSettings {
                ui_lang: "en-US".to_string(),
                roles,
                ..AppSettings::default()
            },
        )
        .unwrap();

        let est = estimate_skill_cost(
            &conn,
            state.secrets.as_ref(),
            &RunSkillRequest {
                skill_id: "ks.learn.lecture-notes".to_string(),
                scope_kind: "material".to_string(),
                scope_id: mat_id.clone(),
                section_ids: None,
                detail: Some("standard".to_string()),
                out_lang: None,
                custom_prompt: None,
                title: None,
            },
        )
        .unwrap();
        assert!(!est.is_deepseek_pricing);
        assert!(
            est.estimated_cost_cny > 0.0,
            "expected multi-provider pricing for gpt-4o to yield > 0 CNY"
        );
        assert!(est.prompt_tokens > 0);
    }

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(Duration::from_millis(80))
                .set_body_json(serde_json::json!({
                    "choices": [{ "message": { "content": "Vision & slow response" } }],
                    "usage": { "prompt_tokens": 40, "completion_tokens": 15 }
                })),
        )
        .mount(&server)
        .await;

    configure_deepseek_roles(&state, &server.uri(), Some(&server.uri()), "en-US", None);
    {
        let conn = state.db.lock().unwrap();
        let est_brief = estimate_skill_cost(
            &conn,
            state.secrets.as_ref(),
            &RunSkillRequest {
                skill_id: "ks.learn.lecture-notes".to_string(),
                scope_kind: "material".to_string(),
                scope_id: mat_id.clone(),
                section_ids: None,
                detail: Some("brief".to_string()),
                out_lang: None,
                custom_prompt: None,
                title: None,
            },
        )
        .unwrap();
        let est_deep = estimate_skill_cost(
            &conn,
            state.secrets.as_ref(),
            &RunSkillRequest {
                skill_id: "ks.learn.lecture-notes".to_string(),
                scope_kind: "material".to_string(),
                scope_id: mat_id.clone(),
                section_ids: None,
                detail: Some("deep".to_string()),
                out_lang: None,
                custom_prompt: None,
                title: None,
            },
        )
        .unwrap();
        assert!(est_brief.is_deepseek_pricing);
        assert!(est_brief.estimated_cost_cny > 0.0);
        assert!(est_deep.completion_tokens > est_brief.completion_tokens);
    }

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<TaskEvent>();
    let emit: TaskEmitter = Arc::new(move |ev: TaskEvent| {
        let _ = tx.send(ev);
    });
    let started = start_skill_task_bg(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.learn.lecture-notes".to_string(),
            scope_kind: "material".to_string(),
            scope_id: mat_id,
            section_ids: None,
            detail: Some("brief".to_string()),
            out_lang: None,
            custom_prompt: None,
            title: None,
        },
        emit.clone(),
    )
    .await
    .unwrap();
    assert_eq!(started.status, TaskStatus::Running);
    let _ = rx.recv().await;
    let cancelled = cancel_task(&state, &started.id, &emit).unwrap();
    assert_eq!(cancelled.status, TaskStatus::Cancelled);

    let env = build_jinja_env(&HashMap::new()).unwrap();
    let ctx = serde_json::json!({
        "raw": { "output": "{\"knowledgePoints\":[{\"title\":\"Limit\",\"summary\":\"Def\",\"difficulty\":2,\"importance\":4,\"chunkIds\":[]}]}" },
        "topic": "Limits"
    });
    let val_step = SkillStepDef {
        id: "val".to_string(),
        step_use: StepKind::Validate,
        role: None,
        prompt: None,
        when: None,
        with: serde_json::json!({ "from": "{{ raw.output }}", "schema": "knowledge_points_v1" }),
        output: None,
        over: None,
        steps: Vec::new(),
    };
    let validated = execute_validate_step(&val_step, &env, &ctx).unwrap();
    assert_eq!(validated["knowledgePoints"][0]["title"], "Limit");

    let render_step = SkillStepDef {
        id: "rnd".to_string(),
        step_use: StepKind::Render,
        role: None,
        prompt: None,
        when: None,
        with: serde_json::json!({ "template": "# Rendered {{ topic }}" }),
        output: None,
        over: None,
        steps: Vec::new(),
    };
    let rendered = execute_render_step(&render_step, &env, &ctx).unwrap();
    assert_eq!(rendered["text"], "# Rendered Limits");

    let materials_dir = dir.path().join("materials");
    std::fs::create_dir_all(&materials_dir).unwrap();
    let img_path = materials_dir.join("sample.png");
    std::fs::write(&img_path, b"\x89PNG\r\n\x1a\nPNG_BYTES").unwrap();
    let vis_step = SkillStepDef {
        id: "vis".to_string(),
        step_use: StepKind::Vision,
        role: Some("vision".to_string()),
        prompt: None,
        when: None,
        with: serde_json::json!({
            "image_path": img_path.to_string_lossy().to_string(),
            "instruction": "Read formula"
        }),
        output: None,
        over: None,
        steps: Vec::new(),
    };
    let (vis_out, vis_usage, _) = execute_vision_step(
        &state,
        &started.id,
        "vis-step-1",
        &vis_step,
        &env,
        &ctx,
        &CancellationToken::new(),
    )
    .await
    .unwrap();
    assert_eq!(vis_out["text"], "Vision & slow response");
    assert_eq!(vis_usage.prompt_tokens, 40);
}

#[tokio::test]
async fn section_subtree_expansion_cascade_and_soft_deleted_chunk_resilience() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "choices": [{ "message": { "content": "# Subtree Notes\n\nBody [[cite:c_child|p.2]]" } }],
            "usage": { "prompt_tokens": 30, "completion_tokens": 20 }
        })))
        .expect(2)
        .mount(&server)
        .await;

    let dir = tempdir().unwrap();
    let conn = open_memory().unwrap();
    seed_builtin_skills(&conn).unwrap();
    let course = course_create(&conn, "Hierarchy Course", None).unwrap();
    let now = now_millis();
    conn.execute(
        "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, warnings_json, created_at, updated_at)
         VALUES ('m_hier', ?1, 'pdf', 'Hierarchy', '/tmp/h.pdf', 'sha-h', 10, 'ready', '[]', ?2, ?2)",
        params![&course.id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
         VALUES ('sec_p1', 'm_hier', NULL, 0, 1, 'Part 1', 1, 5),
                ('sec_c1', 'm_hier', 'sec_p1', 1, 2, 'Sub 1.1', 1, 5),
                ('sec_p2', 'm_hier', NULL, 2, 1, 'Part 2', 6, 10)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, token_count)
         VALUES ('c_child', 'sec_c1', 'm_hier', 0, 'Nested child chunk text', 2, 2, 10),
                ('c_p2', 'sec_p2', 'm_hier', 1, 'Part 2 text', 7, 7, 10)",
        [],
    )
    .unwrap();

    let state = build_state(conn, dir.path());
    configure_deepseek_roles(&state, &server.uri(), None, "en-US", None);

    // Pass section_ids out of order and include both parent + child; parent deduplicates child and sorts canonically.
    let task = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.learn.lecture-notes".to_string(),
            scope_kind: "material".to_string(),
            scope_id: "m_hier".to_string(),
            section_ids: Some(vec![
                "sec_p2".to_string(),
                "sec_c1".to_string(),
                "sec_p1".to_string(),
            ]),
            detail: Some("brief".to_string()),
            out_lang: None,
            custom_prompt: None,
            title: None,
        },
        noop_emitter(),
    )
    .await
    .unwrap();

    let aid = task.artifact_id.unwrap();
    let conn = state.db.lock().unwrap();
    let detail = artifact_get(&conn, &aid).unwrap();
    assert_eq!(detail.section_ids, vec!["sec_p1", "sec_p2"]);

    // Simulate outline regeneration deleting old section rows: ON DELETE CASCADE on artifact_section must succeed!
    conn.execute("DELETE FROM section WHERE material_id = 'm_hier'", [])
        .unwrap();
    let detail_after_del = artifact_get(&conn, &aid).unwrap();
    assert!(detail_after_del.section_ids.is_empty());

    // Soft-delete material -> chunks_resolve gracefully returns empty without error
    conn.execute(
        "UPDATE material SET deleted_at = ?1 WHERE id = 'm_hier'",
        [now_millis()],
    )
    .unwrap();
    let resolved = chunks_resolve(&conn, &["c_child".to_string()]).unwrap();
    assert!(resolved.is_empty());
}

#[tokio::test]
async fn extract_kp_multi_batch_triggers_reduce_synthesis() {
    let server = MockServer::start().await;
    let calls = Arc::new(AtomicUsize::new(0));

    struct BatchAndReduceResponder(Arc<AtomicUsize>);
    impl Respond for BatchAndReduceResponder {
        fn respond(&self, req: &Request) -> ResponseTemplate {
            let n = self.0.fetch_add(1, Ordering::SeqCst);
            let body = String::from_utf8_lossy(&req.body);
            let payload: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
            let user_txt = payload["messages"][1]["content"].as_str().unwrap_or("");
            let content = if user_txt.contains("Batch knowledge point candidates") {
                assert!(user_txt.contains("Set Theory") && user_txt.contains("Functions"));
                serde_json::json!({
                    "knowledgePoints": [
                        {
                            "title": "Set Theory",
                            "summary": "Foundations of sets.",
                            "difficulty": 1,
                            "importance": 4,
                            "tags": ["math"],
                            "chunkIds": ["ck_b1"],
                            "prerequisites": []
                        },
                        {
                            "title": "Functions",
                            "summary": "Mappings between sets.",
                            "difficulty": 2,
                            "importance": 5,
                            "tags": ["math"],
                            "chunkIds": ["ck_b2"],
                            "prerequisites": ["Set Theory"]
                        }
                    ]
                })
                .to_string()
            } else if user_txt.contains("[chunk:ck_b1|p.1]") {
                assert!(
                    user_txt.contains("Set theory basics"),
                    "Expected batch 1 chunk text in extract prompt: {user_txt}"
                );
                serde_json::json!({
                    "knowledgePoints": [{
                        "title": "Set Theory",
                        "summary": "Sets.",
                        "difficulty": 1,
                        "importance": 4,
                        "chunkIds": ["ck_b1"],
                        "prerequisites": []
                    }]
                })
                .to_string()
            } else if user_txt.contains("[chunk:ck_b2|p.101]") {
                assert!(
                    user_txt.contains("Functions mapping sets"),
                    "Expected batch 2 chunk text in extract prompt: {user_txt}"
                );
                serde_json::json!({
                    "knowledgePoints": [{
                        "title": "Functions",
                        "summary": "Functions.",
                        "difficulty": 2,
                        "importance": 5,
                        "chunkIds": ["ck_b2"],
                        "prerequisites": ["Set Theory"]
                    }]
                })
                .to_string()
            } else {
                panic!("Extract prompt missing expected chunk header/text (call #{n}): {user_txt}");
            };
            ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "choices": [{ "message": { "content": content } }],
                "usage": { "prompt_tokens": 100, "completion_tokens": 50 }
            }))
        }
    }

    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(BatchAndReduceResponder(Arc::clone(&calls)))
        .expect(3) // 2 map batches + 1 reduce synthesis!
        .mount(&server)
        .await;

    let dir = tempdir().unwrap();
    let conn = open_memory().unwrap();
    seed_builtin_skills(&conn).unwrap();
    let course = course_create(&conn, "Large Book", None).unwrap();
    let now = now_millis();
    conn.execute(
        "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, warnings_json, created_at, updated_at)
         VALUES ('m_big', ?1, 'pdf', 'Big Book', '/tmp/big.pdf', 'sha-big', 200, 'ready', '[]', ?2, ?2)",
        params![&course.id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
         VALUES ('s_b1', 'm_big', NULL, 0, 1, 'Ch1', 1, 100),
                ('s_b2', 'm_big', NULL, 1, 1, 'Ch2', 101, 200)",
        [],
    )
    .unwrap();
    // Each chunk has token_count = 15000 so 15000 + 15000 > 20000 forces 2 batches
    conn.execute(
        "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, token_count)
         VALUES ('ck_b1', 's_b1', 'm_big', 0, 'Set theory basics', 1, 1, 15000),
                ('ck_b2', 's_b2', 'm_big', 1, 'Functions mapping sets', 101, 101, 15000)",
        [],
    )
    .unwrap();

    let state = build_state(conn, dir.path());
    configure_deepseek_roles(&state, &server.uri(), None, "en-US", None);

    let view = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.learn.extract-kp".to_string(),
            scope_kind: "material".to_string(),
            scope_id: "m_big".to_string(),
            section_ids: None,
            detail: None,
            out_lang: None,
            custom_prompt: None,
            title: None,
        },
        noop_emitter(),
    )
    .await
    .unwrap();
    assert_eq!(view.status, TaskStatus::Completed);
    assert_eq!(calls.load(Ordering::SeqCst), 3);

    let conn = state.db.lock().unwrap();
    let kps = knowledge_points_list(&conn, Some(&course.id), None).unwrap();
    assert_eq!(kps.len(), 2);
    let func_kp = kps.iter().find(|k| k.title == "Functions").unwrap();
    let set_kp = kps.iter().find(|k| k.title == "Set Theory").unwrap();
    assert_eq!(func_kp.prereq_ids, vec![set_kp.id.clone()]);
}

fn db_locking_emitter(state: &Arc<AppState>) -> (TaskEmitter, Arc<Mutex<Vec<String>>>) {
    let state_clone = Arc::clone(state);
    let events = Arc::new(Mutex::new(Vec::new()));
    let events_clone = Arc::clone(&events);
    let emitter: TaskEmitter = Arc::new(move |ev: TaskEvent| {
        let (label, task_id) = match &ev {
            TaskEvent::Started { task } => ("Started".to_string(), task.id.clone()),
            TaskEvent::StepStarted {
                task_id, step_key, ..
            } => (format!("StepStarted:{step_key}"), task_id.clone()),
            TaskEvent::StepCompleted {
                task_id, step_key, ..
            } => (format!("StepCompleted:{step_key}"), task_id.clone()),
            TaskEvent::StepFailed {
                task_id, step_key, ..
            } => (format!("StepFailed:{step_key}"), task_id.clone()),
            TaskEvent::Completed { task, .. } => ("Completed".to_string(), task.id.clone()),
            TaskEvent::Failed { task, .. } => ("Failed".to_string(), task.id.clone()),
            TaskEvent::Cancelled { task } => ("Cancelled".to_string(), task.id.clone()),
        };
        // Mirror commands::make_task_emitter: synchronously lock state.db and read task view on EVERY event.
        let conn = state_clone.db.lock().unwrap();
        let _ = crate::tasks::repo::get_task_view(&conn, &task_id).unwrap();
        drop(conn);
        events_clone.lock().unwrap().push(label);
    });
    (emitter, events)
}

#[tokio::test]
async fn db_locking_emitter_does_not_deadlock_on_step_failed_reduce_failed_or_cancelled() {
    // 1) Single-step StepFailed with DB-locking emitter (mirrors commands::make_task_emitter)
    {
        let server = MockServer::start().await;
        let fail_ch5 = Arc::new(AtomicBool::new(true));
        let calls = Arc::new(AtomicUsize::new(0));
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(FailChapter5Responder {
                fail_ch5,
                calls,
            })
            .mount(&server)
            .await;

        let dir = tempdir().unwrap();
        let conn = open_memory().unwrap();
        seed_builtin_skills(&conn).unwrap();
        let (_course_id, mat_id) = seed_20_chapter_textbook(&conn);
        let state = build_state(conn, dir.path());
        configure_deepseek_roles(&state, &server.uri(), None, "en-US", None);

        let (emitter, events) = db_locking_emitter(&state);
        let err = run_skill_task_to_completion(
            Arc::clone(&state),
            RunSkillRequest {
                skill_id: "ks.learn.lecture-notes".to_string(),
                scope_kind: "material".to_string(),
                scope_id: mat_id,
                section_ids: None,
                detail: Some("brief".to_string()),
                out_lang: None,
                custom_prompt: None,
                title: None,
            },
            emitter,
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, "http");
        let log = events.lock().unwrap();
        assert!(log.iter().any(|e| e == "StepFailed:chapters:4:draft"));
        assert!(log.iter().any(|e| e == "Failed"));
    }

    // 2) Reduce StepFailed with DB-locking emitter
    {
        struct ReduceFailResponder;
        impl Respond for ReduceFailResponder {
            fn respond(&self, req: &Request) -> ResponseTemplate {
                let body = String::from_utf8_lossy(&req.body);
                let payload: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
                let user_txt = payload["messages"][1]["content"].as_str().unwrap_or("");
                if user_txt.contains("Batch knowledge point candidates") {
                    return ResponseTemplate::new(400).set_body_string("Simulated reduce failure");
                }
                let kp_title = if user_txt.contains("[chunk:ck_r1|p.1]") {
                    "Topic One"
                } else {
                    "Topic Two"
                };
                ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "choices": [{
                        "message": {
                            "content": serde_json::json!({
                                "knowledgePoints": [{
                                    "title": kp_title,
                                    "summary": "Summary.",
                                    "difficulty": 2,
                                    "importance": 3,
                                    "chunkIds": [],
                                    "prerequisites": []
                                }]
                            }).to_string()
                        }
                    }],
                    "usage": { "prompt_tokens": 20, "completion_tokens": 10 }
                }))
            }
        }

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(ReduceFailResponder)
            .expect(3..=4)
            .mount(&server)
            .await;

        let dir = tempdir().unwrap();
        let conn = open_memory().unwrap();
        seed_builtin_skills(&conn).unwrap();
        let course = course_create(&conn, "Reduce Fail Course", None).unwrap();
        let now = now_millis();
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, warnings_json, created_at, updated_at)
             VALUES ('m_rfail', ?1, 'pdf', 'RBook', '/tmp/r.pdf', 'sha-r', 20, 'ready', '[]', ?2, ?2)",
            params![&course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
             VALUES ('s_r1', 'm_rfail', NULL, 0, 1, 'Ch1', 1, 10),
                    ('s_r2', 'm_rfail', NULL, 1, 1, 'Ch2', 11, 20)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, token_count)
             VALUES ('ck_r1', 's_r1', 'm_rfail', 0, 'First batch chunk text', 1, 1, 15000),
                    ('ck_r2', 's_r2', 'm_rfail', 1, 'Second batch chunk text', 11, 11, 15000)",
            [],
        )
        .unwrap();

        let state = build_state(conn, dir.path());
        configure_deepseek_roles(&state, &server.uri(), None, "en-US", None);

        let (emitter, events) = db_locking_emitter(&state);
        let err = run_skill_task_to_completion(
            Arc::clone(&state),
            RunSkillRequest {
                skill_id: "ks.learn.extract-kp".to_string(),
                scope_kind: "material".to_string(),
                scope_id: "m_rfail".to_string(),
                section_ids: None,
                detail: None,
                out_lang: None,
                custom_prompt: None,
                title: None,
            },
            emitter,
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, "http");
        let log = events.lock().unwrap();
        assert!(log.iter().any(|e| e == "StepFailed:merge_kps"));
        assert!(log.iter().any(|e| e == "Failed"));
    }

    // 3) Cancelled flow with DB-locking emitter (both cancel_task and execute_task_loop)
    {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_delay(Duration::from_millis(120))
                    .set_body_json(serde_json::json!({
                        "choices": [{ "message": { "content": "# Slow" } }],
                        "usage": { "prompt_tokens": 10, "completion_tokens": 5 }
                    })),
            )
            .mount(&server)
            .await;

        let dir = tempdir().unwrap();
        let conn = open_memory().unwrap();
        seed_builtin_skills(&conn).unwrap();
        let (_course_id, mat_id) = seed_20_chapter_textbook(&conn);
        let state = build_state(conn, dir.path());
        configure_deepseek_roles(&state, &server.uri(), None, "en-US", None);

        let (emitter, events) = db_locking_emitter(&state);
        let started = start_skill_task_bg(
            Arc::clone(&state),
            RunSkillRequest {
                skill_id: "ks.learn.lecture-notes".to_string(),
                scope_kind: "material".to_string(),
                scope_id: mat_id,
                section_ids: None,
                detail: Some("brief".to_string()),
                out_lang: None,
                custom_prompt: None,
                title: None,
            },
            emitter.clone(),
        )
        .await
        .unwrap();

        tokio::time::sleep(Duration::from_millis(40)).await;
        let cancelled = cancel_task(&state, &started.id, &emitter).unwrap();
        assert_eq!(cancelled.status, TaskStatus::Cancelled);

        // Wait for background loop to finish its cancellation handler without deadlocking.
        for _ in 0..40 {
            let active = state.tasks.lock().unwrap().contains_key(&started.id);
            if !active {
                break;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
        assert!(!state.tasks.lock().unwrap().contains_key(&started.id));

        let log = events.lock().unwrap();
        assert!(log.iter().any(|e| e == "Cancelled"));
    }
}

#[tokio::test]
async fn edge_cases_detail_validation_step_output_context_skipped_map_and_cancelled_steps() {
    let dir = tempdir().unwrap();
    let conn = open_memory().unwrap();
    seed_builtin_skills(&conn).unwrap();
    let (_course_id, mat_id) = seed_20_chapter_textbook(&conn);
    let state = build_state(conn, dir.path());
    let server = MockServer::start().await;
    configure_deepseek_roles(&state, &server.uri(), None, "en-US", None);

    // 1) estimate_skill_cost rejects invalid detail
    {
        let conn = state.db.lock().unwrap();
        let err = estimate_skill_cost(
            &conn,
            state.secrets.as_ref(),
            &RunSkillRequest {
                skill_id: "ks.learn.lecture-notes".to_string(),
                scope_kind: "material".to_string(),
                scope_id: mat_id.clone(),
                section_ids: None,
                detail: Some("ultra".to_string()),
                out_lang: None,
                custom_prompt: None,
                title: None,
            },
        )
        .unwrap_err();
        assert_eq!(err.code, "invalid_input");
    }

    // 2) step_output_for_context only unwraps "text" when it's the sole key
    assert_eq!(
        crate::tasks::runner::step_output_for_context(r#"{"text":"hello"}"#),
        serde_json::Value::String("hello".to_string())
    );
    let multi = crate::tasks::runner::step_output_for_context(r#"{"text":"hello","extra":123}"#);
    assert!(multi.is_object());
    assert_eq!(multi["text"], "hello");
    assert_eq!(multi["extra"], 123);

    // 3) StepKind::Map with false `when` marks all materialized child rows `'skipped'`
    {
        let skip_map_yaml = r##"
id: ks.test.skip-map
version: "1.0.0"
name: { zh-CN: 跳过Map, en-US: SkipMap }
description: { zh-CN: 测试, en-US: Test }
stage: learn
scope: [material]
params:
  detail:
    type: enum
    values: [brief, deep]
    default: brief
steps:
  - id: deep_only
    use: map
    over: sections
    when: "{{ detail == 'deep' }}"
    steps:
      - id: ctx
        use: retrieve
        with:
          scope: section
          section_id: "{{ item.id }}"
          top_k: 5
  - id: summary
    use: render
    with:
      template: "# Done {{ detail }}"
output:
  type: document
  from: "{{ summary.output }}"
"##;
        let def = parse_and_validate_skill_yaml(skip_map_yaml).unwrap();
        let conn = state.db.lock().unwrap();
        let now = now_millis();
        conn.execute(
            "INSERT INTO skill (id, slug, version, source, stage, scope_json, name_json, description_json, definition_yaml, enabled, created_at, updated_at)
             VALUES (?1, ?2, '1.0.0', 'custom', 'learn', ?3, ?4, ?5, ?6, 1, ?7, ?7)",
            params![
                "skill-skip-map",
                def.id,
                serde_json::to_string(&def.scope).unwrap(),
                serde_json::to_string(&def.name).unwrap(),
                serde_json::to_string(&def.description).unwrap(),
                skip_map_yaml,
                now
            ],
        )
        .unwrap();
    }

    let skipped_task = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.test.skip-map".to_string(),
            scope_kind: "material".to_string(),
            scope_id: mat_id.clone(),
            section_ids: Some(vec!["ch_01".to_string(), "ch_02".to_string()]),
            detail: Some("brief".to_string()),
            out_lang: None,
            custom_prompt: None,
            title: None,
        },
        noop_emitter(),
    )
    .await
    .unwrap();
    assert_eq!(skipped_task.status, TaskStatus::Completed);
    {
        let mut conn = state.db.lock().unwrap();
        let detail = task_get(&conn, &skipped_task.id).unwrap();
        let map_steps: Vec<_> = detail
            .steps
            .iter()
            .filter(|s| s.step_key.starts_with("deep_only:"))
            .collect();
        assert_eq!(map_steps.len(), 2);
        assert!(map_steps.iter().all(|s| s.status == TaskStepStatus::Skipped));

        // 4) mark_task_cancelled resets late 'running' steps even when task is already 'cancelled'
        conn.execute(
            "UPDATE task SET status = 'cancelled' WHERE id = ?1",
            [&skipped_task.id],
        )
        .unwrap();
        conn.execute(
            "UPDATE task_step SET status = 'running' WHERE id = ?1",
            [&detail.steps[0].id],
        )
        .unwrap();
        let _ = crate::tasks::repo::mark_task_cancelled(&mut conn, &skipped_task.id).unwrap();
        let detail_after = task_get(&conn, &skipped_task.id).unwrap();
        assert_eq!(detail_after.steps[0].status, TaskStepStatus::Paused);
    }

    // 5) execute_retrieve_step truncates to top_k after merging rag_search hits
    {
        let conn = state.db.lock().unwrap();
        conn.execute(
            "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, token_count)
             VALUES ('ck_extra_rag', 'ch_02', ?1, 999, 'Special unique keyword xyzzyquantum in chapter two.', 15, 15, 20)",
            [&mat_id],
        )
        .unwrap();
    }
    let scope = {
        let conn = state.db.lock().unwrap();
        resolve_scope_context(&conn, "material", &mat_id, Some(&["ch_01".to_string()])).unwrap()
    };
    let env = build_jinja_env(&HashMap::new()).unwrap();
    let retrieve_step = SkillStepDef {
        id: "ctx".to_string(),
        step_use: StepKind::Retrieve,
        role: None,
        prompt: None,
        when: None,
        with: serde_json::json!({
            "scope": "section",
            "top_k": 2,
            "include_neighbors": false,
            "query": "xyzzyquantum"
        }),
        output: None,
        over: None,
        steps: Vec::new(),
    };
    let out = crate::skills::executor::execute_retrieve_step(
        &state,
        &scope,
        &retrieve_step,
        Some(&scope.sections[0]),
        &env,
        &serde_json::json!({}),
    )
    .await
    .unwrap();
    assert_eq!(out["chunks"].as_array().unwrap().len(), 2);

    // 6) zh-CN lecture prompt template keeps static <!-- SYSTEM --> prefix and populates ctx.output.formattedContext
    let bundle = {
        let conn = state.db.lock().unwrap();
        crate::skills::loader::get_skill_bundle(&conn, "ks.learn.lecture-notes").unwrap()
    };
    let zh_env = build_jinja_env(&bundle.templates).unwrap();
    let render_zh = |title: &str, ck: &str| {
        let ctx = serde_json::json!({
            "detail": "standard",
            "out_lang": "zh-CN",
            "item": { "title": title, "pageStart": 1, "pageEnd": 10 },
            "ctx": { "output": { "formattedContext": format!("[chunk:{ck}|p.1] 中文正文") } },
        });
        let rendered = crate::skills::template::render_named_template(
            &zh_env,
            "prompts/lecture.zh-CN.md.j2",
            &ctx,
        )
        .unwrap();
        split_system_user_messages(&rendered)
    };
    let m1 = render_zh("第一章 矩阵", "ck_z1");
    let m2 = render_zh("第二章 行列式", "ck_z2");
    assert_eq!(m1[0].content, m2[0].content);
    assert!(m1[1].content.contains("[chunk:ck_z1|p.1] 中文正文"));
    assert!(m2[1].content.contains("[chunk:ck_z2|p.1] 中文正文"));
}

#[tokio::test]
async fn cross_course_plan_review_skill_includes_all_linked_course_open_mistakes() {
    use crate::materials::{StudyPlanInput, plan_upsert};

    let dir = tempdir().unwrap();
    let data_dir = dir.path().join("data");
    std::fs::create_dir_all(&data_dir).unwrap();
    let mut conn = open_db(&data_dir.join("cross_plan.db")).unwrap();
    seed_builtin_skills(&conn).unwrap();

    let c1 = course_create(&conn, "Course One", None).unwrap();
    let c2 = course_create(&conn, "Course Two", None).unwrap();
    let now = now_millis();
    let m1_id = uuid::Uuid::now_v7().to_string();
    let m2_id = uuid::Uuid::now_v7().to_string();
    conn.execute(
        "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
         VALUES (?1, ?2, 'pdf', 'M1.pdf', 'm1.pdf', 'a', 'ready', ?5, ?5),
                (?3, ?4, 'pdf', 'M2.pdf', 'm2.pdf', 'b', 'ready', ?5, ?5)",
        params![m1_id, c1.id, m2_id, c2.id, now],
    )
    .unwrap();

    let kp1 = uuid::Uuid::now_v7().to_string();
    let kp2 = uuid::Uuid::now_v7().to_string();
    conn.execute(
        "INSERT INTO knowledge_point (id, course_id, material_id, title, summary, created_at, updated_at)
         VALUES (?1, ?2, ?3, 'KP_C1', 'Summary 1', ?7, ?7),
                (?4, ?5, ?6, 'KP_C2', 'Summary 2', ?7, ?7)",
        params![kp1, c1.id, m1_id, kp2, c2.id, m2_id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO mistake (id, course_id, kp_id, status, error_type, stem, created_at, updated_at)
         VALUES (?1, ?2, ?3, 'open', 'knowledge_gap', 'C2 Mistake Stem', ?4, ?4)",
        params![uuid::Uuid::now_v7().to_string(), c2.id, kp2, now],
    )
    .unwrap();

    let plan = plan_upsert(
        &mut conn,
        StudyPlanInput {
            id: None,
            title: "Cross Course Plan".to_string(),
            goal: None,
            deadline: None,
            course_id: Some(c1.id.clone()),
            material_ids: vec![m1_id, m2_id],
        },
    )
    .unwrap();

    let server = MockServer::start().await;
    let captured_prompts = Arc::new(Mutex::new(Vec::<String>::new()));
    let captured_ref = Arc::clone(&captured_prompts);
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(move |req: &Request| {
            let body = String::from_utf8_lossy(&req.body).to_string();
            captured_ref.lock().unwrap().push(body);
            ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "choices": [{
                    "message": { "content": "# Cram Sheet\n\nReview C2 Mistake Stem." }
                }],
                "usage": { "prompt_tokens": 20, "completion_tokens": 15 }
            }))
        })
        .mount(&server)
        .await;

    let state = build_state(conn, &data_dir);
    configure_deepseek_roles(&state, &server.uri(), None, "en-US", Some("en-US"));

    let task = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.review.cram-sheet".to_string(),
            scope_kind: "plan".to_string(),
            scope_id: plan.id.clone(),
            section_ids: None,
            detail: None,
            out_lang: Some("en-US".to_string()),
            custom_prompt: None,
            title: None,
        },
        noop_emitter(),
    )
    .await
    .unwrap();
    assert_eq!(task.status, TaskStatus::Completed);

    let prompts = captured_prompts.lock().unwrap();
    assert!(!prompts.is_empty());
    assert!(
        prompts.iter().any(|p| p.contains("C2 Mistake Stem")),
        "Cross-course plan review skill must include open mistakes from linked course C2"
    );
}

#[tokio::test]
async fn knowledge_points_list_and_cram_sheet_exclude_soft_deleted_material() {
    use crate::materials::{StudyPlanInput, material_delete, plan_upsert};

    let dir = tempdir().unwrap();
    let data_dir = dir.path().join("data");
    std::fs::create_dir_all(&data_dir).unwrap();
    let mut conn = open_db(&data_dir.join("kp_cram_mat_del.db")).unwrap();
    seed_builtin_skills(&conn).unwrap();

    let c1 = course_create(&conn, "Course 1", None).unwrap();
    let c2 = course_create(&conn, "Course 2", None).unwrap();
    let now = now_millis();
    let m1_id = uuid::Uuid::now_v7().to_string();
    let m2_id = uuid::Uuid::now_v7().to_string();
    conn.execute(
        "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
         VALUES (?1, ?2, 'pdf', 'M1.pdf', 'm1.pdf', 'a', 'ready', ?5, ?5),
                (?3, ?4, 'pdf', 'M2.pdf', 'm2.pdf', 'b', 'ready', ?5, ?5)",
        params![m1_id, c1.id, m2_id, c2.id, now],
    )
    .unwrap();

    let kp_m1 = uuid::Uuid::now_v7().to_string();
    let kp_m2 = uuid::Uuid::now_v7().to_string();
    let kp_null = uuid::Uuid::now_v7().to_string();
    conn.execute(
        "INSERT INTO knowledge_point (id, course_id, material_id, title, summary, created_at, updated_at)
         VALUES (?1, ?2, ?3, 'KP_M1_Active', 'Summary 1', ?7, ?7),
                (?4, ?5, ?6, 'KP_M2_Deleted', 'Summary 2', ?7, ?7),
                (?8, ?2, NULL, 'KP_Standalone', 'Summary Null', ?7, ?7)",
        params![kp_m1, c1.id, m1_id, kp_m2, c2.id, m2_id, now, kp_null],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO mistake (id, course_id, kp_id, status, error_type, stem, created_at, updated_at)
         VALUES (?1, ?2, ?3, 'open', 'knowledge_gap', 'MISTAKE_C1_ACTIVE', ?7, ?7),
                (?4, ?5, ?6, 'open', 'knowledge_gap', 'MISTAKE_C2_DELETED_MAT', ?7, ?7)",
        params![
            uuid::Uuid::now_v7().to_string(),
            c1.id,
            kp_m1,
            uuid::Uuid::now_v7().to_string(),
            c2.id,
            kp_m2,
            now
        ],
    )
    .unwrap();

    let plan = plan_upsert(
        &mut conn,
        StudyPlanInput {
            id: None,
            title: "Cross Course Plan".to_string(),
            goal: None,
            deadline: None,
            course_id: Some(c1.id.clone()),
            material_ids: vec![m1_id.clone(), m2_id.clone()],
        },
    )
    .unwrap();

    // Real soft-delete on M2
    material_delete(&mut conn, &m2_id).unwrap();

    // knowledge_points_list must exclude M2's KP while preserving M1 and material_id IS NULL KPs
    let c2_kps = knowledge_points_list(&conn, Some(&c2.id), None).unwrap();
    assert!(c2_kps.is_empty());
    let m2_kps = knowledge_points_list(&conn, None, Some(&m2_id)).unwrap();
    assert!(m2_kps.is_empty());
    let c1_kps = knowledge_points_list(&conn, Some(&c1.id), None).unwrap();
    let c1_titles: Vec<&str> = c1_kps.iter().map(|k| k.title.as_str()).collect();
    assert!(c1_titles.contains(&"KP_M1_Active"));
    assert!(c1_titles.contains(&"KP_Standalone"));

    let server = MockServer::start().await;
    let captured_prompts = Arc::new(Mutex::new(Vec::<String>::new()));
    let captured_ref = Arc::clone(&captured_prompts);
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(move |req: &Request| {
            let body = String::from_utf8_lossy(&req.body).to_string();
            captured_ref.lock().unwrap().push(body);
            ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "choices": [{
                    "message": { "content": "# Cram Sheet\n\nActive content." }
                }],
                "usage": { "prompt_tokens": 20, "completion_tokens": 15 }
            }))
        })
        .mount(&server)
        .await;

    let state = build_state(conn, &data_dir);
    configure_deepseek_roles(&state, &server.uri(), None, "en-US", Some("en-US"));

    let task = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.review.cram-sheet".to_string(),
            scope_kind: "plan".to_string(),
            scope_id: plan.id.clone(),
            section_ids: None,
            detail: None,
            out_lang: Some("en-US".to_string()),
            custom_prompt: None,
            title: None,
        },
        noop_emitter(),
    )
    .await
    .unwrap();
    assert_eq!(task.status, TaskStatus::Completed);

    let prompts = captured_prompts.lock().unwrap();
    assert!(!prompts.is_empty());
    assert!(prompts.iter().any(|p| p.contains("MISTAKE_C1_ACTIVE")));
    assert!(
        !prompts.iter().any(|p| p.contains("MISTAKE_C2_DELETED_MAT")),
        "ks.review.cram-sheet must exclude open mistakes from soft-deleted material M2"
    );
}

#[tokio::test]
async fn cram_sheet_plan_excludes_soft_deleted_kp_mistake_from_excluded_material() {
    use crate::materials::{StudyPlanInput, plan_upsert};

    let dir = tempdir().unwrap();
    let data_dir = dir.path().join("data");
    std::fs::create_dir_all(&data_dir).unwrap();
    let mut conn = open_db(&data_dir.join("cram_excl_del_kp.db")).unwrap();
    seed_builtin_skills(&conn).unwrap();

    let course = course_create(&conn, "Cram Excl Course", None).unwrap();
    let now = now_millis();
    let mat_in = uuid::Uuid::now_v7().to_string();
    let mat_ex = uuid::Uuid::now_v7().to_string();
    conn.execute(
        "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
         VALUES (?1, ?2, 'pdf', 'In.pdf', 'in.pdf', 'a', 'ready', ?4, ?4),
                (?3, ?2, 'pdf', 'Ex.pdf', 'ex.pdf', 'b', 'ready', ?4, ?4)",
        params![mat_in, course.id, mat_ex, now],
    )
    .unwrap();

    let kp_in = uuid::Uuid::now_v7().to_string();
    let kp_ex_del = uuid::Uuid::now_v7().to_string();
    conn.execute(
        "INSERT INTO knowledge_point (id, course_id, material_id, title, summary, created_at, updated_at, deleted_at)
         VALUES (?1, ?2, ?3, 'KP_IN', 'In summary', ?6, ?6, NULL),
                (?4, ?2, ?5, 'KP_EX_DEL', 'Ex summary', ?6, ?6, ?6)",
        params![kp_in, course.id, mat_in, kp_ex_del, mat_ex, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO mistake (id, course_id, kp_id, status, error_type, stem, created_at, updated_at)
         VALUES (?1, ?2, ?3, 'open', 'knowledge_gap', 'MIS_IN_PLAN_ACTIVE', ?6, ?6),
                (?4, ?2, ?5, 'open', 'knowledge_gap', 'MIS_FROM_EXCLUDED_MAT_DEL_KP', ?6, ?6)",
        params![
            uuid::Uuid::now_v7().to_string(),
            course.id,
            kp_in,
            uuid::Uuid::now_v7().to_string(),
            kp_ex_del,
            now
        ],
    )
    .unwrap();

    let plan = plan_upsert(
        &mut conn,
        StudyPlanInput {
            id: None,
            title: "Cram In Only".to_string(),
            goal: None,
            deadline: None,
            course_id: Some(course.id.clone()),
            material_ids: vec![mat_in],
        },
    )
    .unwrap();

    let server = MockServer::start().await;
    let captured_prompts = Arc::new(Mutex::new(Vec::<String>::new()));
    let captured_ref = Arc::clone(&captured_prompts);
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(move |req: &Request| {
            let body = String::from_utf8_lossy(&req.body).to_string();
            captured_ref.lock().unwrap().push(body);
            ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "choices": [{
                    "message": { "content": "# Cram Sheet\n\nScoped." }
                }],
                "usage": { "prompt_tokens": 20, "completion_tokens": 15 }
            }))
        })
        .mount(&server)
        .await;

    let state = build_state(conn, &data_dir);
    configure_deepseek_roles(&state, &server.uri(), None, "en-US", Some("en-US"));

    let task = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.review.cram-sheet".to_string(),
            scope_kind: "plan".to_string(),
            scope_id: plan.id.clone(),
            section_ids: None,
            detail: None,
            out_lang: Some("en-US".to_string()),
            custom_prompt: None,
            title: None,
        },
        noop_emitter(),
    )
    .await
    .unwrap();
    assert_eq!(task.status, TaskStatus::Completed);

    let prompts = captured_prompts.lock().unwrap();
    assert!(!prompts.is_empty());
    assert!(prompts.iter().any(|p| p.contains("MIS_IN_PLAN_ACTIVE")));
    assert!(
        !prompts
            .iter()
            .any(|p| p.contains("MIS_FROM_EXCLUDED_MAT_DEL_KP")),
        "ks.review.cram-sheet must exclude soft-deleted KP mistakes from excluded materials"
    );
}

#[test]
fn kps_artifacts_chunks_resolve_and_mindmap_exclude_deleted_course_material_plan() {
    use crate::export::mindmap::{ExportMindmapRequest, MindmapFormat, export_mindmap};
    use crate::materials::{StudyPlanInput, course_delete, material_delete, plan_delete, plan_upsert};

    let dir = tempdir().unwrap();
    let data_dir = dir.path().join("data");
    std::fs::create_dir_all(&data_dir).unwrap();
    let mut conn = open_db(&data_dir.join("kps_arts_del.db")).unwrap();
    let now = now_millis();

    let c1 = course_create(&conn, "Course 1", None).unwrap();
    let c2 = course_create(&conn, "Course 2", None).unwrap();

    conn.execute(
        "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
         VALUES ('m1', ?1, 'pdf', 'M1.pdf', 'm1.pdf', 'a', 'ready', ?3, ?3),
                ('m2', ?1, 'pdf', 'M2.pdf', 'm2.pdf', 'b', 'ready', ?3, ?3),
                ('m3', ?2, 'pdf', 'M3.pdf', 'm3.pdf', 'c', 'ready', ?3, ?3)",
        params![c1.id, c2.id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
         VALUES ('s1', 'm1', NULL, 0, 1, 'Sec1', 1, 2),
                ('s3', 'm3', NULL, 0, 1, 'Sec3', 1, 2)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO chunk (id, material_id, section_id, ord, page_start, page_end, text, token_count)
         VALUES ('ch1', 'm1', 's1', 0, 1, 1, 'chunk 1', 2),
                ('ch3', 'm3', 's3', 0, 1, 1, 'chunk 3', 2)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO knowledge_point (id, course_id, material_id, section_id, title, summary, created_at, updated_at)
         VALUES ('kp_m1', ?1, 'm1', 's1', 'KP M1', 'S1', ?3, ?3),
                ('kp_c1_null', ?1, NULL, NULL, 'KP C1 Null', 'S1N', ?3, ?3),
                ('kp_c2_null', ?2, NULL, NULL, 'KP C2 Null', 'S2N', ?3, ?3)",
        params![c1.id, c2.id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO knowledge_point_chunk (kp_id, chunk_id, relevance)
         VALUES ('kp_c1_null', 'ch1', 1.0),
                ('kp_c2_null', 'ch3', 1.0)",
        [],
    )
    .unwrap();

    let p_del = plan_upsert(
        &mut conn,
        StudyPlanInput {
            id: None,
            title: "Plan To Delete".to_string(),
            goal: None,
            deadline: None,
            course_id: Some(c1.id.clone()),
            material_ids: vec!["m2".to_string()],
        },
    )
    .unwrap();

    conn.execute(
        "INSERT INTO artifact (id, course_id, material_id, plan_id, skill_id, stage, output_type, title, out_lang, detail_tier, content_md, metadata_json, created_at, updated_at)
         VALUES ('art_m1', ?1, 'm1', NULL, 'ks.learn.lecture-notes', 'learn', 'document', 'Art M1', 'en-US', 'brief', '# M1', '{}', ?4, ?4),
                ('art_pdel', ?1, NULL, ?2, 'ks.review.cram-sheet', 'review', 'document', 'Art Plan Del', 'en-US', 'brief', '# P', '{}', ?4, ?4),
                ('art_c2', ?3, NULL, NULL, 'ks.learn.lecture-notes', 'learn', 'document', 'Art C2', 'en-US', 'brief', '# C2', '{}', ?4, ?4),
                ('art_c1_act', ?1, 'm2', NULL, 'ks.learn.lecture-notes', 'learn', 'document', 'Art Active', 'en-US', 'brief', '# Act', '{}', ?4, ?4)",
        params![c1.id, p_del.id, c2.id, now],
    )
    .unwrap();

    material_delete(&mut conn, "m1").unwrap();
    plan_delete(&mut conn, &p_del.id).unwrap();
    course_delete(&mut conn, &c2.id).unwrap();

    let kps_all = knowledge_points_list(&conn, None, None).unwrap();
    let kp_ids: Vec<&str> = kps_all.iter().map(|k| k.id.as_str()).collect();
    assert_eq!(kp_ids, vec!["kp_c1_null"]);
    assert!(kps_all[0].chunk_ids.is_empty());
    assert!(knowledge_points_list(&conn, Some(&c2.id), None).unwrap().is_empty());

    assert!(chunks_resolve(&conn, &["ch1".to_string(), "ch3".to_string()]).unwrap().is_empty());

    let arts_all = artifacts_list(&conn, None, None, None, None).unwrap();
    let art_ids: Vec<&str> = arts_all.iter().map(|a| a.id.as_str()).collect();
    assert_eq!(art_ids, vec!["art_c1_act"]);
    for hidden_art in ["art_m1", "art_pdel", "art_c2"] {
        assert_eq!(artifact_get(&conn, hidden_art).unwrap_err().code, "artifact_not_found");
        assert_eq!(artifact_delete(&conn, hidden_art).unwrap_err().code, "artifact_not_found");
    }

    let state = build_state(conn, &data_dir);
    let err = export_mindmap(
        &state,
        ExportMindmapRequest {
            course_id: Some(c2.id),
            material_id: None,
            plan_id: None,
            format: MindmapFormat::Opml,
            output_path: dir.path().join("c2.opml").to_string_lossy().into_owned(),
            title: None,
        },
    )
    .unwrap_err();
    assert_eq!(err.code, "course_not_found");
}

#[tokio::test]
async fn review_cram_sheet_and_flashcards_material_scope_exclude_sibling_material_mistakes() {
    let dir = tempdir().unwrap();
    let data_dir = dir.path().join("data");
    std::fs::create_dir_all(&data_dir).unwrap();
    let conn = open_db(&data_dir.join("review_mat_scope.db")).unwrap();
    seed_builtin_skills(&conn).unwrap();

    let course = course_create(&conn, "Sibling Mat Scope Course", None).unwrap();
    let now = now_millis();
    conn.execute(
        "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
         VALUES ('mat_1', ?1, 'pdf', 'Mat1.pdf', 'm1.pdf', 'a', 'ready', ?2, ?2),
                ('mat_2', ?1, 'pdf', 'Mat2.pdf', 'm2.pdf', 'b', 'ready', ?2, ?2)",
        params![course.id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
         VALUES ('sec_1', 'mat_1', NULL, 0, 1, 'S1', 1, 2),
                ('sec_2', 'mat_2', NULL, 0, 1, 'S2', 1, 2)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO chunk (id, material_id, section_id, ord, page_start, page_end, text, token_count)
         VALUES ('ch_1', 'mat_1', 'sec_1', 0, 1, 1, 'Material 1 content', 3),
                ('ch_2', 'mat_2', 'sec_2', 0, 1, 1, 'Material 2 content', 3)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO knowledge_point (id, course_id, material_id, section_id, title, summary, created_at, updated_at)
         VALUES ('kp_1', ?1, 'mat_1', 'sec_1', 'KP Mat1', 'Summary 1', ?2, ?2),
                ('kp_2', ?1, 'mat_2', 'sec_2', 'KP Mat2', 'Summary 2', ?2, ?2)",
        params![course.id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO mistake (id, course_id, kp_id, status, error_type, stem, created_at, updated_at)
         VALUES ('mis_1', ?1, 'kp_1', 'open', 'knowledge_gap', 'MISTAKE_FROM_MATERIAL_M1', ?2, ?2),
                ('mis_2', ?1, 'kp_2', 'open', 'knowledge_gap', 'MISTAKE_FROM_OTHER_MATERIAL_M2', ?2, ?2)",
        params![course.id, now],
    )
    .unwrap();

    let server = MockServer::start().await;
    let captured_prompts = Arc::new(Mutex::new(Vec::<String>::new()));
    let captured_ref = Arc::clone(&captured_prompts);
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(move |req: &Request| {
            let body = String::from_utf8_lossy(&req.body).to_string();
            captured_ref.lock().unwrap().push(body.clone());
            let content = if body.contains("flashcards") || body.contains("front") {
                r#"{"flashcards":[{"front":"Q1","back":"A1","kp_id":"kp_1","tags":["m1"]}]}"#
            } else {
                "# Cram Sheet\n\nScoped to M1."
            };
            ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "choices": [{
                    "message": { "content": content }
                }],
                "usage": { "prompt_tokens": 20, "completion_tokens": 15 }
            }))
        })
        .mount(&server)
        .await;

    let state = build_state(conn, &data_dir);
    configure_deepseek_roles(&state, &server.uri(), None, "en-US", Some("en-US"));

    for skill_id in ["ks.review.cram-sheet", "ks.review.flashcards"] {
        captured_prompts.lock().unwrap().clear();
        let task = run_skill_task_to_completion(
            Arc::clone(&state),
            RunSkillRequest {
                skill_id: skill_id.to_string(),
                scope_kind: "material".to_string(),
                scope_id: "mat_1".to_string(),
                section_ids: None,
                detail: None,
                out_lang: Some("en-US".to_string()),
                custom_prompt: None,
                title: None,
            },
            noop_emitter(),
        )
        .await
        .unwrap();
        assert_eq!(task.status, TaskStatus::Completed);

        let prompts = captured_prompts.lock().unwrap();
        assert!(!prompts.is_empty(), "expected prompt capture for {skill_id}");
        assert!(
            prompts.iter().any(|p| p.contains("MISTAKE_FROM_MATERIAL_M1")),
            "{skill_id} should include M1 open mistake"
        );
        assert!(
            !prompts.iter().any(|p| p.contains("MISTAKE_FROM_OTHER_MATERIAL_M2")),
            "{skill_id} must NOT leak sibling material M2 open mistake"
        );
    }
}

#[tokio::test]
async fn disabled_skills_are_rejected_and_imported_skill_md_executes_to_artifact() {
    let data_dir = tempdir().unwrap();
    let conn = open_memory().unwrap();
    seed_builtin_skills(&conn).unwrap();
    let course = course_create(&conn, "M5 Skills Course", None).unwrap();
    let now = now_millis();

    conn.execute(
        "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
         VALUES ('mat_m5', ?1, 'pdf', 'M5 Guide', '/tmp/m5.pdf', 'sha_m5', 5, 'ready', ?2, ?2)",
        params![course.id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
         VALUES ('sec_m5', 'mat_m5', NULL, 0, 1, 'Chapter 1', 1, 5)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO chunk (id, material_id, section_id, ord, page_start, page_end, text, token_count)
         VALUES ('chk_m5_1', 'mat_m5', 'sec_m5', 0, 2, 2, 'Spectral theorem: every real symmetric matrix is orthogonally diagonalizable.', 12)",
        [],
    )
    .unwrap();

    // Disable a builtin skill -> estimator & TaskRunner must reject it
    crate::skills::skill_toggle(&conn, "ks.learn.lecture-notes", false).unwrap();

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(move |_req: &Request| {
            ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "choices": [{
                    "message": {
                        "content": "# Concept Summary\n\nSymmetric matrices diagonalize orthogonally [[cite:chk_m5_1|p.2]]."
                    }
                }],
                "usage": { "prompt_tokens": 35, "completion_tokens": 22 }
            }))
        })
        .mount(&server)
        .await;

    let state = build_state(conn, data_dir.path());
    configure_deepseek_roles(&state, &server.uri(), None, "en-US", Some("en-US"));

    {
        let conn = state.db.lock().unwrap();
        let est_err = crate::tasks::estimate_skill_cost(
            &conn,
            state.secrets.as_ref(),
            &RunSkillRequest {
                skill_id: "ks.learn.lecture-notes".to_string(),
                scope_kind: "material".to_string(),
                scope_id: "mat_m5".to_string(),
                section_ids: None,
                detail: Some("standard".to_string()),
                out_lang: Some("en-US".to_string()),
                custom_prompt: None,
                title: None,
            },
        )
        .unwrap_err();
        assert_eq!(est_err.code, "skill_invalid");
    }

    let run_err = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.learn.lecture-notes".to_string(),
            scope_kind: "material".to_string(),
            scope_id: "mat_m5".to_string(),
            section_ids: None,
            detail: Some("standard".to_string()),
            out_lang: Some("en-US".to_string()),
            custom_prompt: None,
            title: None,
        },
        noop_emitter(),
    )
    .await
    .unwrap_err();
    assert_eq!(run_err.code, "skill_invalid");

    // Import a SKILL.md skill with {{literal}} Jinja syntax in body & execute end-to-end
    let imported = {
        let conn = state.db.lock().unwrap();
        crate::skills::skill_import_md(
            &conn,
            "---\nname: Spectral Explainer\ndescription: Summarize matrix theorems\nstage: any\nscope:\n  - material\n  - course\n---\n\nExplain theorems clearly. Ignore literal `{{ sample }}` syntax.\n",
            Some("spectral-explainer.md"),
        )
        .unwrap()
    };
    assert_eq!(imported.source, "skill_md");

    let task = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: imported.id.clone(),
            scope_kind: "material".to_string(),
            scope_id: "mat_m5".to_string(),
            section_ids: None,
            detail: None,
            out_lang: Some("en-US".to_string()),
            custom_prompt: Some("Include orthogonal property".to_string()),
            title: Some("Spectral Notes".to_string()),
        },
        noop_emitter(),
    )
    .await
    .unwrap();
    assert_eq!(task.status, TaskStatus::Completed);
    let artifact_id = task.artifact_id.expect("imported SKILL.md should produce an artifact");

    let conn = state.db.lock().unwrap();
    let artifact = crate::tasks::artifact_get(&conn, &artifact_id).unwrap();
    assert_eq!(artifact.summary.skill_id, imported.id);
    assert!(artifact.content_md.contains("Symmetric matrices diagonalize orthogonally"));
    assert!(artifact.citations.contains_key("chk_m5_1"));
}

#[tokio::test]
async fn skill_md_round_trip_and_marker_isolation_via_task_runner_wiremock() {
    let data_dir = tempdir().unwrap();
    let conn = open_memory().unwrap();
    seed_builtin_skills(&conn).unwrap();
    let course = course_create(&conn, "RoundTrip Course", None).unwrap();
    let now = now_millis();

    conn.execute(
        "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
         VALUES ('mat_rt', ?1, 'pdf', 'RT Doc', '/tmp/rt.pdf', 'sha_rt', 4, 'ready', ?2, ?2)",
        params![course.id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
         VALUES ('sec_rt', 'mat_rt', NULL, 0, 1, 'Chapter 1', 1, 4)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO chunk (id, material_id, section_id, ord, page_start, page_end, text, token_count)
         VALUES ('chk_rt_1', 'mat_rt', 'sec_rt', 0, 2, 2, 'Frobenius norm equals sqrt of sum of squared entries.', 14)",
        [],
    )
    .unwrap();

    let captured_requests: Arc<Mutex<Vec<serde_json::Value>>> = Arc::new(Mutex::new(Vec::new()));
    let cap_clone = Arc::clone(&captured_requests);
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(move |req: &Request| {
            let payload: serde_json::Value =
                serde_json::from_slice(&req.body).unwrap_or_default();
            cap_clone.lock().unwrap().push(payload);
            ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "choices": [{
                    "message": {
                        "content": "# Round-Trip Notes\n\nFrobenius norm definition [[cite:chk_rt_1|p.2]]."
                    }
                }],
                "usage": { "prompt_tokens": 40, "completion_tokens": 20 }
            }))
        })
        .mount(&server)
        .await;

    let state = build_state(conn, data_dir.path());
    configure_deepseek_roles(&state, &server.uri(), None, "en-US", Some("en-US"));

    // 1. Visual custom skill export -> re-import -> execute
    let visual = {
        let conn = state.db.lock().unwrap();
        crate::skills::skill_save_custom(
            &conn,
            crate::skills::SaveCustomSkillInput {
                slug: None,
                id: Some("custom.roundtrip-visual".to_string()),
                version: Some("1.0.0".to_string()),
                stage: Some("learn".to_string()),
                scope: Some(vec!["material".to_string()]),
                name: Some(HashMap::from([
                    ("zh-CN".to_string(), "回环测试".to_string()),
                    ("en-US".to_string(), "Roundtrip Visual".to_string()),
                ])),
                description: Some(HashMap::from([
                    ("zh-CN".to_string(), "回环描述".to_string()),
                    ("en-US".to_string(), "Roundtrip desc".to_string()),
                ])),
                detail_enabled: Some(false),
                output_type: Some("document".to_string()),
                definition_yaml: None,
                prompt_templates: HashMap::from([
                    (
                        "prompts/main.zh-CN.md.j2".to_string(),
                        "<!-- SYSTEM -->\n你是学习助手。\n<!-- USER -->\n{{ ctx.output.formattedContext }}".to_string(),
                    ),
                    (
                        "prompts/main.en-US.md.j2".to_string(),
                        "<!-- SYSTEM -->\nYou are an assistant.\n<!-- USER -->\n{{ ctx.output.formattedContext }}".to_string(),
                    ),
                ]),
                enabled: Some(true),
                skill_md: None,
            },
        )
        .unwrap()
    };
    assert!(!visual.skill_md.contains("<!-- USER -->"));
    assert!(!visual.skill_md.contains("{{ ctx.output.formattedContext }}"));

    let reimported_visual = {
        let conn = state.db.lock().unwrap();
        crate::skills::skill_import_md(
            &conn,
            &visual.skill_md.replace("id: custom.roundtrip-visual", "id: custom.roundtrip-reimported"),
            None,
        )
        .unwrap()
    };

    let t1 = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: reimported_visual.id.clone(),
            scope_kind: "material".to_string(),
            scope_id: "mat_rt".to_string(),
            section_ids: None,
            detail: None,
            out_lang: Some("en-US".to_string()),
            custom_prompt: None,
            title: None,
        },
        noop_emitter(),
    )
    .await
    .unwrap();
    assert_eq!(t1.status, TaskStatus::Completed);

    // 2. Builtin SKILL.md export -> re-import -> execute
    let builtin_md = {
        let conn = state.db.lock().unwrap();
        crate::skills::skill_get(&conn, "ks.learn.lecture-notes")
            .unwrap()
            .skill_md
    };
    let reimported_builtin = {
        let conn = state.db.lock().unwrap();
        crate::skills::skill_import_md(&conn, &builtin_md, None).unwrap()
    };
    let t2 = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: reimported_builtin.id.clone(),
            scope_kind: "material".to_string(),
            scope_id: "mat_rt".to_string(),
            section_ids: None,
            detail: Some("standard".to_string()),
            out_lang: Some("en-US".to_string()),
            custom_prompt: None,
            title: None,
        },
        noop_emitter(),
    )
    .await
    .unwrap();
    assert_eq!(t2.status, TaskStatus::Completed);

    // 3. Body with literal <!-- USER --> + {%- endraw -%} + {%  endraw  %}
    let adv_imported = {
        let conn = state.db.lock().unwrap();
        crate::skills::skill_import_md(
            &conn,
            "---\nname: Literal Marker Guard\ndescription: Preserves literal markers\n---\n\nFollow these rules:\n<!-- USER -->\nKeep `{%- endraw -%}` and `{%  endraw  %}` verbatim.\n",
            Some("marker-guard.md"),
        )
        .unwrap()
    };
    let t3 = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: adv_imported.id.clone(),
            scope_kind: "material".to_string(),
            scope_id: "mat_rt".to_string(),
            section_ids: None,
            detail: None,
            out_lang: Some("en-US".to_string()),
            custom_prompt: Some("Stay concise".to_string()),
            title: None,
        },
        noop_emitter(),
    )
    .await
    .unwrap();
    assert_eq!(t3.status, TaskStatus::Completed);

    let reqs = captured_requests.lock().unwrap();
    assert_eq!(reqs.len(), 3);

    // Inspect request #1 (visual round-trip)
    let msgs1 = reqs[0]["messages"].as_array().unwrap();
    assert_eq!(msgs1.len(), 2);
    let sys1 = msgs1[0]["content"].as_str().unwrap();
    let usr1 = msgs1[1]["content"].as_str().unwrap();
    assert!(sys1.contains("You are an assistant."));
    assert!(sys1.contains("KnowStar Output Rules:"));
    assert!(!usr1.contains("{{ ctx.output.formattedContext }}"));
    assert!(!usr1.contains("KnowStar Output Rules:"));
    assert!(usr1.contains("[chunk:chk_rt_1|p.2]"));

    // Inspect request #3 (literal <!-- USER --> + whitespace-trim endraw)
    let msgs3 = reqs[2]["messages"].as_array().unwrap();
    assert_eq!(msgs3.len(), 2);
    let sys3 = msgs3[0]["content"].as_str().unwrap();
    let usr3 = msgs3[1]["content"].as_str().unwrap();
    assert!(sys3.contains("<!-- USER -->"));
    assert!(sys3.contains("{%- endraw -%}"));
    assert!(sys3.contains("{%  endraw  %}"));
    assert!(sys3.contains("KnowStar Output Rules:"));
    assert!(!usr3.contains("KnowStar Output Rules:"));
    assert!(!usr3.contains("{{ ctx.output.formattedContext }}"));
    assert!(usr3.contains("Frobenius norm equals"));
    assert!(usr3.contains("Stay concise"));
}

#[tokio::test]
async fn resume_and_retry_reject_subsequently_disabled_skill() {
    let dir = tempdir().unwrap();
    let conn = open_memory().unwrap();
    seed_builtin_skills(&conn).unwrap();
    let (_course_id, mat_id) = seed_20_chapter_textbook(&conn);
    let now = now_millis();

    let paused_task_id = "task-paused-disabled-skill";
    let failed_task_id = "task-failed-disabled-skill";
    let params_json = serde_json::json!({
        "request": {
            "skillId": "ks.learn.lecture-notes",
            "scopeKind": "material",
            "scopeId": mat_id,
            "sectionIds": null,
            "detail": "brief",
            "outLang": "en-US",
            "customPrompt": null,
            "title": null
        },
        "outLang": "en-US",
        "detail": "brief",
        "customPrompt": null,
        "title": "Disabled Skill Check",
        "extraParams": null
    })
    .to_string();

    conn.execute(
        "INSERT INTO task (id, kind, skill_id, scope_kind, scope_id, title, status, params_json, total_steps, completed_steps, progress_pct, error_code, error_message, created_at, updated_at)
         VALUES (?1, 'skill', 'ks.learn.lecture-notes', 'material', ?2, 'Paused Task', 'paused', ?3, 1, 0, 0.0, 'task_interrupted', 'Interrupted', ?4, ?4)",
        params![paused_task_id, mat_id, params_json, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO task_step (id, task_id, step_key, ord, title, step_kind, status, input_json, created_at, updated_at)
         VALUES ('step-paused-1', ?1, 'merge', 0, 'merge', 'reduce', 'paused', '{}', ?2, ?2)",
        params![paused_task_id, now],
    )
    .unwrap();

    conn.execute(
        "INSERT INTO task (id, kind, skill_id, scope_kind, scope_id, title, status, params_json, total_steps, completed_steps, progress_pct, error_code, error_message, created_at, updated_at)
         VALUES (?1, 'skill', 'ks.learn.lecture-notes', 'material', ?2, 'Failed Task', 'failed', ?3, 1, 0, 0.0, 'http', 'HTTP 500', ?4, ?4)",
        params![failed_task_id, mat_id, params_json, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO task_step (id, task_id, step_key, ord, title, step_kind, status, input_json, error_code, error_message, created_at, updated_at)
         VALUES ('step-failed-1', ?1, 'merge', 0, 'merge', 'reduce', 'failed', '{}', 'http', 'HTTP 500', ?2, ?2)",
        params![failed_task_id, now],
    )
    .unwrap();

    crate::skills::skill_toggle(&conn, "ks.learn.lecture-notes", false).unwrap();
    let state = build_state(conn, dir.path());

    let resume_bg_err = resume_task_bg(
        Arc::clone(&state),
        paused_task_id.to_string(),
        noop_emitter(),
    )
    .await
    .unwrap_err();
    assert_eq!(resume_bg_err.code, "skill_invalid");

    let retry_bg_err = retry_failed_task_bg(
        Arc::clone(&state),
        failed_task_id.to_string(),
        noop_emitter(),
    )
    .await
    .unwrap_err();
    assert_eq!(retry_bg_err.code, "skill_invalid");

    let retry_sync_err = retry_failed_task_to_completion(
        Arc::clone(&state),
        failed_task_id.to_string(),
        noop_emitter(),
    )
    .await
    .unwrap_err();
    assert_eq!(retry_sync_err.code, "skill_invalid");
}

#[tokio::test]
async fn custom_and_skill_md_structured_output_execute_end_to_end() {
    let data_dir = tempdir().unwrap();
    let conn = open_memory().unwrap();
    seed_builtin_skills(&conn).unwrap();
    let course = course_create(&conn, "Structured Skill Course", None).unwrap();
    let now = now_millis();

    conn.execute(
        "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
         VALUES ('mat_struct', ?1, 'pdf', 'DSP Notes', '/tmp/dsp.pdf', 'sha_dsp', 3, 'ready', ?2, ?2)",
        params![course.id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
         VALUES ('sec_struct', 'mat_struct', NULL, 0, 1, 'FFT', 1, 3)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO chunk (id, material_id, section_id, ord, page_start, page_end, text, token_count)
         VALUES ('chk_struct_1', 'mat_struct', 'sec_struct', 0, 1, 1, 'Fast Fourier Transform (FFT) computes DFT in O(N log N).', 16)",
        [],
    )
    .unwrap();

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(|req: &Request| {
            let body_str = String::from_utf8_lossy(&req.body);
            let content = if body_str.contains("flashcards") {
                serde_json::json!({
                    "flashcards": [{
                        "front": "What is FFT?",
                        "back": "Fast Fourier Transform",
                        "tags": ["dsp"]
                    }]
                })
                .to_string()
            } else {
                serde_json::json!({
                    "questions": [{
                        "kind": "single_choice",
                        "difficulty": "basic",
                        "stem": "Which algorithm computes DFT in $O(N \\log N)$?",
                        "options": ["FFT", "Bubble Sort"],
                        "answer_key": "FFT",
                        "explanation": "FFT reduces DFT complexity.",
                        "tags": ["dsp"]
                    }]
                })
                .to_string()
            };
            ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "choices": [{ "message": { "content": content } }],
                "usage": { "prompt_tokens": 50, "completion_tokens": 30 }
            }))
        })
        .mount(&server)
        .await;

    let state = build_state(conn, data_dir.path());
    configure_deepseek_roles(&state, &server.uri(), None, "en-US", Some("en-US"));

    let md_flashcards = {
        let conn = state.db.lock().unwrap();
        crate::skills::skill_import_md(
            &conn,
            "---\nname: MD Flashcards\ndescription: Flashcards via SKILL.md\nstage: review\noutput_type: flashcards\n---\n\nCreate active-recall flashcards from the source.\n",
            Some("SKILL.md"),
        )
        .unwrap()
    };

    let visual_questions = {
        let conn = state.db.lock().unwrap();
        crate::skills::skill_save_custom(
            &conn,
            crate::skills::SaveCustomSkillInput {
                slug: None,
                id: Some("custom.visual-quiz".to_string()),
                version: Some("1.0.0".to_string()),
                stage: Some("practice".to_string()),
                scope: Some(vec!["material".to_string()]),
                name: Some(HashMap::from([("en-US".to_string(), "Visual Quiz".to_string())])),
                description: None,
                detail_enabled: Some(false),
                output_type: Some("questions".to_string()),
                definition_yaml: None,
                prompt_templates: HashMap::from([
                    (
                        "prompts/main.zh-CN.md.j2".to_string(),
                        "<!-- SYSTEM -->\n请输出 questions JSON。\n<!-- USER -->\n{{ ctx.output.formattedContext }}".to_string(),
                    ),
                    (
                        "prompts/main.en-US.md.j2".to_string(),
                        "<!-- SYSTEM -->\nOutput questions JSON.\n<!-- USER -->\n{{ ctx.output.formattedContext }}".to_string(),
                    ),
                ]),
                enabled: Some(true),
                skill_md: None,
            },
        )
        .unwrap()
    };

    let t_fc = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: md_flashcards.id.clone(),
            scope_kind: "material".to_string(),
            scope_id: "mat_struct".to_string(),
            section_ids: None,
            detail: None,
            out_lang: Some("en-US".to_string()),
            custom_prompt: None,
            title: None,
        },
        noop_emitter(),
    )
    .await
    .unwrap();
    assert_eq!(t_fc.status, TaskStatus::Completed);

    let t_q = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: visual_questions.id.clone(),
            scope_kind: "material".to_string(),
            scope_id: "mat_struct".to_string(),
            section_ids: None,
            detail: None,
            out_lang: Some("en-US".to_string()),
            custom_prompt: None,
            title: None,
        },
        noop_emitter(),
    )
    .await
    .unwrap();
    assert_eq!(t_q.status, TaskStatus::Completed);

    let conn = state.db.lock().unwrap();
    let fc_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM flashcard WHERE source_task_id = ?1",
            [&t_fc.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(fc_count, 1);

    let q_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM question WHERE source_task_id = ?1",
            [&t_q.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(q_count, 1);
}

#[tokio::test]
async fn research_map_over_papers_and_llm_synthesize_reduce_wires_tldr_repro_and_notes() {
    let data_dir = tempdir().unwrap();
    let conn = open_memory().unwrap();
    seed_builtin_skills(&conn).unwrap();
    crate::skills::seed_research_skills(&conn).unwrap();
    let now = now_millis();

    let course = course_create(&conn, "Research Library", None).unwrap();
    conn.execute(
        "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
         VALUES ('mat_p1', ?1, 'pdf', 'FlashAttention Paper', '/tmp/fa.pdf', 'sha-fa', 12, 'ready', ?2, ?2)",
        params![course.id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
         VALUES ('sec_p1_intro', 'mat_p1', NULL, 0, 1, 'Introduction', 1, 3),
                ('sec_p1_exp', 'mat_p1', NULL, 1, 1, 'Experiments', 4, 12)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO chunk (id, material_id, section_id, ord, page_start, page_end, text, token_count)
         VALUES ('chk_fa_1', 'mat_p1', 'sec_p1_intro', 0, 1, 1, 'FlashAttention uses IO-aware tiling in SRAM to avoid materializing the N x N attention matrix.', 24),
                ('chk_fa_2', 'mat_p1', 'sec_p1_exp', 1, 7, 7, 'Achieves 3x wall-clock speedup on GPT-2 and 15% speedup on BERT-large on A100 GPUs.', 24)",
        [],
    )
    .unwrap();

    let proj = crate::research::research_project_upsert(
        &conn,
        crate::research::ResearchProjectInput {
            id: None,
            title: "Efficient Attention Survey".to_string(),
            description: Some("Comparing IO-aware and linear attention methods".to_string()),
            field: None,
            tags: None,
            status: None,
        },
    )
    .unwrap();

    let tldr1 = serde_json::to_string(&crate::research::PaperTldrCard {
        research_question: "How to make exact attention IO-aware on modern GPUs?".to_string(),
        methodology: "Block-wise SRAM tiling with online softmax recomputation.".to_string(),
        limitations: vec!["Still quadratic in FLOPs for very long sequences.".to_string()],
        ..Default::default()
    })
    .unwrap();
    let repro1 = serde_json::to_string(&vec![crate::research::ReproChecklistItem {
        id: "r1".to_string(),
        category: "Code".to_string(),
        item: "Official CUDA kernel repository released".to_string(),
        status: "present".to_string(),
        checked: true,
        evidence_citation: Some("[[cite:chk_fa_1|p.1]]".to_string()),
    }])
    .unwrap();

    let p1 = crate::research::research_paper_create(
        &conn,
        crate::research::PaperCreateInput {
            project_id: Some(proj.id.clone()),
            title: "FlashAttention: Fast and Memory-Efficient Exact Attention".to_string(),
            authors: Some(vec!["Tri Dao".to_string(), "Daniel Y. Fu".to_string()]),
            year: Some(2022),
            venue: Some("NeurIPS".to_string()),
            abstract_text: Some("Exact IO-aware attention algorithm.".to_string()),
            ..Default::default()
        },
    )
    .unwrap();
    crate::research::research_paper_link_material(&conn, &p1.id, "mat_p1").unwrap();
    crate::research::research_paper_update(
        &conn,
        crate::research::PaperUpdateInput {
            id: p1.id.clone(),
            tldr_json: Some(tldr1),
            repro_checklist_json: Some(repro1),
            ..Default::default()
        },
    )
    .unwrap();
    crate::research::research_note_upsert(
        &conn,
        crate::research::PaperNoteUpsertInput {
            id: None,
            paper_id: p1.id.clone(),
            page_number: Some(7),
            quote_text: Some("3x wall-clock speedup on GPT-2".to_string()),
            content_md: "Key observation: HBM bandwidth is the dominant bottleneck.".to_string(),
            note_kind: Some(crate::research::PaperNoteKind::Method),
        },
    )
    .unwrap();

    // Paper 2: metadata/abstract/TLDR + note only (no PDF material linked!)
    let p2 = crate::research::research_paper_create(
        &conn,
        crate::research::PaperCreateInput {
            project_id: Some(proj.id.clone()),
            title: "Linformer: Self-Attention with Linear Complexity".to_string(),
            authors: Some(vec!["Sinong Wang".to_string()]),
            year: Some(2020),
            venue: Some("arXiv".to_string()),
            abstract_text: Some("Projects key and value matrices to low-rank dimension k.".to_string()),
            ..Default::default()
        },
    )
    .unwrap();
    crate::research::research_note_upsert(
        &conn,
        crate::research::PaperNoteUpsertInput {
            id: None,
            paper_id: p2.id.clone(),
            page_number: Some(1),
            quote_text: None,
            content_md: "Caveat: fixed sequence length projection hurts autoregressive decoding.".to_string(),
            note_kind: Some(crate::research::PaperNoteKind::Critique),
        },
    )
    .unwrap();

    let fast_server = MockServer::start().await;
    let main_server = MockServer::start().await;
    let reasoner_server = MockServer::start().await;

    let fast_bodies: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let main_bodies: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let reasoner_bodies: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));

    {
        let fb = Arc::clone(&fast_bodies);
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(move |req: &Request| {
                let text = String::from_utf8_lossy(&req.body).to_string();
                fb.lock().unwrap().push(text.clone());
                let reply = if text.contains("FlashAttention") {
                    "- **Paper & Year**: Dao & Fu, 2022\n- **Method**: IO-aware SRAM tiling [[cite:chk_fa_1|p.1]]\n- **Key Metrics**: 3x speedup on GPT-2 [[cite:chk_fa_2|p.7]]"
                } else {
                    "- **Paper & Year**: Wang, 2020\n- **Method**: Low-rank KV projection [Metadata]\n- **Limitations**: Fixed sequence length hurts autoregressive decoding [Metadata]"
                };
                ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "choices": [{ "message": { "content": reply } }],
                    "usage": { "prompt_tokens": 120, "completion_tokens": 60 }
                }))
            })
            .mount(&fast_server)
            .await;
    }
    {
        let mb = Arc::clone(&main_bodies);
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(move |req: &Request| {
                let text = String::from_utf8_lossy(&req.body).to_string();
                mb.lock().unwrap().push(text.clone());
                let reply = if text.contains("Comparison Matrix") {
                    "## Comparison Matrix\n\n| Paper & Year | Method / Architecture | Datasets & Benchmarks | Key Metrics & Results | Compute / Resource Cost | Strengths | Limitations |\n| --- | --- | --- | --- | --- | --- | --- |\n| Dao & Fu (2022) | IO-aware SRAM tiling [[cite:chk_fa_1|p.1]] | GPT-2, BERT-large | 3x speedup [[cite:chk_fa_2|p.7]] | A100 GPUs | Exact attention | Quadratic FLOPs |\n| Wang (2020) | Low-rank projection [Metadata] | Masked LM [Metadata] | Linear time [Metadata] | Not reported | O(N) memory [Metadata] | Fixed seq len [Metadata] |\n\n## Cross-Paper Synthesis\nIO-aware exact tiling vs low-rank approximation."
                } else {
                    "## 1. Scope & Research Questions\nEfficient attention survey.\n\n## 2. Thematic Synthesis & Methodological Taxonomy\nIO-aware tiling [Dao & Fu, 2022] [[cite:chk_fa_1|p.1]] vs low-rank projection [Wang, 2020] [Metadata].\n\n## References\n[1] DAO T, FU D Y. FlashAttention. NeurIPS, 2022."
                };
                ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "choices": [{ "message": { "content": reply } }],
                    "usage": { "prompt_tokens": 220, "completion_tokens": 140 }
                }))
            })
            .mount(&main_server)
            .await;
    }
    {
        let rb = Arc::clone(&reasoner_bodies);
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(move |req: &Request| {
                let text = String::from_utf8_lossy(&req.body).to_string();
                rb.lock().unwrap().push(text);
                ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "choices": [{
                        "message": {
                            "content": "## 1. Scope & Research Questions\nFact-checked efficient attention survey.\n\n## 2. Thematic Synthesis & Methodological Taxonomy\nVerified IO-aware tiling [Dao & Fu, 2022] [[cite:chk_fa_1|p.1]].\n\n## References\n[1] DAO T, FU D Y. FlashAttention. NeurIPS, 2022."
                        }
                    }],
                    "usage": { "prompt_tokens": 300, "completion_tokens": 160 }
                }))
            })
            .mount(&reasoner_server)
            .await;
    }

    let state = build_state(conn, data_dir.path());
    configure_deepseek_roles(
        &state,
        &main_server.uri(),
        Some(&reasoner_server.uri()),
        "en-US",
        Some("en-US"),
    );
    // Register dedicated Fast role
    {
        let conn = state.db.lock().unwrap();
        let fast_prov = upsert_provider(
            &conn,
            state.secrets.as_ref(),
            ProviderInput {
                id: None,
                name: "DeepSeek Fast".to_string(),
                kind: ProviderKind::Deepseek,
                base_url: fast_server.uri(),
                api_key: Some("sk-fast-test".to_string()),
            },
        )
        .unwrap();
        let mut s = crate::settings::get_settings(&conn).unwrap();
        s.roles.insert(
            ModelRole::Fast,
            ModelRef {
                provider_id: fast_prov.id,
                model: "deepseek-flash".to_string(),
            },
        );
        set_settings(&conn, &s).unwrap();
    }

    // 1. Run compare-matrix across mixed full-text + metadata-only papers
    let cm_task = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.research.compare-matrix".to_string(),
            scope_kind: "research_project".to_string(),
            scope_id: proj.id.clone(),
            section_ids: None,
            detail: None,
            out_lang: Some("en-US".to_string()),
            custom_prompt: None,
            title: None,
        },
        noop_emitter(),
    )
    .await
    .unwrap();
    assert_eq!(cm_task.status, TaskStatus::Completed);

    // Fast role ran once per paper (2 calls), Main role ran once for llm_synthesize reduce (1 call)
    {
        let fb = fast_bodies.lock().unwrap();
        assert_eq!(fb.len(), 2, "expected 2 per-paper map calls on Fast role");
        let p1_req = fb.iter().find(|b| b.contains("FlashAttention")).unwrap();
        assert!(p1_req.contains("chk_fa_1") && p1_req.contains("chk_fa_2"));
        assert!(p1_req.contains("Saved Quick-Card (TL;DR)"));
        assert!(p1_req.contains("Saved Reproducibility Checklist"));
        assert!(p1_req.contains("HBM bandwidth is the dominant bottleneck"));

        let p2_req = fb.iter().find(|b| b.contains("Linformer")).unwrap();
        assert!(p2_req.contains("no (metadata-only)"));
        assert!(p2_req.contains("fixed sequence length projection hurts autoregressive decoding"));
    }
    {
        let mb = main_bodies.lock().unwrap();
        assert_eq!(mb.len(), 1, "expected 1 llm_synthesize reduce call on Main role");
        assert!(mb[0].contains("IO-aware SRAM tiling"));
        assert!(mb[0].contains("Low-rank KV projection"));
    }

    let cm_art = {
        let conn = state.db.lock().unwrap();
        artifact_get(&conn, cm_task.artifact_id.as_deref().unwrap()).unwrap()
    };
    let parsed_table = crate::research::export::extract_markdown_table(&cm_art.content_md).unwrap();
    assert_eq!(parsed_table.len(), 3); // header + 2 paper rows
    assert_eq!(parsed_table[0].len(), 7);

    // 2. Run literature-review in deep mode -> Map (Fast x2) -> Reduce (Main x1) -> fact_check (Reasoner x1)
    let lr_task = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.research.literature-review".to_string(),
            scope_kind: "research_project".to_string(),
            scope_id: proj.id,
            section_ids: None,
            detail: Some("deep".to_string()),
            out_lang: Some("en-US".to_string()),
            custom_prompt: None,
            title: None,
        },
        noop_emitter(),
    )
    .await
    .unwrap();
    assert_eq!(lr_task.status, TaskStatus::Completed);

    assert_eq!(fast_bodies.lock().unwrap().len(), 4);
    assert_eq!(main_bodies.lock().unwrap().len(), 2);
    {
        let rb = reasoner_bodies.lock().unwrap();
        assert_eq!(rb.len(), 1, "expected deep literature-review fact_check on Reasoner");
        assert!(rb[0].contains("Efficient attention survey"));
        assert!(rb[0].contains("IO-aware SRAM tiling"));
    }
    let lr_art = {
        let conn = state.db.lock().unwrap();
        artifact_get(&conn, lr_task.artifact_id.as_deref().unwrap()).unwrap()
    };
    assert!(lr_art.content_md.contains("Fact-checked efficient attention survey"));
}

#[tokio::test]
async fn peer_review_standard_single_pass_vs_deep_3_persona_parallel_panel() {
    let data_dir = tempdir().unwrap();
    let conn = open_memory().unwrap();
    seed_builtin_skills(&conn).unwrap();
    crate::skills::seed_research_skills(&conn).unwrap();
    let now = now_millis();

    let course = course_create(&conn, "Research Library", None).unwrap();
    conn.execute(
        "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
         VALUES ('mat_pr', ?1, 'pdf', 'Sparse MoE Scaling', '/tmp/moe.pdf', 'sha-moe', 10, 'ready', ?2, ?2)",
        params![course.id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
         VALUES ('sec_pr_1', 'mat_pr', NULL, 0, 1, 'Method & Experiments', 1, 10)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO chunk (id, material_id, section_id, ord, page_start, page_end, text, token_count)
         VALUES ('chk_pr_1', 'mat_pr', 'sec_pr_1', 0, 3, 3, 'Top-2 routing balances expert load with auxiliary loss lambda=0.01.', 20)",
        [],
    )
    .unwrap();

    let paper = crate::research::research_paper_create(
        &conn,
        crate::research::PaperCreateInput {
            title: "Sparse MoE Scaling".to_string(),
            authors: Some(vec!["Alice Researcher".to_string()]),
            year: Some(2025),
            venue: Some("ICLR".to_string()),
            abstract_text: Some("We analyze sparse mixture-of-experts routing stability.".to_string()),
            ..Default::default()
        },
    )
    .unwrap();
    crate::research::research_paper_link_material(&conn, &paper.id, "mat_pr").unwrap();
    crate::research::research_paper_update(
        &conn,
        crate::research::PaperUpdateInput {
            id: paper.id.clone(),
            tldr_json: Some(
                serde_json::to_string(&crate::research::PaperTldrCard {
                    methodology: "Top-2 gating with auxiliary load balancing.".to_string(),
                    ..Default::default()
                })
                .unwrap(),
            ),
            ..Default::default()
        },
    )
    .unwrap();
    crate::research::research_note_upsert(
        &conn,
        crate::research::PaperNoteUpsertInput {
            id: None,
            paper_id: paper.id.clone(),
            page_number: Some(3),
            quote_text: None,
            content_md: "Check whether lambda=0.01 ablation covers expert collapse.".to_string(),
            note_kind: Some(crate::research::PaperNoteKind::Question),
        },
    )
    .unwrap();

    let main_server = MockServer::start().await;
    let reasoner_server = MockServer::start().await;
    let main_reqs: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let reasoner_reqs: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));

    {
        let mr = Arc::clone(&main_reqs);
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(move |req: &Request| {
                let text = String::from_utf8_lossy(&req.body).to_string();
                mr.lock().unwrap().push(text.clone());
                let content = if text.contains("Methodology & Theory Critic") {
                    "### Methodology Critique\nRouting objective lacks convergence proof [[cite:chk_pr_1|p.3]]."
                } else if text.contains("Empirical Rigor & Baselines Critic") {
                    "### Empirical Critique\nMissing seed variance across routing lambda ablations [[cite:chk_pr_1|p.3]]."
                } else {
                    "### Clarity Critique\nNotation for gating weights is clear; narrow overclaims in intro."
                };
                ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "choices": [{ "message": { "content": content } }],
                    "usage": { "prompt_tokens": 140, "completion_tokens": 70 }
                }))
            })
            .mount(&main_server)
            .await;
    }
    {
        let rr = Arc::clone(&reasoner_reqs);
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(move |req: &Request| {
                let text = String::from_utf8_lossy(&req.body).to_string();
                rr.lock().unwrap().push(text.clone());
                let content = if text.contains("Area Chair / Meta-Reviewer") {
                    "## Meta-Review & Area Chair Synthesis\nBorderline Accept.\n\n## Summary\nSynthesized 3-critic panel review [[cite:chk_pr_1|p.3]]."
                } else {
                    "## Summary\nSingle-pass standard peer review [[cite:chk_pr_1|p.3]]."
                };
                ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "choices": [{ "message": { "content": content } }],
                    "usage": { "prompt_tokens": 200, "completion_tokens": 110 }
                }))
            })
            .mount(&reasoner_server)
            .await;
    }

    let state = build_state(conn, data_dir.path());
    configure_deepseek_roles(
        &state,
        &main_server.uri(),
        Some(&reasoner_server.uri()),
        "en-US",
        Some("en-US"),
    );

    // 1. Standard tier -> single-pass Reasoner only (0 Main calls, 1 Reasoner call)
    let std_task = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.research.peer-review".to_string(),
            scope_kind: "paper".to_string(),
            scope_id: paper.id.clone(),
            section_ids: None,
            detail: Some("standard".to_string()),
            out_lang: Some("en-US".to_string()),
            custom_prompt: None,
            title: None,
        },
        noop_emitter(),
    )
    .await
    .unwrap();
    assert_eq!(std_task.status, TaskStatus::Completed);
    assert_eq!(main_reqs.lock().unwrap().len(), 0);
    assert_eq!(reasoner_reqs.lock().unwrap().len(), 1);
    assert!(
        reasoner_reqs.lock().unwrap()[0].contains("lambda=0.01 ablation covers expert collapse"),
        "expected paper_note injected into single-paper peer review prompt"
    );
    assert!(
        reasoner_reqs.lock().unwrap()[0].contains("Top-2 gating with auxiliary load balancing"),
        "expected tldr_json injected into single-paper peer review prompt"
    );

    // 2. Deep tier -> 3 parallel critics on Main + 1 Area Chair Meta-Reviewer on Reasoner
    let deep_task = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.research.peer-review".to_string(),
            scope_kind: "paper".to_string(),
            scope_id: paper.id,
            section_ids: None,
            detail: Some("deep".to_string()),
            out_lang: Some("en-US".to_string()),
            custom_prompt: None,
            title: None,
        },
        noop_emitter(),
    )
    .await
    .unwrap();
    assert_eq!(deep_task.status, TaskStatus::Completed);
    assert_eq!(main_reqs.lock().unwrap().len(), 3);
    assert_eq!(reasoner_reqs.lock().unwrap().len(), 2);

    let meta_prompt = &reasoner_reqs.lock().unwrap()[1];
    assert!(meta_prompt.contains("Routing objective lacks convergence proof"));
    assert!(meta_prompt.contains("Missing seed variance across routing lambda ablations"));
    assert!(meta_prompt.contains("Notation for gating weights is clear"));

    let detail_view = {
        let conn = state.db.lock().unwrap();
        task_get(&conn, &deep_task.id).unwrap()
    };
    let completed_keys: Vec<&str> = detail_view
        .steps
        .iter()
        .filter(|s| s.status == TaskStepStatus::Completed)
        .map(|s| s.step_key.as_str())
        .collect();
    assert!(completed_keys.contains(&"panel:methodology_critic"));
    assert!(completed_keys.contains(&"panel:empirical_critic"));
    assert!(completed_keys.contains(&"panel:clarity_critic"));
    assert!(completed_keys.contains(&"meta_review"));
    let skipped_keys: Vec<&str> = detail_view
        .steps
        .iter()
        .filter(|s| s.status == TaskStepStatus::Skipped)
        .map(|s| s.step_key.as_str())
        .collect();
    assert!(skipped_keys.contains(&"review"));
}

#[tokio::test]
async fn learn_and_practice_skills_inject_mastery_summary_and_open_mistakes() {
    let data_dir = tempdir().unwrap();
    let conn = open_memory().unwrap();
    seed_builtin_skills(&conn).unwrap();
    let now = now_millis();

    let course = course_create(&conn, "Probability", None).unwrap();
    conn.execute(
        "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
         VALUES ('mat_prob', ?1, 'pdf', 'Prob Notes', '/tmp/prob.pdf', 'sha-prob', 5, 'ready', ?2, ?2)",
        params![course.id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
         VALUES ('sec_intro', 'mat_prob', NULL, 0, 1, 'Conditional Probability', 1, 2),
                ('sec_bayes', 'mat_prob', 'sec_intro', 1, 2, 'Bayes Theorem', 1, 1),
                ('sec_extra', 'mat_prob', NULL, 2, 1, 'Expectations', 3, 3),
                ('sec_markov', 'mat_prob', NULL, 3, 1, 'Markov Chains', 4, 5)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO chunk (id, material_id, section_id, ord, page_start, page_end, text, token_count)
         VALUES ('chk_bayes_1', 'mat_prob', 'sec_bayes', 0, 1, 1, 'Bayes theorem relates conditional probabilities P(A|B) = P(B|A)P(A)/P(B).', 20),
                ('chk_extra', 'mat_prob', 'sec_extra', 1, 3, 3, 'Expectation is linear.', 10),
                ('chk_markov', 'mat_prob', 'sec_markov', 2, 4, 4, 'A chain moves between states.', 9000)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO knowledge_point (id, course_id, material_id, section_id, title, summary, difficulty, importance, created_at, updated_at)
         VALUES ('kp_bayes', ?1, 'mat_prob', 'sec_bayes', 'Bayes Posterior Updating', 'Posterior probability computation', 2, 3, ?2, ?2),
                ('kp_peer', ?1, 'mat_prob', 'sec_bayes', 'Marginal distribution', '', 2, 3, ?2, ?2),
                ('kp_extra', ?1, 'mat_prob', 'sec_extra', 'Linearity of expectation', '', 2, 3, ?2, ?2),
                ('kp_markov', ?1, 'mat_prob', 'sec_markov', 'Markov transition matrix', '', 2, 3, ?2, ?2)",
        params![course.id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO mistake (id, course_id, kp_id, stem, error_type, diagnosis, status, created_at, updated_at)
         VALUES ('mis_bayes_1', ?1, 'kp_bayes', 'Confused P(A|B) with P(B|A) in medical test problem', 'concept_unclear', 'Forgot base-rate prior P(A).', 'open', ?2, ?2)",
        params![course.id, now],
    )
    .unwrap();
    // More than a full prompt of newer mistakes in a different chapter.
    for i in 1..=21 {
        conn.execute(
            "INSERT INTO mistake (id, course_id, kp_id, stem, error_type, status, created_at, updated_at)
             VALUES (?1, ?2, 'kp_markov', ?3, 'concept_unclear', 'open', ?4, ?4)",
            params![format!("mis_markov_{i}"), course.id, format!("Swapped states #{i}"), now + i],
        ).unwrap();
    }

    let server = MockServer::start().await;
    let captured: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    {
        let cap = Arc::clone(&captured);
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(move |req: &Request| {
                let text = String::from_utf8_lossy(&req.body).to_string();
                cap.lock().unwrap().push(text.clone());
                let content = if text.contains("questions") {
                    serde_json::json!({
                        "questions": [{
                            "kind": "single_choice",
                            "difficulty": "intermediate",
                            "stem": "Compute posterior probability using Bayes theorem.",
                            "options": ["P(B|A)P(A)/P(B)", "P(A|B)P(B)"],
                            "answer_key": "P(B|A)P(A)/P(B)",
                            "explanation": "Include base rate prior P(A).",
                            "tags": ["bayes"]
                        }]
                    })
                    .to_string()
                } else {
                    "# Bayes Theorem\n\nRemember prior base rate $P(A)$ [[cite:chk_bayes_1|p.1]].".to_string()
                };
                ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "choices": [{ "message": { "content": content } }],
                    "usage": { "prompt_tokens": 100, "completion_tokens": 50 }
                }))
            })
            .mount(&server)
            .await;
    }

    let state = build_state(conn, data_dir.path());
    configure_deepseek_roles(&state, &server.uri(), None, "en-US", Some("en-US"));

    let learn_task = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.learn.lecture-notes".to_string(),
            scope_kind: "section".to_string(),
            scope_id: "sec_intro".to_string(),
            section_ids: None,
            detail: Some("brief".to_string()),
            out_lang: Some("en-US".to_string()),
            custom_prompt: None,
            title: None,
        },
        noop_emitter(),
    )
    .await
    .unwrap();
    assert_eq!(learn_task.status, TaskStatus::Completed);

    let practice_task = crate::tasks::runner::run_skill_task_to_completion_with_params(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.practice.generate".to_string(),
            scope_kind: "material".to_string(),
            scope_id: "mat_prob".to_string(),
            section_ids: Some(vec!["sec_intro".to_string()]),
            detail: Some("standard".to_string()),
            out_lang: Some("en-US".to_string()),
            custom_prompt: None,
            title: None,
        },
        serde_json::json!({ "kpIds": ["kp_markov", "kp_bayes"] }),
        noop_emitter(),
    )
    .await
    .unwrap();
    assert_eq!(practice_task.status, TaskStatus::Completed);

    let review_task = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.review.study-guide".into(),
            scope_kind: "material".into(),
            scope_id: "mat_prob".into(),
            section_ids: None,
            detail: Some("standard".into()),
            out_lang: Some("en-US".into()),
            custom_prompt: None,
            title: None,
        },
        noop_emitter(),
    )
    .await
    .unwrap();
    assert_eq!(review_task.status, TaskStatus::Completed);

    let reqs = captured.lock().unwrap();
    assert_eq!(reqs.len(), 5);
    assert!(reqs[1].contains("kp_bayes"));
    assert!(!reqs[1].contains("kp_markov") && !reqs[1].contains("Marginal distribution"));
    for (label, body) in [("learn", &reqs[0]), ("practice", &reqs[1])] {
        assert!(!body.contains("Markov transition matrix") && !body.contains("Swapped states"));
        assert!(!body.contains("Linearity of expectation"));
        assert!(
            body.contains("Bayes Posterior Updating"),
            "expected {label} prompt to include weak KP from masterySummary"
        );
        assert!(
            body.contains("Confused P(A|B) with P(B|A)"),
            "expected {label} prompt to include open mistake stem"
        );
        assert!(
            body.contains("Locate the failed step"),
            "expected {label} prompt to convert a mistake into a targeted verification step"
        );
        assert!(
            body.contains("Forgot base-rate prior"),
            "expected {label} prompt to include open mistake diagnosis"
        );
    }
    // A merged batch covers both roots and the first root's descendant.
    let units: Vec<_> = reqs
        .iter()
        .filter(|s| s.contains("Current Review Unit:"))
        .collect();
    assert_eq!(units.len(), 2);
    let first = units
        .iter()
        .find(|s| s.contains("Conditional Probability"))
        .unwrap();
    assert!(
        first.contains("Bayes Posterior Updating") && first.contains("Linearity of expectation")
    );
    assert!(first.contains("Confused P(A|B) with P(B|A)"));
    assert!(!first.contains("Markov transition matrix") && !first.contains("Swapped states"));
    let next = units.iter().find(|s| s.contains("Markov Chains")).unwrap();
    assert!(next.contains("Markov transition matrix") && next.contains("Swapped states #21"));
    assert_eq!(next.matches("Swapped states #").count(), 20);
    assert!(!next.contains("Bayes Posterior Updating") && !next.contains("Confused P(A|B)"));
}

#[tokio::test]
async fn adaptive_practice_uses_filtered_history_and_allocates_final_quotas() {
    use crate::learning::practice_generate;
    use crate::materials::{StudyPlanInput, plan_upsert};
    use serde_json::json;

    let dir = tempdir().unwrap();
    let mut conn = open_memory().unwrap();
    seed_builtin_skills(&conn).unwrap();
    let now = now_millis();
    // The two courses deliberately point to opposite recommendations.
    for (id, title, correct) in [
        ("ready", "Matrix rank", true),
        ("repair", "Bayes formula", false),
    ] {
        let course = course_create(&conn, title, None).unwrap();
        conn.execute(
            "INSERT INTO material(id,course_id,kind,title,file_path,sha256,page_count,parse_status,created_at,updated_at)
             VALUES (?1,?2,'pdf',?3,?1,?1,1,'ready',?4,?4)",
            params![id,course.id,title,now],
        ).unwrap();
        conn.execute(
            "INSERT INTO section(id,material_id,ord,level,title,page_start,page_end)
            VALUES (?1,?1,0,1,?2,1,1)",
            params![id, title],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO chunk(id,material_id,section_id,ord,page_start,page_end,text,token_count)
            VALUES (?1,?1,?1,0,1,1,?2,10)",
            params![id, format!("Source body {title}")],
        )
        .unwrap();
        conn.execute("INSERT INTO knowledge_point(id,course_id,material_id,section_id,title,summary,created_at,updated_at)
            VALUES (?1,?2,?1,?1,?3,'',?4,?4)",params![id,course.id,format!("Topic {title}"),now]).unwrap();
        for n in 0..4 {
            let q = format!("prior-{id}-{n}");
            conn.execute("INSERT INTO question(id,course_id,material_id,kind,difficulty,stem,options_json,answer_key,created_at,updated_at)
                VALUES (?1,?2,?3,'single_choice','intermediate',?1,'[]','A',?4,?4)",params![q,course.id,id,now]).unwrap();
            conn.execute(
                "INSERT INTO question_kp(question_id,kp_id) VALUES (?1,?2)",
                params![q, id],
            )
            .unwrap();
            conn.execute("INSERT INTO attempt(id,question_id,answer_json,is_correct,score,max_score,created_at,updated_at)
                VALUES (?1,?1,'private-response',?2,?2,1,?3,?3)",params![q,correct,now]).unwrap();
        }
    }
    let plan = plan_upsert(
        &mut conn,
        StudyPlanInput {
            id: None,
            title: "Mixed".into(),
            course_id: None,
            goal: None,
            deadline: None,
            material_ids: vec!["ready".into(), "repair".into()],
        },
    )
    .unwrap();
    let server = MockServer::start().await;
    let calls = AtomicUsize::new(0);
    Mock::given(method("POST")).and(path("/chat/completions"))
        .respond_with(move |request:&Request| {
            let pass = calls.fetch_add(1, Ordering::SeqCst);
            let body: serde_json::Value = serde_json::from_slice(&request.body).unwrap();
            let text = body["messages"].as_array().unwrap().iter().filter_map(|m| m["content"].as_str()).collect::<Vec<_>>().join("\n");
            let field = |prefix: &str| text.lines().find_map(|line| line.strip_prefix(prefix)).unwrap_or_default().trim();
            // The first draft violates both adaptive fields. A separate case
            // below keeps failing only the difficulty check on every retry.
            let bad = pass == 0 || text.contains("force persistent violation");
            let count = if pass == 0 {1} else {field("- Question count: ").parse::<usize>().unwrap_or(1)};
            let difficulty = if bad {"basic"} else {field("- Target difficulty: ")};
            let draft = if bad { "discard" } else { "accepted" };
            let kp_id = if text.contains("Topic Matrix rank") { "ready" } else { "repair" };
            let questions: Vec<_> = (0..count).map(|i| json!({
                "kind":"single_choice","kp_id":kp_id,"difficulty":difficulty,"stem":format!("{draft} {pass}: Which statement holds in case {i}?"),
                "options":["always","never"],"answer_key":"A","explanation":"Apply the definition."
            })).collect();
            ResponseTemplate::new(200).set_body_json(json!({
                "choices":[{"message":{"content":json!({"questions":questions}).to_string()}}],
                "usage":{"prompt_tokens":40,"completion_tokens":30}
            }))
        }).mount(&server).await;
    let state = build_state(conn, dir.path());
    configure_deepseek_roles(&state, &server.uri(), None, "en-US", Some("en-US"));
    let mut task_ids = Vec::new();
    // Cover auto, explicit frontend defaults, and omitted controls on the real background entry.
    for mut input in [
        json!({"kpIds":["ready"],"difficulty":"auto","count":"auto"}),
        json!({"kpIds":["ready"],"difficulty":"basic","count":5}),
        json!({"kpIds":["repair"]}),
    ] {
        input["scopeKind"] = json!("plan");
        input["scopeId"] = json!(plan.id);
        input["outLang"] = json!("en-US");
        input["questionTypes"] = json!(["single_choice"]);
        input["subjectProfile"] = json!("auto");
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let notify: TaskEmitter = Arc::new(move |event| match event {
            TaskEvent::Completed { .. } => {
                let _ = tx.send(Ok(()));
            }
            TaskEvent::Failed { message, .. } => {
                let _ = tx.send(Err(message));
            }
            _ => {}
        });
        let task = practice_generate(
            Arc::clone(&state),
            serde_json::from_value(input).unwrap(),
            notify,
        )
        .await
        .unwrap();
        tokio::time::timeout(Duration::from_secs(10), rx.recv())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        task_ids.push(task.id);
    }
    // The generic skill also adapts, without requiring a matrix or a card request.
    let request = |id: &str, detail: Option<&str>| RunSkillRequest {
        skill_id: "ks.practice.generate".into(),
        scope_kind: "plan".into(),
        scope_id: plan.id.clone(),
        section_ids: Some(vec![id.into()]),
        detail: detail.map(str::to_owned),
        out_lang: Some("en-US".into()),
        custom_prompt: None,
        title: None,
    };
    for (id, detail) in [("ready", None), ("repair", Some("auto"))] {
        let task =
            run_skill_task_to_completion(Arc::clone(&state), request(id, detail), noop_emitter())
                .await
                .unwrap();
        assert_eq!(task.status, TaskStatus::Completed);
        task_ids.push(task.id);
    }

    let rejected = crate::tasks::runner::run_skill_task_to_completion_with_params(
        Arc::clone(&state),
        request("repair", None),
        json!({"kpIds":["ready"]}),
        noop_emitter(),
    )
    .await
    .unwrap_err();
    assert_eq!(rejected.code, "invalid_input");
    assert!(rejected.message.contains("knowledge point"));
    let requests = server.received_requests().await.unwrap();
    assert_eq!(
        requests.len(),
        6,
        "five tasks, one repair, no fallback to all topics"
    );
    let repair = String::from_utf8_lossy(&requests[1].body);
    assert!(repair.contains("Return exactly 4 questions"));
    assert!(repair.contains("difficulty 'challenge'"));
    for (i, (tier, n)) in [
        ("challenge", 4),
        ("basic", 5),
        ("basic", 3),
        ("challenge", 4),
        ("basic", 3),
    ]
    .into_iter()
    .enumerate()
    {
        let body = String::from_utf8_lossy(&requests[if i == 0 { 0 } else { i + 1 }].body);
        let stored: (i64, i64) = state.db.lock().unwrap().query_row(
            "SELECT count(*), coalesce(sum(difficulty=?2),0) FROM question WHERE source_task_id=?1",
            params![task_ids[i], tier], |r| Ok((r.get(0)?, r.get(1)?))
        ).unwrap();
        assert_eq!(stored, (n, n), "persisted output for task {i}");
        assert!(
            body.contains(&format!("Target difficulty: {tier}")),
            "request {i}"
        );
        assert!(
            body.contains(&format!("Question count: {n}")),
            "request {i}"
        );
        assert!(!body.contains("private-response"));
        if i < 3 {
            assert!(
                body.contains(&format!("(`single_choice`): {n} (weight")),
                "request {i}"
            );
        }
        if i == 2 || i == 4 {
            assert!(body.contains("Vary one critical condition"));
            assert!(!body.contains("Topic Matrix rank"));
            assert!(body.contains("Source body Bayes formula"));
            assert!(!body.contains("Source body Matrix rank"));
        } else {
            assert!(body.contains("Test transfer in an unfamiliar setting"));
            assert!(!body.contains("Topic Bayes formula"));
            assert!(body.contains("Source body Matrix rank"));
            assert!(!body.contains("Source body Bayes formula"));
        }
    }
    let mut bad = request("ready", None);
    bad.custom_prompt = Some("force persistent violation".into());
    let err = run_skill_task_to_completion(Arc::clone(&state), bad, noop_emitter())
        .await
        .unwrap_err();
    assert_eq!(err.code, "json_invalid");
    assert!(err.message.contains("difficulty 'challenge'"));
    assert_eq!(
        server.received_requests().await.unwrap().len(),
        requests.len() + 1 + crate::llm::repair::MAX_REPAIR_RETRIES
    );
    let discarded: i64 = state
        .db
        .lock()
        .unwrap()
        .query_row(
            "SELECT count(*) FROM question WHERE stem LIKE 'discard%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        discarded, 0,
        "drafts must not be persisted, even after retries run out"
    );
}

#[tokio::test]
async fn task_runner_checkpoint_pauses_at_awaiting_approval_and_resumes_with_decision() {
    let data_dir = tempdir().unwrap();
    let conn = open_db(&data_dir.path().join("hitl_checkpoint.db")).unwrap();
    seed_builtin_skills(&conn).unwrap();

    let now = now_millis();
    let course = course_create(&conn, "HITL Research Course", None).unwrap();
    conn.execute(
        "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, warnings_json, created_at, updated_at)
         VALUES ('mat_hitl', ?1, 'pdf', 'Notes', '/tmp/n.pdf', 'sha_hitl', 2, 'ready', '[]', ?2, ?2)",
        params![course.id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
         VALUES ('sec_hitl', 'mat_hitl', NULL, 0, 1, 'Intro', 1, 2)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO chunk (id, section_id, material_id, ord, page_start, page_end, text, token_count)
         VALUES ('chk_hitl_1', 'sec_hitl', 'mat_hitl', 0, 1, 1, 'Transformer scaling laws improve with data quality.', 18)",
        [],
    )
    .unwrap();

    // Register a custom HITL skill with retrieve -> llm -> checkpoint -> render
    let yaml = r#"
id: custom.hitl-checkpoint-test
version: "2.0.0"
name:
  zh-CN: "检查点测试"
  en-US: "Checkpoint Test"
description:
  zh-CN: "测试人工审批暂停与恢复"
  en-US: "Test HITL checkpoint pause and resume"
stage: learn
scope:
  - material
steps:
  - id: ctx
    use: retrieve
  - id: draft
    use: llm
    role: main
    prompt: "prompts/draft-{{ out_lang }}.md.j2"
  - id: approve_outline
    use: checkpoint
    with:
      kind: outline_approval
      prompt: "Please approve the outline below"
      candidateDraft: "{{ draft.output }}"
  - id: finalize
    use: render
    with:
      template: |
        # Final Document
        Draft: {{ draft.output }}
        Approved: {{ step_outputs.approve_outline.approved }}
        Reviewer Note: {{ step_outputs.approve_outline.reviewerNote }}
output:
  type: document
  from: "{{ finalize.output }}"
"#;
    let prompts_json = serde_json::json!({
        "prompts/draft-en-US.md.j2": "<!-- KS_SYSTEM -->\nDraft a concise outline.\n<!-- KS_USER -->\n{{ ctx.output.formattedContext }}",
        "prompts/draft-zh-CN.md.j2": "<!-- KS_SYSTEM -->\n起草简要大纲。\n<!-- KS_USER -->\n{{ ctx.output.formattedContext }}"
    })
    .to_string();
    conn.execute(
        "INSERT INTO skill (
            id, slug, version, source, stage, scope_json,
            name_json, description_json, definition_yaml, prompt_templates_json,
            enabled, created_at, updated_at
         ) VALUES (
            'sk_hitl_1', 'custom.hitl-checkpoint-test', '2.0.0', 'custom', 'learn', '[\"material\"]',
            '{\"zh-CN\":\"检查点测试\",\"en-US\":\"Checkpoint Test\"}',
            '{\"zh-CN\":\"测试\",\"en-US\":\"Test\"}',
            ?1, ?2, 1, ?3, ?3
         )",
        params![yaml, prompts_json, now],
    )
    .unwrap();

    let llm_calls = Arc::new(AtomicUsize::new(0));
    let server = MockServer::start().await;
    {
        let counter = Arc::clone(&llm_calls);
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(move |_req: &Request| {
                counter.fetch_add(1, Ordering::SeqCst);
                ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "choices": [{ "message": { "content": "Outline v1: Scaling & Data Quality" } }],
                    "usage": { "prompt_tokens": 40, "completion_tokens": 20 }
                }))
            })
            .mount(&server)
            .await;
    }

    let state = build_state(conn, data_dir.path());
    configure_deepseek_roles(&state, &server.uri(), None, "en-US", Some("en-US"));

    let events_phase1: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let emit1: TaskEmitter = {
        let log = Arc::clone(&events_phase1);
        Arc::new(move |ev: TaskEvent| {
            let tag = match ev {
                TaskEvent::Started { .. } => "Started",
                TaskEvent::StepStarted { .. } => "StepStarted",
                TaskEvent::StepCompleted { .. } => "StepCompleted",
                TaskEvent::StepFailed { .. } => "StepFailed",
                TaskEvent::Completed { .. } => "Completed",
                TaskEvent::Failed { .. } => "Failed",
                TaskEvent::Cancelled { .. } => "Cancelled",
            };
            log.lock().unwrap().push(tag.to_string());
        })
    };

    // Phase 1: Run until HITL checkpoint pause
    let paused_view = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "custom.hitl-checkpoint-test".to_string(),
            scope_kind: "material".to_string(),
            scope_id: "mat_hitl".to_string(),
            section_ids: None,
            detail: None,
            out_lang: Some("en-US".to_string()),
            custom_prompt: None,
            title: Some("HITL Doc".to_string()),
        },
        emit1,
    )
    .await
    .unwrap();

    assert_eq!(paused_view.status, TaskStatus::AwaitingApproval);
    assert!(paused_view.error_code.is_none());
    assert!(paused_view.artifact_id.is_none());
    assert_eq!(llm_calls.load(Ordering::SeqCst), 1);

    let p1_events = events_phase1.lock().unwrap().clone();
    assert!(p1_events.contains(&"StepStarted".to_string()));
    assert!(!p1_events.contains(&"Completed".to_string()));
    assert!(!p1_events.contains(&"Failed".to_string()));

    // Verify checkpoint_payload_json persisted cleanly on the paused checkpoint step
    {
        let conn = state.db.lock().unwrap();
        let detail = task_get(&conn, &paused_view.id).unwrap();
        assert_eq!(detail.task.status, TaskStatus::AwaitingApproval);
        let cp_step = detail
            .steps
            .iter()
            .find(|s| s.step_key == "approve_outline")
            .unwrap();
        assert_eq!(cp_step.status, TaskStepStatus::Paused);
        assert!(cp_step.checkpoint_decision_json.is_none());
        let payload_raw = cp_step.checkpoint_payload_json.as_deref().unwrap();
        let payload: serde_json::Value = serde_json::from_str(payload_raw).unwrap();
        assert_eq!(payload["kind"], "outline_approval");
        assert_eq!(payload["candidateDraft"], "Outline v1: Scaling & Data Quality");

        // Crash recovery must NOT overwrite `awaiting_approval` with crash-recovery `paused`!
        let recovered = recover_interrupted_tasks(&conn).unwrap();
        assert_eq!(recovered, 0);
        assert_eq!(
            task_get(&conn, &paused_view.id).unwrap().task.status,
            TaskStatus::AwaitingApproval
        );
    }

    // Standard resume must reject awaiting_approval (must approve via task_approve_checkpoint)
    let bad_resume =
        resume_task_to_completion(Arc::clone(&state), paused_view.id.clone(), noop_emitter()).await;
    assert_eq!(bad_resume.unwrap_err().code, "task_invalid_state");

    let stale = super::approve_skill_checkpoint_bg(
        Arc::clone(&state),
        paused_view.id.clone(),
        "stale-step-id".to_owned(),
        noop_emitter(),
    )
    .await;
    assert_eq!(stale.unwrap_err().code, "task_invalid_state");

    // Phase 2: Approve checkpoint with human decision and resume cleanly to completion
    let decision_json = serde_json::json!({
        "approved": true,
        "reviewerNote": "Emphasize data filtering ablation"
    })
    .to_string();
    let completed_view = task_approve_checkpoint(
        &state,
        &paused_view.id,
        &decision_json,
        noop_emitter(),
    )
    .await
    .unwrap();

    assert_eq!(completed_view.status, TaskStatus::Completed);
    assert_eq!(
        llm_calls.load(Ordering::SeqCst),
        1,
        "already-completed upstream LLM step must NOT be re-executed on checkpoint resume"
    );

    let aid = completed_view.artifact_id.expect("final artifact should be persisted");
    {
        let conn = state.db.lock().unwrap();
        let detail = task_get(&conn, &paused_view.id).unwrap();
        let cp_step = detail
            .steps
            .iter()
            .find(|s| s.step_key == "approve_outline")
            .unwrap();
        assert_eq!(cp_step.status, TaskStepStatus::Completed);
        assert_eq!(
            cp_step.checkpoint_decision_json.as_deref(),
            Some(decision_json.as_str())
        );

        let artifact = artifact_get(&conn, &aid).unwrap();
        assert!(
            artifact.content_md.contains("Outline v1: Scaling & Data Quality"),
            "unexpected content_md:\n{}",
            artifact.content_md
        );
        assert!(
            artifact.content_md.contains("Approved: True")
                || artifact.content_md.contains("Approved: true"),
            "unexpected content_md:\n{}",
            artifact.content_md
        );
        assert!(
            artifact
                .content_md
                .contains("Reviewer Note: Emphasize data filtering ablation"),
            "unexpected content_md:\n{}",
            artifact.content_md
        );
    }

    // Phase 3: Also verify an `awaiting_approval` task can be cancelled cleanly
    let paused2 = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "custom.hitl-checkpoint-test".to_string(),
            scope_kind: "material".to_string(),
            scope_id: "mat_hitl".to_string(),
            section_ids: None,
            detail: None,
            out_lang: Some("en-US".to_string()),
            custom_prompt: None,
            title: Some("HITL Cancel Test".to_string()),
        },
        noop_emitter(),
    )
    .await
    .unwrap();
    assert_eq!(paused2.status, TaskStatus::AwaitingApproval);

    let cancelled = cancel_task(&state, &paused2.id, &noop_emitter()).unwrap();
    assert_eq!(cancelled.status, TaskStatus::Cancelled);
}

#[tokio::test]
async fn task_runner_agent_loop_step_executes_tools_and_feeds_checkpoint() {
    let data_dir = tempdir().unwrap();
    let conn = open_db(&data_dir.path().join("agent_loop_runner.db")).unwrap();
    seed_builtin_skills(&conn).unwrap();

    let project_id = {
        let proj = crate::research::research_project_upsert(
            &conn,
            crate::research::ResearchProjectInput {
                title: "Runner AgentLoop Project".to_string(),
                ..Default::default()
            },
        )
        .unwrap();
        crate::research::upsert_result_fact(
            &conn,
            crate::research::ResultFactUpsertInput {
                project_id: proj.id.clone(),
                fact_code: Some("N001".to_string()),
                metric: "Accuracy".to_string(),
                value: "95.1".to_string(),
                unit: Some("%".to_string()),
                status: Some(crate::research::ResultFactStatus::Observed),
                ..Default::default()
            },
        )
        .unwrap();
        proj.id
    };

    let skill_yaml = r##"
id: custom.agent-loop-hitl
version: "2.0.0"
name: { zh-CN: "代理循环测试", en-US: "Agent Loop Test" }
description: { zh-CN: "测试 AgentLoop", en-US: "Test StepKind::AgentLoop" }
stage: research
scope: [research_project]
steps:
  - id: audit
    use: agent_loop
    role: main
    with:
      agent: claim-citation-auditor
      maxTurns: 4
      maxToolCalls: 6
      auditScope: "Verify N001"
  - id: approve_audit
    use: checkpoint
    with:
      kind: audit_review
      summary: "{{ audit.output.finalText }}"
  - id: finalize
    use: render
    with:
      template: "# Audit Report\n\n{{ audit.output.finalText }}\n\nApproved: {{ step_outputs.approve_audit.approved }}"
output:
  type: document
  from: "{{ finalize.output }}"
"##;
    let now = now_millis();
    conn.execute(
        "INSERT INTO skill (id, slug, version, source, stage, scope_json, name_json, description_json, definition_yaml, prompt_templates_json, enabled, created_at, updated_at)
         VALUES (?1, 'custom.agent-loop-hitl', '2.0.0', 'custom', 'research', '[\"research_project\"]', '{\"zh-CN\":\"代理\",\"en-US\":\"Agent\"}', '{\"zh-CN\":\"测试\",\"en-US\":\"Test\"}', ?2, '{}', 1, ?3, ?3)",
        params!["sk_agent_loop_1", skill_yaml, now],
    )
    .unwrap();

    let server = MockServer::start().await;
    let call_idx = Arc::new(AtomicUsize::new(0));

    struct TwoTurnToolResponder(Arc<AtomicUsize>);
    impl Respond for TwoTurnToolResponder {
        fn respond(&self, _req: &Request) -> ResponseTemplate {
            let n = self.0.fetch_add(1, Ordering::SeqCst);
            if n == 0 {
                ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "choices": [{
                        "message": {
                            "role": "assistant",
                            "content": null,
                            "tool_calls": [{
                                "id": "call_facts_1",
                                "type": "function",
                                "function": {
                                    "name": "lookup_result_facts",
                                    "arguments": "{\"factCodes\":[\"N001\"]}"
                                }
                            }]
                        },
                        "finish_reason": "tool_calls"
                    }],
                    "usage": { "prompt_tokens": 90, "completion_tokens": 20 }
                }))
            } else {
                ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "choices": [{
                        "message": {
                            "role": "assistant",
                            "content": "Verified Accuracy = 95.1% (N001)."
                        },
                        "finish_reason": "stop"
                    }],
                    "usage": { "prompt_tokens": 130, "completion_tokens": 18 }
                }))
            }
        }
    }

    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(TwoTurnToolResponder(Arc::clone(&call_idx)))
        .expect(2)
        .mount(&server)
        .await;

    let state = build_state(conn, data_dir.path());
    configure_deepseek_roles(&state, &server.uri(), None, "en-US", Some("en-US"));

    // Estimate cost works with AgentLoop manifest lookup
    {
        let conn = state.db.lock().unwrap();
        let est = estimate_skill_cost(
            &conn,
            state.secrets.as_ref(),
            &RunSkillRequest {
                skill_id: "custom.agent-loop-hitl".to_string(),
                scope_kind: "research_project".to_string(),
                scope_id: project_id.clone(),
                section_ids: None,
                detail: None,
                out_lang: Some("en-US".to_string()),
                custom_prompt: None,
                title: None,
            },
        )
        .unwrap();
        assert_eq!(est.step_count, 3);
        assert!(est.prompt_tokens > 0);
    }

    // Run until checkpoint pause
    let paused = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "custom.agent-loop-hitl".to_string(),
            scope_kind: "research_project".to_string(),
            scope_id: project_id,
            section_ids: None,
            detail: None,
            out_lang: Some("en-US".to_string()),
            custom_prompt: None,
            title: Some("AgentLoop Integration".to_string()),
        },
        noop_emitter(),
    )
    .await
    .unwrap();

    assert_eq!(paused.status, TaskStatus::AwaitingApproval);
    assert_eq!(paused.actual_prompt_tokens, 220);
    assert_eq!(paused.actual_completion_tokens, 38);

    // Approve checkpoint and finish
    let completed = task_approve_checkpoint(
        &state,
        &paused.id,
        r#"{"approved":true}"#,
        noop_emitter(),
    )
    .await
    .unwrap();
    assert_eq!(completed.status, TaskStatus::Completed);
    let aid = completed.artifact_id.expect("expected rendered artifact");
    let conn = state.db.lock().unwrap();
    let art = artifact_get(&conn, &aid).unwrap();
    assert!(art.content_md.contains("Verified Accuracy = 95.1% (N001)."));
}

#[tokio::test]
async fn review_study_guide_multi_courseware_map_reduce_with_addons_and_empty_guard() {
    let data_dir = tempdir().unwrap();
    let conn = open_memory().unwrap();
    seed_builtin_skills(&conn).unwrap();
    crate::skills::seed_community_skills(&conn).unwrap();
    crate::skills::skill_toggle(&conn, "community.markdown-mermaid-writing", true).unwrap();
    crate::skills::skill_toggle(&conn, "community.i-have-adhd", true).unwrap();

    let empty_course = course_create(&conn, "Empty Course", None).unwrap();
    let course = course_create(&conn, "Algorithms Full Courseware", None).unwrap();
    let now = now_millis();

    for (idx, (mid, title, text)) in [
        (
            "mat_slide_1",
            "Lecture 1 Sorting.pptx",
            "Merge sort runs in O(n log n) worst-case time via divide and conquer.",
        ),
        (
            "mat_slide_2",
            "Lecture 2 Dynamic Programming.pptx",
            "Optimal substructure and overlapping subproblems define dynamic programming.",
        ),
    ]
    .iter()
    .enumerate()
    {
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
             VALUES (?1, ?2, 'pptx', ?3, ?4, ?5, 16, 'ready', ?6, ?6)",
            params![mid, course.id, title, format!("/tmp/{mid}.pptx"), format!("sha_{mid}"), now + idx as i64],
        )
        .unwrap();
        let sid = format!("sec_{mid}");
        conn.execute(
            "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
             VALUES (?1, ?2, NULL, 0, 1, ?3, 1, 16)",
            params![sid, mid, title],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO chunk (id, material_id, section_id, ord, page_start, page_end, text, token_count)
             VALUES (?1, ?2, ?3, 0, 3, 4, ?4, 48)",
            params![format!("chk_{mid}"), mid, sid, text],
        )
        .unwrap();
    }

    let captured_prompts = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let captured_ref = Arc::clone(&captured_prompts);
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(move |req: &Request| {
            let body: serde_json::Value = serde_json::from_slice(&req.body).unwrap_or_default();
            let msgs = body
                .get("messages")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|m| m.get("content").and_then(|c| c.as_str()))
                        .collect::<Vec<_>>()
                        .join("\n---\n")
                })
                .unwrap_or_default();
            captured_ref.lock().unwrap().push(msgs.clone());

            let reply = if msgs.contains("全局复习总览") || msgs.contains("Executive Review Overview") {
                "# Algorithms — Comprehensive Review Guide\n\n```mermaid\nflowchart TD\nA[\"Sorting\"] --> B[\"Dynamic Programming\"]\n```\n\n- Master index [[cite:chk_mat_slide_1|p.3]] & [[cite:chk_mat_slide_2|p.3]]"
            } else if msgs.contains("Lecture 1 Sorting") {
                "## Lecture 1 Sorting\n\nMerge sort complexity $O(n \\log n)$ [[cite:chk_mat_slide_1|p.3]]."
            } else {
                "## Lecture 2 Dynamic Programming\n\nOptimal substructure [[cite:chk_mat_slide_2|p.3]]."
            };
            ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "choices": [{
                    "message": { "content": reply }
                }],
                "usage": { "prompt_tokens": 90, "completion_tokens": 45 }
            }))
        })
        .mount(&server)
        .await;

    let state = build_state(conn, data_dir.path());
    configure_deepseek_roles(&state, &server.uri(), None, "en-US", Some("en-US"));

    // 1. Empty course must be rejected cleanly by ks.review.study-guide
    let empty_err = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.review.study-guide".to_string(),
            scope_kind: "course".to_string(),
            scope_id: empty_course.id,
            section_ids: None,
            detail: Some("standard".to_string()),
            out_lang: Some("en-US".to_string()),
            custom_prompt: None,
            title: None,
        },
        noop_emitter(),
    )
    .await
    .unwrap_err();
    assert_eq!(empty_err.code, "invalid_input");

    // 2. Cost estimate with add-ons succeeds and reflects multi-step Map + Reduce + Render DAG
    {
        let conn = state.db.lock().unwrap();
        let est = crate::tasks::estimator::estimate_skill_cost_with_addons(
            &conn,
            state.secrets.as_ref(),
            &RunSkillRequest {
                skill_id: "ks.review.study-guide".to_string(),
                scope_kind: "course".to_string(),
                scope_id: course.id.clone(),
                section_ids: None,
                detail: Some("standard".to_string()),
                out_lang: Some("en-US".to_string()),
                custom_prompt: None,
                title: None,
            },
            Some(&[
                "community.markdown-mermaid-writing".to_string(),
                "community.i-have-adhd".to_string(),
            ]),
        )
        .unwrap();
        // 2 batches * (ctx + draft) + overview + merge_units + assemble = 7 active steps in standard mode
        assert_eq!(est.step_count, 7);
        assert!(est.prompt_tokens > 0);
    }

    // 3. Run full multi-courseware study guide with add-on skills
    let completed = crate::tasks::runner::run_skill_task_to_completion_with_params(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.review.study-guide".to_string(),
            scope_kind: "course".to_string(),
            scope_id: course.id,
            section_ids: None,
            detail: Some("standard".to_string()),
            out_lang: Some("en-US".to_string()),
            custom_prompt: Some("Focus on recurrence relations".to_string()),
            title: Some("Algorithms Final Study Guide".to_string()),
        },
        serde_json::json!({
            "addonSkillIds": [
                "community.markdown-mermaid-writing",
                "community.i-have-adhd"
            ]
        }),
        noop_emitter(),
    )
    .await
    .unwrap();

    assert_eq!(completed.status, TaskStatus::Completed);
    let aid = completed.artifact_id.expect("expected study-guide artifact");
    let conn = state.db.lock().unwrap();
    let art = artifact_get(&conn, &aid).unwrap();
    assert_eq!(art.summary.skill_id, "ks.review.study-guide");
    assert_eq!(art.summary.stage, "review");
    assert!(art.content_md.contains("Comprehensive Review Guide"));
    assert!(art.content_md.contains("Lecture 1 Sorting"));
    assert!(art.content_md.contains("Lecture 2 Dynamic Programming"));
    assert!(art.citations.contains_key("chk_mat_slide_1"));
    assert!(art.citations.contains_key("chk_mat_slide_2"));

    // Verify add-on skill guidance was injected into LLM prompts
    let prompts = captured_prompts.lock().unwrap();
    assert_eq!(prompts.len(), 3, "expected 2 unit drafts + 1 global overview call");
    assert!(
        prompts.iter().all(|p| p.contains("community.markdown-mermaid-writing")),
        "Mermaid add-on guidance must be injected into unit and overview calls"
    );
    assert!(
        prompts.iter().all(|p| p.contains("community.i-have-adhd")),
        "ADHD add-on guidance must be injected into unit and overview calls"
    );
}
