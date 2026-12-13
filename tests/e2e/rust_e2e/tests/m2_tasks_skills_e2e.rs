#![cfg(feature = "m2_b")]
//! M2-B Rust E2E Tests: M2 DB Schema (M2-03), Skill YAML & MiniJinja Templates (M2-04),
//! Skill Step Executor & `when` Conditions (M2-05), Built-in Skills (M2-06),
//! Persistent Task Engine & Breakpoint Resume (M2-07), Cost Estimator & Usage (M2-08),
//! plus Rust chunk/citation resolution backing M2-10.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use knowstar_lib::db::{now_millis, open_db};
use knowstar_lib::llm::ModelCaps;
use knowstar_lib::llm::gateway::{LlmGateway, RetryConfig};
use knowstar_lib::llm::transport::DirectHttpTransport;
use knowstar_lib::materials::{Course, course_create};
use knowstar_lib::providers::{
    ProviderInput, ProviderKind, get_usage_summary, save_fetched_models, set_model_caps,
    upsert_provider,
};
use knowstar_lib::secrets::MemoryStore;
use knowstar_lib::settings::{AppSettings, ModelRef, ModelRole, Theme, set_settings};
use knowstar_lib::sidecar::SidecarManager;
use knowstar_lib::skills::executor::{
    execute_llm_step, execute_render_step, execute_retrieve_step, execute_validate_step,
    execute_vision_step, resolve_scope_context,
};
use knowstar_lib::skills::template::{
    build_jinja_env, eval_when, render_named_template, resolve_out_lang,
};
use knowstar_lib::skills::{
    SkillStepDef, SkillStepOutput, StepKind, get_skill_bundle, parse_and_validate_skill_yaml,
    seed_builtin_skills, skill_list,
};
use knowstar_lib::state::AppState;
use knowstar_lib::tasks::{
    RunSkillRequest, TaskEmitter, TaskEvent, TaskStatus, TaskStepStatus, artifact_delete,
    artifact_get, artifacts_list, cancel_task, chunks_resolve, estimate_skill_cost,
    knowledge_points_list, noop_emitter, recover_interrupted_tasks, resume_task_to_completion,
    retry_failed_task_to_completion, run_skill_task_to_completion, start_skill_task_bg, task_get,
    task_list,
};
use rusqlite::{Connection, params};
use tempfile::tempdir;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

fn setup_m2b_state() -> (tempfile::TempDir, Arc<AppState>) {
    let dir = tempdir().unwrap();
    let data_dir = dir.path().join("app_data");
    std::fs::create_dir_all(&data_dir).unwrap();
    let conn = open_db(&data_dir.join("knowstar.db")).unwrap();
    seed_builtin_skills(&conn).unwrap();
    let http = reqwest::Client::new();
    let llm = Arc::new(LlmGateway::with_transport(
        Arc::new(DirectHttpTransport::new(http.clone())),
        RetryConfig::no_retry(),
        4,
    ));
    let state = Arc::new(AppState {
        db: Mutex::new(conn),
        secrets: Arc::new(MemoryStore::new()),
        http,
        llm,
        streams: Arc::new(Mutex::new(HashMap::new())),
        tasks: Arc::new(Mutex::new(HashMap::new())),
        sidecar: Arc::new(SidecarManager::new(None)),
        data_dir,
        resource_dir: None,
        app_version: "0.1.0".to_string(),
        import_locks: Arc::new(Mutex::new(HashMap::new())),
    });
    (dir, state)
}

struct SeededMaterial {
    course: Course,
    material_id: String,
    section_ids: Vec<String>,
    chunk_ids: Vec<String>,
}

fn seed_material_with_chapters(
    conn: &Connection,
    num_chapters: usize,
    tokens_per_chunk: i32,
) -> SeededMaterial {
    let course = course_create(conn, "Linear Algebra & Calculus", Some("M2 E2E Course")).unwrap();
    let now = now_millis();
    let material_id = Uuid::now_v7().to_string();
    conn.execute(
        "INSERT INTO material (
            id, course_id, kind, title, file_path, sha256, page_count,
            parse_status, lang, vision_used, warnings_json, created_at, updated_at
         ) VALUES (?1, ?2, 'pdf', 'Textbook 200p', '/tmp/tb.pdf', ?3, ?4, 'ready', 'en', 0, '[]', ?5, ?5)",
        params![
            material_id,
            course.id,
            Uuid::now_v7().to_string(),
            (num_chapters * 20) as i32,
            now
        ],
    )
    .unwrap();

    let mut section_ids = Vec::with_capacity(num_chapters);
    let mut chunk_ids = Vec::with_capacity(num_chapters);
    for ch in 0..num_chapters {
        let sec_id = Uuid::now_v7().to_string();
        let page_start = (ch * 20 + 1) as i32;
        let page_end = ((ch + 1) * 20) as i32;
        let sec_title = format!("Chapter {}: Eigenvalues & Limits", ch + 1);
        conn.execute(
            "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
             VALUES (?1, ?2, NULL, ?3, 1, ?4, ?5, ?6)",
            params![sec_id, material_id, ch as i64, sec_title, page_start, page_end],
        )
        .unwrap();

        let chk_id = Uuid::now_v7().to_string();
        let text = format!(
            "KS_CH{:02}_CONTENT Characteristic polynomial det(A - lambda I) = 0 and Taylor series on page {}.",
            ch + 1,
            page_start
        );
        let bbox = serde_json::json!({"x": 48, "y": 120, "w": 420, "h": 88}).to_string();
        conn.execute(
            "INSERT INTO chunk (id, material_id, section_id, ord, page_start, page_end, bbox_json, text, token_count)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                chk_id,
                material_id,
                sec_id,
                ch as i64,
                page_start,
                page_end,
                bbox,
                text,
                tokens_per_chunk
            ],
        )
        .unwrap();
        section_ids.push(sec_id);
        chunk_ids.push(chk_id);
    }

    SeededMaterial {
        course,
        material_id,
        section_ids,
        chunk_ids,
    }
}

fn configure_mock_roles(
    state: &AppState,
    kind: ProviderKind,
    base_url: &str,
    main_model: &str,
    reasoner_model: Option<&str>,
    with_vision: bool,
) -> String {
    let mut conn = state.db.lock().unwrap();
    let prov = upsert_provider(
        &conn,
        state.secrets.as_ref(),
        ProviderInput {
            id: None,
            name: "M2MockProvider".to_string(),
            kind,
            base_url: base_url.to_string(),
            api_key: Some("sk-m2-mock".to_string()),
        },
    )
    .unwrap();

    let mut models = vec![main_model.to_string()];
    if let Some(rm) = reasoner_model
        && rm != main_model
    {
        models.push(rm.to_string());
    }
    save_fetched_models(&mut conn, &prov.id, &models).unwrap();
    set_model_caps(
        &conn,
        &prov.id,
        main_model,
        &ModelCaps {
            vision: with_vision,
            json: true,
            tools: true,
            reasoning: false,
            context_window: Some(128_000),
        },
    )
    .unwrap();

    let mut roles = HashMap::new();
    roles.insert(
        ModelRole::Main,
        ModelRef {
            provider_id: prov.id.clone(),
            model: main_model.to_string(),
        },
    );
    if let Some(rm) = reasoner_model {
        roles.insert(
            ModelRole::Reasoner,
            ModelRef {
                provider_id: prov.id.clone(),
                model: rm.to_string(),
            },
        );
    }
    if with_vision {
        roles.insert(
            ModelRole::Vision,
            ModelRef {
                provider_id: prov.id.clone(),
                model: main_model.to_string(),
            },
        );
    }
    set_settings(
        &conn,
        &AppSettings {
            ui_lang: "en-US".to_string(),
            output_lang: None,
            theme: Theme::Light,
            roles,
            pandoc_path: None,
            typst_path: None,
            onboarding_completed: false,
            ..AppSettings::default()
        },
    )
    .unwrap();
    prov.id
}

struct SequenceOpenAiResponder {
    calls: Arc<AtomicUsize>,
    bodies: Vec<(u16, String)>,
}

impl Respond for SequenceOpenAiResponder {
    fn respond(&self, _req: &Request) -> ResponseTemplate {
        let idx = self.calls.fetch_add(1, Ordering::SeqCst);
        let (status, body) = self
            .bodies
            .get(idx)
            .unwrap_or_else(|| self.bodies.last().unwrap());
        ResponseTemplate::new(*status).set_body_string(body.clone())
    }
}

fn chat_ok_json(content: &str, pt: u64, ct: u64) -> String {
    serde_json::json!({
        "choices": [{"message": {"content": content}}],
        "usage": {"prompt_tokens": pt, "completion_tokens": ct}
    })
    .to_string()
}

// ===========================================================================
// M2-03: M2 DB Schema (`0003_m2.sql`, UUIDv7, soft delete) — 5 T1 + 5 T2
// ===========================================================================

#[test]
fn t1_m2_03_1_all_eight_m2_tables_and_llm_usage_columns_exist() {
    let (_dir, state) = setup_m2b_state();
    let conn = state.db.lock().unwrap();

    let version: i32 = conn.query_row("PRAGMA user_version;", [], |r| r.get(0)).unwrap();
    assert!(version >= 3);

    for table in [
        "knowledge_point",
        "knowledge_point_chunk",
        "knowledge_point_prereq",
        "skill",
        "task",
        "task_step",
        "artifact",
        "artifact_section",
    ] {
        let exists: i32 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
                [table],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(exists, 1, "missing table {table}");
    }

    let mut stmt = conn.prepare("PRAGMA table_info(llm_usage)").unwrap();
    let cols: Vec<String> = stmt
        .query_map([], |r| r.get(1))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert!(cols.contains(&"task_id".to_string()));
    assert!(cols.contains(&"task_step_id".to_string()));
}

