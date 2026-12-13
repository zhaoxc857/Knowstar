#![cfg(feature = "m3_a")]
//! M3-A Rust Backend E2E Tests: M3-01 (0004_m3.sql), M3-02 (Stage 1 Preview), M3-03 (Stage 3 Practice).
//!
//! Activated under `--features m3_a`. Uses `PROJECT.md § Interface Contracts` public APIs:
//! `knowstar_lib::learning`, `knowstar_lib::skills`, `knowstar_lib::tasks`, `knowstar_lib::materials`,
//! `knowstar_lib::providers`, `knowstar_lib::settings`, `knowstar_lib::db`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use knowstar_lib::db::{open_db, run_migrations};
use knowstar_lib::learning::{
    AttemptAppealRequest, QuestionSubmitRequest, attempt_appeal, question_submit_attempt,
    questions_list,
};
use knowstar_lib::llm::ModelCaps;
use knowstar_lib::llm::gateway::LlmGateway;
use knowstar_lib::materials::{course_create, course_delete, import::import_material};
use knowstar_lib::providers::{
    ProviderInput, ProviderKind, save_fetched_models, set_model_caps, upsert_provider,
};
use knowstar_lib::secrets::MemoryStore;
use knowstar_lib::settings::{AppSettings, ModelRef, ModelRole, Theme, set_settings};
use knowstar_lib::sidecar::SidecarManager;
use knowstar_lib::skills::seed_builtin_skills;
use knowstar_lib::state::AppState;
use knowstar_lib::tasks::{
    RunSkillRequest, artifacts_list, knowledge_points_list, noop_emitter,
    run_skill_task_to_completion, task_get,
};
use rusqlite::{Connection, params};
use tempfile::tempdir;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

static SIDECAR_SEM: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

fn setup_m3a_state() -> (tempfile::TempDir, Arc<AppState>) {
    let dir = tempdir().unwrap();
    let data_dir = dir.path().join("app_data");
    std::fs::create_dir_all(&data_dir).unwrap();
    let conn = open_db(&data_dir.join("knowstar.db")).unwrap();
    seed_builtin_skills(&conn).unwrap();
    let http = reqwest::Client::new();
    let llm = Arc::new(LlmGateway::new(http.clone()));
    let state = Arc::new(AppState {
        db: Mutex::new(conn),
        secrets: Arc::new(MemoryStore::new()),
        http,
        llm,
        streams: Arc::new(Mutex::new(HashMap::<String, CancellationToken>::new())),
        tasks: Arc::new(Mutex::new(HashMap::<String, CancellationToken>::new())),
        sidecar: Arc::new(SidecarManager::new(None)),
        data_dir,
        resource_dir: None,
        app_version: "0.1.0".to_string(),
        import_locks: Arc::new(Mutex::new(HashMap::new())),
    });
    (dir, state)
}

async fn setup_m3a_sidecar_state() -> (
    tempfile::TempDir,
    Arc<AppState>,
    tokio::sync::SemaphorePermit<'static>,
) {
    let permit = SIDECAR_SEM.acquire().await.unwrap();
    let (dir, state) = setup_m3a_state();
    (dir, state, permit)
}

