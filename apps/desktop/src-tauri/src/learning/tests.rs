use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::future::BoxFuture;
use rusqlite::{Connection, params};
use tempfile::tempdir;
use tokio::sync::mpsc;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::db::{now_millis, open_db};
use crate::error::{AppError, AppResult};
use crate::learning::{
    AttemptAppealRequest, PracticeGenerateRequest, PracticeImportExamRequest, QuestionListFilter,
    QuestionSubmitRequest, attempt_appeal, attempts_list, practice_generate,
    practice_import_exam, preview_prereq_check, question_delete, question_get,
    question_submit_attempt, questions_list, questions_list_filtered,
};
use crate::llm::ModelCaps;
use crate::llm::gateway::{LlmGateway, RetryConfig};
use crate::llm::transport::DirectHttpTransport;
use crate::materials::import::EMBEDDING_DIM;
use crate::materials::{StudyPlanInput, course_create, course_delete, plan_upsert};
use crate::providers::{ProviderInput, ProviderKind, set_model_caps, upsert_provider};
use crate::secrets::MemoryStore;
use crate::settings::{AppSettings, ModelRef, ModelRole, Theme, set_settings};
use crate::sidecar::{
    DocBlock, DocSection, DocTree, EmbedParams, EmbedResponse, ExportAnkiParams,
    ExportAnkiResponse, OcrParams, OcrResponse, ParseParams, SidecarClient, SidecarInfo,
    SidecarManager, SidecarProgress,
};
use crate::skills::seed_builtin_skills;
use crate::state::AppState;
use crate::tasks::{RunSkillRequest, TaskStatus, noop_emitter, run_skill_task_to_completion, task_get};

struct StubExamSidecar;

impl SidecarClient for StubExamSidecar {
    fn ping(&self) -> BoxFuture<'_, AppResult<SidecarInfo>> {
        Box::pin(async {
            Ok(SidecarInfo {
                version: "0.1.0".to_string(),
                python: "3.12.0".to_string(),
                ..Default::default()
            })
        })
    }

    fn parse(
        &self,
        params: ParseParams,
        _progress_tx: Option<mpsc::UnboundedSender<SidecarProgress>>,
    ) -> BoxFuture<'_, AppResult<DocTree>> {
        Box::pin(async move {
            let content = std::fs::read_to_string(&params.path)
                .map_err(|e| AppError::parse_failed(format!("Failed to read test file: {e}")))?;
            let title = content
                .lines()
                .find_map(|line| line.trim().strip_prefix("# ").map(str::trim))
                .filter(|t| !t.is_empty())
                .map(ToOwned::to_owned)
                .or(params.title_hint)
                .unwrap_or_else(|| "Exam".to_string());
            Ok(DocTree {
                title: title.clone(),
                kind: params.kind.unwrap_or_else(|| "markdown".to_string()),
                lang: Some("en".to_string()),
                page_count: 1,
                sections: vec![DocSection {
                    title,
                    level: 1,
                    page_start: 1,
                    page_end: 1,
                    blocks: vec![DocBlock {
                        block_type: "text".to_string(),
                        text: Some(content),
                        page: 1,
                        bbox: None,
                        source: Some("native".to_string()),
                        image_path: None,
                        slide_image_path: None,
                    }],
                    children: vec![],
                }],
                warnings: vec![],
            })
        })
    }

    fn ocr(&self, _params: OcrParams) -> BoxFuture<'_, AppResult<OcrResponse>> {
        Box::pin(async { Ok(OcrResponse { results: vec![] }) })
    }

    fn embed(&self, params: EmbedParams) -> BoxFuture<'_, AppResult<EmbedResponse>> {
        Box::pin(async move {
            let embeddings = params
                .texts
                .iter()
                .map(|_| {
                    let mut v = vec![0.0_f32; EMBEDDING_DIM];
                    v[0] = 1.0;
                    v
                })
                .collect();
            Ok(EmbedResponse {
                embeddings,
                dim: EMBEDDING_DIM,
            })
        })
    }

    fn export_anki(&self, _params: ExportAnkiParams) -> BoxFuture<'_, AppResult<ExportAnkiResponse>> {
        Box::pin(async { unreachable!() })
    }
}

fn build_state_with_sidecar(
    conn: Connection,
    data_dir: &Path,
    sidecar: Arc<dyn SidecarClient>,
) -> Arc<AppState> {
    let http = reqwest::Client::new();
    let gateway = LlmGateway::with_transport(
        Arc::new(DirectHttpTransport::new(http.clone())),
        RetryConfig {
            max_retries: 1,
            base_delay: Duration::from_millis(5),
            max_delay: Duration::from_millis(20),
            jitter_ratio: 0.1,
        },
        4,
    );
    Arc::new(AppState {
        db: Mutex::new(conn),
        secrets: Arc::new(MemoryStore::new()),
        http,
        llm: Arc::new(gateway),
        streams: Arc::new(Mutex::new(HashMap::new())),
        tasks: Arc::new(Mutex::new(HashMap::new())),
        sidecar,
        data_dir: data_dir.to_path_buf(),
        resource_dir: None,
        app_version: "0.1.0".to_string(),
        import_locks: Arc::new(Mutex::new(HashMap::new())),
    })
}

fn build_state(conn: Connection, data_dir: &Path) -> Arc<AppState> {
    build_state_with_sidecar(conn, data_dir, Arc::new(SidecarManager::new(None)))
}