#[test]
fn t1_m2_03_2_uuidv7_pks_and_timestamps_on_m2_entities() {
    let (_dir, state) = setup_m2b_state();
    let conn = state.db.lock().unwrap();
    let seeded = seed_material_with_chapters(&conn, 1, 100);
    let now = now_millis();

    let kp_id = Uuid::now_v7().to_string();
    let task_id = Uuid::now_v7().to_string();
    let art_id = Uuid::now_v7().to_string();

    conn.execute(
        "INSERT INTO knowledge_point (id, course_id, material_id, section_id, title, summary, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, 'Limits', 'Epsilon-delta', ?5, ?5)",
        params![kp_id, seeded.course.id, seeded.material_id, seeded.section_ids[0], now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO task (id, kind, skill_id, scope_kind, scope_id, title, status, created_at, updated_at)
         VALUES (?1, 'skill', 'ks.learn.lecture-notes', 'material', ?2, 'Notes', 'queued', ?3, ?3)",
        params![task_id, seeded.material_id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO artifact (id, course_id, material_id, task_id, skill_id, stage, output_type, title, content_md, out_lang, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, 'ks.learn.lecture-notes', 'learn', 'document', 'Notes', '# Hi', 'en-US', ?5, ?5)",
        params![art_id, seeded.course.id, seeded.material_id, task_id, now],
    )
    .unwrap();

    for raw in [&kp_id, &task_id, &art_id] {
        let parsed = Uuid::parse_str(raw).unwrap();
        assert_eq!(parsed.get_version_num(), 7);
    }

    let skills = skill_list(&conn).unwrap();
    assert!(!skills.is_empty());
}

#[test]
fn t1_m2_03_3_foreign_key_cascades_and_artifact_section_links() {
    let (_dir, state) = setup_m2b_state();
    let conn = state.db.lock().unwrap();
    let seeded = seed_material_with_chapters(&conn, 1, 100);
    let now = now_millis();

    let kp_id = Uuid::now_v7().to_string();
    conn.execute(
        "INSERT INTO knowledge_point (id, course_id, material_id, section_id, title, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, 'Eigenvalue', ?5, ?5)",
        params![kp_id, seeded.course.id, seeded.material_id, seeded.section_ids[0], now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO knowledge_point_chunk (kp_id, chunk_id, relevance) VALUES (?1, ?2, 0.9)",
        params![kp_id, seeded.chunk_ids[0]],
    )
    .unwrap();

    let art_id = Uuid::now_v7().to_string();
    conn.execute(
        "INSERT INTO artifact (id, course_id, material_id, skill_id, stage, output_type, title, content_md, out_lang, created_at, updated_at)
         VALUES (?1, ?2, ?3, 'ks.learn.lecture-notes', 'learn', 'document', 'Doc', '# Body', 'en-US', ?4, ?4)",
        params![art_id, seeded.course.id, seeded.material_id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO artifact_section (artifact_id, section_id, ord) VALUES (?1, ?2, 0)",
        params![art_id, seeded.section_ids[0]],
    )
    .unwrap();

    conn.execute("DELETE FROM material WHERE id = ?1", [&seeded.material_id])
        .unwrap();

    let kp_chunk_cnt: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM knowledge_point_chunk WHERE kp_id = ?1",
            [&kp_id],
            |r| r.get(0),
        )
        .unwrap();
    let art_sec_cnt: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM artifact_section WHERE artifact_id = ?1",
            [&art_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(kp_chunk_cnt, 0);
    assert_eq!(art_sec_cnt, 0);
}

#[test]
fn t1_m2_03_4_soft_delete_preserves_row_and_excludes_from_queries() {
    let (_dir, state) = setup_m2b_state();
    let conn = state.db.lock().unwrap();
    let seeded = seed_material_with_chapters(&conn, 1, 100);
    let now = now_millis();

    let art_id = Uuid::now_v7().to_string();
    conn.execute(
        "INSERT INTO artifact (id, course_id, material_id, skill_id, stage, output_type, title, content_md, out_lang, created_at, updated_at)
         VALUES (?1, ?2, ?3, 'ks.learn.lecture-notes', 'learn', 'document', 'Visible', '# Doc', 'en-US', ?4, ?4)",
        params![art_id, seeded.course.id, seeded.material_id, now],
    )
    .unwrap();

    assert_eq!(artifacts_list(&conn, Some(&seeded.course.id), None, None, None).unwrap().len(), 1);
    artifact_delete(&conn, &art_id).unwrap();
    assert_eq!(artifacts_list(&conn, Some(&seeded.course.id), None, None, None).unwrap().len(), 0);

    let deleted_at: Option<i64> = conn
        .query_row("SELECT deleted_at FROM artifact WHERE id = ?1", [&art_id], |r| r.get(0))
        .unwrap();
    assert!(deleted_at.is_some());
}

#[test]
fn t1_m2_03_5_llm_usage_links_task_id_and_task_step_id() {
    let (_dir, state) = setup_m2b_state();
    let prov_id = configure_mock_roles(
        &state,
        ProviderKind::Deepseek,
        "https://api.deepseek.com",
        "deepseek-chat",
        None,
        false,
    );
    let conn = state.db.lock().unwrap();
    knowstar_lib::providers::record_usage_for_task(
        &conn,
        &prov_id,
        "deepseek-chat",
        ModelRole::Main,
        &knowstar_lib::llm::Usage {
            prompt_tokens: 900,
            completion_tokens: 300,
        },
        Some("task-m2-03"),
        Some("step-m2-03"),
    )
    .unwrap();

    let cnt: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM llm_usage WHERE task_id = 'task-m2-03' AND task_step_id = 'step-m2-03'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(cnt, 1);
}

#[test]
fn t2_m2_03_1_invalid_task_and_step_status_rejected_by_check_constraint() {
    let (_dir, state) = setup_m2b_state();
    let conn = state.db.lock().unwrap();
    let now = now_millis();

    let err_task = conn.execute(
        "INSERT INTO task (id, kind, scope_kind, scope_id, status, created_at, updated_at)
         VALUES ('t-bad', 'skill', 'course', 'c1', 'bogus_status', ?1, ?1)",
        [now],
    );
    assert!(err_task.is_err());

    conn.execute(
        "INSERT INTO task (id, kind, scope_kind, scope_id, status, created_at, updated_at)
         VALUES ('t-ok', 'skill', 'course', 'c1', 'queued', ?1, ?1)",
        [now],
    )
    .unwrap();
    let err_step = conn.execute(
        "INSERT INTO task_step (id, task_id, step_key, ord, title, step_kind, status, created_at, updated_at)
         VALUES ('s-bad', 't-ok', 'k1', 0, 'Step', 'llm', 'bogus_step', ?1, ?1)",
        [now],
    );
    assert!(err_step.is_err());
}

#[test]
fn t2_m2_03_2_self_referential_kp_prereq_rejected_by_check() {
    let (_dir, state) = setup_m2b_state();
    let conn = state.db.lock().unwrap();
    let seeded = seed_material_with_chapters(&conn, 1, 100);
    let now = now_millis();
    let kp_id = Uuid::now_v7().to_string();

    conn.execute(
        "INSERT INTO knowledge_point (id, course_id, title, created_at, updated_at)
         VALUES (?1, ?2, 'SelfKP', ?3, ?3)",
        params![kp_id, seeded.course.id, now],
    )
    .unwrap();
    let err = conn.execute(
        "INSERT INTO knowledge_point_prereq (kp_id, prereq_kp_id) VALUES (?1, ?1)",
        [&kp_id],
    );
    assert!(err.is_err());
}

#[test]
fn t2_m2_03_3_duplicate_task_step_key_within_task_rejected() {
    let (_dir, state) = setup_m2b_state();
    let conn = state.db.lock().unwrap();
    let now = now_millis();

    conn.execute(
        "INSERT INTO task (id, kind, scope_kind, scope_id, status, created_at, updated_at)
         VALUES ('t-dup', 'skill', 'course', 'c1', 'running', ?1, ?1)",
        [now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO task_step (id, task_id, step_key, ord, title, step_kind, status, created_at, updated_at)
         VALUES ('s1', 't-dup', 'chapters:0:draft', 0, 'Ch1', 'llm', 'pending', ?1, ?1)",
        [now],
    )
    .unwrap();
    let err = conn.execute(
        "INSERT INTO task_step (id, task_id, step_key, ord, title, step_kind, status, created_at, updated_at)
         VALUES ('s2', 't-dup', 'chapters:0:draft', 1, 'Ch1 dup', 'llm', 'pending', ?1, ?1)",
        [now],
    );
    assert!(err.is_err());
}

#[test]
fn t2_m2_03_4_soft_deleted_artifact_and_kp_excluded_from_list_and_get() {
    let (_dir, state) = setup_m2b_state();
    let conn = state.db.lock().unwrap();
    let seeded = seed_material_with_chapters(&conn, 1, 100);
    let now = now_millis();

    let art_id = Uuid::now_v7().to_string();
    conn.execute(
        "INSERT INTO artifact (id, course_id, material_id, skill_id, stage, output_type, title, content_md, out_lang, deleted_at, created_at, updated_at)
         VALUES (?1, ?2, ?3, 'ks.learn.lecture-notes', 'learn', 'document', 'Gone', '# Gone', 'en-US', ?4, ?4, ?4)",
        params![art_id, seeded.course.id, seeded.material_id, now],
    )
    .unwrap();
    let kp_id = Uuid::now_v7().to_string();
    conn.execute(
        "INSERT INTO knowledge_point (id, course_id, material_id, title, deleted_at, created_at, updated_at)
         VALUES (?1, ?2, ?3, 'GoneKP', ?4, ?4, ?4)",
        params![kp_id, seeded.course.id, seeded.material_id, now],
    )
    .unwrap();

    assert_eq!(
        artifact_get(&conn, &art_id).unwrap_err().code,
        "artifact_not_found"
    );
    assert_eq!(
        artifact_delete(&conn, &art_id).unwrap_err().code,
        "artifact_not_found"
    );
    assert!(
        knowledge_points_list(&conn, Some(&seeded.course.id), None)
            .unwrap()
            .is_empty()
    );

    let del_task_id = Uuid::now_v7().to_string();
    conn.execute(
        "INSERT INTO task (id, kind, skill_id, scope_kind, scope_id, title, status, deleted_at, created_at, updated_at)
         VALUES (?1, 'skill', 'ks.learn.lecture-notes', 'course', ?2, 'Deleted Task', 'paused', ?3, ?3, ?3)",
        params![del_task_id, seeded.course.id, now],
    )
    .unwrap();
    assert!(
        task_list(&conn, None, None)
            .unwrap()
            .iter()
            .all(|t| t.id != del_task_id)
    );
    assert_eq!(
        task_get(&conn, &del_task_id).unwrap_err().code,
        "task_not_found"
    );

    let del_skill_id = Uuid::now_v7().to_string();
    let dummy_yaml = "id: ks.test.softdel\nversion: '1.0.0'\nname:\n  zh-CN: 删除\n  en-US: Deleted\ndescription:\n  zh-CN: 已删除\n  en-US: Deleted\nstage: learn\nscope: [material]\nsteps:\n  - id: s1\n    use: retrieve\noutput:\n  type: document\n  from: '{{ s1.output }}'\n";
    conn.execute(
        "INSERT INTO skill (id, slug, version, source, stage, scope_json, name_json, description_json, definition_yaml, enabled, deleted_at, created_at, updated_at)
         VALUES (?1, 'ks.test.softdel', '1.0.0', 'user', 'learn', '[\"material\"]', '{}', '{}', ?2, 1, ?3, ?3, ?3)",
        params![del_skill_id, dummy_yaml, now],
    )
    .unwrap();
    assert!(
        skill_list(&conn)
            .unwrap()
            .iter()
            .all(|s| s.id != "ks.test.softdel")
    );
    assert_eq!(
        get_skill_bundle(&conn, "ks.test.softdel").unwrap_err().code,
        "skill_not_found"
    );
}

#[test]
fn t2_m2_03_5_missing_course_fk_on_knowledge_point_rejected() {
    let (_dir, state) = setup_m2b_state();
    let conn = state.db.lock().unwrap();
    let now = now_millis();
    let err = conn.execute(
        "INSERT INTO knowledge_point (id, course_id, title, created_at, updated_at)
         VALUES ('kp-orphan', 'nonexistent-course', 'Orphan', ?1, ?1)",
        [now],
    );
    assert!(err.is_err());
}

// ===========================================================================
// M2-04: `skill.yaml` Loader & `minijinja` Templates — 5 T1 + 5 T2
// ===========================================================================

#[test]
fn t1_m2_04_1_seed_builtin_skills_and_skill_list() {
    let (_dir, state) = setup_m2b_state();
    let conn = state.db.lock().unwrap();
    let list = skill_list(&conn).unwrap();
    let ids: Vec<&str> = list.iter().map(|s| s.id.as_str()).collect();
    assert!(ids.contains(&"ks.learn.extract-kp"));
    assert!(ids.contains(&"ks.learn.lecture-notes"));
    for s in &list {
        assert!(s.name.contains_key("zh-CN") && s.name.contains_key("en-US"));
        assert!(s.description.contains_key("zh-CN") && s.description.contains_key("en-US"));
    }
}

#[test]
fn t1_m2_04_2_parse_and_validate_custom_skill_yaml() {
    let yaml = r#"
id: ks.custom.summary
version: "1.0.0"
name:
  zh-CN: 自定义总结
  en-US: Custom Summary
description:
  zh-CN: 生成简洁总结
  en-US: Generate concise summary
stage: learn
scope:
  - material
  - course
params:
  out_lang:
    type: lang
    default: "@ui"
steps:
  - id: ctx
    use: retrieve
    with:
      top_k: 12
  - id: gen
    use: llm
    role: main
    prompt: "prompts/sum.{{ out_lang }}.md.j2"
output:
  type: document
  from: "{{ gen.output }}"
"#;
    let def = parse_and_validate_skill_yaml(yaml).unwrap();
    assert_eq!(def.id, "ks.custom.summary");
    assert_eq!(def.steps.len(), 2);
    assert_eq!(def.steps[0].step_use, StepKind::Retrieve);
    assert_eq!(def.steps[1].step_use, StepKind::Llm);
}

#[test]
fn t1_m2_04_3_minijinja_renders_shared_detail_partials_brief_standard_deep() {
    let (_dir, state) = setup_m2b_state();
    let conn = state.db.lock().unwrap();
    let bundle = get_skill_bundle(&conn, "ks.learn.lecture-notes").unwrap();
    let env = build_jinja_env(&bundle.templates).unwrap();

    for lang in ["en-US", "zh-CN"] {
        let mut rendered = HashMap::new();
        for tier in ["brief", "standard", "deep"] {
            let ctx = serde_json::json!({
                "out_lang": lang,
                "detail": tier,
                "custom_prompt": "",
                "item": { "title": "Chapter 1", "pageStart": 1, "pageEnd": 20 },
                "ctx": { "output": { "formattedContext": "[chunk:c1|p.1] Limit definition." } }
            });
            let out = render_named_template(&env, &format!("prompts/lecture.{lang}.md.j2"), &ctx)
                .unwrap();
            assert!(!out.trim().is_empty());
            rendered.insert(tier, out);
        }
        assert_ne!(rendered["brief"], rendered["standard"]);
        assert_ne!(rendered["standard"], rendered["deep"]);
    }
}

#[test]
fn t1_m2_04_4_out_lang_resolution_param_settings_and_ui_fallback() {
    let mut settings = AppSettings {
        ui_lang: "zh-CN".to_string(),
        output_lang: None,
        ..AppSettings::default()
    };
    assert_eq!(resolve_out_lang(None, &settings).unwrap(), "zh-CN");
    assert_eq!(resolve_out_lang(Some("@ui"), &settings).unwrap(), "zh-CN");
    settings.output_lang = Some("en-US".to_string());
    assert_eq!(resolve_out_lang(Some("@ui"), &settings).unwrap(), "en-US");
    assert_eq!(resolve_out_lang(Some("zh-CN"), &settings).unwrap(), "zh-CN");
}

#[test]
fn t1_m2_04_5_custom_prompt_and_stable_prefix_ordering_in_lecture_template() {
    let (_dir, state) = setup_m2b_state();
    let conn = state.db.lock().unwrap();
    let bundle = get_skill_bundle(&conn, "ks.learn.lecture-notes").unwrap();
    let env = build_jinja_env(&bundle.templates).unwrap();

    let ctx_a = serde_json::json!({
        "out_lang": "en-US",
        "detail": "standard",
        "custom_prompt": "Focus on proofs",
        "item": { "title": "Chapter 1", "pageStart": 1, "pageEnd": 10 },
        "ctx": { "output": { "formattedContext": "Context Alpha" } }
    });
    let ctx_b = serde_json::json!({
        "out_lang": "en-US",
        "detail": "standard",
        "custom_prompt": "Focus on examples",
        "item": { "title": "Chapter 1", "pageStart": 1, "pageEnd": 10 },
        "ctx": { "output": { "formattedContext": "Context Beta" } }
    });
    let out_a = render_named_template(&env, "prompts/lecture.en-US.md.j2", &ctx_a).unwrap();
    let out_b = render_named_template(&env, "prompts/lecture.en-US.md.j2", &ctx_b).unwrap();
    assert!(out_a.contains("Focus on proofs"));
    assert!(out_a.find("<!-- SYSTEM -->").unwrap() < out_a.find("<!-- USER -->").unwrap());
    // Stable prefix before <!-- USER --> matches across calls for prompt cache hits
    let sys_a = out_a.split("<!-- USER -->").next().unwrap();
    let sys_b = out_b.split("<!-- USER -->").next().unwrap();
    assert_eq!(sys_a, sys_b);
}

#[test]
fn t2_m2_04_1_invalid_yaml_syntax_returns_skill_invalid() {
    let err = parse_and_validate_skill_yaml(":::not: [valid yaml").unwrap_err();
    assert_eq!(err.code, "skill_invalid");
}

#[test]
fn t2_m2_04_2_missing_bilingual_name_or_empty_steps_rejected() {
    let missing_en = r#"
id: ks.bad
version: "1.0.0"
name: { zh-CN: 仅中文 }
description: { zh-CN: a, en-US: b }
stage: learn
scope: [course]
steps: []
output: { type: document, from: "{{ x }}" }
"#;
    assert_eq!(
        parse_and_validate_skill_yaml(missing_en).unwrap_err().code,
        "skill_invalid"
    );
}

#[test]
fn t2_m2_04_3_unsupported_out_lang_rejected_with_invalid_input() {
    let settings = AppSettings::default();
    let err = resolve_out_lang(Some("fr-FR"), &settings).unwrap_err();
    assert_eq!(err.code, "invalid_input");
}

#[test]
fn t2_m2_04_4_missing_template_name_returns_skill_invalid() {
    let env = build_jinja_env(&HashMap::new()).unwrap();
    let err = render_named_template(&env, "prompts/does_not_exist.md.j2", &serde_json::json!({}))
        .unwrap_err();
    assert_eq!(err.code, "skill_invalid");
}

#[test]
fn t2_m2_04_5_disabled_or_unknown_skill_bundle_rejected() {
    let (_dir, state) = setup_m2b_state();
    let conn = state.db.lock().unwrap();
    assert_eq!(
        get_skill_bundle(&conn, "ks.unknown.skill").unwrap_err().code,
        "skill_not_found"
    );
    conn.execute(
        "UPDATE skill SET enabled = 0 WHERE slug = 'ks.learn.extract-kp'",
        [],
    )
    .unwrap();
    assert_eq!(
        get_skill_bundle(&conn, "ks.learn.extract-kp").unwrap_err().code,
        "skill_invalid"
    );
}

// ===========================================================================
// M2-05: Skill Step Executor & `when` Conditions — 5 T1 + 5 T2
// ===========================================================================

#[tokio::test]
async fn t1_m2_05_1_execute_retrieve_and_llm_steps_with_wiremock() {
    let (_dir, state) = setup_m2b_state();
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_string(chat_ok_json(
            "Generated step note",
            20,
            10,
        )))
        .expect(1)
        .mount(&server)
        .await;

    configure_mock_roles(
        &state,
        ProviderKind::OpenaiCompatible,
        &server.uri(),
        "gpt-4o-mini",
        None,
        false,
    );
    let seeded = {
        let conn = state.db.lock().unwrap();
        seed_material_with_chapters(&conn, 1, 150)
    };
    let scope = {
        let conn = state.db.lock().unwrap();
        resolve_scope_context(&conn, "material", &seeded.material_id, None).unwrap()
    };

    let retrieve_step = SkillStepDef {
        id: "ctx".to_string(),
        step_use: StepKind::Retrieve,
        role: None,
        prompt: None,
        when: None,
        with: serde_json::json!({ "top_k": 10 }),
        output: None,
        over: None,
        steps: vec![],
    };
    let mut templates = HashMap::new();
    templates.insert(
        "prompts/s.en-US.md.j2".to_string(),
        "<!-- SYSTEM -->You teach.\n<!-- USER -->Context:\n{{ ctx.output.formattedContext }}".to_string(),
    );
    let env = build_jinja_env(&templates).unwrap();
    let base_ctx = serde_json::json!({ "out_lang": "en-US" });
    let ret = execute_retrieve_step(&state, &scope, &retrieve_step, None, &env, &base_ctx)
        .await
        .unwrap();
    assert!(ret["formattedContext"].as_str().unwrap().contains("KS_CH01_CONTENT"));

    let llm_step = SkillStepDef {
        id: "draft".to_string(),
        step_use: StepKind::Llm,
        role: Some("main".to_string()),
        prompt: Some("prompts/s.{{ out_lang }}.md.j2".to_string()),
        when: None,
        with: serde_json::json!({}),
        output: Some(SkillStepOutput {
            format: "text".to_string(),
            schema: None,
        }),
        over: None,
        steps: vec![],
    };
    let ctx2 = serde_json::json!({ "out_lang": "en-US", "ctx": { "output": ret } });
    let (out, usage, _) = execute_llm_step(
        &state,
        "task-exec-1",
        "step-exec-1",
        &llm_step,
        &env,
        &ctx2,
        &CancellationToken::new(),
    )
    .await
    .unwrap();
    assert_eq!(out["text"], "Generated step note");
    assert_eq!(usage.prompt_tokens, 20);
}

#[tokio::test]
async fn t1_m2_05_2_execute_map_and_reduce_steps_across_multiple_sections() {
    let (_dir, state) = setup_m2b_state();
    let server = MockServer::start().await;
    let calls = Arc::new(AtomicUsize::new(0));
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(SequenceOpenAiResponder {
            calls: Arc::clone(&calls),
            bodies: vec![
                (200, chat_ok_json("# Section 1\nBody 1", 10, 5)),
                (200, chat_ok_json("# Section 2\nBody 2", 10, 5)),
            ],
        })
        .expect(2)
        .mount(&server)
        .await;
    configure_mock_roles(
        &state,
        ProviderKind::OpenaiCompatible,
        &server.uri(),
        "gpt-4o",
        None,
        false,
    );
    let seeded = {
        let conn = state.db.lock().unwrap();
        seed_material_with_chapters(&conn, 2, 120)
    };
    let res = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.learn.lecture-notes".to_string(),
            scope_kind: "material".to_string(),
            scope_id: seeded.material_id.clone(),
            section_ids: None,
            detail: Some("brief".to_string()),
            out_lang: Some("en-US".to_string()),
            custom_prompt: None,
            title: None,
        },
        Arc::new(|_| {}),
    )
    .await
    .unwrap();
    assert_eq!(res.status, TaskStatus::Completed);
    let conn = state.db.lock().unwrap();
    let art = artifact_get(&conn, res.artifact_id.as_deref().unwrap()).unwrap();
    assert!(art.content_md.contains("---"));
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[test]
fn t1_m2_05_3_execute_validate_step_with_knowledge_points_v1_schema() {
    let env = build_jinja_env(&HashMap::new()).unwrap();
    let step = SkillStepDef {
        id: "val".to_string(),
        step_use: StepKind::Validate,
        role: None,
        prompt: None,
        when: None,
        with: serde_json::json!({
            "from": "{{ merge.output }}",
            "schema": "knowledge_points_v1"
        }),
        output: None,
        over: None,
        steps: vec![],
    };
    let ctx = serde_json::json!({
        "merge": {
            "output": {
                "knowledgePoints": [
                    { "title": "Eigenvalues", "summary": "det(A-λI)=0", "difficulty": 3, "importance": 5, "chunkIds": ["c1"] }
                ]
            }
        }
    });
    let out = execute_validate_step(&step, &env, &ctx).unwrap();
    assert_eq!(out["knowledgePoints"][0]["title"], "Eigenvalues");
}

#[tokio::test]
async fn t1_m2_05_4_execute_render_and_vision_steps_with_multimodal_wiremock() {
    let (_dir, state) = setup_m2b_state();
    let materials_dir = state.data_dir.join("materials");
    std::fs::create_dir_all(&materials_dir).unwrap();
    let img_path = materials_dir.join("formula.png");
    std::fs::write(&img_path, b"\x89PNG\r\n\x1a\nMOCKPNG").unwrap();

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_string(chat_ok_json(
            "OCR/Vision equation: E=mc^2",
            25,
            8,
        )))
        .expect(1)
        .mount(&server)
        .await;
    configure_mock_roles(
        &state,
        ProviderKind::OpenaiCompatible,
        &server.uri(),
        "gpt-4o",
        None,
        true,
    );

    let env = build_jinja_env(&HashMap::new()).unwrap();
    let vis_step = SkillStepDef {
        id: "vis".to_string(),
        step_use: StepKind::Vision,
        role: Some("vision".to_string()),
        prompt: None,
        when: None,
        with: serde_json::json!({ "image_path": "{{ img }}" }),
        output: None,
        over: None,
        steps: vec![],
    };
    let ctx = serde_json::json!({ "img": img_path.to_string_lossy().to_string() });
    let (vis_out, _, _) = execute_vision_step(
        &state,
        "task-vis",
        "step-vis",
        &vis_step,
        &env,
        &ctx,
        &CancellationToken::new(),
    )
    .await
    .unwrap();
    assert_eq!(vis_out["text"], "OCR/Vision equation: E=mc^2");

    let render_step = SkillStepDef {
        id: "ren".to_string(),
        step_use: StepKind::Render,
        role: None,
        prompt: None,
        when: None,
        with: serde_json::json!({ "template": "## Vision Result\n{{ vis.output }}" }),
        output: None,
        over: None,
        steps: vec![],
    };
    let ren_ctx = serde_json::json!({ "vis": { "output": vis_out["text"] } });
    let ren_out = execute_render_step(&render_step, &env, &ren_ctx).unwrap();
    assert_eq!(ren_out["text"], "## Vision Result\nOCR/Vision equation: E=mc^2");
}

#[test]
fn t1_m2_05_5_when_condition_evaluates_true_vs_skips_false_branch() {
    let env = build_jinja_env(&HashMap::new()).unwrap();
    let deep_ctx = serde_json::json!({ "detail": "deep" });
    let brief_ctx = serde_json::json!({ "detail": "brief" });
    assert!(eval_when(&env, "{{ detail == 'deep' }}", &deep_ctx).unwrap());
    assert!(!eval_when(&env, "{{ detail == 'deep' }}", &brief_ctx).unwrap());
    assert!(eval_when(&env, "", &brief_ctx).unwrap());
}

#[test]
fn t2_m2_05_1_invalid_when_expression_returns_skill_invalid() {
    let env = build_jinja_env(&HashMap::new()).unwrap();
    let err = eval_when(&env, "{{ detail === }}", &serde_json::json!({})).unwrap_err();
    assert_eq!(err.code, "skill_invalid");
}

#[test]
fn t2_m2_05_2_validate_step_rejects_bad_schema_with_json_invalid() {
    let env = build_jinja_env(&HashMap::new()).unwrap();
    let step = SkillStepDef {
        id: "val".to_string(),
        step_use: StepKind::Validate,
        role: None,
        prompt: None,
        when: None,
        with: serde_json::json!({
            "from": "{{ raw }}",
            "schema": "knowledge_points_v1"
        }),
        output: None,
        over: None,
        steps: vec![],
    };
    let bad_ctx = serde_json::json!({
        "raw": "{\"knowledgePoints\":[{\"title\":\"\",\"difficulty\":9,\"importance\":1}]}"
    });
    assert_eq!(
        execute_validate_step(&step, &env, &bad_ctx).unwrap_err().code,
        "json_invalid"
    );
}

#[tokio::test]
async fn t2_m2_05_3_vision_step_missing_image_file_returns_file_not_found() {
    let (_dir, state) = setup_m2b_state();
    configure_mock_roles(
        &state,
        ProviderKind::OpenaiCompatible,
        "http://127.0.0.1:9",
        "gpt-4o",
        None,
        true,
    );
    let env = build_jinja_env(&HashMap::new()).unwrap();
    let step = SkillStepDef {
        id: "vis".to_string(),
        step_use: StepKind::Vision,
        role: Some("vision".to_string()),
        prompt: None,
        when: None,
        with: serde_json::json!({ "image_path": "/nonexistent/missing.png" }),
        output: None,
        over: None,
        steps: vec![],
    };
    let err = execute_vision_step(
        &state,
        "t1",
        "s1",
        &step,
        &env,
        &serde_json::json!({}),
        &CancellationToken::new(),
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "file_not_found");
}

#[tokio::test]
async fn t2_m2_05_4_llm_step_http_500_propagates_step_failure() {
    let (_dir, state) = setup_m2b_state();
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(500).set_body_string("internal error"))
        .mount(&server)
        .await;
    configure_mock_roles(
        &state,
        ProviderKind::OpenaiCompatible,
        &server.uri(),
        "gpt-4o",
        None,
        false,
    );
    let seeded = {
        let conn = state.db.lock().unwrap();
        seed_material_with_chapters(&conn, 1, 100)
    };
    let err = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.learn.lecture-notes".to_string(),
            scope_kind: "material".to_string(),
            scope_id: seeded.material_id,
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
    assert_eq!(err.code, "http");
}

#[test]
fn t2_m2_05_5_render_step_missing_template_source_returns_skill_invalid() {
    let env = build_jinja_env(&HashMap::new()).unwrap();
    let step = SkillStepDef {
        id: "ren".to_string(),
        step_use: StepKind::Render,
        role: None,
        prompt: None,
        when: None,
        with: serde_json::json!({}),
        output: None,
        over: None,
        steps: vec![],
    };
    assert_eq!(
        execute_render_step(&step, &env, &serde_json::json!({}))
            .unwrap_err()
            .code,
        "skill_invalid"
    );
}

// ===========================================================================
// M2-06: Built-in M2 Skills (`extract-kp` & `lecture-notes`) — 5 T1 + 5 T2
// ===========================================================================

#[tokio::test]
async fn t1_m2_06_1_extract_kp_persists_kps_chunks_and_prereqs() {
    let (_dir, state) = setup_m2b_state();
    let seeded = {
        let conn = state.db.lock().unwrap();
        seed_material_with_chapters(&conn, 1, 180)
    };
    let server = MockServer::start().await;
    let kp_payload = serde_json::json!({
        "knowledgePoints": [
            {
                "title": "Determinant",
                "summary": "Matrix determinant",
                "difficulty": 2,
                "importance": 4,
                "tags": ["matrix"],
                "sectionId": seeded.section_ids[0],
                "chunkIds": [seeded.chunk_ids[0]],
                "prerequisites": []
            },
            {
                "title": "Eigenvalues",
                "summary": "det(A - lambda I) = 0",
                "difficulty": 4,
                "importance": 5,
                "tags": ["eigen"],
                "sectionId": seeded.section_ids[0],
                "chunkIds": [seeded.chunk_ids[0]],
                "prerequisites": ["Determinant"]
            }
        ]
    })
    .to_string();

    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_string(chat_ok_json(&kp_payload, 50, 40)))
        .expect(1)
        .mount(&server)
        .await;
    configure_mock_roles(
        &state,
        ProviderKind::OpenaiCompatible,
        &server.uri(),
        "gpt-4o",
        None,
        false,
    );

    let view = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.learn.extract-kp".to_string(),
            scope_kind: "material".to_string(),
            scope_id: seeded.material_id.clone(),
            section_ids: None,
            detail: None,
            out_lang: Some("en-US".to_string()),
            custom_prompt: None,
            title: None,
        },
        Arc::new(|_| {}),
    )
    .await
    .unwrap();
    assert_eq!(view.status, TaskStatus::Completed);

    let conn = state.db.lock().unwrap();
    let kps = knowledge_points_list(&conn, Some(&seeded.course.id), Some(&seeded.material_id)).unwrap();
    assert_eq!(kps.len(), 2);
    let eigen = kps.iter().find(|k| k.title == "Eigenvalues").unwrap();
    let det = kps.iter().find(|k| k.title == "Determinant").unwrap();
    assert!(eigen.chunk_ids.contains(&seeded.chunk_ids[0]));
    assert!(eigen.prereq_ids.contains(&det.id));
}

