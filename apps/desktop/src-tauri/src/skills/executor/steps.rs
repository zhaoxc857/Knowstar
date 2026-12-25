use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use tokio_util::sync::CancellationToken;

use crate::db::now_millis;
use crate::error::{AppError, AppResult};
use crate::llm::repair::complete_json_with_repair;
use crate::llm::{
    ChatMessage, ChatProvider, ChatRole, ImageUrlDetail, MultimodalCompletionRequest,
    MultimodalContent, MultimodalMessage, TextCompletionRequest, Usage, VisionContentPart,
};
use crate::providers;
use crate::settings::ModelRole;
use crate::skills::loader::SkillStepDef;
use crate::skills::template::{
    render_inline_template, render_named_template, split_system_user_messages,
};
use crate::state::AppState;

use super::context::{
    compute_prompt_token_budget, enforce_prompt_token_budget, inject_adaptive_learner_context,
    inject_addon_guidance_into_messages, parse_model_role, resolve_ctx_ref, resolve_role_target,
};
use super::sanitize::{detect_garbled_llm_output, sanitize_generated_markdown};
use super::schema::validate_json_against_schema;
use super::types::{KnowledgePointPayloadItem, KnowledgePointsEnvelope, ReduceInputs};

pub(super) async fn complete_text_with_garble_guard(
    provider: &dyn ChatProvider,
    model: &str,
    messages: Vec<ChatMessage>,
    out_lang: Option<&str>,
    step_id: &str,
    cancel: &CancellationToken,
) -> AppResult<(String, Usage)> {
    let first = provider
        .complete_text(
            TextCompletionRequest {
                model: model.to_string(),
                messages: messages.clone(),
                json_mode: false,
                temperature: Some(0.3),
                max_tokens: None,
            },
            cancel.clone(),
        )
        .await?;
    let mut total_usage = first.usage.unwrap_or_default();

    let Some(first_reason) = detect_garbled_llm_output(&first.content, out_lang) else {
        return Ok((sanitize_generated_markdown(&first.content), total_usage));
    };

    log::warn!(
        "Detected garbled/degenerated LLM output ({first_reason}) on step '{step_id}' (model='{model}'); retrying once with stricter decoding"
    );

    if cancel.is_cancelled() {
        return Ok((sanitize_generated_markdown(&first.content), total_usage));
    }

    let mut retry_messages = messages;
    let lang_label = out_lang.unwrap_or("the requested language");
    let guard_note = format!(
        "CRITICAL QUALITY GUARD: Your previous draft failed integrity checks ({first_reason}). \
         Regenerate the complete document cleanly in valid UTF-8 Markdown strictly in `{lang_label}`. \
         Never repeat phrases/lines, never emit corrupted symbols or unrelated scripts, keep all \
         `$ ... $`, `$$ ... $$`, and code fences strictly balanced, and summarize concisely if source text contains OCR noise."
    );
    if let Some(sys_msg) = retry_messages
        .iter_mut()
        .find(|m| m.role == ChatRole::System)
    {
        if !sys_msg.content.is_empty() {
            sys_msg.content.push_str("\n\n");
        }
        sys_msg.content.push_str(&guard_note);
    } else {
        retry_messages.insert(0, ChatMessage::system(guard_note));
    }

    match provider
        .complete_text(
            TextCompletionRequest {
                model: model.to_string(),
                messages: retry_messages,
                json_mode: false,
                temperature: Some(0.1),
                max_tokens: None,
            },
            cancel.clone(),
        )
        .await
    {
        Ok(second) => {
            if let Some(u2) = second.usage {
                total_usage.prompt_tokens = total_usage.prompt_tokens.saturating_add(u2.prompt_tokens);
                total_usage.completion_tokens =
                    total_usage.completion_tokens.saturating_add(u2.completion_tokens);
            }
            let second_clean = detect_garbled_llm_output(&second.content, out_lang).is_none();
            let chosen = if second_clean || !second.content.trim().is_empty() {
                &second.content
            } else {
                &first.content
            };
            Ok((sanitize_generated_markdown(chosen), total_usage))
        }
        Err(err) => {
            if err.code == "cancelled" {
                return Err(err);
            }
            log::warn!(
                "Retry after garbled LLM output failed on step '{step_id}' ({}); returning sanitized first draft",
                err.message
            );
            Ok((sanitize_generated_markdown(&first.content), total_usage))
        }
    }
}

