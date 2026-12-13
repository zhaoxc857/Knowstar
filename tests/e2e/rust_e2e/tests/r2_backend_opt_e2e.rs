#![cfg(feature = "r2")]
//! R2 Backend Optimization E2E Tests (Tiers 1 & 2).
//!
//! Activated under `--features r2`. Uses only compatible public `knowstar_lib`
//! signatures so compilation remains clean while `M2_backend_opt` lands in parallel.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use knowstar_lib::db::open_db;
use knowstar_lib::export::preprocess::{
    PreprocessTarget, normalize_knowstar_markdown, preprocess_knowstar_doc,
};
use knowstar_lib::learning::{
    PracticeGenerateRequest, QuestionSubmitRequest, practice_generate, question_submit_attempt,
    questions_list,
};
use knowstar_lib::llm::ModelCaps;
use knowstar_lib::llm::gateway::{LlmGateway, RetryConfig};
use knowstar_lib::llm::transport::DirectHttpTransport;
use knowstar_lib::llm::vision_bridge::enrich_doctree_with_vision;
use knowstar_lib::materials::course_create;
use knowstar_lib::materials::import::import_material;
use knowstar_lib::providers::{
    ProviderInput, ProviderKind, save_fetched_models, set_model_caps, upsert_provider,
};
use knowstar_lib::rag::chunker::chunk_doctree;
use knowstar_lib::rag::search::rag_search;
use knowstar_lib::secrets::MemoryStore;
use knowstar_lib::settings::{AppSettings, ModelRef, ModelRole, Theme, set_settings};
use knowstar_lib::sidecar::{DocBlock, DocSection, DocTree, SidecarManager};
use knowstar_lib::skills::executor::validate_json_against_schema;
use knowstar_lib::skills::seed_builtin_skills;
use knowstar_lib::state::AppState;
use knowstar_lib::tasks::{ResolvedChunk, noop_emitter, task_get};
use rusqlite::params;
use tempfile::tempdir;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

static SIDECAR_SEM: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

const MINIMAL_1X1_PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
    0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90,
    0x77, 0x53, 0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x08, 0xD7, 0x63, 0xF8,
    0xCF, 0xC0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D, 0xB0, 0x00, 0x00, 0x00,
    0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
];

fn setup_r2_state() -> (tempfile::TempDir, Arc<AppState>) {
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

fn setup_r2_no_retry_state() -> (tempfile::TempDir, Arc<AppState>) {
    let dir = tempdir().unwrap();
    let data_dir = dir.path().join("app_data");
    std::fs::create_dir_all(&data_dir).unwrap();
    let conn = open_db(&data_dir.join("knowstar.db")).unwrap();
    seed_builtin_skills(&conn).unwrap();
    let http = reqwest::Client::new();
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
        sidecar: Arc::new(SidecarManager::new(None)),
        data_dir,
        resource_dir: None,
        app_version: "0.1.0".to_string(),
        import_locks: Arc::new(Mutex::new(HashMap::new())),
    });
    (dir, state)
}

async fn setup_r2_sidecar_state() -> (
    tempfile::TempDir,
    Arc<AppState>,
    tokio::sync::SemaphorePermit<'static>,
) {
    let permit = SIDECAR_SEM.acquire().await.unwrap();
    let (dir, state) = setup_r2_state();
    (dir, state, permit)
}