#[tokio::test]
async fn t1_m2_06_2_lecture_notes_brief_skips_reasoner_fact_check() {
    let (_dir, state) = setup_m2b_state();
    let seeded = {
        let conn = state.db.lock().unwrap();
        seed_material_with_chapters(&conn, 1, 140)
    };
    let server = MockServer::start().await;
    let note = format!("# Brief Notes\n\nKey theorem [[cite:{}|p.1]].", seeded.chunk_ids[0]);
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_string(chat_ok_json(&note, 30, 20)))
        .expect(1)
        .mount(&server)
        .await;
    configure_mock_roles(
        &state,
        ProviderKind::OpenaiCompatible,
        &server.uri(),
        "gpt-4o",
        Some("o3-reasoner"),
        false,
    );

    let view = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.learn.lecture-notes".to_string(),
            scope_kind: "material".to_string(),
            scope_id: seeded.material_id,
            section_ids: None,
            detail: Some("brief".to_string()),
            out_lang: Some("en-US".to_string()),
            custom_prompt: None,
            title: None,
        },
        Arc::new(|_| {}),
    )
    .await
    .unwrap();

    let conn = state.db.lock().unwrap();
    let detail = task_get(&conn, &view.id).unwrap();
    let check_step = detail
        .steps
        .iter()
        .find(|s| s.step_key.ends_with(":check"))
        .unwrap();
    assert_eq!(check_step.status, TaskStepStatus::Skipped);
}

