use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt;
use serde::Deserialize;
use serde_json::json;
use tokio::sync::{Semaphore, mpsc};
use tokio_util::sync::CancellationToken;

use crate::error::{AppError, AppResult};
use crate::llm::gateway::{
    RetryConfig, map_http_status_error, send_stream_with_retry_limited, send_with_retry_limited,
};
use crate::llm::sse::{SseParser, looks_like_json_body};
use crate::llm::transport::{
    MAX_HTTP_RESPONSE_BYTES, Transport, TransportMethod, TransportRequest,
};
use crate::llm::{
    ChatEvent, ChatMessage, ChatProvider, ChatRole, ChatStreamRequest, CompletionResponse,
    ModelCaps, ModelInfo, MultimodalCompletionRequest, MultimodalContent, MultimodalMessage,
    TextCompletionRequest, ToolCall, ToolChoice, ToolCompletionRequest, ToolCompletionResponse,
    ToolStreamEvent, Usage, VisionContentPart, emit_tool_completion_as_stream_events,
    parse_data_uri,
};
use crate::providers::{ProviderKind, guess_model_caps};

fn gemini_base_url(base_url: &str) -> String {
    let base = base_url.trim().trim_end_matches('/');
    if base.ends_with("/v1beta") || base.ends_with("/v1") {
        base.to_string()
    } else {
        format!("{base}/v1beta")
    }
}

fn gemini_headers(api_key: &str) -> Vec<(String, String)> {
    vec![("x-goog-api-key".to_string(), api_key.to_string())]
}

const MAX_GEMINI_MODEL_PAGES: usize = 20;
const MAX_CACHED_THOUGHT_SIGNATURES: usize = 2048;

type ThoughtSignatureCache = (VecDeque<String>, HashMap<String, String>);

static GEMINI_THOUGHT_SIGNATURES: LazyLock<Mutex<ThoughtSignatureCache>> =
    LazyLock::new(|| Mutex::new((VecDeque::new(), HashMap::new())));

pub(crate) fn record_gemini_thought_signature(call_id: &str, signature: &str) {
    let cid = call_id.trim();
    let sig = signature.trim();
    if cid.is_empty() || sig.is_empty() {
        return;
    }
    let mut guard = GEMINI_THOUGHT_SIGNATURES
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (order, map) = &mut *guard;
    if !map.contains_key(cid) {
        if order.len() >= MAX_CACHED_THOUGHT_SIGNATURES
            && let Some(evicted) = order.pop_front()
        {
            map.remove(&evicted);
        }
        order.push_back(cid.to_string());
    }
    map.insert(cid.to_string(), sig.to_string());
}

pub(crate) fn lookup_gemini_thought_signature(call_id: &str) -> Option<String> {
    let cid = call_id.trim();
    if cid.is_empty() {
        return None;
    }
    let guard = GEMINI_THOUGHT_SIGNATURES
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    guard.1.get(cid).cloned()
}

fn build_text_payload(
    messages: &[ChatMessage],
    json_mode: bool,
    temperature: Option<f32>,
    max_tokens: Option<u32>,
) -> AppResult<serde_json::Value> {
    let mut system_parts = Vec::new();
    let mut contents = Vec::new();

    for msg in messages {
        match msg.role {
            ChatRole::System => {
                if !msg.content.trim().is_empty() {
                    system_parts.push(msg.content.clone());
                }
            }
            ChatRole::User | ChatRole::Tool => {
                push_or_merge_gemini_parts(
                    &mut contents,
                    "user",
                    vec![json!({ "text": msg.content })],
                );
            }
            ChatRole::Assistant => {
                push_or_merge_gemini_parts(
                    &mut contents,
                    "model",
                    vec![json!({ "text": msg.content })],
                );
            }
        }
    }

    if contents.is_empty() {
        return Err(AppError::invalid_input(
            "Gemini requests require at least one non-system message",
        ));
    }

    let mut body = json!({ "contents": contents });
    if !system_parts.is_empty() {
        body["systemInstruction"] = json!({
            "parts": [{ "text": system_parts.join("\n\n") }]
        });
    }

    let mut gen_cfg = serde_json::Map::new();
    if let Some(t) = temperature {
        gen_cfg.insert("temperature".to_string(), json!(t));
    }
    if let Some(mt) = max_tokens {
        gen_cfg.insert("maxOutputTokens".to_string(), json!(mt));
    }
    if json_mode {
        gen_cfg.insert(
            "responseMimeType".to_string(),
            json!("application/json"),
        );
    }
    if !gen_cfg.is_empty() {
        body["generationConfig"] = serde_json::Value::Object(gen_cfg);
    }

    Ok(body)
}

fn build_multimodal_payload(
    messages: &[MultimodalMessage],
    temperature: Option<f32>,
    max_tokens: Option<u32>,
) -> AppResult<serde_json::Value> {
    let mut system_parts = Vec::new();
    let mut contents = Vec::new();

    for msg in messages {
        match msg.role {
            ChatRole::System => match &msg.content {
                MultimodalContent::Text(s) => {
                    if !s.trim().is_empty() {
                        system_parts.push(s.clone());
                    }
                }
                MultimodalContent::Parts(parts) => {
                    for p in parts {
                        if let VisionContentPart::Text { text } = p
                            && !text.trim().is_empty()
                        {
                            system_parts.push(text.clone());
                        }
                    }
                }
            },
            ChatRole::User | ChatRole::Assistant | ChatRole::Tool => {
                let role = if msg.role == ChatRole::Assistant {
                    "model"
                } else {
                    "user"
                };
                let parts = match &msg.content {
                    MultimodalContent::Text(s) => vec![json!({ "text": s })],
                    MultimodalContent::Parts(raw_parts) => {
                        let mut out = Vec::with_capacity(raw_parts.len());
                        for p in raw_parts {
                            match p {
                                VisionContentPart::Text { text } => {
                                    out.push(json!({ "text": text }));
                                }
                                VisionContentPart::ImageUrl { image_url } => {
                                    let Some((mime, data)) = parse_data_uri(&image_url.url) else {
                                        return Err(AppError::invalid_input(
                                            "Gemini multimodal requires base64 data URIs",
                                        ));
                                    };
                                    out.push(json!({
                                        "inlineData": {
                                            "mimeType": mime,
                                            "data": data
                                        }
                                    }));
                                }
                            }
                        }
                        out
                    }
                };
                push_or_merge_gemini_parts(&mut contents, role, parts);
            }
        }
    }

    if contents.is_empty() {
        return Err(AppError::invalid_input(
            "Gemini requests require at least one non-system message",
        ));
    }

    let mut body = json!({ "contents": contents });
    if !system_parts.is_empty() {
        body["systemInstruction"] = json!({
            "parts": [{ "text": system_parts.join("\n\n") }]
        });
    }

    let mut gen_cfg = serde_json::Map::new();
    if let Some(t) = temperature {
        gen_cfg.insert("temperature".to_string(), json!(t));
    }
    if let Some(mt) = max_tokens {
        gen_cfg.insert("maxOutputTokens".to_string(), json!(mt));
    }
    if !gen_cfg.is_empty() {
        body["generationConfig"] = serde_json::Value::Object(gen_cfg);
    }

    Ok(body)
}

fn parse_gemini_args_object(arguments_json: &str) -> serde_json::Value {
    match serde_json::from_str::<serde_json::Value>(arguments_json) {
        Ok(serde_json::Value::Object(map)) => serde_json::Value::Object(map),
        Ok(other) if !other.is_null() => json!({ "value": other }),
        _ => json!({}),
    }
}

