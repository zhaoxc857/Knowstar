use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::error::{AppError, AppResult};
use crate::export::preprocess::normalize_knowstar_markdown;
use crate::llm::{ChatEvent, ChatStreamRequest, Usage};
use crate::providers;
use crate::settings::{self, ModelRole};
use crate::skills::executor::resolve_role_target;
use crate::state::AppState;
use crate::tutor::citations::{align_citation_pages, finalize_citations, semantic};
use crate::tutor::context::{
    BuildTutorContextParams, build_tutor_context_for_turn, load_page_summary,
};
use crate::tutor::repo::{
    InsertTutorMessageParams, agent_session_get_row, delete_message, insert_message,
    maybe_auto_title_session, normalize_opt, now_iso, touch_session_updated,
    update_assistant_message, validate_focus_overrides,
};
use crate::tutor::smart_skill::{
    SmartSkillSelectRequest, persist_auto_selected_skills, resolve_merged_addon_guidance,
    router_for_chat, select_smart_skills,
};
use crate::tutor::types::{
    LlmDeltaPayload, LlmDonePayload, LlmErrorPayload, TutorEmitter, TutorSendAck, TutorSendInput,
    TutorStreamEvent,
};

struct StreamCleanupGuard {
    streams: Arc<Mutex<HashMap<String, CancellationToken>>>,
    stream_id: String,
}

impl Drop for StreamCleanupGuard {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.streams.lock() {
            guard.remove(&self.stream_id);
        }
    }
}

#[derive(Clone, Copy)]
struct TurnSources<'a> {
    ids: &'a [String],
    user_id: &'a str,
    target_page: Option<i32>,
    out_lang: &'a str,
}

enum TutorTurnOutcome {
    Done { cancelled: bool },
    Error { code: String, message: String },
}

fn mark_interrupted(conn: &rusqlite::Connection, user_id: &str, reason: &str) {
    if let Err(err) = conn.execute(
        "UPDATE tutor_message SET finish_reason = ?1 WHERE id = ?2 AND role = 'user'",
        [reason, user_id],
    ) {
        log::warn!("Failed to save tutor turn status: {err}");
    }
}

#[allow(clippy::too_many_arguments)]
fn finalize_tutor_stream_turn(
    state: &AppState,
    generation: u64,
    emitter: &TutorEmitter,
    stream_id: String,
    session_id: String,
    assistant_msg_id: String,
    raw_content: &str,
    usage: Option<Usage>,
    provider_id: &str,
    model: &str,
    actual_role: ModelRole,
    auto_selected_skill_ids: Vec<String>,
    sources: TurnSources<'_>,
    outcome: TutorTurnOutcome,
) {
    let delete_if_empty = match outcome {
        TutorTurnOutcome::Done { cancelled } => cancelled,
        TutorTurnOutcome::Error { .. } => true,
    };
    let mut normalized = normalize_knowstar_markdown(raw_content);
    let token_in = usage.as_ref().map(|u| u.prompt_tokens).unwrap_or(0);
    let token_out = usage.as_ref().map(|u| u.completion_tokens).unwrap_or(0);
    let mut resolved_citations = Vec::new();

    if let Ok(conn) = state.db_write_in_generation(generation) {
        match outcome {
            TutorTurnOutcome::Done { cancelled: true } => mark_interrupted(&conn, sources.user_id, "stopped"),
            TutorTurnOutcome::Error { .. } => mark_interrupted(&conn, sources.user_id, "failed"),
            TutorTurnOutcome::Done { cancelled: false } => {}
        }
        if delete_if_empty && normalized.trim().is_empty() {
            let _ = delete_message(&conn, &assistant_msg_id);
        } else {
            let (body, resolved, cjson) = finalize_citations(
                &conn,
                &normalized,
                sources.ids,
                sources.target_page,
                sources.out_lang,
            );
            normalized = body;
            resolved_citations = resolved;
            let _ = update_assistant_message(
                &conn,
                &assistant_msg_id,
                &normalized,
                Some(&cjson),
                token_in,
                token_out,
            );
            let _ = persist_auto_selected_skills(
                &conn,
                &assistant_msg_id,
                &auto_selected_skill_ids,
            );
        }
        if let Some(ref u) = usage
            && (u.prompt_tokens > 0 || u.completion_tokens > 0 || !delete_if_empty)
            && let Err(err) = providers::record_usage(&conn, provider_id, model, actual_role, u)
        {
            log::warn!("Failed to record tutor LLM usage: {err}");
        }
        let _ = touch_session_updated(&conn, &session_id, &now_iso());
    } else {
        normalized = align_citation_pages(&normalized, &HashMap::new(), sources.out_lang);
    }

    if let Ok(mut guard) = state.streams.lock() {
        guard.remove(&stream_id);
    }

    match outcome {
        TutorTurnOutcome::Done { cancelled } => {
            emitter(TutorStreamEvent::Done(LlmDonePayload {
                stream_id,
                session_id,
                message_id: assistant_msg_id,
                content: normalized,
                citations: resolved_citations,
                usage,
                cancelled,
                auto_selected_skill_ids,
            }));
        }
        TutorTurnOutcome::Error { code, message } => {
            emitter(TutorStreamEvent::Error(LlmErrorPayload {
                stream_id,
                session_id,
                message_id: assistant_msg_id,
                code,
                message,
            }));
        }
    }
}