// Apply only the controls chosen by the scoped practice policy. Keep the shared
// questions_v1 schema unchanged for imports, other skills and manual settings.
fn validate_practice_targets(
    parsed: &serde_json::Value,
    targets: &serde_json::Value,
) -> Result<(), String> {
    let questions = parsed["questions"]
        .as_array()
        .ok_or_else(|| "Missing questions array".to_owned())?;
    let mut corrections = Vec::new();
    if let Some(n) = targets["count"].as_u64()
        && questions.len() as u64 != n
    {
        corrections.push(format!(
            "Return exactly {n} questions (received {})",
            questions.len()
        ));
    }
    if let Some(tier) = targets["difficulty"].as_str()
        && questions.iter().any(|q| {
            q["difficulty"]
                .as_str()
                .and_then(super::types::normalize_question_difficulty)
                != Some(tier)
        })
    {
        corrections.push(format!(
            "Rewrite mismatched items to fit difficulty '{tier}' and set every difficulty field to '{tier}'"
        ));
    }
    if corrections.is_empty() {
        Ok(())
    } else {
        Err(corrections.join(". "))
    }
}

pub async fn execute_llm_step(
    state: &Arc<AppState>,
    task_id: &str,
    step_id: &str,
    step: &SkillStepDef,
    env: &minijinja::Environment<'_>,
    ctx_val: &serde_json::Value,
    cancel: &CancellationToken,
) -> AppResult<(serde_json::Value, Usage, f64)> {
    let role_req = parse_model_role(step.role.as_deref())?;
    let prompt_tmpl_raw = step
        .prompt
        .as_deref()
        .ok_or_else(|| AppError::skill_invalid(format!("Step '{}' missing prompt", step.id)))?;
    let step_ctx_owned;
    let render_ctx = if let Some(with_obj) = step.with.as_object().filter(|m| !m.is_empty()) {
        let mut cloned = ctx_val.clone();
        if let Some(base_obj) = cloned.as_object_mut() {
            for (k, v) in with_obj {
                base_obj.insert(k.clone(), v.clone());
            }
        }
        step_ctx_owned = cloned;
        &step_ctx_owned
    } else {
        ctx_val
    };
    let template_name = render_inline_template(env, prompt_tmpl_raw, render_ctx)?;
    let rendered = render_named_template(env, &template_name, render_ctx)?;
    let out_fmt = step
        .output
        .as_ref()
        .map(|o| o.format.as_str())
        .unwrap_or("text");
    let mut messages: Vec<ChatMessage> = split_system_user_messages(&rendered);
    inject_addon_guidance_into_messages(
        &mut messages,
        step.id.as_str(),
        ctx_val.get("skillId").and_then(|v| v.as_str()),
        out_fmt,
        ctx_val.get("out_lang").and_then(|v| v.as_str()),
        &rendered,
        ctx_val.get("addonGuidance").and_then(|v| v.as_str()),
    );
    inject_adaptive_learner_context(
        &mut messages,
        step.id.as_str(),
        ctx_val.get("skillId").and_then(|v| v.as_str()),
        ctx_val.get("skillStage").and_then(|v| v.as_str()),
        ctx_val.get("out_lang").and_then(|v| v.as_str()),
        &rendered,
        ctx_val,
    );

    let target = {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        resolve_role_target(&conn, state.secrets.as_ref(), role_req)?
    };
    let provider = state.llm.provider_for(&target.config, target.model_caps.clone());
    let caps = provider.capabilities(&target.model);
    let max_prompt_tokens =
        compute_prompt_token_budget(providers::effective_context_window(&caps, &target.model));
    if enforce_prompt_token_budget(&mut messages, max_prompt_tokens) {
        log::warn!(
            "Prompt trimmed to fit model '{}' budget ({} tokens) on step '{}'",
            target.model,
            max_prompt_tokens,
            step.id
        );
    }

    let schema = step.output.as_ref().and_then(|o| o.schema.as_deref());

    let (output_val, usage) = if out_fmt == "json" {
        let schema_owned = schema.map(ToOwned::to_owned);
        let practice_targets = if step.id == "generate"
            && schema == Some("questions_v1")
            && ctx_val.get("skillId").and_then(|v| v.as_str()) == Some("ks.practice.generate")
        {
            ctx_val.get("adaptivePracticeTargets")
        } else {
            None
        };
        let (parsed_val, u) = complete_json_with_repair(
            provider.as_ref(),
            &target.model,
            &messages,
            caps.json,
            cancel,
            move |raw| {
                let parsed = validate_json_against_schema(schema_owned.as_deref(), raw)?;
                if let Some(targets) = practice_targets {
                    validate_practice_targets(&parsed, targets)?;
                }
                Ok(parsed)
            },
        )
        .await?;
        (parsed_val, u)
    } else {
        let out_lang = ctx_val.get("out_lang").and_then(|v| v.as_str());
        let (clean_text, u) = complete_text_with_garble_guard(
            provider.as_ref(),
            &target.model,
            messages,
            out_lang,
            step.id.as_str(),
            cancel,
        )
        .await?;
        (serde_json::json!({ "text": clean_text }), u)
    };

    let now = now_millis();
    let cost_cny = providers::estimate_usage_cost_cny(
        Some(target.config.kind.as_str()),
        &target.model,
        usage.prompt_tokens,
        usage.completion_tokens,
        now,
    );

    if usage.prompt_tokens > 0 || usage.completion_tokens > 0 {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        providers::record_usage_for_task(
            &conn,
            &target.config.id,
            &target.model,
            target.role,
            &usage,
            Some(task_id),
            Some(step_id),
        )?;
    }

    Ok((output_val, usage, cost_cny))
}