#[tokio::test]
async fn t1_m2_06_3_lecture_notes_standard_runs_map_reduce_with_citations() {
    let (_dir, state) = setup_m2b_state();
    let seeded = {
        let conn = state.db.lock().unwrap();
        seed_material_with_chapters(&conn, 2, 160)
    };
    let server = MockServer::start().await;
    let calls = Arc::new(AtomicUsize::new(0));
    let n1 = format!("# Ch1\nFormula [[cite:{}|p.1]].", seeded.chunk_ids[0]);
    let n2 = format!("# Ch2\nTaylor [[cite:{}|p.21]].", seeded.chunk_ids[1]);
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(SequenceOpenAiResponder {
            calls: Arc::clone(&calls),
            bodies: vec![
                (200, chat_ok_json(&n1, 40, 30)),
                (200, chat_ok_json(&n2, 40, 30)),
            ],
        })
        .expect(2)
        .mount(&server)
        .await;
    configure_mock_roles(
        &state,
        ProviderKind::OpenaiCompatible,
        &server.uri(),
        "gpt-4o",
        None,
        false,
    );

    let view = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.learn.lecture-notes".to_string(),
            scope_kind: "material".to_string(),
            scope_id: seeded.material_id,
            section_ids: None,
            detail: Some("standard".to_string()),
            out_lang: Some("en-US".to_string()),
            custom_prompt: None,
            title: None,
        },
        Arc::new(|_| {}),
    )
    .await
    .unwrap();
    assert_eq!(view.status, TaskStatus::Completed);

    let conn = state.db.lock().unwrap();
    let art = artifact_get(&conn, view.artifact_id.as_deref().unwrap()).unwrap();
    assert_eq!(art.summary.detail_tier.as_deref(), Some("standard"));
    assert_eq!(art.citations.len(), 2);
    assert_eq!(art.citations[&seeded.chunk_ids[1]].page_start, 21);
}

