#![cfg(any(feature = "m2", feature = "m3"))]
//! Tier 3 Cross-Layer M2 & M3 Rust E2E Tests.
//!
//! M2 cross-layer tests (`*_m2_*`) run under `--features m2`.
//! M3 cross-layer tests (`*_m3_*`) run under `--features m3`.

use std::collections::HashMap;
use std::io::Read;
use std::sync::{Arc, Mutex};

use knowstar_lib::db::open_db;
#[cfg(feature = "m3")]
use knowstar_lib::export::anki::{AnkiExportFormat, ExportAnkiRequest, export_anki};
#[cfg(feature = "m3")]
use knowstar_lib::export::mindmap::{ExportMindmapRequest, MindmapFormat, export_mindmap};
use knowstar_lib::export::{
    ExportArtifactRequest, ExportFormat, export_artifact, export_check_tools,
};
#[cfg(feature = "m3")]
use knowstar_lib::learning::{
    AttemptAppealRequest, MistakeListFilter, MistakeUpdateStatusRequest, QuestionSubmitRequest,
    attempt_appeal, knowledge_graph_get, mistake_get, mistake_update_status, mistakes_list,
    question_submit_attempt, questions_list, review_due_cards, review_submit_rating,
};
use knowstar_lib::llm::ModelCaps;
use knowstar_lib::llm::gateway::LlmGateway;
use knowstar_lib::materials::course_create;
use knowstar_lib::providers::{
    ProviderInput, ProviderKind, save_fetched_models, set_model_caps, upsert_provider,
};
use knowstar_lib::secrets::MemoryStore;
use knowstar_lib::settings::{AppSettings, ModelRef, ModelRole, Theme, set_settings};
use knowstar_lib::sidecar::SidecarManager;
use knowstar_lib::skills::seed_builtin_skills;
use knowstar_lib::state::AppState;
use knowstar_lib::tasks::{RunSkillRequest, noop_emitter, run_skill_task_to_completion};
#[cfg(feature = "m3")]
use rusqlite::Connection;
use rusqlite::params;
use tempfile::tempdir;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};
use zip::ZipArchive;

#[cfg(feature = "m3")]
static SIDECAR_SEM: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

