use std::collections::HashMap;
use std::io::Read;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::future::BoxFuture;
use rusqlite::{Connection, params};
use tempfile::tempdir;
use tokio::sync::mpsc;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};
use zip::ZipArchive;

use crate::db::{now_millis, open_db};
use crate::error::AppResult;
use crate::export::ExportFormat;
use crate::export::anki::{AnkiExportFormat, ExportAnkiRequest, export_anki};
use crate::export::mindmap::{ExportMindmapRequest, MindmapFormat, export_mindmap};
use crate::learning::{
    MistakeCreateFromImageRequest, MistakeExportRequest, MistakeListFilter,
    MistakeUpdateStatusRequest, flashcards_list, home_today_tasks, knowledge_graph_get,
    mistake_classify, mistake_create_from_image, mistake_export, mistake_generate_variants,
    mistake_get, mistake_read_image, mistake_update_status, mistake_variants_list, mistakes_list,
    plan_daily_task_update_status, plan_daily_tasks_list, plan_generate_schedule, review_due_cards,
    review_submit_rating,
};
use crate::llm::ModelCaps;
use crate::llm::gateway::{LlmGateway, RetryConfig};
use crate::llm::transport::DirectHttpTransport;
use crate::materials::{StudyPlanInput, course_create, plan_upsert};
use crate::providers::{ProviderInput, ProviderKind, set_model_caps, upsert_provider};
use crate::secrets::MemoryStore;
use crate::settings::{AppSettings, ModelRef, ModelRole, Theme, set_settings};
use crate::sidecar::{
    DocTree, EmbedParams, EmbedResponse, ParseParams, SidecarClient, SidecarInfo, SidecarProgress,
};
use crate::skills::seed_builtin_skills;
use crate::state::AppState;
use crate::tasks::{RunSkillRequest, TaskStatus, noop_emitter, run_skill_task_to_completion};

#[derive(Default)]
struct M3bMockSidecar;

impl SidecarClient for M3bMockSidecar {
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
        _params: ParseParams,
        _progress_tx: Option<mpsc::UnboundedSender<SidecarProgress>>,
    ) -> BoxFuture<'_, AppResult<DocTree>> {
        Box::pin(async { unreachable!() })
    }

    fn embed(&self, params: EmbedParams) -> BoxFuture<'_, AppResult<EmbedResponse>> {
        Box::pin(async move {
            let embeddings = params.texts.iter().map(|_| vec![0.0_f32; 1024]).collect();
            Ok(EmbedResponse {
                embeddings,
                dim: 1024,
            })
        })
    }
}

