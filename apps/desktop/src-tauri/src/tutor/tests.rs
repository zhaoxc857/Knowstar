use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::future::BoxFuture;
use rusqlite::{Connection, params};
use tempfile::tempdir;
use tokio::sync::Notify;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::db::{now_millis, open_db};
use crate::error::AppError;
use crate::llm::ModelCaps;
use crate::llm::gateway::{LlmGateway, RetryConfig};
use crate::llm::transport::DirectHttpTransport;
use crate::materials::{StudyPlanInput, course_create, material_delete, plan_upsert};
use crate::providers::{ProviderInput, ProviderKind, set_model_caps, upsert_provider};
use crate::secrets::MemoryStore;
use crate::settings::{AppSettings, ModelRef, ModelRole, Theme, set_settings};
use crate::sidecar::{
    DocTree, EmbedParams, EmbedResponse, ParseParams, SidecarClient, SidecarInfo, SidecarProgress,
};
use crate::state::AppState;
use crate::tutor::citations::{
    extract_citation_ids, finalize_citations, normalize_tutor_citations, resolve_and_serialize_citations,
};
use crate::tutor::context::{BuildTutorContextParams, build_tutor_context};
use crate::tutor::repo::{
    tutor_session_create, tutor_session_delete, tutor_session_get, tutor_session_list,
};
use crate::tutor::stream::{tutor_cancel, tutor_send_with_emitter};
use crate::tutor::types::{
    CreateTutorSessionInput, TutorEmitter, TutorSendInput, TutorStreamEvent,
};

mod live;

const EMBEDDING_DIM: usize = 1024;

struct MockTutorSidecar {
    fail_embed: bool,
}

fn mock_vec_for_text(text: &str) -> Vec<f32> {
    let mut v = vec![0.0_f32; EMBEDDING_DIM];
    if text.contains("eigen") || text.contains("特征值") || text.contains("matrix") {
        v[0] = 0.95;
        v[1] = 0.05;
    } else if text.contains("bayes") || text.contains("probability") {
        v[2] = 0.95;
        v[3] = 0.05;
    } else {
        v[4] = 1.0;
    }
    v
}

impl SidecarClient for MockTutorSidecar {
    fn ping(&self) -> BoxFuture<'_, crate::error::AppResult<SidecarInfo>> {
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
    ) -> BoxFuture<'_, crate::error::AppResult<DocTree>> {
        unreachable!()
    }

    fn embed(&self, params: EmbedParams) -> BoxFuture<'_, crate::error::AppResult<EmbedResponse>> {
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

fn build_state(conn: Connection, data_dir: &Path, fail_embed: bool) -> Arc<AppState> {
    let http = crate::http_client();
    let gateway = LlmGateway::with_transport(
        Arc::new(DirectHttpTransport::new(http.clone())),
        RetryConfig {
            max_retries: 0,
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
        sidecar: Arc::new(MockTutorSidecar { fail_embed }),
        data_dir: data_dir.to_path_buf(),
        resource_dir: None,
        app_version: "0.1.0".to_string(),
        import_locks: Arc::new(Mutex::new(HashMap::new())),
    })
}