#[tokio::test]
async fn t1_m2_06_4_lecture_notes_deep_runs_reasoner_fact_check_step() {
    let (_dir, state) = setup_m2b_state();
    let seeded = {
        let conn = state.db.lock().unwrap();
        seed_material_with_chapters(&conn, 1, 200)
    };
    let server = MockServer::start().await;
    let calls = Arc::new(AtomicUsize::new(0));
    let draft = format!("# Draft\nClaim [[cite:{}|p.1]].", seeded.chunk_ids[0]);
    let verified = format!("# Verified Deep Notes\nProof [[cite:{}|p.1]].", seeded.chunk_ids[0]);
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(SequenceOpenAiResponder {
            calls: Arc::clone(&calls),
            bodies: vec![
                (200, chat_ok_json(&draft, 60, 50)),
                (200, chat_ok_json(&verified, 80, 70)),
            ],
        })
        .expect(2)
        .mount(&server)
        .await;
    configure_mock_roles(
        &state,
        ProviderKind::OpenaiCompatible,
        &server.uri(),
        "gpt-4o",
        Some("deepseek-reasoner"),
        false,
    );

    let view = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.learn.lecture-notes".to_string(),
            scope_kind: "material".to_string(),
            scope_id: seeded.material_id,
            section_ids: None,
            detail: Some("deep".to_string()),
            out_lang: Some("en-US".to_string()),
            custom_prompt: None,
            title: None,
        },
        Arc::new(|_| {}),
    )
    .await
    .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 2);

    let conn = state.db.lock().unwrap();
    let detail = task_get(&conn, &view.id).unwrap();
    let check_step = detail
        .steps
        .iter()
        .find(|s| s.step_key.ends_with(":check"))
        .unwrap();
    assert_eq!(check_step.status, TaskStepStatus::Completed);
    let art = artifact_get(&conn, view.artifact_id.as_deref().unwrap()).unwrap();
    assert!(art.content_md.contains("Verified Deep Notes"));
}

#[tokio::test]
async fn t1_m2_06_5_lecture_notes_en_us_and_zh_cn_out_lang_and_artifact_get() {
    let (_dir, state) = setup_m2b_state();
    let seeded = {
        let conn = state.db.lock().unwrap();
        seed_material_with_chapters(&conn, 1, 120)
    };
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_string(chat_ok_json(
            "# 第一章讲义\n核心推导见 [[cite:missing|p.1]]。",
            25,
            15,
        )))
        .mount(&server)
        .await;
    configure_mock_roles(
        &state,
        ProviderKind::OpenaiCompatible,
        &server.uri(),
        "gpt-4o",
        None,
        false,
    );

    let view = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.learn.lecture-notes".to_string(),
            scope_kind: "material".to_string(),
            scope_id: seeded.material_id,
            section_ids: None,
            detail: Some("brief".to_string()),
            out_lang: Some("zh-CN".to_string()),
            custom_prompt: None,
            title: Some("中文讲义".to_string()),
        },
        Arc::new(|_| {}),
    )
    .await
    .unwrap();

    let conn = state.db.lock().unwrap();
    let art = artifact_get(&conn, view.artifact_id.as_deref().unwrap()).unwrap();
    assert_eq!(art.summary.out_lang, "zh-CN");
    assert_eq!(art.summary.title, "中文讲义");
}

#[tokio::test]
async fn t2_m2_06_1_empty_material_without_chunks_fails_cleanly() {
    let (_dir, state) = setup_m2b_state();
    let (course_id, mat_id) = {
        let conn = state.db.lock().unwrap();
        let c = course_create(&conn, "EmptyCourse", None).unwrap();
        let now = now_millis();
        let mid = Uuid::now_v7().to_string();
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, warnings_json, created_at, updated_at)
             VALUES (?1, ?2, 'pdf', 'Empty.pdf', '/tmp/e.pdf', 'sha', 0, 'pending', '[]', ?3, ?3)",
            params![mid, c.id, now],
        )
        .unwrap();
        (c.id, mid)
    };
    configure_mock_roles(
        &state,
        ProviderKind::OpenaiCompatible,
        "http://127.0.0.1:9",
        "gpt-4o",
        None,
        false,
    );
    let err = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.learn.lecture-notes".to_string(),
            scope_kind: "material".to_string(),
            scope_id: mat_id,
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
    assert_eq!(err.code, "invalid_input");
    let err_course = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.learn.lecture-notes".to_string(),
            scope_kind: "course".to_string(),
            scope_id: course_id.clone(),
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
    assert_eq!(err_course.code, "invalid_input");
    let conn = state.db.lock().unwrap();
    assert!(artifacts_list(&conn, Some(&course_id), None, None, None).unwrap().is_empty());
}

#[tokio::test]
async fn t2_m2_06_2_extract_kp_malformed_json_triggers_repair_and_validates() {
    let (_dir, state) = setup_m2b_state();
    let seeded = {
        let conn = state.db.lock().unwrap();
        seed_material_with_chapters(&conn, 1, 100)
    };
    let server = MockServer::start().await;
    let calls = Arc::new(AtomicUsize::new(0));
    let repaired = serde_json::json!({
        "knowledgePoints": [{
            "title": "Repaired KP",
            "summary": "Valid after repair",
            "difficulty": 3,
            "importance": 3,
            "chunkIds": [seeded.chunk_ids[0]]
        }]
    })
    .to_string();
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(SequenceOpenAiResponder {
            calls: Arc::clone(&calls),
            bodies: vec![
                (200, chat_ok_json("{broken json", 10, 4)),
                (200, chat_ok_json(&repaired, 20, 15)),
            ],
        })
        .expect(2)
        .mount(&server)
        .await;
    configure_mock_roles(
        &state,
        ProviderKind::OpenaiCompatible,
        &server.uri(),
        "gpt-4o",
        None,
        false,
    );

    let view = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.learn.extract-kp".to_string(),
            scope_kind: "material".to_string(),
            scope_id: seeded.material_id.clone(),
            section_ids: None,
            detail: None,
            out_lang: Some("en-US".to_string()),
            custom_prompt: None,
            title: None,
        },
        Arc::new(|_| {}),
    )
    .await
    .unwrap();
    assert_eq!(view.status, TaskStatus::Completed);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn t2_m2_06_3_invalid_detail_tier_rejected_with_invalid_input() {
    let (_dir, state) = setup_m2b_state();
    let seeded = {
        let conn = state.db.lock().unwrap();
        seed_material_with_chapters(&conn, 1, 100)
    };
    configure_mock_roles(
        &state,
        ProviderKind::OpenaiCompatible,
        "http://127.0.0.1:9",
        "gpt-4o",
        None,
        false,
    );
    let err = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.learn.lecture-notes".to_string(),
            scope_kind: "material".to_string(),
            scope_id: seeded.material_id,
            section_ids: None,
            detail: Some("ultra-mega".to_string()),
            out_lang: Some("en-US".to_string()),
            custom_prompt: None,
            title: None,
        },
        Arc::new(|_| {}),
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "invalid_input");
}

#[tokio::test]
async fn t2_m2_06_4_lecture_notes_without_citations_still_persists_valid_artifact() {
    let (_dir, state) = setup_m2b_state();
    let seeded = {
        let conn = state.db.lock().unwrap();
        seed_material_with_chapters(&conn, 1, 100)
    };
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_string(chat_ok_json(
            "# Plain Notes\nNo explicit cite tags here.",
            15,
            10,
        )))
        .mount(&server)
        .await;
    configure_mock_roles(
        &state,
        ProviderKind::OpenaiCompatible,
        &server.uri(),
        "gpt-4o",
        None,
        false,
    );

    let view = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.learn.lecture-notes".to_string(),
            scope_kind: "material".to_string(),
            scope_id: seeded.material_id,
            section_ids: None,
            detail: Some("brief".to_string()),
            out_lang: Some("en-US".to_string()),
            custom_prompt: None,
            title: None,
        },
        Arc::new(|_| {}),
    )
    .await
    .unwrap();
    let conn = state.db.lock().unwrap();
    let art = artifact_get(&conn, view.artifact_id.as_deref().unwrap()).unwrap();
    assert!(art.citations.is_empty());
    assert!(art.content_md.contains("Plain Notes"));
}

