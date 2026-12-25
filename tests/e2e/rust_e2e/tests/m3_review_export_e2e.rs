//! M3-B Rust Backend E2E Tests: M3-04 (Mistakes + Photo/OCR), M3-05 (Mastery, Graph, Cram, FSRS),
//! M3-06 (Daily Scheduler + Today's Tasks), M3-07 (Anki .apkg/CSV + Mindmap Markmap/XMind/OPML).
//!
//! Activated under `--features m3_b`.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use knowstar_lib::db::open_db;
use knowstar_lib::export::ExportFormat;
use knowstar_lib::export::anki::{AnkiApkgCard, AnkiExportFormat, ExportAnkiRequest, export_anki, write_apkg_file};
use knowstar_lib::export::mindmap::{ExportMindmapRequest, MindmapFormat, export_mindmap};
use knowstar_lib::learning::mastery::{build_mastery_summary_sorted, compute_kp_mastery_for_ids};
use knowstar_lib::learning::{
    MistakeCreateFromImageRequest, MistakeExportRequest, MistakeListFilter,
    MistakeUpdateStatusRequest, QuestionSubmitRequest, home_today_tasks, knowledge_graph_get,
    mistake_create_from_image, mistake_export, mistake_update_status, mistakes_list,
    plan_generate_schedule, question_submit_attempt, questions_list, review_due_cards,
    review_submit_rating,
};
use knowstar_lib::llm::ModelCaps;
use knowstar_lib::llm::gateway::LlmGateway;
use knowstar_lib::materials::{StudyPlanInput, course_create, plan_upsert};
use knowstar_lib::providers::{
    ProviderInput, ProviderKind, save_fetched_models, set_model_caps, upsert_provider,
};
use knowstar_lib::secrets::MemoryStore;
use knowstar_lib::settings::{AppSettings, ModelRef, ModelRole, Theme, set_settings};
use knowstar_lib::sidecar::SidecarManager;
use knowstar_lib::skills::seed_builtin_skills;
use knowstar_lib::state::AppState;
use knowstar_lib::tasks::{
    RunSkillRequest, artifacts_list, noop_emitter, run_skill_task_to_completion,
};
use rusqlite::{Connection, params};
use tempfile::tempdir;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};
use zip::ZipArchive;

static SIDECAR_SEM: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