fn configure_mock_main(state: &Arc<AppState>, base_url: &str) {
    let conn = state.db.lock().unwrap();
    let prov = upsert_provider(
        &conn,
        state.secrets.as_ref(),
        ProviderInput {
            id: None,
            name: "MockMain".to_string(),
            kind: ProviderKind::OpenaiCompatible,
            base_url: base_url.to_string(),
            api_key: Some("sk-test".to_string()),
        },
    )
    .unwrap();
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

struct SeededFixtures {
    course1_id: String,
    course2_id: String,
    mat1_id: String,
    mat2_id: String,
    plan_id: String,
    kp1_id: String,
    mistake_id: String,
    artifact_id: String,
}

fn seed_fixtures(conn: &mut Connection) -> SeededFixtures {
    let now = now_millis();
    let c1 = course_create(conn, "Linear Algebra", None).unwrap();
    let c2 = course_create(conn, "Probability", None).unwrap();

    let mat1_id = "mat_la_1".to_string();
    let mat2_id = "mat_prob_2".to_string();
    conn.execute(
        "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
         VALUES (?1, ?2, 'pdf', 'LA Textbook', '/tmp/la.pdf', 'sha1', 20, 'ready', ?3, ?3)",
        params![mat1_id, c1.id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
         VALUES (?1, ?2, 'pdf', 'Prob Textbook', '/tmp/prob.pdf', 'sha2', 15, 'ready', ?3, ?3)",
        params![mat2_id, c2.id, now],
    )
    .unwrap();

    conn.execute(
        "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
         VALUES ('sec_la_1', ?1, NULL, 0, 1, 'Eigenvalues and Eigenvectors', 10, 15)",
        [&mat1_id],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
         VALUES ('sec_prob_1', ?1, NULL, 0, 1, 'Bayes Theorem', 1, 6)",
        [&mat2_id],
    )
    .unwrap();

    conn.execute(
        "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, bbox_json, token_count)
         VALUES ('ck_la_1', 'sec_la_1', ?1, 0, 'An eigenvector v of matrix A satisfies Av = lambda v for eigenvalue lambda.', 12, 12, NULL, 20)",
        [&mat1_id],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, bbox_json, token_count)
         VALUES ('ck_la_2', 'sec_la_1', ?1, 1, 'Characteristic polynomial det(A - lambda I) = 0 determines eigenvalues.', 13, 13, NULL, 18)",
        [&mat1_id],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, bbox_json, token_count)
         VALUES ('ck_prob_1', 'sec_prob_1', ?1, 0, 'Bayes rule relates conditional probability P(A|B) to P(B|A).', 3, 3, NULL, 16)",
        [&mat2_id],
    )
    .unwrap();

    let to_bytes = |v: Vec<f32>| -> Vec<u8> { v.iter().flat_map(|x| x.to_le_bytes()).collect() };
    conn.execute(
        "INSERT INTO chunk_vec (chunk_id, material_id, embedding) VALUES ('ck_la_1', ?1, ?2)",
        params![mat1_id, to_bytes(mock_vec_for_text("eigen matrix"))],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO chunk_vec (chunk_id, material_id, embedding) VALUES ('ck_prob_1', ?1, ?2)",
        params![mat2_id, to_bytes(mock_vec_for_text("bayes probability"))],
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

    let kp_prereq = "kp_det".to_string();
    let kp1_id = "kp_eigen".to_string();
    conn.execute(
        "INSERT INTO knowledge_point (id, course_id, material_id, section_id, title, summary, difficulty, importance, tags_json, created_at, updated_at)
         VALUES (?1, ?2, ?3, 'sec_la_1', 'Determinants', 'Scalar invariant of square matrices', 2, 4, '[]', ?4, ?4)",
        params![kp_prereq, c1.id, mat1_id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO knowledge_point (id, course_id, material_id, section_id, title, summary, difficulty, importance, tags_json, created_at, updated_at)
         VALUES (?1, ?2, ?3, 'sec_la_1', 'Eigenvalues', 'Roots of characteristic polynomial', 4, 5, '[]', ?4, ?4)",
        params![kp1_id, c1.id, mat1_id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO knowledge_point_prereq (kp_id, prereq_kp_id, strength) VALUES (?1, ?2, 0.9)",
        params![kp1_id, kp_prereq],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO knowledge_point_chunk (kp_id, chunk_id) VALUES (?1, 'ck_la_1')",
        [&kp1_id],
    )
    .unwrap();

    let mistake_id = "ms_1".to_string();
    conn.execute(
        "INSERT INTO mistake (id, course_id, question_id, attempt_id, kp_id, status, error_type, error_reason, diagnosis, source_image_path, stem, notes, created_at, updated_at)
         VALUES (?1, ?2, NULL, NULL, ?3, 'open', 'concept_unclear', 'Forgot det(A - lambda I) = 0', 'Review characteristic equation', NULL, 'Find eigenvalues of [[2,0],[0,3]]', 'Check sign', ?4, ?4)",
        params![mistake_id, c1.id, kp1_id, now],
    )
    .unwrap();

    let artifact_id = "art_1".to_string();
    conn.execute(
        "INSERT INTO artifact (id, course_id, material_id, plan_id, task_id, skill_id, stage, output_type, title, out_lang, detail_tier, content_md, metadata_json, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, NULL, 'ks.learn.lecture-notes', 'learn', 'notes', 'Eigen Lecture Notes', 'en-US', 'standard', 'Lecture notes explaining Av = lambda v [[cite:ck_la_1|p.12]].', '{}', ?5, ?5)",
        params![artifact_id, c1.id, mat1_id, plan.id, now],
    )
    .unwrap();

    SeededFixtures {
        course1_id: c1.id,
        course2_id: c2.id,
        mat1_id,
        mat2_id,
        plan_id: plan.id,
        kp1_id,
        mistake_id,
        artifact_id,
    }
}

#[test]
fn migration_cascade_and_session_crud_filtering() {
    let tmp = tempdir().unwrap();
    let mut conn = open_db(&tmp.path().join("test.db")).unwrap();
    let fx = seed_fixtures(&mut conn);

    // Create sessions across supported scopes
    let s_global = tutor_session_create(
        &conn,
        CreateTutorSessionInput {
            title: None,
            scope_type: Some("global".to_string()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(s_global.scope_type, "global");
    assert!(
        matches!(s_global.title.as_str(), "New Tutor Session" | "AI 辅导"),
        "unexpected default title: {}",
        s_global.title
    );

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

    let _s_plan = tutor_session_create(
        &conn,
        CreateTutorSessionInput {
            scope_type: Some("plan".to_string()),
            scope_id: Some(fx.plan_id.clone()),
            ..Default::default()
        },
    )
    .unwrap();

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

    // Filtering
    assert_eq!(tutor_session_list(&conn, None, None).unwrap().len(), 7);
    assert_eq!(
        tutor_session_list(&conn, Some("course"), None)
            .unwrap()
            .len(),
        1
    );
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

    // Invalid / missing scope target
    let bad_course = tutor_session_create(
        &conn,
        CreateTutorSessionInput {
            scope_type: Some("course".to_string()),
            scope_id: Some("missing_c".to_string()),
            ..Default::default()
        },
    )
    .unwrap_err();
    assert_eq!(bad_course.code, "course_not_found");

    let bad_scope = tutor_session_create(
        &conn,
        CreateTutorSessionInput {
            scope_type: Some("unknown_scope".to_string()),
            ..Default::default()
        },
    )
    .unwrap_err();
    assert_eq!(bad_scope.code, "invalid_input");

    // Insert child message and verify ON DELETE CASCADE
    conn.execute(
        "INSERT INTO tutor_message (id, session_id, role, content, created_at)
         VALUES ('msg_child_1', ?1, 'user', 'Hello tutor', '2026-12-03T10:00:00.000Z')",
        [&s_course.id],
    )
    .unwrap();
    let detail = tutor_session_get(&conn, &s_course.id).unwrap();
    assert_eq!(detail.messages.len(), 1);

    tutor_session_delete(&conn, &s_course.id).unwrap();
    let child_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM tutor_message WHERE session_id = ?1",
            [&s_course.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(child_count, 0);

    let err_get = tutor_session_get(&conn, &s_course.id).unwrap_err();
    assert_eq!(err_get.code, "tutor_session_not_found");
    let err_del = tutor_session_delete(&conn, &s_course.id).unwrap_err();
    assert_eq!(err_del.code, "tutor_session_not_found");
}

#[tokio::test]
async fn context_assembly_scoping_enrichment_and_sidecar_offline_fallback() {
    let tmp = tempdir().unwrap();
    let mut conn = open_db(&tmp.path().join("ctx.db")).unwrap();
    let fx = seed_fixtures(&mut conn);

    let s_course = tutor_session_create(
        &conn,
        CreateTutorSessionInput {
            scope_type: Some("course".to_string()),
            scope_id: Some(fx.course1_id.clone()),
            kp_id: Some(fx.kp1_id.clone()),
            mistake_id: Some(fx.mistake_id.clone()),
            artifact_id: Some(fx.artifact_id.clone()),
            ..Default::default()
        },
    )
    .unwrap();

    // A bad historical association must not promote another course's chunk
    // ahead of the scoped search hits or make it a valid citation.
    conn.execute(
        "INSERT INTO knowledge_point_chunk (kp_id, chunk_id, relevance) VALUES (?1, 'ck_prob_1', 1)",
        [&fx.kp1_id],
    )
    .unwrap();

    // 1. Online sidecar: strictly scoped to course1 (no ck_prob_1)
    let state_online = build_state(conn, tmp.path(), false);
    let assembled = build_tutor_context(
        &state_online,
        BuildTutorContextParams {
            session: &s_course,
            user_query: "What is an eigenvalue?",
            context_snippet: Some("Av = lambda v"),
            focus_material_id: None,
            focus_kp_id: None,
            focus_mistake_id: None,
            focus_artifact_id: None,
            top_k: 6,
            context_window: Some(32_000),
            out_lang: "en-US",
            exclude_msg_ids: &[],
        },
    )
    .await
    .unwrap();

    assert!(assembled.retrieved_chunk_ids.contains(&"ck_la_1".to_string()));
    assert!(!assembled.retrieved_chunk_ids.contains(&"ck_prob_1".to_string()));
    let user_msg = &assembled.messages.last().unwrap().content;
    assert!(user_msg.contains("Determinants")); // KP prereq
    assert!(user_msg.contains("Forgot det(A - lambda I) = 0")); // Mistake
    assert!(user_msg.contains("Eigen Lecture Notes")); // Artifact
    assert!(user_msg.contains("Av = lambda v")); // context_snippet
    assert!(user_msg.contains("[chunk:ck_la_1|p.12]"));

    // The first retrieved chunk and the most recent history entry are budgeted too.
    {
        let conn = state_online.db.lock().unwrap();
        for (id, snippet) in [("previous1", "第一段选区"), ("previous2", "第二段选区")] {
            crate::tutor::repo::insert_message(
                &conn,
                crate::tutor::repo::InsertTutorMessageParams {
                    id,
                    session_id: &s_course.id,
                    role: "user",
                    content: "explain",
                    citations_json: None,
                    context_snippet: Some(snippet),
                    created_at: "2026-01-01T00:00:00.000Z",
                },
            )
            .unwrap();
        }
    }
    let history = build_tutor_context(
        &state_online,
        BuildTutorContextParams {
            session: &s_course,
            user_query: "刚才那段呢？",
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
    assert!(history.messages[1].content.contains("第一段选区"));
    assert!(history.messages[2].content.contains("第二段选区"));
    let long = "试验内容".repeat(4_000);
    let small = build_tutor_context(
        &state_online,
        BuildTutorContextParams {
            session: &s_course,
            user_query: "请用中文解释特征值",
            context_snippet: Some(&long),
            focus_material_id: None,
            focus_kp_id: None,
            focus_mistake_id: None,
            focus_artifact_id: None,
            top_k: 6,
            context_window: Some(2048),
            out_lang: "zh-CN",
            exclude_msg_ids: &[],
        },
    )
    .await
    .unwrap();
    assert!(
        crate::skills::executor::estimate_messages_tokens(&small.messages)
            + small.max_output_tokens as usize
            <= 2048
    );
    assert!(
        small
            .messages
            .last()
            .unwrap()
            .content
            .ends_with("请用中文解释特征值")
    );

    // 2. Offline sidecar: graceful lexical + KP fallback
    let mut conn2 = open_db(&tmp.path().join("ctx_offline.db")).unwrap();
    let fx2 = seed_fixtures(&mut conn2);
    let s_mat = tutor_session_create(
        &conn2,
        CreateTutorSessionInput {
            scope_type: Some("material".to_string()),
            scope_id: Some(fx2.mat1_id.clone()),
            ..Default::default()
        },
    )
    .unwrap();
    let state_offline = build_state(conn2, tmp.path(), true);
    let fallback = build_tutor_context(
        &state_offline,
        BuildTutorContextParams {
            session: &s_mat,
            user_query: "characteristic polynomial eigenvalue",
            context_snippet: None,
            focus_material_id: None,
            focus_kp_id: None,
            focus_mistake_id: None,
            focus_artifact_id: None,
            top_k: 6,
            context_window: Some(32_000),
            out_lang: "en-US",
            exclude_msg_ids: &[],
        },
    )
    .await
    .unwrap();
    assert!(
        fallback.retrieved_chunk_ids.iter().any(|id| id == "ck_la_1" || id == "ck_la_2"),
        "expected lexical fallback chunks, got {:?}",
        fallback.retrieved_chunk_ids
    );
    assert!(!fallback.retrieved_chunk_ids.contains(&"ck_prob_1".to_string()));

    // 3. Empty RAG results without error
    let empty = build_tutor_context(
        &state_offline,
        BuildTutorContextParams {
            session: &s_mat,
            user_query: "xyznonexistentterm999",
            context_snippet: None,
            focus_material_id: None,
            focus_kp_id: None,
            focus_mistake_id: None,
            focus_artifact_id: None,
            top_k: 6,
            context_window: Some(32_000),
            out_lang: "en-US",
            exclude_msg_ids: &[],
        },
    )
    .await
    .unwrap();
    assert!(empty.retrieved_chunk_ids.is_empty());
}

#[test]
fn citation_normalization_extraction_and_soft_delete_filtering() {
    let tmp = tempdir().unwrap();
    let mut conn = open_db(&tmp.path().join("cite.db")).unwrap();
    let fx = seed_fixtures(&mut conn);

    let raw = "See [[cite:ck_la_1|p.12]], [cite:ck_la_2], dup [[cite:ck_la_1|p.12]], \
               fake [[cite:ck_missing|p.9]], code `[cite:ck_prob_1]`, math $x + [cite:ck_prob_1]$.";
    let normalized = normalize_tutor_citations(raw);
    assert!(normalized.contains("[[cite:ck_la_1|p.12]]"));
    assert!(normalized.contains("[[cite:ck_la_2]]"));
    assert!(normalized.contains("`[cite:ck_prob_1]`"));
    assert!(normalized.contains("$x + [cite:ck_prob_1]$"));

    let ids = extract_citation_ids(&normalized);
    assert_eq!(ids, vec!["ck_la_1", "ck_la_2", "ck_missing"]);

    let (resolved, json) = resolve_and_serialize_citations(&conn, &normalized).unwrap();
    assert_eq!(resolved.len(), 2);
    assert_eq!(resolved[0].chunk_id, "ck_la_1");
    assert_eq!(resolved[1].chunk_id, "ck_la_2");
    assert!(json.contains("ck_la_1") && !json.contains("ck_missing"));

    // Soft-delete mat2 -> ck_prob_1 excluded from resolution
    material_delete(&mut conn, &fx.mat2_id).unwrap();
    let (resolved_deleted, _) =
        resolve_and_serialize_citations(&conn, "Deleted [[cite:ck_prob_1|p.3]]").unwrap();
    assert!(resolved_deleted.is_empty());
}

#[test]
fn citations_are_bound_to_the_sources_of_this_turn_and_live_materials() {
    let mut conn = crate::db::open_memory().unwrap();
    let fx = seed_fixtures(&mut conn);
    let supplied = ["ck_la_1".to_string(), "ck_la_2".to_string()];
    let raw = "实际页 [cite:ck_la_2|p.100]。补页 [[cite:ck_la_1]]。重复 [[cite:ck_la_2|wrong]]。其他课 [[cite:ck_prob_1|p.3]]。";
    let (body, refs, json) = finalize_citations(&conn, raw, &supplied, None, "zh-CN");
    assert_eq!(body, "实际页 [[cite:ck_la_2|p.13]]。补页 [[cite:ck_la_1|p.12]]。重复 [[cite:ck_la_2|p.13]]。其他课 〔出处未核实〕。");
    assert_eq!(extract_citation_ids(&body), ["ck_la_2", "ck_la_1"]);
    assert_eq!(refs.len(), 2);
    assert_eq!((refs[0].page_start, refs[1].page_start), (13, 12));
    assert_eq!(json, serde_json::to_string(&refs).unwrap());
    assert_eq!(finalize_citations(&conn, &body, &supplied, None, "zh-CN").0, body);
    for (ids, page) in [(&[][..], None), (&supplied[..], Some(99))] {
        let (body, refs, json) = finalize_citations(&conn, raw, ids, page, "en-US");
        assert!(!body.contains("cite:"));
        assert!(refs.is_empty());
        assert_eq!(json, "[]");
    }
    material_delete(&mut conn, &fx.mat1_id).unwrap();
    let (body, refs, json) = finalize_citations(&conn, raw, &supplied, None, "zh-CN");
    assert!(!body.contains("cite:"));
    assert!(refs.is_empty());
    assert_eq!(json, "[]");
}

#[tokio::test]
async fn local_page_answer_restores_short_source_ids_before_semantic_review() {
    use wiremock::matchers::body_partial_json;
    let tmp = tempdir().unwrap();
    let mut conn = open_db(&tmp.path().join("local-label.db")).unwrap();
    let fx = seed_fixtures(&mut conn);
    let chunk = "01a2c1a7-b927-7584-ac05-0c307e318b9b";
    conn.execute(
        "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, token_count)
         VALUES (?1, 'sec_la_1', ?2, 9, 'An identity matrix is square.', 9, 9, 12)",
        rusqlite::params![chunk, fx.mat1_id],
    ).unwrap();
    let session = tutor_session_create(&conn, CreateTutorSessionInput {
        scope_type: Some("material".into()),
        scope_id: Some(fx.mat1_id.clone()),
        ..Default::default()
    }).unwrap();
    let state = build_state(conn, tmp.path(), false);
    let server = MockServer::start().await;
    configure_mock_main(&state, &server.uri());
    state.db.lock().unwrap().execute("UPDATE provider SET kind='local' WHERE name='MockMain'", []).unwrap();
    let sse = concat!(
        "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Identity matrices are square [[cite:s1|p.9]].\\nMissing [[cite:s2|p.9]].\\nWrong [[cite:s1|p.8]].\\nLiteral \u{60}[[cite:s1|p.9]]\u{60}\"}}]}\n\n",
        "data: [DONE]\n\n"
    );
    Mock::given(method("POST")).and(path("/chat/completions"))
        .and(body_partial_json(serde_json::json!({"stream":true})))
        .respond_with(ResponseTemplate::new(200).insert_header("content-type","text/event-stream").set_body_string(sse))
        .expect(1).mount(&server).await;
    let checked = r#"{"checks":[{"id":1,"verdict":"supported","used":[1]}]}"#;
    Mock::given(method("POST")).and(path("/chat/completions"))
        .and(body_partial_json(serde_json::json!({"stream":false})))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "choices":[{"message":{"role":"assistant","content":checked},"finish_reason":"stop"}],
            "usage":{"prompt_tokens":40,"completion_tokens":9}
        }))).mount(&server).await;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    tutor_send_with_emitter(Arc::clone(&state), TutorSendInput {
        session_id: session.id.clone(),
        content: "Explain this matrix".into(),
        target_page: Some(9),
        material_id: Some(fx.mat1_id),
        ..Default::default()
    }, Arc::new(move |event| {
        if let TutorStreamEvent::Done(done) = event {
            let _ = tx.send(done);
        }
    })).await.unwrap();
    let done = tokio::time::timeout(Duration::from_secs(5), rx.recv()).await.unwrap().unwrap();
    let requests = server.received_requests().await.unwrap();
    let first = String::from_utf8_lossy(&requests[0].body);
    assert!(first.contains("[chunk:s1|p.9]"));
    assert!(!first.contains(chunk));
    assert_eq!(requests.len(), 2);
    assert!(String::from_utf8_lossy(&requests[1].body).contains("An identity matrix"));
    assert_eq!(done.citations.len(), 1);
    assert_eq!(done.citations[0].chunk_id, chunk);
    assert_eq!(done.content.matches(chunk).count(), 1);
    assert_eq!(done.content.matches("unverified source").count(), 2);
    assert!(done.content.contains("\u{60}[[cite:s1|p.9]]\u{60}"));
    let detail = tutor_session_get(&state.db.lock().unwrap(), &session.id).unwrap();
    assert_eq!(detail.messages.last().unwrap().content, done.content);
}

#[tokio::test]
async fn local_tutor_verifies_before_persistence_and_accounts_for_both_requests() {
    use wiremock::matchers::body_partial_json;
    let tmp = tempdir().unwrap();
    let mut conn = open_db(&tmp.path().join("verify.db")).unwrap();
    let fx = seed_fixtures(&mut conn);
    let session = tutor_session_create(&conn, CreateTutorSessionInput {
        scope_type: Some("material".to_owned()),
        scope_id: Some(fx.mat1_id.clone()),
        ..Default::default()
    }).unwrap();
    let state = build_state(conn, tmp.path(), false);
    let server = MockServer::start().await;
    configure_mock_main(&state,&server.uri());
    state.db.lock().unwrap().execute("UPDATE provider SET kind='local' WHERE name='MockMain'",[]).unwrap();
    let sse = concat!(
        "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Eigenvalues have no relation to matrices [cite:ck_la_1|p.8]. Unrelated claim [cite:ck_la_1]. [cite:ck_prob_1]\"}}],\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":9}}\n\n",
        "data: [DONE]\n\n"
    );
    Mock::given(method("POST")).and(path("/chat/completions"))
        .and(body_partial_json(serde_json::json!({"stream":true})))
        .respond_with(ResponseTemplate::new(200).insert_header("content-type","text/event-stream").set_body_string(sse))
        .expect(1).mount(&server).await;
    let result = r#"{"checks":[{"id":1,"verdict":"contradicted","used":[1]},{"id":2,"verdict":"insufficient","used":[]}]}"#;
    Mock::given(method("POST")).and(path("/chat/completions"))
        .and(body_partial_json(serde_json::json!({"stream":false,"model":"mock-main"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "choices":[{"message":{"role":"assistant","content":result},"finish_reason":"stop"}],
            "usage":{"prompt_tokens":100,"completion_tokens":11}
        }))).expect(1).mount(&server).await;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    tutor_send_with_emitter(Arc::clone(&state),TutorSendInput{
        session_id:session.id.clone(),
        content:"Explain eigenvalues with a matrix".into(),
        context_snippet:Some("PRIVATE_LEARNER_NOTE".into()),
        material_id:Some(fx.mat1_id),
        ..Default::default()
    }, Arc::new(move |event| {
        if let TutorStreamEvent::Done(done)=event { let _=tx.send(done); }
    })).await.unwrap();
    let done = tokio::time::timeout(Duration::from_secs(5),rx.recv()).await.unwrap().unwrap();
    assert!(done.content.contains("possible conflict"),"{}",done.content);
    assert!(done.content.contains("insufficient source evidence"));
    assert!(done.content.contains("[[cite:ck_la_1|p.12]]"));
    assert!(!done.content.contains("ck_prob_1"));
    assert_eq!(done.citations.len(),1);
    let requests = server.received_requests().await.unwrap();
    let review: serde_json::Value = serde_json::from_slice(&requests[1].body).unwrap();
    let content = review["messages"][1]["content"].as_str().unwrap();
    assert!(content.contains("An eigenvector"));
    assert!(!content.contains("PRIVATE_LEARNER_NOTE"));
    assert!(!content.contains("Bayes"));
    let conn = state.db.lock().unwrap();
    let detail = tutor_session_get(&conn,&session.id).unwrap();
    let saved = detail.messages.last().unwrap();
    assert_eq!(saved.content,done.content);
    assert_eq!((saved.token_in,saved.token_out),(110,20));
}

#[tokio::test]
async fn study_command_skips_router_and_preserves_the_learners_original_turn() {
    let tmp = tempdir().unwrap();
    let conn = open_db(&tmp.path().join("study-command.db")).unwrap();
    crate::skills::seed_community_skills(&conn).unwrap();
    crate::skills::skill_toggle(&conn, "community.scientific-critical-thinking", true).unwrap();
    let session = tutor_session_create(
        &conn,
        CreateTutorSessionInput {
            scope_type: Some("global".into()),
            ..Default::default()
        },
    )
    .unwrap();
    let state = build_state(conn, tmp.path(), false);
    let server = MockServer::start().await;
    configure_mock_main(&state, &server.uri());
    Mock::given(method("POST")).and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200)
            .insert_header("content-type", "text/event-stream")
            .set_body_string(concat!(
                "data: {\"choices\":[{\"index\":0,\"delta\":{\"reasoning_content\":\"answer-key-marker\"}}]}\n\n",
                "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Which event?\"}}]}\n\n",
                "data: [DONE]\n\n"
            )))
        .mount(&server).await;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let content = "/Quiz  Conditional probability";
    let reasoning = Arc::new(Mutex::new(String::new()));
    let traces = Arc::clone(&reasoning);
    let progress = Arc::new(Mutex::new(Vec::new()));
    let observed = Arc::clone(&progress);
    tutor_send_with_emitter(
        Arc::clone(&state),
        TutorSendInput {
            session_id: session.id.clone(),
            content: content.into(),
            smart_skill_mode: Some(true),
            ..Default::default()
        },
        Arc::new(move |event| match event {
            TutorStreamEvent::Delta(delta) => {
                let payload = serde_json::to_value(&delta).unwrap();
                if let Some(text) = &delta.reasoning_delta {
                    traces.lock().unwrap().push_str(text);
                }
                if let Some(step) = payload.get("progress") {
                    assert!(delta.delta.is_empty() && delta.reasoning_delta.is_none());
                    observed.lock().unwrap().push(step.clone());
                }
            }
            TutorStreamEvent::Done(done) => {
                let ready = super::repo::lock_turn(&done.session_id).is_ok();
                let _ = tx.send((done, ready));
            }
            TutorStreamEvent::Error(_) => {}
        }),
    )
    .await
    .unwrap();
    let (done, ready) = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(
        ready,
        "a queued follow-up must be able to start at the terminal event"
    );
    assert_eq!(done.content, "Which event?");
    assert!(
        reasoning.lock().unwrap().is_empty(),
        "a quiz cannot stream the hidden solution"
    );
    assert_eq!(
        *progress.lock().unwrap(),
        vec![
            serde_json::json!({"phase": "gatheringContext"}),
            serde_json::json!({"phase": "generating", "sourceCount": 0, "contextTrimmed": false}),
        ]
    );
    assert!(done.auto_selected_skill_ids.is_empty());
    let requests = server.received_requests().await.unwrap();
    assert_eq!(
        requests.len(),
        1,
        "explicit choice should not invoke a router"
    );
    let body: serde_json::Value = serde_json::from_slice(&requests[0].body).unwrap();
    let messages = body["messages"].as_array().unwrap();
    let system = messages[0]["content"].as_str().unwrap();
    assert!(system.contains("Ask one self-contained") && system.contains("without a title, hint or key"));
    assert!(!system.contains("/plan"));
    let user = messages.last().unwrap()["content"].as_str().unwrap();
    assert!(user.ends_with("Conditional probability") && !user.contains("/Quiz"));
    {
        let conn = state.db.lock().unwrap();
        let detail = tutor_session_get(&conn, &session.id).unwrap();
        assert_eq!(detail.messages[0].content, content);
    }
    for (question, visible) in [
        ("/hint Conditional probability", false),
        ("Explain this", true),
    ] {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        tutor_send_with_emitter(
            Arc::clone(&state),
            TutorSendInput {
                session_id: session.id.clone(),
                content: question.into(),
                ..Default::default()
            },
            Arc::new(move |event| {
                let _ = tx.send(event);
            }),
        )
        .await
        .unwrap();
        let mut trace = String::new();
        loop {
            match tokio::time::timeout(Duration::from_secs(5), rx.recv())
                .await
                .unwrap()
                .unwrap()
            {
                TutorStreamEvent::Delta(delta) => {
                    trace.push_str(delta.reasoning_delta.as_deref().unwrap_or(""))
                }
                TutorStreamEvent::Done(_) => break,
                TutorStreamEvent::Error(error) => panic!("{}", error.code),
            }
        }
        assert_eq!(trace.contains("answer-key-marker"), visible, "{question}");
    }
}

#[tokio::test]
async fn cloud_turn_and_session_keep_skill_selection_off_local_fast() {
    use wiremock::matchers::body_partial_json;
    let tmp = tempdir().unwrap();
    let conn = open_db(&tmp.path().join("route.db")).unwrap();
    crate::skills::seed_builtin_skills(&conn).unwrap();
    crate::skills::seed_community_skills(&conn).unwrap();
    crate::skills::skill_toggle(&conn, "community.scientific-critical-thinking", true).unwrap();
    let state = build_state(conn, tmp.path(), false);
    let cloud = MockServer::start().await;
    let local = MockServer::start().await;
    configure_mock_main(&state, &cloud.uri());
    let pid: String = {
        let db = state.db.lock().unwrap();
        let main = db
            .query_row(
                "UPDATE provider SET kind='deepseek' WHERE name='MockMain' RETURNING id",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let fast = upsert_provider(
            &db,
            state.secrets.as_ref(),
            ProviderInput {
                id: None,
                name: "LocalFast".into(),
                kind: ProviderKind::Local,
                base_url: local.uri(),
                api_key: None,
            },
        )
        .unwrap();
        let mut settings = crate::settings::get_settings(&db).unwrap();
        settings.roles.insert(
            ModelRole::Fast,
            ModelRef {
                provider_id: fast.id,
                model: "old-local".into(),
            },
        );
        set_settings(&db, &settings).unwrap();
        main
    };
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .and(body_partial_json(serde_json::json!({"stream":false})))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "choices":[{"message":{"content":"{\"selectedSlugs\":[\"community.scientific-critical-thinking\"]}"}}]
        })))
        .mount(&cloud)
        .await;
    Mock::given(method("POST")).and(path("/chat/completions"))
        .and(body_partial_json(serde_json::json!({"stream":true})))
        .respond_with(ResponseTemplate::new(200)
            .insert_header("content-type","text/event-stream")
            .set_body_string("data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"OK\"}}]}\n\ndata: [DONE]\n\n"))
        .mount(&cloud).await;
    for binding in ["turn", "session", "default"] {
        let session = tutor_session_create(
            &state.db.lock().unwrap(),
            CreateTutorSessionInput {
                scope_type: Some("global".into()),
                provider_id: (binding == "session").then(|| pid.clone()),
                model_id: (binding == "session").then(|| "session-model".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        tutor_send_with_emitter(
            Arc::clone(&state),
            TutorSendInput {
                session_id: session.id,
                content: "Suggest three approaches for my project".into(),
                smart_skill_mode: Some(true),
                provider_id: (binding == "turn").then(|| pid.clone()),
                model_id: (binding == "turn").then(|| "turn-model".into()),
                ..Default::default()
            },
            Arc::new(move |event| {
                if let TutorStreamEvent::Done(done) = event {
                    let _ = tx.send(done);
                }
            }),
        )
        .await
        .unwrap();
        let done = tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(done.content, "OK");
        assert!(
            local.received_requests().await.unwrap().is_empty(),
            "{binding} leaked to Fast"
        );
        assert_eq!(done.auto_selected_skill_ids, ["community.scientific-critical-thinking"]);
    }
    let models: Vec<_> = cloud
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|req| {
            let body: serde_json::Value = serde_json::from_slice(&req.body).unwrap();
            body["model"].as_str().unwrap().to_owned()
        })
        .collect();
    assert_eq!(
        models,
        [
            "turn-model",
            "turn-model",
            "session-model",
            "session-model",
            "mock-main",
            "mock-main"
        ]
    );
}

#[tokio::test]
async fn failing_semantic_checks_back_off_without_interrupting_chat_or_other_models() {
    use wiremock::matchers::body_partial_json;
    let tmp = tempdir().unwrap();
    let mut conn = open_db(&tmp.path().join("verify-backoff.db")).unwrap();
    let fx = seed_fixtures(&mut conn);
    let state = build_state(conn, tmp.path(), false);
    let server = MockServer::start().await;
    configure_mock_main(&state, &server.uri());
    let provider_id: String = state
        .db
        .lock()
        .unwrap()
        .query_row(
            "UPDATE provider SET kind='local' WHERE name='MockMain' RETURNING id",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let sse = concat!(
        "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Eigenvector [cite:ck_la_1]\"}}]}\n\n",
        "data: [DONE]\n\n"
    );
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .and(body_partial_json(serde_json::json!({"stream":true})))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(sse),
        )
        .expect(5)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .and(body_partial_json(serde_json::json!({"stream":false})))
        .respond_with(ResponseTemplate::new(503))
        .mount(&server)
        .await;
    for model in [
        "mock-main",
        "mock-main",
        "mock-main",
        "mock-main",
        "other-local",
    ] {
        let session = tutor_session_create(
            &state.db.lock().unwrap(),
            CreateTutorSessionInput {
                scope_type: Some("material".to_owned()),
                scope_id: Some(fx.mat1_id.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        tutor_send_with_emitter(
            Arc::clone(&state),
            TutorSendInput {
                session_id: session.id,
                content: "Explain eigenvectors with a matrix".into(),
                provider_id: Some(provider_id.clone()),
                model_id: Some(model.into()),
                material_id: Some(fx.mat1_id.clone()),
                ..Default::default()
            },
            Arc::new(move |event| {
                if let TutorStreamEvent::Done(done) = event {
                    let _ = tx.send(done);
                }
            }),
        )
        .await
        .unwrap();
        let done = tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(
            done.content.contains("[[cite:ck_la_1|p.12]]"),
            "{}",
            done.content
        );
        assert!(
            done.content.contains("could not be checked"),
            "{}",
            done.content
        );
        assert!(!state.llm.is_provider_circuit_open(&provider_id));
    }
    let requests = server.received_requests().await.unwrap();
    let verified: Vec<_> = requests
        .iter()
        .filter_map(|r| {
            let body: serde_json::Value = serde_json::from_slice(&r.body).unwrap();
            (body["stream"] == false).then(|| body["model"].as_str().unwrap().to_owned())
        })
        .collect();
    assert_eq!(
        verified,
        ["mock-main", "mock-main", "mock-main", "other-local"]
    );
}

#[tokio::test]
async fn reasoning_without_an_answer_is_retryable_and_records_real_usage() {
    let tmp = tempdir().unwrap();
    let mut conn = open_db(&tmp.path().join("empty-stream.db")).unwrap();
    let fx = seed_fixtures(&mut conn);
    let state = build_state(conn, tmp.path(), false);
    let server = MockServer::start().await;
    configure_mock_main(&state, &server.uri());
    let session = tutor_session_create(
        &state.db.lock().unwrap(),
        CreateTutorSessionInput {
            scope_type: Some("material".to_owned()),
            scope_id: Some(fx.mat1_id.clone()),
            ..Default::default()
        },
    ).unwrap();
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(concat!(
                    "data: {\"choices\":[{\"index\":0,\"delta\":{\"reasoning\":\"internal\"}}]}\n\n",
                    "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\" \"},\"finish_reason\":\"length\"}],\"usage\":{\"prompt_tokens\":726,\"completion_tokens\":3370,\"total_tokens\":4096}}\n\n",
                    "data: [DONE]\n\n"
                )),
        )
        .expect(1)
        .mount(&server)
        .await;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let ack = tutor_send_with_emitter(
        Arc::clone(&state),
        TutorSendInput {
            session_id: session.id.clone(),
            material_id: Some(fx.mat1_id.clone()),
            content: "Explain eigenvectors".into(),
            ..Default::default()
        },
        Arc::new(move |event| {
            if matches!(event, TutorStreamEvent::Done(_) | TutorStreamEvent::Error(_)) {
                let _ = tx.send(event);
            }
        }),
    ).await.unwrap();
    let end = tokio::time::timeout(Duration::from_secs(5), rx.recv()).await.unwrap();
    assert!(matches!(end, Some(TutorStreamEvent::Error(e)) if e.code == "tutor_empty_response"));
    let conn = state.db.lock().unwrap();
    let detail = tutor_session_get(&conn, &session.id).unwrap();
    assert_eq!(detail.messages.len(), 1);
    assert_eq!(detail.messages[0].id, ack.user_message_id);
    assert_eq!(detail.messages[0].finish_reason.as_deref(), Some("failed"));
    let rows: i64 = conn.query_row("SELECT COUNT(*) FROM llm_usage", [], |r| r.get(0)).unwrap();
    assert_eq!(rows, 1);
}

#[tokio::test]
async fn streaming_persistence_cancellation_and_errors() {
    let tmp = tempdir().unwrap();
    let mut conn = open_db(&tmp.path().join("stream.db")).unwrap();
    let fx = seed_fixtures(&mut conn);
    let state = build_state(conn, tmp.path(), false);

    let s_global = {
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

    // A second surface must not persist messages while this conversation is busy.
    let first = super::agent_session::acquire_session_turn_mutex(&s_global.id)
        .try_lock_owned()
        .unwrap();
    let busy = tutor_send_with_emitter(
        Arc::clone(&state),
        TutorSendInput {
            session_id: s_global.id.clone(),
            content: "Another question".into(),
            ..Default::default()
        },
        Arc::new(|_| {}),
    )
    .await
    .unwrap_err();
    assert_eq!(busy.code, "tutor_busy");
    drop(first);

    // 1. Missing role fails synchronously without orphan messages
    let no_role_err = tutor_send_with_emitter(
        Arc::clone(&state),
        TutorSendInput {
            session_id: s_global.id.clone(),
            content: "Hello?".to_string(),
            ..Default::default()
        },
        Arc::new(|_| {}),
    )
    .await
    .unwrap_err();
    assert_eq!(no_role_err.code, "role_not_configured");
    {
        let conn = state.db.lock().unwrap();
        assert_eq!(tutor_session_get(&conn, &s_global.id).unwrap().messages.len(), 0);
    }

    // 2. Empty content rejected synchronously
    let server = MockServer::start().await;
    configure_mock_main(&state, &server.uri());
    let empty_err = tutor_send_with_emitter(
        Arc::clone(&state),
        TutorSendInput {
            session_id: s_global.id.clone(),
            content: "   ".to_string(),
            ..Default::default()
        },
        Arc::new(|_| {}),
    )
    .await
    .unwrap_err();
    assert_eq!(empty_err.code, "invalid_input");

    // 3. Successful SSE streaming with citation normalization & usage recording
    let sse_body = concat!(
        "data: {\"id\":\"c1\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Eigenvalue means \"}}]}\n\n",
        "data: {\"id\":\"c1\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"$Av = \\\\lambda v$ [cite:ck_la_1|p.99]. [[cite:ck_prob_1|p.3]] [cite:invented]\"}}],\"usage\":{\"prompt_tokens\":120,\"completion_tokens\":45,\"total_tokens\":165}}\n\n",
        "data: [DONE]\n\n"
    );
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(sse_body),
        )
        .expect(1)
        .mount(&server)
        .await;

    let events: Arc<Mutex<Vec<TutorStreamEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let done_notify = Arc::new(Notify::new());
    let ev_clone = Arc::clone(&events);
    let dn_clone = Arc::clone(&done_notify);
    let emitter: TutorEmitter = Arc::new(move |ev| {
        let is_terminal = matches!(ev, TutorStreamEvent::Done(_) | TutorStreamEvent::Error(_));
        ev_clone.lock().unwrap().push(ev);
        if is_terminal {
            dn_clone.notify_one();
        }
    });

    let ack = tutor_send_with_emitter(
        Arc::clone(&state),
        TutorSendInput {
            session_id: s_global.id.clone(),
            content: "Explain eigenvalues briefly".to_string(),
            context_snippet: Some("Av = lambda v".to_string()),
            material_id: Some(fx.mat1_id.clone()),
            ..Default::default()
        },
        emitter,
    )
    .await
    .unwrap();

    tokio::time::timeout(Duration::from_secs(5), done_notify.notified())
        .await
        .expect("stream should finish");

    let recorded = events.lock().unwrap().clone();
    assert!(recorded.iter().any(|e| matches!(e, TutorStreamEvent::Delta(_))));
    let done_payload = recorded
        .iter()
        .find_map(|e| match e {
            TutorStreamEvent::Done(p) => Some(p.clone()),
            _ => None,
        })
        .expect("done event expected");
    assert!(!done_payload.cancelled);
    assert!(done_payload.content.contains("[[cite:ck_la_1|p.12]]"));
    assert!(!done_payload.content.contains("ck_prob_1"));
    assert!(!done_payload.content.contains("invented"));
    assert!(!done_payload.content.contains("p.99"));
    assert_eq!(done_payload.citations.len(), 1);
    assert_eq!(done_payload.citations[0].chunk_id, "ck_la_1");

    {
        let conn = state.db.lock().unwrap();
        let detail = tutor_session_get(&conn, &s_global.id).unwrap();
        assert_eq!(detail.session.title, "Explain eigenvalues briefly");
        assert_eq!(detail.messages.len(), 2);
        assert_eq!(detail.messages[0].id, ack.user_message_id);
        assert_eq!(detail.messages[0].context_snippet.as_deref(), Some("Av = lambda v"));
        assert_eq!(detail.messages[1].id, ack.assistant_message_id);
        assert!(detail.messages[1].content.contains("[[cite:ck_la_1|p.12]]"));
        assert_eq!(detail.messages[1].content, done_payload.content);
        assert_eq!(detail.messages[1].citations, done_payload.citations);
        assert_eq!(detail.messages[1].citations.len(), 1);
        assert_eq!(detail.messages[1].token_in, 120);
        assert_eq!(detail.messages[1].token_out, 45);
        assert!(state.streams.lock().unwrap().is_empty());
        let usage_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM llm_usage", [], |r| r.get(0))
            .unwrap();
        assert_eq!(usage_count, 1);
    }

    // 4. Delayed SSE + tutor_cancel + idempotency
    server.reset().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_delay(Duration::from_secs(5))
                .set_body_string("data: [DONE]\n\n"),
        )
        .mount(&server)
        .await;

    let cancel_events: Arc<Mutex<Vec<TutorStreamEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let cancel_notify = Arc::new(Notify::new());
    let ce_clone = Arc::clone(&cancel_events);
    let cn_clone = Arc::clone(&cancel_notify);
    let ack2 = tutor_send_with_emitter(
        Arc::clone(&state),
        TutorSendInput {
            session_id: s_global.id.clone(),
            content: "Cancel this turn".to_string(),
            ..Default::default()
        },
        Arc::new(move |ev| {
            let is_terminal = matches!(ev, TutorStreamEvent::Done(_) | TutorStreamEvent::Error(_));
            ce_clone.lock().unwrap().push(ev);
            if is_terminal {
                cn_clone.notify_one();
            }
        }),
    )
    .await
    .unwrap();

    tutor_cancel(state.as_ref(), &ack2.stream_id).unwrap();
    // Idempotent second cancel
    tutor_cancel(state.as_ref(), &ack2.stream_id).unwrap();
    assert_eq!(
        tutor_cancel(state.as_ref(), "  ").unwrap_err().code,
        "invalid_input"
    );

    tokio::time::timeout(Duration::from_secs(2), cancel_notify.notified())
        .await
        .expect("cancel should resolve quickly");

    let ce = cancel_events.lock().unwrap().clone();
    assert!(matches!(
        ce.last(),
        Some(TutorStreamEvent::Done(p)) if p.cancelled
    ));
    assert!(state.streams.lock().unwrap().is_empty());

    // 5. HTTP 500 emits llm:error & cleans up stream + empty placeholder
    server.reset().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(500).set_body_string("upstream error"))
        .mount(&server)
        .await;

    let err_events: Arc<Mutex<Vec<TutorStreamEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let err_notify = Arc::new(Notify::new());
    let ee_clone = Arc::clone(&err_events);
    let en_clone = Arc::clone(&err_notify);
    let ack3 = tutor_send_with_emitter(
        Arc::clone(&state),
        TutorSendInput {
            session_id: s_global.id.clone(),
            content: "Trigger error".to_string(),
            ..Default::default()
        },
        Arc::new(move |ev| {
            let is_terminal = matches!(ev, TutorStreamEvent::Done(_) | TutorStreamEvent::Error(_));
            ee_clone.lock().unwrap().push(ev);
            if is_terminal {
                en_clone.notify_one();
            }
        }),
    )
    .await
    .unwrap();

    tokio::time::timeout(Duration::from_secs(3), err_notify.notified())
        .await
        .expect("error event expected");
    assert!(matches!(
        err_events.lock().unwrap().last(),
        Some(TutorStreamEvent::Error(p)) if p.stream_id == ack3.stream_id
    ));
    assert!(state.streams.lock().unwrap().is_empty());
    let detail_after_err = tutor_session_get(&state.db.lock().unwrap(), &s_global.id).unwrap();
    {
        let conn = state.db.lock().unwrap();
        let turns = conn.prepare(
            "SELECT occurrence_id,material_id FROM study_event WHERE kind='tutor' AND entity_id=?1"
        ).unwrap().query_map([&s_global.id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
        }).unwrap().collect::<Result<Vec<_>, _>>().unwrap();
        assert_eq!(
            turns,
            vec![(ack.user_message_id.clone(), Some(fx.mat1_id.clone()))]
        );
    }
    assert_eq!(
        detail_after_err.messages.iter().find(|m| m.id == ack3.user_message_id)
            .unwrap().finish_reason.as_deref(),
        Some("failed")
    );
    assert_eq!(
        detail_after_err.messages.iter().find(|m| m.id == ack2.user_message_id)
            .unwrap().finish_reason.as_deref(),
        Some("stopped")
    );
    assert!(
        !detail_after_err
            .messages
            .iter()
            .any(|m| m.id == ack3.assistant_message_id),
        "empty assistant placeholder should be removed on error"
    );

    // A failed preflight must not truncate existing history. A valid retry
    // should include only the surviving exchanges in the provider prompt.
    let edited = || TutorSendInput {
        session_id: s_global.id.clone(),
        content: "Revised follow-up".into(),
        context_snippet: Some("Original passage".into()),
        replace_from_message_id: Some(ack2.user_message_id.clone()),
        expected_last_message_id: Some(ack3.user_message_id.clone()),
        ..Default::default()
    };
    let invalid = tutor_send_with_emitter(
        Arc::clone(&state),
        TutorSendInput { target_page: Some(5), ..edited() },
        Arc::new(|_| {}),
    )
    .await
    .unwrap_err();
    assert_eq!(invalid.code, "invalid_input");
    assert_eq!(
        tutor_session_get(&state.db.lock().unwrap(), &s_global.id).unwrap(),
        detail_after_err
    );

    server.reset().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(sse_body),
        )
        .expect(1)
        .mount(&server)
        .await;
    let done = Arc::new(Notify::new());
    let notify = Arc::clone(&done);
    let replacement = tutor_send_with_emitter(
        Arc::clone(&state),
        edited(),
        Arc::new(move |ev| {
            if matches!(ev, TutorStreamEvent::Done(_)) {
                notify.notify_one();
            }
        }),
    )
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(5), done.notified()).await.unwrap();
    let detail = tutor_session_get(&state.db.lock().unwrap(), &s_global.id).unwrap();
    assert_eq!(detail.messages.len(), 4);
    assert_eq!(&detail.messages[..2], &detail_after_err.messages[..2]);
    assert_eq!(detail.messages[2].id, replacement.user_message_id);
    assert_eq!(detail.messages[3].id, replacement.assistant_message_id);
    let requests = server.received_requests().await.unwrap();
    let body: serde_json::Value = serde_json::from_slice(&requests[0].body).unwrap();
    let prompt = body["messages"].to_string();
    assert!(prompt.contains("Explain eigenvalues briefly"));
    assert!(prompt.contains("Original passage"));
    assert!(prompt.contains("Revised follow-up"));
    assert!(!prompt.contains("Trigger error"));
    assert!(!prompt.contains("Cancel this turn"));
}

