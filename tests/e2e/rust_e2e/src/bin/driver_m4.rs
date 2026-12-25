use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use knowstar_lib::learning::{MistakeListFilter, QuestionSubmitRequest, mistakes_list, question_submit_attempt};
use knowstar_lib::llm::ModelCaps;
use knowstar_lib::materials::course_create;
use knowstar_lib::materials::import::import_material;
use knowstar_lib::providers::{
    ProviderInput, ProviderKind, save_fetched_models, set_model_caps, upsert_provider,
};
use knowstar_lib::settings::{AppSettings, ModelRef, ModelRole, Theme, set_settings};
use knowstar_lib::skills::seed_builtin_skills;
use knowstar_lib::state::AppState;
use knowstar_lib::tasks::{RunSkillRequest, noop_emitter, run_skill_task_to_completion};
use knowstar_lib::tutor::{
    CreateTutorSessionInput, TutorEmitter, TutorSendInput, TutorStreamEvent, tutor_cancel,
    tutor_send_with_emitter, tutor_session_create, tutor_session_get, tutor_session_list,
};
use rusqlite::params;
use tokio::sync::Notify;
use uuid::Uuid;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::{BridgePatch, fixture_str};

fn openai_chat_json(content: &str) -> serde_json::Value {
    serde_json::json!({
        "id": "chatcmpl-driver-m4",
        "object": "chat.completion",
        "choices": [{
            "index": 0,
            "message": { "role": "assistant", "content": content },
            "finish_reason": "stop"
        }],
        "usage": { "prompt_tokens": 100, "completion_tokens": 50, "total_tokens": 150 }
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
            name: "DriverM4Mock".to_string(),
            kind: ProviderKind::OpenaiCompatible,
            base_url: server.uri(),
            api_key: Some("sk-driver-m4".to_string()),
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
    server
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

fn find_chunk_id_on_page(state: &Arc<AppState>, material_id: &str, page: i32) -> Result<String, String> {
    let conn = state.db.lock().map_err(|_| "db lock".to_string())?;
    conn.query_row(
        "SELECT id FROM chunk WHERE material_id = ?1 AND page_start <= ?2 AND page_end >= ?2 ORDER BY ord ASC LIMIT 1",
        params![material_id, page],
        |r| r.get::<_, String>(0),
    )
    .map_err(|e| format!("Failed to find chunk on page {page} for {material_id}: {e}"))
}

fn populate_tutor_bridge(state: &Arc<AppState>, patch: &mut BridgePatch) -> Result<(), String> {
    let conn = state.db.lock().map_err(|_| "db lock".to_string())?;
    let sessions = tutor_session_list(&conn, None, None).map_err(|e| e.to_string())?;
    let mut details = HashMap::new();
    let mut resolved = patch.resolved_chunks.take().unwrap_or_default();
    for s in &sessions {
        let det = tutor_session_get(&conn, &s.id).map_err(|e| e.to_string())?;
        for m in &det.messages {
            for c in &m.citations {
                resolved.insert(c.chunk_id.clone(), serde_json::to_value(c).unwrap());
            }
        }
        details.insert(s.id.clone(), serde_json::to_value(det).unwrap());
    }
    patch.tutor_sessions = Some(
        sessions
            .into_iter()
            .map(|s| serde_json::to_value(s).unwrap())
            .collect(),
    );
    patch.tutor_details = Some(details);
    if !resolved.is_empty() {
        patch.resolved_chunks = Some(resolved);
    }
    Ok(())
}

pub(crate) async fn run_scenario(
    scenario: &str,
    state: &Arc<AppState>,
    fixtures: &HashMap<String, PathBuf>,
    patch: &mut BridgePatch,
) -> Result<bool, String> {
    match scenario {
        "T3-M4-01" => {
            let server = setup_mock_llm_for_driver(state).await;
            let pdf = fixture_str(fixtures, "calculus_pdf")?;
            let course = course_create(&state.db.lock().unwrap(), "Calculus AI Tutor", None)
                .map_err(|e| e.to_string())?;
            let mat = import_material(state, pdf, Some(course.id.clone()), Some(false), |_| {})
                .await
                .map_err(|e| e.to_string())?;
            let target_chunk = find_chunk_id_on_page(state, &mat.id, 5)?;

            let sse = format!(
                "data: {{\"choices\":[{{\"delta\":{{\"content\":\"Taylor theorem remainder term [cite:{target_chunk}|p.5].\"}}}}],\"usage\":{{\"prompt_tokens\":90,\"completion_tokens\":30}}}}\n\ndata: [DONE]\n\n"
            );
            Mock::given(method("POST"))
                .and(path("/chat/completions"))
                .respond_with(
                    ResponseTemplate::new(200)
                        .insert_header("content-type", "text/event-stream")
                        .set_body_string(sse),
                )
                .mount(&server)
                .await;

            let sess = tutor_session_create(
                &state.db.lock().unwrap(),
                CreateTutorSessionInput {
                    scope_type: Some("material".to_string()),
                    scope_id: Some(mat.id.clone()),
                    ..Default::default()
                },
            )
            .map_err(|e| e.to_string())?;

            let (emitter, _events, notify) = collect_emitter();
            tutor_send_with_emitter(
                Arc::clone(state),
                TutorSendInput {
                    session_id: sess.id.clone(),
                    content: "Explain Taylor series remainder on page 5".to_string(),
                    ..Default::default()
                },
                emitter,
            )
            .await
            .map_err(|e| e.to_string())?;
            tokio::time::timeout(Duration::from_secs(10), notify.notified())
                .await
                .map_err(|_| "T3-M4-01 tutor stream timed out".to_string())?;

            patch.extra.insert("primaryCourseId".to_string(), serde_json::json!(course.id));
            patch.extra.insert("primaryMaterialId".to_string(), serde_json::json!(mat.id));
            patch.extra.insert("primarySessionId".to_string(), serde_json::json!(sess.id));
            patch.extra.insert("targetChunkId".to_string(), serde_json::json!(target_chunk));
            patch.extra.insert("targetPage".to_string(), serde_json::json!(5));
            populate_tutor_bridge(state, patch)?;
            Ok(true)
        }
        "T3-M4-02" => {
            let server = setup_mock_llm_for_driver(state).await;
            let sess = tutor_session_create(
                &state.db.lock().unwrap(),
                CreateTutorSessionInput {
                    scope_type: Some("global".to_string()),
                    ..Default::default()
                },
            )
            .map_err(|e| e.to_string())?;

            // Turn 1: complete normally
            Mock::given(method("POST"))
                .and(path("/chat/completions"))
                .respond_with(
                    ResponseTemplate::new(200)
                        .insert_header("content-type", "text/event-stream")
                        .set_body_string("data: {\"choices\":[{\"delta\":{\"content\":\"Turn 1 limits explanation.\"}}],\"usage\":{\"prompt_tokens\":40,\"completion_tokens\":12}}\n\ndata: [DONE]\n\n"),
                )
                .up_to_n_times(1)
                .mount(&server)
                .await;

            // Turn 2: delayed stream to be cancelled
            Mock::given(method("POST"))
                .and(path("/chat/completions"))
                .respond_with(
                    ResponseTemplate::new(200)
                        .insert_header("content-type", "text/event-stream")
                        .set_delay(Duration::from_secs(5))
                        .set_body_string("data: {\"choices\":[{\"delta\":{\"content\":\"Delayed\"}}]}\n\ndata: [DONE]\n\n"),
                )
                .up_to_n_times(1)
                .mount(&server)
                .await;

            // Turn 3: follow-up succeeds with prior history
            Mock::given(method("POST"))
                .and(path("/chat/completions"))
                .respond_with(
                    ResponseTemplate::new(200)
                        .insert_header("content-type", "text/event-stream")
                        .set_body_string("data: {\"choices\":[{\"delta\":{\"content\":\"Turn 3 derivative follow-up.\"}}],\"usage\":{\"prompt_tokens\":65,\"completion_tokens\":15}}\n\ndata: [DONE]\n\n"),
                )
                .mount(&server)
                .await;

            let (em1, _ev1, n1) = collect_emitter();
            tutor_send_with_emitter(
                Arc::clone(state),
                TutorSendInput {
                    session_id: sess.id.clone(),
                    content: "Explain epsilon-delta limits".to_string(),
                    ..Default::default()
                },
                em1,
            )
            .await
            .map_err(|e| e.to_string())?;
            tokio::time::timeout(Duration::from_secs(10), n1.notified())
                .await
                .map_err(|_| "T3-M4-02 turn 1 timed out".to_string())?;

            let (em2, ev2, n2) = collect_emitter();
            let ack2 = tutor_send_with_emitter(
                Arc::clone(state),
                TutorSendInput {
                    session_id: sess.id.clone(),
                    content: "Cancel this turn mid-stream".to_string(),
                    ..Default::default()
                },
                em2,
            )
            .await
            .map_err(|e| e.to_string())?;
            tokio::time::sleep(Duration::from_millis(40)).await;
            tutor_cancel(state, &ack2.stream_id).map_err(|e| e.to_string())?;
            tokio::time::timeout(Duration::from_secs(10), n2.notified())
                .await
                .map_err(|_| "T3-M4-02 turn 2 cancel timed out".to_string())?;

            let cancelled_flag = ev2.lock().unwrap().iter().any(|e| {
                matches!(e, TutorStreamEvent::Done(d) if d.cancelled)
            });
            assert!(cancelled_flag, "T3-M4-02 expected Done(cancelled: true)");

            let (em3, _ev3, n3) = collect_emitter();
            tutor_send_with_emitter(
                Arc::clone(state),
                TutorSendInput {
                    session_id: sess.id.clone(),
                    content: "Now connect limits to derivatives".to_string(),
                    ..Default::default()
                },
                em3,
            )
            .await
            .map_err(|e| e.to_string())?;
            tokio::time::timeout(Duration::from_secs(10), n3.notified())
                .await
                .map_err(|_| "T3-M4-02 turn 3 timed out".to_string())?;

            let reqs = server.received_requests().await.unwrap();
            let last_body = String::from_utf8_lossy(&reqs.last().unwrap().body);
            assert!(
                last_body.contains("Turn 1 limits explanation."),
                "Turn 3 should include Turn 1 assistant history"
            );

            let det = tutor_session_get(&state.db.lock().unwrap(), &sess.id)
                .map_err(|e| e.to_string())?;
            patch.extra.insert("primarySessionId".to_string(), serde_json::json!(sess.id));
            patch.extra.insert("cancelledCleanly".to_string(), serde_json::json!(true));
            patch.extra.insert("messageCount".to_string(), serde_json::json!(det.messages.len()));
            populate_tutor_bridge(state, patch)?;
            Ok(true)
        }
        "T4-M4-01" => {
            let server = setup_mock_llm_for_driver(state).await;
            let calc_pdf = fixture_str(fixtures, "calculus_pdf")?;
            let algo_pdf = fixture_str(fixtures, "digital_pdf")?;
            let c_calc = course_create(&state.db.lock().unwrap(), "Calculus II", None)
                .map_err(|e| e.to_string())?;
            let c_algo = course_create(&state.db.lock().unwrap(), "Algorithms", None)
                .map_err(|e| e.to_string())?;
            let _m_algo = import_material(state, algo_pdf, Some(c_algo.id.clone()), Some(false), |_| {})
                .await
                .map_err(|e| e.to_string())?;
            tokio::time::sleep(Duration::from_millis(10)).await;
            let m_calc = import_material(state, calc_pdf, Some(c_calc.id.clone()), Some(false), |_| {})
                .await
                .map_err(|e| e.to_string())?;

            let calc_chunk_p5 = find_chunk_id_on_page(state, &m_calc.id, 5)?;
            let sse = format!(
                "data: {{\"choices\":[{{\"delta\":{{\"content\":\"By Taylor's theorem [[cite:{calc_chunk_p5}|p.5]], the polynomial error is bounded.\"}}}}],\"usage\":{{\"prompt_tokens\":140,\"completion_tokens\":38}}}}\n\ndata: [DONE]\n\n"
            );
            Mock::given(method("POST"))
                .and(path("/chat/completions"))
                .respond_with(
                    ResponseTemplate::new(200)
                        .insert_header("content-type", "text/event-stream")
                        .set_body_string(sse),
                )
                .mount(&server)
                .await;

            let sess = tutor_session_create(
                &state.db.lock().unwrap(),
                CreateTutorSessionInput {
                    scope_type: Some("material".to_string()),
                    scope_id: Some(m_calc.id.clone()),
                    ..Default::default()
                },
            )
            .map_err(|e| e.to_string())?;

            let (emitter, _ev, notify) = collect_emitter();
            tutor_send_with_emitter(
                Arc::clone(state),
                TutorSendInput {
                    session_id: sess.id.clone(),
                    content: "Explain KS_CALC_PAGE5_TAYLOR remainder theorem".to_string(),
                    ..Default::default()
                },
                emitter,
            )
            .await
            .map_err(|e| e.to_string())?;
            tokio::time::timeout(Duration::from_secs(10), notify.notified())
                .await
                .map_err(|_| "T4-M4-01 stream timed out".to_string())?;

            let det = tutor_session_get(&state.db.lock().unwrap(), &sess.id)
                .map_err(|e| e.to_string())?;
            let asst = det.messages.last().ok_or("Missing assistant message")?;
            assert!(
                asst.citations.iter().any(|c| c.material_id == m_calc.id && c.page_start == 5),
                "Expected resolved citation on calculus_pdf page 5"
            );

            patch.extra.insert("primaryCourseId".to_string(), serde_json::json!(c_calc.id));
            patch.extra.insert("primaryMaterialId".to_string(), serde_json::json!(m_calc.id));
            patch.extra.insert("primarySessionId".to_string(), serde_json::json!(sess.id));
            patch.extra.insert("targetChunkId".to_string(), serde_json::json!(calc_chunk_p5));
            patch.extra.insert("targetPage".to_string(), serde_json::json!(5));
            populate_tutor_bridge(state, patch)?;
            Ok(true)
        }
        "T4-M4-02" => {
            let server = setup_mock_llm_for_driver(state).await;
            let course = course_create(&state.db.lock().unwrap(), "Mistake Tutor Remediation", None)
                .map_err(|e| e.to_string())?;
            let q_id = Uuid::now_v7().to_string();
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis() as i64;
            {
                let conn = state.db.lock().unwrap();
                conn.execute(
                    "INSERT INTO question (id, course_id, kind, difficulty, stem, options_json, answer_key, created_at, updated_at)
                     VALUES (?1, ?2, 'mcq', 'basic', 'Derivative of sin(2x)?', '[\"2cos(2x)\",\"cos(2x)\"]', '2cos(2x)', ?3, ?3)",
                    params![q_id, course.id, now],
                )
                .map_err(|e| e.to_string())?;
            }
            let _att = question_submit_attempt(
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
                "diagnosis": "Forgot inner derivative factor 2 in sin(2x)."
            })
            .to_string();
            Mock::given(method("POST"))
                .and(path("/chat/completions"))
                .respond_with(ResponseTemplate::new(200).set_body_json(openai_chat_json(&classify_json)))
                .up_to_n_times(1)
                .mount(&server)
                .await;

            run_skill_task_to_completion(
                Arc::clone(state),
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
            .map_err(|e| e.to_string())?;

            Mock::given(method("POST"))
                .and(path("/chat/completions"))
                .respond_with(
                    ResponseTemplate::new(200)
                        .insert_header("content-type", "text/event-stream")
                        .set_body_string("data: {\"choices\":[{\"delta\":{\"content\":\"Apply the chain rule: d/dx sin(2x) = cos(2x) * 2.\"}}],\"usage\":{\"prompt_tokens\":110,\"completion_tokens\":28}}\n\ndata: [DONE]\n\n"),
                )
                .mount(&server)
                .await;

            let sess = tutor_session_create(
                &state.db.lock().unwrap(),
                CreateTutorSessionInput {
                    scope_type: Some("course".to_string()),
                    scope_id: Some(course.id.clone()),
                    mistake_id: Some(mistake_id.clone()),
                    ..Default::default()
                },
            )
            .map_err(|e| e.to_string())?;

            let (emitter, _ev, notify) = collect_emitter();
            tutor_send_with_emitter(
                Arc::clone(state),
                TutorSendInput {
                    session_id: sess.id.clone(),
                    content: "Why did I miss Derivative of sin(2x)?".to_string(),
                    ..Default::default()
                },
                emitter,
            )
            .await
            .map_err(|e| e.to_string())?;
            tokio::time::timeout(Duration::from_secs(10), notify.notified())
                .await
                .map_err(|_| "T4-M4-02 stream timed out".to_string())?;

            let reopened = tutor_session_get(&state.db.lock().unwrap(), &sess.id)
                .map_err(|e| e.to_string())?;
            assert_eq!(reopened.messages.len(), 2);

            let mistakes = mistakes_list(
                &state.db.lock().unwrap(),
                &MistakeListFilter {
                    course_id: Some(course.id.clone()),
                    ..Default::default()
                },
            )
            .map_err(|e| e.to_string())?;
            patch.mistakes = Some(
                mistakes
                    .into_iter()
                    .map(|m| serde_json::to_value(m).unwrap())
                    .collect(),
            );
            patch.extra.insert("primaryCourseId".to_string(), serde_json::json!(course.id));
            patch.extra.insert("primaryMistakeId".to_string(), serde_json::json!(mistake_id));
            patch.extra.insert("primarySessionId".to_string(), serde_json::json!(sess.id));
            populate_tutor_bridge(state, patch)?;
            Ok(true)
        }
        _ => Ok(false),
    }
}