#[tokio::test]
async fn t2_m2_06_5_unsupported_scope_or_missing_section_ids_rejected() {
    let (_dir, state) = setup_m2b_state();
    let seeded = {
        let conn = state.db.lock().unwrap();
        seed_material_with_chapters(&conn, 1, 100)
    };
    configure_mock_roles(
        &state,
        ProviderKind::OpenaiCompatible,
        "http://127.0.0.1:9",
        "gpt-4o",
        None,
        false,
    );

    let err_scope = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.learn.lecture-notes".to_string(),
            scope_kind: "universe".to_string(),
            scope_id: seeded.material_id.clone(),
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
    assert_eq!(err_scope.code, "invalid_input");

    let err_sec = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.learn.lecture-notes".to_string(),
            scope_kind: "material".to_string(),
            scope_id: seeded.material_id,
            section_ids: Some(vec!["missing-section-uuid".to_string()]),
            detail: Some("brief".to_string()),
            out_lang: Some("en-US".to_string()),
            custom_prompt: None,
            title: None,
        },
        Arc::new(|_| {}),
    )
    .await
    .unwrap_err();
    assert_eq!(err_sec.code, "invalid_input");
}

// ===========================================================================
// M2-07: Persistent Task Engine & Breakpoint Resume — 5 T1 + 5 T2
// ===========================================================================

#[tokio::test]
async fn t1_m2_07_1_task_checkpointing_persists_completed_steps_and_events() {
    let (_dir, state) = setup_m2b_state();
    let seeded = {
        let conn = state.db.lock().unwrap();
        seed_material_with_chapters(&conn, 2, 100)
    };
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_string(chat_ok_json("# Note", 10, 5)))
        .mount(&server)
        .await;
    configure_mock_roles(
        &state,
        ProviderKind::OpenaiCompatible,
        &server.uri(),
        "gpt-4o",
        None,
        false,
    );

    let events = Arc::new(Mutex::new(Vec::<TaskEvent>::new()));
    let events_c = Arc::clone(&events);
    let emit: TaskEmitter = Arc::new(move |ev| {
        events_c.lock().unwrap().push(ev);
    });

    let view = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.learn.lecture-notes".to_string(),
            scope_kind: "material".to_string(),
            scope_id: seeded.material_id.clone(),
            section_ids: None,
            detail: Some("brief".to_string()),
            out_lang: Some("en-US".to_string()),
            custom_prompt: None,
            title: None,
        },
        emit,
    )
    .await
    .unwrap();

    let evs = events.lock().unwrap();
    assert!(evs.iter().any(|e| matches!(e, TaskEvent::Started { .. })));
    assert!(evs.iter().any(|e| matches!(e, TaskEvent::StepCompleted { .. })));
    assert!(evs.iter().any(|e| matches!(e, TaskEvent::Completed { .. })));

    let conn = state.db.lock().unwrap();
    let listed = task_list(&conn, Some("material"), Some(&seeded.material_id)).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, view.id);
    assert_eq!(listed[0].progress_pct, 100.0);
}

#[test]
fn t1_m2_07_2_recover_interrupted_tasks_transitions_queued_running_to_paused() {
    let (_dir, state) = setup_m2b_state();
    let conn = state.db.lock().unwrap();
    let now = now_millis();

    for (tid, status) in [("t-run", "running"), ("t-queue", "queued"), ("t-done", "completed")] {
        conn.execute(
            "INSERT INTO task (id, kind, skill_id, scope_kind, scope_id, status, created_at, updated_at)
             VALUES (?1, 'skill', 'ks.learn.lecture-notes', 'material', 'm1', ?2, ?3, ?3)",
            params![tid, status, now],
        )
        .unwrap();
    }
    conn.execute(
        "INSERT INTO task_step (id, task_id, step_key, ord, title, step_kind, status, output_json, created_at, updated_at)
         VALUES ('s-done', 't-run', 'ch0:draft', 0, 'Ch1', 'llm', 'completed', '{\"text\":\"keep\"}', ?1, ?1),
                ('s-run', 't-run', 'ch1:draft', 1, 'Ch2', 'llm', 'running', NULL, ?1, ?1)",
        [now],
    )
    .unwrap();

    let recovered = recover_interrupted_tasks(&conn).unwrap();
    assert_eq!(recovered, 2);

    let t_run = task_get(&conn, "t-run").unwrap();
    assert_eq!(t_run.task.status, TaskStatus::Paused);
    assert_eq!(t_run.task.error_code.as_deref(), Some("task_interrupted"));
    assert_eq!(t_run.steps[0].status, TaskStepStatus::Completed);
    assert_eq!(t_run.steps[1].status, TaskStepStatus::Pending);

    let t_queue = task_get(&conn, "t-queue").unwrap();
    assert_eq!(t_queue.task.status, TaskStatus::Paused);
    assert_eq!(t_queue.task.error_code.as_deref(), Some("task_interrupted"));

    let t_done = task_get(&conn, "t-done").unwrap();
    assert_eq!(t_done.task.status, TaskStatus::Completed);
}

#[tokio::test]
async fn t1_m2_07_3_task_resume_skips_completed_steps_with_zero_duplicates() {
    let (_dir, state) = setup_m2b_state();
    let seeded = {
        let conn = state.db.lock().unwrap();
        seed_material_with_chapters(&conn, 3, 120)
    };
    let server = MockServer::start().await;
    let calls = Arc::new(AtomicUsize::new(0));
    // Fail on 2nd LLM call (chapter 2) -> chapters 1's retrieve+draft are already completed!
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(SequenceOpenAiResponder {
            calls: Arc::clone(&calls),
            bodies: vec![
                (200, chat_ok_json("# Chapter 1 Draft", 20, 10)),
                (500, "simulated crash".to_string()),
                (200, chat_ok_json("# Chapter 2 Draft", 20, 10)),
                (200, chat_ok_json("# Chapter 3 Draft", 20, 10)),
            ],
        })
        .mount(&server)
        .await;
    configure_mock_roles(
        &state,
        ProviderKind::OpenaiCompatible,
        &server.uri(),
        "gpt-4o",
        None,
        false,
    );

    let failed = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.learn.lecture-notes".to_string(),
            scope_kind: "material".to_string(),
            scope_id: seeded.material_id.clone(),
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
    assert_eq!(failed.code, "http");
    let calls_before = calls.load(Ordering::SeqCst);
    assert!((2..=3).contains(&calls_before));

    // Simulate task paused by interruption after resetting failed step to pending
    let (task_id, pre_completed_keys) = {
        let conn = state.db.lock().unwrap();
        let tid = task_list(&conn, Some("material"), Some(&seeded.material_id)).unwrap()[0]
            .id
            .clone();
        let pre_done: Vec<String> = task_get(&conn, &tid)
            .unwrap()
            .steps
            .into_iter()
            .filter(|s| s.status == TaskStepStatus::Completed)
            .map(|s| s.step_key)
            .collect();
        assert!(!pre_done.is_empty());
        conn.execute(
            "UPDATE task SET status = 'running' WHERE id = ?1",
            [&tid],
        )
        .unwrap();
        conn.execute(
            "UPDATE task_step SET status = 'running' WHERE task_id = ?1 AND status = 'failed'",
            [&tid],
        )
        .unwrap();
        assert_eq!(recover_interrupted_tasks(&conn).unwrap(), 1);
        (tid, pre_done)
    };

    let resumed = resume_task_to_completion(Arc::clone(&state), task_id.clone(), Arc::new(|_| {}))
        .await
        .unwrap();
    assert_eq!(resumed.status, TaskStatus::Completed);
    // Total calls = 3 completed chapters + 1 failed call = 4 (zero duplicate calls)
    assert_eq!(calls.load(Ordering::SeqCst), 4);
    let conn = state.db.lock().unwrap();
    let post_detail = task_get(&conn, &task_id).unwrap();
    for key in &pre_completed_keys {
        let st = post_detail.steps.iter().find(|s| &s.step_key == key).unwrap();
        assert_eq!(st.attempts, 1, "completed step {key} must not re-run");
    }
    let art = artifact_get(&conn, resumed.artifact_id.as_deref().unwrap()).unwrap();
    assert!(art.content_md.contains("Chapter 1 Draft"));
    assert!(art.content_md.contains("Chapter 2 Draft"));
    assert!(art.content_md.contains("Chapter 3 Draft"));
}

#[tokio::test]
async fn t1_m2_07_4_task_retry_failed_resets_failed_steps_and_completes() {
    let (_dir, state) = setup_m2b_state();
    let seeded = {
        let conn = state.db.lock().unwrap();
        seed_material_with_chapters(&conn, 2, 100)
    };
    let server = MockServer::start().await;
    let calls = Arc::new(AtomicUsize::new(0));
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(SequenceOpenAiResponder {
            calls: Arc::clone(&calls),
            bodies: vec![
                (200, chat_ok_json("# Ch1", 10, 5)),
                (500, "transient failure".to_string()),
                (200, chat_ok_json("# Ch2 recovered", 10, 5)),
            ],
        })
        .mount(&server)
        .await;
    configure_mock_roles(
        &state,
        ProviderKind::OpenaiCompatible,
        &server.uri(),
        "gpt-4o",
        None,
        false,
    );

    let _ = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.learn.lecture-notes".to_string(),
            scope_kind: "material".to_string(),
            scope_id: seeded.material_id.clone(),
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
        let conn = state.db.lock().unwrap();
        task_list(&conn, Some("material"), Some(&seeded.material_id)).unwrap()[0]
            .id
            .clone()
    };
    let retried = retry_failed_task_to_completion(Arc::clone(&state), tid, Arc::new(|_| {}))
        .await
        .unwrap();
    assert_eq!(retried.status, TaskStatus::Completed);
    assert_eq!(calls.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn t1_m2_07_5_task_cancel_aborts_running_task_and_emits_cancelled() {
    let (_dir, state) = setup_m2b_state();
    let seeded = {
        let conn = state.db.lock().unwrap();
        seed_material_with_chapters(&conn, 2, 100)
    };
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(Duration::from_secs(2))
                .set_body_string(chat_ok_json("# Slow", 10, 5)),
        )
        .mount(&server)
        .await;
    configure_mock_roles(
        &state,
        ProviderKind::OpenaiCompatible,
        &server.uri(),
        "gpt-4o",
        None,
        false,
    );

    let cancelled_seen = Arc::new(AtomicUsize::new(0));
    let cancelled_c = Arc::clone(&cancelled_seen);
    let emit: TaskEmitter = Arc::new(move |ev| {
        if matches!(ev, TaskEvent::Cancelled { .. }) {
            cancelled_c.fetch_add(1, Ordering::SeqCst);
        }
    });

    let started = start_skill_task_bg(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.learn.lecture-notes".to_string(),
            scope_kind: "material".to_string(),
            scope_id: seeded.material_id,
            section_ids: None,
            detail: Some("brief".to_string()),
            out_lang: Some("en-US".to_string()),
            custom_prompt: None,
            title: None,
        },
        Arc::clone(&emit),
    )
    .await
    .unwrap();

    tokio::time::sleep(Duration::from_millis(40)).await;
    let cancelled = cancel_task(&state, &started.id, &emit).unwrap();
    assert_eq!(cancelled.status, TaskStatus::Cancelled);
    assert!(cancelled_seen.load(Ordering::SeqCst) >= 1);
}