fn build_state_with_sidecar(
    conn: Connection,
    data_dir: &Path,
    sidecar: Arc<dyn SidecarClient>,
) -> Arc<AppState> {
    let http = crate::http_client();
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

fn configure_mock_main(state: &Arc<AppState>, base_url: &str, vision: bool) {
    let conn = state.db.lock().unwrap();
    let prov = upsert_provider(
        &conn,
        state.secrets.as_ref(),
        ProviderInput {
            id: None,
            name: "MockMain".to_string(),
            kind: ProviderKind::OpenaiCompatible,
            base_url: base_url.to_string(),
            api_key: Some("sk-mock".to_string()),
        },
    )
    .unwrap();
    set_model_caps(
        &conn,
        &prov.id,
        "mock-model",
        &ModelCaps {
            vision,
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
            provider_id: prov.id,
            model: "mock-model".to_string(),
        },
    );
    set_settings(
        &conn,
        &AppSettings {
            ui_lang: "en-US".to_string(),
            output_lang: Some("en-US".to_string()),
            theme: Theme::System,
            roles,
            pandoc_path: None,
            typst_path: None,
            onboarding_completed: false,
            ..AppSettings::default()
        },
    )
    .unwrap();
}

fn seed_course_with_kps_and_chunks(conn: &Connection) -> (String, String, String, String, String) {
    let now = now_millis();
    let course = course_create(conn, "Calculus I", None).unwrap();
    let mat_id = "mat_calc_1".to_string();
    let sec_id = "sec_calc_1".to_string();
    let chunk_id = "chunk_calc_1".to_string();
    let kp1_id = "kp_limits".to_string();
    let kp2_id = "kp_deriv".to_string();

    conn.execute(
        "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
         VALUES (?1, ?2, 'pdf', 'CalcNotes.pdf', '/tmp/calc.pdf', 'sha_calc', 10, 'ready', ?3, ?3)",
        params![&mat_id, &course.id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
         VALUES (?1, ?2, NULL, 0, 1, 'Chapter 1: Limits & Derivatives', 1, 10)",
        params![&sec_id, &mat_id],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO chunk (id, material_id, section_id, ord, text, page_start, page_end, token_count)
         VALUES (?1, ?2, ?3, 0, 'The derivative of x^n is n*x^(n-1). Limit sin(x)/x as x->0 is 1.', 3, 3, 25)",
        params![&chunk_id, &mat_id, &sec_id],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO knowledge_point (id, course_id, material_id, section_id, title, summary, difficulty, importance, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, 'Limits', 'Standard trigonometric and algebraic limits', 2, 5, ?5, ?5)",
        params![&kp1_id, &course.id, &mat_id, &sec_id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO knowledge_point (id, course_id, material_id, section_id, title, summary, difficulty, importance, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, 'Derivatives', 'Power rule and chain rule', 3, 5, ?5, ?5)",
        params![&kp2_id, &course.id, &mat_id, &sec_id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO knowledge_point_prereq (kp_id, prereq_kp_id, strength) VALUES (?1, ?2, 0.9)",
        params![&kp2_id, &kp1_id],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO knowledge_point_chunk (kp_id, chunk_id, relevance) VALUES (?1, ?2, 0.95)",
        params![&kp2_id, &chunk_id],
    )
    .unwrap();

    (course.id, mat_id, chunk_id, kp1_id, kp2_id)
}

#[tokio::test]
async fn review_material_anki_exports_only_cards_from_the_selected_file() {
    use crate::learning::{CreateFlashcardInput, create_flashcard};

    let dir = tempdir().unwrap();
    let mut conn = open_db(&dir.path().join("cards.db")).unwrap();
    let (course, material, _, _, _) = seed_course_with_kps_and_chunks(&conn);
    conn.execute(
        "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
         VALUES ('other', ?1, 'pdf', 'CalcNotes.pdf', 'other.pdf', 'other_sha', 'ready', 1, 1)",
        [&course],
    ).unwrap();
    conn.execute(
        "INSERT INTO task (id, kind, scope_kind, scope_id, status, created_at, updated_at)
         VALUES ('gen', 'skill', 'material', ?1, 'completed', 1, 1),
                ('foreign', 'skill', 'material', 'other', 'completed', 1, 1)",
        [&material],
    ).unwrap();
    conn.execute(
        "INSERT INTO flashcard (id, course_id, kp_id, source_task_id, front, back, created_at, updated_at)
         VALUES ('kp', ?1, 'kp_limits', NULL, 'Linked', 'a', 1, 1),
                ('generated', ?1, NULL, 'gen', 'Generated', 'a', 1, 1),
                ('sibling', ?1, 'kp_limits', 'foreign', 'Sibling', 'a', 1, 1),
                ('orphan', ?1, NULL, NULL, 'Unassigned', 'a', 1, 1)",
        [&course],
    ).unwrap();
    for (id, front) in [(material.as_str(), "Manual"), ("other", "Unrelated")] {
        create_flashcard(&mut conn, CreateFlashcardInput {
            course_id: Some(course.clone()),
            material_id: Some(id.into()),
            plan_id: None,
            kp_id: None,
            front: front.into(),
            back: "Answer".into(),
            tags: None,
        }).unwrap();
    }
    let state = build_state_with_sidecar(conn, dir.path(), Arc::new(M3bMockSidecar));
    let csv = dir.path().join("scoped.csv");
    let req: ExportAnkiRequest = serde_json::from_value(serde_json::json!({
        "courseId": course, "materialId": material, "format": "csv", "outputPath": csv
    })).unwrap();
    let exported = export_anki(&state, req).await.unwrap();
    assert_eq!(exported.card_count, 3);
    let text = std::fs::read_to_string(csv).unwrap();
    for front in ["Linked", "Generated", "Manual"] {
        assert!(text.contains(front));
    }
    for front in ["Sibling", "Unassigned", "Unrelated"] {
        assert!(!text.contains(front));
    }
}

#[tokio::test]
async fn plan_scoped_review_and_anki_respect_explicit_card_material() {
    use crate::learning::review::{flashcards_list_scoped, review_due_cards_scoped};
    use crate::learning::{CreateFlashcardInput, create_flashcard};

    let dir = tempdir().unwrap();
    let mut conn = open_db(&dir.path().join("plan_cards.db")).unwrap();
    let (course, material, _, _, _) = seed_course_with_kps_and_chunks(&conn);
    conn.execute(
        "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
         VALUES ('other', ?1, 'pdf', 'CalcNotes.pdf', 'other.pdf', 'other_sha', 'ready', 1, 1)",
        [&course],
    )
    .unwrap();
    let plan = plan_upsert(
        &mut conn,
        StudyPlanInput {
            id: None,
            title: "One file".into(),
            goal: None,
            deadline: None,
            course_id: Some(course.clone()),
            material_ids: vec![material.clone()],
        },
    )
    .unwrap();
    for (file, front) in [
        (Some(material.as_str()), "Selected"),
        (Some("other"), "Excluded"),
        (None, "Standalone"),
    ] {
        create_flashcard(
            &mut conn,
            CreateFlashcardInput {
                course_id: Some(course.clone()),
                material_id: file.map(str::to_owned),
                plan_id: None,
                kp_id: None,
                front: front.into(),
                back: "Answer".into(),
                tags: None,
            },
        )
        .unwrap();
    }
    // Legacy generated cards had only a task link. The task can disagree
    // with the topic, or point to a section with a course-wide topic.
    conn.execute_batch(
        "INSERT INTO section (id, material_id, ord, level, title, page_start, page_end)
             VALUES ('other_sec', 'other', 0, 1, 'Limits', 1, 1);
         INSERT INTO task (id, kind, scope_kind, scope_id, status, created_at, updated_at)
             VALUES ('task_b', 'skill', 'material', 'other', 'completed', 1, 1),
                    ('section_b', 'skill', 'section', 'other_sec', 'completed', 1, 1),
                    ('section_a', 'skill', 'section', 'sec_calc_1', 'completed', 1, 1);
         UPDATE knowledge_point SET material_id = NULL WHERE id = 'kp_deriv';",
    )
    .unwrap();
    conn.execute(
        "INSERT INTO flashcard (id, course_id, kp_id, source_task_id, front, back, created_at, updated_at)
             VALUES ('b1', ?1, NULL, 'task_b', 'Excluded task', 'Answer', 1, 1),
                    ('b2', ?1, 'kp_deriv', 'section_b', 'Excluded section', 'Answer', 1, 1),
                    ('b3', ?1, 'kp_limits', 'task_b', 'Excluded topic', 'Answer', 1, 1),
                    ('a1', ?1, NULL, 'section_a', 'Chapter', 'Answer', 1, 1)",
        [&course],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO review_card (id, course_id, flashcard_id, front, back, due_at, created_at, updated_at)
         SELECT id, course_id, id, front, back, 1, 1, 1 FROM flashcard WHERE source_task_id IS NOT NULL",
        [],
    )
    .unwrap();
    let pid = Some(plan.id.as_str());
    let cards = flashcards_list(&conn, None, pid).unwrap();
    let due = review_due_cards(&conn, None, pid, None, None).unwrap();
    assert_eq!(cards.len(), 3);
    assert_eq!(due.len(), 3);
    for front in ["Selected", "Standalone", "Chapter"] {
        assert!(cards.iter().any(|card| card.front == front));
        assert!(due.iter().any(|card| card.front == front));
    }
    let excluded = Some("other");
    assert!(
        flashcards_list_scoped(&conn, Some(&course), pid, excluded)
            .unwrap()
            .is_empty()
    );
    assert!(
        review_due_cards_scoped(&conn, Some(&course), pid, excluded, None, None)
            .unwrap()
            .is_empty()
    );

    let state = build_state_with_sidecar(conn, dir.path(), Arc::new(M3bMockSidecar));
    let csv = dir.path().join("plan.csv");
    let req: ExportAnkiRequest = serde_json::from_value(serde_json::json!({
        "planId": plan.id, "format": "csv", "outputPath": csv
    }))
    .unwrap();
    let exported = export_anki(&state, req).await.unwrap();
    assert_eq!(exported.card_count, 3);
    let text = std::fs::read_to_string(csv).unwrap();
    assert!(text.contains("Selected") && text.contains("Standalone") && text.contains("Chapter"));
    assert!(!text.contains("Excluded"));
}

#[tokio::test]
async fn photo_ocr_vision_bridge_and_ocr_only_fallback_work_safely() {
    use crate::learning::mistakes::mistake_create_from_image_scoped;

    let dir = tempdir().unwrap();
    let db_path = dir.path().join("ks.db");
    let conn = open_db(&db_path).unwrap();
    seed_builtin_skills(&conn).unwrap();
    let (course_id, mat_id, _, _, kp2_id) = seed_course_with_kps_and_chunks(&conn);
    conn.execute(
        "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
         VALUES ('other', ?1, 'pdf', 'CalcNotes.pdf', 'other.pdf', 'other_sha', 'ready', 1, 1)",
        [&course_id],
    )
    .unwrap();

    let ocr_fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../sidecar/tests/fixtures/ocr_sample.png");
    let img_path = dir.path().join("sample_mistake.png");
    std::fs::copy(&ocr_fixture, &img_path).unwrap();

    // 1. OS Native OCR fallback when no vision model is configured
    let state_ocr_only = build_state_with_sidecar(conn, dir.path(), Arc::new(M3bMockSidecar));

    let res_ocr = mistake_create_from_image(
        &state_ocr_only,
        MistakeCreateFromImageRequest {
            course_id: course_id.clone(),
            image_path: img_path.to_string_lossy().into_owned(),
            kp_id: Some(kp2_id.clone()),
            notes: Some("Forgot power rule".to_string()),
        },
    )
    .await
    .unwrap();

    assert!(!res_ocr.vision_used);
    assert_eq!(res_ocr.warnings, vec!["vision_skipped_ocr_only".to_string()]);
    assert!(
        res_ocr.mistake.stem.to_ascii_uppercase().contains("KNOWSTAR")
            || res_ocr.mistake.stem.to_ascii_uppercase().contains("OCR")
            || res_ocr.mistake.stem.contains("机器学习"),
        "Expected OS Native OCR stem from ocr_sample.png, got: {:?}",
        res_ocr.mistake.stem
    );
    assert_eq!(res_ocr.mistake.kp_id.as_deref(), Some(kp2_id.as_str()));

    // Verify image was confined under data_dir/mistakes and readable as data URI
    let stored_path = Path::new(res_ocr.mistake.source_image_path.as_deref().unwrap());
    assert!(stored_path.starts_with(std::fs::canonicalize(dir.path().join("mistakes")).unwrap()));
    {
        let conn = state_ocr_only.db.lock().unwrap();
        let data_uri = mistake_read_image(&conn, dir.path(), &res_ocr.mistake.id).unwrap();
        assert!(data_uri.starts_with("data:image/png;base64,"));
    }

    // 2. Vision Bridge enrichment via wiremock multimodal model
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "choices": [{
                "message": {
                    "content": serde_json::json!({
                        "stem": "Compute $\\frac{d}{dx}(x^3 + 2x)$.",
                        "answer_key": "$3x^2 + 2$",
                        "explanation": "Apply linearity and power rule.",
                        "diagnosis": "Missed derivative of linear term.",
                        "suggested_kp_title": "Derivatives",
                        "error_type": "calculation_error"
                    }).to_string()
                }
            }],
            "usage": { "prompt_tokens": 40, "completion_tokens": 25 }
        })))
        .mount(&server)
        .await;

    configure_mock_main(&state_ocr_only, &server.uri(), true);
    let res_vision = mistake_create_from_image(
        &state_ocr_only,
        MistakeCreateFromImageRequest {
            course_id: course_id.clone(),
            image_path: img_path.to_string_lossy().into_owned(),
            kp_id: None,
            notes: None,
        },
    )
    .await
    .unwrap();

    assert!(res_vision.vision_used);
    assert!(res_vision.warnings.is_empty());
    assert!(res_vision.mistake.stem.contains("x^3 + 2x"));
    assert_eq!(res_vision.mistake.error_type, "calculation_error");
    assert_eq!(res_vision.mistake.kp_id.as_deref(), Some(kp2_id.as_str()));
    assert_eq!(res_vision.mistake.answer_key.as_deref(), Some("$3x^2 + 2$"));

    // No KP on this file. Do not infer a same-course KP from another file.
    let scoped_photo = |kp_id| MistakeCreateFromImageRequest {
        course_id: course_id.clone(),
        image_path: img_path.to_string_lossy().into_owned(),
        kp_id,
        notes: None,
    };
    let wrong_kp = mistake_create_from_image_scoped(
        &state_ocr_only,
        scoped_photo(Some(kp2_id)),
        Some("other"),
    )
    .await
    .unwrap_err();
    assert_eq!(wrong_kp.code, "invalid_input");
    let scoped = mistake_create_from_image_scoped(&state_ocr_only, scoped_photo(None), Some("other"))
        .await
        .unwrap();
    assert!(scoped.mistake.kp_id.is_none());
    {
        let conn = state_ocr_only.db.lock().unwrap();
        let list = |id: &str| {
            mistakes_list(
                &conn,
                &MistakeListFilter {
                    material_id: Some(id.to_string()),
                    ..Default::default()
                },
            )
            .unwrap()
        };
        assert_eq!(list("other")[0].id, scoped.mistake.id);
        assert!(list(&mat_id).iter().all(|m| m.id != scoped.mistake.id));
    }

    // 3. Invalid inputs: missing file & unsupported extension
    let err_missing = mistake_create_from_image(
        &state_ocr_only,
        MistakeCreateFromImageRequest {
            course_id: course_id.clone(),
            image_path: dir.path().join("nope.png").to_string_lossy().into_owned(),
            kp_id: None,
            notes: None,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(err_missing.code, "file_not_found");

    let txt_path = dir.path().join("bad.txt");
    std::fs::write(&txt_path, b"not an image").unwrap();
    let err_fmt = mistake_create_from_image(
        &state_ocr_only,
        MistakeCreateFromImageRequest {
            course_id,
            image_path: txt_path.to_string_lossy().into_owned(),
            kp_id: None,
            notes: None,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(err_fmt.code, "unsupported_format");
}

#[tokio::test]
async fn mistakes_classify_variants_update_and_export_flow() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("ks.db");
    let conn = open_db(&db_path).unwrap();
    seed_builtin_skills(&conn).unwrap();
    let (course_id, _, _, kp1_id, kp2_id) = seed_course_with_kps_and_chunks(&conn);

    let now = now_millis();
    let mistake_id = "mistake_1".to_string();
    conn.execute(
        "INSERT INTO mistake (id, course_id, kp_id, status, error_type, stem, created_at, updated_at)
         VALUES (?1, ?2, ?3, 'open', 'knowledge_gap', 'Evaluate d/dx sin(x^2)', ?4, ?4)",
        params![&mistake_id, &course_id, &kp1_id, now],
    )
    .unwrap();

    let state = build_state_with_sidecar(
        conn,
        dir.path(),
        Arc::new(M3bMockSidecar),
    );

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "choices": [{
                "message": {
                    "content": serde_json::json!({
                        "mistake_id": mistake_id,
                        "error_type": "method_unknown",
                        "error_reason": "Forgot to apply the chain rule for sin(x^2).",
                        "diagnosis": "Differentiate outer sin(u) and multiply by u' = 2x.",
                        "kp_id": kp2_id,
                    }).to_string()
                }
            }],
            "usage": { "prompt_tokens": 30, "completion_tokens": 20 }
        })))
        .mount(&server)
        .await;

    configure_mock_main(&state, &server.uri(), false);

    let cls_task = mistake_classify(
        Arc::clone(&state),
        mistake_id.clone(),
        Some("en-US".to_string()),
        None,
        noop_emitter(),
    )
    .await
    .unwrap();
    // Wait briefly for background task completion
    for _ in 0..50 {
        let view = {
            let conn = state.db.lock().unwrap();
            crate::tasks::task_get(&conn, &cls_task.id).unwrap()
        };
        if matches!(view.task.status, TaskStatus::Completed | TaskStatus::Failed) {
            assert_eq!(view.task.status, TaskStatus::Completed);
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    {
        let conn = state.db.lock().unwrap();
        let mv = mistake_get(&conn, &mistake_id).unwrap();
        assert!(
            matches!(mv.status.as_str(), "open" | "reviewed"),
            "expected open or reviewed after classify, got {}",
            mv.status
        );
        assert_eq!(mv.error_type, "method_unknown");
        assert_eq!(mv.kp_id.as_deref(), Some(kp2_id.as_str()));
        assert!(mv.diagnosis.unwrap().contains("2x"));
    }

    // Now mock variant generation
    server.reset().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "choices": [{
                "message": {
                    "content": serde_json::json!({
                        "questions": [{
                            "kp_id": kp2_id,
                            "kind": "short_answer",
                            "difficulty": "intermediate",
                            "stem": "Compute d/dx cos(3x^2)",
                            "options": [],
                            "answer_key": "-6x sin(3x^2)",
                            "rubric": "Chain rule 1.0",
                            "explanation": "Apply chain rule twice.",
                            "tags": ["variant"]
                        }]
                    }).to_string()
                }
            }],
            "usage": { "prompt_tokens": 35, "completion_tokens": 40 }
        })))
        .mount(&server)
        .await;

    let var_task = mistake_generate_variants(
        Arc::clone(&state),
        mistake_id.clone(),
        Some(1),
        Some("intermediate".to_string()),
        Some("en-US".to_string()),
        None,
        None,
        noop_emitter(),
    )
    .await
    .unwrap();

    for _ in 0..50 {
        let view = {
            let conn = state.db.lock().unwrap();
            crate::tasks::task_get(&conn, &var_task.id).unwrap()
        };
        if matches!(view.task.status, TaskStatus::Completed | TaskStatus::Failed) {
            assert_eq!(view.task.status, TaskStatus::Completed);
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    {
        let conn = state.db.lock().unwrap();
        let variants = mistake_variants_list(&conn, &mistake_id).unwrap();
        assert_eq!(variants.len(), 1);
        assert_eq!(variants[0].source, "variant");
        assert!(variants[0].stem.contains("cos(3x^2)"));

        let updated = mistake_update_status(
            &conn,
            MistakeUpdateStatusRequest {
                mistake_id: mistake_id.clone(),
                status: Some("resolved".to_string()),
                notes: Some("Mastered chain rule".to_string()),
                error_type: None,
                error_reason: None,
                diagnosis: None,
                kp_id: None,
            },
        )
        .unwrap();
        assert_eq!(updated.status, "resolved");
        assert_eq!(updated.notes.as_deref(), Some("Mastered chain rule"));
        assert_eq!(updated.variant_count, 1);

        let filtered = mistakes_list(
            &conn,
            &MistakeListFilter {
                course_id: Some(course_id.clone()),
                material_id: None,
                plan_id: None,
                kp_id: None,
                status: Some("resolved".to_string()),
                error_type: Some("method_unknown".to_string()),
            },
        )
        .unwrap();
        assert_eq!(filtered.len(), 1);
    }

    let md_out = dir.path().join("mistakes_export.md");
    let exp_res = mistake_export(
        &state,
        MistakeExportRequest {
            course_id: Some(course_id),
            plan_id: None,
            status: None,
            error_type: None,
            mistake_ids: None,
            format: ExportFormat::Markdown,
            output_path: md_out.to_string_lossy().into_owned(),
            include_citations: true,
            title: Some("Calc Mistakes".to_string()),
        },
    )
    .await
    .unwrap();
    assert!(exp_res.bytes_written > 0);
    let exported_text = std::fs::read_to_string(&md_out).unwrap();
    assert!(exported_text.contains("# Calc Mistakes"));
    assert!(exported_text.contains("Evaluate d/dx sin(x^2)"));
    assert!(exported_text.contains("Mastered chain rule"));
}

#[tokio::test]
async fn mastery_knowledge_graph_fsrs_and_flashcard_generation() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("ks.db");
    let conn = open_db(&db_path).unwrap();
    seed_builtin_skills(&conn).unwrap();
    let (course_id, _, chunk_id, kp1_id, kp2_id) = seed_course_with_kps_and_chunks(&conn);

    let now = now_millis();
    // Seed a question + perfect attempt for kp1_id (mastered) and an open mistake for kp2_id (weak)
    conn.execute(
        "INSERT INTO question (id, course_id, source, kind, difficulty, stem, options_json, answer_key, created_at, updated_at)
         VALUES ('q_lim', ?1, 'ai', 'tf', 'intermediate', 'lim sin(x)/x = 1', '[]', 'true', ?2, ?2)",
        params![&course_id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO question_kp (question_id, kp_id, weight) VALUES ('q_lim', ?1, 1.0)",
        params![&kp1_id],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO attempt (id, question_id, answer_json, is_correct, score, max_score, created_at, updated_at)
         VALUES ('att_lim', 'q_lim', '\"true\"', 1, 1.0, 1.0, ?1, ?1)",
        params![now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO mistake (id, course_id, kp_id, status, error_type, stem, created_at, updated_at)
         VALUES ('m_deriv', ?1, ?2, 'open', 'concept_unclear', 'Derivative pitfall', ?3, ?3)",
        params![&course_id, &kp2_id, now],
    )
    .unwrap();

    let state = build_state_with_sidecar(
        conn,
        dir.path(),
        Arc::new(M3bMockSidecar),
    );

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "choices": [{
                "message": {
                    "content": serde_json::json!({
                        "flashcards": [
                            {
                                "front": "Power rule formula for $x^n$?",
                                "back": "$n x^{n-1}$",
                                "hint": "Bring exponent down, subtract 1",
                                "citations": [chunk_id],
                                "tags": ["calculus", "derivatives"],
                                "kp_id": kp2_id
                            },
                            {
                                "front": "What is $\\lim_{x\\to 0} \\frac{\\sin x}{x}$?",
                                "back": "$1$",
                                "tags": ["limits"],
                                "kp_id": kp1_id
                            }
                        ]
                    }).to_string()
                }
            }],
            "usage": { "prompt_tokens": 50, "completion_tokens": 60 }
        })))
        .mount(&server)
        .await;

    configure_mock_main(&state, &server.uri(), false);

    let task = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.review.flashcards".to_string(),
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
    assert_eq!(task.status, TaskStatus::Completed);

    {
        let mut conn = state.db.lock().unwrap();
        let fcs = flashcards_list(&conn, Some(&course_id), None).unwrap();
        assert_eq!(fcs.len(), 2);
        let power_fc = fcs.iter().find(|f| f.front.contains("x^n")).unwrap();
        assert!(power_fc.back.contains("Bring exponent down"));
        assert!(power_fc.back.contains("[[cite:chunk_calc_1|p.3]]"));

        let due = review_due_cards(&conn, Some(&course_id), None, None, None).unwrap();
        assert_eq!(due.len(), 2);
        assert!(due[0].next_intervals_days.contains_key(&3));

        let card_kp1_id = due
            .iter()
            .find(|c| c.kp_id.as_deref() == Some(kp1_id.as_str()))
            .unwrap()
            .id
            .clone();
        let card_kp2_id = due
            .iter()
            .find(|c| c.kp_id.as_deref() == Some(kp2_id.as_str()))
            .unwrap()
            .id
            .clone();

        // Submit FSRS ratings 4 (Easy) on kp1 card and 1 (Again) on kp2 card
        let r1 = review_submit_rating(&mut conn, &card_kp1_id, 4).unwrap();
        assert_eq!(r1.card.reps, 1);
        assert!(r1.card.stability > 0.0);
        assert!(r1.next_due_at > now);

        let r2 = review_submit_rating(&mut conn, &card_kp2_id, 1).unwrap();
        assert_eq!(r2.card.reps, 1);
        assert_eq!(r2.state_after, "learning");
        assert!(r2.next_due_at > now);

        // Rated cards are no longer immediately due
        let due_after = review_due_cards(&conn, Some(&course_id), None, None, None).unwrap();
        assert!(due_after.is_empty());

        // Soft-deleting a flashcard excludes its review card even when include_upcoming = true
        conn.execute(
            "UPDATE flashcard SET deleted_at = ?1 WHERE id = ?2",
            params![now, &power_fc.id],
        )
        .unwrap();
        let upcoming = review_due_cards(&conn, Some(&course_id), None, None, Some(true)).unwrap();
        assert_eq!(upcoming.len(), 1);

        // Knowledge graph reflects mastery tiers & prereq edge
        let graph = knowledge_graph_get(&conn, &course_id).unwrap();
        assert_eq!(graph.nodes.len(), 2);
        assert_eq!(graph.edges.len(), 1);
        assert_eq!(graph.edges[0].from_id, kp1_id);
        assert_eq!(graph.edges[0].to_id, kp2_id);

        let kp1_node = graph.nodes.iter().find(|n| n.id == kp1_id).unwrap();
        let kp2_node = graph.nodes.iter().find(|n| n.id == kp2_id).unwrap();
        assert_eq!(kp1_node.tier, "mastered");
        assert_eq!(kp2_node.tier, "weak");
        assert_eq!(kp2_node.open_mistake_count, 1);
    }

    // Verify Cram Sheet generation on course with masterySummary + openMistakes injected
    server.reset().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "choices": [{
                "message": {
                    "content": "# Calculus Cram Sheet\n\n> [!WARNING]\n> Watch out for chain rule! [[cite:chunk_calc_1|p.3]]"
                }
            }],
            "usage": { "prompt_tokens": 45, "completion_tokens": 35 }
        })))
        .mount(&server)
        .await;

    let cram_task = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.review.cram-sheet".to_string(),
            scope_kind: "course".to_string(),
            scope_id: course_id.clone(),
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
    assert_eq!(cram_task.status, TaskStatus::Completed);
    assert!(cram_task.artifact_id.is_some());
}