fn configure_mock_llm_roles(state: &Arc<AppState>, base_url: &str) {
    let mut conn = state.db.lock().unwrap();
    let prov = upsert_provider(
        &conn,
        state.secrets.as_ref(),
        ProviderInput {
            id: None,
            name: "M3Mock".to_string(),
            kind: ProviderKind::OpenaiCompatible,
            base_url: base_url.to_string(),
            api_key: Some("sk-m3-test".to_string()),
        },
    )
    .unwrap();
    save_fetched_models(
        &mut conn,
        &prov.id,
        &["mock-main".to_string(), "mock-reasoner".to_string()],
    )
    .unwrap();
    for model in ["mock-main", "mock-reasoner"] {
        set_model_caps(
            &conn,
            &prov.id,
            model,
            &ModelCaps {
                vision: false,
                json: true,
                tools: true,
                reasoning: model == "mock-reasoner",
                context_window: Some(64_000),
            },
        )
        .unwrap();
    }
    let mut roles = HashMap::new();
    roles.insert(
        ModelRole::Main,
        ModelRef {
            provider_id: prov.id.clone(),
            model: "mock-main".to_string(),
        },
    );
    roles.insert(
        ModelRole::Reasoner,
        ModelRef {
            provider_id: prov.id.clone(),
            model: "mock-reasoner".to_string(),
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
}

fn generate_fixtures_to(out_dir: &Path) -> HashMap<String, PathBuf> {
    let e2e_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf();
    let repo_root = e2e_dir.parent().unwrap().parent().unwrap().to_path_buf();
    let script = e2e_dir.join("fixtures").join("generate_fixtures.py");
    let status = std::process::Command::new("uv")
        .args([
            "run",
            "--project",
            repo_root.join("sidecar").to_str().unwrap(),
            "python",
            script.to_str().unwrap(),
            "--out",
            out_dir.to_str().unwrap(),
        ])
        .current_dir(&repo_root)
        .status()
        .expect("invoke generate_fixtures.py");
    assert!(status.success(), "generate_fixtures.py failed");
    let manifest_raw = std::fs::read_to_string(out_dir.join("manifest.json")).unwrap();
    let parsed: HashMap<String, String> = serde_json::from_str(&manifest_raw).unwrap();
    parsed
        .into_iter()
        .map(|(k, v)| (k, PathBuf::from(v)))
        .collect()
}

fn seed_course_with_kp_and_chunk(conn: &Connection, title: &str) -> (String, String, String) {
    let course = course_create(conn, title, Some("M3 test course")).unwrap();
    let mat_id = Uuid::now_v7().to_string();
    let sec_id = Uuid::now_v7().to_string();
    let chunk_id = Uuid::now_v7().to_string();
    let kp_id = Uuid::now_v7().to_string();
    let now = 1_760_000_000_000i64;
    conn.execute(
        "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
         VALUES (?1, ?2, 'pdf', 'Notes.pdf', 'C:\\tmp\\Notes.pdf', ?3, 5, 'ready', ?4, ?4)",
        params![mat_id, course.id, "c".repeat(64), now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
         VALUES (?1, ?2, NULL, 0, 1, 'Chapter 1 Limits', 1, 5)",
        params![sec_id, mat_id],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO chunk (id, material_id, section_id, ord, page_start, page_end, text, token_count)
         VALUES (?1, ?2, ?3, 0, 1, 1, 'Limits and continuity: lim_{x->0} sin(x)/x = 1.', 14)",
        params![chunk_id, mat_id, sec_id],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO knowledge_point (id, course_id, material_id, section_id, title, summary, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, 'Limits and Continuity', 'Fundamental limit laws and continuity.', ?5, ?5)",
        params![kp_id, course.id, mat_id, sec_id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO knowledge_point_chunk (kp_id, chunk_id, relevance) VALUES (?1, ?2, 1.0)",
        params![kp_id, chunk_id],
    )
    .unwrap();
    (course.id, kp_id, chunk_id)
}

fn openai_chat_json(content: &str) -> serde_json::Value {
    serde_json::json!({
        "id": "chatcmpl-m3",
        "object": "chat.completion",
        "choices": [{
            "index": 0,
            "message": { "role": "assistant", "content": content },
            "finish_reason": "stop"
        }],
        "usage": { "prompt_tokens": 120, "completion_tokens": 60, "total_tokens": 180 }
    })
}

// ---------------------------------------------------------------------------
// M3-01: M3 DB Schema (0004_m3.sql) — Tier 1 (5 tests) & Tier 2 (5 tests)
// ---------------------------------------------------------------------------

#[test]
fn t1_m3_01_1_migration_0004_idempotent_and_tables() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("m3_schema.db");
    let mut conn = open_db(&db_path).unwrap();

    let version: i64 = conn
        .query_row("PRAGMA user_version;", [], |r| r.get(0))
        .unwrap();
    assert!(version >= 4, "Expected user_version >= 4, got {version}");

    let expected_tables = [
        "question",
        "question_kp",
        "attempt",
        "mistake",
        "review_card",
        "review_log",
        "flashcard",
        "plan_daily_task",
    ];
    for table in expected_tables {
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
                params![table],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 1, "Missing M3 table: {table}");
    }

    run_migrations(&mut conn).unwrap();
    let version_after: i64 = conn
        .query_row("PRAGMA user_version;", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, version_after);
}

#[test]
fn t1_m3_01_2_uuidv7_pk_and_timestamps() {
    let (_dir, state) = setup_m3a_state();
    let conn = state.db.lock().unwrap();
    let (course_id, _kp_id, _) = seed_course_with_kp_and_chunk(&conn, "UUIDv7 Course");
    let now = 1_760_000_000_000i64;

    let q_id = Uuid::now_v7().to_string();
    let a_id = Uuid::now_v7().to_string();
    let m_id = Uuid::now_v7().to_string();
    let rc_id = Uuid::now_v7().to_string();
    let fc_id = Uuid::now_v7().to_string();

    conn.execute(
        "INSERT INTO question (id, course_id, kind, difficulty, stem, options_json, answer_key, created_at, updated_at)
         VALUES (?1, ?2, 'mcq', 'basic', '1+1=?', '[\"1\",\"2\"]', '2', ?3, ?3)",
        params![q_id, course_id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO attempt (id, question_id, answer_json, is_correct, score, feedback, created_at, updated_at)
         VALUES (?1, ?2, '\"2\"', 1, 1.0, 'OK', ?3, ?3)",
        params![a_id, q_id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO mistake (id, course_id, question_id, status, stem, created_at, updated_at)
         VALUES (?1, ?2, ?3, 'open', '1+1=?', ?4, ?4)",
        params![m_id, course_id, q_id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO flashcard (id, course_id, front, back, created_at, updated_at)
         VALUES (?1, ?2, 'Front', 'Back', ?3, ?3)",
        params![fc_id, course_id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO review_card (id, course_id, flashcard_id, front, back, state, reps, stability, difficulty, due_at, created_at, updated_at)
         VALUES (?1, ?2, ?3, 'Front', 'Back', 'new', 0, 2.5, 5.0, ?4, ?4, ?4)",
        params![rc_id, course_id, fc_id, now],
    )
    .unwrap();

    for id in [&q_id, &a_id, &m_id, &fc_id, &rc_id] {
        let parsed = Uuid::parse_str(id).unwrap();
        assert_eq!(parsed.get_version_num(), 7, "Expected UUIDv7 for {id}");
    }
}

#[test]
fn t1_m3_01_3_question_kp_and_fk_relations() {
    let (_dir, state) = setup_m3a_state();
    let conn = state.db.lock().unwrap();
    let (course_id, kp_id, _) = seed_course_with_kp_and_chunk(&conn, "FK Relations");
    let now = 1_760_000_000_000i64;
    let q_id = Uuid::now_v7().to_string();
    let rc_id = Uuid::now_v7().to_string();
    let rl_id = Uuid::now_v7().to_string();

    conn.execute(
        "INSERT INTO question (id, course_id, kind, difficulty, stem, options_json, answer_key, created_at, updated_at)
         VALUES (?1, ?2, 'tf', 'basic', 'Continuous functions are integrable?', '[\"True\",\"False\"]', 'True', ?3, ?3)",
        params![q_id, course_id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO question_kp (question_id, kp_id) VALUES (?1, ?2)",
        params![q_id, kp_id],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO review_card (id, course_id, kp_id, front, back, state, reps, stability, difficulty, due_at, created_at, updated_at)
         VALUES (?1, ?2, ?3, 'Integrability', 'Continuous on [a,b]', 'new', 0, 1.0, 5.0, ?4, ?4, ?4)",
        params![rc_id, course_id, kp_id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO review_log (id, card_id, rating, elapsed_days, scheduled_days, state_before, state_after, reviewed_at, created_at, updated_at)
         VALUES (?1, ?2, 3, 0.0, 1.0, 'new', 'review', ?3, ?3, ?3)",
        params![rl_id, rc_id, now],
    )
    .unwrap();

    let joined_kp: String = conn
        .query_row(
            "SELECT kp.title FROM question_kp qk JOIN knowledge_point kp ON kp.id = qk.kp_id WHERE qk.question_id = ?1",
            params![q_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(joined_kp, "Limits and Continuity");

    let log_rating: i64 = conn
        .query_row(
            "SELECT rating FROM review_log WHERE card_id = ?1",
            params![rc_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(log_rating, 3);
}

#[test]
fn t1_m3_01_4_soft_delete_hides_rows_preserves_record() {
    let (_dir, state) = setup_m3a_state();
    let conn = state.db.lock().unwrap();
    let (course_id, kp_id, _) = seed_course_with_kp_and_chunk(&conn, "Soft Delete Course");
    let now = 1_760_000_000_000i64;
    let q_id = Uuid::now_v7().to_string();

    conn.execute(
        "INSERT INTO question (id, course_id, kind, difficulty, stem, options_json, answer_key, created_at, updated_at)
         VALUES (?1, ?2, 'mcq', 'basic', 'Soft delete stem', '[\"A\",\"B\"]', 'A', ?3, ?3)",
        params![q_id, course_id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO question_kp (question_id, kp_id) VALUES (?1, ?2)",
        params![q_id, kp_id],
    )
    .unwrap();

    let before = questions_list(&conn, Some(&course_id), None, None).unwrap();
    assert_eq!(before.len(), 1);

    conn.execute(
        "UPDATE question SET deleted_at = ?1, updated_at = ?1 WHERE id = ?2",
        params![now + 100, q_id],
    )
    .unwrap();

    let after = questions_list(&conn, Some(&course_id), None, None).unwrap();
    assert!(after.is_empty(), "Soft-deleted question must be hidden from questions_list");

    let raw_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM question WHERE id = ?1 AND deleted_at IS NOT NULL",
            params![q_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(raw_count, 1, "Soft-deleted row must remain in SQLite");
}

#[test]
fn t1_m3_01_5_m2_and_m3_schema_coexistence() {
    let (_dir, state) = setup_m3a_state();
    let conn = state.db.lock().unwrap();
    let (course_id, kp_id, chunk_id) = seed_course_with_kp_and_chunk(&conn, "Coexistence");
    let fk_on: i64 = conn.query_row("PRAGMA foreign_keys;", [], |r| r.get(0)).unwrap();
    assert_eq!(fk_on, 1);

    let kps = knowledge_points_list(&conn, Some(&course_id), None).unwrap();
    assert_eq!(kps.len(), 1);
    assert_eq!(kps[0].id, kp_id);
    assert!(kps[0].chunk_ids.contains(&chunk_id));

    let plan_id = Uuid::now_v7().to_string();
    let task_id = Uuid::now_v7().to_string();
    let now = 1_760_000_000_000i64;
    conn.execute(
        "INSERT INTO study_plan (id, title, goal, deadline, course_id, created_at, updated_at)
         VALUES (?1, 'Finals Plan', 'A+', ?2, ?3, ?4, ?4)",
        params![plan_id, now + 86_400_000 * 7, course_id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO plan_daily_task (id, plan_id, course_id, stage, title, scheduled_date, completed, created_at, updated_at)
         VALUES (?1, ?2, ?3, 'preview', 'Preview Limits', '2026-12-02', 0, ?4, ?4)",
        params![task_id, plan_id, course_id, now],
    )
    .unwrap();
    let count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM plan_daily_task WHERE plan_id = ?1",
            params![plan_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count, 1);
}

#[test]
fn t2_m3_01_1_fk_violation_unknown_course_or_question_rejected() {
    let (_dir, state) = setup_m3a_state();
    let conn = state.db.lock().unwrap();
    let now = 1_760_000_000_000i64;

    let bad_q = conn.execute(
        "INSERT INTO question (id, course_id, kind, difficulty, stem, options_json, answer_key, created_at, updated_at)
         VALUES (?1, 'nonexistent-course', 'mcq', 'basic', 'Q', '[]', 'A', ?2, ?2)",
        params![Uuid::now_v7().to_string(), now],
    );
    assert!(bad_q.is_err(), "FK violation on course_id must be rejected");

    let bad_att = conn.execute(
        "INSERT INTO attempt (id, question_id, answer_json, is_correct, score, feedback, created_at, updated_at)
         VALUES (?1, 'nonexistent-question', '\"A\"', 0, 0.0, 'No', ?2, ?2)",
        params![Uuid::now_v7().to_string(), now],
    );
    assert!(bad_att.is_err(), "FK violation on question_id must be rejected");
}

#[test]
fn t2_m3_01_2_invalid_check_constraints_rejected() {
    let (_dir, state) = setup_m3a_state();
    let conn = state.db.lock().unwrap();
    let (course_id, _, _) = seed_course_with_kp_and_chunk(&conn, "CHECK Constraints");
    let now = 1_760_000_000_000i64;

    let bad_diff = conn.execute(
        "INSERT INTO question (id, course_id, kind, difficulty, stem, options_json, answer_key, created_at, updated_at)
         VALUES (?1, ?2, 'mcq', 'impossible_tier', 'Q', '[]', 'A', ?3, ?3)",
        params![Uuid::now_v7().to_string(), course_id, now],
    );
    assert!(bad_diff.is_err(), "Invalid question difficulty must violate CHECK");

    let bad_mistake = conn.execute(
        "INSERT INTO mistake (id, course_id, status, stem, created_at, updated_at)
         VALUES (?1, ?2, 'archived_invalid', 'M', ?3, ?3)",
        params![Uuid::now_v7().to_string(), course_id, now],
    );
    assert!(bad_mistake.is_err(), "Invalid mistake status must violate CHECK");
}

#[test]
fn t2_m3_01_3_cascade_or_soft_delete_on_deleted_course() {
    let (_dir, state) = setup_m3a_state();
    let mut conn = state.db.lock().unwrap();
    let (course_id, _, _) = seed_course_with_kp_and_chunk(&conn, "Delete Course");
    let now = 1_760_000_000_000i64;
    let q_id = Uuid::now_v7().to_string();
    conn.execute(
        "INSERT INTO question (id, course_id, kind, difficulty, stem, options_json, answer_key, created_at, updated_at)
         VALUES (?1, ?2, 'mcq', 'basic', 'Cascade Q', '[\"A\",\"B\"]', 'A', ?3, ?3)",
        params![q_id, course_id, now],
    )
    .unwrap();

    course_delete(&mut conn, &course_id).unwrap();
    let remaining = questions_list(&conn, Some(&course_id), None, None).unwrap();
    assert!(remaining.is_empty(), "Questions under deleted course must not be listed");
}

#[test]
fn t2_m3_01_4_empty_tables_query_returns_empty_vec() {
    let (_dir, state) = setup_m3a_state();
    let conn = state.db.lock().unwrap();
    let empty_q = questions_list(&conn, None, None, None).unwrap();
    assert!(empty_q.is_empty());
}

#[test]
fn t2_m3_01_5_concurrent_wal_reads_during_m3_writes() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("wal_concurrent.db");
    let writer = open_db(&db_path).unwrap();
    let (course_id, _, _) = seed_course_with_kp_and_chunk(&writer, "WAL Concurrent");
    let q_id = Uuid::now_v7().to_string();
    let now = 1_760_000_000_000i64;
    writer
        .execute(
            "INSERT INTO question (id, course_id, kind, difficulty, stem, options_json, answer_key, created_at, updated_at)
             VALUES (?1, ?2, 'mcq', 'basic', 'WAL Q', '[\"A\"]', 'A', ?3, ?3)",
            params![q_id, course_id, now],
        )
        .unwrap();

    let reader_path = db_path.clone();
    let cid = course_id.clone();
    let handle = std::thread::spawn(move || {
        let reader = open_db(&reader_path).unwrap();
        for _ in 0..25 {
            let list = questions_list(&reader, Some(&cid), None, None).unwrap();
            assert!(!list.is_empty());
        }
    });

    for i in 0..25 {
        writer
            .execute(
                "INSERT INTO attempt (id, question_id, answer_json, is_correct, score, feedback, created_at, updated_at)
                 VALUES (?1, ?2, '\"A\"', 1, 1.0, 'OK', ?3, ?3)",
                params![Uuid::now_v7().to_string(), q_id, now + i],
            )
            .unwrap();
    }
    handle.join().unwrap();
}

// ---------------------------------------------------------------------------
// M3-02: Stage 1 Preview Flow — Tier 1 (3 Rust) & Tier 2 (3 Rust)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn t1_m3_02_1_preview_guide_skill_generates_artifact() {
    let (_dir, state) = setup_m3a_state();
    let server = MockServer::start().await;
    configure_mock_llm_roles(&state, &server.uri());
    let (course_id, _kp_id, chunk_id) = {
        let conn = state.db.lock().unwrap();
        seed_course_with_kp_and_chunk(&conn, "Preview Guide Course")
    };

    let guide_md = format!(
        "# Preview Study Guide\n\nUnderstand limit laws before derivatives [[cite:{chunk_id}|p.1]]."
    );
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(openai_chat_json(&guide_md)))
        .mount(&server)
        .await;

    let task = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.preview.guide".to_string(),
            scope_kind: "course".to_string(),
            scope_id: course_id.clone(),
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

    let detail = task_get(&state.db.lock().unwrap(), &task.id).unwrap();
    assert_eq!(detail.task.status.as_str(), "completed");
    let arts = artifacts_list(&state.db.lock().unwrap(), Some(&course_id), None, None, Some("preview")).unwrap();
    assert_eq!(arts.len(), 1);
    assert_eq!(arts[0].skill_id, "ks.preview.guide");
}

#[tokio::test]
async fn t1_m3_02_2_preview_prereq_check_maps_prereqs() {
    let (_dir, state) = setup_m3a_state();
    let server = MockServer::start().await;
    configure_mock_llm_roles(&state, &server.uri());
    let (course_id, _kp_id, chunk_id) = {
        let conn = state.db.lock().unwrap();
        seed_course_with_kp_and_chunk(&conn, "Prereq Course")
    };

    let prereq_json = serde_json::json!({
        "prerequisites": [{
            "topic": "Algebraic factoring",
            "status": "needs_review",
            "reason": "Required for indeterminate 0/0 limits",
            "chunk_id": chunk_id
        }],
        "summary": "Review factoring before limits."
    })
    .to_string();
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(openai_chat_json(&prereq_json)))
        .mount(&server)
        .await;

    let task = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.preview.prereq-check".to_string(),
            scope_kind: "course".to_string(),
            scope_id: course_id.clone(),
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

    let detail = task_get(&state.db.lock().unwrap(), &task.id).unwrap();
    assert_eq!(detail.task.status.as_str(), "completed");
    let arts = artifacts_list(&state.db.lock().unwrap(), Some(&course_id), None, None, Some("preview")).unwrap();
    assert!(!arts.is_empty());
}

#[tokio::test]
async fn t1_m3_02_3_preview_diagnostic_quiz_persists_questions() {
    let (_dir, state) = setup_m3a_state();
    let server = MockServer::start().await;
    configure_mock_llm_roles(&state, &server.uri());
    let (course_id, kp_id, _) = {
        let conn = state.db.lock().unwrap();
        seed_course_with_kp_and_chunk(&conn, "Diagnostic Quiz Course")
    };

    let quiz_json = serde_json::json!({
        "questions": [{
            "kp_id": kp_id,
            "kind": "mcq",
            "difficulty": "basic",
            "stem": "What is lim_{x->0} sin(x)/x?",
            "options": ["1", "0", "infinity", "undefined"],
            "answer_key": "1"
        }]
    })
    .to_string();
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(openai_chat_json(&quiz_json)))
        .mount(&server)
        .await;

    let task = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.preview.diagnostic-quiz".to_string(),
            scope_kind: "course".to_string(),
            scope_id: course_id.clone(),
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

    assert_eq!(task.status.as_str(), "completed");
    let conn = state.db.lock().unwrap();
    let qs = questions_list(&conn, Some(&course_id), Some(&kp_id), None).unwrap();
    assert_eq!(qs.len(), 1);
    assert_eq!(qs[0].stem, "What is lim_{x->0} sin(x)/x?");
}

#[tokio::test]
async fn t2_m3_02_1_preview_unknown_course_returns_not_found() {
    let (_dir, state) = setup_m3a_state();
    let server = MockServer::start().await;
    configure_mock_llm_roles(&state, &server.uri());

    let err = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.preview.guide".to_string(),
            scope_kind: "course".to_string(),
            scope_id: "missing-course-id".to_string(),
            section_ids: None,
            detail: None,
            out_lang: None,
            custom_prompt: None,
            title: None,
        },
        noop_emitter(),
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "course_not_found");
}

#[tokio::test]
async fn t2_m3_02_2_preview_zero_materials_or_zero_kps_graceful() {
    let (_dir, state) = setup_m3a_state();
    let server = MockServer::start().await;
    configure_mock_llm_roles(&state, &server.uri());
    let course = course_create(&state.db.lock().unwrap(), "Empty Preview Course", None).unwrap();

    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(openai_chat_json("# Preview\n\nNo materials indexed yet.")),
        )
        .mount(&server)
        .await;

    let res = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.preview.guide".to_string(),
            scope_kind: "course".to_string(),
            scope_id: course.id,
            section_ids: None,
            detail: None,
            out_lang: None,
            custom_prompt: None,
            title: None,
        },
        noop_emitter(),
    )
    .await;
    match res {
        Ok(t) => assert!(matches!(t.status.as_str(), "completed" | "failed")),
        Err(e) => assert!(matches!(e.code, "invalid_input" | "material_not_found")),
    }
}

#[tokio::test]
async fn t2_m3_02_3_preview_malformed_quiz_json_repaired() {
    let (_dir, state) = setup_m3a_state();
    let server = MockServer::start().await;
    configure_mock_llm_roles(&state, &server.uri());
    let (course_id, kp_id, _) = {
        let conn = state.db.lock().unwrap();
        seed_course_with_kp_and_chunk(&conn, "JSON Repair Quiz")
    };

    let repaired_json = serde_json::json!({
        "questions": [{
            "kp_id": kp_id,
            "kind": "tf",
            "difficulty": "basic",
            "stem": "Repaired diagnostic question?",
            "options": ["True", "False"],
            "answer_key": "True"
        }]
    })
    .to_string();

    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(openai_chat_json("{bad json")))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(openai_chat_json(&repaired_json)))
        .mount(&server)
        .await;

    let task = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.preview.diagnostic-quiz".to_string(),
            scope_kind: "course".to_string(),
            scope_id: course_id.clone(),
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
    assert_eq!(task.status.as_str(), "completed");
    let qs = questions_list(&state.db.lock().unwrap(), Some(&course_id), None, None).unwrap();
    assert_eq!(qs.len(), 1);
}

// ---------------------------------------------------------------------------
// M3-03: Stage 3 Practice Flow — Tier 1 (3 Rust) & Tier 2 (3 Rust)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn t1_m3_03_1_practice_generate_tiered_difficulties() {
    let (_dir, state) = setup_m3a_state();
    let server = MockServer::start().await;
    configure_mock_llm_roles(&state, &server.uri());
    let (course_id, kp_id, _) = {
        let conn = state.db.lock().unwrap();
        seed_course_with_kp_and_chunk(&conn, "Tiered Practice")
    };

    let payload = serde_json::json!({
        "questions": [
            { "kp_id": kp_id, "kind": "mcq", "difficulty": "basic", "stem": "Basic Q", "options": ["A","B"], "answer_key": "A" },
            { "kp_id": kp_id, "kind": "mcq", "difficulty": "intermediate", "stem": "Intermediate Q", "options": ["A","B"], "answer_key": "B" },
            { "kp_id": kp_id, "kind": "short_answer", "difficulty": "challenge", "stem": "Challenge Q", "options": [], "answer_key": "Proof", "rubric": "Must prove limit" }
        ]
    })
    .to_string();
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(openai_chat_json(&payload)))
        .mount(&server)
        .await;

    let task = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.practice.generate".to_string(),
            scope_kind: "course".to_string(),
            scope_id: course_id.clone(),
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
    assert_eq!(task.status.as_str(), "completed");

    let conn = state.db.lock().unwrap();
    assert_eq!(questions_list(&conn, Some(&course_id), None, Some("basic")).unwrap().len(), 1);
    assert_eq!(questions_list(&conn, Some(&course_id), None, Some("intermediate")).unwrap().len(), 1);
    assert_eq!(questions_list(&conn, Some(&course_id), None, Some("challenge")).unwrap().len(), 1);
}

#[tokio::test]
async fn t1_m3_03_2_practice_parse_exam_and_objective_grade() {
    let (dir, state, _permit) = setup_m3a_sidecar_state().await;
    let fx = generate_fixtures_to(&dir.path().join("fx"));
    let server = MockServer::start().await;
    configure_mock_llm_roles(&state, &server.uri());

    let course = course_create(&state.db.lock().unwrap(), "Exam Import Course", None).unwrap();
    let mat = import_material(
        &state,
        fx["sample_exam_pdf"].to_string_lossy().to_string(),
        Some(course.id.clone()),
        Some(false),
        |_| {},
    )
    .await
    .unwrap();

    let parsed_exam = serde_json::json!({
        "questions": [
            { "kind": "mcq", "difficulty": "basic", "stem": "KS_EXAM_OBJ_Q1 derivative of sin(2x)", "options": ["2cos(2x)", "cos(2x)"], "answer_key": "2cos(2x)" },
            { "kind": "tf", "difficulty": "basic", "stem": "KS_EXAM_OBJ_Q3 continuous implies Riemann integrable", "options": ["True", "False"], "answer_key": "True" }
        ]
    })
    .to_string();
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(openai_chat_json(&parsed_exam)))
        .mount(&server)
        .await;

    let task = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.practice.parse-exam".to_string(),
            scope_kind: "material".to_string(),
            scope_id: mat.id,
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
    assert_eq!(task.status.as_str(), "completed");

    let qs = questions_list(&state.db.lock().unwrap(), Some(&course.id), None, None).unwrap();
    assert!(qs.len() >= 2);
    let mcq_q = qs
        .iter()
        .find(|q| q.stem.contains("KS_EXAM_OBJ_Q1"))
        .expect("Expected KS_EXAM_OBJ_Q1 in parsed questions");
    let requests_before = server.received_requests().await.unwrap().len();

    let att_ok = question_submit_attempt(
        &state,
        QuestionSubmitRequest {
            question_id: mcq_q.id.clone(),
            answer_json: serde_json::json!("2cos(2x)").to_string(),
        },
    )
    .await
    .unwrap();
    assert!(att_ok.is_correct);
    assert!((att_ok.score - 1.0).abs() < 1e-6);

    let requests_after = server.received_requests().await.unwrap().len();
    assert_eq!(
        requests_before, requests_after,
        "Objective grading must be purely local with 0 LLM requests"
    );
}