#[tokio::test]
async fn t2_m2_07_1_crash_mid_multi_chapter_textbook_resumes_remaining_chapters() {
    let (_dir, state) = setup_m2b_state();
    // 10 chapters simulating a 200-page textbook
    let seeded = {
        let conn = state.db.lock().unwrap();
        seed_material_with_chapters(&conn, 10, 200)
    };
    let server = MockServer::start().await;
    let calls = Arc::new(AtomicUsize::new(0));
    let mut responses = Vec::new();
    for i in 1..=6 {
        responses.push((200, chat_ok_json(&format!("# Chapter {i}"), 20, 10)));
    }
    responses.push((503, "mid-book crash on ch7".to_string()));
    for i in 7..=10 {
        responses.push((200, chat_ok_json(&format!("# Chapter {i}"), 20, 10)));
    }
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(SequenceOpenAiResponder {
            calls: Arc::clone(&calls),
            bodies: responses,
        })
        .mount(&server)
        .await;
    configure_mock_roles(
        &state,
        ProviderKind::OpenaiCompatible,
        &server.uri(),
        "gpt-4o",
        None,
        false,
    );

    let _ = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.learn.lecture-notes".to_string(),
            scope_kind: "material".to_string(),
            scope_id: seeded.material_id.clone(),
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
        let conn = state.db.lock().unwrap();
        task_list(&conn, Some("material"), Some(&seeded.material_id)).unwrap()[0]
            .id
            .clone()
    };
    let done = retry_failed_task_to_completion(Arc::clone(&state), tid, Arc::new(|_| {}))
        .await
        .unwrap();
    assert_eq!(done.status, TaskStatus::Completed);
    // Total calls = 6 success + 1 crash + 4 remaining = 11 (zero duplicate chapters!)
    assert_eq!(calls.load(Ordering::SeqCst), 11);
}

#[tokio::test]
async fn t2_m2_07_2_resume_on_completed_or_cancelled_task_returns_task_invalid_state() {
    let (_dir, state) = setup_m2b_state();
    {
        let conn = state.db.lock().unwrap();
        let now = now_millis();
        for (tid, st) in [("t-c", "completed"), ("t-x", "cancelled")] {
            conn.execute(
                "INSERT INTO task (id, kind, skill_id, scope_kind, scope_id, status, created_at, updated_at)
                 VALUES (?1, 'skill', 'ks.learn.lecture-notes', 'material', 'm1', ?2, ?3, ?3)",
                params![tid, st, now],
            )
            .unwrap();
        }
    }
    for tid in ["t-c", "t-x"] {
        let err = resume_task_to_completion(Arc::clone(&state), tid.to_string(), Arc::new(|_| {}))
            .await
            .unwrap_err();
        assert_eq!(err.code, "task_invalid_state");
    }
}

#[tokio::test]
async fn t2_m2_07_3_retry_failed_on_non_failed_task_returns_task_invalid_state() {
    let (_dir, state) = setup_m2b_state();
    {
        let conn = state.db.lock().unwrap();
        let now = now_millis();
        conn.execute(
            "INSERT INTO task (id, kind, skill_id, scope_kind, scope_id, status, created_at, updated_at)
             VALUES ('t-comp', 'skill', 'ks.learn.lecture-notes', 'material', 'm1', 'completed', ?1, ?1)",
            [now],
        )
        .unwrap();
    }
    let err = retry_failed_task_to_completion(
        Arc::clone(&state),
        "t-comp".to_string(),
        Arc::new(|_| {}),
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "task_invalid_state");
}

#[tokio::test]
async fn t2_m2_07_4_unknown_task_id_returns_task_not_found() {
    let (_dir, state) = setup_m2b_state();
    {
        let conn = state.db.lock().unwrap();
        assert_eq!(task_get(&conn, "missing-task").unwrap_err().code, "task_not_found");
    }
    assert_eq!(
        cancel_task(&state, "missing-task", &noop_emitter())
            .unwrap_err()
            .code,
        "task_not_found"
    );
}

#[test]
fn t2_m2_07_5_cancel_already_completed_task_is_idempotent_noop() {
    let (_dir, state) = setup_m2b_state();
    {
        let conn = state.db.lock().unwrap();
        let now = now_millis();
        conn.execute(
            "INSERT INTO task (id, kind, skill_id, scope_kind, scope_id, status, created_at, updated_at)
             VALUES ('t-done', 'skill', 'ks.learn.lecture-notes', 'material', 'm1', 'completed', ?1, ?1)",
            [now],
        )
        .unwrap();
    }
    let res = cancel_task(&state, "t-done", &noop_emitter()).unwrap();
    assert_eq!(res.status, TaskStatus::Completed);
}

// ===========================================================================
// M2-08: Pre-run Token/Cost Estimator & `llm_usage` Reconciliation — 5 T1 + 5 T2
// ===========================================================================

#[test]
fn t1_m2_08_1_estimate_cost_scales_brief_standard_deep_monotonically() {
    let (_dir, state) = setup_m2b_state();
    configure_mock_roles(
        &state,
        ProviderKind::Deepseek,
        "https://api.deepseek.com",
        "deepseek-chat",
        None,
        false,
    );
    let conn = state.db.lock().unwrap();
    let seeded = seed_material_with_chapters(&conn, 3, 500);

    let est = |tier: &str| {
        estimate_skill_cost(
            &conn,
            state.secrets.as_ref(),
            &RunSkillRequest {
                skill_id: "ks.learn.lecture-notes".to_string(),
                scope_kind: "material".to_string(),
                scope_id: seeded.material_id.clone(),
                section_ids: None,
                detail: Some(tier.to_string()),
                out_lang: Some("en-US".to_string()),
                custom_prompt: None,
                title: None,
            },
        )
        .unwrap()
    };

    let brief = est("brief");
    let standard = est("standard");
    let deep = est("deep");

    assert!(brief.completion_tokens < standard.completion_tokens);
    assert!(standard.completion_tokens < deep.completion_tokens);
    assert!(brief.estimated_cost_cny < standard.estimated_cost_cny);
    assert!(standard.estimated_cost_cny < deep.estimated_cost_cny);
    assert_eq!(brief.currency, "CNY");
}

#[test]
fn t1_m2_08_2_estimate_cost_deep_includes_reasoner_role_when_configured() {
    let (_dir, state) = setup_m2b_state();
    configure_mock_roles(
        &state,
        ProviderKind::Deepseek,
        "https://api.deepseek.com",
        "deepseek-chat",
        Some("deepseek-reasoner"),
        false,
    );
    let conn = state.db.lock().unwrap();
    let seeded = seed_material_with_chapters(&conn, 2, 400);

    let deep = estimate_skill_cost(
        &conn,
        state.secrets.as_ref(),
        &RunSkillRequest {
            skill_id: "ks.learn.lecture-notes".to_string(),
            scope_kind: "material".to_string(),
            scope_id: seeded.material_id,
            section_ids: None,
            detail: Some("deep".to_string()),
            out_lang: Some("en-US".to_string()),
            custom_prompt: None,
            title: None,
        },
    )
    .unwrap();
    assert_eq!(deep.role_used, "main+reasoner");
    assert!(deep.model_used.contains("deepseek-reasoner"));
}

#[test]
fn t1_m2_08_3_estimate_cost_deepseek_flag_and_extract_kp_batching() {
    let (_dir, state) = setup_m2b_state();
    configure_mock_roles(
        &state,
        ProviderKind::Deepseek,
        "https://api.deepseek.com",
        "deepseek-chat",
        None,
        false,
    );
    let conn = state.db.lock().unwrap();
    let seeded = seed_material_with_chapters(&conn, 4, 8000);
    let kp_est = estimate_skill_cost(
        &conn,
        state.secrets.as_ref(),
        &RunSkillRequest {
            skill_id: "ks.learn.extract-kp".to_string(),
            scope_kind: "material".to_string(),
            scope_id: seeded.material_id,
            section_ids: None,
            detail: None,
            out_lang: Some("en-US".to_string()),
            custom_prompt: None,
            title: None,
        },
    )
    .unwrap();
    assert!(kp_est.is_deepseek_pricing);
    assert!(kp_est.step_count >= 6);
    assert!(kp_est.prompt_tokens > 32_000);
}

#[tokio::test]
async fn t1_m2_08_4_task_execution_records_actual_usage_and_llm_usage_rows() {
    let (_dir, state) = setup_m2b_state();
    let seeded = {
        let conn = state.db.lock().unwrap();
        seed_material_with_chapters(&conn, 2, 200)
    };
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_string(chat_ok_json("# Note", 100, 40)))
        .mount(&server)
        .await;
    configure_mock_roles(
        &state,
        ProviderKind::Deepseek,
        &server.uri(),
        "deepseek-chat",
        None,
        false,
    );

    let view = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.learn.lecture-notes".to_string(),
            scope_kind: "material".to_string(),
            scope_id: seeded.material_id,
            section_ids: None,
            detail: Some("brief".to_string()),
            out_lang: Some("en-US".to_string()),
            custom_prompt: None,
            title: None,
        },
        Arc::new(|_| {}),
    )
    .await
    .unwrap();

    assert_eq!(view.actual_prompt_tokens, 200);
    assert_eq!(view.actual_completion_tokens, 80);
    assert!(view.actual_cost_cny > 0.0);

    let conn = state.db.lock().unwrap();
    let rows: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM llm_usage WHERE task_id = ?1",
            [&view.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(rows, 2);
}