pub fn tutor_cancel(state: &AppState, stream_id: &str) -> AppResult<()> {
    let trimmed = stream_id.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid_input("streamId cannot be empty"));
    }
    let token = {
        let mut streams = state
            .streams
            .lock()
            .map_err(|_| AppError::unknown("Streams lock poisoned"))?;
        streams.remove(trimmed)
    };
    if let Some(cancel) = token {
        cancel.cancel();
    }
    Ok(())
}

pub async fn tutor_send_with_emitter(
    state: Arc<AppState>,
    input: TutorSendInput,
    emitter: TutorEmitter,
) -> AppResult<TutorSendAck> {
    let trimmed_content = input.content.trim();
    if trimmed_content.is_empty() {
        return Err(AppError::invalid_input("Message content cannot be empty"));
    }

    let lease = state.begin_workspace_lease()?;
    let generation = lease.generation();

    // The drawer and the full chat page can submit to the same session. Reserve
    // the turn before persisting either message and hold it through finalization.
    let turn = super::repo::lock_turn(&input.session_id)?;
    let role = input.role.unwrap_or(ModelRole::Main);
    let focus_material_id = normalize_opt(input.material_id.as_deref());
    let target_page = input.target_page;
    let focus_kp_id = normalize_opt(input.kp_id.as_deref());
    let focus_mistake_id = normalize_opt(input.mistake_id.as_deref());
    let focus_artifact_id = normalize_opt(input.artifact_id.as_deref());
    let clean_snippet = normalize_opt(input.context_snippet.as_deref());
    let top_k = input.top_k.unwrap_or(6).clamp(1, 20);

    let user_msg_id = Uuid::now_v7().to_string();
    let assistant_msg_id = Uuid::now_v7().to_string();
    let stream_id = Uuid::now_v7().to_string();

    let smart_skill_enabled = input.smart_skill_mode.unwrap_or(false);
    let manual_skill_ids =
        crate::skills::normalize_addon_skill_ids(input.addon_skill_ids.as_deref(), None);

    // Synchronous validation, provider resolution, and message persistence before spawning
    let (
        session,
        provider_id,
        model,
        actual_role,
        provider,
        router_provider_id,
        router_model,
        router_role,
        router_provider,
        out_lang,
        context_window,
        manual_addon_guidance,
        page_summary,
        verify_sources,
    ) = {
        let conn = state.db_write_in_generation(generation)?;
        let row = agent_session_get_row(&conn, &input.session_id)?;
        if row.agent_id.trim() != "general_tutor" {
            return Err(AppError::invalid_input(format!(
                "Session '{}' belongs to specialized agent '{}' and cannot be used with general tutor",
                input.session_id.trim(),
                row.agent_id
            )));
        }
        let session = row.session;
        validate_focus_overrides(
            &conn,
            focus_material_id.as_deref(),
            focus_kp_id.as_deref(),
            focus_mistake_id.as_deref(),
            focus_artifact_id.as_deref(),
        )?;
        let manual_addon_guidance = if !manual_skill_ids.is_empty() {
            let resolved =
                crate::skills::resolve_addon_skill_guidance(&conn, None, &manual_skill_ids)?;
            if resolved.guidance.is_empty() {
                None
            } else {
                Some(resolved.guidance)
            }
        } else {
            None
        };

        // Never combine a provider from one destination with a model from another.
        let (explicit_provider, explicit_model) = match (
            normalize_opt(input.provider_id.as_deref()),
            normalize_opt(input.model_id.as_deref()),
        ) {
            (None, None) => (session.provider_id.clone(), session.model_id.clone()),
            pair @ (Some(_), Some(_)) => pair,
            _ => return Err(AppError::invalid_input("Specify both provider and model")),
        };

        let pinned = explicit_provider.is_some() && explicit_model.is_some();
        let (provider_id, model, actual_role, cfg, caps) =
            match (explicit_provider, explicit_model) {
                (Some(pid), Some(mid)) => {
                    let cfg = providers::get_provider_config(&conn, state.secrets.as_ref(), &pid)?;
                    let caps = providers::load_model_caps_map(&conn, &pid)?;
                    (pid, mid, role, cfg, caps)
                }
                _ => {
                    let target = resolve_role_target(&conn, state.secrets.as_ref(), role)?;
                    (
                        target.config.id.clone(),
                        target.model,
                        target.role,
                        target.config,
                        target.model_caps,
                    )
                }
            };

        let app_settings = settings::get_settings(&conn)?;
        let out_lang = normalize_opt(input.out_lang.as_deref())
            .filter(|l| matches!(l.as_str(), "zh-CN" | "en-US"))
            .or(app_settings.output_lang)
            .unwrap_or(app_settings.ui_lang);

        // Do not persist a failed exchange or invoke the skill router on an empty page.
        let page_summary = if let Some(page) = target_page {
            let material_id = focus_material_id
                .as_deref()
                .or(session.material_id.as_deref())
                .or_else(|| {
                    session
                        .scope_id
                        .as_deref()
                        .filter(|_| session.scope_type == "material")
                })
                .ok_or_else(|| AppError::invalid_input("A page summary requires a material"))?;
            Some(load_page_summary(&conn, material_id, page, &out_lang)?)
        } else {
            None
        };

        let provider = state.llm.provider_for(&cfg, caps);
        let model_caps = provider.capabilities(&model);
        let context_window = Some(providers::effective_context_window(&model_caps, &model));

        let (router_provider_id, router_model, router_role, router_provider) =
            if smart_skill_enabled
                && !pinned
                && let Some(rt) = router_for_chat(
                    &conn,
                    state.secrets.as_ref(),
                    &state.llm,
                    Some(cfg.kind),
                )
            {
                rt
            } else {
                (
                    provider_id.clone(),
                    model.clone(),
                    actual_role,
                    Arc::clone(&provider),
                )
            };

        // Validate the provider, skills and requested page before replacing any
        // history. A failed insert must leave the original conversation intact.
        let tx = conn.unchecked_transaction()?;
        match (&input.replace_from_message_id, &input.expected_last_message_id) {
            (Some(from), Some(last)) => {
                super::repo::truncate_visible_turns(&tx, &session.id, from, last)?;
            }
            (None, None) => {}
            _ => return Err(AppError::invalid_input("Incomplete conversation edit")),
        }
        let now_user = now_iso();
        insert_message(
            &tx,
            InsertTutorMessageParams {
                id: &user_msg_id,
                session_id: &session.id,
                role: "user",
                content: trimmed_content,
                citations_json: None,
                context_snippet: clean_snippet.as_deref(),
                created_at: &now_user,
            },
        )?;
        let now_assistant = now_iso();
        if let Some(page) = target_page {
            tx.execute("UPDATE tutor_message SET target_page = ?1 WHERE id = ?2", rusqlite::params![page, user_msg_id])?;
        }
        insert_message(
            &tx,
            InsertTutorMessageParams {
                id: &assistant_msg_id,
                session_id: &session.id,
                role: "assistant",
                content: "",
                citations_json: None,
                context_snippet: None,
                created_at: &now_assistant,
            },
        )?;
        maybe_auto_title_session(&tx, &session, trimmed_content, &now_assistant)?;
        tx.commit()?;

        (
            session,
            provider_id,
            model,
            actual_role,
            provider,
            router_provider_id,
            router_model,
            router_role,
            router_provider,
            out_lang,
            context_window,
            manual_addon_guidance,
            page_summary,
            semantic::enabled(&cfg),
        )
    };

    let cancel = CancellationToken::new();
    {
        let mut streams = state
            .streams
            .lock()
            .map_err(|_| AppError::unknown("Streams lock poisoned"))?;
        streams.insert(stream_id.clone(), cancel.clone());
    }

    let ack = TutorSendAck {
        stream_id: stream_id.clone(),
        user_message_id: user_msg_id.clone(),
        assistant_message_id: assistant_msg_id.clone(),
    };

    let user_query = trimmed_content.to_string();
    tokio::spawn(async move {
        let _lease = lease;
        let _turn = turn;
        let _guard = StreamCleanupGuard {
            streams: Arc::clone(&state.streams),
            stream_id: stream_id.clone(),
        };

        _lease
            .scope(async {
                let mut auto_selected_skill_ids: Vec<String> = Vec::new();
                let mut effective_addon_guidance = manual_addon_guidance;

                if smart_skill_enabled {
                    let selected_res = tokio::select! {
                        biased;
                        _ = cancel.cancelled() => {
                            if let Ok(conn) = state.db_write_in_generation(generation) {
                                mark_interrupted(&conn, &user_msg_id, "stopped");
                                let _ = delete_message(&conn, &assistant_msg_id);
                                let _ = touch_session_updated(&conn, &session.id, &now_iso());
                            }
                            emitter(TutorStreamEvent::Done(LlmDonePayload {
                                stream_id: stream_id.clone(),
                                session_id: session.id.clone(),
                                message_id: assistant_msg_id.clone(),
                                content: String::new(),
                                citations: Vec::new(),
                                usage: None,
                                cancelled: true,
                                auto_selected_skill_ids: Vec::new(),
                            }));
                            return;
                        }
                        res = select_smart_skills(SmartSkillSelectRequest {
                            state: &state,
                            manual_skill_ids: &manual_skill_ids,
                            user_query: &user_query,
                            context_snippet: clean_snippet.as_deref(),
                            out_lang: &out_lang,
                            provider_id: &router_provider_id,
                            provider: Arc::clone(&router_provider),
                            model: &router_model,
                            role: router_role,
                            cancel: cancel.clone(),
                        }) => res,
                    };

                    match selected_res {
                        Ok(selected) if !selected.is_empty() => {
                            if let Ok(conn) = state.db_read() {
                                let (applied_auto, resolved_guidance) =
                                    resolve_merged_addon_guidance(
                                        &conn,
                                        &manual_skill_ids,
                                        &selected,
                                    );
                                auto_selected_skill_ids = applied_auto;
                                if resolved_guidance.is_some() {
                                    effective_addon_guidance = resolved_guidance;
                                }
                            }
                        }
                        Ok(_) => {}
                        Err(err) if err.code == "cancelled" => {
                            if let Ok(conn) = state.db_write_in_generation(generation) {
                                mark_interrupted(&conn, &user_msg_id, "stopped");
                                let _ = delete_message(&conn, &assistant_msg_id);
                                let _ = touch_session_updated(&conn, &session.id, &now_iso());
                            }
                            emitter(TutorStreamEvent::Done(LlmDonePayload {
                                stream_id: stream_id.clone(),
                                session_id: session.id.clone(),
                                message_id: assistant_msg_id.clone(),
                                content: String::new(),
                                citations: Vec::new(),
                                usage: None,
                                cancelled: true,
                                auto_selected_skill_ids: Vec::new(),
                            }));
                            return;
                        }
                        Err(err) => {
                            log::warn!("Smart skill selection skipped due to error: {err}");
                        }
                    }
                }

                let exclude_ids = [user_msg_id.as_str(), assistant_msg_id.as_str()];
                let assembled = tokio::select! {
                    biased;
                    _ = cancel.cancelled() => {
                        if let Ok(conn) = state.db_write_in_generation(generation) {
                            mark_interrupted(&conn, &user_msg_id, "stopped");
                            let _ = delete_message(&conn, &assistant_msg_id);
                            let _ = touch_session_updated(&conn, &session.id, &now_iso());
                        }
                        emitter(TutorStreamEvent::Done(LlmDonePayload {
                            stream_id: stream_id.clone(),
                            session_id: session.id.clone(),
                            message_id: assistant_msg_id.clone(),
                            content: String::new(),
                            citations: Vec::new(),
                            usage: None,
                            cancelled: true,
                            auto_selected_skill_ids,
                        }));
                        return;
                    }
                    res = build_tutor_context_for_turn(
                        &state,
                        BuildTutorContextParams {
                            session: &session,
                            user_query: &user_query,
                            context_snippet: clean_snippet.as_deref(),
                            focus_material_id: focus_material_id.as_deref(),
                            focus_kp_id: focus_kp_id.as_deref(),
                            focus_mistake_id: focus_mistake_id.as_deref(),
                            focus_artifact_id: focus_artifact_id.as_deref(),
                            top_k,
                            context_window,
                            out_lang: &out_lang,
                            exclude_msg_ids: &exclude_ids,
                        },
                        effective_addon_guidance.as_deref(),
                        page_summary,
                    ) => res,
                };

                let prompt = match assembled {
                    Ok(p) => p,
                    Err(err) => {
                        if let Ok(conn) = state.db_write_in_generation(generation) {
                            mark_interrupted(&conn, &user_msg_id, "failed");
                            let _ = delete_message(&conn, &assistant_msg_id);
                            let _ = touch_session_updated(&conn, &session.id, &now_iso());
                        }
                        emitter(TutorStreamEvent::Error(LlmErrorPayload {
                            stream_id: stream_id.clone(),
                            session_id: session.id.clone(),
                            message_id: assistant_msg_id.clone(),
                            code: err.code.to_string(),
                            message: err.message,
                        }));
                        return;
                    }
                };

                let sources = TurnSources {
                    ids: &prompt.retrieved_chunk_ids,
                    user_id: &user_msg_id,
                    target_page,
                    out_lang: &out_lang,
                };
                let (tx, mut rx) = mpsc::unbounded_channel();
                let emitter_fwd = Arc::clone(&emitter);
                let sid_fwd = stream_id.clone();
                let sess_fwd = session.id.clone();
                let mid_fwd = assistant_msg_id.clone();

                let forward_handle = tokio::spawn(async move {
                    const FRAME_INTERVAL: std::time::Duration = std::time::Duration::from_millis(16);
                    const FLUSH_BYTES_THRESHOLD: usize = 256;

                    let mut acc_content = String::new();
                    let mut done_usage: Option<Usage> = None;
                    let mut stream_err: Option<(String, String)> = None;
                    let mut emitted_first = false;
                    let mut pending_delta = String::new();
                    let mut pending_reasoning = String::new();
                    let mut flush_deadline: Option<tokio::time::Instant> = None;

                    let flush_pending = |emit: &TutorEmitter,
                                         sid: &str,
                                         sess: &str,
                                         mid: &str,
                                         p_delta: &mut String,
                                         p_reasoning: &mut String,
                                         deadline: &mut Option<tokio::time::Instant>| {
                        if !p_delta.is_empty() || !p_reasoning.is_empty() {
                            let delta = std::mem::take(p_delta);
                            let reasoning_delta = if p_reasoning.is_empty() {
                                None
                            } else {
                                Some(std::mem::take(p_reasoning))
                            };
                            emit(TutorStreamEvent::Delta(LlmDeltaPayload {
                                stream_id: sid.to_string(),
                                session_id: sess.to_string(),
                                message_id: mid.to_string(),
                                delta,
                                reasoning_delta,
                            }));
                        }
                        *deadline = None;
                    };

                    loop {
                        tokio::select! {
                            biased;
                            _ = async {
                                if let Some(dl) = flush_deadline {
                                    tokio::time::sleep_until(dl).await;
                                }
                            }, if flush_deadline.is_some() => {
                                flush_pending(
                                    &emitter_fwd,
                                    &sid_fwd,
                                    &sess_fwd,
                                    &mid_fwd,
                                    &mut pending_delta,
                                    &mut pending_reasoning,
                                    &mut flush_deadline,
                                );
                            }
                            maybe_ev = rx.recv() => {
                                match maybe_ev {
                                    Some(ChatEvent::Delta { content }) => {
                                        if content.is_empty() {
                                            continue;
                                        }
                                        acc_content.push_str(&content);
                                        if !emitted_first {
                                            emitted_first = true;
                                            emitter_fwd(TutorStreamEvent::Delta(LlmDeltaPayload {
                                                stream_id: sid_fwd.clone(),
                                                session_id: sess_fwd.clone(),
                                                message_id: mid_fwd.clone(),
                                                delta: content,
                                                reasoning_delta: None,
                                            }));
                                        } else {
                                            pending_delta.push_str(&content);
                                            if pending_delta.len() + pending_reasoning.len() >= FLUSH_BYTES_THRESHOLD {
                                                flush_pending(
                                                    &emitter_fwd,
                                                    &sid_fwd,
                                                    &sess_fwd,
                                                    &mid_fwd,
                                                    &mut pending_delta,
                                                    &mut pending_reasoning,
                                                    &mut flush_deadline,
                                                );
                                            } else if flush_deadline.is_none() {
                                                flush_deadline = Some(tokio::time::Instant::now() + FRAME_INTERVAL);
                                            }
                                        }
                                    }
                                    Some(ChatEvent::Reasoning { content }) => {
                                        if content.is_empty() {
                                            continue;
                                        }
                                        if !emitted_first {
                                            emitted_first = true;
                                            emitter_fwd(TutorStreamEvent::Delta(LlmDeltaPayload {
                                                stream_id: sid_fwd.clone(),
                                                session_id: sess_fwd.clone(),
                                                message_id: mid_fwd.clone(),
                                                delta: String::new(),
                                                reasoning_delta: Some(content),
                                            }));
                                        } else {
                                            pending_reasoning.push_str(&content);
                                            if pending_delta.len() + pending_reasoning.len() >= FLUSH_BYTES_THRESHOLD {
                                                flush_pending(
                                                    &emitter_fwd,
                                                    &sid_fwd,
                                                    &sess_fwd,
                                                    &mid_fwd,
                                                    &mut pending_delta,
                                                    &mut pending_reasoning,
                                                    &mut flush_deadline,
                                                );
                                            } else if flush_deadline.is_none() {
                                                flush_deadline = Some(tokio::time::Instant::now() + FRAME_INTERVAL);
                                            }
                                        }
                                    }
                                    Some(ChatEvent::Done { usage }) => {
                                        flush_pending(
                                            &emitter_fwd,
                                            &sid_fwd,
                                            &sess_fwd,
                                            &mid_fwd,
                                            &mut pending_delta,
                                            &mut pending_reasoning,
                                            &mut flush_deadline,
                                        );
                                        done_usage = usage;
                                    }
                                    Some(ChatEvent::Error { code, message }) => {
                                        flush_pending(
                                            &emitter_fwd,
                                            &sid_fwd,
                                            &sess_fwd,
                                            &mid_fwd,
                                            &mut pending_delta,
                                            &mut pending_reasoning,
                                            &mut flush_deadline,
                                        );
                                        stream_err = Some((code, message));
                                    }
                                    None => {
                                        flush_pending(
                                            &emitter_fwd,
                                            &sid_fwd,
                                            &sess_fwd,
                                            &mid_fwd,
                                            &mut pending_delta,
                                            &mut pending_reasoning,
                                            &mut flush_deadline,
                                        );
                                        break;
                                    }
                                }
                            }
                        }
                    }

                    (acc_content, done_usage, stream_err)
                });

                let stream_res = provider
                    .chat_stream(
                        ChatStreamRequest {
                            model: model.clone(),
                            messages: prompt.messages,
                            temperature: None,
                            max_tokens: Some(prompt.max_output_tokens),
                        },
                        cancel.clone(),
                        tx,
                    )
                    .await;

                let (acc_content, forward_usage, forward_err) =
                    forward_handle.await.unwrap_or_else(|_| (String::new(), None, None));
                let was_cancelled = cancel.is_cancelled();

                if was_cancelled {
                    let usage = stream_res.ok().flatten().or(forward_usage);
                    finalize_tutor_stream_turn(
                        &state,
                        generation,
                        &emitter,
                        stream_id,
                        session.id,
                        assistant_msg_id,
                        &acc_content,
                        usage,
                        &provider_id,
                        &model,
                        actual_role,
                        auto_selected_skill_ids,
                        sources,
                        TutorTurnOutcome::Done { cancelled: true },
                    );
                    return;
                }

                match stream_res {
                    Ok(ret_usage) => {
                        let mut usage = ret_usage.or(forward_usage);
                        if let Some((code, msg)) = forward_err {
                            finalize_tutor_stream_turn(
                                &state,
                                generation,
                                &emitter,
                                stream_id,
                                session.id,
                                assistant_msg_id,
                                &acc_content,
                                usage,
                                &provider_id,
                                &model,
                                actual_role,
                                auto_selected_skill_ids,
                                sources,
                                TutorTurnOutcome::Error { code, message: msg },
                            );
                            return;
                        }

                        let mut content = acc_content;
                        if verify_sources && content.contains("[cite:") && !sources.ids.is_empty() {
                            let text = normalize_knowstar_markdown(&content);
                            let batch = state
                                .db_read()
                                .and_then(|conn| {
                                    semantic::prepare(&conn, &text, sources.ids, sources.target_page)
                                })
                                .ok();
                            let (checked, extra) = semantic::verify(
                                semantic::Verifier {
                                    gateway: &state.llm,
                                    provider: provider.as_ref(),
                                    model: &model,
                                    window: context_window.unwrap_or_default(),
                                },
                                &cancel,
                                text,
                                batch,
                                &out_lang,
                            )
                            .await;
                            content = checked;
                            if let Some(extra) = extra {
                                let total = usage.get_or_insert_with(Usage::default);
                                total.prompt_tokens =
                                    total.prompt_tokens.saturating_add(extra.prompt_tokens);
                                total.completion_tokens = total
                                    .completion_tokens
                                    .saturating_add(extra.completion_tokens);
                            }
                        }
                        finalize_tutor_stream_turn(
                            &state,
                            generation,
                            &emitter,
                            stream_id,
                            session.id,
                            assistant_msg_id,
                            &content,
                            usage,
                            &provider_id,
                            &model,
                            actual_role,
                            auto_selected_skill_ids,
                            sources,
                            TutorTurnOutcome::Done {
                                cancelled: cancel.is_cancelled(),
                            },
                        );
                    }
                    Err(err) => {
                        finalize_tutor_stream_turn(
                            &state,
                            generation,
                            &emitter,
                            stream_id,
                            session.id,
                            assistant_msg_id,
                            &acc_content,
                            forward_usage,
                            &provider_id,
                            &model,
                            actual_role,
                            auto_selected_skill_ids,
                            sources,
                            TutorTurnOutcome::Error {
                                code: err.code.to_string(),
                                message: err.message,
                            },
                        );
                    }
                }
            })
            .await;
        drop(_guard);
    });

    Ok(ack)
}