#[tokio::test]
async fn t1_m3_03_3_subjective_rubric_grade_and_appeal() {
    let (_dir, state) = setup_m3a_state();
    let server = MockServer::start().await;
    configure_mock_llm_roles(&state, &server.uri());
    let (course_id, kp_id, _) = {
        let conn = state.db.lock().unwrap();
        seed_course_with_kp_and_chunk(&conn, "Subjective Rubric")
    };

    let q_id = Uuid::now_v7().to_string();
    let now = 1_760_000_000_000i64;
    {
        let conn = state.db.lock().unwrap();
        conn.execute(
            "INSERT INTO question (id, course_id, kind, difficulty, stem, options_json, answer_key, rubric, created_at, updated_at)
             VALUES (?1, ?2, 'calculation', 'challenge', 'Find eigenvalues of [[4,1],[2,3]]', '[]', '5 and 2', 'Check trace=7 and det=10', ?3, ?3)",
            params![q_id, course_id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO question_kp (question_id, kp_id) VALUES (?1, ?2)",
            params![q_id, kp_id],
        )
        .unwrap();
    }

    let initial_grade = serde_json::json!({
        "is_correct": false,
        "score": 0.4,
        "feedback": "Missing det=10 justification."
    })
    .to_string();
    let appeal_grade = serde_json::json!({
        "is_correct": true,
        "score": 1.0,
        "feedback": "Appeal accepted: characteristic polynomial (4-lambda)(3-lambda)-2=0 is equivalent."
    })
    .to_string();

    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(openai_chat_json(&initial_grade)))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(openai_chat_json(&appeal_grade)))
        .mount(&server)
        .await;

    let attempt = question_submit_attempt(
        &state,
        QuestionSubmitRequest {
            question_id: q_id,
            answer_json: serde_json::json!("(4-lambda)(3-lambda)-2 = 0 => lambda = 5, 2").to_string(),
        },
    )
    .await
    .unwrap();
    assert!(!attempt.is_correct);
    assert!((attempt.score - 0.4).abs() < 1e-6);

    let appealed = attempt_appeal(
        &state,
        AttemptAppealRequest {
            attempt_id: attempt.id,
            reason: "I expanded the determinant directly instead of using trace/det.".to_string(),
        },
    )
    .await
    .unwrap();
    assert!(appealed.appealed);
    assert!(appealed.is_correct);
    assert!((appealed.score - 1.0).abs() < 1e-6);
}