#[test]
fn citation_edge_cases_nested_lists_multiline_math_currency_and_malformed_brackets() {
    // 1. Nested 4-space list items (no preceding blank line) must normalize & extract
    let nested = "- Item 1\n    - Nested [cite:c1|p.1] and [[cite:c2|p.2]]";
    let nested_norm = normalize_tutor_citations(nested);
    assert_eq!(
        nested_norm,
        "- Item 1\n    - Nested [[cite:c1|p.1]] and [[cite:c2|p.2]]"
    );
    assert_eq!(extract_citation_ids(&nested_norm), vec!["c1", "c2"]);

    // 2. Indented code block after blank line must stay ignored
    let indented_code = "- Item 1\n\n    code [cite:c_code]\n\nAfter [cite:c3].";
    let indented_norm = normalize_tutor_citations(indented_code);
    assert!(indented_norm.contains("    code [cite:c_code]"));
    assert!(indented_norm.contains("After [[cite:c3]]."));
    assert_eq!(extract_citation_ids(&indented_norm), vec!["c3"]);

    // 3. Multi-line $$...$$ display math must not rewrite or extract inside math
    let multiline_math = "$$\nx + [cite:c1]\n+ [[cite:c2|p.2]]\n$$\nAfter [cite:c3].";
    let math_norm = normalize_tutor_citations(multiline_math);
    assert_eq!(
        math_norm,
        "$$\nx + [cite:c1]\n+ [[cite:c2|p.2]]\n$$\nAfter [[cite:c3]]."
    );
    assert_eq!(extract_citation_ids(&math_norm), vec!["c3"]);

    // 4. Unclosed currency $ must not poison citations on the rest of the line
    let currency = "It costs $50 and see [cite:c1|p.1].";
    let currency_norm = normalize_tutor_citations(currency);
    assert_eq!(currency_norm, "It costs $50 and see [[cite:c1|p.1]].");
    assert_eq!(extract_citation_ids(&currency_norm), vec!["c1"]);

    // 5. Real inline math with closing $ still protects inner citations
    let inline_math = "Formula $x + [cite:c_in]$ and text [cite:c_out].";
    let inline_norm = normalize_tutor_citations(inline_math);
    assert_eq!(
        inline_norm,
        "Formula $x + [cite:c_in]$ and text [[cite:c_out]]."
    );
    assert_eq!(extract_citation_ids(&inline_norm), vec!["c_out"]);

    // 6. Double-open single-close [[cite:c1|p.1] must not become [[[cite:c1|p.1]]
    let double_open_single_close = "Malformed [[cite:c1|p.1] here";
    assert_eq!(
        normalize_tutor_citations(double_open_single_close),
        double_open_single_close
    );
    assert!(extract_citation_ids(double_open_single_close).is_empty());

    // 7. Bracket ']' inside label must be rejected to match DocRenderer CITATION_REGEX
    let bracket_in_label = "Malformed [[cite:c1|label] extra]] here";
    assert_eq!(
        normalize_tutor_citations(bracket_in_label),
        bracket_in_label
    );
    assert!(extract_citation_ids(bracket_in_label).is_empty());
}