pub fn execute_validate_step(
    step: &SkillStepDef,
    env: &minijinja::Environment<'_>,
    ctx_val: &serde_json::Value,
) -> AppResult<serde_json::Value> {
    let from_expr = step
        .with
        .get("from")
        .and_then(|v| v.as_str())
        .ok_or_else(|| AppError::skill_invalid(format!("Validate step '{}' missing 'from'", step.id)))?;
    let schema = step.with.get("schema").and_then(|v| v.as_str());

    // Resolve value directly from context if `from` references `{{ step.output }}`
    let resolved_val = resolve_ctx_ref(from_expr, ctx_val);
    let raw_str = match resolved_val {
        Some(serde_json::Value::String(s)) => s,
        Some(other) => serde_json::to_string(&other)?,
        None => render_inline_template(env, from_expr, ctx_val)?,
    };

    validate_json_against_schema(schema, &raw_str).map_err(AppError::json_invalid)
}

pub fn execute_render_step(
    step: &SkillStepDef,
    env: &minijinja::Environment<'_>,
    ctx_val: &serde_json::Value,
) -> AppResult<serde_json::Value> {
    let rendered = if let Some(tmpl_src) = step.with.get("template").and_then(|v| v.as_str()) {
        render_inline_template(env, tmpl_src, ctx_val)?
    } else if let Some(prompt_raw) = step.prompt.as_deref() {
        let name = render_inline_template(env, prompt_raw, ctx_val)?;
        render_named_template(env, &name, ctx_val)?
    } else {
        return Err(AppError::skill_invalid(format!(
            "Render step '{}' must define 'with.template' or 'prompt'",
            step.id
        )));
    };
    Ok(serde_json::json!({ "text": rendered }))
}

pub const MAX_VISION_SINGLE_IMAGE_BYTES: u64 = 15 * 1024 * 1024;
pub const MAX_VISION_STEP_TOTAL_IMAGE_BYTES: u64 = 30 * 1024 * 1024;
const ALLOWED_VISION_SUBDIRS: &[&str] = &["materials", "mistakes"];