fn configure_mock_llm_roles(state: &Arc<AppState>, base_url: &str, vision_enabled: bool) {
    let mut conn = state.db.lock().unwrap();
    let prov = upsert_provider(
        &conn,
        state.secrets.as_ref(),
        ProviderInput {
            id: None,
            name: "R2MockProvider".to_string(),
            kind: ProviderKind::OpenaiCompatible,
            base_url: base_url.to_string(),
            api_key: Some("sk-r2-test".to_string()),
        },
    )
    .unwrap();
    save_fetched_models(&mut conn, &prov.id, &["mock-main".to_string()]).unwrap();
    set_model_caps(
        &conn,
        &prov.id,
        "mock-main",
        &ModelCaps {
            vision: vision_enabled,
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
    if vision_enabled {
        roles.insert(
            ModelRole::Vision,
            ModelRef {
                provider_id: prov.id,
                model: "mock-main".to_string(),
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

fn openai_chat_json(content: &str) -> serde_json::Value {
    serde_json::json!({
        "id": "chatcmpl-r2-e2e",
        "object": "chat.completion",
        "choices": [{
            "index": 0,
            "message": { "role": "assistant", "content": content },
            "finish_reason": "stop"
        }],
        "usage": { "prompt_tokens": 90, "completion_tokens": 45, "total_tokens": 135 }
    })
}

fn make_text_doctree(title: &str, body: &str) -> DocTree {
    DocTree {
        title: title.to_string(),
        kind: "md".to_string(),
        lang: Some("en".to_string()),
        page_count: 1,
        sections: vec![DocSection {
            title: "Section 1".to_string(),
            level: 1,
            page_start: 1,
            page_end: 1,
            blocks: vec![DocBlock {
                block_type: "text".to_string(),
                text: Some(body.to_string()),
                page: 1,
                bbox: None,
                source: Some("native".to_string()),
                image_path: None,
                slide_image_path: None,
            }],
            children: vec![],
        }],
        warnings: vec![],
    }
}

// ---------------------------------------------------------------------------
// R2-05: Math-Aware Chunking & Hybrid Retrieval Precision
// ---------------------------------------------------------------------------

#[test]
fn t1_r2_05_1_math_block_atomic_chunking() {
    let lead = "Linear algebra spectral theorem introduction ".repeat(10);
    let math_block = concat!(
        "$$\n",
        "\\begin{aligned}\n",
        "A v_i &= \\lambda_i v_i, \\quad i = 1, \\dots, n \\\\\n",
        "\\det(A - \\lambda I) &= \\prod_{i=1}^{n} (\\lambda_i - \\lambda) = 0 \\\\\n",
        "A &= Q \\Lambda Q^{\\mathsf{T}}\n",
        "\\end{aligned}\n",
        "$$",
    );
    let tail = "Applications of orthogonal diagonalization in PCA and SVD ".repeat(10);
    let body = format!("{lead}\n\n{math_block}\n\n{tail}");
    let tree = make_text_doctree("Spectral Math", &body);

    let (_sections, chunks) = chunk_doctree("r2-math", &tree, 70, 12);
    assert!(chunks.len() >= 2, "Expected multiple chunks around target=70");

    for chunk in &chunks {
        let fence_count = chunk.text.matches("$$").count();
        assert_eq!(
            fence_count % 2,
            0,
            "Chunk split inside $$...$$ math block: {}",
            chunk.text
        );
    }
    assert!(
        chunks.iter().any(|c| c.text.contains(math_block)),
        "Expected full multi-line $$...$$ block to remain intact in at least one chunk"
    );
}

#[test]
fn t1_r2_05_2_code_fence_and_table_atomic_chunking() {
    let intro = "Numerical eigen decomposition implementation notes ".repeat(8);
    let code_block = concat!(
        "```python\n",
        "import numpy as np\n",
        "\n",
        "def power_iteration(mat, steps=32):\n",
        "    v = np.ones(mat.shape[0])\n",
        "    for _ in range(steps):\n",
        "        v = mat @ v\n",
        "        v = v / np.linalg.norm(v)\n",
        "    return v\n",
        "```",
    );
    let table_block = concat!(
        "| Method | Complexity | Stability | Notes |\n",
        "| --- | --- | --- | --- |\n",
        "| Power Iteration | O(k n^2) | Good | Dominant eigenvalue |\n",
        "| QR Algorithm | O(n^3) | High | Full spectrum |\n",
        "| Jacobi | O(n^3) | Very High | Symmetric matrices |",
    );
    let outro = "Summary of matrix factorizations and convergence behavior ".repeat(8);
    let body = format!("{intro}\n\n{code_block}\n\n{table_block}\n\n{outro}");
    let tree = make_text_doctree("Code and Table", &body);

    let (_sections, chunks) = chunk_doctree("r2-code-tbl", &tree, 80, 15);
    assert!(chunks.len() >= 2);

    for chunk in &chunks {
        let ticks = chunk.text.matches("```").count();
        assert_eq!(
            ticks % 2,
            0,
            "Chunk split inside fenced code block: {}",
            chunk.text
        );
    }
    assert!(
        chunks.iter().any(|c| c.text.contains(code_block)),
        "Expected fenced code block to stay intact inside a single chunk"
    );
    assert!(
        chunks.iter().any(|c| c.text.contains(table_block)),
        "Expected Markdown table header+separator+rows to stay intact inside a single chunk"
    );
}

#[tokio::test]
async fn t1_r2_05_3_cjk_short_and_spaced_hybrid_search() {
    let (dir, state, _permit) = setup_r2_sidecar_state().await;
    let md = dir.path().join("cjk_r2_search.md");
    std::fs::write(
        &md,
        "# 线性代数与信息论\n\n\
         ## 特征值分解\n\n特征值分解将方阵表示为特征向量与对角矩阵的乘积。\n\n\
         ## 信息熵\n\n信息熵用于度量随机变量的不确定性。\n\n\
         ## 矩阵与启发式搜索\n\n正定矩阵可用于优化，A* 算法结合启发式函数求最短路径。\n",
    )
    .unwrap();
    let mat = import_material(
        &state,
        md.to_string_lossy().to_string(),
        None,
        Some(false),
        |_| {},
    )
    .await
    .unwrap();

    for query in ["特征 值", "熵", "矩阵", "A* 算法"] {
        let hits = rag_search(
            &state,
            query.to_string(),
            None,
            Some(mat.id.clone()),
            None,
            Some(5),
        )
        .await
        .unwrap();
        assert!(
            !hits.is_empty(),
            "Expected non-empty rag_search hits for query '{query}'"
        );
        assert!(hits.iter().all(|h| h.material_id == mat.id));
    }
}

#[tokio::test]
async fn t2_r2_05_1_query_embed_cache_and_rrf_tail_pruning() {
    let (dir, state, _permit) = setup_r2_sidecar_state().await;
    let md = dir.path().join("rrf_tail.md");
    let mut doc = String::from(
        "# Study Corpus\n\n## Core Eigenvalue Theory\n\n\
         Eigenvalue decomposition and spectral theorem KS_R2_EIGEN_TARGET.\n\n",
    );
    for i in 1..=12 {
        doc.push_str(&format!(
            "## Unrelated Topic {i}\n\n\
             Culinary baking sourdough bread fermentation recipe step {i} without linear algebra.\n\n"
        ));
    }
    std::fs::write(&md, doc).unwrap();
    let mat = import_material(
        &state,
        md.to_string_lossy().to_string(),
        None,
        Some(false),
        |_| {},
    )
    .await
    .unwrap();

    let hits_first = rag_search(
        &state,
        "Eigenvalue decomposition spectral theorem".to_string(),
        None,
        Some(mat.id.clone()),
        None,
        Some(5),
    )
    .await
    .unwrap();
    let hits_second = rag_search(
        &state,
        "Eigenvalue decomposition spectral theorem".to_string(),
        None,
        Some(mat.id.clone()),
        None,
        Some(5),
    )
    .await
    .unwrap();

    assert!(!hits_first.is_empty());
    assert!(
        hits_first[0].snippet.contains("Eigenvalue") || hits_first[0].snippet.contains("KS_R2_EIGEN_TARGET"),
        "Expected target chunk ranked #1, got: {}",
        hits_first[0].snippet
    );
    assert_eq!(
        hits_first.iter().map(|h| &h.chunk_id).collect::<Vec<_>>(),
        hits_second.iter().map(|h| &h.chunk_id).collect::<Vec<_>>(),
        "Repeated identical query should return deterministic cached results"
    );
    assert!(
        !hits_first.iter().any(|h| h.snippet.contains("Culinary baking")),
        "Low-relevance distractor tail chunks should be pruned when strong match exists"
    );
}

// ---------------------------------------------------------------------------
// R2-06: Grading Accuracy, Practice Scoping & Schema Validation
// ---------------------------------------------------------------------------

#[tokio::test]
async fn t1_r2_06_1_multi_choice_compact_and_spaced_grading() {
    let (_dir, state) = setup_r2_state();
    let q_id = Uuid::now_v7().to_string();
    {
        let conn = state.db.lock().unwrap();
        let course = course_create(&conn, "MC Grading R2", None).unwrap();
        let now = 1_760_000_000_000i64;
        conn.execute(
            "INSERT INTO question (id, course_id, kind, difficulty, stem, options_json, answer_key, rubric, created_at, updated_at)
             VALUES (?1, ?2, 'multi_choice', 'basic', 'Select orthogonal properties', '[\"A. Alpha\",\"B. Beta\",\"C. Gamma\",\"D. Delta\"]', 'A,C', '', ?3, ?3)",
            params![q_id, course.id, now],
        )
        .unwrap();
    }

    for valid in ["AC", "ac", "C A", "A C"] {
        let att = question_submit_attempt(
            &state,
            QuestionSubmitRequest {
                question_id: q_id.clone(),
                answer_json: serde_json::json!(valid).to_string(),
            },
        )
        .await
        .unwrap();
        assert!(
            att.is_correct,
            "Expected multi_choice answer '{valid}' to grade as correct"
        );
    }

    for invalid in ["A B", "A", "AD"] {
        let att = question_submit_attempt(
            &state,
            QuestionSubmitRequest {
                question_id: q_id.clone(),
                answer_json: serde_json::json!(invalid).to_string(),
            },
        )
        .await
        .unwrap();
        assert!(
            !att.is_correct,
            "Expected multi_choice answer '{invalid}' to grade as incorrect"
        );
    }
}

#[tokio::test]
async fn t1_r2_06_2_fill_blank_math_and_punctuation_grading() {
    let (_dir, state) = setup_r2_state();
    let q_math = Uuid::now_v7().to_string();
    let q_punct = Uuid::now_v7().to_string();
    {
        let conn = state.db.lock().unwrap();
        let course = course_create(&conn, "Fill Blank R2", None).unwrap();
        let now = 1_760_000_000_000i64;
        conn.execute(
            "INSERT INTO question (id, course_id, kind, difficulty, stem, options_json, answer_key, rubric, created_at, updated_at)
             VALUES (?1, ?2, 'fill_blank', 'basic', 'Derivative of x^3/3 + x', '[]', '$x^2 + 1$', '', ?3, ?3)",
            params![q_math, course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO question (id, course_id, kind, difficulty, stem, options_json, answer_key, rubric, created_at, updated_at)
             VALUES (?1, ?2, 'fill_blank', 'basic', 'State Newton first law', '[]', '牛顿第一定律，惯性定律', '', ?3, ?3)",
            params![q_punct, course.id, now],
        )
        .unwrap();
    }

    for math_ok in ["x^2+1", "$ x^2 + 1 $", "x^2 + 1"] {
        let att = question_submit_attempt(
            &state,
            QuestionSubmitRequest {
                question_id: q_math.clone(),
                answer_json: serde_json::json!(math_ok).to_string(),
            },
        )
        .await
        .unwrap();
        assert!(
            att.is_correct,
            "Expected fill_blank math variant '{math_ok}' to match '$x^2 + 1$'"
        );
    }

    let math_wrong = question_submit_attempt(
        &state,
        QuestionSubmitRequest {
            question_id: q_math,
            answer_json: serde_json::json!("x^3+1").to_string(),
        },
    )
    .await
    .unwrap();
    assert!(!math_wrong.is_correct);

    let punct_ok = question_submit_attempt(
        &state,
        QuestionSubmitRequest {
            question_id: q_punct,
            answer_json: serde_json::json!("牛顿第一定律, 惯性定律").to_string(),
        },
    )
    .await
    .unwrap();
    assert!(
        punct_ok.is_correct,
        "Expected half-width comma/space variant to match full-width punctuation answer_key"
    );
}

#[tokio::test]
async fn t1_r2_06_3_practice_generate_kp_and_section_scoping() {
    let (_dir, state) = setup_r2_state();
    let server = MockServer::start().await;
    configure_mock_llm_roles(&state, &server.uri(), false);

    let (course_id, sec_target, kp_target) = {
        let conn = state.db.lock().unwrap();
        let course = course_create(&conn, "Practice Scoping R2", None).unwrap();
        let mat_a = Uuid::now_v7().to_string();
        let mat_b = Uuid::now_v7().to_string();
        let sec_a = Uuid::now_v7().to_string();
        let sec_b = Uuid::now_v7().to_string();
        let chunk_a = Uuid::now_v7().to_string();
        let chunk_b = Uuid::now_v7().to_string();
        let kp_a = Uuid::now_v7().to_string();
        let kp_b = Uuid::now_v7().to_string();
        let now = 1_760_000_000_000i64;

        for (mid, title) in [(&mat_a, "TargetMat.pdf"), (&mat_b, "OtherMat.pdf")] {
            conn.execute(
                "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
                 VALUES (?1, ?2, 'pdf', ?3, 'C:\\tmp\\doc.pdf', ?4, 2, 'ready', ?5, ?5)",
                params![mid, course.id, title, "e".repeat(64), now],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
             VALUES (?1, ?2, NULL, 0, 1, 'Scoped Target Section', 1, 1)",
            params![sec_a, mat_a],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
             VALUES (?1, ?2, NULL, 0, 1, 'Excluded Other Section', 1, 1)",
            params![sec_b, mat_b],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO chunk (id, material_id, section_id, ord, page_start, page_end, text, token_count)
             VALUES (?1, ?2, ?3, 0, 1, 1, 'KS_R2_TARGET_SECTION_CONTENT eigenvalues and trace', 12)",
            params![chunk_a, mat_a, sec_a],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO chunk (id, material_id, section_id, ord, page_start, page_end, text, token_count)
             VALUES (?1, ?2, ?3, 0, 1, 1, 'KS_R2_EXCLUDED_SECTION_CONTENT medieval architecture', 12)",
            params![chunk_b, mat_b, sec_b],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, title, summary, created_at, updated_at)
             VALUES (?1, ?2, 'Target KP Eigenvalues', 'Eigenvalue trace properties', ?3, ?3)",
            params![kp_a, course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, title, summary, created_at, updated_at)
             VALUES (?1, ?2, 'Excluded KP Architecture', 'Gothic arches', ?3, ?3)",
            params![kp_b, course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point_chunk (kp_id, chunk_id, relevance) VALUES (?1, ?2, 1.0)",
            params![kp_a, chunk_a],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point_chunk (kp_id, chunk_id, relevance) VALUES (?1, ?2, 1.0)",
            params![kp_b, chunk_b],
        )
        .unwrap();
        (course.id, sec_a, kp_a)
    };

    let payload = serde_json::json!({
        "questions": [{
            "kp_id": kp_target,
            "kind": "mcq",
            "difficulty": "basic",
            "stem": "What is the sum of eigenvalues of a square matrix?",
            "options": ["A. Trace", "B. Determinant", "C. Rank", "D. Nullity"],
            "answer_key": "A"
        }]
    })
    .to_string();

    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(openai_chat_json(&payload)))
        .mount(&server)
        .await;

    let started = practice_generate(
        Arc::clone(&state),
        PracticeGenerateRequest {
            scope_kind: "course".to_string(),
            scope_id: course_id.clone(),
            section_ids: Some(vec![sec_target]),
            difficulty: Some("basic".to_string()),
            count: Some(1),
            question_types: Some(vec!["mcq".to_string()]),
            kp_ids: Some(vec![kp_target.clone()]),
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

    let mut final_status = started.status;
    for _ in 0..100 {
        let tv = task_get(&state.db.lock().unwrap(), &started.id).unwrap();
        final_status = tv.task.status;
        if matches!(final_status.as_str(), "completed" | "failed" | "cancelled") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(final_status.as_str(), "completed");

    let reqs = server.received_requests().await.unwrap();
    assert!(!reqs.is_empty());
    let prompt_body = String::from_utf8_lossy(&reqs[0].body);
    assert!(
        prompt_body.contains("KS_R2_TARGET_SECTION_CONTENT")
            || prompt_body.contains("Target KP Eigenvalues"),
        "Scoped prompt should include target section/KP content"
    );
    assert!(
        !prompt_body.contains("KS_R2_EXCLUDED_SECTION_CONTENT"),
        "Scoped prompt must exclude non-selected section chunks"
    );

    let qs = questions_list(&state.db.lock().unwrap(), Some(&course_id), None, None).unwrap();
    assert_eq!(qs.len(), 1);
    assert!(qs[0].kp_ids.contains(&kp_target));
}

#[test]
fn t2_r2_06_1_questions_v1_schema_rejects_empty_options_or_rubric() {
    let empty_mcq_options = serde_json::json!({
        "questions": [{
            "kind": "mcq",
            "difficulty": "basic",
            "stem": "Valid stem?",
            "options": [],
            "answer_key": "A"
        }]
    })
    .to_string();
    assert!(
        validate_json_against_schema(Some("questions_v1"), &empty_mcq_options).is_err(),
        "questions_v1 must reject MCQ with empty options"
    );

    let invalid_answer_key = serde_json::json!({
        "questions": [{
            "kind": "single_choice",
            "difficulty": "basic",
            "stem": "Pick one",
            "options": ["A. One", "B. Two"],
            "answer_key": "Z"
        }]
    })
    .to_string();
    assert!(
        validate_json_against_schema(Some("questions_v1"), &invalid_answer_key).is_err(),
        "questions_v1 must reject answer_key not matching any option"
    );

    let empty_subjective_rubric = serde_json::json!({
        "questions": [{
            "kind": "short_answer",
            "difficulty": "intermediate",
            "stem": "Prove the theorem.",
            "options": [],
            "answer_key": "Sketch",
            "rubric": "   "
        }]
    })
    .to_string();
    assert!(
        validate_json_against_schema(Some("questions_v1"), &empty_subjective_rubric).is_err(),
        "questions_v1 must reject subjective question with blank rubric"
    );

    let valid = serde_json::json!({
        "questions": [
            {
                "kind": "mcq",
                "difficulty": "basic",
                "stem": "2+2?",
                "options": ["A. 3", "B. 4"],
                "answer_key": "B"
            },
            {
                "kind": "short_answer",
                "difficulty": "intermediate",
                "stem": "Explain spectral theorem.",
                "options": [],
                "answer_key": "Symmetric matrix is orthogonally diagonalizable.",
                "rubric": "Must state real eigenvalues and orthogonal eigenvectors."
            }
        ]
    })
    .to_string();
    assert!(validate_json_against_schema(Some("questions_v1"), &valid).is_ok());
}

// ---------------------------------------------------------------------------
// R2-04: Vision Bridge Circuit Breaker & Cancellation
// ---------------------------------------------------------------------------

#[tokio::test]
async fn t2_r2_04_2_vision_bridge_circuit_breaker_and_cancel() {
    let dir = tempdir().unwrap();
    let (_state_dir, state) = setup_r2_no_retry_state();
    let server = MockServer::start().await;
    configure_mock_llm_roles(&state, &server.uri(), true);

    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(500).set_body_string("upstream error"))
        .mount(&server)
        .await;

    let mut blocks = Vec::new();
    for i in 0..10i32 {
        let img = dir.path().join(format!("fig_{i}.png"));
        std::fs::write(&img, MINIMAL_1X1_PNG).unwrap();
        blocks.push(DocBlock {
            block_type: "image".to_string(),
            text: None,
            page: i + 1,
            bbox: Some([0.0, 0.0, 100.0, 100.0]),
            source: Some("native".to_string()),
            image_path: Some(img.to_string_lossy().to_string()),
            slide_image_path: None,
        });
    }
    let mut doctree = DocTree {
        title: "Circuit Breaker Doc".to_string(),
        kind: "pdf".to_string(),
        lang: Some("en".to_string()),
        page_count: 10,
        sections: vec![DocSection {
            title: "Figures".to_string(),
            level: 1,
            page_start: 1,
            page_end: 10,
            blocks,
            children: vec![],
        }],
        warnings: vec![],
    };

    let outcome = enrich_doctree_with_vision(
        &state.llm,
        &state.db,
        state.secrets.as_ref(),
        &mut doctree,
        true,
        |_, _| {},
    )
    .await;

    let reqs = server.received_requests().await.unwrap();
    assert!(
        reqs.len() < 10,
        "Expected vision circuit breaker to halt before 10 consecutive 500 calls, got {}",
        reqs.len()
    );
    assert!(!outcome.vision_used);
    assert!(
        outcome.warnings.iter().any(|(c, _)| c == "vision_circuit_open"),
        "Expected vision_circuit_open warning, got: {:?}",
        outcome.warnings
    );

    // Also verify prompt cancellation via delayed mock + AbortHandle / select!
    let slow_server = MockServer::start().await;
    configure_mock_llm_roles(&state, &slow_server.uri(), true);
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(Duration::from_secs(10))
                .set_body_json(openai_chat_json("Delayed")),
        )
        .mount(&slow_server)
        .await;

    let single_img = dir.path().join("slow.png");
    std::fs::write(&single_img, MINIMAL_1X1_PNG).unwrap();
    let mut slow_tree = DocTree {
        title: "Cancel Doc".to_string(),
        kind: "pdf".to_string(),
        lang: Some("en".to_string()),
        page_count: 1,
        sections: vec![DocSection {
            title: "Fig".to_string(),
            level: 1,
            page_start: 1,
            page_end: 1,
            blocks: vec![DocBlock {
                block_type: "image".to_string(),
                text: None,
                page: 1,
                bbox: None,
                source: Some("native".to_string()),
                image_path: Some(single_img.to_string_lossy().to_string()),
                slide_image_path: None,
            }],
            children: vec![],
        }],
        warnings: vec![],
    };

    let cancelled = tokio::select! {
        _ = enrich_doctree_with_vision(
            &state.llm,
            &state.db,
            state.secrets.as_ref(),
            &mut slow_tree,
            true,
            |_, _| {},
        ) => false,
        _ = tokio::time::sleep(Duration::from_millis(120)) => true,
    };
    assert!(cancelled, "Slow vision bridge call should abort promptly on cancellation");
}

// ---------------------------------------------------------------------------
// R2-08: Rust Preprocess Rescues LaTeX & Citations
// ---------------------------------------------------------------------------

#[test]
fn t1_r2_08_1_rust_preprocess_rescues_latex_and_citations() {
    let raw = concat!(
        "- Item with indented display math:\n",
        "  \\[\n",
        "  \\x0crac{a}{b} + \\x08eta \\times \\x0dight)\n",
        "  \\]\n",
        "- Citation wrapped in math: $\\left[[cite:c1|p.1]\\right]$ and $[[cite:c1|p.1]]$\n",
    )
    .replace("\\x0c", "\x0c")
    .replace("\\x08", "\x08")
    .replace("\\x0d", "\r");

    let normalized = normalize_knowstar_markdown(&raw);
    assert!(
        normalized.contains("\\frac{a}{b}"),
        "Expected \\x0crac rescue to \\frac: {normalized}"
    );
    assert!(
        normalized.contains("\\beta"),
        "Expected \\x08eta rescue to \\beta: {normalized}"
    );
    assert!(
        normalized.contains("\\right)"),
        "Expected \\x0dight rescue to \\right: {normalized}"
    );
    assert!(
        !normalized.contains("\\["),
        "Expected list-indented \\[...\\] to convert to $$...$$: {normalized}"
    );
    assert!(
        normalized.contains("$$"),
        "Expected $$ display math block after list-indented \\[...\\] normalization: {normalized}"
    );
    assert!(
        !normalized.contains("$[[cite:c1|p.1]]$"),
        "Expected $[[cite:...]]$ wrapper to be unwrapped: {normalized}"
    );

    let mut citations = HashMap::new();
    citations.insert(
        "c1".to_string(),
        ResolvedChunk {
            chunk_id: "c1".to_string(),
            material_id: "m1".to_string(),
            material_title: "Notes.pdf".to_string(),
            section_id: "s1".to_string(),
            section_title: "Ch1".to_string(),
            page_start: 1,
            page_end: 1,
            bbox_json: None,
            snippet: "Sample snippet".to_string(),
        },
    );
    let doc = preprocess_knowstar_doc(
        &raw,
        &citations,
        true,
        "en-US",
        PreprocessTarget::Markdown,
        None,
    );
    assert_eq!(doc.missing_citations, 0);
    assert!(doc.markdown.contains("[1]"));
}