fn sanitize_gemini_schema(schema: &serde_json::Value) -> serde_json::Value {
    match schema {
        serde_json::Value::Object(map) => {
            let mut out = serde_json::Map::new();
            for (k, v) in map {
                if k == "$schema" || k == "additionalProperties" {
                    continue;
                }
                out.insert(k.clone(), sanitize_gemini_schema(v));
            }
            serde_json::Value::Object(out)
        }
        serde_json::Value::Array(items) => {
            serde_json::Value::Array(items.iter().map(sanitize_gemini_schema).collect())
        }
        other => other.clone(),
    }
}

fn push_or_merge_gemini_parts(
    contents: &mut Vec<serde_json::Value>,
    role: &'static str,
    parts: Vec<serde_json::Value>,
) {
    if let Some(last) = contents.last_mut()
        && last.get("role").and_then(|r| r.as_str()) == Some(role)
        && let Some(arr) = last.get_mut("parts").and_then(|p| p.as_array_mut())
    {
        arr.extend(parts);
        return;
    }
    contents.push(json!({
        "role": role,
        "parts": parts,
    }));
}

fn build_tool_payload(req: &ToolCompletionRequest) -> AppResult<serde_json::Value> {
    let mut system_parts = Vec::new();
    let mut contents: Vec<serde_json::Value> = Vec::new();
    let mut call_id_to_name: HashMap<String, String> = HashMap::new();

    for msg in &req.messages {
        match msg.role {
            ChatRole::System => {
                if !msg.content.trim().is_empty() {
                    system_parts.push(msg.content.clone());
                }
            }
            ChatRole::User => {
                push_or_merge_gemini_parts(
                    &mut contents,
                    "user",
                    vec![json!({ "text": msg.content })],
                );
            }
            ChatRole::Assistant => {
                let mut parts = Vec::new();
                if !msg.content.is_empty() {
                    parts.push(json!({ "text": msg.content }));
                }
                if let Some(calls) = msg.tool_calls.as_ref() {
                    for tc in calls {
                        call_id_to_name.insert(tc.id.clone(), tc.name.clone());
                        let mut fc_obj = serde_json::Map::new();
                        if !tc.id.trim().is_empty() {
                            fc_obj.insert("id".to_string(), json!(tc.id));
                        }
                        fc_obj.insert("name".to_string(), json!(tc.name));
                        fc_obj.insert("args".to_string(), parse_gemini_args_object(&tc.arguments_json));

                        let mut part_obj = serde_json::Map::new();
                        part_obj.insert("functionCall".to_string(), serde_json::Value::Object(fc_obj));
                        if let Some(sig) = lookup_gemini_thought_signature(&tc.id) {
                            part_obj.insert("thoughtSignature".to_string(), json!(sig));
                        }
                        parts.push(serde_json::Value::Object(part_obj));
                    }
                }
                if parts.is_empty() {
                    parts.push(json!({ "text": "" }));
                }
                push_or_merge_gemini_parts(&mut contents, "model", parts);
            }
            ChatRole::Tool => {
                let fn_name = msg
                    .name
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| {
                        msg.tool_call_id
                            .as_deref()
                            .and_then(|id| call_id_to_name.get(id).map(String::as_str))
                    })
                    .unwrap_or("tool");
                let response_obj = if msg.is_error == Some(true) {
                    json!({ "error": msg.content })
                } else {
                    match serde_json::from_str::<serde_json::Value>(&msg.content) {
                        Ok(serde_json::Value::Object(map)) => serde_json::Value::Object(map),
                        _ => json!({ "result": msg.content }),
                    }
                };
                let mut fr_obj = serde_json::Map::new();
                if let Some(cid) = msg
                    .tool_call_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    fr_obj.insert("id".to_string(), json!(cid));
                }
                fr_obj.insert("name".to_string(), json!(fn_name));
                fr_obj.insert("response".to_string(), response_obj);
                push_or_merge_gemini_parts(
                    &mut contents,
                    "user",
                    vec![json!({
                        "functionResponse": serde_json::Value::Object(fr_obj)
                    })],
                );
            }
        }
    }

    if contents.is_empty() {
        return Err(AppError::invalid_input(
            "Gemini requests require at least one non-system message",
        ));
    }

    let mut body = json!({ "contents": contents });
    if !system_parts.is_empty() {
        body["systemInstruction"] = json!({
            "parts": [{ "text": system_parts.join("\n\n") }]
        });
    }

    if !req.tools.is_empty() {
        let decls: Vec<serde_json::Value> = req
            .tools
            .iter()
            .map(|t| {
                json!({
                    "name": t.name,
                    "description": t.description,
                    "parameters": sanitize_gemini_schema(&t.parameters_schema),
                })
            })
            .collect();
        body["tools"] = json!([{ "functionDeclarations": decls }]);
        body["toolConfig"] = match &req.tool_choice {
            ToolChoice::Auto => json!({
                "functionCallingConfig": { "mode": "AUTO" }
            }),
            ToolChoice::Required => json!({
                "functionCallingConfig": { "mode": "ANY" }
            }),
            ToolChoice::None => json!({
                "functionCallingConfig": { "mode": "NONE" }
            }),
            ToolChoice::Specific(name) => json!({
                "functionCallingConfig": {
                    "mode": "ANY",
                    "allowedFunctionNames": [name],
                }
            }),
        };
    }

    let mut gen_cfg = serde_json::Map::new();
    if let Some(t) = req.temperature {
        gen_cfg.insert("temperature".to_string(), json!(t));
    }
    if let Some(mt) = req.max_tokens {
        gen_cfg.insert("maxOutputTokens".to_string(), json!(mt));
    }
    if !gen_cfg.is_empty() {
        body["generationConfig"] = serde_json::Value::Object(gen_cfg);
    }

    Ok(body)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GeminiModelsResponse {
    #[serde(default)]
    models: Vec<GeminiModelEntry>,
    next_page_token: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GeminiModelEntry {
    name: String,
    #[serde(default)]
    supported_generation_methods: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GeminiResponse {
    #[serde(default)]
    candidates: Vec<GeminiCandidate>,
    usage_metadata: Option<GeminiUsageMetadata>,
    error: Option<GeminiStreamError>,
}

#[derive(Debug, Deserialize)]
struct GeminiStreamError {
    code: Option<u16>,
    message: Option<String>,
    status: Option<String>,
}

fn map_gemini_error(err: GeminiStreamError) -> AppError {
    let msg = err
        .message
        .filter(|m| !m.trim().is_empty())
        .unwrap_or_else(|| "Gemini stream error".to_string());
    if let Some(code) = err.code {
        return map_http_status_error(code, &msg, None);
    }
    match err.status.as_deref() {
        Some("UNAUTHENTICATED" | "PERMISSION_DENIED") => AppError::auth(msg),
        Some("RESOURCE_EXHAUSTED") => AppError::rate_limited(msg),
        _ => AppError::http(msg),
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GeminiCandidate {
    content: Option<GeminiContent>,
    finish_reason: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GeminiContent {
    #[serde(default)]
    parts: Vec<GeminiPart>,
}

#[derive(Debug, Deserialize)]
struct GeminiFunctionCall {
    id: Option<String>,
    name: String,
    args: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GeminiPart {
    text: Option<String>,
    thought: Option<bool>,
    #[serde(alias = "thought_signature")]
    thought_signature: Option<String>,
    function_call: Option<GeminiFunctionCall>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GeminiUsageMetadata {
    prompt_token_count: Option<u64>,
    candidates_token_count: Option<u64>,
    total_token_count: Option<u64>,
}

impl GeminiUsageMetadata {
    fn to_usage(&self) -> Usage {
        let prompt = self.prompt_token_count.unwrap_or(0);
        let completion = self.candidates_token_count.unwrap_or_else(|| {
            self.total_token_count
                .map(|t| t.saturating_sub(prompt))
                .unwrap_or(0)
        });
        Usage {
            prompt_tokens: prompt,
            completion_tokens: completion,
        }
    }
}

pub struct GeminiProvider {
    id: String,
    base_url: String,
    api_key: String,
    model_caps: HashMap<String, ModelCaps>,
    transport: Arc<dyn Transport>,
    limiter: Arc<Semaphore>,
    retry: RetryConfig,
    review: bool,
}

impl GeminiProvider {
    pub fn new(
        id: String,
        base_url: String,
        api_key: String,
        model_caps: HashMap<String, ModelCaps>,
        transport: Arc<dyn Transport>,
        limiter: Arc<Semaphore>,
        retry: RetryConfig,
    ) -> Self {
        Self {
            id,
            base_url,
            api_key,
            model_caps,
            transport,
            limiter,
            retry,
            review: false,
        }
    }

    pub(super) fn with_review_validation(mut self, enabled: bool) -> Self {
        self.review = enabled;
        self
    }

    fn handle_sse_payload<F>(
        payload: &str,
        last_usage: &mut Option<Usage>,
        emit: &mut F,
    ) -> AppResult<()>
    where
        F: FnMut(ChatEvent),
    {
        let trimmed = payload.trim();
        if trimmed.is_empty() || trimmed == "[DONE]" {
            return Ok(());
        }
        let Ok(resp) = serde_json::from_str::<GeminiResponse>(trimmed) else {
            log::debug!("Ignoring non-JSON Gemini SSE chunk: {trimmed}");
            return Ok(());
        };

        if let Some(err) = resp.error {
            return Err(map_gemini_error(err));
        }

        if let Some(meta) = resp.usage_metadata {
            *last_usage = Some(meta.to_usage());
        }

        if let Some(content) = resp.candidates.into_iter().next().and_then(|c| c.content) {
            for part in content.parts {
                if let Some(text) = part.text
                    && !text.is_empty()
                {
                    if part.thought == Some(true) {
                        emit(ChatEvent::Reasoning { content: text });
                    } else {
                        emit(ChatEvent::Delta { content: text });
                    }
                }
            }
        }
        Ok(())
    }

    fn handle_tool_sse_payload(
        payload: &str,
        acc: &mut GeminiToolStreamAcc,
        tx: &mpsc::UnboundedSender<ToolStreamEvent>,
    ) -> AppResult<()> {
        let trimmed = payload.trim();
        if trimmed.is_empty() || trimmed == "[DONE]" {
            return Ok(());
        }
        let Ok(resp) = serde_json::from_str::<GeminiResponse>(trimmed) else {
            log::debug!("Ignoring non-JSON Gemini tool SSE chunk: {trimmed}");
            return Ok(());
        };

        if let Some(err) = resp.error {
            return Err(map_gemini_error(err));
        }

        if let Some(meta) = resp.usage_metadata {
            acc.usage = meta.to_usage();
            let _ = tx.send(ToolStreamEvent::Usage(acc.usage.clone()));
        }

        if let Some(cand) = resp.candidates.into_iter().next() {
            if let Some(fr) = cand.finish_reason.filter(|s| !s.is_empty()) {
                acc.finish_reason = Some(fr);
            }
            if let Some(content) = cand.content {
                for part in content.parts {
                    if let Some(text) = part.text
                        && !text.is_empty()
                    {
                        if part.thought == Some(true) {
                            acc.reasoning.push_str(&text);
                            let _ = tx.send(ToolStreamEvent::ReasoningDelta(text));
                        } else {
                            acc.text.push_str(&text);
                            let _ = tx.send(ToolStreamEvent::TextDelta(text));
                        }
                    }
                    if let Some(fc) = part.function_call {
                        let call_idx = acc.tool_calls.len();
                        let id = fc
                            .id
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or_else(|| format!("gemini_call_{}_{call_idx}", acc.turn_uid));
                        if let Some(sig) = part
                            .thought_signature
                            .filter(|s| !s.trim().is_empty())
                            .or_else(|| acc.pending_thought_sig.take())
                        {
                            record_gemini_thought_signature(&id, &sig);
                        }
                        let args_val = fc.args.unwrap_or_else(|| json!({}));
                        let arguments_json =
                            serde_json::to_string(&args_val).unwrap_or_else(|_| "{}".to_string());
                        acc.tool_calls.push(ToolCall {
                            id: id.clone(),
                            name: fc.name.clone(),
                            arguments_json: arguments_json.clone(),
                        });
                        let _ = tx.send(ToolStreamEvent::ToolCallDelta {
                            index: call_idx,
                            id: Some(id),
                            name: Some(fc.name),
                            arguments_delta: arguments_json,
                        });
                    } else if let Some(sig) =
                        part.thought_signature.filter(|s| !s.trim().is_empty())
                    {
                        acc.pending_thought_sig = Some(sig);
                    }
                }
            }
        }
        Ok(())
    }

    fn parse_non_stream_response(&self, body: &[u8], label: &str) -> AppResult<CompletionResponse> {
        let parsed: GeminiResponse = serde_json::from_slice(body)
            .map_err(|e| AppError::http(format!("Invalid Gemini {label} response: {e}")))?;

        if let Some(err) = parsed.error {
            return Err(map_gemini_error(err));
        }

        let content = parsed
            .candidates
            .into_iter()
            .next()
            // Preserve metered usage, but never let a truncated JSON prefix pass validation.
            .filter(|c| !self.review || c.finish_reason.as_deref().is_none_or(|s| s.eq_ignore_ascii_case("stop")))
            .and_then(|c| c.content)
            .map(|c| {
                c.parts
                    .into_iter()
                    .filter(|p| p.thought != Some(true))
                    .filter_map(|p| p.text)
                    .collect::<Vec<_>>()
                    .join("")
            })
            .unwrap_or_default();

        let usage = parsed.usage_metadata.map(|m| m.to_usage());
        Ok(CompletionResponse { content, usage })
    }

    fn parse_tool_response(&self, body: &[u8]) -> AppResult<ToolCompletionResponse> {
        let parsed: GeminiResponse = serde_json::from_slice(body)
            .map_err(|e| AppError::http(format!("Invalid Gemini tool response: {e}")))?;

        if let Some(err) = parsed.error {
            return Err(map_gemini_error(err));
        }

        let usage = parsed
            .usage_metadata
            .map(|m| m.to_usage())
            .unwrap_or_default();
        let first = parsed.candidates.into_iter().next();
        let finish_reason = first.as_ref().and_then(|c| c.finish_reason.clone());

        let mut text_parts = Vec::new();
        let mut reasoning_parts = Vec::new();
        let mut tool_calls = Vec::new();
        let turn_uid = uuid::Uuid::now_v7().simple().to_string();
        let mut pending_thought_sig: Option<String> = None;

        if let Some(content) = first.and_then(|c| c.content) {
            for (idx, part) in content.parts.into_iter().enumerate() {
                if let Some(text) = part.text
                    && !text.is_empty()
                {
                    if part.thought == Some(true) {
                        reasoning_parts.push(text);
                    } else {
                        text_parts.push(text);
                    }
                }
                if let Some(fc) = part.function_call {
                    let id = fc
                        .id
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_else(|| format!("gemini_call_{turn_uid}_{idx}"));
                    if let Some(sig) = part
                        .thought_signature
                        .filter(|s| !s.trim().is_empty())
                        .or_else(|| pending_thought_sig.take())
                    {
                        record_gemini_thought_signature(&id, &sig);
                    }
                    let args_val = fc.args.unwrap_or_else(|| json!({}));
                    let arguments_json =
                        serde_json::to_string(&args_val).unwrap_or_else(|_| "{}".to_string());
                    tool_calls.push(ToolCall {
                        id,
                        name: fc.name,
                        arguments_json,
                    });
                } else if let Some(sig) = part.thought_signature.filter(|s| !s.trim().is_empty()) {
                    pending_thought_sig = Some(sig);
                }
            }
        }

        let content = if text_parts.is_empty() {
            None
        } else {
            Some(text_parts.join(""))
        };
        let reasoning = if reasoning_parts.is_empty() {
            None
        } else {
            Some(reasoning_parts.join("\n"))
        };

        Ok(ToolCompletionResponse {
            content,
            reasoning,
            tool_calls,
            usage,
            finish_reason,
        })
    }
}

#[async_trait]
impl ChatProvider for GeminiProvider {
    fn id(&self) -> &str {
        &self.id
    }

    fn kind(&self) -> ProviderKind {
        ProviderKind::Gemini
    }

    fn capabilities(&self, model: &str) -> ModelCaps {
        self.model_caps
            .get(model)
            .cloned()
            .unwrap_or_else(|| guess_model_caps(model))
    }

    async fn list_models(&self) -> AppResult<Vec<ModelInfo>> {
        let cancel = CancellationToken::new();
        let base_models_url = format!("{}/models", gemini_base_url(&self.base_url));
        let mut seen = HashSet::new();
        let mut seen_tokens = HashSet::new();
        let mut models = Vec::new();
        let mut page_token: Option<String> = None;

        for _ in 0..MAX_GEMINI_MODEL_PAGES {
            let url = match page_token.as_deref() {
                None => base_models_url.clone(),
                Some(tok) => {
                    if let Ok(mut parsed_url) = reqwest::Url::parse(&base_models_url) {
                        parsed_url.query_pairs_mut().append_pair("pageToken", tok);
                        parsed_url.into()
                    } else {
                        format!("{base_models_url}?pageToken={tok}")
                    }
                }
            };

            let resp = send_with_retry_limited(
                self.transport.as_ref(),
                &self.limiter,
                TransportRequest {
                    method: TransportMethod::Get,
                    url,
                    headers: gemini_headers(&self.api_key),
                    body: None,
                    timeout: Some(Duration::from_secs(20)),
                },
                &self.retry,
                &cancel,
            )
            .await?;

            let parsed: GeminiModelsResponse = serde_json::from_slice(&resp.body)
                .map_err(|e| AppError::http(format!("Invalid Gemini models payload: {e}")))?;

            for entry in parsed.models {
                if !entry.supported_generation_methods.is_empty()
                    && !entry
                        .supported_generation_methods
                        .iter()
                        .any(|m| m == "generateContent")
                {
                    continue;
                }
                let id = entry
                    .name
                    .strip_prefix("models/")
                    .unwrap_or(&entry.name)
                    .to_string();
                if !id.is_empty() && seen.insert(id.clone()) {
                    let caps = self.capabilities(&id);
                    models.push(ModelInfo { id, display_name: None, caps });
                }
            }

            match parsed
                .next_page_token
                .map(|t| t.trim().to_string())
                .filter(|t| !t.is_empty())
            {
                Some(tok) if seen_tokens.insert(tok.clone()) => {
                    page_token = Some(tok);
                }
                _ => break,
            }
        }
        Ok(models)
    }

    async fn chat_stream(
        &self,
        req: ChatStreamRequest,
        cancel: CancellationToken,
        tx: mpsc::UnboundedSender<ChatEvent>,
    ) -> AppResult<Option<Usage>> {
        self.chat_stream_with_idle_timeout(
            req,
            cancel,
            tx,
            crate::llm::transport::SSE_CHUNK_IDLE_TIMEOUT,
        )
        .await
    }

    async fn complete_text(
        &self,
        req: TextCompletionRequest,
        cancel: CancellationToken,
    ) -> AppResult<CompletionResponse> {
        let model_id = req.model.strip_prefix("models/").unwrap_or(&req.model);
        let url = format!(
            "{}/models/{model_id}:generateContent",
            gemini_base_url(&self.base_url)
        );

        let build_req = |use_json: bool| -> AppResult<TransportRequest> {
            let body = build_text_payload(
                &req.messages,
                use_json,
                req.temperature.or(Some(0.2)),
                req.max_tokens,
            )?;
            Ok(TransportRequest {
                method: TransportMethod::Post,
                url: url.clone(),
                headers: gemini_headers(&self.api_key),
                body: Some(body),
                timeout: Some(Duration::from_secs(180)),
            })
        };

        let resp = match send_with_retry_limited(
            self.transport.as_ref(),
            &self.limiter,
            build_req(req.json_mode)?,
            &self.retry,
            &cancel,
        )
        .await
        {
            Ok(r) => r,
            Err(err)
                if req.json_mode
                    && err.code == "http"
                    && (err.message.starts_with("HTTP 400")
                        || err.message.starts_with("HTTP 422")) =>
            {
                send_with_retry_limited(
                    self.transport.as_ref(),
                    &self.limiter,
                    build_req(false)?,
                    &self.retry,
                    &cancel,
                )
                .await?
            }
            Err(err) => return Err(err),
        };

        self.parse_non_stream_response(&resp.body, "text")
    }

    async fn complete_multimodal(
        &self,
        req: MultimodalCompletionRequest,
        cancel: CancellationToken,
    ) -> AppResult<CompletionResponse> {
        let model_id = req.model.strip_prefix("models/").unwrap_or(&req.model);
        let url = format!(
            "{}/models/{model_id}:generateContent",
            gemini_base_url(&self.base_url)
        );
        let body = build_multimodal_payload(&req.messages, req.temperature, req.max_tokens)?;

        let resp = send_with_retry_limited(
            self.transport.as_ref(),
            &self.limiter,
            TransportRequest {
                method: TransportMethod::Post,
                url,
                headers: gemini_headers(&self.api_key),
                body: Some(body),
                timeout: Some(Duration::from_secs(120)),
            },
            &self.retry,
            &cancel,
        )
        .await?;

        self.parse_non_stream_response(&resp.body, "multimodal")
    }

    async fn complete_with_tools(
        &self,
        req: ToolCompletionRequest,
        cancel: CancellationToken,
    ) -> AppResult<ToolCompletionResponse> {
        let model_id = req.model.strip_prefix("models/").unwrap_or(&req.model);
        let url = format!(
            "{}/models/{model_id}:generateContent",
            gemini_base_url(&self.base_url)
        );
        let body = build_tool_payload(&req)?;

        let resp = send_with_retry_limited(
            self.transport.as_ref(),
            &self.limiter,
            TransportRequest {
                method: TransportMethod::Post,
                url,
                headers: gemini_headers(&self.api_key),
                body: Some(body),
                timeout: Some(Duration::from_secs(180)),
            },
            &self.retry,
            &cancel,
        )
        .await?;

        self.parse_tool_response(&resp.body)
    }

    async fn stream_with_tools(
        &self,
        req: ToolCompletionRequest,
        cancel: CancellationToken,
        tx: mpsc::UnboundedSender<ToolStreamEvent>,
    ) -> AppResult<ToolCompletionResponse> {
        self.stream_with_tools_idle_timeout(
            req,
            cancel,
            tx,
            crate::llm::transport::SSE_CHUNK_IDLE_TIMEOUT,
        )
        .await
    }
}

struct GeminiToolStreamAcc {
    text: String,
    reasoning: String,
    tool_calls: Vec<ToolCall>,
    usage: Usage,
    finish_reason: Option<String>,
    turn_uid: String,
    pending_thought_sig: Option<String>,
}

impl GeminiToolStreamAcc {
    fn new() -> Self {
        Self {
            text: String::new(),
            reasoning: String::new(),
            tool_calls: Vec::new(),
            usage: Usage::default(),
            finish_reason: None,
            turn_uid: uuid::Uuid::now_v7().simple().to_string(),
            pending_thought_sig: None,
        }
    }
}

enum GeminiStreamMode {
    Unknown(Vec<u8>),
    Sse,
    Json(Vec<u8>),
}

impl GeminiProvider {
    async fn chat_stream_with_idle_timeout(
        &self,
        req: ChatStreamRequest,
        cancel: CancellationToken,
        tx: mpsc::UnboundedSender<ChatEvent>,
        idle_timeout: Duration,
    ) -> AppResult<Option<Usage>> {
        let body = build_text_payload(&req.messages, false, req.temperature, req.max_tokens)?;
        let model_id = req.model.strip_prefix("models/").unwrap_or(&req.model);
        let url = format!(
            "{}/models/{model_id}:streamGenerateContent?alt=sse",
            gemini_base_url(&self.base_url)
        );

        let (mut stream, _stream_permit) = send_stream_with_retry_limited(
            self.transport.as_ref(),
            &self.limiter,
            TransportRequest {
                method: TransportMethod::Post,
                url,
                headers: gemini_headers(&self.api_key),
                body: Some(body),
                timeout: None,
            },
            &self.retry,
            &cancel,
        )
        .await?;

        let mut parser = SseParser::new();
        let mut last_usage: Option<Usage> = None;
        let mut emit = |ev: ChatEvent| {
            let _ = tx.send(ev);
        };

        loop {
            tokio::select! {
                _ = cancel.cancelled() => {
                    emit(ChatEvent::Done { usage: last_usage.clone() });
                    return Ok(last_usage);
                }
                next = tokio::time::timeout(idle_timeout, stream.next()) => {
                    match next {
                        Ok(Some(Ok(bytes))) => {
                            for payload in parser.try_push(&bytes)? {
                                Self::handle_sse_payload(&payload, &mut last_usage, &mut emit)?;
                            }
                        }
                        Ok(Some(Err(err))) => return Err(err),
                        Ok(None) => break,
                        Err(_) => {
                            return Err(AppError::network(format!(
                                "Gemini SSE stream stalled without chunks for {}s",
                                idle_timeout.as_secs()
                            )));
                        }
                    }
                }
            }
        }

        for payload in parser.finish() {
            Self::handle_sse_payload(&payload, &mut last_usage, &mut emit)?;
        }

        emit(ChatEvent::Done {
            usage: last_usage.clone(),
        });
        Ok(last_usage)
    }

    async fn stream_with_tools_idle_timeout(
        &self,
        req: ToolCompletionRequest,
        cancel: CancellationToken,
        tx: mpsc::UnboundedSender<ToolStreamEvent>,
        idle_timeout: Duration,
    ) -> AppResult<ToolCompletionResponse> {
        if cancel.is_cancelled() {
            return Err(AppError::cancelled("Cancelled"));
        }

        let body = build_tool_payload(&req)?;
        let model_id = req.model.strip_prefix("models/").unwrap_or(&req.model);
        let url = format!(
            "{}/models/{model_id}:streamGenerateContent?alt=sse",
            gemini_base_url(&self.base_url)
        );

        let (mut stream, _stream_permit) = send_stream_with_retry_limited(
            self.transport.as_ref(),
            &self.limiter,
            TransportRequest {
                method: TransportMethod::Post,
                url,
                headers: gemini_headers(&self.api_key),
                body: Some(body),
                timeout: None,
            },
            &self.retry,
            &cancel,
        )
        .await?;

        let mut mode = GeminiStreamMode::Unknown(Vec::new());
        let mut parser = SseParser::new();
        let mut acc = GeminiToolStreamAcc::new();

        loop {
            tokio::select! {
                _ = cancel.cancelled() => {
                    return Err(AppError::cancelled("Cancelled"));
                }
                next = tokio::time::timeout(idle_timeout, stream.next()) => {
                    match next {
                        Ok(Some(Ok(bytes))) => {
                            let mut sse_bytes_to_parse: Option<Vec<u8>> = None;
                            match &mut mode {
                                GeminiStreamMode::Unknown(pending) => {
                                    if pending.len().saturating_add(bytes.len()) > MAX_HTTP_RESPONSE_BYTES {
                                        return Err(AppError::http(format!(
                                            "Gemini stream response exceeded {MAX_HTTP_RESPONSE_BYTES} byte limit"
                                        )));
                                    }
                                    pending.extend_from_slice(&bytes);
                                    match looks_like_json_body(pending) {
                                        None => {}
                                        Some(true) => {
                                            let buf = std::mem::take(pending);
                                            mode = GeminiStreamMode::Json(buf);
                                        }
                                        Some(false) => {
                                            let buf = std::mem::take(pending);
                                            mode = GeminiStreamMode::Sse;
                                            sse_bytes_to_parse = Some(buf);
                                        }
                                    }
                                }
                                GeminiStreamMode::Json(buf) => {
                                    if buf.len().saturating_add(bytes.len()) > MAX_HTTP_RESPONSE_BYTES {
                                        return Err(AppError::http(format!(
                                            "Gemini stream response exceeded {MAX_HTTP_RESPONSE_BYTES} byte limit"
                                        )));
                                    }
                                    buf.extend_from_slice(&bytes);
                                }
                                GeminiStreamMode::Sse => {
                                    sse_bytes_to_parse = Some(bytes.to_vec());
                                }
                            }

                            if let Some(chunk_bytes) = sse_bytes_to_parse {
                                for payload in parser.try_push(&chunk_bytes)? {
                                    Self::handle_tool_sse_payload(&payload, &mut acc, &tx)?;
                                }
                            }
                        }
                        Ok(Some(Err(err))) => return Err(err),
                        Ok(None) => break,
                        Err(_) => {
                            return Err(AppError::network(format!(
                                "Gemini SSE tool stream stalled without chunks for {}s",
                                idle_timeout.as_secs()
                            )));
                        }
                    }
                }
            }
        }

        match mode {
            GeminiStreamMode::Json(raw) => {
                let resp = self.parse_tool_response(&raw)?;
                emit_tool_completion_as_stream_events(&resp, &tx);
                return Ok(resp);
            }
            GeminiStreamMode::Unknown(raw) => {
                if !raw.is_empty() && looks_like_json_body(&raw) == Some(true) {
                    let resp = self.parse_tool_response(&raw)?;
                    emit_tool_completion_as_stream_events(&resp, &tx);
                    return Ok(resp);
                }
            }
            GeminiStreamMode::Sse => {
                for payload in parser.finish() {
                    Self::handle_tool_sse_payload(&payload, &mut acc, &tx)?;
                }
            }
        }

        let _ = tx.send(ToolStreamEvent::Done(acc.finish_reason.clone()));
        Ok(ToolCompletionResponse {
            content: (!acc.text.is_empty()).then_some(acc.text),
            reasoning: (!acc.reasoning.is_empty()).then_some(acc.reasoning),
            tool_calls: acc.tool_calls,
            usage: acc.usage,
            finish_reason: acc.finish_reason,
        })
    }
}

#[cfg(test)]
mod tests {
    use wiremock::matchers::{body_partial_json, header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::llm::{ImageUrlDetail, ToolChatMessage};
    use crate::llm::transport::DirectHttpTransport;

    fn make_gemini(uri: &str) -> GeminiProvider {
        GeminiProvider::new(
            "gem-1".to_string(),
            uri.to_string(),
            "AIza-test".to_string(),
            HashMap::new(),
            Arc::new(DirectHttpTransport::new(crate::http_client())),
            Arc::new(Semaphore::new(4)),
            RetryConfig::no_retry(),
        )
    }

    #[tokio::test]
    async fn chat_stream_maps_system_model_role_thought_and_usage() {
        let server = MockServer::start().await;
        let sse = concat!(
            "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"Thinking...\",\"thought\":true}]}}]}\n\n",
            "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"Final answer\"}]}}],\"usageMetadata\":{\"promptTokenCount\":14,\"candidatesTokenCount\":7}}\n\n"
        );

        Mock::given(method("POST"))
            .and(path("/v1beta/models/gemini-2.5-flash:streamGenerateContent"))
            .and(query_param("alt", "sse"))
            .and(header("x-goog-api-key", "AIza-test"))
            .and(body_partial_json(serde_json::json!({
                "systemInstruction": {"parts": [{"text": "System rule"}]},
                "contents": [
                    {"role": "user", "parts": [{"text": "Hi"}]},
                    {"role": "model", "parts": [{"text": "Hello"}]},
                    {"role": "user", "parts": [{"text": "Solve"}]}
                ]
            })))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(sse),
            )
            .mount(&server)
            .await;

        let provider = make_gemini(&server.uri());
        let (tx, mut rx) = mpsc::unbounded_channel();
        let usage = provider
            .chat_stream(
                ChatStreamRequest {
                    model: "gemini-2.5-flash".to_string(),
                    messages: vec![
                        ChatMessage {
                            role: ChatRole::System,
                            content: "System rule".to_string(),
                        },
                        ChatMessage {
                            role: ChatRole::User,
                            content: "Hi".to_string(),
                        },
                        ChatMessage {
                            role: ChatRole::Assistant,
                            content: "Hello".to_string(),
                        },
                        ChatMessage {
                            role: ChatRole::User,
                            content: "Solve".to_string(),
                        },
                    ],
                    temperature: None,
                    max_tokens: None,
                },
                CancellationToken::new(),
                tx,
            )
            .await
            .unwrap();

        let expected = Usage {
            prompt_tokens: 14,
            completion_tokens: 7,
        };
        assert_eq!(usage, Some(expected.clone()));

        let mut events = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            events.push(ev);
        }
        assert_eq!(
            events,
            vec![
                ChatEvent::Reasoning {
                    content: "Thinking...".to_string()
                },
                ChatEvent::Delta {
                    content: "Final answer".to_string()
                },
                ChatEvent::Done {
                    usage: Some(expected)
                },
            ]
        );
    }

    #[tokio::test]
    async fn complete_text_json_mode_and_multimodal_inline_data() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1beta/models/gemini-2.5-pro:generateContent"))
            .and(header("x-goog-api-key", "AIza-test"))
            .and(body_partial_json(serde_json::json!({
                "generationConfig": { "responseMimeType": "application/json" }
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "candidates": [{
                    "content": {
                        "parts": [
                            {"text": "hidden thought", "thought": true},
                            {"text": "{\"ok\":true}"}
                        ]
                    }
                }],
                "usageMetadata": {"promptTokenCount": 20, "candidatesTokenCount": 6}
            })))
            .mount(&server)
            .await;

        let provider = make_gemini(&server.uri());
        let resp = provider
            .complete_text(
                TextCompletionRequest {
                    model: "gemini-2.5-pro".to_string(),
                    messages: vec![ChatMessage {
                        role: ChatRole::User,
                        content: "JSON please".to_string(),
                    }],
                    json_mode: true,
                    temperature: None,
                    max_tokens: None,
                },
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(resp.content, "{\"ok\":true}");

        server.reset().await;
        Mock::given(method("POST"))
            .and(path("/v1beta/models/gemini-2.5-flash:generateContent"))
            .and(body_partial_json(serde_json::json!({
                "contents": [{
                    "role": "user",
                    "parts": [
                        {"text": "Read diagram"},
                        {"inlineData": {"mimeType": "image/jpeg", "data": "WFlZ"}}
                    ]
                }]
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "candidates": [{"content": {"parts": [{"text": "Graph summary"}]}}],
                "usageMetadata": {"promptTokenCount": 40, "candidatesTokenCount": 8}
            })))
            .mount(&server)
            .await;

        let mm = provider
            .complete_multimodal(
                MultimodalCompletionRequest {
                    model: "gemini-2.5-flash".to_string(),
                    messages: vec![MultimodalMessage {
                        role: ChatRole::User,
                        content: MultimodalContent::Parts(vec![
                            VisionContentPart::Text {
                                text: "Read diagram".to_string(),
                            },
                            VisionContentPart::ImageUrl {
                                image_url: ImageUrlDetail {
                                    url: "data:image/jpeg;base64,WFlZ".to_string(),
                                },
                            },
                        ]),
                    }],
                    temperature: None,
                    max_tokens: None,
                },
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(mm.content, "Graph summary");
    }

    #[tokio::test]
    async fn list_models_filters_generate_content_and_strips_prefix() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1beta/models"))
            .and(header("x-goog-api-key", "AIza-test"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "models": [
                    {
                        "name": "models/gemini-2.5-flash",
                        "supportedGenerationMethods": ["generateContent", "countTokens"]
                    },
                    {
                        "name": "models/text-embedding-004",
                        "supportedGenerationMethods": ["embedContent"]
                    }
                ]
            })))
            .mount(&server)
            .await;

        let provider = make_gemini(&server.uri());
        let models = provider.list_models().await.unwrap();
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, "gemini-2.5-flash");
        assert!(models[0].caps.reasoning);
        assert_eq!(models[0].caps.context_window, Some(1_000_000));
    }

    #[tokio::test]
    async fn chat_stream_returns_error_on_midstream_error_payload() {
        let server = MockServer::start().await;
        let sse = concat!(
            "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"Partial\"}]}}]}\n\n",
            "data: {\"error\":{\"code\":500,\"message\":\"Internal Gemini stream failure\",\"status\":\"INTERNAL\"}}\n\n"
        );

        Mock::given(method("POST"))
            .and(path("/v1beta/models/gemini-2.5-flash:streamGenerateContent"))
            .and(query_param("alt", "sse"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(sse),
            )
            .mount(&server)
            .await;

        let provider = make_gemini(&server.uri());
        let (tx, mut rx) = mpsc::unbounded_channel();
        let err = provider
            .chat_stream(
                ChatStreamRequest {
                    model: "gemini-2.5-flash".to_string(),
                    messages: vec![ChatMessage {
                        role: ChatRole::User,
                        content: "Hi".to_string(),
                    }],
                    temperature: None,
                    max_tokens: None,
                },
                CancellationToken::new(),
                tx,
            )
            .await
            .unwrap_err();

        assert_eq!(err.code, "http");
        assert!(err.message.contains("Internal Gemini stream failure"));

        let mut events = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            events.push(ev);
        }
        assert_eq!(
            events,
            vec![ChatEvent::Delta {
                content: "Partial".to_string()
            }]
        );
    }

    #[tokio::test]
    async fn chat_stream_errors_on_stalled_sse_chunk_idle_timeout() {
        use async_trait::async_trait;
        use tokio::sync::Semaphore;

        use crate::llm::gateway::RetryConfig;
        use crate::llm::transport::{ByteStream, Transport, TransportResponse};

        struct StalledStreamTransport;

        #[async_trait]
        impl Transport for StalledStreamTransport {
            async fn send(&self, _req: TransportRequest) -> AppResult<TransportResponse> {
                unreachable!()
            }
            async fn send_stream(
                &self,
                _req: TransportRequest,
                _cancel: CancellationToken,
            ) -> AppResult<ByteStream> {
                Ok(Box::pin(futures_util::stream::pending()))
            }
        }

        let provider = GeminiProvider::new(
            "gem1".to_string(),
            "http://127.0.0.1:1".to_string(),
            "sk-gem".to_string(),
            HashMap::new(),
            Arc::new(StalledStreamTransport),
            Arc::new(Semaphore::new(2)),
            RetryConfig::no_retry(),
        );
        let (tx, _rx) = mpsc::unbounded_channel();
        let err = provider
            .chat_stream_with_idle_timeout(
                ChatStreamRequest {
                    model: "gemini-2.5-flash".to_string(),
                    messages: vec![ChatMessage {
                        role: ChatRole::User,
                        content: "hi".to_string(),
                    }],
                    temperature: None,
                    max_tokens: None,
                },
                CancellationToken::new(),
                tx,
                Duration::from_millis(80),
            )
            .await
            .unwrap_err();
        assert_eq!(err.code, "network");
        assert!(err.message.contains("stalled"));
    }

    #[tokio::test]
    async fn complete_with_tools_serializes_gemini_declarations_and_parses_function_call() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1beta/models/gemini-2.5-flash:generateContent"))
            .and(header("x-goog-api-key", "AIza-test"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "candidates": [{
                    "finishReason": "STOP",
                    "content": {
                        "role": "model",
                        "parts": [
                            { "text": "Need the paper summary.", "thought": true },
                            {
                                "functionCall": {
                                    "name": "read_paper_summary",
                                    "args": { "paperId": "paper-42" }
                                }
                            }
                        ]
                    }
                }],
                "usageMetadata": {
                    "promptTokenCount": 74,
                    "candidatesTokenCount": 21
                }
            })))
            .mount(&server)
            .await;

        let provider = make_gemini(&server.uri());
        let resp = provider
            .complete_with_tools(
                ToolCompletionRequest {
                    model: "gemini-2.5-flash".to_string(),
                    messages: vec![
                        ToolChatMessage::system("Scout literature systematically."),
                        ToolChatMessage::user("Find RLHF papers"),
                        ToolChatMessage::assistant_tool_calls(
                            "",
                            vec![ToolCall {
                                id: "g1".to_string(),
                                name: "search_academic_providers".to_string(),
                                arguments_json: "{\"query\":\"RLHF alignment\"}".to_string(),
                            }],
                        ),
                        ToolChatMessage::tool_result(
                            "g1",
                            "search_academic_providers",
                            "{\"hits\":[{\"paperId\":\"paper-42\"}]}",
                            false,
                        ),
                    ],
                    tools: vec![crate::llm::ToolDef {
                        name: "read_paper_summary".to_string(),
                        description: "Read paper abstract and metadata".to_string(),
                        parameters_schema: json!({
                            "$schema": "https://json-schema.org/draft/2020-12/schema",
                            "type": "object",
                            "additionalProperties": false,
                            "properties": {
                                "paperId": { "type": "string" }
                            },
                            "required": ["paperId"]
                        }),
                    }],
                    tool_choice: ToolChoice::Specific("read_paper_summary".to_string()),
                    temperature: Some(0.2),
                    max_tokens: Some(1024),
                },
                CancellationToken::new(),
            )
            .await
            .unwrap();

        assert_eq!(resp.content, None);
        assert_eq!(resp.reasoning.as_deref(), Some("Need the paper summary."));
        assert_eq!(resp.finish_reason.as_deref(), Some("STOP"));
        assert_eq!(resp.tool_calls.len(), 1);
        assert_eq!(resp.tool_calls[0].name, "read_paper_summary");
        let parsed_args: serde_json::Value =
            serde_json::from_str(&resp.tool_calls[0].arguments_json).unwrap();
        assert_eq!(parsed_args["paperId"], "paper-42");
        assert_eq!(
            resp.usage,
            Usage {
                prompt_tokens: 74,
                completion_tokens: 21
            }
        );

        let recorded = server.received_requests().await.unwrap();
        assert_eq!(recorded.len(), 1);
        let body: serde_json::Value = serde_json::from_slice(&recorded[0].body).unwrap();
        assert_eq!(
            body["tools"][0]["functionDeclarations"][0]["name"],
            "read_paper_summary"
        );
        // Ensure $schema and additionalProperties were stripped for Gemini compatibility
        assert!(
            body["tools"][0]["functionDeclarations"][0]["parameters"]
                .get("$schema")
                .is_none()
        );
        assert!(
            body["tools"][0]["functionDeclarations"][0]["parameters"]
                .get("additionalProperties")
                .is_none()
        );
        assert_eq!(
            body["toolConfig"]["functionCallingConfig"]["mode"],
            "ANY"
        );
        assert_eq!(
            body["toolConfig"]["functionCallingConfig"]["allowedFunctionNames"],
            json!(["read_paper_summary"])
        );
        assert_eq!(body["contents"][1]["role"], "model");
        assert_eq!(
            body["contents"][1]["parts"][0]["functionCall"]["name"],
            "search_academic_providers"
        );
        assert_eq!(body["contents"][2]["role"], "user");
        assert_eq!(
            body["contents"][2]["parts"][0]["functionResponse"]["name"],
            "search_academic_providers"
        );
        assert_eq!(
            body["contents"][2]["parts"][0]["functionResponse"]["response"]["hits"][0]["paperId"],
            "paper-42"
        );
        assert_eq!(body["contents"][1]["parts"][0]["functionCall"]["id"], "g1");
        assert_eq!(
            body["contents"][2]["parts"][0]["functionResponse"]["id"],
            "g1"
        );
    }

    #[tokio::test]
    async fn preserves_thought_signature_merges_consecutive_roles_and_paginates_models() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use wiremock::{Request, Respond};

        // 1. Consecutive same-role messages merge in both text and multimodal payloads
        let text_body = build_text_payload(
            &[
                ChatMessage::user("Part A"),
                ChatMessage::user("Part B"),
                ChatMessage::assistant("Reply 1"),
                ChatMessage::assistant("Reply 2"),
            ],
            false,
            None,
            None,
        )
        .unwrap();
        let text_contents = text_body["contents"].as_array().unwrap();
        assert_eq!(text_contents.len(), 2);
        assert_eq!(text_contents[0]["parts"].as_array().unwrap().len(), 2);
        assert_eq!(text_contents[1]["parts"].as_array().unwrap().len(), 2);

        let mm_body = build_multimodal_payload(
            &[
                MultimodalMessage {
                    role: ChatRole::User,
                    content: MultimodalContent::Text("Prompt".to_string()),
                },
                MultimodalMessage {
                    role: ChatRole::User,
                    content: MultimodalContent::Parts(vec![VisionContentPart::ImageUrl {
                        image_url: ImageUrlDetail {
                            url: "data:image/png;base64,QUJD".to_string(),
                        },
                    }]),
                },
            ],
            None,
            None,
        )
        .unwrap();
        let mm_contents = mm_body["contents"].as_array().unwrap();
        assert_eq!(mm_contents.len(), 1);
        assert_eq!(mm_contents[0]["parts"].as_array().unwrap().len(), 2);

        // 2. Round-trip thoughtSignature + call id across 2 tool rounds
        let server = MockServer::start().await;
        let round_calls = Arc::new(AtomicUsize::new(0));
        struct TwoRoundGemini(Arc<AtomicUsize>);
        impl Respond for TwoRoundGemini {
            fn respond(&self, _req: &Request) -> ResponseTemplate {
                let n = self.0.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    ResponseTemplate::new(200).set_body_json(json!({
                        "candidates": [{
                            "finishReason": "STOP",
                            "content": {
                                "role": "model",
                                "parts": [{
                                    "functionCall": {
                                        "id": "fc_sig_1",
                                        "name": "rag_search_scope",
                                        "args": { "query": "fft" }
                                    },
                                    "thoughtSignature": "OPAQUE_SIG_XYZ_99"
                                }]
                            }
                        }]
                    }))
                } else {
                    ResponseTemplate::new(200).set_body_json(json!({
                        "candidates": [{
                            "finishReason": "STOP",
                            "content": {
                                "role": "model",
                                "parts": [{ "text": "Done with signature." }]
                            }
                        }]
                    }))
                }
            }
        }
        Mock::given(method("POST"))
            .and(path("/v1beta/models/gemini-2.5-pro:generateContent"))
            .respond_with(TwoRoundGemini(Arc::clone(&round_calls)))
            .mount(&server)
            .await;

        let provider = make_gemini(&server.uri());
        let r1 = provider
            .complete_with_tools(
                ToolCompletionRequest {
                    model: "gemini-2.5-pro".to_string(),
                    messages: vec![ToolChatMessage::user("Explain FFT")],
                    tools: vec![],
                    tool_choice: ToolChoice::Auto,
                    temperature: None,
                    max_tokens: None,
                },
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(r1.tool_calls[0].id, "fc_sig_1");

        let _r2 = provider
            .complete_with_tools(
                ToolCompletionRequest {
                    model: "gemini-2.5-pro".to_string(),
                    messages: vec![
                        ToolChatMessage::user("Explain FFT"),
                        ToolChatMessage::assistant_tool_calls("", r1.tool_calls.clone()),
                        ToolChatMessage::tool_result("fc_sig_1", "rag_search_scope", "chunk", false),
                    ],
                    tools: vec![],
                    tool_choice: ToolChoice::Auto,
                    temperature: None,
                    max_tokens: None,
                },
                CancellationToken::new(),
            )
            .await
            .unwrap();

        let recorded = server.received_requests().await.unwrap();
        let req2_body: serde_json::Value = serde_json::from_slice(&recorded[1].body).unwrap();
        assert_eq!(
            req2_body["contents"][1]["parts"][0]["thoughtSignature"],
            "OPAQUE_SIG_XYZ_99"
        );
        assert_eq!(
            req2_body["contents"][1]["parts"][0]["functionCall"]["id"],
            "fc_sig_1"
        );
        assert_eq!(
            req2_body["contents"][2]["parts"][0]["functionResponse"]["id"],
            "fc_sig_1"
        );

        // 3. list_models consumes nextPageToken across pages
        server.reset().await;
        struct PagedGeminiModels;
        impl Respond for PagedGeminiModels {
            fn respond(&self, req: &Request) -> ResponseTemplate {
                if req.url.query() == Some("pageToken=tok2") {
                    ResponseTemplate::new(200).set_body_json(json!({
                        "models": [{
                            "name": "models/gemini-2.5-pro",
                            "supportedGenerationMethods": ["generateContent"]
                        }]
                    }))
                } else {
                    ResponseTemplate::new(200).set_body_json(json!({
                        "models": [{
                            "name": "models/gemini-2.5-flash",
                            "supportedGenerationMethods": ["generateContent"]
                        }],
                        "nextPageToken": "tok2"
                    }))
                }
            }
        }
        Mock::given(method("GET"))
            .and(path("/v1beta/models"))
            .respond_with(PagedGeminiModels)
            .mount(&server)
            .await;

        let all_models = provider.list_models().await.unwrap();
        let ids: Vec<&str> = all_models.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, vec!["gemini-2.5-flash", "gemini-2.5-pro"]);
    }

    #[tokio::test]
    async fn stream_with_tools_handles_thought_text_function_call_signature_and_usage() {
        let server = MockServer::start().await;
        let sse = concat!(
            "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"Reasoning step\",\"thought\":true}]}}]}\n\n",
            "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"Looking up facts.\",\"thoughtSignature\":\"SIG_STREAM_77\"}]}}]}\n\n",
            "data: {\"candidates\":[{\"content\":{\"parts\":[{\"functionCall\":{\"id\":\"fc_stream_1\",\"name\":\"lookup_result_facts\",\"args\":{\"factCodes\":[\"N001\"]}}}]},\"finishReason\":\"STOP\"}],\"usageMetadata\":{\"promptTokenCount\":33,\"candidatesTokenCount\":14}}\n\n"
        );

        Mock::given(method("POST"))
            .and(path("/v1beta/models/gemini-2.5-pro:streamGenerateContent"))
            .and(query_param("alt", "sse"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(sse),
            )
            .mount(&server)
            .await;

        let provider = make_gemini(&server.uri());
        let (tx, mut rx) = mpsc::unbounded_channel();
        let resp = provider
            .stream_with_tools(
                ToolCompletionRequest {
                    model: "gemini-2.5-pro".to_string(),
                    messages: vec![ToolChatMessage::user("Lookup N001")],
                    tools: vec![crate::llm::ToolDef {
                        name: "lookup_result_facts".to_string(),
                        description: "Lookup facts".to_string(),
                        parameters_schema: json!({"type": "object"}),
                    }],
                    tool_choice: ToolChoice::Auto,
                    temperature: Some(0.1),
                    max_tokens: Some(512),
                },
                CancellationToken::new(),
                tx,
            )
            .await
            .unwrap();

        assert_eq!(resp.reasoning.as_deref(), Some("Reasoning step"));
        assert_eq!(resp.content.as_deref(), Some("Looking up facts."));
        assert_eq!(resp.finish_reason.as_deref(), Some("STOP"));
        assert_eq!(resp.usage, Usage { prompt_tokens: 33, completion_tokens: 14 });
        assert_eq!(resp.tool_calls.len(), 1);
        assert_eq!(resp.tool_calls[0].id, "fc_stream_1");
        assert_eq!(resp.tool_calls[0].name, "lookup_result_facts");
        assert_eq!(
            lookup_gemini_thought_signature("fc_stream_1").as_deref(),
            Some("SIG_STREAM_77")
        );

        let mut events = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            events.push(ev);
        }
        assert!(events.contains(&ToolStreamEvent::ReasoningDelta("Reasoning step".to_string())));
        assert!(events.contains(&ToolStreamEvent::TextDelta("Looking up facts.".to_string())));
        assert!(events.contains(&ToolStreamEvent::Done(Some("STOP".to_string()))));
    }
}
