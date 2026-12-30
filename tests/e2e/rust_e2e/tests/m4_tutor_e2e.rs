//! M4 Contextual AI Tutor E2E Tests (Tiers 1 & 2).
//!
//! Covers migrations, session CRUD/cascade, auto-titling, multi-turn history,
//! RAG-grounded streaming, citation normalization & persistence, code/math guards,
//! KP/mistake/artifact scope context grounding, sidecar-offline lexical fallback,
//! cancellation, and HTTP error cleanup.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use knowstar_lib::db::{now_millis, open_db};
use knowstar_lib::error::{AppError, AppResult};
use knowstar_lib::llm::ModelCaps;
use knowstar_lib::llm::gateway::{LlmGateway, RetryConfig};
use knowstar_lib::llm::transport::DirectHttpTransport;
use knowstar_lib::materials::{StudyPlanInput, course_create, plan_upsert};
use knowstar_lib::providers::{
    ProviderInput, ProviderKind, save_fetched_models, set_model_caps, upsert_provider,
};
use knowstar_lib::secrets::MemoryStore;
use knowstar_lib::settings::{AppSettings, ModelRef, ModelRole, Theme, set_settings};
use knowstar_lib::sidecar::{
    DocTree, EmbedParams, EmbedResponse, ParseParams, SidecarClient, SidecarInfo, SidecarProgress,
};
use knowstar_lib::state::AppState;
use knowstar_lib::tutor::citations::{
    extract_citation_ids, normalize_tutor_citations, resolve_and_serialize_citations,
};
use knowstar_lib::tutor::context::{BuildTutorContextParams, build_tutor_context};
use knowstar_lib::tutor::{
    CreateTutorSessionInput, TutorEmitter, TutorSendInput, TutorStreamEvent, tutor_cancel,
    tutor_send_with_emitter, tutor_session_create, tutor_session_delete, tutor_session_get,
    tutor_session_list,
};
use rusqlite::{Connection, params};
use tempfile::tempdir;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const EMBEDDING_DIM: usize = 1024;
type BoxFut<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

struct MockTutorSidecar {
    fail_embed: bool,
}

fn mock_vec_for_text(text: &str) -> Vec<f32> {
    let mut v = vec![0.0_f32; EMBEDDING_DIM];
    let lower = text.to_lowercase();
    if lower.contains("eigen") || lower.contains("特征值") || lower.contains("matrix") {
        v[0] = 0.95;
        v[1] = 0.05;
    } else if lower.contains("bayes") || lower.contains("probability") {
        v[2] = 0.95;
        v[3] = 0.05;
    } else {
        v[4] = 1.0;
    }
    v
}

impl SidecarClient for MockTutorSidecar {
    fn ping(&self) -> BoxFut<'_, AppResult<SidecarInfo>> {
        Box::pin(async {
            Ok(SidecarInfo {
                version: "0.1.0".into(),
                python: "3.12.0".into(),
                ..Default::default()
            })
        })
    }

    fn parse(
        &self,
        _params: ParseParams,
        _progress_tx: Option<tokio::sync::mpsc::UnboundedSender<SidecarProgress>>,
    ) -> BoxFut<'_, AppResult<DocTree>> {
        Box::pin(async { Err(AppError::sidecar_unavailable("not used in mock")) })
    }

    fn embed(&self, params: EmbedParams) -> BoxFut<'_, AppResult<EmbedResponse>> {
        let fail = self.fail_embed;
        Box::pin(async move {
            if fail {
                return Err(AppError::sidecar_unavailable("Sidecar offline"));
            }
            let embeddings = params.texts.iter().map(|t| mock_vec_for_text(t)).collect();
            Ok(EmbedResponse {
                embeddings,
                dim: EMBEDDING_DIM,
            })
        })
    }
}

struct SeededFixtures {
    course1_id: String,
    course2_id: String,
    mat1_id: String,
    plan_id: String,
    kp1_id: String,
    mistake_id: String,
    artifact_id: String,
    chunk_la_1: String,
    chunk_la_2: String,
    chunk_prob_1: String,
}

fn setup_m4_state(fail_embed: bool) -> (tempfile::TempDir, Arc<AppState>, SeededFixtures) {
    let dir = tempdir().unwrap();
    let data_dir = dir.path().join("app_data");
    std::fs::create_dir_all(&data_dir).unwrap();
    let mut conn = open_db(&data_dir.join("knowstar.db")).unwrap();
    let fx = seed_fixtures(&mut conn);

    let http = knowstar_lib::http_client();
    let llm = Arc::new(LlmGateway::with_transport(
        Arc::new(DirectHttpTransport::new(http.clone())),
        RetryConfig::no_retry(),
        5,
    ));
    let state = Arc::new(AppState {
        db: Mutex::new(conn),
        secrets: Arc::new(MemoryStore::new()),
        http,
        llm,
        streams: Arc::new(Mutex::new(HashMap::<String, CancellationToken>::new())),
        tasks: Arc::new(Mutex::new(HashMap::<String, CancellationToken>::new())),
        sidecar: Arc::new(MockTutorSidecar { fail_embed }),
        data_dir,
        resource_dir: None,
        app_version: "0.1.0".to_string(),
        import_locks: Arc::new(Mutex::new(HashMap::new())),
    });
    (dir, state, fx)
}