fn configure_mock_roles(state: &Arc<AppState>, main_uri: &str, reasoner_uri: Option<&str>) {
    let conn = state.db.lock().unwrap();
    let main_prov = upsert_provider(
        &conn,
        state.secrets.as_ref(),
        ProviderInput {
            id: None,
            name: "MockMain".to_string(),
            kind: ProviderKind::OpenaiCompatible,
            base_url: main_uri.to_string(),
            api_key: Some("sk-main".to_string()),
        },
    )
    .unwrap();
    set_model_caps(
        &conn,
        &main_prov.id,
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
            provider_id: main_prov.id.clone(),
            model: "mock-main".to_string(),
        },
    );

    if let Some(r_uri) = reasoner_uri {
        let r_prov = upsert_provider(
            &conn,
            state.secrets.as_ref(),
            ProviderInput {
                id: None,
                name: "MockReasoner".to_string(),
                kind: ProviderKind::OpenaiCompatible,
                base_url: r_uri.to_string(),
                api_key: Some("sk-reasoner".to_string()),
            },
        )
        .unwrap();
        set_model_caps(
            &conn,
            &r_prov.id,
            "mock-reasoner",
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
                model: "mock-reasoner".to_string(),
            },
        );
    }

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

fn openai_json(content: &str) -> serde_json::Value {
    serde_json::json!({
        "id": "cmpl-test",
        "object": "chat.completion",
        "choices": [{
            "index": 0,
            "message": { "role": "assistant", "content": content },
            "finish_reason": "stop"
        }],
        "usage": { "prompt_tokens": 50, "completion_tokens": 25, "total_tokens": 75 }
    })
}