#[tokio::test]
async fn t2_m3_03_1_submit_attempt_unknown_question_not_found() {
    let (_dir, state) = setup_m3a_state();
    let err = question_submit_attempt(
        &state,
        QuestionSubmitRequest {
            question_id: "nonexistent-question-id".to_string(),
            answer_json: "\"A\"".to_string(),
        },
    )
    .await
    .unwrap_err();
    assert!(
        matches!(err.code, "question_not_found" | "not_found" | "invalid_input"),
        "Unexpected error code: {}",
        err.code
    );
}

#[tokio::test]
async fn t2_m3_03_2_appeal_unknown_attempt_or_blank_reason_rejected() {
    let (_dir, state) = setup_m3a_state();
    let err_missing = attempt_appeal(
        &state,
        AttemptAppealRequest {
            attempt_id: "nonexistent-attempt".to_string(),
            reason: "Valid reason".to_string(),
        },
    )
    .await
    .unwrap_err();
    assert!(matches!(err_missing.code, "attempt_not_found" | "not_found" | "invalid_input"));

    let err_blank = attempt_appeal(
        &state,
        AttemptAppealRequest {
            attempt_id: "any-attempt".to_string(),
            reason: "   ".to_string(),
        },
    )
    .await
    .unwrap_err();
    assert_eq!(err_blank.code, "invalid_input");
}