#[tokio::test]
async fn scheduler_anki_and_mindmap_exports_work_end_to_end() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("ks.db");
    let mut conn = open_db(&db_path).unwrap();
    seed_builtin_skills(&conn).unwrap();
    let (course_id, mat_id, _, _, _) = seed_course_with_kps_and_chunks(&conn);

    let now = now_millis();
    let plan = plan_upsert(
        &mut conn,
        StudyPlanInput {
            id: None,
            title: "Finals Sprint".to_string(),
            goal: Some("Master Calc I".to_string()),
            deadline: Some(now + 4 * 86_400_000),
            course_id: Some(course_id.clone()),
            material_ids: vec![mat_id.clone()],
        },
    )
    .unwrap();

    conn.execute(
        "INSERT INTO flashcard (id, course_id, front, back, tags_json, created_at, updated_at)
         VALUES ('fc_exp_1', ?1, 'What is $e^0$?', '$1$', '[\"math\",\"basics\"]', ?2, ?2)",
        params![&course_id, now],
    )
    .unwrap();

    let state = build_state_with_sidecar(
        conn,
        dir.path(),
        Arc::new(M3bMockSidecar),
    );

    {
        let mut conn = state.db.lock().unwrap();
        let scheduled = plan_generate_schedule(&mut conn, &plan.id).unwrap();
        assert!(!scheduled.is_empty());
        assert!(scheduled.iter().any(|t| t.stage == "preview"));
        assert!(scheduled.iter().any(|t| t.stage == "review"));

        let listed = plan_daily_tasks_list(&conn, &plan.id).unwrap();
        assert_eq!(listed.len(), scheduled.len());

        let today = home_today_tasks(&conn, Some(&scheduled[0].scheduled_date)).unwrap();
        assert!(!today.is_empty());
        assert_eq!(today[0].plan_title.as_deref(), Some("Finals Sprint"));

        let toggled = plan_daily_task_update_status(&conn, &today[0].id, true).unwrap();
        assert!(toggled.completed);
    }

    // Anki CSV + APKG
    let csv_path = dir.path().join("deck.csv");
    let csv_res = export_anki(
        &state,
        ExportAnkiRequest {
            material_id: None,
            course_id: Some(course_id.clone()),
            plan_id: None,
            kp_id: None,
            card_ids: None,
            format: AnkiExportFormat::Csv,
            output_path: csv_path.to_string_lossy().into_owned(),
            title: Some("Calc Deck".to_string()),
            deck_name: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(csv_res.card_count, 1);
    let csv_text = std::fs::read_to_string(&csv_path).unwrap();
    assert!(csv_text.contains("front,back,tags,deck"));
    assert!(csv_text.contains("$e^0$"));

    let apkg_path = dir.path().join("deck.apkg");
    let apkg_res = export_anki(
        &state,
        ExportAnkiRequest {
            material_id: None,
            course_id: Some(course_id.clone()),
            plan_id: None,
            kp_id: None,
            card_ids: None,
            format: AnkiExportFormat::Apkg,
            output_path: apkg_path.to_string_lossy().into_owned(),
            title: Some("Calc Deck".to_string()),
            deck_name: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(apkg_res.card_count, 1);
    assert!(apkg_path.is_file());

    // Mindmap exports: Markmap HTML (100% offline), XMind ZIP, OPML XML
    let html_path = dir.path().join("map.html");
    let html_res = export_mindmap(
        &state,
        ExportMindmapRequest {
            course_id: Some(course_id.clone()),
            material_id: None,
            plan_id: None,
            format: MindmapFormat::MarkmapHtml,
            output_path: html_path.to_string_lossy().into_owned(),
            title: None,
        },
    )
    .unwrap();
    assert!(html_res.node_count >= 3);
    let html_body = std::fs::read_to_string(&html_path).unwrap();
    assert!(!html_body.contains("<script src=\"http"));
    assert!(!html_body.contains("https://cdn"));
    assert!(html_body.contains("ks-mindmap-data"));
    assert!(html_body.contains("Derivatives"));

    let xmind_path = dir.path().join("map.xmind");
    export_mindmap(
        &state,
        ExportMindmapRequest {
            course_id: Some(course_id.clone()),
            material_id: None,
            plan_id: None,
            format: MindmapFormat::Xmind,
            output_path: xmind_path.to_string_lossy().into_owned(),
            title: None,
        },
    )
    .unwrap();
    let xfile = std::fs::File::open(&xmind_path).unwrap();
    let mut zf = ZipArchive::new(xfile).unwrap();
    let mut content_str = String::new();
    zf.by_name("content.json")
        .unwrap()
        .read_to_string(&mut content_str)
        .unwrap();
    assert!(content_str.contains("rootTopic"));
    assert!(zf.by_name("metadata.json").is_ok());
    assert!(zf.by_name("manifest.json").is_ok());

    let opml_path = dir.path().join("map.opml");
    export_mindmap(
        &state,
        ExportMindmapRequest {
            course_id: Some(course_id),
            material_id: None,
            plan_id: None,
            format: MindmapFormat::Opml,
            output_path: opml_path.to_string_lossy().into_owned(),
            title: None,
        },
    )
    .unwrap();
    let opml_str = std::fs::read_to_string(&opml_path).unwrap();
    assert!(opml_str.contains("<opml version=\"2.0\">"));
    assert!(opml_str.contains("Limits"));
}

#[tokio::test]
async fn mistakes_classify_and_variant_work_on_course_and_cross_course_plan_scopes() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("ks.db");
    let mut conn = open_db(&db_path).unwrap();
    seed_builtin_skills(&conn).unwrap();
    let (c1_id, m1_id, _, kp1_id, _) = seed_course_with_kps_and_chunks(&conn);

    // Seed an extra material in c1 (NOT included in plan) to verify shared-course plan filtering
    let now = now_millis();
    let m_extra_id = "mat_calc_extra".to_string();
    let sec_extra_id = "sec_calc_extra".to_string();
    let kp_extra_id = "kp_calc_extra".to_string();
    conn.execute(
        "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
         VALUES (?1, ?2, 'pdf', 'CalcExtra.pdf', '/tmp/extra.pdf', 'sha_extra', 5, 'ready', ?3, ?3)",
        params![&m_extra_id, &c1_id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
         VALUES (?1, ?2, NULL, 0, 1, 'Extra Sec', 1, 5)",
        params![&sec_extra_id, &m_extra_id],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO knowledge_point (id, course_id, material_id, section_id, title, summary, difficulty, importance, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, 'Integrals', 'Antiderivatives', 3, 4, ?5, ?5)",
        params![&kp_extra_id, &c1_id, &m_extra_id, &sec_extra_id, now],
    )
    .unwrap();

    // Seed a second course c2 for cross-course study plan (course_id = None)
    let c2 = course_create(&conn, "Linear Algebra", None).unwrap();
    let m2_id = "mat_la_1".to_string();
    let sec2_id = "sec_la_1".to_string();
    let chunk2_id = "chunk_la_1".to_string();
    let kp2_id = "kp_eigen".to_string();
    conn.execute(
        "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
         VALUES (?1, ?2, 'pdf', 'LA.pdf', '/tmp/la.pdf', 'sha_la', 8, 'ready', ?3, ?3)",
        params![&m2_id, &c2.id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
         VALUES (?1, ?2, NULL, 0, 1, 'Eigenvalues', 1, 8)",
        params![&sec2_id, &m2_id],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO chunk (id, material_id, section_id, ord, text, page_start, page_end, token_count)
         VALUES (?1, ?2, ?3, 0, 'Ax = lambda x defines eigenvalues.', 2, 2, 12)",
        params![&chunk2_id, &m2_id, &sec2_id],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO knowledge_point (id, course_id, material_id, section_id, title, summary, difficulty, importance, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, 'Eigenvalues', 'Characteristic polynomial det(A - lambda I) = 0', 3, 5, ?5, ?5)",
        params![&kp2_id, &c2.id, &m2_id, &sec2_id, now],
    )
    .unwrap();

    let plan = plan_upsert(
        &mut conn,
        StudyPlanInput {
            id: None,
            title: "Cross-Course Finals".to_string(),
            goal: None,
            deadline: Some(now + 5 * 86_400_000),
            course_id: None,
            material_ids: vec![m1_id.clone(), m2_id.clone()],
        },
    )
    .unwrap();

    // Insert open mistakes without kp_id yet, plus an extra mistake tied to non-plan material
    conn.execute(
        "INSERT INTO mistake (id, course_id, kp_id, status, error_type, stem, created_at, updated_at)
         VALUES ('mis_c1', ?1, NULL, 'open', 'knowledge_gap', 'Find lim_{x->0} sin(x)/x', ?2, ?2)",
        params![&c1_id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO mistake (id, course_id, kp_id, status, error_type, stem, created_at, updated_at)
         VALUES ('mis_c2', ?1, NULL, 'open', 'knowledge_gap', 'Find eigenvalues of [[2,0],[0,3]]', ?2, ?2)",
        params![&c2.id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO mistake (id, course_id, kp_id, status, error_type, stem, created_at, updated_at)
         VALUES ('mis_extra', ?1, ?2, 'open', 'knowledge_gap', 'Evaluate integral of x dx', ?3, ?3)",
        params![&c1_id, &kp_extra_id, now],
    )
    .unwrap();

    // Shared-course plan filter excludes items explicitly tied to non-plan material kp_extra_id
    let plan_mistakes = mistakes_list(
        &conn,
        &MistakeListFilter {
            course_id: None,
            material_id: None,
            plan_id: Some(plan.id.clone()),
            kp_id: None,
            status: None,
            error_type: None,
        },
    )
    .unwrap();
    let plan_m_ids: Vec<&str> = plan_mistakes.iter().map(|m| m.id.as_str()).collect();
    assert!(plan_m_ids.contains(&"mis_c1"));
    assert!(plan_m_ids.contains(&"mis_c2"));
    assert!(!plan_m_ids.contains(&"mis_extra"));

    // Also verify shared-course plan filtering on review_due_cards and flashcards_list
    conn.execute(
        "INSERT INTO flashcard (id, course_id, kp_id, front, back, tags_json, created_at, updated_at)
         VALUES ('fc_in_plan', ?1, ?2, 'Limits front', 'Limits back', '[]', ?3, ?3),
                ('fc_course_lvl', ?1, NULL, 'Course front', 'Course back', '[]', ?3, ?3),
                ('fc_non_plan', ?1, ?4, 'Extra front', 'Extra back', '[]', ?3, ?3)",
        params![&c1_id, &kp1_id, now, &kp_extra_id],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO review_card (id, course_id, flashcard_id, kp_id, front, back, state, reps, lapses, stability, difficulty, due_at, created_at, updated_at)
         VALUES ('rc_in_plan', ?1, 'fc_in_plan', ?2, 'Limits front', 'Limits back', 'new', 0, 0, 0.0, 0.0, ?3, ?3, ?3),
                ('rc_course_lvl', ?1, 'fc_course_lvl', NULL, 'Course front', 'Course back', 'new', 0, 0, 0.0, 0.0, ?3, ?3, ?3),
                ('rc_non_plan', ?1, 'fc_non_plan', ?4, 'Extra front', 'Extra back', 'new', 0, 0, 0.0, 0.0, ?3, ?3, ?3)",
        params![&c1_id, &kp1_id, now, &kp_extra_id],
    )
    .unwrap();

    let plan_fcs = flashcards_list(&conn, None, Some(&plan.id)).unwrap();
    let plan_fc_ids: Vec<&str> = plan_fcs.iter().map(|f| f.id.as_str()).collect();
    assert!(plan_fc_ids.contains(&"fc_in_plan"));
    assert!(plan_fc_ids.contains(&"fc_course_lvl"));
    assert!(!plan_fc_ids.contains(&"fc_non_plan"));

    let plan_due = review_due_cards(&conn, None, Some(&plan.id), None, None).unwrap();
    let plan_rc_ids: Vec<&str> = plan_due.iter().map(|r| r.id.as_str()).collect();
    assert!(plan_rc_ids.contains(&"rc_in_plan"));
    assert!(plan_rc_ids.contains(&"rc_course_lvl"));
    assert!(!plan_rc_ids.contains(&"rc_non_plan"));

    let state = build_state_with_sidecar(
        conn,
        dir.path(),
        Arc::new(M3bMockSidecar),
    );

    let server = MockServer::start().await;
    configure_mock_main(&state, &server.uri(), false);

    // 1. ks.mistakes.classify on course scope ("AI Diagnose All")
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "choices": [{
                "message": {
                    "content": serde_json::json!({
                        "classifications": [{
                            "mistake_id": "mis_c1",
                            "error_type": "calculation_error",
                            "error_reason": "Substituted 0 directly instead of limit rule.",
                            "diagnosis": "Use standard trig limit sin(x)/x -> 1.",
                            "kp_id": kp1_id
                        }]
                    }).to_string()
                }
            }],
            "usage": { "prompt_tokens": 30, "completion_tokens": 25 }
        })))
        .mount(&server)
        .await;

    let course_cls = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.mistakes.classify".to_string(),
            scope_kind: "course".to_string(),
            scope_id: c1_id.clone(),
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
    assert_eq!(course_cls.status, TaskStatus::Completed);
    {
        let conn = state.db.lock().unwrap();
        let mv1 = mistake_get(&conn, "mis_c1").unwrap();
        assert_eq!(mv1.error_type, "calculation_error");
        assert_eq!(mv1.kp_id.as_deref(), Some(kp1_id.as_str()));
        assert!(
            matches!(mv1.status.as_str(), "open" | "reviewed"),
            "expected open or reviewed after classify, got {}",
            mv1.status
        );
        // Reset mis_c1 back to open/null kp_id to test cross-course plan classification next
        conn.execute(
            "UPDATE mistake SET status = 'open', kp_id = NULL, error_type = 'knowledge_gap' WHERE id = 'mis_c1'",
            [],
        )
        .unwrap();
    }

    // 2. ks.mistakes.classify on cross-course plan scope (course_id = None)
    server.reset().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "choices": [{
                "message": {
                    "content": serde_json::json!({
                        "classifications": [
                            {
                                "mistake_id": "mis_c1",
                                "error_type": "method_unknown",
                                "error_reason": "Missed trig limit identity.",
                                "diagnosis": "Apply sin(x)/x -> 1.",
                                "kp_id": kp1_id
                            },
                            {
                                "mistake_id": "mis_c2",
                                "error_type": "concept_unclear",
                                "error_reason": "Confused trace with eigenvalues.",
                                "diagnosis": "Solve det(A - lambda I) = 0.",
                                "kp_title": "Eigenvalues"
                            }
                        ]
                    }).to_string()
                }
            }],
            "usage": { "prompt_tokens": 40, "completion_tokens": 45 }
        })))
        .mount(&server)
        .await;

    let plan_cls = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.mistakes.classify".to_string(),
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
    assert_eq!(plan_cls.status, TaskStatus::Completed);
    {
        let conn = state.db.lock().unwrap();
        let mv1 = mistake_get(&conn, "mis_c1").unwrap();
        let mv2 = mistake_get(&conn, "mis_c2").unwrap();
        assert_eq!(mv1.kp_id.as_deref(), Some(kp1_id.as_str()));
        assert_eq!(mv1.error_type, "method_unknown");
        assert_eq!(mv2.kp_id.as_deref(), Some(kp2_id.as_str()));
        assert_eq!(mv2.error_type, "concept_unclear");
    }

    // 3. ks.mistakes.variant on course scope and cross-course plan scope
    server.reset().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "choices": [{
                "message": {
                    "content": serde_json::json!({
                        "questions": [{
                            "kp_id": kp2_id,
                            "kind": "short_answer",
                            "difficulty": "intermediate",
                            "stem": "Compute eigenvalues of diag(4, 5)",
                            "options": [],
                            "answer_key": "4 and 5",
                            "rubric": "1.0",
                            "explanation": "Diagonal entries are eigenvalues.",
                            "tags": ["variant"]
                        }]
                    }).to_string()
                }
            }],
            "usage": { "prompt_tokens": 35, "completion_tokens": 35 }
        })))
        .mount(&server)
        .await;

    let course_var = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.mistakes.variant".to_string(),
            scope_kind: "course".to_string(),
            scope_id: c1_id.clone(),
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
    assert_eq!(course_var.status, TaskStatus::Completed);

    let plan_var = run_skill_task_to_completion(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.mistakes.variant".to_string(),
            scope_kind: "plan".to_string(),
            scope_id: plan.id.clone(),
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
    assert_eq!(plan_var.status, TaskStatus::Completed);
    {
        let conn = state.db.lock().unwrap();
        let variant_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM question WHERE source = 'variant' AND deleted_at IS NULL",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(variant_count, 2);
    }
}