#[tokio::test]
async fn t1_m2_08_5_reconcile_estimated_vs_actual_tokens_on_task_view() {
    let (_dir, state) = setup_m2b_state();
    let seeded = {
        let conn = state.db.lock().unwrap();
        seed_material_with_chapters(&conn, 1, 300)
    };
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_string(chat_ok_json("# Summary", 320, 120)))
        .mount(&server)
        .await;
    configure_mock_roles(
        &state,
        ProviderKind::Deepseek,
        &server.uri(),
        "deepseek-chat",
        None,
        false,
    );

    let est = {
        let conn = state.db.lock().unwrap();
        estimate_skill_cost(
            &conn,
            state.secrets.as_ref(),
            &RunSkillRequest {
                skill_id: "ks.learn.lecture-notes".to_string(),
                scope_kind: "material".to_string(),
                scope_id: seeded.material_id.clone(),
                section_ids: None,
                detail: Some("brief".to_string()),
                out_lang: Some("en-US".to_string()),
                custom_prompt: None,
                title: None,
            },
        )
        .unwrap()
    };

    let view = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.learn.lecture-notes".to_string(),
            scope_kind: "material".to_string(),
            scope_id: seeded.material_id,
            section_ids: None,
            detail: Some("brief".to_string()),
            out_lang: Some("en-US".to_string()),
            custom_prompt: None,
            title: None,
        },
        Arc::new(|_| {}),
    )
    .await
    .unwrap();

    let conn = state.db.lock().unwrap();
    let (est_p, act_p): (i64, i64) = conn
        .query_row(
            "SELECT estimated_prompt_tokens, actual_prompt_tokens FROM task WHERE id = ?1",
            [&view.id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(est_p as u64, est.prompt_tokens);
    assert_eq!(act_p, 320);
    assert_eq!(get_usage_summary(&conn, None).unwrap().total_prompt_tokens, 320);
}

#[test]
fn t2_m2_08_1_zero_token_section_still_produces_finite_nonzero_estimate() {
    let (_dir, state) = setup_m2b_state();
    configure_mock_roles(
        &state,
        ProviderKind::Deepseek,
        "https://api.deepseek.com",
        "deepseek-chat",
        None,
        false,
    );
    let conn = state.db.lock().unwrap();
    let seeded = seed_material_with_chapters(&conn, 1, 0);
    let est = estimate_skill_cost(
        &conn,
        state.secrets.as_ref(),
        &RunSkillRequest {
            skill_id: "ks.learn.lecture-notes".to_string(),
            scope_kind: "material".to_string(),
            scope_id: seeded.material_id,
            section_ids: None,
            detail: Some("standard".to_string()),
            out_lang: Some("en-US".to_string()),
            custom_prompt: None,
            title: None,
        },
    )
    .unwrap();
    assert!(est.prompt_tokens > 0 && est.completion_tokens > 0);
    assert!(est.estimated_cost_cny.is_finite() && est.estimated_cost_cny > 0.0);
}

#[test]
fn t2_m2_08_2_huge_200p_multi_section_material_estimate_no_overflow() {
    let (_dir, state) = setup_m2b_state();
    configure_mock_roles(
        &state,
        ProviderKind::Deepseek,
        "https://api.deepseek.com",
        "deepseek-chat",
        Some("deepseek-reasoner"),
        false,
    );
    let conn = state.db.lock().unwrap();
    let seeded = seed_material_with_chapters(&conn, 10, 20_000);
    let est = estimate_skill_cost(
        &conn,
        state.secrets.as_ref(),
        &RunSkillRequest {
            skill_id: "ks.learn.lecture-notes".to_string(),
            scope_kind: "material".to_string(),
            scope_id: seeded.material_id,
            section_ids: None,
            detail: Some("deep".to_string()),
            out_lang: Some("en-US".to_string()),
            custom_prompt: None,
            title: None,
        },
    )
    .unwrap();
    assert_eq!(est.step_count, 31);
    assert!(est.prompt_tokens >= 400_000);
    assert!(est.estimated_cost_cny.is_finite() && est.estimated_cost_cny > 0.0);
}

#[test]
fn t2_m2_08_3_missing_main_role_returns_role_not_configured() {
    let (_dir, state) = setup_m2b_state();
    let conn = state.db.lock().unwrap();
    let seeded = seed_material_with_chapters(&conn, 1, 100);
    let err = estimate_skill_cost(
        &conn,
        state.secrets.as_ref(),
        &RunSkillRequest {
            skill_id: "ks.learn.lecture-notes".to_string(),
            scope_kind: "material".to_string(),
            scope_id: seeded.material_id,
            section_ids: None,
            detail: Some("brief".to_string()),
            out_lang: Some("en-US".to_string()),
            custom_prompt: None,
            title: None,
        },
    )
    .unwrap_err();
    assert_eq!(err.code, "role_not_configured");
}

#[test]
fn t2_m2_08_4_non_deepseek_custom_provider_has_zero_cny_cost_and_tracks_tokens() {
    let (_dir, state) = setup_m2b_state();
    configure_mock_roles(
        &state,
        ProviderKind::OpenaiCompatible,
        "https://custom.example.com/v1",
        "local-llama-3",
        None,
        false,
    );
    let conn = state.db.lock().unwrap();
    let seeded = seed_material_with_chapters(&conn, 1, 500);
    let est = estimate_skill_cost(
        &conn,
        state.secrets.as_ref(),
        &RunSkillRequest {
            skill_id: "ks.learn.lecture-notes".to_string(),
            scope_kind: "material".to_string(),
            scope_id: seeded.material_id,
            section_ids: None,
            detail: Some("brief".to_string()),
            out_lang: Some("en-US".to_string()),
            custom_prompt: None,
            title: None,
        },
    )
    .unwrap();
    assert!(!est.is_deepseek_pricing);
    assert_eq!(est.estimated_cost_cny, 0.0);
    assert!(est.prompt_tokens > 0);
}

#[tokio::test]
async fn t2_m2_08_5_cancelled_task_preserves_partial_step_usage_without_double_count() {
    let (_dir, state) = setup_m2b_state();
    let seeded = {
        let conn = state.db.lock().unwrap();
        seed_material_with_chapters(&conn, 2, 100)
    };
    let server = MockServer::start().await;

    struct CancelUsageResponder;
    impl Respond for CancelUsageResponder {
        fn respond(&self, req: &Request) -> ResponseTemplate {
            let body = std::str::from_utf8(&req.body).unwrap_or("");
            if body.contains("Chapter 1:") {
                ResponseTemplate::new(200).set_body_string(chat_ok_json("# Ch1", 40, 15))
            } else {
                ResponseTemplate::new(200)
                    .set_delay(Duration::from_secs(5))
                    .set_body_string(chat_ok_json("# Ch2", 50, 20))
            }
        }
    }

    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(CancelUsageResponder)
        .mount(&server)
        .await;
    configure_mock_roles(
        &state,
        ProviderKind::OpenaiCompatible,
        &server.uri(),
        "gpt-4o",
        None,
        false,
    );

    let ch0_done = Arc::new(tokio::sync::Notify::new());
    let ch0_done_tx = Arc::clone(&ch0_done);
    let emitter: TaskEmitter = Arc::new(move |ev: TaskEvent| {
        if let TaskEvent::StepCompleted { step_key, .. } = ev
            && step_key == "chapters:0:draft"
        {
            ch0_done_tx.notify_one();
        }
    });

    let started = start_skill_task_bg(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.learn.lecture-notes".to_string(),
            scope_kind: "material".to_string(),
            scope_id: seeded.material_id,
            section_ids: None,
            detail: Some("brief".to_string()),
            out_lang: Some("en-US".to_string()),
            custom_prompt: None,
            title: None,
        },
        emitter,
    )
    .await
    .unwrap();

    tokio::time::timeout(Duration::from_secs(10), ch0_done.notified())
        .await
        .expect("chapters:0:draft should complete before cancellation");

    let cancelled = cancel_task(&state, &started.id, &noop_emitter()).unwrap();
    assert_eq!(cancelled.status, TaskStatus::Cancelled);

    for _ in 0..100 {
        let active = state.tasks.lock().unwrap().contains_key(&started.id);
        if !active {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let conn = state.db.lock().unwrap();
    let detail = task_get(&conn, &started.id).unwrap();
    assert_eq!(detail.task.status, TaskStatus::Cancelled);
    assert_eq!(detail.task.actual_prompt_tokens, 40);
    assert_eq!(detail.task.actual_completion_tokens, 15);
    let ch0 = detail
        .steps
        .iter()
        .find(|s| s.step_key == "chapters:0:draft")
        .unwrap();
    assert_eq!(ch0.status, TaskStepStatus::Completed);
    assert_eq!(ch0.attempts, 1);

    let (usage_rows, usage_pt, usage_ct): (i64, i64, i64) = conn
        .query_row(
            "SELECT COUNT(*), COALESCE(SUM(prompt_tokens), 0), COALESCE(SUM(completion_tokens), 0)
             FROM llm_usage WHERE task_id = ?1",
            [&started.id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(usage_rows, 1);
    assert_eq!(usage_pt, 40);
    assert_eq!(usage_ct, 15);

    let summary = get_usage_summary(&conn, None).unwrap();
    assert_eq!(summary.total_prompt_tokens, detail.task.actual_prompt_tokens);
    assert_eq!(
        summary.total_completion_tokens,
        detail.task.actual_completion_tokens
    );
}

// ===========================================================================
// M2-10 Rust Backend Backing Tests: `chunks_resolve` & `artifact_get`
// ===========================================================================

#[test]
fn t1_m2_10_chunks_resolve_and_artifact_citations() {
    let (_dir, state) = setup_m2b_state();
    let conn = state.db.lock().unwrap();
    let seeded = seed_material_with_chapters(&conn, 2, 120);

    let resolved = chunks_resolve(&conn, &seeded.chunk_ids).unwrap();
    assert_eq!(resolved.len(), 2);
    assert_eq!(resolved[0].material_id, seeded.material_id);
    assert_eq!(resolved[0].page_start, 1);
    assert!(resolved[0].bbox_json.as_deref().unwrap().contains("\"x\""));
    assert_eq!(resolved[1].page_start, 21);

    let now = now_millis();
    let art_id = Uuid::now_v7().to_string();
    let content = format!(
        "See [[cite:{}|p.1]] and [[cite:{}|p.21]].",
        seeded.chunk_ids[0], seeded.chunk_ids[1]
    );
    conn.execute(
        "INSERT INTO artifact (id, course_id, material_id, skill_id, stage, output_type, title, content_md, out_lang, created_at, updated_at)
         VALUES (?1, ?2, ?3, 'ks.learn.lecture-notes', 'learn', 'document', 'Citations', ?4, 'en-US', ?5, ?5)",
        params![art_id, seeded.course.id, seeded.material_id, content, now],
    )
    .unwrap();

    let detail = artifact_get(&conn, &art_id).unwrap();
    assert_eq!(detail.citations.len(), 2);
    assert_eq!(detail.citations[&seeded.chunk_ids[0]].page_start, 1);
}

#[test]
fn t2_m2_10_chunks_resolve_ignores_missing_and_deleted() {
    let (_dir, state) = setup_m2b_state();
    let conn = state.db.lock().unwrap();
    let seeded = seed_material_with_chapters(&conn, 1, 100);

    let res = chunks_resolve(
        &conn,
        &[
            "missing-chunk-id".to_string(),
            seeded.chunk_ids[0].clone(),
            seeded.chunk_ids[0].clone(),
        ],
    )
    .unwrap();
    assert_eq!(res.len(), 1);
    assert_eq!(res[0].chunk_id, seeded.chunk_ids[0]);
}