#[test]
fn citation_parity_malformed_loose_list_and_multiline_math_trailing_prose() {
    // 2a. Unclosed [[cite:... followed by [cite:...] and [[cite:...]]
    let malformed = "See [[cite:c1|p.1] and [cite:c2|p.2] and [[cite:c3|p.3]]";
    let malformed_norm = normalize_tutor_citations(malformed);
    assert_eq!(
        malformed_norm,
        "See [[cite:c1|p.1] and [[cite:c2|p.2]] and [[cite:c3|p.3]]"
    );
    assert_eq!(extract_citation_ids(&malformed_norm), vec!["c2", "c3"]);

    // 2b. Loose nested 4-space list items stay normalizable while indented code after paragraph stays ignored
    let loose_nested = "- Item 1\n\n    - Loose nested [cite:c1|p.1] and [[cite:c2|p.2]]\n\n    1. Numbered nested [cite:c3]\n\nOutside paragraph.\n\n    - Code after paragraph [cite:c4]";
    let loose_norm = normalize_tutor_citations(loose_nested);
    assert_eq!(
        loose_norm,
        "- Item 1\n\n    - Loose nested [[cite:c1|p.1]] and [[cite:c2|p.2]]\n\n    1. Numbered nested [[cite:c3]]\n\nOutside paragraph.\n\n    - Code after paragraph [cite:c4]"
    );
    assert_eq!(extract_citation_ids(&loose_norm), vec!["c1", "c2", "c3"]);

    // 2c. Multi-line $$ block with trailing prose on closing line closes display math and normalizes trailing prose (R8 parity)
    let trailing_math = "$$\nx + [cite:c1]\n$$ See [cite:c2|p.2].";
    let trailing_norm = normalize_tutor_citations(trailing_math);
    assert_eq!(trailing_norm, "$$\nx + [cite:c1]\n$$\nSee [[cite:c2|p.2]].");
    assert_eq!(extract_citation_ids(trailing_math), vec!["c2"]);
    assert_eq!(extract_citation_ids(&trailing_norm), vec!["c2"]);
}