#[test]
fn scheduler_edge_cases_and_completed_preservation() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("ks.db");
    let mut conn = open_db(&db_path).unwrap();
    let (course_id, mat_id, _, kp1_id, kp2_id) = seed_course_with_kps_and_chunks(&conn);

    let now = now_millis();
    let today_date = chrono::DateTime::<chrono::Utc>::from_timestamp_millis(now)
        .unwrap()
        .with_timezone(&chrono::Local)
        .date_naive();
    let today_ymd = today_date.format("%Y-%m-%d").to_string();
    let yesterday_ymd = (today_date - chrono::Duration::days(1))
        .format("%Y-%m-%d")
        .to_string();

    // 1. Past deadline compresses all tasks into 1 day (today)
    let past_plan = plan_upsert(
        &mut conn,
        StudyPlanInput {
            id: None,
            title: "Overdue Sprint".to_string(),
            goal: None,
            deadline: Some(now - 5 * 86_400_000),
            course_id: Some(course_id.clone()),
            material_ids: vec![mat_id.clone()],
        },
    )
    .unwrap();
    let past_tasks = plan_generate_schedule(&mut conn, &past_plan.id).unwrap();
    assert!(!past_tasks.is_empty());
    let past_dates: std::collections::HashSet<&str> =
        past_tasks.iter().map(|t| t.scheduled_date.as_str()).collect();
    assert_eq!(past_dates.len(), 1);
    assert!(past_dates.contains(today_ymd.as_str()));

    // 2. Missing deadline defaults to 7 days and regeneration preserves completed=1 without duplicating
    let no_dl_plan = plan_upsert(
        &mut conn,
        StudyPlanInput {
            id: None,
            title: "No Deadline Plan".to_string(),
            goal: None,
            deadline: None,
            course_id: Some(course_id),
            material_ids: vec![mat_id],
        },
    )
    .unwrap();
    let initial = plan_generate_schedule(&mut conn, &no_dl_plan.id).unwrap();
    assert!(initial.len() >= 6);
    let unique_dates: std::collections::HashSet<&str> =
        initial.iter().map(|t| t.scheduled_date.as_str()).collect();
    assert!(unique_dates.len() > 1 && unique_dates.len() <= 7);

    // Complete one KP task and regenerate schedule
    let target_task = initial
        .iter()
        .find(|t| t.kp_id.as_deref() == Some(kp1_id.as_str()))
        .unwrap()
        .clone();
    plan_daily_task_update_status(&conn, &target_task.id, true).unwrap();

    let regenerated = plan_generate_schedule(&mut conn, &no_dl_plan.id).unwrap();
    assert_eq!(regenerated.len(), initial.len());
    let matching: Vec<_> = regenerated
        .iter()
        .filter(|t| t.kp_id == target_task.kp_id && t.stage == target_task.stage)
        .collect();
    assert_eq!(matching.len(), 1);
    assert!(matching[0].completed);
    assert_eq!(matching[0].id, target_task.id);

    // Also test fallback (no KPs) plan regeneration preserves completed=1 without duplicating
    let empty_course = course_create(&conn, "Empty KPs", None).unwrap();
    let fallback_plan = plan_upsert(
        &mut conn,
        StudyPlanInput {
            id: None,
            title: "Fallback Plan".to_string(),
            goal: None,
            deadline: None,
            course_id: Some(empty_course.id),
            material_ids: vec![],
        },
    )
    .unwrap();
    let fb_initial = plan_generate_schedule(&mut conn, &fallback_plan.id).unwrap();
    assert_eq!(fb_initial.len(), 5);
    plan_daily_task_update_status(&conn, &fb_initial[0].id, true).unwrap();
    let fb_regen = plan_generate_schedule(&mut conn, &fallback_plan.id).unwrap();
    assert_eq!(fb_regen.len(), 5);
    assert_eq!(
        fb_regen
            .iter()
            .filter(|t| t.title == fb_initial[0].title && t.stage == fb_initial[0].stage)
            .count(),
        1
    );

    // 3. home_today_tasks includes overdue pending tasks and excludes past completed tasks
    conn.execute(
        "INSERT INTO plan_daily_task (id, plan_id, course_id, kp_id, stage, title, scheduled_date, ord, completed, created_at, updated_at)
         VALUES ('overdue_open', ?1, NULL, ?2, 'practice', 'Overdue Open Task', ?3, 0, 0, ?4, ?4),
                ('overdue_done', ?1, NULL, ?2, 'preview', 'Past Done Task', ?3, 1, 1, ?4, ?4)",
        params![&no_dl_plan.id, &kp2_id, &yesterday_ymd, now],
    )
    .unwrap();
    let home = home_today_tasks(&conn, Some(&today_ymd)).unwrap();
    assert!(home.iter().any(|t| t.id == "overdue_open"));
    assert!(!home.iter().any(|t| t.id == "overdue_done"));
}