fn seed_course_material_kps(conn: &Connection) -> (String, String, String, String, String) {
    let course = course_create(conn, "Calculus I", Some("Limits and derivatives")).unwrap();
    let mat_id = "mat-calc-1".to_string();
    let sec_id = "sec-calc-1".to_string();
    let chunk_id = "chunk-calc-1".to_string();
    let kp_prereq = "kp-algebra-1".to_string();
    let kp_target = "kp-limits-1".to_string();
    let now = now_millis();

    conn.execute(
        "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
         VALUES (?1, ?2, 'pdf', 'Calc.pdf', '/tmp/calc.pdf', ?3, 12, 'ready', ?4, ?4)",
        params![mat_id, course.id, "a".repeat(64), now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
         VALUES (?1, ?2, NULL, 0, 1, 'Chapter 1: Limits', 1, 12)",
        params![sec_id, mat_id],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO chunk (id, material_id, section_id, ord, page_start, page_end, text, token_count)
         VALUES (?1, ?2, ?3, 0, 1, 2, 'The limit lim_{x->0} sin(x)/x = 1 is foundational.', 20)",
        params![chunk_id, mat_id, sec_id],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO knowledge_point (id, course_id, material_id, section_id, title, summary, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, 'Algebraic Factoring', 'Factoring polynomials for 0/0 limits.', ?5, ?5)",
        params![kp_prereq, course.id, mat_id, sec_id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO knowledge_point (id, course_id, material_id, section_id, title, summary, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, 'Limits and Continuity', 'Epsilon-delta limits and continuity.', ?5, ?5)",
        params![kp_target, course.id, mat_id, sec_id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO knowledge_point_chunk (kp_id, chunk_id, relevance) VALUES (?1, ?2, 1.0)",
        params![kp_prereq, chunk_id],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO knowledge_point_prereq (kp_id, prereq_kp_id, strength) VALUES (?1, ?2, 1.0)",
        params![kp_target, kp_prereq],
    )
    .unwrap();

    (course.id, mat_id, kp_prereq, kp_target, chunk_id)
}

#[test]
fn prereq_check_computes_readiness_and_rejects_missing_course() {
    let dir = tempdir().unwrap();
    let conn = open_db(&dir.path().join("test.db")).unwrap();
    seed_builtin_skills(&conn).unwrap();

    let err = preview_prereq_check(&conn, Some("missing-course"), None, None, None).unwrap_err();
    assert_eq!(err.code, "course_not_found");

    let empty_course = course_create(&conn, "Empty", None).unwrap();
    let empty_rep = preview_prereq_check(&conn, Some(&empty_course.id), None, None, None).unwrap();
    assert_eq!(empty_rep.overall_status, "no_kp_data");
    assert!(empty_rep.items.is_empty());

    let (course_id, _mat_id, kp_prereq, _kp_target, _chunk_id) = seed_course_material_kps(&conn);
    let rep1 = preview_prereq_check(&conn, Some(&course_id), None, None, None).unwrap();
    assert_eq!(rep1.overall_status, "untested");
    assert_eq!(rep1.untested_count, 1);
    assert_eq!(rep1.items[0].kp_id, kp_prereq);

    // Insert a failing attempt for kp_prereq -> status becomes needs_review
    let now = now_millis();
    conn.execute(
        "INSERT INTO question (id, course_id, kind, difficulty, stem, options_json, answer_key, created_at, updated_at)
         VALUES ('q-pre-1', ?1, 'single_choice', 'basic', 'Factor x^2-1', '[\"A\",\"B\"]', 'A', ?2, ?2)",
        params![course_id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO question_kp (question_id, kp_id) VALUES ('q-pre-1', ?1)",
        params![kp_prereq],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO attempt (id, question_id, answer_json, is_correct, score, max_score, feedback, created_at, updated_at)
         VALUES ('att-pre-1', 'q-pre-1', '\"B\"', 0, 0.0, 1.0, 'Wrong', ?1, ?1)",
        params![now],
    )
    .unwrap();

    let rep2 = preview_prereq_check(&conn, Some(&course_id), None, None, None).unwrap();
    assert_eq!(rep2.overall_status, "needs_review");
    assert_eq!(rep2.needs_review_count, 1);
    assert_eq!(rep2.items[0].past_attempts, 1);
    assert_eq!(rep2.items[0].past_accuracy, Some(0.0));
}

#[test]
fn preview_prereq_check_excludes_prerequisites_from_soft_deleted_course() {
    use crate::materials::course_delete;
    let dir = tempdir().unwrap();
    let mut conn = open_db(&dir.path().join("test.db")).unwrap();
    seed_builtin_skills(&conn).unwrap();

    let prereq_course = course_create(&conn, "Prereq Course", None).unwrap();
    let active_course = course_create(&conn, "Target Course", None).unwrap();
    let now = now_millis();

    conn.execute(
        "INSERT INTO knowledge_point (id, course_id, material_id, section_id, title, summary, created_at, updated_at)
         VALUES ('kp-ghost-pre', ?1, NULL, NULL, 'Ghost Prereq From Deleted Course', 'Should vanish', ?2, ?2)",
        params![prereq_course.id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO knowledge_point (id, course_id, material_id, section_id, title, summary, created_at, updated_at)
         VALUES ('kp-local-pre', ?1, NULL, NULL, 'Active Local Prereq', 'Should stay', ?2, ?2)",
        params![active_course.id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO knowledge_point (id, course_id, material_id, section_id, title, summary, created_at, updated_at)
         VALUES ('kp-target-c2', ?1, NULL, NULL, 'Target KP', 'Target', ?2, ?2)",
        params![active_course.id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO knowledge_point_prereq (kp_id, prereq_kp_id, strength) VALUES ('kp-target-c2', 'kp-ghost-pre', 1.0)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO knowledge_point_prereq (kp_id, prereq_kp_id, strength) VALUES ('kp-target-c2', 'kp-local-pre', 0.8)",
        [],
    )
    .unwrap();

    let before = preview_prereq_check(&conn, Some(&active_course.id), None, None, None).unwrap();
    assert_eq!(before.items.len(), 2);

    course_delete(&mut conn, &prereq_course.id).unwrap();

    let after = preview_prereq_check(&conn, Some(&active_course.id), None, None, None).unwrap();
    assert_eq!(after.items.len(), 1);
    assert_eq!(after.items[0].kp_id, "kp-local-pre");
    assert_eq!(after.items[0].kp_title, "Active Local Prereq");
}

#[tokio::test]
async fn objective_grading_uses_zero_llm_calls_and_creates_mistake_on_wrong_answer() {
    let dir = tempdir().unwrap();
    let conn = open_db(&dir.path().join("test.db")).unwrap();
    seed_builtin_skills(&conn).unwrap();
    let state = build_state(conn, dir.path());
    let server = MockServer::start().await;
    configure_mock_roles(&state, &server.uri(), None);

    let (course_id, _mat_id, _kp_p, kp_target, _chunk_id) = {
        let conn = state.db.lock().unwrap();
        seed_course_material_kps(&conn)
    };
    let now = now_millis();
    {
        let conn = state.db.lock().unwrap();
        conn.execute(
            "INSERT INTO question (id, course_id, kind, difficulty, stem, options_json, answer_key, created_at, updated_at)
             VALUES ('q-sc', ?1, 'single_choice', 'basic', 'Derivative of sin(2x)?', '[\"2cos(2x)\",\"cos(2x)\"]', 'A', ?2, ?2)",
            params![course_id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO question_kp (question_id, kp_id) VALUES ('q-sc', ?1)",
            params![kp_target],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO question (id, course_id, kind, difficulty, stem, options_json, answer_key, created_at, updated_at)
             VALUES ('q-mc', ?1, 'multi_choice', 'intermediate', 'Even functions?', '[\"x^2\",\"sin(x)\",\"cos(x)\"]', 'A,C', ?2, ?2)",
            params![course_id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO question (id, course_id, kind, difficulty, stem, options_json, answer_key, created_at, updated_at)
             VALUES ('q-fb', ?1, 'fill_blank', 'basic', 'lim sin(x)/x = ____', '[]', '1', ?2, ?2)",
            params![course_id, now],
        )
        .unwrap();
    }

    // Single choice matching option text even though answer_key is "A"
    let ok_sc = question_submit_attempt(
        &state,
        QuestionSubmitRequest {
            question_id: "q-sc".to_string(),
            answer_json: serde_json::json!({ "selected": "2cos(2x)" }).to_string(),
        },
    )
    .await
    .unwrap();
    assert!(ok_sc.is_correct);
    assert_eq!(ok_sc.grading_mode, "objective");
    assert!(ok_sc.mistake_id.is_none());

    // Multi choice order-independent matching
    let ok_mc = question_submit_attempt(
        &state,
        QuestionSubmitRequest {
            question_id: "q-mc".to_string(),
            answer_json: serde_json::json!({ "selected": ["cos(x)", "x^2"] }).to_string(),
        },
    )
    .await
    .unwrap();
    assert!(ok_mc.is_correct);

    // Fill blank wrong answer -> auto-creates open mistake
    let bad_fb = question_submit_attempt(
        &state,
        QuestionSubmitRequest {
            question_id: "q-fb".to_string(),
            answer_json: serde_json::json!({ "text": "  0 " }).to_string(),
        },
    )
    .await
    .unwrap();
    assert!(!bad_fb.is_correct);
    let mid = bad_fb.mistake_id.clone().expect("Expected auto mistake_id");

    let (m_status, m_type): (String, String) = {
        let conn = state.db.lock().unwrap();
        conn.query_row(
            "SELECT status, error_type FROM mistake WHERE id = ?1",
            [&mid],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
    };
    assert_eq!(m_status, "open");
    assert_eq!(m_type, "knowledge_gap");
    assert_eq!(
        server.received_requests().await.unwrap().len(),
        0,
        "Objective grading must perform zero LLM requests"
    );
}

#[tokio::test]
async fn subjective_grading_uses_reasoner_fallback_and_appeal_resolves_mistake() {
    let dir = tempdir().unwrap();
    let conn = open_db(&dir.path().join("test.db")).unwrap();
    seed_builtin_skills(&conn).unwrap();
    let state = build_state(conn, dir.path());

    let main_srv = MockServer::start().await;
    let reasoner_srv = MockServer::start().await;
    // Configure Main only first -> Reasoner falls back to Main; then test explicit Reasoner too.
    configure_mock_roles(&state, &main_srv.uri(), Some(&reasoner_srv.uri()));

    let (course_id, _mat_id, _kp_p, kp_target, _chunk_id) = {
        let conn = state.db.lock().unwrap();
        seed_course_material_kps(&conn)
    };
    let now = now_millis();
    {
        let conn = state.db.lock().unwrap();
        conn.execute(
            "INSERT INTO question (id, course_id, kind, difficulty, stem, options_json, answer_key, rubric, created_at, updated_at)
             VALUES ('q-proof', ?1, 'proof', 'challenge', 'Prove sin(x) <= x for x >= 0', '[]', 'Use f(x)=x-sin(x) and f''(x)>=0', 'Define f(x); show derivative >= 0', ?2, ?2)",
            params![course_id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO question_kp (question_id, kp_id) VALUES ('q-proof', ?1)",
            params![kp_target],
        )
        .unwrap();
    }

    let initial_body = serde_json::json!({
        "is_correct": false,
        "score": 0.45,
        "feedback": "Derivative sign step is missing.",
        "rubric_breakdown": [
            { "criterion": "Define auxiliary function", "max_points": 0.5, "awarded_points": 0.45, "comment": "Good" }
        ]
    })
    .to_string();
    let appeal_body = serde_json::json!({
        "is_correct": true,
        "score": 1.0,
        "feedback": "Appeal accepted: MVT argument establishes monotonicity.",
        "rubric_breakdown": [
            { "criterion": "Mean Value Theorem proof", "max_points": 1.0, "awarded_points": 1.0, "comment": "Valid equivalent proof" }
        ]
    })
    .to_string();

    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(openai_json(&initial_body)))
        .up_to_n_times(1)
        .mount(&reasoner_srv)
        .await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(openai_json(&appeal_body)))
        .mount(&reasoner_srv)
        .await;

    let att = question_submit_attempt(
        &state,
        QuestionSubmitRequest {
            question_id: "q-proof".to_string(),
            answer_json: serde_json::json!({ "text": "By MVT, sin(x)-0 = cos(c)*x <= x" }).to_string(),
        },
    )
    .await
    .unwrap();
    assert!(!att.is_correct);
    assert_eq!(att.grading_mode, "rubric");
    assert_eq!(att.rubric_breakdown.len(), 1);
    let mistake_id = att.mistake_id.clone().expect("Wrong subjective attempt creates mistake");

    let appealed = attempt_appeal(
        &state,
        AttemptAppealRequest {
            attempt_id: att.id.clone(),
            reason: "Mean Value Theorem implies sin(x) <= x directly.".to_string(),
        },
    )
    .await
    .unwrap();

    assert!(appealed.appealed);
    assert!(appealed.is_correct);
    assert!((appealed.score - 1.0).abs() < 1e-6);
    assert_eq!(appealed.original_score, Some(0.45));
    assert_eq!(
        appealed.original_feedback.as_deref(),
        Some("Derivative sign step is missing.")
    );
    assert_eq!(appealed.appealed_score, Some(1.0));
    assert!(appealed.appealed_at.is_some());

    let mistake_status: String = {
        let conn = state.db.lock().unwrap();
        conn.query_row("SELECT status FROM mistake WHERE id = ?1", [&mistake_id], |r| r.get(0))
            .unwrap()
    };
    assert_eq!(mistake_status, "resolved");
    assert_eq!(main_srv.received_requests().await.unwrap().len(), 0);
    assert_eq!(reasoner_srv.received_requests().await.unwrap().len(), 2);

    let list = attempts_list(&state.db.lock().unwrap(), Some("q-proof"), None).unwrap();
    assert_eq!(list.len(), 1);
    assert!(list[0].appealed);
}

#[tokio::test]
async fn practice_import_exam_with_existing_material_and_question_delete_work() {
    let dir = tempdir().unwrap();
    let conn = open_db(&dir.path().join("test.db")).unwrap();
    seed_builtin_skills(&conn).unwrap();
    let state = build_state(conn, dir.path());
    let server = MockServer::start().await;
    configure_mock_roles(&state, &server.uri(), None);

    let (course_id, mat_id, _kp_p, kp_target, _chunk_id) = {
        let conn = state.db.lock().unwrap();
        seed_course_material_kps(&conn)
    };

    let parsed = serde_json::json!({
        "questions": [
            {
                "kp_title": "Limits and Continuity",
                "kind": "single_choice",
                "difficulty": "basic",
                "stem": "Evaluate lim_{x->0} sin(x)/x",
                "options": ["1", "0", "2", "undefined"],
                "answer_key": "1"
            }
        ]
    })
    .to_string();

    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(openai_json(&parsed)))
        .mount(&server)
        .await;

    let res = practice_import_exam(
        &state,
        PracticeImportExamRequest {
            file_path: None,
            material_id: Some(mat_id.clone()),
            course_id: Some(course_id.clone()),
            plan_id: None,
            out_lang: Some("en-US".to_string()),
        },
    )
    .await
    .unwrap();
    assert_eq!(res.imported_count, 1);
    assert_eq!(res.questions[0].source, "exam_import");
    assert_eq!(res.questions[0].kp_id.as_deref(), Some(kp_target.as_str()));

    let qid = res.questions[0].id.clone();
    {
        let conn = state.db.lock().unwrap();
        let fetched = question_get(&conn, &qid).unwrap();
        assert_eq!(fetched.id, qid);
        let filtered = questions_list_filtered(
            &conn,
            &QuestionListFilter {
                course_id: Some(course_id.clone()),
                source: Some("exam_import".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(filtered.len(), 1);
        question_delete(&conn, &qid).unwrap();
        assert_eq!(
            question_get(&conn, &qid).unwrap_err().code,
            "question_not_found"
        );
    }

    // Verify course soft-delete hides questions
    let task = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.practice.generate".to_string(),
            scope_kind: "course".to_string(),
            scope_id: course_id.clone(),
            section_ids: None,
            detail: Some("intermediate".to_string()),
            out_lang: Some("en-US".to_string()),
            custom_prompt: None,
            title: None,
        },
        noop_emitter(),
    )
    .await
    .unwrap();
    assert_eq!(task.status.as_str(), "completed");
    {
        let mut conn = state.db.lock().unwrap();
        assert_eq!(
            questions_list(&conn, Some(&course_id), None, None).unwrap().len(),
            1
        );
        course_delete(&mut conn, &course_id).unwrap();
        assert!(questions_list(&conn, Some(&course_id), None, None).unwrap().is_empty());
    }
}

#[tokio::test]
async fn cross_course_plan_practice_generate_and_import_exam_questions_are_visible() {
    let dir = tempdir().unwrap();
    let conn = open_db(&dir.path().join("test.db")).unwrap();
    seed_builtin_skills(&conn).unwrap();
    let state = build_state_with_sidecar(conn, dir.path(), Arc::new(StubExamSidecar));
    let server = MockServer::start().await;
    configure_mock_roles(&state, &server.uri(), None);

    let (c1_id, m1_id, kp1_id, c2_id, m2_id, kp2_id, plan_id) = {
        let mut conn = state.db.lock().unwrap();
        let c1 = course_create(&conn, "Course Alpha", None).unwrap();
        let c2 = course_create(&conn, "Course Beta", None).unwrap();
        let now = now_millis();
        let m1_id = "mat-plan-1".to_string();
        let m2_id = "mat-plan-2".to_string();
        let s1_id = "sec-plan-1".to_string();
        let s2_id = "sec-plan-2".to_string();
        let kp1_id = "kp-plan-1".to_string();
        let kp2_id = "kp-plan-2".to_string();

        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
             VALUES (?1, ?2, 'markdown', 'Alpha.md', '/tmp/a.md', ?3, 1, 'ready', ?4, ?4)",
            params![m1_id, c1.id, "1".repeat(64), now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
             VALUES (?1, ?2, NULL, 0, 1, 'Alpha Intro', 1, 1)",
            params![s1_id, m1_id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO chunk (id, material_id, section_id, ord, page_start, page_end, text, token_count)
             VALUES ('ck-plan-1', ?1, ?2, 0, 1, 1, 'Alpha concept text', 10)",
            params![m1_id, s1_id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, material_id, section_id, title, summary, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, 'Alpha KP', 'Alpha summary', ?5, ?5)",
            params![kp1_id, c1.id, m1_id, s1_id, now],
        )
        .unwrap();

        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
             VALUES (?1, ?2, 'markdown', 'Beta.md', '/tmp/b.md', ?3, 1, 'ready', ?4, ?4)",
            params![m2_id, c2.id, "2".repeat(64), now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
             VALUES (?1, ?2, NULL, 0, 1, 'Beta Intro', 1, 1)",
            params![s2_id, m2_id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO chunk (id, material_id, section_id, ord, page_start, page_end, text, token_count)
             VALUES ('ck-plan-2', ?1, ?2, 0, 1, 1, 'Beta concept text', 10)",
            params![m2_id, s2_id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, material_id, section_id, title, summary, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, 'Beta KP', 'Beta summary', ?5, ?5)",
            params![kp2_id, c2.id, m2_id, s2_id, now],
        )
        .unwrap();

        let plan = plan_upsert(
            &mut conn,
            StudyPlanInput {
                id: None,
                title: "Cross-Course Study Plan".to_string(),
                goal: Some("Master Alpha and Beta".to_string()),
                deadline: None,
                course_id: None,
                material_ids: vec![m1_id.clone(), m2_id.clone()],
            },
        )
        .unwrap();
        assert!(plan.course_id.is_none());
        (c1.id, m1_id, kp1_id, c2.id, m2_id, kp2_id, plan.id)
    };

    let generated_payload = serde_json::json!({
        "questions": [
            {
                "kp_title": "Alpha KP",
                "kind": "single_choice",
                "difficulty": "basic",
                "stem": "Question from Alpha",
                "options": ["A1", "A2"],
                "answer_key": "A1"
            },
            {
                "kp_title": "Beta KP",
                "kind": "single_choice",
                "difficulty": "basic",
                "stem": "Question from Beta",
                "options": ["B1", "B2"],
                "answer_key": "B1"
            },
            {
                "kind": "short_answer",
                "difficulty": "intermediate",
                "stem": "Cross-course synthesis question without KP",
                "options": [],
                "answer_key": "Combine Alpha and Beta",
                "rubric": "Explain how Alpha and Beta combine cleanly (1.0)."
            }
        ]
    })
    .to_string();

    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(openai_json(&generated_payload)))
        .up_to_n_times(1)
        .mount(&server)
        .await;

    let gen_task = practice_generate(
        Arc::clone(&state),
        PracticeGenerateRequest {
            scope_kind: "plan".to_string(),
            scope_id: plan_id.clone(),
            section_ids: None,
            difficulty: Some("basic".to_string()),
            count: Some(3),
            question_types: None,
            kp_ids: None,
            subject_profile: None,
            weight_matrix: None,
            out_lang: Some("en-US".to_string()),
            custom_prompt: None,
            title: None,
            addon_skill_ids: None,
        },
        noop_emitter(),
    )
    .await
    .unwrap();

    for _ in 0..100 {
        let status = {
            let conn = state.db.lock().unwrap();
            task_get(&conn, &gen_task.id).unwrap().task.status
        };
        if matches!(status, TaskStatus::Completed | TaskStatus::Failed) {
            assert_eq!(status, TaskStatus::Completed);
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    {
        let conn = state.db.lock().unwrap();
        let visible = questions_list_filtered(
            &conn,
            &QuestionListFilter {
                plan_id: Some(plan_id.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(visible.len(), 3);

        let q_alpha = visible.iter().find(|q| q.stem == "Question from Alpha").unwrap();
        assert_eq!(q_alpha.kp_id.as_deref(), Some(kp1_id.as_str()));
        assert_eq!(q_alpha.material_id.as_deref(), Some(m1_id.as_str()));
        assert_eq!(q_alpha.course_id, c1_id);

        let q_beta = visible.iter().find(|q| q.stem == "Question from Beta").unwrap();
        assert_eq!(q_beta.kp_id.as_deref(), Some(kp2_id.as_str()));
        assert_eq!(q_beta.material_id.as_deref(), Some(m2_id.as_str()));
        assert_eq!(q_beta.course_id, c2_id);

        let q_synth = visible
            .iter()
            .find(|q| q.stem == "Cross-course synthesis question without KP")
            .unwrap();
        assert!(q_synth.material_id.is_none());
        assert_eq!(q_synth.source_task_id.as_deref(), Some(gen_task.id.as_str()));
    }

    // Now import an exam file into the same cross-course plan
    let exam_file = dir.path().join("cross_plan_exam.md");
    std::fs::write(
        &exam_file,
        "# Final Exam\n1. What is the key relation between Alpha and Beta?\n",
    )
    .unwrap();

    let imported_payload = serde_json::json!({
        "questions": [
            {
                "kind": "short_answer",
                "difficulty": "challenge",
                "stem": "Imported exam question for cross-course plan",
                "options": [],
                "answer_key": "Key relation",
                "rubric": "State the key relation between Alpha and Beta accurately (1.0)."
            }
        ]
    })
    .to_string();

    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(openai_json(&imported_payload)))
        .mount(&server)
        .await;

    let import_res = practice_import_exam(
        &state,
        PracticeImportExamRequest {
            file_path: Some(exam_file.to_string_lossy().to_string()),
            material_id: None,
            course_id: None,
            plan_id: Some(plan_id.clone()),
            out_lang: Some("en-US".to_string()),
        },
    )
    .await
    .unwrap();
    assert_eq!(import_res.imported_count, 1);

    {
        let conn = state.db.lock().unwrap();
        let linked: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM plan_material WHERE plan_id = ?1 AND material_id = ?2)",
                params![&plan_id, &import_res.material.id],
                |r| r.get(0),
            )
            .unwrap();
        assert!(linked, "Imported exam material should be linked to plan_material");

        let plan_questions = questions_list_filtered(
            &conn,
            &QuestionListFilter {
                plan_id: Some(plan_id.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(plan_questions.len(), 4);
        assert!(
            plan_questions
                .iter()
                .any(|q| q.stem == "Imported exam question for cross-course plan")
        );
    }
}

#[tokio::test]
async fn objective_grading_handles_comma_multi_choice_many_options_and_localized_tf() {
    let dir = tempdir().unwrap();
    let conn = open_db(&dir.path().join("test.db")).unwrap();
    seed_builtin_skills(&conn).unwrap();
    let state = build_state(conn, dir.path());
    let server = MockServer::start().await;
    configure_mock_roles(&state, &server.uri(), None);

    let (course_id, _mat_id, _kp_p, _kp_t, _ck) = {
        let conn = state.db.lock().unwrap();
        seed_course_material_kps(&conn)
    };
    let now = now_millis();
    let thirty_opts: Vec<String> = (0..30).map(|i| format!("opt-{i}")).collect();
    let thirty_opts_json = serde_json::to_string(&thirty_opts).unwrap();

    {
        let conn = state.db.lock().unwrap();
        conn.execute(
            "INSERT INTO question (id, course_id, kind, difficulty, stem, options_json, answer_key, created_at, updated_at)
             VALUES ('q-mc-comma', ?1, 'multi_choice', 'basic', 'Pick interval', '[\"(1, 2)\",\"(3, 4)\"]', '[\"(1, 2)\"]', ?2, ?2)",
            params![course_id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO question (id, course_id, kind, difficulty, stem, options_json, answer_key, created_at, updated_at)
             VALUES ('q-many-opts', ?1, 'single_choice', 'basic', 'Pick opt 28', ?2, 'opt-28', ?3, ?3)",
            params![course_id, thirty_opts_json, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO question (id, course_id, kind, difficulty, stem, options_json, answer_key, created_at, updated_at)
             VALUES ('q-tf-zh-1', ?1, 'tf', 'basic', '1+1=2?', '[\"对\",\"错\"]', 'A', ?2, ?2)",
            params![course_id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO question (id, course_id, kind, difficulty, stem, options_json, answer_key, created_at, updated_at)
             VALUES ('q-tf-zh-2', ?1, 'tf', 'basic', '1+1=3?', '[\"正确\",\"错误\"]', 'False', ?2, ?2)",
            params![course_id, now],
        )
        .unwrap();
    }

    // 1. multi_choice with comma-containing JSON array option
    let comma_ok = question_submit_attempt(
        &state,
        QuestionSubmitRequest {
            question_id: "q-mc-comma".to_string(),
            answer_json: serde_json::json!({ "selected": ["(1, 2)"] }).to_string(),
        },
    )
    .await
    .unwrap();
    assert!(comma_ok.is_correct);

    let comma_raw_arr = question_submit_attempt(
        &state,
        QuestionSubmitRequest {
            question_id: "q-mc-comma".to_string(),
            answer_json: serde_json::json!(["(1, 2)"]).to_string(),
        },
    )
    .await
    .unwrap();
    assert!(comma_raw_arr.is_correct);

    let comma_wrong = question_submit_attempt(
        &state,
        QuestionSubmitRequest {
            question_id: "q-mc-comma".to_string(),
            answer_json: serde_json::json!({ "selected": ["(3, 4)"] }).to_string(),
        },
    )
    .await
    .unwrap();
    assert!(!comma_wrong.is_correct);

    // 2. options.len() > 26 does not overflow or mis-map letters
    let many_ok = question_submit_attempt(
        &state,
        QuestionSubmitRequest {
            question_id: "q-many-opts".to_string(),
            answer_json: serde_json::json!({ "selected": "opt-28" }).to_string(),
        },
    )
    .await
    .unwrap();
    assert!(many_ok.is_correct);

    let many_wrong = question_submit_attempt(
        &state,
        QuestionSubmitRequest {
            question_id: "q-many-opts".to_string(),
            answer_json: serde_json::json!({ "selected": "opt-27" }).to_string(),
        },
    )
    .await
    .unwrap();
    assert!(!many_wrong.is_correct);

    // 3. Localized TF options match both English TF words and option letters
    let tf_ok_1 = question_submit_attempt(
        &state,
        QuestionSubmitRequest {
            question_id: "q-tf-zh-1".to_string(),
            answer_json: serde_json::json!({ "selected": "True" }).to_string(),
        },
    )
    .await
    .unwrap();
    assert!(tf_ok_1.is_correct);

    let tf_bad_1 = question_submit_attempt(
        &state,
        QuestionSubmitRequest {
            question_id: "q-tf-zh-1".to_string(),
            answer_json: serde_json::json!({ "selected": "False" }).to_string(),
        },
    )
    .await
    .unwrap();
    assert!(!tf_bad_1.is_correct);

    let tf_ok_2 = question_submit_attempt(
        &state,
        QuestionSubmitRequest {
            question_id: "q-tf-zh-2".to_string(),
            answer_json: serde_json::json!({ "selected": "B" }).to_string(),
        },
    )
    .await
    .unwrap();
    assert!(tf_ok_2.is_correct);

    assert_eq!(server.received_requests().await.unwrap().len(), 0);
}

#[tokio::test]
async fn repeated_appeal_downgrade_reopens_resolved_mistake_while_preserving_original_audit() {
    let dir = tempdir().unwrap();
    let conn = open_db(&dir.path().join("test.db")).unwrap();
    seed_builtin_skills(&conn).unwrap();
    let state = build_state(conn, dir.path());
    let server = MockServer::start().await;
    configure_mock_roles(&state, &server.uri(), None);

    let (course_id, _mat_id, _kp_p, kp_target, _chunk_id) = {
        let conn = state.db.lock().unwrap();
        seed_course_material_kps(&conn)
    };
    let now = now_millis();
    {
        let conn = state.db.lock().unwrap();
        conn.execute(
            "INSERT INTO question (id, course_id, kind, difficulty, stem, options_json, answer_key, rubric, created_at, updated_at)
             VALUES ('q-appeal-reopen', ?1, 'short_answer', 'intermediate', 'Explain orthogonality', '[]', 'Dot product is zero', 'Mention dot product = 0', ?2, ?2)",
            params![course_id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO question_kp (question_id, kp_id) VALUES ('q-appeal-reopen', ?1)",
            params![kp_target],
        )
        .unwrap();
    }

    let initial_fail = serde_json::json!({
        "is_correct": false,
        "score": 0.25,
        "feedback": "Initial fail",
        "rubric_breakdown": []
    })
    .to_string();
    let appeal_pass = serde_json::json!({
        "is_correct": true,
        "score": 1.0,
        "feedback": "Accepted on first appeal",
        "rubric_breakdown": []
    })
    .to_string();
    let appeal_downgrade = serde_json::json!({
        "is_correct": false,
        "score": 0.2,
        "feedback": "Downgraded on second appeal",
        "rubric_breakdown": []
    })
    .to_string();

    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(openai_json(&initial_fail)))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(openai_json(&appeal_pass)))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(openai_json(&appeal_downgrade)))
        .mount(&server)
        .await;

    let att = question_submit_attempt(
        &state,
        QuestionSubmitRequest {
            question_id: "q-appeal-reopen".to_string(),
            answer_json: serde_json::json!({ "text": "Perpendicular vectors" }).to_string(),
        },
    )
    .await
    .unwrap();
    let mistake_id = att.mistake_id.clone().expect("Wrong initial attempt creates mistake");

    let first_appeal = attempt_appeal(
        &state,
        AttemptAppealRequest {
            attempt_id: att.id.clone(),
            reason: "Perpendicular means dot product zero".to_string(),
        },
    )
    .await
    .unwrap();
    assert!(first_appeal.is_correct);
    {
        let conn = state.db.lock().unwrap();
        let status: String = conn
            .query_row("SELECT status FROM mistake WHERE id = ?1", [&mistake_id], |r| r.get(0))
            .unwrap();
        assert_eq!(status, "resolved");
    }

    let second_appeal = attempt_appeal(
        &state,
        AttemptAppealRequest {
            attempt_id: att.id.clone(),
            reason: "Re-evaluate strictness".to_string(),
        },
    )
    .await
    .unwrap();
    assert!(!second_appeal.is_correct);
    assert_eq!(second_appeal.original_score, Some(0.25));
    assert_eq!(second_appeal.original_feedback.as_deref(), Some("Initial fail"));

    let status_after_downgrade: String = {
        let conn = state.db.lock().unwrap();
        conn.query_row("SELECT status FROM mistake WHERE id = ?1", [&mistake_id], |r| r.get(0))
            .unwrap()
    };
    assert_eq!(status_after_downgrade, "open");
}

#[tokio::test]
async fn multi_kp_wrong_attempt_updates_all_linked_kp_open_mistake_counts() {
    use crate::learning::{MistakeListFilter, knowledge_graph_get, mistakes_list};

    let dir = tempdir().unwrap();
    let conn = open_db(&dir.path().join("multi_kp_mistake.db")).unwrap();
    seed_builtin_skills(&conn).unwrap();

    let course = course_create(&conn, "Multi-KP Mistake Course", None).unwrap();
    let now = crate::db::now_millis();
    let kp_primary = uuid::Uuid::now_v7().to_string();
    let kp_secondary = uuid::Uuid::now_v7().to_string();
    let q_id = uuid::Uuid::now_v7().to_string();

    conn.execute(
        "INSERT INTO knowledge_point (id, course_id, title, summary, created_at, updated_at)
         VALUES (?1, ?2, 'PrimaryKP', 'First KP', ?3, ?3),
                (?4, ?2, 'SecondaryKP', 'Second KP', ?3, ?3)",
        params![kp_primary, course.id, now, kp_secondary],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO question (id, course_id, kind, difficulty, stem, options_json, answer_key, created_at, updated_at)
         VALUES (?1, ?2, 'mcq', 'basic', 'Pick the right answer', '[\"A\", \"B\"]', 'A', ?3, ?3)",
        params![q_id, course.id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO question_kp (question_id, kp_id, weight)
         VALUES (?1, ?2, 1.0), (?1, ?3, 0.8)",
        params![q_id, kp_primary, kp_secondary],
    )
    .unwrap();

    let http = reqwest::Client::new();
    let state = Arc::new(AppState {
        db: Mutex::new(conn),
        secrets: Arc::new(MemoryStore::new()),
        http: http.clone(),
        llm: Arc::new(LlmGateway::new(http)),
        streams: Arc::new(Mutex::new(HashMap::new())),
        tasks: Arc::new(Mutex::new(HashMap::new())),
        sidecar: Arc::new(SidecarManager::new(None)),
        data_dir: dir.path().to_path_buf(),
        resource_dir: None,
        app_version: "0.1.0".to_string(),
        import_locks: Arc::new(Mutex::new(HashMap::new())),
    });

    for _ in 0..2 {
        let att = question_submit_attempt(
            &state,
            QuestionSubmitRequest {
                question_id: q_id.clone(),
                answer_json: serde_json::json!("B").to_string(),
            },
        )
        .await
        .unwrap();
        assert!(!att.is_correct);
    }

    let conn = state.db.lock().unwrap();
    let graph = knowledge_graph_get(&conn, &course.id).unwrap();
    let primary_node = graph.nodes.iter().find(|n| n.id == kp_primary).unwrap();
    let secondary_node = graph.nodes.iter().find(|n| n.id == kp_secondary).unwrap();
    assert_eq!(primary_node.attempt_count, 2);
    assert_eq!(primary_node.open_mistake_count, 1);
    assert_eq!(secondary_node.attempt_count, 2);
    assert_eq!(secondary_node.open_mistake_count, 1);

    let primary_mistakes = mistakes_list(
        &conn,
        &MistakeListFilter {
            kp_id: Some(kp_primary.clone()),
            status: Some("open".to_string()),
            ..Default::default()
        },
    )
    .unwrap();
    let secondary_mistakes = mistakes_list(
        &conn,
        &MistakeListFilter {
            kp_id: Some(kp_secondary.clone()),
            status: Some("open".to_string()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(primary_mistakes.len(), 1);
    assert_eq!(secondary_mistakes.len(), 1);
    assert!(secondary_mistakes.iter().all(|m| m.kp_ids.contains(&kp_secondary)));
}

#[tokio::test]
async fn multi_kp_mastery_and_mistakes_remain_consistent_after_question_delete() {
    use crate::learning::mastery::compute_kp_mastery_for_ids;
    use crate::learning::{MistakeListFilter, knowledge_graph_get, mistakes_list};

    let dir = tempdir().unwrap();
    let conn = open_db(&dir.path().join("multi_kp_q_del.db")).unwrap();
    seed_builtin_skills(&conn).unwrap();

    let course = course_create(&conn, "Multi-KP Q Delete Course", None).unwrap();
    let now = crate::db::now_millis();
    let kp_primary = uuid::Uuid::now_v7().to_string();
    let kp_secondary = uuid::Uuid::now_v7().to_string();
    let q_id = uuid::Uuid::now_v7().to_string();

    conn.execute(
        "INSERT INTO knowledge_point (id, course_id, title, summary, created_at, updated_at)
         VALUES (?1, ?2, 'PrimaryKP', 'First KP', ?3, ?3),
                (?4, ?2, 'SecondaryKP', 'Second KP', ?3, ?3)",
        params![kp_primary, course.id, now, kp_secondary],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO question (id, course_id, kind, difficulty, stem, options_json, answer_key, created_at, updated_at)
         VALUES (?1, ?2, 'mcq', 'basic', 'Pick one', '[\"A\", \"B\"]', 'A', ?3, ?3)",
        params![q_id, course.id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO question_kp (question_id, kp_id, weight)
         VALUES (?1, ?2, 1.0), (?1, ?3, 0.8)",
        params![q_id, kp_primary, kp_secondary],
    )
    .unwrap();

    let state = build_state(conn, dir.path());
    let att = question_submit_attempt(
        &state,
        QuestionSubmitRequest {
            question_id: q_id.clone(),
            answer_json: serde_json::json!("B").to_string(),
        },
    )
    .await
    .unwrap();
    assert!(!att.is_correct);

    {
        let conn = state.db.lock().unwrap();
        question_delete(&conn, &q_id).unwrap();

        let mastery = compute_kp_mastery_for_ids(
            &conn,
            &[kp_primary.clone(), kp_secondary.clone()],
            now + 1000,
        )
        .unwrap();
        let m1 = mastery.get(&kp_primary).unwrap();
        let m2 = mastery.get(&kp_secondary).unwrap();
        assert_eq!(m1.open_mistake_count, 1);
        assert_eq!(m2.open_mistake_count, 1);

        let graph = knowledge_graph_get(&conn, &course.id).unwrap();
        let g1 = graph.nodes.iter().find(|n| n.id == kp_primary).unwrap();
        let g2 = graph.nodes.iter().find(|n| n.id == kp_secondary).unwrap();
        assert_eq!(g1.open_mistake_count, 1);
        assert_eq!(g2.open_mistake_count, 1);

        let list1 = mistakes_list(
            &conn,
            &MistakeListFilter {
                kp_id: Some(kp_primary),
                status: Some("open".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
        let list2 = mistakes_list(
            &conn,
            &MistakeListFilter {
                kp_id: Some(kp_secondary),
                status: Some("open".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(list1.len(), 1);
        assert_eq!(list2.len(), 1);
    }
}