fn detect_image_mime_from_magic(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(b"\xFF\xD8\xFF") {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

pub(super) async fn resolve_and_read_controlled_vision_image(
    data_dir: &Path,
    raw_path: &str,
    total_bytes_so_far: &mut u64,
) -> AppResult<(Vec<u8>, &'static str)> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return Err(AppError::invalid_input(
            "Vision image path is empty or contains null byte",
        ));
    }
    if Path::new(trimmed)
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(AppError::invalid_input(format!(
            "Vision image path '{trimmed}' must not contain '..' path traversal"
        )));
    }

    let candidate = if Path::new(trimmed).is_absolute() {
        std::path::PathBuf::from(trimmed)
    } else {
        data_dir.join(trimmed)
    };

    let mut allowed_roots = Vec::with_capacity(ALLOWED_VISION_SUBDIRS.len());
    let mut lexical_roots = Vec::with_capacity(ALLOWED_VISION_SUBDIRS.len());
    for subdir in ALLOWED_VISION_SUBDIRS {
        let dir_path = data_dir.join(subdir);
        lexical_roots.push(dir_path.clone());
        if let Ok(canon_root) = tokio::fs::canonicalize(&dir_path).await {
            allowed_roots.push(canon_root);
        }
    }

    let sym_meta = match tokio::fs::symlink_metadata(&candidate).await {
        Ok(m) => m,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(AppError::file_not_found(trimmed));
        }
        Err(_) => {
            let lexically_inside = lexical_roots.iter().any(|r| candidate.starts_with(r))
                || allowed_roots.iter().any(|r| candidate.starts_with(r));
            if !lexically_inside {
                return Err(AppError::invalid_input(format!(
                    "Vision image path '{trimmed}' is outside controlled data directories (materials/, mistakes/)"
                )));
            }
            return Err(AppError::file_not_found(trimmed));
        }
    };

    if sym_meta.file_type().is_symlink() {
        return Err(AppError::invalid_input(format!(
            "Vision step refuses symbolic link image path '{trimmed}'"
        )));
    }

    let canonical_file = tokio::fs::canonicalize(&candidate).await.map_err(|_| {
        AppError::invalid_input(format!(
            "Vision image path '{trimmed}' could not be canonicalized inside controlled directories"
        ))
    })?;

    if !allowed_roots
        .iter()
        .any(|root| canonical_file.starts_with(root))
    {
        return Err(AppError::invalid_input(format!(
            "Vision image path '{trimmed}' is outside controlled data directories (materials/, mistakes/)"
        )));
    }

    let meta = tokio::fs::metadata(&canonical_file).await.map_err(|e| {
        AppError::file_not_found(&format!("{trimmed} ({e})"))
    })?;
    if !meta.is_file() {
        return Err(AppError::invalid_input(format!(
            "Vision image path '{trimmed}' is not a regular file"
        )));
    }
    let file_len = meta.len();
    if file_len == 0 {
        return Err(AppError::invalid_input(format!(
            "Vision image '{trimmed}' is empty"
        )));
    }
    if file_len > MAX_VISION_SINGLE_IMAGE_BYTES {
        return Err(AppError::invalid_input(format!(
            "Vision image '{trimmed}' ({file_len} bytes) exceeds 15 MiB single-image limit"
        )));
    }
    let next_total = total_bytes_so_far.saturating_add(file_len);
    if next_total > MAX_VISION_STEP_TOTAL_IMAGE_BYTES {
        return Err(AppError::invalid_input(format!(
            "Vision step total image size ({next_total} bytes) exceeds 30 MiB step limit"
        )));
    }
    *total_bytes_so_far = next_total;

    let bytes = tokio::fs::read(&canonical_file).await.map_err(|e| {
        AppError::file_not_found(&format!("{trimmed} ({e})"))
    })?;
    if (bytes.len() as u64) > MAX_VISION_SINGLE_IMAGE_BYTES {
        return Err(AppError::invalid_input(format!(
            "Vision image '{trimmed}' exceeds 15 MiB single-image limit"
        )));
    }
    let mime = detect_image_mime_from_magic(&bytes).ok_or_else(|| {
        AppError::invalid_input(format!(
            "Vision image '{trimmed}' failed image magic-byte validation (expected PNG, JPEG, GIF, or WEBP)"
        ))
    })?;

    Ok((bytes, mime))
}