fn setup_m3_cross_state() -> (tempfile::TempDir, Arc<AppState>) {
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

fn configure_mock_llm(state: &Arc<AppState>, base_url: &str) {
    let mut conn = state.db.lock().unwrap();
    let prov = upsert_provider(
        &conn,
        state.secrets.as_ref(),
        ProviderInput {
            id: None,
            name: "CrossM3Mock".to_string(),
            kind: ProviderKind::OpenaiCompatible,
            base_url: base_url.to_string(),
            api_key: Some("sk-cross-m3".to_string()),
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

#[cfg(feature = "m3")]
fn seed_course_with_kps(conn: &Connection, title: &str) -> (String, String, String) {
    let course = course_create(conn, title, None).unwrap();
    let kp1 = Uuid::now_v7().to_string();
    let kp2 = Uuid::now_v7().to_string();
    let now = 1_760_000_000_000i64;
    conn.execute(
        "INSERT INTO knowledge_point (id, course_id, title, summary, created_at, updated_at)
         VALUES (?1, ?2, 'Taylor Expansion', 'Power series remainder bounds', ?3, ?3)",
        params![kp1, course.id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO knowledge_point (id, course_id, title, summary, created_at, updated_at)
         VALUES (?1, ?2, 'Eigenvalues', 'Characteristic polynomial det(A - lambda I) = 0', ?3, ?3)",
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

#[cfg(feature = "m3")]
fn seed_ready_material_for_kps(conn: &Connection, course_id: &str, kp_ids: &[&str]) {
    let mat_id = Uuid::now_v7().to_string();
    let sec_id = Uuid::now_v7().to_string();
    let chunk_id = Uuid::now_v7().to_string();
    let now = 1_760_000_000_000i64;
    conn.execute(
        "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
         VALUES (?1, ?2, 'pdf', 'CalculusNotes.pdf', 'C:\\tmp\\CalculusNotes.pdf', ?3, 5, 'ready', ?4, ?4)",
        params![mat_id, course_id, "d".repeat(64), now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
         VALUES (?1, ?2, NULL, 0, 1, 'Chapter 1 Series and Eigenvalues', 1, 5)",
        params![sec_id, mat_id],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO chunk (id, material_id, section_id, ord, page_start, page_end, text, token_count)
         VALUES (?1, ?2, ?3, 0, 1, 1, 'Taylor expansion remainder bounds and matrix eigenvalues det(A - lambda I) = 0.', 16)",
        params![chunk_id, mat_id, sec_id],
    )
    .unwrap();
    for (idx, kp_id) in kp_ids.iter().enumerate() {
        let relevance = 1.0 - (idx as f64) * 0.1;
        conn.execute(
            "INSERT INTO knowledge_point_chunk (kp_id, chunk_id, relevance) VALUES (?1, ?2, ?3)",
            params![kp_id, chunk_id, relevance],
        )
        .unwrap();
    }
}

fn openai_chat_json(content: &str) -> serde_json::Value {
    serde_json::json!({
        "id": "chatcmpl-cross-m3",
        "object": "chat.completion",
        "choices": [{
            "index": 0,
            "message": { "role": "assistant", "content": content },
            "finish_reason": "stop"
        }],
        "usage": { "prompt_tokens": 110, "completion_tokens": 55, "total_tokens": 165 }
    })
}

#[cfg(feature = "m3")]
#[tokio::test]
async fn t3_m3_02_diagnostic_quiz_weak_kp_to_tiered_practice() {
    let (_dir, state) = setup_m3_cross_state();
    let server = MockServer::start().await;
    configure_mock_llm(&state, &server.uri());
    let (course_id, kp_weak, kp_strong) = {
        let conn = state.db.lock().unwrap();
        let (cid, kp1, kp2) = seed_course_with_kps(&conn, "Diagnostic -> Practice");
        seed_ready_material_for_kps(&conn, &cid, &[&kp1, &kp2]);
        (cid, kp1, kp2)
    };

    let diag_json = serde_json::json!({
        "questions": [
            { "kp_id": kp_weak, "kind": "mcq", "difficulty": "basic", "stem": "Taylor order 2 of e^x?", "options": ["1+x+x^2/2", "1+x"], "answer_key": "1+x+x^2/2" },
            { "kp_id": kp_strong, "kind": "mcq", "difficulty": "basic", "stem": "Eigenvalues of diag(2,5)?", "options": ["2,5", "1,1"], "answer_key": "2,5" }
        ]
    })
    .to_string();
    let practice_json = serde_json::json!({
        "questions": [
            { "kp_id": kp_weak, "kind": "mcq", "difficulty": "intermediate", "stem": "Lagrange remainder of Taylor series?", "options": ["f^(n+1)(c)(x-a)^(n+1)/(n+1)!", "0"], "answer_key": "f^(n+1)(c)(x-a)^(n+1)/(n+1)!" }
        ]
    })
    .to_string();

    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(openai_chat_json(&diag_json)))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(openai_chat_json(&practice_json)))
        .mount(&server)
        .await;

    run_skill_task_to_completion(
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

    let diag_qs = questions_list(&state.db.lock().unwrap(), Some(&course_id), None, None).unwrap();
    let weak_q = diag_qs.iter().find(|q| q.kp_id.as_deref() == Some(&kp_weak)).unwrap();
    let wrong = question_submit_attempt(
        &state,
        QuestionSubmitRequest {
            question_id: weak_q.id.clone(),
            answer_json: serde_json::json!("1+x").to_string(),
        },
    )
    .await
    .unwrap();
    assert!(!wrong.is_correct);

    run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.practice.generate".to_string(),
            scope_kind: "course".to_string(),
            scope_id: course_id.clone(),
            section_ids: None,
            detail: Some("intermediate".to_string()),
            out_lang: None,
            custom_prompt: Some(format!("Focus on knowledge point {kp_weak}")),
            title: None,
        },
        noop_emitter(),
    )
    .await
    .unwrap();

    let inter_qs = questions_list(
        &state.db.lock().unwrap(),
        Some(&course_id),
        Some(&kp_weak),
        Some("intermediate"),
    )
    .unwrap();
    assert_eq!(inter_qs.len(), 1);
}

#[cfg(feature = "m3")]
#[tokio::test]
async fn t3_m3_04_rubric_appeal_regrade_updates_mistake_and_mastery() {
    let (_dir, state) = setup_m3_cross_state();
    let server = MockServer::start().await;
    configure_mock_llm(&state, &server.uri());
    let (course_id, kp1, _) = {
        let conn = state.db.lock().unwrap();
        seed_course_with_kps(&conn, "Appeal & Mastery")
    };

    let q_id = Uuid::now_v7().to_string();
    let now = 1_760_000_000_000i64;
    {
        let conn = state.db.lock().unwrap();
        conn.execute(
            "INSERT INTO question (id, course_id, kind, difficulty, stem, options_json, answer_key, rubric, created_at, updated_at)
             VALUES (?1, ?2, 'short_answer', 'challenge', 'Prove Taylor remainder bound.', '[]', 'Use MVT on remainder', 'Mention Rolle/Cauchy MVT', ?3, ?3)",
            params![q_id, course_id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO question_kp (question_id, kp_id) VALUES (?1, ?2)",
            params![q_id, kp1],
        )
        .unwrap();
    }

    let fail_grade = serde_json::json!({ "is_correct": false, "score": 0.3, "feedback": "Incomplete proof" }).to_string();
    let pass_grade = serde_json::json!({ "is_correct": true, "score": 1.0, "feedback": "Appeal accepted" }).to_string();
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(openai_chat_json(&fail_grade)))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(openai_chat_json(&pass_grade)))
        .mount(&server)
        .await;

    let att = question_submit_attempt(
        &state,
        QuestionSubmitRequest {
            question_id: q_id,
            answer_json: serde_json::json!("Integral form of remainder").to_string(),
        },
    )
    .await
    .unwrap();
    assert!(!att.is_correct);
    assert_eq!(
        mistakes_list(
            &state.db.lock().unwrap(),
            &MistakeListFilter {
                course_id: Some(course_id.clone()),
                status: Some("open".to_string()),
                ..Default::default()
            },
        )
        .unwrap()
        .len(),
        1
    );

    let before_graph = knowledge_graph_get(&state.db.lock().unwrap(), &course_id).unwrap();
    let score_before = before_graph.nodes.iter().find(|n| n.id == kp1).unwrap().mastery_score;

    let appealed = attempt_appeal(
        &state,
        AttemptAppealRequest {
            attempt_id: att.id,
            reason: "Integral remainder form implies Lagrange bound by MVT.".to_string(),
        },
    )
    .await
    .unwrap();
    assert!(appealed.is_correct);

    let after_graph = knowledge_graph_get(&state.db.lock().unwrap(), &course_id).unwrap();
    let score_after = after_graph.nodes.iter().find(|n| n.id == kp1).unwrap().mastery_score;
    assert!(score_after > score_before, "Mastery score must rise after successful appeal");
}

#[cfg(feature = "m3")]
#[tokio::test]
async fn t3_m3_04_b_appeal_after_classify_resolves_reviewed_mistake_and_mastery() {
    let (_dir, state) = setup_m3_cross_state();
    let server = MockServer::start().await;
    configure_mock_llm(&state, &server.uri());
    let (course_id, kp1, _) = {
        let conn = state.db.lock().unwrap();
        seed_course_with_kps(&conn, "Appeal After Classify")
    };

    let q_id = Uuid::now_v7().to_string();
    let now = 1_760_000_000_000i64;
    {
        let conn = state.db.lock().unwrap();
        conn.execute(
            "INSERT INTO question (id, course_id, kind, difficulty, stem, options_json, answer_key, rubric, created_at, updated_at)
             VALUES (?1, ?2, 'short_answer', 'challenge', 'Prove Taylor remainder bound.', '[]', 'Use MVT on remainder', 'Mention Rolle/Cauchy MVT', ?3, ?3)",
            params![q_id, course_id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO question_kp (question_id, kp_id) VALUES (?1, ?2)",
            params![q_id, kp1],
        )
        .unwrap();
    }

    let fail_grade =
        serde_json::json!({ "is_correct": false, "score": 0.3, "feedback": "Incomplete proof" })
            .to_string();
    let classify_json = serde_json::json!({
        "error_type": "concept_unclear",
        "error_reason": "missing_mvt_step",
        "diagnosis": "Did not mention Cauchy MVT explicitly"
    })
    .to_string();
    let pass_grade =
        serde_json::json!({ "is_correct": true, "score": 1.0, "feedback": "Appeal accepted" })
            .to_string();

    for body in [fail_grade, classify_json, pass_grade] {
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(openai_chat_json(&body)))
            .up_to_n_times(1)
            .mount(&server)
            .await;
    }

    let att = question_submit_attempt(
        &state,
        QuestionSubmitRequest {
            question_id: q_id,
            answer_json: serde_json::json!("Integral form of remainder").to_string(),
        },
    )
    .await
    .unwrap();
    assert!(!att.is_correct);

    let mistake_id = mistakes_list(
        &state.db.lock().unwrap(),
        &MistakeListFilter {
            course_id: Some(course_id.clone()),
            status: Some("open".to_string()),
            ..Default::default()
        },
    )
    .unwrap()[0]
        .id
        .clone();

    run_skill_task_to_completion(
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

    let post_classify_status = mistake_get(&state.db.lock().unwrap(), &mistake_id)
        .unwrap()
        .status;
    assert!(
        matches!(post_classify_status.as_str(), "open" | "reviewed"),
        "expected open or reviewed after classify, got {post_classify_status}"
    );
    if post_classify_status != "reviewed" {
        mistake_update_status(
            &state.db.lock().unwrap(),
            MistakeUpdateStatusRequest {
                mistake_id: mistake_id.clone(),
                status: Some("reviewed".to_string()),
                notes: None,
                error_type: None,
                error_reason: None,
                diagnosis: None,
                kp_id: None,
            },
        )
        .unwrap();
    }

    let appealed = attempt_appeal(
        &state,
        AttemptAppealRequest {
            attempt_id: att.id,
            reason: "Integral remainder form implies Lagrange bound by MVT.".to_string(),
        },
    )
    .await
    .unwrap();
    assert!(appealed.is_correct);
    assert!((appealed.score - 1.0).abs() < 1e-6);

    assert_eq!(
        mistake_get(&state.db.lock().unwrap(), &mistake_id)
            .unwrap()
            .status,
        "resolved"
    );
    let after_graph = knowledge_graph_get(&state.db.lock().unwrap(), &course_id).unwrap();
    let kp_node = after_graph.nodes.iter().find(|n| n.id == kp1).unwrap();
    assert_eq!(kp_node.open_mistake_count, 0);
    assert!((kp_node.mastery_score - 1.0).abs() < 1e-6);
}

#[cfg(feature = "m3")]
#[tokio::test]
async fn t3_m3_06_mistake_notebook_export_md_and_docx() {
    let (dir, state) = setup_m3_cross_state();
    let (course_id, art_id) = {
        let conn = state.db.lock().unwrap();
        let (cid, _, _) = seed_course_with_kps(&conn, "Mistake Export");
        let aid = Uuid::now_v7().to_string();
        let now = 1_760_000_000_000i64;
        conn.execute(
            "INSERT INTO artifact (id, course_id, skill_id, stage, output_type, title, content_md, out_lang, created_at, updated_at)
             VALUES (?1, ?2, 'ks.mistakes.notebook', 'mistakes', 'doc', 'Mistake Notebook',
             '# Mistake Notebook\n\n> [!WARNING]\n> Common eigenvalue error\n\n$$\\det(A - \\lambda I) = 0$$', 'en-US', ?3, ?3)",
            params![aid, cid, now],
        )
        .unwrap();
        (cid, aid)
    };
    let _ = course_id;

    let md_out = dir.path().join("mistakes.md");
    export_artifact(
        &state,
        ExportArtifactRequest {
            format: ExportFormat::Markdown,
            artifact_ids: vec![art_id.clone()],
            output_path: md_out.to_string_lossy().to_string(),
            include_citations: true,
            title: None,
            venue: None,
            project_id: None,
        },
    )
    .await
    .unwrap();
    let md_text = std::fs::read_to_string(&md_out).unwrap();
    assert!(md_text.contains("Common eigenvalue error") && md_text.contains("\\det(A - \\lambda I) = 0"));

    let tools = export_check_tools(&state).await.unwrap();
    if tools.pandoc_available {
        let docx_out = dir.path().join("mistakes.docx");
        export_artifact(
            &state,
            ExportArtifactRequest {
                format: ExportFormat::Docx,
                artifact_ids: vec![art_id],
                output_path: docx_out.to_string_lossy().to_string(),
                include_citations: true,
                title: None,
                venue: None,
                project_id: None,
            },
        )
        .await
        .unwrap();
        let mut zf = ZipArchive::new(std::fs::File::open(&docx_out).unwrap()).unwrap();
        let mut doc_xml = String::new();
        zf.by_name("word/document.xml").unwrap().read_to_string(&mut doc_xml).unwrap();
        assert!(doc_xml.contains("m:oMath"), "DOCX export must emit native Word OMML equations");
    }
}

#[cfg(feature = "m3")]
#[tokio::test]
async fn t3_m3_07_flashcards_fsrs_to_sidecar_anki_apkg_and_csv() {
    let _permit = SIDECAR_SEM.acquire().await.unwrap();
    let (dir, state) = setup_m3_cross_state();
    let server = MockServer::start().await;
    configure_mock_llm(&state, &server.uri());
    let (course_id, kp1, _) = {
        let conn = state.db.lock().unwrap();
        seed_course_with_kps(&conn, "Flashcards -> Anki")
    };

    let cards_json = serde_json::json!({
        "flashcards": [{
            "kp_id": kp1,
            "front": "Taylor expansion of e^x at 0",
            "back": "$\\sum_{k=0}^\\infty \\frac{x^k}{k!}$",
            "tags": ["calculus", "taylor"]
        }]
    })
    .to_string();
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(openai_chat_json(&cards_json)))
        .mount(&server)
        .await;

    run_skill_task_to_completion(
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

    let due = review_due_cards(&state.db.lock().unwrap(), Some(&course_id), None, Some(10), None).unwrap();
    assert_eq!(due.len(), 1);
    let rated = review_submit_rating(&mut state.db.lock().unwrap(), &due[0].id, 3).unwrap();
    assert_eq!(rated.card.reps, 1);

    let apkg_path = dir.path().join("flashcards.apkg");
    let apkg_res = export_anki(
        &state,
        ExportAnkiRequest {
            course_id: Some(course_id.clone()),
            plan_id: None,
            kp_id: None,
            card_ids: None,
            format: AnkiExportFormat::Apkg,
            output_path: apkg_path.to_string_lossy().to_string(),
            title: Some("Taylor Deck".to_string()),
            deck_name: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(apkg_res.card_count, 1);
    assert!(apkg_path.is_file());

    let csv_path = dir.path().join("flashcards.csv");
    let csv_res = export_anki(
        &state,
        ExportAnkiRequest {
            course_id: Some(course_id),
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
    assert_eq!(csv_res.card_count, 1);
    assert!(std::fs::read_to_string(&csv_path).unwrap().contains("Taylor expansion"));
}

#[cfg(feature = "m3")]
#[test]
fn t3_m3_09_knowledge_graph_to_mindmap_exports() {
    let (dir, state) = setup_m3_cross_state();
    let course_id = {
        let conn = state.db.lock().unwrap();
        let (cid, _, _) = seed_course_with_kps(&conn, "Graph -> Mindmap");

        let graph = knowledge_graph_get(&conn, &cid).unwrap();
        assert_eq!(graph.nodes.len(), 2);
        assert_eq!(graph.edges.len(), 1);
        cid
    };

    for (fmt, ext) in [
        (MindmapFormat::MarkmapHtml, "html"),
        (MindmapFormat::Xmind, "xmind"),
        (MindmapFormat::Opml, "opml"),
    ] {
        let out = dir.path().join(format!("kg.{ext}"));
        export_mindmap(
            &state,
            ExportMindmapRequest {
                course_id: Some(course_id.clone()),
                material_id: None,
                plan_id: None,
                format: fmt,
                output_path: out.to_string_lossy().to_string(),
                title: None,
            },
        )
        .unwrap();
        assert!(out.is_file() && std::fs::metadata(&out).unwrap().len() > 0);
    }

    let mut xmind = ZipArchive::new(std::fs::File::open(dir.path().join("kg.xmind")).unwrap()).unwrap();
    let mut content = String::new();
    xmind.by_name("content.json").unwrap().read_to_string(&mut content).unwrap();
    assert!(content.contains("Taylor Expansion") && content.contains("Eigenvalues"));
}

#[cfg(feature = "m2")]
#[tokio::test]
async fn t3_m2_cross_gateway_extract_kp_and_lecture_export_md() {
    let (dir, state) = setup_m3_cross_state();
    let server = MockServer::start().await;
    configure_mock_llm(&state, &server.uri());

    let (course_id, mat_id, chunk_id) = {
        let conn = state.db.lock().unwrap();
        let course = course_create(&conn, "M2 Cross Pipeline", None).unwrap();
        let mid = Uuid::now_v7().to_string();
        let sid = Uuid::now_v7().to_string();
        let cid = Uuid::now_v7().to_string();
        let now = 1_760_000_000_000i64;
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
             VALUES (?1, ?2, 'pdf', 'M2Cross.pdf', 'm2.pdf', ?3, 5, 'ready', ?4, ?4)",
            params![mid, course.id, "e".repeat(64), now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
             VALUES (?1, ?2, NULL, 0, 1, 'Chapter 1 Limits', 1, 5)",
            params![sid, mid],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO chunk (id, material_id, section_id, ord, page_start, page_end, text, token_count)
             VALUES (?1, ?2, ?3, 0, 2, 2, 'Limit of sin(x)/x as x approaches 0 equals 1.', 12)",
            params![cid, mid, sid],
        )
        .unwrap();
        (course.id, mid, cid)
    };

    let extract_json = serde_json::json!({
        "knowledgePoints": [{
            "title": "Trig Limit",
            "summary": "lim sin(x)/x = 1",
            "difficulty": 2,
            "importance": 5,
            "chunkIds": [chunk_id],
            "prerequisites": []
        }]
    })
    .to_string();
    let lecture_md = format!(
        "# Chapter 1 Limits\n\n> [!NOTE]\n> Fundamental limit [[cite:{chunk_id}|p.2]].\n\n$$\\lim_{{x\\to 0}} \\frac{{\\sin x}}{{x}} = 1$$\n"
    );

    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(openai_chat_json(&extract_json)))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(openai_chat_json(&lecture_md)))
        .mount(&server)
        .await;

    let kp_task = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.learn.extract-kp".to_string(),
            scope_kind: "material".to_string(),
            scope_id: mat_id.clone(),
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
    assert_eq!(kp_task.status.as_str(), "completed");

    let lec_task = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.learn.lecture-notes".to_string(),
            scope_kind: "material".to_string(),
            scope_id: mat_id.clone(),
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
    assert_eq!(lec_task.status.as_str(), "completed");

    let (kps_len, art_id) = {
        let conn = state.db.lock().unwrap();
        let kps = knowstar_lib::tasks::knowledge_points_list(&conn, Some(&course_id), Some(&mat_id)).unwrap();
        let arts = knowstar_lib::tasks::artifacts_list(&conn, Some(&course_id), Some(&mat_id), None, Some("learn")).unwrap();
        (kps.len(), arts[0].id.clone())
    };
    assert_eq!(kps_len, 1);

    let md_out = dir.path().join("m2_cross.md");
    export_artifact(
        &state,
        ExportArtifactRequest {
            format: ExportFormat::Markdown,
            artifact_ids: vec![art_id.clone()],
            output_path: md_out.to_string_lossy().to_string(),
            include_citations: true,
            title: None,
            venue: None,
            project_id: None,
        },
    )
    .await
    .unwrap();
    let exported_md = std::fs::read_to_string(&md_out).unwrap();
    assert!(!exported_md.contains("[[cite:"));
    assert!(exported_md.contains("[p.2]"));
    assert!(exported_md.contains("## References"));

    let tools = export_check_tools(&state).await.unwrap();
    if tools.pandoc_available {
        let docx_out = dir.path().join("m2_cross.docx");
        export_artifact(
            &state,
            ExportArtifactRequest {
                format: ExportFormat::Docx,
                artifact_ids: vec![art_id.clone()],
                output_path: docx_out.to_string_lossy().to_string(),
                include_citations: true,
                title: None,
                venue: None,
                project_id: None,
            },
        )
        .await
        .unwrap();
        let mut zf = ZipArchive::new(std::fs::File::open(&docx_out).unwrap()).unwrap();
        let mut xml = String::new();
        zf.by_name("word/document.xml").unwrap().read_to_string(&mut xml).unwrap();
        assert!(xml.contains("<m:oMath"));
    }
    if tools.pandoc_available && tools.typst_available {
        let pdf_out = dir.path().join("m2_cross.pdf");
        export_artifact(
            &state,
            ExportArtifactRequest {
                format: ExportFormat::Pdf,
                artifact_ids: vec![art_id],
                output_path: pdf_out.to_string_lossy().to_string(),
                include_citations: true,
                title: None,
                venue: None,
                project_id: None,
            },
        )
        .await
        .unwrap();
        assert!(std::fs::read(&pdf_out).unwrap().starts_with(b"%PDF-"));
    }
}