fn setup_m3b_state() -> (tempfile::TempDir, Arc<AppState>) {
    let dir = tempdir().unwrap();
    let data_dir = dir.path().join("app_data");
    std::fs::create_dir_all(&data_dir).unwrap();
    let conn = open_db(&data_dir.join("knowstar.db")).unwrap();
    seed_builtin_skills(&conn).unwrap();
    let http = knowstar_lib::http_client();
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

async fn setup_m3b_sidecar_state() -> (
    tempfile::TempDir,
    Arc<AppState>,
    tokio::sync::SemaphorePermit<'static>,
) {
    let permit = SIDECAR_SEM.acquire().await.unwrap();
    let (dir, state) = setup_m3b_state();
    (dir, state, permit)
}

fn configure_mock_llm_roles(state: &Arc<AppState>, base_url: &str) {
    let mut conn = state.db.lock().unwrap();
    let prov = upsert_provider(
        &conn,
        state.secrets.as_ref(),
        ProviderInput {
            id: None,
            name: "M3BMock".to_string(),
            kind: ProviderKind::OpenaiCompatible,
            base_url: base_url.to_string(),
            api_key: Some("sk-m3b".to_string()),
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
            provider_id: prov.id.clone(),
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

fn seed_course_and_two_kps(conn: &Connection, title: &str) -> (String, String, String) {
    let course = course_create(conn, title, None).unwrap();
    let kp1 = Uuid::now_v7().to_string();
    let kp2 = Uuid::now_v7().to_string();
    let now = 1_760_000_000_000i64;
    conn.execute(
        "INSERT INTO knowledge_point (id, course_id, title, summary, created_at, updated_at)
         VALUES (?1, ?2, 'Limits and Continuity', 'Limit definitions and laws', ?3, ?3)",
        params![kp1, course.id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO knowledge_point (id, course_id, title, summary, created_at, updated_at)
         VALUES (?1, ?2, 'Eigenvalues and Spectral Theorem', 'Characteristic equation det(A-lambda I)=0', ?3, ?3)",
        params![kp2, course.id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO knowledge_point_prereq (kp_id, prereq_kp_id, strength) VALUES (?1, ?2, 1.0)",
        params![kp2, kp1],
    )
    .unwrap();
    (course.id, kp1, kp2)
}

fn openai_chat_json(content: &str) -> serde_json::Value {
    serde_json::json!({
        "id": "chatcmpl-m3b",
        "object": "chat.completion",
        "choices": [{
            "index": 0,
            "message": { "role": "assistant", "content": content },
            "finish_reason": "stop"
        }],
        "usage": { "prompt_tokens": 100, "completion_tokens": 50, "total_tokens": 150 }
    })
}

// ---------------------------------------------------------------------------
// M3-04: Stage 4 Mistakes Notebook & Photo/OCR — Tier 1 (3) & Tier 2 (3)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn t1_m3_04_1_wrong_attempt_auto_captures_mistake() {
    let (_dir, state) = setup_m3b_state();
    let (course_id, kp1, _) = {
        let conn = state.db.lock().unwrap();
        seed_course_and_two_kps(&conn, "Auto Mistake")
    };
    let q_id = Uuid::now_v7().to_string();
    let now = 1_760_000_000_000i64;
    {
        let conn = state.db.lock().unwrap();
        conn.execute(
            "INSERT INTO question (id, course_id, kind, difficulty, stem, options_json, answer_key, created_at, updated_at)
             VALUES (?1, ?2, 'mcq', 'basic', 'Derivative of sin(2x)?', '[\"2cos(2x)\",\"cos(2x)\"]', '2cos(2x)', ?3, ?3)",
            params![q_id, course_id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO question_kp (question_id, kp_id) VALUES (?1, ?2)",
            params![q_id, kp1],
        )
        .unwrap();
    }

    let attempt = question_submit_attempt(
        &state,
        QuestionSubmitRequest {
            question_id: q_id.clone(),
            answer_json: serde_json::json!("cos(2x)").to_string(),
        },
    )
    .await
    .unwrap();
    assert!(!attempt.is_correct);

    let mistakes = mistakes_list(
        &state.db.lock().unwrap(),
        &MistakeListFilter {
            course_id: Some(course_id.clone()),
            status: Some("open".to_string()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(mistakes.len(), 1);
    assert_eq!(mistakes[0].question_id.as_deref(), Some(q_id.as_str()));
    assert_eq!(mistakes[0].status, "open");
}

#[tokio::test]
async fn t1_m3_04_2_mistakes_classify_and_variant_skills() {
    let (_dir, state) = setup_m3b_state();
    let server = MockServer::start().await;
    configure_mock_llm_roles(&state, &server.uri());
    let (course_id, kp1, mistake_id) = {
        let conn = state.db.lock().unwrap();
        let (cid, kp1, _) = seed_course_and_two_kps(&conn, "Classify & Variant");
        let mid = Uuid::now_v7().to_string();
        let now = 1_760_000_000_000i64;
        conn.execute(
            "INSERT INTO mistake (id, course_id, kp_id, status, stem, created_at, updated_at)
             VALUES (?1, ?2, ?3, 'open', 'Forgot chain rule factor 2 in sin(2x)', ?4, ?4)",
            params![mid, cid, kp1, now],
        )
        .unwrap();
        (cid, kp1, mid)
    };

    let classify_json = serde_json::json!({
        "error_type": "method_unknown",
        "error_reason": "chain_rule_factor_omitted",
        "diagnosis": "Student differentiated outer function but skipped inner derivative."
    })
    .to_string();
    let variant_json = serde_json::json!({
        "questions": [{
            "kp_id": kp1,
            "kind": "mcq",
            "difficulty": "intermediate",
            "stem": "What is the derivative of cos(3x)?",
            "options": ["-3sin(3x)", "-sin(3x)"],
            "answer_key": "-3sin(3x)"
        }]
    })
    .to_string();

    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(openai_chat_json(&classify_json)))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(openai_chat_json(&variant_json)))
        .mount(&server)
        .await;

    let t1 = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.mistakes.classify".to_string(),
            scope_kind: "mistake".to_string(),
            scope_id: mistake_id.clone(),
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
    assert_eq!(t1.status.as_str(), "completed");

    let mistakes = mistakes_list(
        &state.db.lock().unwrap(),
        &MistakeListFilter {
            course_id: Some(course_id.clone()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        mistakes[0].error_reason.as_deref(),
        Some("chain_rule_factor_omitted")
    );

    let t2 = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.mistakes.variant".to_string(),
            scope_kind: "mistake".to_string(),
            scope_id: mistake_id,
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
    assert_eq!(t2.status.as_str(), "completed");

    let variants =
        questions_list(&state.db.lock().unwrap(), Some(&course_id), Some(&kp1), None).unwrap();
    assert!(
        variants.iter().any(|q| q.stem.contains("cos(3x)")),
        "Expected ks.mistakes.variant to persist variant question, got: {:?}",
        variants.iter().map(|q| &q.stem).collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn t1_m3_04_3_mistake_create_from_image_and_status_update() {
    let (dir, state, _permit) = setup_m3b_sidecar_state().await;
    let fx = generate_fixtures_to(&dir.path().join("fx"));
    let (course_id, kp1, _) = {
        let conn = state.db.lock().unwrap();
        seed_course_and_two_kps(&conn, "Photo OCR Mistake")
    };

    let created = mistake_create_from_image(
        &state,
        MistakeCreateFromImageRequest {
            course_id: course_id.clone(),
            kp_id: Some(kp1),
            image_path: fx["mistake_photo_png"].to_string_lossy().to_string(),
            notes: Some("arithmetic_mistake".to_string()),
        },
    )
    .await
    .unwrap();
    assert_eq!(created.mistake.status, "open");
    assert!(
        created.mistake.stem.contains("2x")
            || created.mistake.stem.contains("2X")
            || created.mistake.stem.contains("17"),
        "Expected OCR extracted math text in mistake stem, got: {}",
        created.mistake.stem
    );

    let updated = mistake_update_status(
        &state.db.lock().unwrap(),
        MistakeUpdateStatusRequest {
            mistake_id: created.mistake.id.clone(),
            status: Some("resolved".to_string()),
            notes: None,
            error_type: None,
            error_reason: None,
            diagnosis: None,
            kp_id: None,
        },
    )
    .unwrap();
    assert_eq!(updated.status, "resolved");
}

#[tokio::test]
async fn t2_m3_04_1_mistake_from_missing_or_corrupt_image_fails_cleanly() {
    let (dir, state, _permit) = setup_m3b_sidecar_state().await;
    let fx = generate_fixtures_to(&dir.path().join("fx"));
    let (course_id, _, _) = {
        let conn = state.db.lock().unwrap();
        seed_course_and_two_kps(&conn, "Missing/Corrupt Photo")
    };

    let err_missing = mistake_create_from_image(
        &state,
        MistakeCreateFromImageRequest {
            course_id: course_id.clone(),
            kp_id: None,
            image_path: dir.path().join("does_not_exist.png").to_string_lossy().to_string(),
            notes: None,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(err_missing.code, "file_not_found");

    let err_corrupt = mistake_create_from_image(
        &state,
        MistakeCreateFromImageRequest {
            course_id: course_id.clone(),
            kp_id: None,
            image_path: fx["corrupt_png"].to_string_lossy().to_string(),
            notes: None,
        },
    )
    .await
    .unwrap_err();
    assert!(matches!(err_corrupt.code, "ocr_failed" | "parse_failed" | "invalid_input"));
    assert!(
        mistakes_list(
            &state.db.lock().unwrap(),
            &MistakeListFilter {
                course_id: Some(course_id.clone()),
                ..Default::default()
            },
        )
        .unwrap()
        .is_empty()
    );
}

#[tokio::test]
async fn t2_m3_04_2_mistake_blank_image_ocr_fallback() {
    let (dir, state, _permit) = setup_m3b_sidecar_state().await;
    let fx = generate_fixtures_to(&dir.path().join("fx"));
    let (course_id, _, _) = {
        let conn = state.db.lock().unwrap();
        seed_course_and_two_kps(&conn, "Blank OCR Photo")
    };

    let res = mistake_create_from_image(
        &state,
        MistakeCreateFromImageRequest {
            course_id: course_id.clone(),
            kp_id: None,
            image_path: fx["ocr_blank_png"].to_string_lossy().to_string(),
            notes: None,
        },
    )
    .await;
    match res {
        Ok(m) => assert_eq!(m.mistake.course_id, course_id),
        Err(e) => assert!(matches!(e.code, "ocr_failed" | "invalid_input")),
    }
}

#[test]
fn t2_m3_04_3_mistake_update_unknown_id_or_invalid_status() {
    let (_dir, state) = setup_m3b_state();
    let conn = state.db.lock().unwrap();
    let (course_id, _, _) = seed_course_and_two_kps(&conn, "Mistake Update Error");
    let mid = Uuid::now_v7().to_string();
    let now = 1_760_000_000_000i64;
    conn.execute(
        "INSERT INTO mistake (id, course_id, status, stem, created_at, updated_at)
         VALUES (?1, ?2, 'open', 'Sample', ?3, ?3)",
        params![mid, course_id, now],
    )
    .unwrap();

    let err_missing = mistake_update_status(
        &conn,
        MistakeUpdateStatusRequest {
            mistake_id: "unknown-mistake-id".to_string(),
            status: Some("resolved".to_string()),
            notes: None,
            error_type: None,
            error_reason: None,
            diagnosis: None,
            kp_id: None,
        },
    )
    .unwrap_err();
    assert!(matches!(err_missing.code, "mistake_not_found" | "not_found" | "invalid_input"));

    let err_status = mistake_update_status(
        &conn,
        MistakeUpdateStatusRequest {
            mistake_id: mid,
            status: Some("bogus_status".to_string()),
            notes: None,
            error_type: None,
            error_reason: None,
            diagnosis: None,
            kp_id: None,
        },
    )
    .unwrap_err();
    assert_eq!(err_status.code, "invalid_input");
}

// ---------------------------------------------------------------------------
// M3-05: Stage 5 Review: Mastery, Graph, Cram, Flashcards & FSRS — Tier 1 (3) & Tier 2 (3)
// ---------------------------------------------------------------------------

#[test]
fn t1_m3_05_1_mastery_and_knowledge_graph_get() {
    let (_dir, state) = setup_m3b_state();
    let conn = state.db.lock().unwrap();
    let (course_id, kp1, kp2) = seed_course_and_two_kps(&conn, "Mastery Graph");
    let q1 = Uuid::now_v7().to_string();
    let q2 = Uuid::now_v7().to_string();
    let now = 1_760_000_000_000i64;

    for (qid, kpid, correct) in [(&q1, &kp1, 1), (&q2, &kp2, 0)] {
        conn.execute(
            "INSERT INTO question (id, course_id, kind, difficulty, stem, options_json, answer_key, created_at, updated_at)
             VALUES (?1, ?2, 'mcq', 'basic', 'Q', '[\"A\"]', 'A', ?3, ?3)",
            params![qid, course_id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO question_kp (question_id, kp_id) VALUES (?1, ?2)",
            params![qid, kpid],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO attempt (id, question_id, answer_json, is_correct, score, feedback, created_at, updated_at)
             VALUES (?1, ?2, '\"A\"', ?3, ?4, 'F', ?5, ?5)",
            params![Uuid::now_v7().to_string(), qid, correct, correct as f64, now],
        )
        .unwrap();
    }

    let graph = knowledge_graph_get(&conn, &course_id).unwrap();
    assert_eq!(graph.nodes.len(), 2);
    assert_eq!(graph.edges.len(), 1);
    let n1 = graph.nodes.iter().find(|n| n.id == kp1).unwrap();
    let n2 = graph.nodes.iter().find(|n| n.id == kp2).unwrap();
    assert!(n1.mastery_score > n2.mastery_score, "Correct KP should have higher mastery than failed KP");
}

#[tokio::test]
async fn t1_m3_05_2_cram_sheet_and_flashcards_skills() {
    let (_dir, state) = setup_m3b_state();
    let server = MockServer::start().await;
    configure_mock_llm_roles(&state, &server.uri());
    let (course_id, kp1, _) = {
        let conn = state.db.lock().unwrap();
        seed_course_and_two_kps(&conn, "Cram & Flashcards")
    };

    let cram_md = "# Cram Sheet\n\n> [!IMPORTANT]\n> $\\det(A - \\lambda I) = 0$";
    let cards_json = serde_json::json!({
        "flashcards": [
            { "kp_id": kp1, "front": "Limit of sin(x)/x as x->0", "back": "1", "tags": ["limits"] },
            { "kp_id": kp1, "front": "Squeeze theorem", "back": "g(x)<=f(x)<=h(x) implies limit equality", "tags": ["limits"] }
        ]
    })
    .to_string();

    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(openai_chat_json(cram_md)))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(openai_chat_json(&cards_json)))
        .mount(&server)
        .await;

    let t_cram = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.review.cram-sheet".to_string(),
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
    assert_eq!(t_cram.status.as_str(), "completed");

    let t_cards = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.review.flashcards".to_string(),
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
    assert_eq!(t_cards.status.as_str(), "completed");

    let conn = state.db.lock().unwrap();
    assert!(!artifacts_list(&conn, Some(&course_id), None, None, Some("review")).unwrap().is_empty());
    let due = review_due_cards(&conn, Some(&course_id), None, Some(20), None).unwrap();
    assert_eq!(due.len(), 2);
}

#[test]
fn t1_m3_05_3_fsrs_due_cards_and_rating_log() {
    let (_dir, state) = setup_m3b_state();
    let mut conn = state.db.lock().unwrap();
    let (course_id, kp1, _) = seed_course_and_two_kps(&conn, "FSRS Progression");
    let rc_id = Uuid::now_v7().to_string();
    let now = 1_760_000_000_000i64;
    conn.execute(
        "INSERT INTO review_card (id, course_id, kp_id, front, back, state, reps, stability, difficulty, due_at, created_at, updated_at)
         VALUES (?1, ?2, ?3, 'Eigenvalue eqn', 'det(A - lambda I) = 0', 'new', 0, 0.0, 0.0, ?4, ?4, ?4)",
        params![rc_id, course_id, kp1, now - 1_000],
    )
    .unwrap();

    let due = review_due_cards(&conn, Some(&course_id), None, Some(10), None).unwrap();
    assert_eq!(due.len(), 1);

    let updated = review_submit_rating(&mut conn, &rc_id, 3).unwrap();
    assert_eq!(updated.card.reps, 1);
    assert!(updated.card.stability > 0.0);
    assert!(updated.card.due_at > now);

    let logs: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM review_log WHERE card_id = ?1",
            params![rc_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(logs, 1);
}

#[test]
fn t2_m3_05_1_review_rating_out_of_range_rejected() {
    let (_dir, state) = setup_m3b_state();
    let mut conn = state.db.lock().unwrap();
    let (course_id, kp1, _) = seed_course_and_two_kps(&conn, "FSRS Rating Bounds");
    let rc_id = Uuid::now_v7().to_string();
    let now = 1_760_000_000_000i64;
    conn.execute(
        "INSERT INTO review_card (id, course_id, kp_id, front, back, state, reps, stability, difficulty, due_at, created_at, updated_at)
         VALUES (?1, ?2, ?3, 'F', 'B', 'new', 0, 1.0, 5.0, ?4, ?4, ?4)",
        params![rc_id, course_id, kp1, now],
    )
    .unwrap();

    assert_eq!(review_submit_rating(&mut conn, &rc_id, 0).unwrap_err().code, "invalid_input");
    assert_eq!(review_submit_rating(&mut conn, &rc_id, 5).unwrap_err().code, "invalid_input");
    let missing_err = review_submit_rating(&mut conn, "unknown-card", 3).unwrap_err();
    assert!(matches!(
        missing_err.code,
        "review_card_not_found" | "card_not_found" | "not_found" | "invalid_input"
    ));
}

#[test]
fn t2_m3_05_2_review_due_cards_limit_zero_and_no_due_cards() {
    let (_dir, state) = setup_m3b_state();
    let conn = state.db.lock().unwrap();
    let (course_id, kp1, _) = seed_course_and_two_kps(&conn, "Future Due Deck");
    let future_ts = chrono_future_ms(30);
    conn.execute(
        "INSERT INTO review_card (id, course_id, kp_id, front, back, state, reps, stability, difficulty, due_at, created_at, updated_at)
         VALUES (?1, ?2, ?3, 'Future', 'Card', 'review', 2, 10.0, 4.0, ?4, ?4, ?4)",
        params![Uuid::now_v7().to_string(), course_id, kp1, future_ts],
    )
    .unwrap();

    let due = review_due_cards(&conn, Some(&course_id), None, Some(10), None).unwrap();
    assert!(due.is_empty(), "Future-due card must not appear in due list");

    let limit_zero = review_due_cards(&conn, Some(&course_id), None, Some(0), None).unwrap();
    assert!(limit_zero.is_empty());

    let due_id = Uuid::now_v7().to_string();
    let past_ts = chrono_future_ms(-1);
    conn.execute(
        "INSERT INTO review_card (id, course_id, kp_id, front, back, state, reps, stability, difficulty, due_at, created_at, updated_at)
         VALUES (?1, ?2, ?3, 'Due Now', 'Card', 'new', 0, 0.0, 0.0, ?4, ?4, ?4)",
        params![due_id, course_id, kp1, past_ts],
    )
    .unwrap();

    let limit_zero_with_due =
        review_due_cards(&conn, Some(&course_id), None, Some(0), None).unwrap();
    assert!(
        limit_zero_with_due.is_empty(),
        "limit=Some(0) must return 0 rows even when due cards exist"
    );

    let limit_zero_upcoming =
        review_due_cards(&conn, Some(&course_id), None, Some(0), Some(true)).unwrap();
    assert!(
        limit_zero_upcoming.is_empty(),
        "limit=Some(0) must return 0 rows even with include_upcoming=true"
    );

    let limit_one = review_due_cards(&conn, Some(&course_id), None, Some(1), None).unwrap();
    assert_eq!(limit_one.len(), 1);
    assert_eq!(limit_one[0].id, due_id);
}

fn chrono_future_ms(days: i64) -> i64 {
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    now_ms + days * 86_400_000
}

#[test]
fn t2_m3_05_3_knowledge_graph_empty_or_cyclic_prereqs_safe() {
    let (_dir, state) = setup_m3b_state();
    let conn = state.db.lock().unwrap();
    let empty_course = course_create(&conn, "Empty Graph", None).unwrap();
    let empty_g = knowledge_graph_get(&conn, &empty_course.id).unwrap();
    assert!(empty_g.nodes.is_empty() && empty_g.edges.is_empty());

    let (cid, kp1, kp2) = seed_course_and_two_kps(&conn, "Cyclic Prereqs");
    // Create reverse edge kp1 -> kp2 to form 2-cycle
    conn.execute(
        "INSERT INTO knowledge_point_prereq (kp_id, prereq_kp_id, strength) VALUES (?1, ?2, 0.8)",
        params![kp1, kp2],
    )
    .unwrap();
    let cyclic_g = knowledge_graph_get(&conn, &cid).unwrap();
    assert_eq!(cyclic_g.nodes.len(), 2);
    assert_eq!(cyclic_g.edges.len(), 2);
}

#[test]
fn t2_m3_05_6_single_kp_mastery_graph_and_schedule() {
    let (_dir, state) = setup_m3b_state();
    let mut conn = state.db.lock().unwrap();
    let course = course_create(&conn, "Single KP Course", None).unwrap();
    let kp1 = Uuid::now_v7().to_string();
    let now = chrono_future_ms(0);
    conn.execute(
        "INSERT INTO knowledge_point (id, course_id, title, summary, difficulty, importance, created_at, updated_at)
         VALUES (?1, ?2, 'Single Boundary KP', 'Isolated single KP', 2, 5, ?3, ?3)",
        params![kp1, course.id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO review_card (id, course_id, kp_id, front, back, state, reps, stability, difficulty, due_at, created_at, updated_at)
         VALUES (?1, ?2, ?3, 'Single Q', 'Single A', 'review', 1, 7.0, 5.0, ?4, ?5, ?5)",
        params![Uuid::now_v7().to_string(), course.id, kp1, now - 60_000, now],
    )
    .unwrap();

    let metrics = compute_kp_mastery_for_ids(&conn, std::slice::from_ref(&kp1), now).unwrap();
    assert_eq!(metrics.len(), 1);
    assert_eq!(metrics.get(&kp1).unwrap().due_card_count, 1);

    let graph = knowledge_graph_get(&conn, &course.id).unwrap();
    assert_eq!(graph.nodes.len(), 1);
    assert_eq!(graph.nodes[0].id, kp1);
    assert_eq!(graph.nodes[0].due_card_count, 1);
    assert!(graph.edges.is_empty());

    let summary = build_mastery_summary_sorted(&conn, Some(&course.id), None, None).unwrap();
    assert_eq!(summary.len(), 1);
    assert_eq!(summary[0].kp_id, kp1);

    let plan = plan_upsert(
        &mut conn,
        StudyPlanInput {
            id: None,
            title: "Single KP Plan".to_string(),
            goal: None,
            deadline: Some(chrono_future_ms(5)),
            course_id: Some(course.id.clone()),
            material_ids: vec![],
        },
    )
    .unwrap();
    let schedule = plan_generate_schedule(&mut conn, &plan.id).unwrap();
    assert!(!schedule.is_empty());
    assert!(schedule.iter().any(|t| t.kp_id.as_deref() == Some(kp1.as_str())));
}

// ---------------------------------------------------------------------------
// M3-06: Daily Learning Plan Scheduler — Tier 1 (3) & Tier 2 (3)
// ---------------------------------------------------------------------------

#[test]
fn t1_m3_06_1_plan_generate_schedule_persists_daily_tasks() {
    let (_dir, state) = setup_m3b_state();
    let mut conn = state.db.lock().unwrap();
    let (course_id, _, _) = seed_course_and_two_kps(&conn, "Scheduled Course");
    let deadline = chrono_future_ms(7);
    let plan = plan_upsert(
        &mut conn,
        StudyPlanInput {
            id: None,
            title: "7-Day Finals Sprint".to_string(),
            goal: Some("Cover all KPs".to_string()),
            deadline: Some(deadline),
            course_id: Some(course_id),
            material_ids: vec![],
        },
    )
    .unwrap();

    let tasks = plan_generate_schedule(&mut conn, &plan.id).unwrap();
    assert!(!tasks.is_empty(), "Expected generated daily tasks");
    let stages: std::collections::HashSet<&str> = tasks.iter().map(|t| t.stage.as_str()).collect();
    assert!(stages.len() >= 2, "Expected tasks spanning multiple learning stages");
}

#[test]
fn t1_m3_06_2_home_today_tasks_returns_due_items() {
    let (_dir, state) = setup_m3b_state();
    let mut conn = state.db.lock().unwrap();
    let (course_id, _, _) = seed_course_and_two_kps(&conn, "Today Tasks Course");
    let plan = plan_upsert(
        &mut conn,
        StudyPlanInput {
            id: None,
            title: "Active Plan".to_string(),
            goal: None,
            deadline: Some(chrono_future_ms(3)),
            course_id: Some(course_id),
            material_ids: vec![],
        },
    )
    .unwrap();
    plan_generate_schedule(&mut conn, &plan.id).unwrap();
    let today = home_today_tasks(&conn, None).unwrap();
    assert!(!today.is_empty(), "Expected today's scheduled tasks on HomePage");
}

#[test]
fn t1_m3_06_3_schedule_regeneration_replaces_or_updates_cleanly() {
    let (_dir, state) = setup_m3b_state();
    let mut conn = state.db.lock().unwrap();
    let (course_id, _, _) = seed_course_and_two_kps(&conn, "Regenerate Plan");
    let plan = plan_upsert(
        &mut conn,
        StudyPlanInput {
            id: None,
            title: "Regen Plan".to_string(),
            goal: None,
            deadline: Some(chrono_future_ms(5)),
            course_id: Some(course_id),
            material_ids: vec![],
        },
    )
    .unwrap();
    let first = plan_generate_schedule(&mut conn, &plan.id).unwrap();
    let second = plan_generate_schedule(&mut conn, &plan.id).unwrap();
    assert_eq!(first.len(), second.len(), "Regeneration should not leave orphaned duplicates");
}

#[test]
fn t2_m3_06_1_schedule_unknown_plan_returns_not_found() {
    let (_dir, state) = setup_m3b_state();
    let err = plan_generate_schedule(&mut state.db.lock().unwrap(), "missing-plan-id").unwrap_err();
    assert_eq!(err.code, "plan_not_found");
}

#[test]
fn t2_m3_06_2_schedule_past_deadline_or_null_deadline() {
    let (_dir, state) = setup_m3b_state();
    let mut conn = state.db.lock().unwrap();
    let (course_id, _, _) = seed_course_and_two_kps(&conn, "Edge Deadlines");

    let past_plan = plan_upsert(
        &mut conn,
        StudyPlanInput {
            id: None,
            title: "Past Deadline".to_string(),
            goal: None,
            deadline: Some(chrono_future_ms(-2)),
            course_id: Some(course_id.clone()),
            material_ids: vec![],
        },
    )
    .unwrap();
    let past_tasks = plan_generate_schedule(&mut conn, &past_plan.id).unwrap();
    assert!(!past_tasks.is_empty());

    let null_plan = plan_upsert(
        &mut conn,
        StudyPlanInput {
            id: None,
            title: "No Deadline".to_string(),
            goal: None,
            deadline: None,
            course_id: Some(course_id),
            material_ids: vec![],
        },
    )
    .unwrap();
    let null_tasks = plan_generate_schedule(&mut conn, &null_plan.id).unwrap();
    assert!(!null_tasks.is_empty());
}

#[test]
fn t2_m3_06_3_schedule_empty_plan_materials() {
    let (_dir, state) = setup_m3b_state();
    let mut conn = state.db.lock().unwrap();
    let empty_plan = plan_upsert(
        &mut conn,
        StudyPlanInput {
            id: None,
            title: "Empty Plan".to_string(),
            goal: None,
            deadline: Some(chrono_future_ms(5)),
            course_id: None,
            material_ids: vec![],
        },
    )
    .unwrap();
    let res = plan_generate_schedule(&mut conn, &empty_plan.id);
    assert!(res.is_ok());
}

// ---------------------------------------------------------------------------
// M3-07: Anki & Mindmap Export — Tier 1 & Tier 2
// ---------------------------------------------------------------------------

fn native_card(front: &str, back: &str) -> AnkiApkgCard {
    AnkiApkgCard {
        id: None,
        front: front.to_string(),
        back: back.to_string(),
        tags: vec!["math".to_string()],
        deck: None,
    }
}

fn read_apkg_notes(path: &Path) -> Vec<(String, String)> {
    let mut archive = ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
    let media: serde_json::Value = serde_json::from_reader(archive.by_name("media").unwrap()).unwrap();
    assert_eq!(media, serde_json::json!({}));
    let mut db = Vec::new();
    archive.by_name("collection.anki2").unwrap().read_to_end(&mut db).unwrap();
    let database = path.with_extension("anki2");
    std::fs::write(&database, db).unwrap();
    let conn = Connection::open(database).unwrap();
    let mut stmt = conn.prepare("SELECT flds, tags FROM notes JOIN cards ON cards.nid = notes.id").unwrap();
    stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap()
        .collect::<Result<_, _>>().unwrap()
}

#[test]
fn t1_m3_07_1_native_package_structure() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("deck.apkg");
    let cards = [native_card("A", "B"), native_card("C", "D")];
    let (count, bytes) = write_apkg_file("Deck", &cards, &path).unwrap();
    assert_eq!(count, 2);
    assert_eq!(bytes, path.metadata().unwrap().len());
    let notes = read_apkg_notes(&path);
    assert_eq!(notes.len(), 2);
    assert!(notes.iter().all(|(_, tags)| tags.trim() == "math"));
}

#[test]
fn t1_m3_07_2_native_package_bilingual_math() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("deck.apkg");
    let question = "Eigenvalue \u{7279}\u{5f81}\u{503c}";
    let card = native_card(question, r"$A v = \lambda v$");
    write_apkg_file("Deck", &[card], &path).unwrap();
    let notes = read_apkg_notes(&path);
    let (front, back) = notes[0].0.split_once('\x1f').unwrap();
    assert!(front.contains(question), "{front}");
    assert!(back.contains(r"A v = \lambda v"), "{back}");
}

#[test]
fn t1_m3_07_3_native_package_stateless_calls() {
    let dir = tempdir().unwrap();
    let first = dir.path().join("nested/decks/first.apkg");
    let second = first.with_file_name("second.apkg");
    write_apkg_file("Deck", &[native_card("Alpha", "A")], &first).unwrap();
    write_apkg_file("Deck", &[native_card("Beta", "B")], &second).unwrap();
    let a = read_apkg_notes(&first);
    let b = read_apkg_notes(&second);
    assert_eq!((a.len(), b.len()), (1, 1));
    assert!(a[0].0.contains("Alpha") && !a[0].0.contains("Beta"));
    assert!(b[0].0.contains("Beta") && !b[0].0.contains("Alpha"));
}

#[test]
fn t2_m3_07_1_native_package_empty_cards() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("empty.apkg");
    assert_eq!(write_apkg_file("Deck", &[], &path).unwrap_err().code, "invalid_input");
    assert!(!path.exists());
}

#[test]
fn t2_m3_07_2_native_package_invalid_path_recovery() {
    let dir = tempdir().unwrap();
    let bad = dir.path().join("bad.csv");
    let cards = [native_card("Alpha", "A")];
    assert_eq!(write_apkg_file("Deck", &cards, &bad).unwrap_err().code, "invalid_input");
    assert!(!bad.exists());
    let good = dir.path().join("good.apkg");
    write_apkg_file("Deck", &cards, &good).unwrap();
    assert_eq!(read_apkg_notes(&good).len(), 1);
}

#[test]
fn t2_m3_07_3_native_package_directory_output() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("directory.apkg");
    std::fs::create_dir(&path).unwrap();
    let err = write_apkg_file("Deck", &[native_card("Alpha", "A")], &path).unwrap_err();
    assert_eq!(err.code, "invalid_input");
    assert!(path.is_dir() && path.read_dir().unwrap().next().is_none());
}

#[tokio::test]
async fn t1_m3_07_4_rust_export_anki_csv_and_apkg() {
    let (dir, state, _permit) = setup_m3b_sidecar_state().await;
    let (course_id, kp1, _) = {
        let conn = state.db.lock().unwrap();
        let (cid, kp1, _) = seed_course_and_two_kps(&conn, "Anki Export");
        let now = 1_760_000_000_000i64;
        let fc_id = Uuid::now_v7().to_string();
        conn.execute(
            "INSERT INTO flashcard (id, course_id, kp_id, front, back, tags_json, created_at, updated_at)
             VALUES (?1, ?2, ?3, 'What is lim sin(x)/x?', '1', '[\"limits\"]', ?4, ?4)",
            params![fc_id, cid, kp1, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO review_card (id, course_id, flashcard_id, kp_id, front, back, state, reps, stability, difficulty, due_at, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, 'What is lim sin(x)/x?', '1', 'new', 0, 2.0, 5.0, ?5, ?5, ?5)",
            params![Uuid::now_v7().to_string(), cid, fc_id, kp1, now],
        )
        .unwrap();
        (cid, kp1, ())
    };
    let _ = kp1;

    let csv_path = dir.path().join("deck.csv");
    let csv_res = export_anki(
        &state,
        ExportAnkiRequest {
            course_id: Some(course_id.clone()),
            material_id: None,
            plan_id: None,
            kp_id: None,
            card_ids: None,
            format: AnkiExportFormat::Csv,
            output_path: csv_path.to_string_lossy().to_string(),
            title: Some("Calculus Deck".to_string()),
            deck_name: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(csv_res.card_count, 1);
    let csv_body = std::fs::read_to_string(&csv_path).unwrap();
    assert!(csv_body.contains("What is lim sin(x)/x?"));

    let apkg_path = dir.path().join("deck.apkg");
    let apkg_res = export_anki(
        &state,
        ExportAnkiRequest {
            course_id: Some(course_id),
            material_id: None,
            plan_id: None,
            kp_id: None,
            card_ids: None,
            format: AnkiExportFormat::Apkg,
            output_path: apkg_path.to_string_lossy().to_string(),
            title: Some("Calculus Deck".to_string()),
            deck_name: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(apkg_res.card_count, 1);
    let file = std::fs::File::open(&apkg_path).unwrap();
    let archive = ZipArchive::new(file).unwrap();
    assert!(!archive.is_empty());
}

#[test]
fn t1_m3_07_5_rust_export_mindmap_markmap_xmind_opml() {
    let (dir, state) = setup_m3b_state();
    let course_id = {
        let conn = state.db.lock().unwrap();
        let (cid, _, _) = seed_course_and_two_kps(&conn, "Mindmap Course");
        cid
    };

    let html_path = dir.path().join("graph.html");
    export_mindmap(
        &state,
        ExportMindmapRequest {
            course_id: Some(course_id.clone()),
            material_id: None,
            plan_id: None,
            format: MindmapFormat::MarkmapHtml,
            output_path: html_path.to_string_lossy().to_string(),
            title: None,
        },
    )
    .unwrap();
    let html = std::fs::read_to_string(&html_path).unwrap();
    assert!(
        html.contains("ks-mindmap-data")
            && html.contains("<svg")
            && html.contains("Limits and Continuity")
            && !html.contains("<script src=\"http")
    );

    let opml_path = dir.path().join("graph.opml");
    export_mindmap(
        &state,
        ExportMindmapRequest {
            course_id: Some(course_id.clone()),
            material_id: None,
            plan_id: None,
            format: MindmapFormat::Opml,
            output_path: opml_path.to_string_lossy().to_string(),
            title: None,
        },
    )
    .unwrap();
    let opml = std::fs::read_to_string(&opml_path).unwrap();
    assert!(opml.contains("<opml") && opml.contains("2.0") && opml.contains("Eigenvalues"));

    let xmind_path = dir.path().join("graph.xmind");
    export_mindmap(
        &state,
        ExportMindmapRequest {
            course_id: Some(course_id),
            material_id: None,
            plan_id: None,
            format: MindmapFormat::Xmind,
            output_path: xmind_path.to_string_lossy().to_string(),
            title: None,
        },
    )
    .unwrap();
    let mut zf = ZipArchive::new(std::fs::File::open(&xmind_path).unwrap()).unwrap();
    let mut content = String::new();
    zf.by_name("content.json").unwrap().read_to_string(&mut content).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&content).unwrap();
    assert!(parsed.to_string().contains("Limits and Continuity"));
}

#[test]
fn t2_m3_07_4_export_mindmap_invalid_format_or_empty_graph() {
    let (dir, state) = setup_m3b_state();
    let empty_course_id = {
        let conn = state.db.lock().unwrap();
        course_create(&conn, "Empty Mindmap", None).unwrap().id
    };

    let bad_json = serde_json::json!({
        "courseId": empty_course_id,
        "format": "unsupported_format",
        "outputPath": dir.path().join("bad.mm").to_string_lossy().to_string()
    })
    .to_string();
    assert!(serde_json::from_str::<ExportMindmapRequest>(&bad_json).is_err());

    let err = export_mindmap(
        &state,
        ExportMindmapRequest {
            course_id: None,
            material_id: None,
            plan_id: None,
            format: MindmapFormat::Opml,
            output_path: dir.path().join("missing_scope.opml").to_string_lossy().to_string(),
            title: None,
        },
    )
    .unwrap_err();
    assert_eq!(err.code, "invalid_input");

    let empty_opml = dir.path().join("empty.opml");
    export_mindmap(
        &state,
        ExportMindmapRequest {
            course_id: Some(empty_course_id),
            material_id: None,
            plan_id: None,
            format: MindmapFormat::Opml,
            output_path: empty_opml.to_string_lossy().to_string(),
            title: None,
        },
    )
    .unwrap();
    assert!(std::fs::read_to_string(&empty_opml).unwrap().contains("<opml"));
}

#[tokio::test]
async fn t2_m3_07_5_export_anki_empty_deck_or_unwritable_path() {
    let (dir, state) = setup_m3b_state();
    let empty_course_id = course_create(&state.db.lock().unwrap(), "Empty Anki", None).unwrap().id;

    let res_empty = export_anki(
        &state,
        ExportAnkiRequest {
            course_id: Some(empty_course_id.clone()),
            material_id: None,
            plan_id: None,
            kp_id: None,
            card_ids: None,
            format: AnkiExportFormat::Csv,
            output_path: dir.path().join("empty.csv").to_string_lossy().to_string(),
            title: None,
            deck_name: None,
        },
    )
    .await;
    match res_empty {
        Ok(r) => assert_eq!(r.card_count, 0),
        Err(e) => assert_eq!(e.code, "invalid_input"),
    }

    {
        let conn = state.db.lock().unwrap();
        let now = 1_760_000_000_000i64;
        conn.execute(
            "INSERT INTO flashcard (id, course_id, front, back, tags_json, created_at, updated_at)
             VALUES (?1, ?2, 'Q', 'A', '[]', ?3, ?3)",
            params![Uuid::now_v7().to_string(), empty_course_id, now],
        )
        .unwrap();
    }

    let empty_sel_err = export_anki(
        &state,
        ExportAnkiRequest {
            course_id: Some(empty_course_id.clone()),
            material_id: None,
            plan_id: None,
            kp_id: None,
            card_ids: Some(vec![]),
            format: AnkiExportFormat::Csv,
            output_path: dir.path().join("empty_selection.csv").to_string_lossy().to_string(),
            title: None,
            deck_name: None,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(empty_sel_err.code, "invalid_input");

    let blank_sel_err = export_anki(
        &state,
        ExportAnkiRequest {
            course_id: Some(empty_course_id.clone()),
            material_id: None,
            plan_id: None,
            kp_id: None,
            card_ids: Some(vec!["  ".to_string()]),
            format: AnkiExportFormat::Csv,
            output_path: dir.path().join("blank_selection.csv").to_string_lossy().to_string(),
            title: None,
            deck_name: None,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(blank_sel_err.code, "invalid_input");

    let err_dir = export_anki(
        &state,
        ExportAnkiRequest {
            course_id: Some(empty_course_id),
            material_id: None,
            plan_id: None,
            kp_id: None,
            card_ids: None,
            format: AnkiExportFormat::Csv,
            output_path: dir.path().to_string_lossy().to_string(),
            title: None,
            deck_name: None,
        },
    )
    .await
    .unwrap_err();
    assert!(matches!(
        err_dir.code,
        "export_failed" | "invalid_input" | "file_not_found" | "unknown"
    ));
}

#[tokio::test]
async fn t2_m3_04_4_mistake_export_pdf_handles_unescaped_at_identifiers_and_bracket_labels() {
    let (dir, state) = setup_m3b_state();
    let course_id = {
        let conn = state.db.lock().unwrap();
        let (cid, _, _) = seed_course_and_two_kps(&conn, "Mistake PDF @ Course");
        let now = 1_760_000_000_000i64;
        conn.execute(
            "INSERT INTO mistake (id, course_id, status, error_type, stem, error_reason, diagnosis, created_at, updated_at)
             VALUES (?1, ?2, 'open', 'concept_unclear',
                     'Explain Python @dataclass and Java @Override',
                     'Confused @property setter with field default',
                     'Review [@todo] checklist and support@example.com', ?3, ?3)",
            params![Uuid::now_v7().to_string(), cid, now],
        )
        .unwrap();
        cid
    };

    let pdf_path = dir.path().join("mistakes_at.pdf");
    let res = mistake_export(
        &state,
        MistakeExportRequest {
            course_id: Some(course_id),
            plan_id: None,
            status: None,
            error_type: None,
            mistake_ids: None,
            format: ExportFormat::Pdf,
            output_path: pdf_path.to_string_lossy().to_string(),
            include_citations: false,
            title: Some("Mistakes @ Export".to_string()),
        },
    )
    .await
    .expect("mistake_export(Pdf) must succeed with @identifier and [@label]");

    assert_eq!(res.format, ExportFormat::Pdf);
    assert!(res.bytes_written > 2000);
    assert!(std::fs::read(&pdf_path).unwrap().starts_with(b"%PDF-"));
}

#[tokio::test]
async fn t2_m3_07_6_export_anki_csv_normalizes_whitespace_and_dedups_tags() {
    let (dir, state) = setup_m3b_state();
    let course_id = {
        let conn = state.db.lock().unwrap();
        let (cid, kp1, _) = seed_course_and_two_kps(&conn, "Anki Tag Normalization");
        let now = 1_760_000_000_000i64;
        conn.execute(
            "INSERT INTO flashcard (id, course_id, kp_id, front, back, tags_json, created_at, updated_at)
             VALUES (?1, ?2, ?3, 'Define rank', 'Dimension of column space',
                     '[\"linear algebra\", \"matrix 101\", \"Linear Algebra\", \"  \"]', ?4, ?4)",
            params![Uuid::now_v7().to_string(), cid, kp1, now],
        )
        .unwrap();
        cid
    };

    let csv_path = dir.path().join("tags_norm.csv");
    let res = export_anki(
        &state,
        ExportAnkiRequest {
            course_id: Some(course_id),
            material_id: None,
            plan_id: None,
            kp_id: None,
            card_ids: None,
            format: AnkiExportFormat::Csv,
            output_path: csv_path.to_string_lossy().to_string(),
            title: None,
            deck_name: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(res.card_count, 1);

    let csv_body = std::fs::read_to_string(&csv_path).unwrap();
    let row = csv_body.lines().nth(1).expect("CSV data row");
    assert!(
        row.contains(",linear_algebra matrix_101,"),
        "Expected normalized tags 'linear_algebra matrix_101', got row: {row}"
    );
}