pub async fn execute_vision_step(
    state: &Arc<AppState>,
    task_id: &str,
    step_id: &str,
    step: &SkillStepDef,
    env: &minijinja::Environment<'_>,
    ctx_val: &serde_json::Value,
    cancel: &CancellationToken,
) -> AppResult<(serde_json::Value, Usage, f64)> {
    let mut image_paths: Vec<String> = Vec::new();
    if let Some(p) = step.with.get("image_path").and_then(|v| v.as_str()) {
        let rendered = render_inline_template(env, p, ctx_val)?;
        if !rendered.trim().is_empty() {
            image_paths.push(rendered.trim().to_string());
        }
    }
    if let Some(arr) = step.with.get("image_paths").and_then(|v| v.as_array()) {
        for v in arr {
            if let Some(s) = v.as_str() {
                let rendered = render_inline_template(env, s, ctx_val)?;
                if !rendered.trim().is_empty() {
                    image_paths.push(rendered.trim().to_string());
                }
            }
        }
    }
    if image_paths.is_empty() {
        return Err(AppError::invalid_input(format!(
            "Vision step '{}' has no image_path(s)",
            step.id
        )));
    }

    let instruction = if let Some(prompt_raw) = step.prompt.as_deref() {
        let name = render_inline_template(env, prompt_raw, ctx_val)?;
        render_named_template(env, &name, ctx_val)?
    } else if let Some(instr) = step.with.get("instruction").and_then(|v| v.as_str()) {
        render_inline_template(env, instr, ctx_val)?
    } else {
        "Analyze the attached image(s) carefully and extract all text, formulas, and concepts."
            .to_string()
    };

    let mut total_image_bytes: u64 = 0;
    let mut parts = vec![VisionContentPart::Text { text: instruction }];
    for img_path in &image_paths {
        let (bytes, mime) = resolve_and_read_controlled_vision_image(
            &state.data_dir,
            img_path,
            &mut total_image_bytes,
        )
        .await?;
        let url = format!("data:{mime};base64,{}", STANDARD.encode(&bytes));
        parts.push(VisionContentPart::ImageUrl {
            image_url: ImageUrlDetail { url },
        });
    }

    let target = {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        resolve_role_target(&conn, state.secrets.as_ref(), ModelRole::Vision)?
    };
    let provider = state.llm.provider_for(&target.config, target.model_caps.clone());

    let messages = vec![MultimodalMessage {
        role: ChatRole::User,
        content: MultimodalContent::Parts(parts),
    }];

    let resp = provider
        .complete_multimodal(
            MultimodalCompletionRequest {
                model: target.model.clone(),
                messages,
                temperature: Some(0.2),
                max_tokens: None,
            },
            cancel.clone(),
        )
        .await?;

    let usage = resp.usage.unwrap_or_default();
    let now = now_millis();
    let cost_cny = providers::estimate_usage_cost_cny(
        Some(target.config.kind.as_str()),
        &target.model,
        usage.prompt_tokens,
        usage.completion_tokens,
        now,
    );

    if usage.prompt_tokens > 0 || usage.completion_tokens > 0 {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        providers::record_usage_for_task(
            &conn,
            &target.config.id,
            &target.model,
            target.role,
            &usage,
            Some(task_id),
            Some(step_id),
        )?;
    }

    Ok((serde_json::json!({ "text": resp.content }), usage, cost_cny))
}

fn consolidate_kp_items(items: Vec<KnowledgePointPayloadItem>) -> KnowledgePointsEnvelope {
    let mut merged: Vec<KnowledgePointPayloadItem> = Vec::new();
    let mut index_by_norm: HashMap<String, usize> = HashMap::new();

    for kp in items {
        let norm = kp.title.trim().to_lowercase();
        if norm.is_empty() {
            continue;
        }
        if let Some(&idx) = index_by_norm.get(&norm) {
            let existing = &mut merged[idx];
            if existing.summary.trim().is_empty() && !kp.summary.trim().is_empty() {
                existing.summary = kp.summary;
            }
            existing.difficulty = existing.difficulty.max(kp.difficulty).clamp(1, 5);
            existing.importance = existing.importance.max(kp.importance).clamp(1, 5);
            for t in kp.tags {
                if !existing.tags.contains(&t) {
                    existing.tags.push(t);
                }
            }
            for cid in kp.chunk_ids {
                if !existing.chunk_ids.contains(&cid) {
                    existing.chunk_ids.push(cid);
                }
            }
            for p in kp.prerequisites {
                if !existing.prerequisites.contains(&p) {
                    existing.prerequisites.push(p);
                }
            }
        } else {
            index_by_norm.insert(norm, merged.len());
            let mut clean = kp;
            clean.difficulty = clean.difficulty.clamp(1, 5);
            clean.importance = clean.importance.clamp(1, 5);
            merged.push(clean);
        }
    }

    KnowledgePointsEnvelope {
        knowledge_points: merged,
    }
}