#[tokio::test]
async fn kp_context_excludes_soft_deleted_material_prereqs_and_keeps_active_or_unlinked() {
    let tmp = tempdir().unwrap();
    let mut conn = open_db(&tmp.path().join("kp_prereq_del.db")).unwrap();
    let fx = seed_fixtures(&mut conn);
    let now = now_millis();

    // Seed an additional material that will be soft-deleted, plus an unlinked prereq KP
    conn.execute(
        "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
         VALUES ('mat_prereq_del', ?1, 'pdf', 'Deleted Prereq Material', '/tmp/del.pdf', 'shadel', 5, 'ready', ?2, ?2)",
        params![fx.course1_id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO knowledge_point (id, course_id, material_id, section_id, title, summary, difficulty, importance, tags_json, created_at, updated_at)
         VALUES ('kp_pre_deleted_mat', ?1, 'mat_prereq_del', NULL, 'SECRET_DELETED_PREREQ_TITLE', 'Should be hidden', 2, 3, '[]', ?2, ?2),
                ('kp_pre_unlinked', ?1, NULL, NULL, 'Unlinked Prereq Title', 'Course-level prereq', 2, 3, '[]', ?2, ?2)",
        params![fx.course1_id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO knowledge_point_prereq (kp_id, prereq_kp_id, strength)
         VALUES (?1, 'kp_pre_deleted_mat', 0.8),
                (?1, 'kp_pre_unlinked', 0.7)",
        [&fx.kp1_id],
    )
    .unwrap();

    // Soft-delete mat_prereq_del (knowledge_point row itself retains deleted_at = NULL)
    material_delete(&mut conn, "mat_prereq_del").unwrap();

    let s_kp = tutor_session_create(
        &conn,
        CreateTutorSessionInput {
            scope_type: Some("kp".to_string()),
            scope_id: Some(fx.kp1_id.clone()),
            ..Default::default()
        },
    )
    .unwrap();

    let state = build_state(conn, tmp.path(), false);
    let assembled = build_tutor_context(
        &state,
        BuildTutorContextParams {
            session: &s_kp,
            user_query: "Explain eigenvalues",
            context_snippet: None,
            focus_material_id: None,
            focus_kp_id: None,
            focus_mistake_id: None,
            focus_artifact_id: None,
            top_k: 4,
            context_window: Some(32_000),
            out_lang: "en-US",
            exclude_msg_ids: &[],
        },
    )
    .await
    .unwrap();

    let user_msg = &assembled.messages.last().unwrap().content;
    assert!(user_msg.contains("Determinants"), "active material prereq should stay");
    assert!(user_msg.contains("Unlinked Prereq Title"), "unlinked prereq should stay");
    assert!(
        !user_msg.contains("SECRET_DELETED_PREREQ_TITLE"),
        "soft-deleted material prereq must not leak into tutor prompt: {user_msg}"
    );
}

#[tokio::test]
async fn general_tutor_rejects_specialized_agent_session_and_preserves_mid_stream_error_usage() {
    let tmp = tempdir().unwrap();
    let mut conn = open_db(&tmp.path().join("stream_guard_usage.db")).unwrap();
    let _fx = seed_fixtures(&mut conn);
    let state = build_state(conn, tmp.path(), false);

    let server = MockServer::start().await;
    configure_mock_main(&state, &server.uri());

    // 1. Specialized agent session (`socratic-coach`) MUST be rejected by `tutor_send_with_emitter`
    let specialized_sid = {
        let conn = state.db.lock().unwrap();
        let row = crate::tutor::repo::agent_session_create(
            &conn,
            CreateTutorSessionInput {
                scope_type: Some("global".to_string()),
                ..Default::default()
            },
            "socratic-coach",
            "{}",
        )
        .unwrap();
        row.session.id
    };

    let cross_talk_err = tutor_send_with_emitter(
        Arc::clone(&state),
        TutorSendInput {
            session_id: specialized_sid.clone(),
            content: "Try hijacking specialized agent session".to_string(),
            ..Default::default()
        },
        Arc::new(|_| {}),
    )
    .await
    .unwrap_err();
    assert_eq!(cross_talk_err.code, "invalid_input");
    assert!(cross_talk_err.message.contains("socratic-coach"));
    {
        let conn = state.db.lock().unwrap();
        assert!(
            tutor_session_get(&conn, &specialized_sid)
                .unwrap()
                .messages
                .is_empty()
        );
    }

    // 2. Mid-stream error after partial delta + usage preserves tokens, records actual fallback role (`Reasoner` -> `Main`), and updates `updated_at`
    let general_sess = {
        let conn = state.db.lock().unwrap();
        let created = tutor_session_create(
            &conn,
            CreateTutorSessionInput {
                scope_type: Some("global".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
        conn.execute(
            "UPDATE tutor_session SET updated_at = '2020-01-01T00:00:00.000Z' WHERE id = ?1",
            [&created.id],
        )
        .unwrap();
        created
    };

    let mid_err_sse = concat!(
        "data: {\"id\":\"e1\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Partial derivation before upstream cut\"}}],\"usage\":{\"prompt_tokens\":88,\"completion_tokens\":19,\"total_tokens\":107}}\n\n",
        "data: {\"error\":{\"message\":\"context quota exceeded mid-stream\",\"type\":\"server_error\"}}\n\n"
    );
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(mid_err_sse),
        )
        .expect(1)
        .mount(&server)
        .await;

    let done_notify = Arc::new(Notify::new());
    let dn_clone = Arc::clone(&done_notify);
    let events: Arc<Mutex<Vec<TutorStreamEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let ev_clone = Arc::clone(&events);
    let emitter: TutorEmitter = Arc::new(move |ev| {
        let is_terminal = matches!(ev, TutorStreamEvent::Done(_) | TutorStreamEvent::Error(_));
        ev_clone.lock().unwrap().push(ev);
        if is_terminal {
            dn_clone.notify_one();
        }
    });

    let _ack = tutor_send_with_emitter(
        Arc::clone(&state),
        TutorSendInput {
            session_id: general_sess.id.clone(),
            content: "Derive SVD step by step".to_string(),
            // Request unconfigured Reasoner -> falls back to Main and must record usage under "main"!
            role: Some(ModelRole::Reasoner),
            ..Default::default()
        },
        emitter,
    )
    .await
    .unwrap();

    tokio::time::timeout(Duration::from_secs(5), done_notify.notified())
        .await
        .expect("mid-stream error should emit terminal Error event");

    let recorded = events.lock().unwrap().clone();
    assert!(
        recorded
            .iter()
            .any(|e| matches!(e, TutorStreamEvent::Error(_))),
        "expected Error stream event, got {recorded:?}"
    );

    {
        let conn = state.db.lock().unwrap();
        let detail = tutor_session_get(&conn, &general_sess.id).unwrap();
        assert_ne!(
            detail.session.updated_at, "2020-01-01T00:00:00.000Z",
            "mid-stream error must still update session.updated_at"
        );
        assert_eq!(detail.messages.len(), 2);
        assert!(
            detail.messages[1]
                .content
                .contains("Partial derivation before upstream cut")
        );
        assert_eq!(detail.messages[1].token_in, 88);
        assert_eq!(detail.messages[1].token_out, 19);

        let (recorded_role, p_tok, c_tok): (String, i64, i64) = conn
            .query_row(
                "SELECT role, prompt_tokens, completion_tokens FROM llm_usage ORDER BY rowid DESC LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(recorded_role, "main");
        assert_eq!(p_tok, 88);
        assert_eq!(c_tok, 19);
    }
}