fn configure_mock_main(state: &Arc<AppState>, base_url: &str) {
    let mut conn = state.db.lock().unwrap();
    let prov = upsert_provider(
        &conn,
        state.secrets.as_ref(),
        ProviderInput {
            id: None,
            name: "M4MockProvider".to_string(),
            kind: ProviderKind::OpenaiCompatible,
            base_url: base_url.to_string(),
            api_key: Some("sk-m4-test".to_string()),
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
            context_window: Some(32_000),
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
}

fn seed_fixtures(conn: &mut Connection) -> SeededFixtures {
    let now = now_millis();
    let c1 = course_create(conn, "Linear Algebra", None).unwrap();
    let c2 = course_create(conn, "Probability", None).unwrap();

    let mat1_id = Uuid::now_v7().to_string();
    let mat2_id = Uuid::now_v7().to_string();
    conn.execute(
        "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
         VALUES (?1, ?2, 'pdf', 'LA Textbook', 'C:\\tmp\\la.pdf', 'sha1', 20, 'ready', ?3, ?3)",
        params![mat1_id, c1.id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
         VALUES (?1, ?2, 'pdf', 'Prob Textbook', 'C:\\tmp\\prob.pdf', 'sha2', 15, 'ready', ?3, ?3)",
        params![mat2_id, c2.id, now],
    )
    .unwrap();

    let sec_la = Uuid::now_v7().to_string();
    let sec_prob = Uuid::now_v7().to_string();
    conn.execute(
        "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
         VALUES (?1, ?2, NULL, 0, 1, 'Eigenvalues and Eigenvectors', 10, 15)",
        params![sec_la, mat1_id],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
         VALUES (?1, ?2, NULL, 0, 1, 'Bayes Theorem', 1, 6)",
        params![sec_prob, mat2_id],
    )
    .unwrap();

    let chunk_la_1 = format!("ck_la_1_{}", Uuid::now_v7());
    let chunk_la_2 = format!("ck_la_2_{}", Uuid::now_v7());
    let chunk_prob_1 = format!("ck_prob_1_{}", Uuid::now_v7());
    conn.execute(
        "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, bbox_json, token_count)
         VALUES (?1, ?2, ?3, 0, 'An eigenvector v of matrix A satisfies Av = lambda v for eigenvalue lambda.', 12, 12, NULL, 20)",
        params![chunk_la_1, sec_la, mat1_id],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, bbox_json, token_count)
         VALUES (?1, ?2, ?3, 1, 'Characteristic polynomial det(A - lambda I) = 0 determines eigenvalues. 特征值由特征多项式决定。', 13, 13, NULL, 22)",
        params![chunk_la_2, sec_la, mat1_id],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, bbox_json, token_count)
         VALUES (?1, ?2, ?3, 0, 'Bayes rule relates conditional probability P(A|B) to P(B|A).', 3, 3, NULL, 16)",
        params![chunk_prob_1, sec_prob, mat2_id],
    )
    .unwrap();

    let to_bytes = |v: Vec<f32>| -> Vec<u8> { v.iter().flat_map(|x| x.to_le_bytes()).collect() };
    conn.execute(
        "INSERT INTO chunk_vec (chunk_id, material_id, embedding) VALUES (?1, ?2, ?3)",
        params![chunk_la_1, mat1_id, to_bytes(mock_vec_for_text("eigen matrix"))],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO chunk_vec (chunk_id, material_id, embedding) VALUES (?1, ?2, ?3)",
        params![chunk_prob_1, mat2_id, to_bytes(mock_vec_for_text("bayes probability"))],
    )
    .unwrap();

    let plan = plan_upsert(
        conn,
        StudyPlanInput {
            id: None,
            title: "LA Midterm Plan".to_string(),
            goal: Some("Master eigen decomposition".to_string()),
            deadline: None,
            course_id: Some(c1.id.clone()),
            material_ids: vec![mat1_id.clone()],
        },
    )
    .unwrap();

    let kp_prereq = Uuid::now_v7().to_string();
    let kp1_id = Uuid::now_v7().to_string();
    conn.execute(
        "INSERT INTO knowledge_point (id, course_id, material_id, section_id, title, summary, difficulty, importance, tags_json, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, 'Determinants', 'Scalar invariant of square matrices', 2, 4, '[]', ?5, ?5)",
        params![kp_prereq, c1.id, mat1_id, sec_la, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO knowledge_point (id, course_id, material_id, section_id, title, summary, difficulty, importance, tags_json, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, 'Eigenvalues', 'Roots of characteristic polynomial', 4, 5, '[]', ?5, ?5)",
        params![kp1_id, c1.id, mat1_id, sec_la, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO knowledge_point_prereq (kp_id, prereq_kp_id, strength) VALUES (?1, ?2, 0.9)",
        params![kp1_id, kp_prereq],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO knowledge_point_chunk (kp_id, chunk_id) VALUES (?1, ?2)",
        params![kp1_id, chunk_la_1],
    )
    .unwrap();

    let mistake_id = Uuid::now_v7().to_string();
    conn.execute(
        "INSERT INTO mistake (id, course_id, question_id, attempt_id, kp_id, status, error_type, error_reason, diagnosis, source_image_path, stem, notes, created_at, updated_at)
         VALUES (?1, ?2, NULL, NULL, ?3, 'open', 'concept_unclear', 'Forgot det(A - lambda I) = 0', 'Review characteristic equation', NULL, 'Find eigenvalues of [[2,0],[0,3]]', 'Check sign', ?4, ?4)",
        params![mistake_id, c1.id, kp1_id, now],
    )
    .unwrap();

    let artifact_id = Uuid::now_v7().to_string();
    conn.execute(
        "INSERT INTO artifact (id, course_id, material_id, plan_id, task_id, skill_id, stage, output_type, title, out_lang, detail_tier, content_md, metadata_json, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, NULL, 'ks.learn.lecture-notes', 'learn', 'notes', 'Eigen Lecture Notes', 'en-US', 'standard', ?5, '{}', ?6, ?6)",
        params![
            artifact_id,
            c1.id,
            mat1_id,
            plan.id,
            format!("Lecture notes explaining Av = lambda v [[cite:{chunk_la_1}|p.12]]."),
            now
        ],
    )
    .unwrap();

    SeededFixtures {
        course1_id: c1.id,
        course2_id: c2.id,
        mat1_id,
        plan_id: plan.id,
        kp1_id,
        mistake_id,
        artifact_id,
        chunk_la_1,
        chunk_la_2,
        chunk_prob_1,
    }
}

fn collect_emitter() -> (
    TutorEmitter,
    Arc<Mutex<Vec<TutorStreamEvent>>>,
    Arc<Notify>,
) {
    let events: Arc<Mutex<Vec<TutorStreamEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let done_notify = Arc::new(Notify::new());
    let ev_clone = Arc::clone(&events);
    let dn_clone = Arc::clone(&done_notify);
    let emitter: TutorEmitter = Arc::new(move |ev| {
        let is_terminal = matches!(ev, TutorStreamEvent::Done(_) | TutorStreamEvent::Error(_));
        ev_clone.lock().unwrap().push(ev);
        if is_terminal {
            // One observer per stream. Retain the permit if cancellation finishes before the wait.
            dn_clone.notify_one();
        }
    });
    (emitter, events, done_notify)
}

#[test]
fn t1_m4_01_1_migration_0005_and_session_crud_cascade() {
    let (_dir, state, fx) = setup_m4_state(false);
    let conn = state.db.lock().unwrap();

    let uv: i64 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert!(uv >= 6, "Expected schema user_version >= 6, got {uv}");

    let s_global = tutor_session_create(
        &conn,
        CreateTutorSessionInput {
            scope_type: Some("global".to_string()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(s_global.scope_type, "global");

    let s_course = tutor_session_create(
        &conn,
        CreateTutorSessionInput {
            scope_type: Some("course".to_string()),
            scope_id: Some(fx.course1_id.clone()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(s_course.title, "Linear Algebra");

    let s_plan = tutor_session_create(
        &conn,
        CreateTutorSessionInput {
            scope_type: Some("plan".to_string()),
            scope_id: Some(fx.plan_id.clone()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(s_plan.scope_type, "plan");

    let s_mat = tutor_session_create(
        &conn,
        CreateTutorSessionInput {
            scope_type: Some("material".to_string()),
            scope_id: Some(fx.mat1_id.clone()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(s_mat.material_id.as_deref(), Some(fx.mat1_id.as_str()));

    let s_kp = tutor_session_create(
        &conn,
        CreateTutorSessionInput {
            scope_type: Some("kp".to_string()),
            scope_id: Some(fx.kp1_id.clone()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(s_kp.kp_id.as_deref(), Some(fx.kp1_id.as_str()));

    let s_ms = tutor_session_create(
        &conn,
        CreateTutorSessionInput {
            scope_type: Some("mistake".to_string()),
            scope_id: Some(fx.mistake_id.clone()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(s_ms.mistake_id.as_deref(), Some(fx.mistake_id.as_str()));

    let s_art = tutor_session_create(
        &conn,
        CreateTutorSessionInput {
            scope_type: Some("artifact".to_string()),
            scope_id: Some(fx.artifact_id.clone()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(s_art.artifact_id.as_deref(), Some(fx.artifact_id.as_str()));

    assert_eq!(tutor_session_list(&conn, None, None).unwrap().len(), 7);
    assert_eq!(
        tutor_session_list(&conn, Some("course"), Some(&fx.course1_id))
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        tutor_session_list(&conn, Some("course"), Some(&fx.course2_id))
            .unwrap()
            .len(),
        0
    );

    conn.execute(
        "INSERT INTO tutor_message (id, session_id, role, content, created_at)
         VALUES ('msg_cascade_1', ?1, 'user', 'Cascade check', '2026-12-03T10:00:00.000Z')",
        [&s_course.id],
    )
    .unwrap();
    assert_eq!(tutor_session_get(&conn, &s_course.id).unwrap().messages.len(), 1);

    tutor_session_delete(&conn, &s_course.id).unwrap();
    let orphan_msgs: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM tutor_message WHERE session_id = ?1",
            [&s_course.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(orphan_msgs, 0);
}

#[tokio::test]
async fn t1_m4_01_2_global_session_auto_title_and_history_window() {
    let (_dir, state, _fx) = setup_m4_state(false);
    let server = MockServer::start().await;
    configure_mock_main(&state, &server.uri());

    let sess = {
        let conn = state.db.lock().unwrap();
        tutor_session_create(
            &conn,
            CreateTutorSessionInput {
                scope_type: Some("global".to_string()),
                ..Default::default()
            },
        )
        .unwrap()
    };

    let sse_1 = "data: {\"id\":\"c1\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Turn one answer.\"}}],\"usage\":{\"prompt_tokens\":30,\"completion_tokens\":10}}\n\ndata: [DONE]\n\n";
    let sse_2 = "data: {\"id\":\"c2\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Turn two answer.\"}}],\"usage\":{\"prompt_tokens\":60,\"completion_tokens\":12}}\n\ndata: [DONE]\n\n";
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(sse_1),
        )
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(sse_2),
        )
        .mount(&server)
        .await;

    let long_first_prompt = "Explain how the spectral theorem applies to real symmetric matrices and orthogonal bases in detail";
    let (emitter1, _ev1, notify1) = collect_emitter();
    tutor_send_with_emitter(
        Arc::clone(&state),
        TutorSendInput {
            session_id: sess.id.clone(),
            content: long_first_prompt.to_string(),
            ..Default::default()
        },
        emitter1,
    )
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(5), notify1.notified())
        .await
        .unwrap();

    let after_turn1 = tutor_session_get(&state.db.lock().unwrap(), &sess.id).unwrap();
    assert!(
        after_turn1.session.title.ends_with('…'),
        "Expected truncated global auto-title ending with ellipsis, got: {}",
        after_turn1.session.title
    );
    assert!(
        after_turn1.session.title.chars().count() <= 49,
        "Expected auto-title <= 48 chars + ellipsis, got: {}",
        after_turn1.session.title
    );
    assert_eq!(after_turn1.messages.len(), 2);

    let (emitter2, _ev2, notify2) = collect_emitter();
    tutor_send_with_emitter(
        Arc::clone(&state),
        TutorSendInput {
            session_id: sess.id.clone(),
            content: "Give a 2x2 concrete example.".to_string(),
            ..Default::default()
        },
        emitter2,
    )
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(5), notify2.notified())
        .await
        .unwrap();

    let reqs = server.received_requests().await.unwrap();
    assert_eq!(reqs.len(), 2);
    let body2 = String::from_utf8_lossy(&reqs[1].body);
    assert!(
        body2.contains("spectral theorem applies") && body2.contains("Turn one answer."),
        "Expected second turn prompt to carry prior user & assistant history: {body2}"
    );
}

#[tokio::test]
async fn t1_m4_02_1_rag_grounded_streaming_and_citations_persist() {
    let (_dir, state, fx) = setup_m4_state(false);
    let server = MockServer::start().await;
    configure_mock_main(&state, &server.uri());

    let sess = {
        let conn = state.db.lock().unwrap();
        tutor_session_create(
            &conn,
            CreateTutorSessionInput {
                scope_type: Some("material".to_string()),
                scope_id: Some(fx.mat1_id.clone()),
                ..Default::default()
            },
        )
        .unwrap()
    };

    let sse_body = format!(
        "data: {{\"id\":\"c1\",\"choices\":[{{\"index\":0,\"delta\":{{\"content\":\"Eigenvalue means \"}}}}]}}\n\n\
         data: {{\"id\":\"c1\",\"choices\":[{{\"index\":0,\"delta\":{{\"content\":\"$Av = \\\\lambda v$ [cite:{c1}|p.12].\"}}}}],\"usage\":{{\"prompt_tokens\":120,\"completion_tokens\":45,\"total_tokens\":165}}}}\n\n\
         data: [DONE]\n\n",
        c1 = fx.chunk_la_1
    );
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(sse_body),
        )
        .mount(&server)
        .await;

    let (emitter, events, notify) = collect_emitter();
    let ack = tutor_send_with_emitter(
        Arc::clone(&state),
        TutorSendInput {
            session_id: sess.id.clone(),
            content: "What is an eigenvalue?".to_string(),
            ..Default::default()
        },
        emitter,
    )
    .await
    .unwrap();
    assert!(!ack.stream_id.is_empty());
    assert!(!ack.user_message_id.is_empty());
    assert!(!ack.assistant_message_id.is_empty());

    tokio::time::timeout(Duration::from_secs(5), notify.notified())
        .await
        .unwrap();

    let evs = events.lock().unwrap().clone();
    assert!(evs.iter().any(|e| matches!(e, TutorStreamEvent::Delta(_))));
    let done = evs
        .iter()
        .find_map(|e| match e {
            TutorStreamEvent::Done(p) => Some(p.clone()),
            _ => None,
        })
        .expect("Expected Done event");
    assert!(!done.cancelled);
    assert!(done.content.contains(&format!("[[cite:{}|p.12]]", fx.chunk_la_1)));
    assert_eq!(done.citations.len(), 1);
    assert_eq!(done.citations[0].chunk_id, fx.chunk_la_1);

    let conn = state.db.lock().unwrap();
    let detail = tutor_session_get(&conn, &sess.id).unwrap();
    assert_eq!(detail.messages.len(), 2);
    let asst = &detail.messages[1];
    assert_eq!(asst.citations.len(), 1);
    assert!(
        asst.citations_json
            .as_deref()
            .unwrap_or("")
            .contains(&fx.chunk_la_1)
    );
    let usage_cnt: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM llm_usage WHERE model = 'mock-main'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(usage_cnt, 1);
}

#[tokio::test]
async fn t1_m4_02_2_kp_mistake_and_artifact_scope_context_grounding() {
    let (_dir, state, fx) = setup_m4_state(false);
    let server = MockServer::start().await;
    configure_mock_main(&state, &server.uri());

    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string("data: {\"choices\":[{\"delta\":{\"content\":\"Grounded.\"}}]}\n\ndata: [DONE]\n\n"),
        )
        .mount(&server)
        .await;

    for (scope_type, scope_id) in [
        ("kp", fx.kp1_id.clone()),
        ("mistake", fx.mistake_id.clone()),
        ("artifact", fx.artifact_id.clone()),
    ] {
        let sess = {
            let conn = state.db.lock().unwrap();
            tutor_session_create(
                &conn,
                CreateTutorSessionInput {
                    scope_type: Some(scope_type.to_string()),
                    scope_id: Some(scope_id),
                    ..Default::default()
                },
            )
            .unwrap()
        };
        let (emitter, _ev, notify) = collect_emitter();
        tutor_send_with_emitter(
            Arc::clone(&state),
            TutorSendInput {
                session_id: sess.id,
                content: format!("Explain this {scope_type} context."),
                ..Default::default()
            },
            emitter,
        )
        .await
        .unwrap();
        tokio::time::timeout(Duration::from_secs(5), notify.notified())
            .await
            .unwrap();
    }

    let reqs = server.received_requests().await.unwrap();
    assert_eq!(reqs.len(), 3);
    let kp_body = String::from_utf8_lossy(&reqs[0].body);
    assert!(kp_body.contains("Eigenvalues") && kp_body.contains("Determinants"));
    let ms_body = String::from_utf8_lossy(&reqs[1].body);
    assert!(
        ms_body.contains("Find eigenvalues of [[2,0],[0,3]]")
            && ms_body.contains("Review characteristic equation")
    );
    let art_body = String::from_utf8_lossy(&reqs[2].body);
    assert!(art_body.contains("Eigen Lecture Notes") && art_body.contains("Av = lambda v"));
}

#[tokio::test]
async fn t2_m4_01_1_invalid_scope_missing_refs_and_empty_prompt() {
    let (_dir, state, fx) = setup_m4_state(false);
    let server = MockServer::start().await;
    configure_mock_main(&state, &server.uri());

    {
        let conn = state.db.lock().unwrap();
        assert_eq!(
            tutor_session_create(
                &conn,
                CreateTutorSessionInput {
                    scope_type: Some("unsupported_scope".to_string()),
                    ..Default::default()
                },
            )
            .unwrap_err()
            .code,
            "invalid_input"
        );
        for scope in ["course", "plan", "material", "kp", "mistake", "artifact"] {
            assert_eq!(
                tutor_session_create(
                    &conn,
                    CreateTutorSessionInput {
                        scope_type: Some(scope.to_string()),
                        ..Default::default()
                    },
                )
                .unwrap_err()
                .code,
                "invalid_input",
                "Expected invalid_input when scopeId is omitted for {scope}"
            );
        }
        assert_eq!(
            tutor_session_create(
                &conn,
                CreateTutorSessionInput {
                    scope_type: Some("course".to_string()),
                    scope_id: Some("missing-course".to_string()),
                    ..Default::default()
                },
            )
            .unwrap_err()
            .code,
            "course_not_found"
        );
        assert_eq!(
            tutor_session_create(
                &conn,
                CreateTutorSessionInput {
                    scope_type: Some("material".to_string()),
                    scope_id: Some("missing-mat".to_string()),
                    ..Default::default()
                },
            )
            .unwrap_err()
            .code,
            "material_not_found"
        );
        assert_eq!(
            tutor_session_create(
                &conn,
                CreateTutorSessionInput {
                    scope_type: Some("kp".to_string()),
                    scope_id: Some("missing-kp".to_string()),
                    ..Default::default()
                },
            )
            .unwrap_err()
            .code,
            "invalid_input"
        );
        assert_eq!(
            tutor_session_create(
                &conn,
                CreateTutorSessionInput {
                    scope_type: Some("mistake".to_string()),
                    scope_id: Some("missing-mistake".to_string()),
                    ..Default::default()
                },
            )
            .unwrap_err()
            .code,
            "mistake_not_found"
        );
        assert_eq!(
            tutor_session_create(
                &conn,
                CreateTutorSessionInput {
                    scope_type: Some("artifact".to_string()),
                    scope_id: Some("missing-artifact".to_string()),
                    ..Default::default()
                },
            )
            .unwrap_err()
            .code,
            "artifact_not_found"
        );
    }

    let valid_sess = {
        let conn = state.db.lock().unwrap();
        tutor_session_create(
            &conn,
            CreateTutorSessionInput {
                scope_type: Some("course".to_string()),
                scope_id: Some(fx.course1_id),
                ..Default::default()
            },
        )
        .unwrap()
    };
    let err = tutor_send_with_emitter(
        Arc::clone(&state),
        TutorSendInput {
            session_id: valid_sess.id,
            content: "   \n\t ".to_string(),
            ..Default::default()
        },
        Arc::new(|_| {}),
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "invalid_input");
}

#[test]
fn t2_m4_01_2_session_get_delete_not_found_and_cancel_idempotent() {
    let (_dir, state, _fx) = setup_m4_state(false);
    {
        let conn = state.db.lock().unwrap();
        assert_eq!(
            tutor_session_get(&conn, "nonexistent-session-id")
                .unwrap_err()
                .code,
            "tutor_session_not_found"
        );
        assert_eq!(
            tutor_session_get(&conn, "   ").unwrap_err().code,
            "invalid_input"
        );
        assert_eq!(
            tutor_session_delete(&conn, "nonexistent-session-id")
                .unwrap_err()
                .code,
            "tutor_session_not_found"
        );
        assert_eq!(
            tutor_session_delete(&conn, "").unwrap_err().code,
            "invalid_input"
        );
    }
    assert!(tutor_cancel(&state, "unknown-stream-id").is_ok());
    assert_eq!(tutor_cancel(&state, "   ").unwrap_err().code, "invalid_input");
}

#[tokio::test]
async fn t2_m4_02_1_sidecar_offline_lexical_fallback_and_citation_code_math_guards() {
    let (_dir, state, fx) = setup_m4_state(true);
    let sess = {
        let conn = state.db.lock().unwrap();
        tutor_session_create(
            &conn,
            CreateTutorSessionInput {
                scope_type: Some("material".to_string()),
                scope_id: Some(fx.mat1_id.clone()),
                ..Default::default()
            },
        )
        .unwrap()
    };

    let assembled = build_tutor_context(
        &state,
        BuildTutorContextParams {
            session: &sess,
            user_query: "特征值 polynomial",
            context_snippet: None,
            focus_material_id: None,
            focus_kp_id: None,
            focus_mistake_id: None,
            focus_artifact_id: None,
            top_k: 6,
            context_window: Some(32_000),
            out_lang: "zh-CN",
            exclude_msg_ids: &[],
        },
    )
    .await
    .unwrap();
    assert!(
        assembled.retrieved_chunk_ids.contains(&fx.chunk_la_2),
        "Expected lexical fallback to retrieve chunk_la_2, got: {:?}",
        assembled.retrieved_chunk_ids
    );
    assert!(!assembled.retrieved_chunk_ids.contains(&fx.chunk_prob_1));

    let raw = format!(
        "Prose [cite:{c1}|p.12].\n\n\
         ```md\n[cite:{c_other}|p.3]\n```\n\n\
         Inline math $a + [cite:{c_other}|p.3]$ and display:\n\n\
         $$\nx = [cite:{c_other}|p.3]\n$$",
        c1 = fx.chunk_la_1,
        c_other = fx.chunk_prob_1
    );
    let normalized = normalize_tutor_citations(&raw);
    assert!(normalized.contains(&format!("[[cite:{}|p.12]]", fx.chunk_la_1)));
    assert!(
        !normalized.contains(&format!("[[cite:{}|p.3]]", fx.chunk_prob_1)),
        "Code/math citations must not be rewritten to double brackets: {normalized}"
    );
    let ids = extract_citation_ids(&normalized);
    assert_eq!(ids, vec![fx.chunk_la_1.clone()]);

    let conn = state.db.lock().unwrap();
    let (resolved, _) = resolve_and_serialize_citations(&conn, &normalized).unwrap();
    assert_eq!(resolved.len(), 1);
    assert_eq!(resolved[0].chunk_id, fx.chunk_la_1);
}

#[tokio::test]
async fn t2_m4_02_2_stream_cancel_and_http_error_cleanup() {
    let (_dir, state, _fx) = setup_m4_state(false);
    let server = MockServer::start().await;
    configure_mock_main(&state, &server.uri());

    let sess = {
        let conn = state.db.lock().unwrap();
        tutor_session_create(
            &conn,
            CreateTutorSessionInput {
                scope_type: Some("global".to_string()),
                ..Default::default()
            },
        )
        .unwrap()
    };

    // 1. Delayed SSE cancelled before delta -> Done { cancelled: true }, empty assistant deleted
    let delayed = Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_delay(Duration::from_secs(5))
                .set_body_string("data: {\"choices\":[{\"delta\":{\"content\":\"late\"}}]}\n\ndata: [DONE]\n\n"),
        )
        .up_to_n_times(1)
        .expect(1)
        .mount_as_scoped(&server)
        .await;

    let (emitter_cancel, events_cancel, notify_cancel) = collect_emitter();
    let ack_cancel = tutor_send_with_emitter(
        Arc::clone(&state),
        TutorSendInput {
            session_id: sess.id.clone(),
            content: "Cancel me promptly".to_string(),
            ..Default::default()
        },
        emitter_cancel,
    )
    .await
    .unwrap();
    // Under load, a timer can fire before the HTTP request even starts.
    // Then the delayed mock consumes the next turn intended to return 500.
    tokio::time::timeout(Duration::from_secs(5), delayed.wait_until_satisfied())
        .await
        .expect("the delayed SSE request must reach the server before cancellation");
    tutor_cancel(&state, &ack_cancel.stream_id).unwrap();
    tokio::time::timeout(Duration::from_secs(5), notify_cancel.notified())
        .await
        .unwrap();

    let ev_c = events_cancel.lock().unwrap().clone();
    let done_c = ev_c
        .iter()
        .find_map(|e| match e {
            TutorStreamEvent::Done(p) => Some(p.clone()),
            _ => None,
        })
        .expect("Expected Done event on cancel");
    assert!(done_c.cancelled);
    // Reproduce a fast cancel deterministically: completion happens before
    // the observer even creates its future. notify_waiters() loses this event.
    let (replay, _, replay_done) = collect_emitter();
    replay(TutorStreamEvent::Done(done_c));
    tokio::time::timeout(Duration::from_millis(100), replay_done.notified())
        .await
        .expect("completion before subscription must keep its permit");
    assert!(state.streams.lock().unwrap().is_empty());
    {
        let conn = state.db.lock().unwrap();
        let detail = tutor_session_get(&conn, &sess.id).unwrap();
        assert_eq!(detail.messages.len(), 1);
        assert_eq!(detail.messages[0].role, "user");
    }

    // 2. HTTP 500 -> Error event emitted, empty assistant deleted, prior user message kept
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(500).set_body_string("internal failure"))
        .mount(&server)
        .await;

    let (emitter_err, events_err, notify_err) = collect_emitter();
    tutor_send_with_emitter(
        Arc::clone(&state),
        TutorSendInput {
            session_id: sess.id.clone(),
            content: "Trigger 500 error".to_string(),
            ..Default::default()
        },
        emitter_err,
    )
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(5), notify_err.notified())
        .await
        .unwrap();

    let ev_e = events_err.lock().unwrap().clone();
    assert!(
        ev_e.iter().any(|e| matches!(e, TutorStreamEvent::Error(_))),
        "Expected Error event on HTTP 500, got: {ev_e:?}"
    );
    assert!(state.streams.lock().unwrap().is_empty());
    let detail_after_err = tutor_session_get(&state.db.lock().unwrap(), &sess.id).unwrap();
    assert_eq!(detail_after_err.messages.len(), 2);
    assert!(detail_after_err.messages.iter().all(|m| m.role == "user"));
}

#[tokio::test]
async fn t1_m4b_01_interactive_templates_sandbox_and_html_export() {
    let (dir, state, fx) = setup_m4_state(false);
    {
        let conn = state.db.lock().unwrap();
        let seeded = knowstar_lib::interactive::seed_builtin_templates(&conn).unwrap();
        assert_eq!(seeded, 8, "Expected 8 builtin interactive templates");
        let list = knowstar_lib::interactive::list_templates(&conn).unwrap();
        assert_eq!(list.len(), 8);
    }

    let payload = serde_json::json!({
        "title": "Escape Test",
        "cards": [{
            "id": "c1",
            "front": "Payload </script><script>window.__TAURI__.invoke('boom')</script>",
            "back": "Safe & sound"
        }]
    })
    .to_string();

    let created = knowstar_lib::interactive::create_interactive_artifact(
        &state,
        knowstar_lib::interactive::CreateInteractiveArtifactInput {
            course_id: Some(fx.course1_id.clone()),
            material_id: None,
            plan_id: None,
            kp_id: None,
            template_slug: Some("flashcards".to_string()),
            title: "Flashcards Escape E2E".to_string(),
            ks_data_json: Some(payload),
            raw_html: None,
            prompt: None,
            out_lang: Some("en-US".to_string()),
        },
    )
    .await
    .unwrap();
    assert_eq!(created.summary.output_type, "interactive_html");
    assert!(
        !created.content_md.contains("</script><script>window.__TAURI__"),
        "ks-data JSON must escape </script> tags"
    );
    assert!(created.content_md.contains("\\u003c/script\\u003e"));

    let resp = knowstar_lib::interactive::handle_ks_sandbox_request(
        &state,
        &format!("http://ks-sandbox.localhost/artifact/{}", created.summary.id),
    );
    assert_eq!(resp.status(), 200);
    let csp = resp
        .headers()
        .get("Content-Security-Policy")
        .unwrap()
        .to_str()
        .unwrap();
    assert!(csp.contains("default-src 'none'"));
    assert!(csp.contains("connect-src 'none'"));
    assert_eq!(
        resp.headers().get("X-Content-Type-Options").unwrap(),
        "nosniff"
    );
    assert_eq!(resp.headers().get("Cache-Control").unwrap(), "no-store");
    let body_html = String::from_utf8(resp.body().clone()).unwrap();
    assert!(body_html.contains("knowstar-sandbox"));

    let html_out = dir.path().join("interactive_export.html");
    let export_res = knowstar_lib::export::export_artifact(
        &state,
        knowstar_lib::export::ExportArtifactRequest {
            format: knowstar_lib::export::ExportFormat::Html,
            artifact_ids: vec![created.summary.id.clone()],
            output_path: html_out.to_string_lossy().into_owned(),
            include_citations: false,
            title: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(export_res.format, knowstar_lib::export::ExportFormat::Html);
    assert!(html_out.is_file() && export_res.bytes_written > 0);
}

#[tokio::test]
async fn t2_m4b_01_sandbox_security_unknown_lib_external_script_and_repair_limit() {
    let (_dir, state, fx) = setup_m4_state(false);
    let server = MockServer::start().await;
    configure_mock_main(&state, &server.uri());

    // 1. Unknown ks-lib:// rejected
    let unknown_lib_err = knowstar_lib::interactive::create_interactive_artifact(
        &state,
        knowstar_lib::interactive::CreateInteractiveArtifactInput {
            course_id: Some(fx.course1_id.clone()),
            material_id: None,
            plan_id: None,
            kp_id: None,
            template_slug: None,
            title: "Bad Lib".to_string(),
            ks_data_json: None,
            raw_html: Some("<html><script src=\"ks-lib://evil\"></script></html>".to_string()),
            prompt: None,
            out_lang: None,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(unknown_lib_err.code, "sandbox_invalid");

    // 2. External script URL stripped cleanly
    let ext_art = knowstar_lib::interactive::create_interactive_artifact(
        &state,
        knowstar_lib::interactive::CreateInteractiveArtifactInput {
            course_id: Some(fx.course1_id.clone()),
            material_id: None,
            plan_id: None,
            kp_id: None,
            template_slug: None,
            title: "Ext Script".to_string(),
            ks_data_json: None,
            raw_html: Some("<html><script src=\"https://evil.example/x.js\"></script></html>".to_string()),
            prompt: None,
            out_lang: None,
        },
    )
    .await
    .unwrap();
    assert!(!ext_art.content_md.contains("evil.example"));
    assert!(!ext_art.content_md.contains("<script"));

    // 3. 2-round repair cap
    let art = knowstar_lib::interactive::create_interactive_artifact(
        &state,
        knowstar_lib::interactive::CreateInteractiveArtifactInput {
            course_id: Some(fx.course1_id.clone()),
            material_id: None,
            plan_id: None,
            kp_id: None,
            template_slug: None,
            title: "Repair Cap".to_string(),
            ks_data_json: None,
            raw_html: Some("<!doctype html><html><body><script>broken()</script></body></html>".to_string()),
            prompt: None,
            out_lang: None,
        },
    )
    .await
    .unwrap();

    let fixed_json = serde_json::json!({
        "html": "<!doctype html><html><body><script>console.log('ok')</script></body></html>",
        "summary": "Fixed broken call"
    })
    .to_string();
    let llm_resp = serde_json::json!({
        "id": "chatcmpl-repair",
        "object": "chat.completion",
        "choices": [{
            "index": 0,
            "message": { "role": "assistant", "content": fixed_json },
            "finish_reason": "stop"
        }],
        "usage": { "prompt_tokens": 20, "completion_tokens": 15, "total_tokens": 35 }
    });
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(llm_resp))
        .mount(&server)
        .await;

    let err_report = knowstar_lib::interactive::SandboxRuntimeError {
        artifact_id: art.summary.id.clone(),
        message: "ReferenceError: broken is not defined".to_string(),
        line: Some(1),
        col: Some(1),
        stack: None,
    };

    let r1 = knowstar_lib::interactive::repair_interactive_artifact(
        &state,
        &art.summary.id,
        err_report.clone(),
    )
    .await
    .unwrap();
    assert_eq!(r1.repair_round, 1);

    let r2 = knowstar_lib::interactive::repair_interactive_artifact(
        &state,
        &art.summary.id,
        err_report.clone(),
    )
    .await
    .unwrap();
    assert_eq!(r2.repair_round, 2);

    let r3_err = knowstar_lib::interactive::repair_interactive_artifact(
        &state,
        &art.summary.id,
        err_report,
    )
    .await
    .unwrap_err();
    assert_eq!(r3_err.code, "repair_limit_exceeded");
}

#[test]
fn t1_m4b_02_tutor_save_to_note_and_flashcard_create() {
    let (_dir, state, fx) = setup_m4_state(false);
    let mut conn = state.db.lock().unwrap();

    let sess = tutor_session_create(
        &conn,
        CreateTutorSessionInput {
            title: Some("Eigen Note Session".to_string()),
            scope_type: Some("material".to_string()),
            scope_id: Some(fx.mat1_id.clone()),
            material_id: Some(fx.mat1_id.clone()),
            ..Default::default()
        },
    )
    .unwrap();

    let now_iso = "2026-12-05T10:00:00Z";
    conn.execute(
        "INSERT INTO tutor_message (id, session_id, role, content, citations_json, token_in, token_out, created_at)
         VALUES (?1, ?2, 'user', 'What is spectral theorem?', NULL, 0, 0, ?3)",
        params!["tm-u1", sess.id, now_iso],
    )
    .unwrap();
    let cite_content = format!("Symmetric matrices diagonalize orthogonally [[cite:{}|p.1]].", fx.chunk_la_1);
    conn.execute(
        "INSERT INTO tutor_message (id, session_id, role, content, citations_json, token_in, token_out, created_at)
         VALUES (?1, ?2, 'assistant', ?3, NULL, 10, 20, ?4)",
        params!["tm-a1", sess.id, cite_content, now_iso],
    )
    .unwrap();

    let note = knowstar_lib::tutor::repo::save_tutor_to_note(
        &conn,
        knowstar_lib::tutor::repo::TutorSaveToNoteInput {
            session_id: sess.id.clone(),
            message_ids: None,
            title: Some("Spectral Note".to_string()),
        },
    )
    .unwrap();
    assert_eq!(note.summary.output_type, "document");
    assert_eq!(note.summary.skill_id, "tutor.note");
    assert!(note.content_md.contains(&format!("[[cite:{}|p.1]]", fx.chunk_la_1)));
    assert!(note.citations.contains_key(&fx.chunk_la_1));

    // flashcard_create resolving course_id from material_id
    let fc = knowstar_lib::learning::create_flashcard(
        &mut conn,
        knowstar_lib::learning::CreateFlashcardInput {
            course_id: None,
            material_id: Some(fx.mat1_id.clone()),
            plan_id: None,
            kp_id: Some(fx.kp1_id.clone()),
            front: "Spectral Theorem".to_string(),
            back: "Real symmetric matrix => orthogonal eigenbasis".to_string(),
            tags: Some(vec!["linear-algebra".to_string()]),
        },
    )
    .unwrap();
    assert_eq!(fc.course_id, fx.course1_id);
    let rc_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM review_card WHERE flashcard_id = ?1",
            params![fc.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(rc_count, 1);

    let missing_ref_err = knowstar_lib::learning::create_flashcard(
        &mut conn,
        knowstar_lib::learning::CreateFlashcardInput {
            course_id: None,
            material_id: None,
            plan_id: None,
            kp_id: None,
            front: "F".to_string(),
            back: "B".to_string(),
            tags: None,
        },
    )
    .unwrap_err();
    assert_eq!(missing_ref_err.code, "invalid_input");
}