pub async fn execute_reduce_step(
    state: &Arc<AppState>,
    input: ReduceInputs<'_>,
    cancel: &CancellationToken,
) -> AppResult<(serde_json::Value, Usage, f64)> {
    let ReduceInputs {
        task_id,
        step_id,
        step,
        map_outputs,
        env,
        base_ctx,
    } = input;
    let mode = step
        .with
        .get("mode")
        .and_then(|v| v.as_str())
        .unwrap_or("concat");

    if mode == "knowledge_points" {
        let mut all_kps: Vec<KnowledgePointPayloadItem> = Vec::new();
        for item_out in map_outputs {
            let candidate = item_out.get("output").unwrap_or(item_out);
            if let Ok(env_kps) = serde_json::from_value::<KnowledgePointsEnvelope>(candidate.clone()) {
                all_kps.extend(env_kps.knowledge_points);
            }
        }

        if map_outputs.len() <= 1 {
            let consolidated = consolidate_kp_items(all_kps);
            return Ok((
                serde_json::to_value(consolidated)?,
                Usage::default(),
                0.0,
            ));
        }

        if let Some(prompt_raw) = step
            .prompt
            .as_deref()
            .or_else(|| step.with.get("prompt").and_then(|v| v.as_str()))
        {
            let mut reduce_ctx = base_ctx.clone();
            if let Some(obj) = reduce_ctx.as_object_mut() {
                obj.insert(
                    "batches_json".to_string(),
                    serde_json::Value::String(serde_json::to_string_pretty(&all_kps)?),
                );
            }
            let template_name = render_inline_template(env, prompt_raw, &reduce_ctx)?;
            let rendered = render_named_template(env, &template_name, &reduce_ctx)?;
            let mut messages = split_system_user_messages(&rendered);

            let target = {
                let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
                resolve_role_target(&conn, state.secrets.as_ref(), ModelRole::Main)?
            };
            let provider = state.llm.provider_for(&target.config, target.model_caps.clone());
            let caps = provider.capabilities(&target.model);
            let max_prompt_tokens = compute_prompt_token_budget(
                providers::effective_context_window(&caps, &target.model),
            );
            if enforce_prompt_token_budget(&mut messages, max_prompt_tokens) {
                log::warn!(
                    "Knowledge-point reduce prompt trimmed to fit model '{}' budget ({} tokens)",
                    target.model,
                    max_prompt_tokens
                );
            }
            let schema = step.with.get("schema").and_then(|v| v.as_str()).map(ToOwned::to_owned);

            let (parsed_val, usage) = complete_json_with_repair(
                provider.as_ref(),
                &target.model,
                &messages,
                caps.json,
                cancel,
                move |raw| validate_json_against_schema(schema.as_deref(), raw),
            )
            .await?;

            let now = now_millis();
            let cost_cny = providers::estimate_usage_cost_cny(
                Some(target.config.kind.as_str()),
                &target.model,
                usage.prompt_tokens,
                usage.completion_tokens,
                now,
            );
            if usage.prompt_tokens > 0 || usage.completion_tokens > 0 {
                let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
                providers::record_usage_for_task(
                    &conn,
                    &target.config.id,
                    &target.model,
                    target.role,
                    &usage,
                    Some(task_id),
                    Some(step_id),
                )?;
            }

            return Ok((parsed_val, usage, cost_cny));
        }

        let consolidated = consolidate_kp_items(all_kps);
        return Ok((
            serde_json::to_value(consolidated)?,
            Usage::default(),
            0.0,
        ));
    }

    if mode == "llm_synthesize" {
        let prompt_raw = step
            .prompt
            .as_deref()
            .or_else(|| step.with.get("prompt").and_then(|v| v.as_str()))
            .ok_or_else(|| {
                AppError::skill_invalid(format!(
                    "Reduce step '{}' with mode 'llm_synthesize' missing prompt",
                    step.id
                ))
            })?;

        let mut mapped_entries: Vec<String> = Vec::with_capacity(map_outputs.len());
        for (i, item_out) in map_outputs.iter().enumerate() {
            let title = item_out
                .get("itemTitle")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .unwrap_or_else(|| format!("Item {}", i + 1));
            let body = match item_out.get("output").unwrap_or(item_out) {
                serde_json::Value::String(s) => s.trim().to_string(),
                serde_json::Value::Null => String::new(),
                other => serde_json::to_string_pretty(other).unwrap_or_default(),
            };
            if !body.is_empty() {
                mapped_entries.push(format!("### [P{}] {title}\n{body}", i + 1));
            }
        }
        let mapped_text = mapped_entries.join("\n\n---\n\n");

        let mut reduce_ctx = base_ctx.clone();
        if let Some(obj) = reduce_ctx.as_object_mut() {
            let outputs_val = serde_json::Value::Array(map_outputs.to_vec());
            obj.insert("mapped_outputs".to_string(), outputs_val.clone());
            obj.insert("mapOutputs".to_string(), outputs_val);
            obj.insert(
                "mapped_count".to_string(),
                serde_json::Value::from(map_outputs.len()),
            );
            obj.insert(
                "mapCount".to_string(),
                serde_json::Value::from(map_outputs.len()),
            );
            obj.insert(
                "mapped_text".to_string(),
                serde_json::Value::String(mapped_text.clone()),
            );
            obj.insert(
                "mappedText".to_string(),
                serde_json::Value::String(mapped_text),
            );
        }

        let role_req = parse_model_role(step.role.as_deref())?;
        let template_name = render_inline_template(env, prompt_raw, &reduce_ctx)?;
        let rendered = render_named_template(env, &template_name, &reduce_ctx)?;
        let out_fmt = step
            .output
            .as_ref()
            .map(|o| o.format.as_str())
            .unwrap_or("text");
        let mut messages = split_system_user_messages(&rendered);
        inject_addon_guidance_into_messages(
            &mut messages,
            step.id.as_str(),
            reduce_ctx.get("skillId").and_then(|v| v.as_str()),
            out_fmt,
            reduce_ctx.get("out_lang").and_then(|v| v.as_str()),
            &rendered,
            reduce_ctx.get("addonGuidance").and_then(|v| v.as_str()),
        );

        let target = {
            let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
            resolve_role_target(&conn, state.secrets.as_ref(), role_req)?
        };
        let provider = state.llm.provider_for(&target.config, target.model_caps.clone());
        let caps = provider.capabilities(&target.model);
        let max_prompt_tokens =
            compute_prompt_token_budget(providers::effective_context_window(&caps, &target.model));
        if enforce_prompt_token_budget(&mut messages, max_prompt_tokens) {
            log::warn!(
                "LLM synthesize reduce prompt trimmed to fit model '{}' budget ({} tokens) on step '{}'",
                target.model,
                max_prompt_tokens,
                step.id
            );
        }

        let schema = step
            .output
            .as_ref()
            .and_then(|o| o.schema.as_deref())
            .or_else(|| step.with.get("schema").and_then(|v| v.as_str()));

        let (output_val, usage) = if out_fmt == "json" {
            let schema_owned = schema.map(ToOwned::to_owned);
            complete_json_with_repair(
                provider.as_ref(),
                &target.model,
                &messages,
                caps.json,
                cancel,
                move |raw| validate_json_against_schema(schema_owned.as_deref(), raw),
            )
            .await?
        } else {
            let out_lang = reduce_ctx.get("out_lang").and_then(|v| v.as_str());
            let (clean_text, u) = complete_text_with_garble_guard(
                provider.as_ref(),
                &target.model,
                messages,
                out_lang,
                step.id.as_str(),
                cancel,
            )
            .await?;
            (serde_json::json!({ "text": clean_text }), u)
        };

        let now = now_millis();
        let cost_cny = providers::estimate_usage_cost_cny(
            Some(target.config.kind.as_str()),
            &target.model,
            usage.prompt_tokens,
            usage.completion_tokens,
            now,
        );
        if usage.prompt_tokens > 0 || usage.completion_tokens > 0 {
            let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
            providers::record_usage_for_task(
                &conn,
                &target.config.id,
                &target.model,
                target.role,
                &usage,
                Some(task_id),
                Some(step_id),
            )?;
        }

        return Ok((output_val, usage, cost_cny));
    }

    let separator = step
        .with
        .get("separator")
        .and_then(|v| v.as_str())
        .unwrap_or("\n\n---\n\n");

    let mut sections_md: Vec<String> = Vec::new();
    for item_out in map_outputs {
        let text_opt = item_out
            .get("output")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        if let Some(txt) = text_opt {
            sections_md.push(txt);
        }
    }

    let merged = sections_md.join(separator);
    Ok((
        serde_json::json!({ "text": merged }),
        Usage::default(),
        0.0,
    ))
}
