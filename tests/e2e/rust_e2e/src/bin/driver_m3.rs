use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use knowstar_lib::export::anki::{AnkiExportFormat, ExportAnkiRequest, export_anki};
use knowstar_lib::export::mindmap::{ExportMindmapRequest, MindmapFormat, export_mindmap};
use knowstar_lib::learning::{
    AttemptAppealRequest, MistakeCreateFromImageRequest, MistakeListFilter, QuestionSubmitRequest,
    attempt_appeal, home_today_tasks, knowledge_graph_get, mistake_create_from_image,
    mistakes_list, plan_generate_schedule, question_submit_attempt, questions_list,
    review_due_cards, review_submit_rating,
};
use knowstar_lib::llm::ModelCaps;
use knowstar_lib::materials::import::import_material;
use knowstar_lib::materials::{StudyPlanInput, course_create, plan_upsert};
use knowstar_lib::providers::{
    ProviderInput, ProviderKind, save_fetched_models, set_model_caps, upsert_provider,
};
use knowstar_lib::settings::{AppSettings, ModelRef, ModelRole, Theme, set_settings};
use knowstar_lib::skills::seed_builtin_skills;
use knowstar_lib::state::AppState;
use knowstar_lib::tasks::{
    RunSkillRequest, artifact_get, artifacts_list, knowledge_points_list, noop_emitter,
    run_skill_task_to_completion,
};
use rusqlite::params;
use uuid::Uuid;
use wiremock::matchers::{body_string_contains, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::{BridgePatch, fixture_str};

fn openai_chat_json(content: &str) -> serde_json::Value {
    serde_json::json!({
        "id": "chatcmpl-driver-m3",
        "object": "chat.completion",
        "choices": [{
            "index": 0,
            "message": { "role": "assistant", "content": content },
            "finish_reason": "stop"
        }],
        "usage": { "prompt_tokens": 120, "completion_tokens": 60, "total_tokens": 180 }
    })
}

async fn setup_mock_llm_for_driver(state: &Arc<AppState>) -> MockServer {
    let server = MockServer::start().await;
    let mut conn = state.db.lock().unwrap();
    seed_builtin_skills(&conn).unwrap();
    let prov = upsert_provider(
        &conn,
        state.secrets.as_ref(),
        ProviderInput {
            id: None,
            name: "DriverM3Mock".to_string(),
            kind: ProviderKind::OpenaiCompatible,
            base_url: server.uri(),
            api_key: Some("sk-driver-m3".to_string()),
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
    server
}

fn future_ms(days: i64) -> i64 {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    now + days * 86_400_000
}

fn populate_m3_patch(
    state: &Arc<AppState>,
    course_id: &str,
    attempts: Vec<serde_json::Value>,
    patch: &mut BridgePatch,
) -> Result<(), String> {
    let conn = state.db.lock().map_err(|_| "db lock poisoned".to_string())?;
    let kps = knowledge_points_list(&conn, Some(course_id), None).map_err(|e| e.to_string())?;
    let arts = artifacts_list(&conn, Some(course_id), None, None, None).map_err(|e| e.to_string())?;
    let mut art_vals = Vec::with_capacity(arts.len());
    let mut resolved_map: HashMap<String, serde_json::Value> = HashMap::new();
    for s in arts {
        let det = artifact_get(&conn, &s.id).map_err(|e| e.to_string())?;
        for (cid, rc) in &det.citations {
            resolved_map.insert(cid.clone(), serde_json::to_value(rc).unwrap());
        }
        let mut val = serde_json::to_value(&det).unwrap();
        if let Some(obj) = val.as_object_mut() {
            // Expose top-level `stage` alongside full `ArtifactDetail` for Python bridge checks.
            obj.insert(
                "stage".to_string(),
                serde_json::Value::String(det.summary.stage.clone()),
            );
        }
        art_vals.push(val);
    }
    let qs = questions_list(&conn, Some(course_id), None, None).map_err(|e| e.to_string())?;
    let ms = mistakes_list(
        &conn,
        &MistakeListFilter {
            course_id: Some(course_id.to_string()),
            ..Default::default()
        },
    )
    .map_err(|e| e.to_string())?;
    let rcs = review_due_cards(&conn, Some(course_id), None, Some(50), None)
        .map_err(|e| e.to_string())?;
    let kg = knowledge_graph_get(&conn, course_id).map_err(|e| e.to_string())?;
    let today = home_today_tasks(&conn, None).map_err(|e| e.to_string())?;

    patch.knowledge_points = Some(
        kps.into_iter()
            .map(|v| serde_json::to_value(v).unwrap())
            .collect(),
    );
    patch.artifacts = Some(art_vals);
    patch.resolved_chunks = Some(resolved_map);
    patch.questions = Some(
        qs.into_iter()
            .map(|v| serde_json::to_value(v).unwrap())
            .collect(),
    );
    patch.attempts = Some(attempts);
    patch.mistakes = Some(
        ms.into_iter()
            .map(|v| serde_json::to_value(v).unwrap())
            .collect(),
    );
    patch.review_cards = Some(
        rcs.into_iter()
            .map(|v| serde_json::to_value(v).unwrap())
            .collect(),
    );
    patch.knowledge_graph = Some(serde_json::to_value(kg).unwrap());
    patch.today_tasks = Some(
        today
            .into_iter()
            .map(|v| serde_json::to_value(v).unwrap())
            .collect(),
    );
    Ok(())
}

pub(crate) async fn run_scenario(
    scenario: &str,
    state: &Arc<AppState>,
    fixtures: &HashMap<String, PathBuf>,
    patch: &mut BridgePatch,
) -> Result<bool, String> {
    match scenario {
        "T3-M3-01" => {
            let server = setup_mock_llm_for_driver(state).await;
            let pdf = fixture_str(fixtures, "calculus_pdf")?;
            let course = course_create(&state.db.lock().unwrap(), "Calculus Preview", None)
                .map_err(|e| e.to_string())?;
            let _mat = import_material(state, pdf, Some(course.id.clone()), Some(false), |_| {})
                .await
                .map_err(|e| e.to_string())?;

            let kp_payload = serde_json::json!({
                "knowledgePoints": [
                    { "title": "Taylor Series", "summary": "Polynomial approximation near x_0", "prerequisites": [] },
                    { "title": "Lagrange Remainder", "summary": "Error bound of Taylor polynomial", "prerequisites": ["Taylor Series"] }
                ]
            })
            .to_string();
            let guide_md = "# Preview Guide: Taylor Series\n\nFocus on polynomial approximations.";
            let quiz_payload = serde_json::json!({
                "questions": [
                    { "kind": "mcq", "difficulty": "basic", "stem": "First-order Taylor term at 0?", "options": ["f(0)+f'(0)x", "f(0)"], "answer_key": "f(0)+f'(0)x" },
                    { "kind": "tf", "difficulty": "basic", "stem": "Taylor polynomials approximate smooth functions locally?", "options": ["True", "False"], "answer_key": "True" }
                ]
            })
            .to_string();

            Mock::given(method("POST"))
                .and(path("/chat/completions"))
                .and(body_string_contains("You are KnowStar's knowledge-graph"))
                .respond_with(ResponseTemplate::new(200).set_body_json(openai_chat_json(&kp_payload)))
                .mount(&server)
                .await;
            Mock::given(method("POST"))
                .and(path("/chat/completions"))
                .respond_with(ResponseTemplate::new(200).set_body_json(openai_chat_json(guide_md)))
                .up_to_n_times(1)
                .mount(&server)
                .await;
            Mock::given(method("POST"))
                .and(path("/chat/completions"))
                .respond_with(ResponseTemplate::new(200).set_body_json(openai_chat_json(&quiz_payload)))
                .mount(&server)
                .await;

            for skill_id in [
                "ks.learn.extract-kp",
                "ks.preview.guide",
                "ks.preview.diagnostic-quiz",
            ] {
                run_skill_task_to_completion(
                    Arc::clone(state),
                    RunSkillRequest {
                        skill_id: skill_id.to_string(),
                        scope_kind: "course".to_string(),
                        scope_id: course.id.clone(),
                        section_ids: None,
                        detail: None,
                        out_lang: Some("en-US".to_string()),
                        custom_prompt: None,
                        title: None,
                    },
                    noop_emitter(),
                )
                .await
                .map_err(|e| e.to_string())?;
            }
            populate_m3_patch(state, &course.id, vec![], patch)?;
            Ok(true)
        }
        "T3-M3-03" => {
            let server = setup_mock_llm_for_driver(state).await;
            let course = course_create(&state.db.lock().unwrap(), "Practice -> Mistakes", None)
                .map_err(|e| e.to_string())?;
            let q_id = Uuid::now_v7().to_string();
            let now = future_ms(0);
            {
                let conn = state.db.lock().unwrap();
                conn.execute(
                    "INSERT INTO question (id, course_id, kind, difficulty, stem, options_json, answer_key, created_at, updated_at)
                     VALUES (?1, ?2, 'mcq', 'basic', 'Derivative of sin(2x)?', '[\"2cos(2x)\",\"cos(2x)\"]', '2cos(2x)', ?3, ?3)",
                    params![q_id, course.id, now],
                )
                .map_err(|e| e.to_string())?;
            }
            let att = question_submit_attempt(
                state,
                QuestionSubmitRequest {
                    question_id: q_id,
                    answer_json: serde_json::json!("cos(2x)").to_string(),
                },
            )
            .await
            .map_err(|e| e.to_string())?;
            let mistake_id = mistakes_list(
                &state.db.lock().unwrap(),
                &MistakeListFilter {
                    course_id: Some(course.id.clone()),
                    status: Some("open".to_string()),
                    ..Default::default()
                },
            )
            .map_err(|e| e.to_string())?[0]
                .id
                .clone();

            let classify_json = serde_json::json!({
                "error_type": "method_unknown",
                "error_reason": "chain_rule_factor_omitted",
                "diagnosis": "Omitted inner derivative factor 2."
            })
            .to_string();
            Mock::given(method("POST"))
                .and(path("/chat/completions"))
                .respond_with(ResponseTemplate::new(200).set_body_json(openai_chat_json(&classify_json)))
                .mount(&server)
                .await;
            run_skill_task_to_completion(
                Arc::clone(state),
                RunSkillRequest {
                    skill_id: "ks.mistakes.classify".to_string(),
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
            .map_err(|e| e.to_string())?;

            populate_m3_patch(
                state,
                &course.id,
                vec![serde_json::to_value(att).unwrap()],
                patch,
            )?;
            Ok(true)
        }
        "T3-M3-05" => {
            let server = setup_mock_llm_for_driver(state).await;
            let photo = fixture_str(fixtures, "mistake_photo_png")?;
            let course = course_create(&state.db.lock().unwrap(), "Photo OCR -> Graph", None)
                .map_err(|e| e.to_string())?;
            let kp_id = Uuid::now_v7().to_string();
            let now = future_ms(0);
            {
                let conn = state.db.lock().unwrap();
                conn.execute(
                    "INSERT INTO knowledge_point (id, course_id, title, summary, created_at, updated_at)
                     VALUES (?1, ?2, 'Linear Equations', 'Solving ax + b = c', ?3, ?3)",
                    params![kp_id, course.id, now],
                )
                .map_err(|e| e.to_string())?;
            }
            let created = mistake_create_from_image(
                state,
                MistakeCreateFromImageRequest {
                    course_id: course.id.clone(),
                    kp_id: Some(kp_id.clone()),
                    image_path: photo,
                    notes: Some("arithmetic_error".to_string()),
                },
            )
            .await
            .map_err(|e| e.to_string())?;

            let variant_json = serde_json::json!({
                "questions": [{
                    "kp_id": kp_id,
                    "kind": "mcq",
                    "difficulty": "basic",
                    "stem": "Solve 3x + 4 = 19",
                    "options": ["x = 5", "x = 4"],
                    "answer_key": "x = 5"
                }]
            })
            .to_string();
            Mock::given(method("POST"))
                .and(path("/chat/completions"))
                .respond_with(ResponseTemplate::new(200).set_body_json(openai_chat_json(&variant_json)))
                .mount(&server)
                .await;
            run_skill_task_to_completion(
                Arc::clone(state),
                RunSkillRequest {
                    skill_id: "ks.mistakes.variant".to_string(),
                    scope_kind: "mistake".to_string(),
                    scope_id: created.mistake.id,
                    section_ids: None,
                    detail: None,
                    out_lang: None,
                    custom_prompt: None,
                    title: None,
                },
                noop_emitter(),
            )
            .await
            .map_err(|e| e.to_string())?;

            populate_m3_patch(state, &course.id, vec![], patch)?;
            Ok(true)
        }
        "T3-M3-08" => {
            let course = course_create(&state.db.lock().unwrap(), "Schedule & Review", None)
                .map_err(|e| e.to_string())?;
            let now = future_ms(0);
            {
                let mut conn = state.db.lock().unwrap();
                let kp_id = Uuid::now_v7().to_string();
                conn.execute(
                    "INSERT INTO knowledge_point (id, course_id, title, summary, created_at, updated_at)
                     VALUES (?1, ?2, 'Taylor Expansion', 'Power series expansion', ?3, ?3)",
                    params![kp_id, course.id, now],
                )
                .map_err(|e| e.to_string())?;
                conn.execute(
                    "INSERT INTO review_card (id, course_id, kp_id, front, back, state, reps, stability, difficulty, due_at, created_at, updated_at)
                     VALUES (?1, ?2, ?3, 'Taylor series center a=0 name', 'Maclaurin series', 'new', 0, 2.0, 5.0, ?4, ?4, ?4)",
                    params![Uuid::now_v7().to_string(), course.id, kp_id, now - 1_000],
                )
                .map_err(|e| e.to_string())?;
                let plan = plan_upsert(
                    &mut conn,
                    StudyPlanInput {
                        id: None,
                        title: "Daily Review Plan".to_string(),
                        goal: Some("Stay on schedule".to_string()),
                        deadline: Some(future_ms(5)),
                        course_id: Some(course.id.clone()),
                        material_ids: vec![],
                    },
                )
                .map_err(|e| e.to_string())?;
                plan_generate_schedule(&mut conn, &plan.id).map_err(|e| e.to_string())?;
            }
            populate_m3_patch(state, &course.id, vec![], patch)?;
            Ok(true)
        }
        "T4-M3-05" => {
            let server = setup_mock_llm_for_driver(state).await;
            let pdf = fixture_str(fixtures, "textbook_200p_pdf")?;
            let course = course_create(&state.db.lock().unwrap(), "200p Textbook 5-Stage", None)
                .map_err(|e| e.to_string())?;
            let mat = import_material(state, pdf, Some(course.id.clone()), Some(false), |_| {})
                .await
                .map_err(|e| e.to_string())?;

            let kp_payload = serde_json::json!({
                "knowledgePoints": [
                    { "title": "Limits and Continuity", "summary": "Chapter 1 core concepts", "prerequisites": [] },
                    { "title": "Numerical Optimization", "summary": "Chapter 10 gradient descent", "prerequisites": ["Limits and Continuity"] }
                ]
            })
            .to_string();
            let preview_md = "# Preview Guide\n\nChapter 1 through Chapter 10 overview.";
            let lecture_md = "# Lecture Notes\n\nDetailed study notes for Limits and Optimization.";
            let quiz_json = serde_json::json!({
                "questions": [
                    { "kind": "mcq", "difficulty": "basic", "stem": "KS_TB200_Q1 Continuity implies?", "options": ["Limit equals value", "Discontinuous"], "answer_key": "Limit equals value" },
                    { "kind": "short_answer", "difficulty": "challenge", "stem": "Derive gradient descent convergence condition.", "options": [], "answer_key": "eta < 2/L", "rubric": "L-smoothness descent lemma" }
                ]
            })
            .to_string();
            let prac_json = serde_json::json!({
                "questions": [
                    { "kind": "mcq", "difficulty": "intermediate", "stem": "Secant vs Newton convergence order?", "options": ["1.618 vs 2", "1 vs 1"], "answer_key": "1.618 vs 2" }
                ]
            })
            .to_string();
            let initial_grade = serde_json::json!({ "is_correct": false, "score": 0.4, "feedback": "Missing Lipschitz constant L" }).to_string();
            let appeal_grade = serde_json::json!({ "is_correct": true, "score": 1.0, "feedback": "Appeal accepted" }).to_string();
            let cards_json = serde_json::json!({
                "flashcards": [
                    { "front": "Gradient descent step bound", "back": "eta < 2/L", "tags": ["optimization"] }
                ]
            })
            .to_string();

            // Match multi-batch extract-kp and 10-chapter parallel lecture-notes by system prompt header
            // so concurrent map steps never exhaust or misroute sequential M3 mocks.
            Mock::given(method("POST"))
                .and(path("/chat/completions"))
                .and(body_string_contains("You are KnowStar's knowledge-graph"))
                .respond_with(ResponseTemplate::new(200).set_body_json(openai_chat_json(&kp_payload)))
                .mount(&server)
                .await;
            Mock::given(method("POST"))
                .and(path("/chat/completions"))
                .and(body_string_contains("You are KnowStar's expert lecture-notes author"))
                .respond_with(ResponseTemplate::new(200).set_body_json(openai_chat_json(lecture_md)))
                .mount(&server)
                .await;

            for body in [
                preview_md.to_string(),
                quiz_json,
                prac_json,
                initial_grade,
                appeal_grade,
                cards_json,
            ] {
                Mock::given(method("POST"))
                    .and(path("/chat/completions"))
                    .respond_with(ResponseTemplate::new(200).set_body_json(openai_chat_json(&body)))
                    .up_to_n_times(1)
                    .mount(&server)
                    .await;
            }

            for skill_id in [
                "ks.learn.extract-kp",
                "ks.preview.guide",
                "ks.preview.diagnostic-quiz",
                "ks.learn.lecture-notes",
                "ks.practice.generate",
            ] {
                run_skill_task_to_completion(
                    Arc::clone(state),
                    RunSkillRequest {
                        skill_id: skill_id.to_string(),
                        scope_kind: "material".to_string(),
                        scope_id: mat.id.clone(),
                        section_ids: None,
                        detail: None,
                        out_lang: Some("en-US".to_string()),
                        custom_prompt: None,
                        title: None,
                    },
                    noop_emitter(),
                )
                .await
                .map_err(|e| e.to_string())?;
            }

            let qs = questions_list(&state.db.lock().unwrap(), Some(&course.id), None, None)
                .map_err(|e| e.to_string())?;
            let mcq = qs.iter().find(|q| q.kind == "mcq").unwrap().clone();
            let subj = qs.iter().find(|q| q.kind == "short_answer").unwrap().clone();

            let att1 = question_submit_attempt(
                state,
                QuestionSubmitRequest {
                    question_id: mcq.id,
                    answer_json: serde_json::json!("Discontinuous").to_string(),
                },
            )
            .await
            .map_err(|e| e.to_string())?;
            let att2 = question_submit_attempt(
                state,
                QuestionSubmitRequest {
                    question_id: subj.id,
                    answer_json: serde_json::json!("Descent lemma with step eta < 2/L").to_string(),
                },
            )
            .await
            .map_err(|e| e.to_string())?;
            let att2_appealed = attempt_appeal(
                state,
                AttemptAppealRequest {
                    attempt_id: att2.id,
                    reason: "L-smoothness is implicit in the descent lemma cited.".to_string(),
                },
            )
            .await
            .map_err(|e| e.to_string())?;

            run_skill_task_to_completion(
                Arc::clone(state),
                RunSkillRequest {
                    skill_id: "ks.review.flashcards".to_string(),
                    scope_kind: "course".to_string(),
                    scope_id: course.id.clone(),
                    section_ids: None,
                    detail: None,
                    out_lang: None,
                    custom_prompt: None,
                    title: None,
                },
                noop_emitter(),
            )
            .await
            .map_err(|e| e.to_string())?;

            {
                let mut conn = state.db.lock().unwrap();
                let plan = plan_upsert(
                    &mut conn,
                    StudyPlanInput {
                        id: None,
                        title: "200p Textbook Finals Plan".to_string(),
                        goal: Some("Finish 5 stages".to_string()),
                        deadline: Some(future_ms(14)),
                        course_id: Some(course.id.clone()),
                        material_ids: vec![mat.id],
                    },
                )
                .map_err(|e| e.to_string())?;
                plan_generate_schedule(&mut conn, &plan.id).map_err(|e| e.to_string())?;
            }

            populate_m3_patch(
                state,
                &course.id,
                vec![
                    serde_json::to_value(att1).unwrap(),
                    serde_json::to_value(att2_appealed).unwrap(),
                ],
                patch,
            )?;
            Ok(true)
        }
        "T4-M3-06" => {
            let server = setup_mock_llm_for_driver(state).await;
            let exam_pdf = fixture_str(fixtures, "sample_exam_pdf")?;
            let course = course_create(&state.db.lock().unwrap(), "Exam Import Remediation", None)
                .map_err(|e| e.to_string())?;
            let mat = import_material(state, exam_pdf, Some(course.id.clone()), Some(false), |_| {})
                .await
                .map_err(|e| e.to_string())?;

            let parsed_exam = serde_json::json!({
                "questions": [
                    { "kind": "mcq", "difficulty": "basic", "stem": "KS_EXAM_OBJ_Q1 derivative of sin(2x)", "options": ["2cos(2x)", "cos(2x)"], "answer_key": "2cos(2x)" },
                    { "kind": "mcq", "difficulty": "basic", "stem": "KS_EXAM_OBJ_Q2 eigenvalues of diag(3,5)", "options": ["3, 5", "1, 1"], "answer_key": "3, 5" },
                    { "kind": "tf", "difficulty": "basic", "stem": "KS_EXAM_OBJ_Q3 continuous implies Riemann integrable", "options": ["True", "False"], "answer_key": "True" },
                    { "kind": "calculation", "difficulty": "challenge", "stem": "KS_EXAM_SUBJ_Q4 eigenvalues of [[4,1],[2,3]]", "options": [], "answer_key": "5 and 2", "rubric": "det(A-lambda I)=0" },
                    { "kind": "short_answer", "difficulty": "intermediate", "stem": "KS_EXAM_SUBJ_Q5 gradient descent step eta < 2/L", "options": [], "answer_key": "eta < 2/L", "rubric": "Descent lemma" }
                ]
            })
            .to_string();
            let subj_fail = serde_json::json!({ "is_correct": false, "score": 0.5, "feedback": "Show characteristic polynomial" }).to_string();
            let appeal_pass = serde_json::json!({ "is_correct": true, "score": 1.0, "feedback": "Appeal accepted" }).to_string();
            let classify_json = serde_json::json!({ "error_type": "method_unknown", "error_reason": "chain_rule_factor_omitted", "diagnosis": "Missed factor 2" }).to_string();
            let variant_json = serde_json::json!({
                "questions": [{
                    "kind": "mcq",
                    "difficulty": "basic",
                    "stem": "Variant: derivative of sin(4x)?",
                    "options": ["4cos(4x)", "cos(4x)"],
                    "answer_key": "4cos(4x)"
                }]
            })
            .to_string();

            for body in [parsed_exam, subj_fail, appeal_pass, classify_json, variant_json] {
                Mock::given(method("POST"))
                    .and(path("/chat/completions"))
                    .respond_with(ResponseTemplate::new(200).set_body_json(openai_chat_json(&body)))
                    .up_to_n_times(1)
                    .mount(&server)
                    .await;
            }

            run_skill_task_to_completion(
                Arc::clone(state),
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
            .map_err(|e| e.to_string())?;

            let qs = questions_list(&state.db.lock().unwrap(), Some(&course.id), None, None)
                .map_err(|e| e.to_string())?;
            let obj_q = qs.iter().find(|q| q.kind == "mcq").unwrap().clone();
            let subj_q = qs.iter().find(|q| q.kind == "calculation").unwrap().clone();

            let att_wrong = question_submit_attempt(
                state,
                QuestionSubmitRequest {
                    question_id: obj_q.id,
                    answer_json: serde_json::json!("cos(2x)").to_string(),
                },
            )
            .await
            .map_err(|e| e.to_string())?;
            let att_subj = question_submit_attempt(
                state,
                QuestionSubmitRequest {
                    question_id: subj_q.id,
                    answer_json: serde_json::json!("lambda = 5, 2").to_string(),
                },
            )
            .await
            .map_err(|e| e.to_string())?;
            let att_appeal = attempt_appeal(
                state,
                AttemptAppealRequest {
                    attempt_id: att_subj.id,
                    reason: "Derived via trace=7 and det=10.".to_string(),
                },
            )
            .await
            .map_err(|e| e.to_string())?;

            let mistake_id = mistakes_list(
                &state.db.lock().unwrap(),
                &MistakeListFilter {
                    course_id: Some(course.id.clone()),
                    status: Some("open".to_string()),
                    ..Default::default()
                },
            )
            .map_err(|e| e.to_string())?[0]
                .id
                .clone();
            for skill_id in ["ks.mistakes.classify", "ks.mistakes.variant"] {
                run_skill_task_to_completion(
                    Arc::clone(state),
                    RunSkillRequest {
                        skill_id: skill_id.to_string(),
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
                .map_err(|e| e.to_string())?;
            }

            populate_m3_patch(
                state,
                &course.id,
                vec![
                    serde_json::to_value(att_wrong).unwrap(),
                    serde_json::to_value(att_appeal).unwrap(),
                ],
                patch,
            )?;
            Ok(true)
        }
        "T4-M3-07" => {
            let server = setup_mock_llm_for_driver(state).await;
            let photo = fixture_str(fixtures, "mistake_photo_png")?;
            let course = course_create(&state.db.lock().unwrap(), "Photo -> Graph -> Anki", None)
                .map_err(|e| e.to_string())?;
            let kp_id = Uuid::now_v7().to_string();
            let now = future_ms(0);
            {
                let conn = state.db.lock().unwrap();
                conn.execute(
                    "INSERT INTO knowledge_point (id, course_id, title, summary, created_at, updated_at)
                     VALUES (?1, ?2, 'Linear Equation Solving', 'Isolating variable x', ?3, ?3)",
                    params![kp_id, course.id, now],
                )
                .map_err(|e| e.to_string())?;
            }
            let _mistake = mistake_create_from_image(
                state,
                MistakeCreateFromImageRequest {
                    course_id: course.id.clone(),
                    kp_id: Some(kp_id.clone()),
                    image_path: photo,
                    notes: Some("subtraction_error".to_string()),
                },
            )
            .await
            .map_err(|e| e.to_string())?;

            let cram_md = "# Cram Sheet\n\nAlways verify `2x + 5 = 17 => x = 6`.";
            let cards_json = serde_json::json!({
                "flashcards": [
                    {
                        "kp_id": kp_id,
                        "front": "Solve 2x + 5 = 17",
                        "back": "x = 6",
                        "tags": ["algebra", "mistake"]
                    },
                    {
                        "kp_id": kp_id,
                        "front": "Verify solution for 2x + 5 = 17",
                        "back": "2(6) + 5 = 17",
                        "tags": ["algebra", "verification"]
                    }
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

            for skill_id in ["ks.review.cram-sheet", "ks.review.flashcards"] {
                run_skill_task_to_completion(
                    Arc::clone(state),
                    RunSkillRequest {
                        skill_id: skill_id.to_string(),
                        scope_kind: "course".to_string(),
                        scope_id: course.id.clone(),
                        section_ids: None,
                        detail: None,
                        out_lang: None,
                        custom_prompt: None,
                        title: None,
                    },
                    noop_emitter(),
                )
                .await
                .map_err(|e| e.to_string())?;
            }

            {
                let mut conn = state.db.lock().unwrap();
                let due = review_due_cards(&conn, Some(&course.id), None, Some(10), None)
                    .map_err(|e| e.to_string())?;
                if due.len() < 2 {
                    return Err(format!("Expected >= 2 due flashcards in T4-M3-07, got {}", due.len()));
                }
                let rated = review_submit_rating(&mut conn, &due[0].id, 3).map_err(|e| e.to_string())?;
                if rated.card.reps < 1 || rated.card.stability <= 0.0 || rated.card.due_at <= now {
                    return Err("Expected rated card FSRS stability and due_at to advance".to_string());
                }
            }

            let apkg_out = state.data_dir.join("t4_m3_07.apkg");
            let csv_out = state.data_dir.join("t4_m3_07.csv");
            export_anki(
                state,
                ExportAnkiRequest {
                    course_id: Some(course.id.clone()),
                    plan_id: None,
                    kp_id: None,
                    card_ids: None,
                    format: AnkiExportFormat::Apkg,
                    output_path: apkg_out.to_string_lossy().to_string(),
                    title: Some("Mistake Review Deck".to_string()),
                    deck_name: None,
                },
            )
            .await
            .map_err(|e| e.to_string())?;
            export_anki(
                state,
                ExportAnkiRequest {
                    course_id: Some(course.id.clone()),
                    plan_id: None,
                    kp_id: None,
                    card_ids: None,
                    format: AnkiExportFormat::Csv,
                    output_path: csv_out.to_string_lossy().to_string(),
                    title: None,
                    deck_name: None,
                },
            )
            .await
            .map_err(|e| e.to_string())?;

            let mut exports = HashMap::new();
            exports.insert("anki_apkg".to_string(), apkg_out.to_string_lossy().to_string());
            exports.insert("anki_csv".to_string(), csv_out.to_string_lossy().to_string());
            patch.export_paths = Some(exports);
            populate_m3_patch(state, &course.id, vec![], patch)?;
            Ok(true)
        }
        "T4-M3-08" => {
            let calc_pdf = fixture_str(fixtures, "calculus_pdf")?;
            let algo_pdf = fixture_str(fixtures, "digital_pdf")?;
            let c1 = course_create(&state.db.lock().unwrap(), "Calculus", None)
                .map_err(|e| e.to_string())?;
            let c2 = course_create(&state.db.lock().unwrap(), "Algorithms", None)
                .map_err(|e| e.to_string())?;
            let m1 = import_material(state, calc_pdf, Some(c1.id.clone()), Some(false), |_| {})
                .await
                .map_err(|e| e.to_string())?;
            let m2 = import_material(state, algo_pdf, Some(c2.id.clone()), Some(false), |_| {})
                .await
                .map_err(|e| e.to_string())?;

            {
                let mut conn = state.db.lock().unwrap();
                let now = future_ms(0);
                conn.execute(
                    "INSERT INTO knowledge_point (id, course_id, material_id, title, summary, created_at, updated_at)
                     VALUES (?1, ?2, ?3, 'Taylor Polynomials', 'Taylor theorem', ?4, ?4)",
                    params![Uuid::now_v7().to_string(), c1.id, m1.id, now],
                )
                .map_err(|e| e.to_string())?;
                conn.execute(
                    "INSERT INTO knowledge_point (id, course_id, material_id, title, summary, created_at, updated_at)
                     VALUES (?1, ?2, ?3, 'Mean Value Theorem', 'Differentiable function mean slope', ?4, ?4)",
                    params![Uuid::now_v7().to_string(), c1.id, m1.id, now],
                )
                .map_err(|e| e.to_string())?;
                conn.execute(
                    "INSERT INTO knowledge_point (id, course_id, material_id, title, summary, created_at, updated_at)
                     VALUES (?1, ?2, ?3, 'Dijkstra Shortest Path', 'Greedy graph shortest paths', ?4, ?4)",
                    params![Uuid::now_v7().to_string(), c2.id, m2.id, now],
                )
                .map_err(|e| e.to_string())?;
                conn.execute(
                    "INSERT INTO knowledge_point (id, course_id, material_id, title, summary, created_at, updated_at)
                     VALUES (?1, ?2, ?3, 'Dynamic Programming', 'Optimal substructure and memoization', ?4, ?4)",
                    params![Uuid::now_v7().to_string(), c2.id, m2.id, now],
                )
                .map_err(|e| e.to_string())?;

                let p1 = plan_upsert(
                    &mut conn,
                    StudyPlanInput {
                        id: None,
                        title: "Finals Cross-Course Plan".to_string(),
                        goal: Some("Master Calculus and Algorithms".to_string()),
                        deadline: Some(future_ms(3)),
                        course_id: Some(c1.id.clone()),
                        material_ids: vec![m1.id, m2.id],
                    },
                )
                .map_err(|e| e.to_string())?;
                plan_generate_schedule(&mut conn, &p1.id).map_err(|e| e.to_string())?;
                let today = home_today_tasks(&conn, None).map_err(|e| e.to_string())?;
                assert!(
                    today.len() >= 2,
                    "Expected >= 2 today tasks in T4-M3-08, got {}",
                    today.len()
                );
                assert!(
                    today.iter().any(|t| t.course_id.as_deref() == Some(c1.id.as_str()))
                        && today.iter().any(|t| t.course_id.as_deref() == Some(c2.id.as_str())),
                    "Expected both courses represented in today tasks"
                );

                drop(conn);

                let markmap = state.data_dir.join("t4_m3_08.html");
                let xmind = state.data_dir.join("t4_m3_08.xmind");
                let opml = state.data_dir.join("t4_m3_08.opml");
                for (fmt, out) in [
                    (MindmapFormat::MarkmapHtml, &markmap),
                    (MindmapFormat::Xmind, &xmind),
                    (MindmapFormat::Opml, &opml),
                ] {
                    export_mindmap(
                        state,
                        ExportMindmapRequest {
                            course_id: None,
                            material_id: None,
                            plan_id: Some(p1.id.clone()),
                            format: fmt,
                            output_path: out.to_string_lossy().to_string(),
                            title: None,
                        },
                    )
                    .map_err(|e| e.to_string())?;
                }
                let mut exports = HashMap::new();
                exports.insert("markmap_html".to_string(), markmap.to_string_lossy().to_string());
                exports.insert("xmind".to_string(), xmind.to_string_lossy().to_string());
                exports.insert("opml".to_string(), opml.to_string_lossy().to_string());
                patch.export_paths = Some(exports);
            }

            populate_m3_patch(state, &c1.id, vec![], patch)?;
            Ok(true)
        }
        "T4-M3-11" => {
            let course = course_create(&state.db.lock().unwrap(), "Offline FSRS & Export", None)
                .map_err(|e| e.to_string())?;
            let kp_id = Uuid::now_v7().to_string();
            let fc_id = Uuid::now_v7().to_string();
            let card_id = Uuid::now_v7().to_string();
            let now = future_ms(0);
            {
                let mut conn = state.db.lock().unwrap();
                conn.execute(
                    "INSERT INTO knowledge_point (id, course_id, title, summary, created_at, updated_at)
                     VALUES (?1, ?2, 'Taylor Theorem', 'Remainder form and convergence', ?3, ?3)",
                    params![kp_id, course.id, now],
                )
                .map_err(|e| e.to_string())?;
                conn.execute(
                    "INSERT INTO flashcard (id, course_id, kp_id, front, back, tags_json, created_at, updated_at)
                     VALUES (?1, ?2, ?3, 'Taylor theorem remainder term', 'R_n(x) = f^(n+1)(c)(x-a)^(n+1)/(n+1)!', '[\"calculus\"]', ?4, ?4)",
                    params![fc_id, course.id, kp_id, now],
                )
                .map_err(|e| e.to_string())?;
                conn.execute(
                    "INSERT INTO review_card (id, course_id, flashcard_id, kp_id, front, back, state, reps, stability, difficulty, due_at, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, 'Taylor theorem remainder term', 'R_n(x) = f^(n+1)(c)(x-a)^(n+1)/(n+1)!', 'new', 0, 0.0, 0.0, ?5, ?5, ?5)",
                    params![card_id, course.id, fc_id, kp_id, now - 10_000],
                )
                .map_err(|e| e.to_string())?;

                for rating in [1i32, 2, 3, 4] {
                    review_submit_rating(&mut conn, &card_id, rating).map_err(|e| e.to_string())?;
                }
                // Make card visible to due query for frontend inspection after FSRS progression
                conn.execute(
                    "UPDATE review_card SET due_at = ?1 WHERE id = ?2",
                    params![now - 1_000, card_id],
                )
                .map_err(|e| e.to_string())?;
            }

            let apkg_out = state.data_dir.join("t4_m3_11.apkg");
            let xmind_out = state.data_dir.join("t4_m3_11.xmind");
            let opml_out = state.data_dir.join("t4_m3_11.opml");
            export_anki(
                state,
                ExportAnkiRequest {
                    course_id: Some(course.id.clone()),
                    plan_id: None,
                    kp_id: None,
                    card_ids: None,
                    format: AnkiExportFormat::Apkg,
                    output_path: apkg_out.to_string_lossy().to_string(),
                    title: Some("Offline FSRS Deck".to_string()),
                    deck_name: None,
                },
            )
            .await
            .map_err(|e| e.to_string())?;
            export_mindmap(
                state,
                ExportMindmapRequest {
                    course_id: Some(course.id.clone()),
                    material_id: None,
                    plan_id: None,
                    format: MindmapFormat::Xmind,
                    output_path: xmind_out.to_string_lossy().to_string(),
                    title: None,
                },
            )
            .map_err(|e| e.to_string())?;
            export_mindmap(
                state,
                ExportMindmapRequest {
                    course_id: Some(course.id.clone()),
                    material_id: None,
                    plan_id: None,
                    format: MindmapFormat::Opml,
                    output_path: opml_out.to_string_lossy().to_string(),
                    title: None,
                },
            )
            .map_err(|e| e.to_string())?;
            let mut exports = HashMap::new();
            exports.insert("anki_apkg".to_string(), apkg_out.to_string_lossy().to_string());
            exports.insert("xmind".to_string(), xmind_out.to_string_lossy().to_string());
            exports.insert("opml".to_string(), opml_out.to_string_lossy().to_string());
            patch.export_paths = Some(exports);

            populate_m3_patch(state, &course.id, vec![], patch)?;
            Ok(true)
        }
        _ => Ok(false),
    }
}