#[test]
fn fsrs_review_log_transitions_and_subday_hard_scheduling() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("ks.db");
    let mut conn = open_db(&db_path).unwrap();
    let (course_id, _, _, kp1_id, kp2_id) = seed_course_with_kps_and_chunks(&conn);
    let now = now_millis();

    conn.execute(
        "INSERT INTO review_card (id, course_id, flashcard_id, kp_id, front, back, state, reps, lapses, stability, difficulty, due_at, last_review_at, created_at, updated_at)
         VALUES ('rc_subday', ?1, NULL, ?2, 'Q1', 'A1', 'new', 0, 0, 0.0, 0.0, ?3, NULL, ?3, ?3),
                ('rc_grad', ?1, NULL, ?4, 'Q2', 'A2', 'learning', 1, 0, 1.0, 5.0, ?3, ?5, ?3, ?3)",
        params![&course_id, &kp1_id, now, &kp2_id, now - 2 * 86_400_000],
    )
    .unwrap();

    // 1. Invalid ratings rejected
    let err0 = review_submit_rating(&mut conn, "rc_subday", 0).unwrap_err();
    assert_eq!(err0.code, "invalid_input");
    let err5 = review_submit_rating(&mut conn, "rc_subday", 5).unwrap_err();
    assert_eq!(err5.code, "invalid_input");

    // 2. Rating 2 (Hard) on new card with scheduled_days < 1.0 schedules sub-day (< 86_400_000 ms)
    let r_hard_new = review_submit_rating(&mut conn, "rc_subday", 2).unwrap();
    assert!(r_hard_new.scheduled_days < 1.0);
    let reviewed_at_1 = r_hard_new.card.last_review_at.unwrap();
    let delta_ms = r_hard_new.next_due_at - reviewed_at_1;
    assert!((600_000..86_400_000).contains(&delta_ms));
    assert_eq!(r_hard_new.state_before, "new");
    assert_eq!(r_hard_new.state_after, "learning");

    // Verify review_log row persisted
    let (log_rating, log_before, log_after, log_sched): (i32, String, String, f64) = conn
        .query_row(
            "SELECT rating, state_before, state_after, scheduled_days FROM review_log WHERE id = ?1",
            [&r_hard_new.log_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap();
    assert_eq!(log_rating, 2);
    assert_eq!(log_before, "new");
    assert_eq!(log_after, "learning");
    assert!((log_sched - r_hard_new.scheduled_days).abs() < 1e-6);

    // 3. Rating 2 (Hard) with scheduled_days >= 1.0 transitions to "review"
    let r_hard_grad = review_submit_rating(&mut conn, "rc_grad", 2).unwrap();
    assert!(r_hard_grad.scheduled_days >= 1.0);
    assert_eq!(r_hard_grad.state_before, "learning");
    assert_eq!(r_hard_grad.state_after, "review");

    // 4. Subsequent review (reps > 0) with rating 1 (Again) increments lapses & transitions to "relearning"
    let r_again = review_submit_rating(&mut conn, "rc_grad", 1).unwrap();
    assert_eq!(r_again.card.reps, 3);
    assert_eq!(r_again.card.lapses, 1);
    assert_eq!(r_again.state_before, "review");
    assert_eq!(r_again.state_after, "relearning");
}

#[tokio::test]
async fn photo_ocr_vision_fallbacks_confinement_and_whitespace_export() {
    let dir = tempdir().unwrap();
    let space_data_dir = dir.path().join("dir with spaces");
    std::fs::create_dir_all(&space_data_dir).unwrap();
    let db_path = dir.path().join("ks.db");
    let conn = open_db(&db_path).unwrap();
    seed_builtin_skills(&conn).unwrap();
    let (course_id, _, _, _, kp2_id) = seed_course_with_kps_and_chunks(&conn);

    const VALID_1X1_PNG: &[u8] = &[
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90,
        0x77, 0x53, 0xde, 0x00, 0x00, 0x00, 0x0c, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0xf8,
        0xcf, 0xc0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0xc9, 0xfe, 0x92, 0xef, 0x00, 0x00, 0x00,
        0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];
    let corrupt_img_path = space_data_dir.join("photo sample.png");
    std::fs::write(&corrupt_img_path, b"\x89PNG\r\n\x1a\ntruncated-corrupt-idat").unwrap();

    // 1. OCR decode fails + notes fallback succeeds with ocr_failed_fallback
    let state_fail_ocr =
        build_state_with_sidecar(conn, &space_data_dir, Arc::new(M3bMockSidecar));
    let res_notes = mistake_create_from_image(
        &state_fail_ocr,
        MistakeCreateFromImageRequest {
            course_id: course_id.clone(),
            image_path: corrupt_img_path.to_string_lossy().into_owned(),
            kp_id: Some(kp2_id.clone()),
            notes: Some("Handwritten fallback note".to_string()),
        },
    )
    .await
    .unwrap();
    assert!(res_notes.warnings.contains(&"ocr_failed_fallback".to_string()));
    assert_eq!(res_notes.mistake.stem, "Handwritten fallback note");

    // 2. OCR decode fails + empty notes => ocr_failed AND cleans up copied image file
    let before_count = std::fs::read_dir(space_data_dir.join("mistakes"))
        .unwrap()
        .count();
    let err_ocr = mistake_create_from_image(
        &state_fail_ocr,
        MistakeCreateFromImageRequest {
            course_id: course_id.clone(),
            image_path: corrupt_img_path.to_string_lossy().into_owned(),
            kp_id: None,
            notes: Some("   ".to_string()),
        },
    )
    .await
    .unwrap_err();
    assert_eq!(err_ocr.code, "ocr_failed");
    let after_count = std::fs::read_dir(space_data_dir.join("mistakes"))
        .unwrap()
        .count();
    assert_eq!(after_count, before_count);

    // 3. Vision HTTP 500 fallback => vision_failed_ocr_only with real OS Native OCR stem
    let real_ocr_fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../sidecar/tests/fixtures/ocr_sample.png");
    let valid_ocr_img = space_data_dir.join("real ocr sample.png");
    std::fs::copy(&real_ocr_fixture, &valid_ocr_img).unwrap();
    let _ = VALID_1X1_PNG;

    let conn2 = open_db(&dir.path().join("ks2.db")).unwrap();
    seed_builtin_skills(&conn2).unwrap();
    let (course2_id, _, _, _, _) = seed_course_with_kps_and_chunks(&conn2);
    let state_vision_500 =
        build_state_with_sidecar(conn2, &space_data_dir, Arc::new(M3bMockSidecar));
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&server)
        .await;
    configure_mock_main(&state_vision_500, &server.uri(), true);

    let res_v500 = mistake_create_from_image(
        &state_vision_500,
        MistakeCreateFromImageRequest {
            course_id: course2_id.clone(),
            image_path: valid_ocr_img.to_string_lossy().into_owned(),
            kp_id: None,
            notes: None,
        },
    )
    .await
    .unwrap();
    assert!(!res_v500.vision_used);
    assert_eq!(res_v500.warnings, vec!["vision_failed_ocr_only".to_string()]);
    assert!(
        res_v500.mistake.stem.to_ascii_uppercase().contains("KNOWSTAR")
            || res_v500.mistake.stem.to_ascii_uppercase().contains("OCR")
            || res_v500.mistake.stem.contains("机器学习"),
        "Expected OS Native OCR stem to survive Vision 500, got: {:?}",
        res_v500.mistake.stem
    );

    // 4. mistake_read_image rejects path outside <data_dir>/mistakes
    let outside_img = dir.path().join("outside_secret.png");
    std::fs::write(&outside_img, b"secret").unwrap();
    {
        let conn2 = state_vision_500.db.lock().unwrap();
        let now = now_millis();
        conn2
            .execute(
                "INSERT INTO mistake (id, course_id, status, error_type, source_image_path, stem, created_at, updated_at)
                 VALUES ('mis_traversal', ?1, 'open', 'knowledge_gap', ?2, 'Traversal test', ?3, ?3)",
                params![&course2_id, outside_img.to_string_lossy().as_ref(), now],
            )
            .unwrap();
        let trav_err = mistake_read_image(&conn2, &space_data_dir, "mis_traversal").unwrap_err();
        assert_eq!(trav_err.code, "invalid_input");
    }

    // 5. mistake_export (MarkdownZip) bundles attached photo from data_dir containing spaces
    let zip_out = dir.path().join("mistakes_with_photo.zip");
    let zip_res = mistake_export(
        &state_vision_500,
        MistakeExportRequest {
            course_id: Some(course2_id),
            plan_id: None,
            status: None,
            error_type: None,
            mistake_ids: Some(vec![res_v500.mistake.id.clone()]),
            format: ExportFormat::MarkdownZip,
            output_path: zip_out.to_string_lossy().into_owned(),
            include_citations: false,
            title: Some("Photo Notebook".to_string()),
        },
    )
    .await
    .unwrap();
    assert!(zip_res.warnings.is_empty());
    assert!(zip_res.bytes_written > 0);
    let zfile = std::fs::File::open(&zip_out).unwrap();
    let mut za = ZipArchive::new(zfile).unwrap();
    let names: Vec<String> = (0..za.len())
        .map(|i| za.by_index(i).unwrap().name().unwrap().to_string())
        .collect();
    assert!(names.iter().any(|n| n == "mistakes_with_photo.md"));
    assert!(names.iter().any(|n| n.starts_with("assets/1_") && n.ends_with(".png")));
    let mut md_in_zip = String::new();
    za.by_name("mistakes_with_photo.md")
        .unwrap()
        .read_to_string(&mut md_in_zip)
        .unwrap();
    assert!(md_in_zip.contains("assets/1_"));
}