#[tokio::test]
async fn t2_m3_03_3_objective_case_whitespace_and_invalid_difficulty() {
    let (_dir, state) = setup_m3a_state();
    let (course_id, q_id) = {
        let conn = state.db.lock().unwrap();
        let (course_id, _, _) = seed_course_with_kp_and_chunk(&conn, "Normalization");
        let q_id = Uuid::now_v7().to_string();
        let now = 1_760_000_000_000i64;
        conn.execute(
            "INSERT INTO question (id, course_id, kind, difficulty, stem, options_json, answer_key, created_at, updated_at)
             VALUES (?1, ?2, 'tf', 'basic', 'Normalized TF', '[\"True\",\"False\"]', 'True', ?3, ?3)",
            params![q_id, course_id, now],
        )
        .unwrap();
        (course_id, q_id)
    };

    let att = question_submit_attempt(
        &state,
        QuestionSubmitRequest {
            question_id: q_id,
            answer_json: serde_json::json!("  true  ").to_string(),
        },
    )
    .await
    .unwrap();
    assert!(att.is_correct, "Objective grader should normalize whitespace and case");

    let filtered = questions_list(
        &state.db.lock().unwrap(),
        Some(&course_id),
        None,
        Some("unknown_tier"),
    )
    .unwrap();
    assert!(filtered.is_empty());
}
