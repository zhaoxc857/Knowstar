use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use tokio::sync::{Semaphore, mpsc};
use tokio_util::sync::CancellationToken;

use crate::error::{AppError, AppResult};
use crate::llm::gateway::{
    RetryConfig, map_http_status_error, send_stream_with_retry_limited, send_with_retry,
    send_with_retry_limited,
};
use crate::llm::sse::{SseParser, looks_like_json_body};
use crate::llm::transport::{
    DirectHttpTransport, MAX_HTTP_RESPONSE_BYTES, Transport, TransportMethod, TransportRequest,
};
use crate::llm::{
    ChatEvent, ChatMessage, ChatProvider, ChatRole, ChatStreamRequest, CompletionResponse,
    ModelCaps, ModelInfo, MultimodalCompletionRequest, MultimodalMessage, TextCompletionRequest,
    ToolCall, ToolChatMessage, ToolChoice, ToolCompletionRequest, ToolCompletionResponse, ToolDef,
    ToolStreamEvent, Usage, emit_tool_completion_as_stream_events,
};
use crate::providers::{ProviderKind, guess_model_caps};

pub(crate) mod ollama;

#[derive(Debug, Deserialize)]
struct ModelsResponse {
    #[serde(default)]
    data: Vec<ModelEntry>,
    #[serde(default)]
    models: Vec<LocalTagModelEntry>,
}

#[derive(Debug, Deserialize)]
struct ModelEntry {
    id: String,
}

#[derive(Debug, Deserialize)]
struct LocalTagModelEntry {
    name: Option<String>,
    model: Option<String>,
    id: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize)]
struct StreamOptions {
    include_usage: bool,
}

#[derive(Debug, Serialize)]
struct ChatCompletionRequest<'a> {
    model: &'a str,
    messages: &'a [ChatMessage],
    stream: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning_effort: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stream_options: Option<StreamOptions>,
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_completion_tokens: Option<u32>,
}

#[derive(Debug, Deserialize)]
struct WireErrorDetail {
    message: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    code: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum WireStreamError {
    Detail(WireErrorDetail),
    Message(String),
}

fn map_wire_stream_error(err: WireStreamError) -> AppError {
    match err {
        WireStreamError::Message(msg) => {
            let clean = msg.trim();
            AppError::http(if clean.is_empty() {
                "Upstream stream error".to_string()
            } else {
                clean.to_string()
            })
        }
        WireStreamError::Detail(detail) => {
            let msg = detail
                .message
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("Upstream stream error")
                .to_string();
            let numeric_code = detail.code.as_ref().and_then(|v| {
                v.as_u64()
                    .and_then(|n| u16::try_from(n).ok())
                    .or_else(|| v.as_str().and_then(|s| s.trim().parse::<u16>().ok()))
            });
            if let Some(status) = numeric_code.filter(|c| (400..=599).contains(c)) {
                return map_http_status_error(status, &msg, None);
            }
            let code_hint = detail
                .code
                .as_ref()
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_ascii_lowercase();
            let kind_hint = detail.kind.unwrap_or_default().to_ascii_lowercase();
            let combined = format!("{kind_hint} {code_hint}");
            if combined.contains("auth")
                || combined.contains("invalid_api_key")
                || combined.contains("permission")
                || combined.contains("unauthorized")
            {
                AppError::auth(msg)
            } else if combined.contains("rate_limit")
                || combined.contains("insufficient_quota")
                || combined.contains("too_many_requests")
            {
                AppError::rate_limited(msg)
            } else {
                AppError::http(msg)
            }
        }
    }
}

pub(crate) fn is_openai_native_reasoning_model(model: &str) -> bool {
    let lower = model.trim().to_ascii_lowercase();
    if lower.is_empty() || lower.contains("deepseek") {
        return false;
    }
    let leaf = lower.rsplit('/').next().unwrap_or(&lower);
    for prefix in ["o1", "o3", "o4", "gpt-5"] {
        if leaf == prefix
            || leaf
                .strip_prefix(prefix)
                .is_some_and(|rest| rest.starts_with(['-', '_', '.', ':']))
        {
            return true;
        }
    }
    for seg in ["gpt-5-", "gpt-5_", "gpt-5."] {
        if lower.contains(&format!("-{seg}")) || lower.contains(&format!("_{seg}")) {
            return true;
        }
    }
    lower.ends_with("-gpt-5") || lower.ends_with("_gpt-5")
}

#[derive(Debug, Deserialize)]
struct ChatChunk {
    #[serde(default)]
    choices: Vec<ChunkChoice>,
    usage: Option<ChunkUsage>,
    error: Option<WireStreamError>,
}

#[derive(Debug, Deserialize)]
struct ChunkChoice {
    delta: Option<ChunkDelta>,
}

#[derive(Debug, Deserialize)]
struct ChunkDelta {
    content: Option<String>,
    reasoning_content: Option<String>,
    reasoning: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ChunkUsage {
    prompt_tokens: Option<u64>,
    completion_tokens: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct ToolChunkFunctionDelta {
    name: Option<String>,
    arguments: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ToolChunkCallDelta {
    index: Option<usize>,
    id: Option<String>,
    function: Option<ToolChunkFunctionDelta>,
}

#[derive(Debug, Deserialize)]
struct ToolChunkDelta {
    content: Option<String>,
    reasoning_content: Option<String>,
    reasoning: Option<String>,
    tool_calls: Option<Vec<ToolChunkCallDelta>>,
}

#[derive(Debug, Deserialize)]
struct ToolChunkChoice {
    delta: Option<ToolChunkDelta>,
    finish_reason: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ToolChatChunk {
    #[serde(default)]
    choices: Vec<ToolChunkChoice>,
    usage: Option<ChunkUsage>,
    error: Option<WireStreamError>,
}

#[derive(Default)]
struct OpenAiToolStreamAcc {
    text: String,
    reasoning: String,
    tool_calls: BTreeMap<usize, (String, String, String)>,
    usage: Usage,
    finish_reason: Option<String>,
    emitted_any: bool,
}

enum IncomingStreamMode {
    Unknown(Vec<u8>),
    Sse,
    Json(Vec<u8>),
}

fn handle_tool_sse_payload(
    payload: &str,
    acc: &mut OpenAiToolStreamAcc,
    tx: &mpsc::UnboundedSender<ToolStreamEvent>,
) -> AppResult<bool> {
    let trimmed = payload.trim();
    if trimmed.is_empty() {
        return Ok(false);
    }
    if trimmed == "[DONE]" {
        return Ok(true);
    }

    let Ok(chunk) = serde_json::from_str::<ToolChatChunk>(trimmed) else {
        log::debug!("Ignoring non-JSON tool SSE chunk: {trimmed}");
        return Ok(false);
    };

    if let Some(err) = chunk.error {
        return Err(map_wire_stream_error(err));
    }

    if let Some(usage) = chunk.usage {
        acc.usage = Usage {
            prompt_tokens: usage.prompt_tokens.unwrap_or(0),
            completion_tokens: usage.completion_tokens.unwrap_or(0),
        };
        let _ = tx.send(ToolStreamEvent::Usage(acc.usage.clone()));
    }

    if let Some(choice) = chunk.choices.into_iter().next() {
        if let Some(fr) = choice.finish_reason.filter(|s| !s.is_empty()) {
            acc.finish_reason = Some(fr);
        }
        if let Some(delta) = choice.delta {
            let reasoning_opt = delta
                .reasoning_content
                .filter(|s| !s.is_empty())
                .or_else(|| delta.reasoning.filter(|s| !s.is_empty()));
            if let Some(reasoning) = reasoning_opt {
                acc.reasoning.push_str(&reasoning);
                acc.emitted_any = true;
                let _ = tx.send(ToolStreamEvent::ReasoningDelta(reasoning));
            }
            if let Some(content) = delta.content
                && !content.is_empty()
            {
                acc.text.push_str(&content);
                acc.emitted_any = true;
                let _ = tx.send(ToolStreamEvent::TextDelta(content));
            }
            if let Some(raw_calls) = delta.tool_calls {
                for tc in raw_calls {
                    let incoming_id = tc.id.filter(|s| !s.trim().is_empty());
                    let idx = match tc.index {
                        Some(i) => i,
                        None => {
                            if acc.tool_calls.is_empty() || incoming_id.is_some() {
                                acc.tool_calls.len()
                            } else {
                                acc.tool_calls.keys().next_back().copied().unwrap_or(0)
                            }
                        }
                    };
                    let (entry_id, entry_name, entry_args) =
                        acc.tool_calls.entry(idx).or_default();
                    let same_id_repeat = incoming_id
                        .as_deref()
                        .is_some_and(|i| !entry_id.is_empty() && i == entry_id.as_str());
                    if let Some(ref id) = incoming_id
                        && entry_id.is_empty()
                    {
                        *entry_id = id.clone();
                    }
                    let func_name = tc
                        .function
                        .as_ref()
                        .and_then(|f| f.name.clone())
                        .filter(|s| !s.is_empty());
                    let args_delta = tc
                        .function
                        .as_ref()
                        .and_then(|f| f.arguments.clone())
                        .unwrap_or_default();

                    if let Some(ref name) = func_name
                        && !(same_id_repeat && entry_name == name.as_str())
                    {
                        entry_name.push_str(name);
                    }
                    if !args_delta.is_empty() {
                        entry_args.push_str(&args_delta);
                    }
                    if incoming_id.is_some() || func_name.is_some() || !args_delta.is_empty() {
                        acc.emitted_any = true;
                        let _ = tx.send(ToolStreamEvent::ToolCallDelta {
                            index: idx,
                            id: incoming_id,
                            name: func_name,
                            arguments_delta: args_delta,
                        });
                    }
                }
            }
        }
    }

    Ok(false)
}

#[derive(Debug, Serialize)]
struct MultimodalBody<'a> {
    model: &'a str,
    messages: &'a [MultimodalMessage],
    stream: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_completion_tokens: Option<u32>,
}

#[derive(Debug, Deserialize)]
struct NonStreamChoice {
    message: Option<NonStreamMessage>,
    finish_reason: Option<String>,
}

#[derive(Debug, Deserialize)]
struct WireToolCallFunction {
    name: String,
    arguments: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
struct WireToolCall {
    id: Option<String>,
    function: Option<WireToolCallFunction>,
}

#[derive(Debug, Deserialize)]
struct NonStreamMessage {
    content: Option<String>,
    reasoning_content: Option<String>,
    reasoning: Option<String>,
    #[serde(default)]
    tool_calls: Option<Vec<WireToolCall>>,
}

#[derive(Debug, Deserialize)]
struct NonStreamResponse {
    #[serde(default)]
    choices: Vec<NonStreamChoice>,
    usage: Option<ChunkUsage>,
    error: Option<WireStreamError>,
}

fn build_openai_tool_messages(messages: &[ToolChatMessage]) -> Vec<serde_json::Value> {
    messages
        .iter()
        .map(|msg| match msg.role {
            ChatRole::System => serde_json::json!({
                "role": "system",
                "content": msg.content,
            }),
            ChatRole::User => serde_json::json!({
                "role": "user",
                "content": msg.content,
            }),
            ChatRole::Assistant => {
                if let Some(calls) = msg.tool_calls.as_ref().filter(|c| !c.is_empty()) {
                    let wire_calls: Vec<serde_json::Value> = calls
                        .iter()
                        .map(|tc| {
                            serde_json::json!({
                                "id": tc.id,
                                "type": "function",
                                "function": {
                                    "name": tc.name,
                                    "arguments": tc.arguments_json,
                                }
                            })
                        })
                        .collect();
                    let content_val = if msg.content.is_empty() {
                        serde_json::Value::Null
                    } else {
                        serde_json::Value::String(msg.content.clone())
                    };
                    serde_json::json!({
                        "role": "assistant",
                        "content": content_val,
                        "tool_calls": wire_calls,
                    })
                } else {
                    serde_json::json!({
                        "role": "assistant",
                        "content": msg.content,
                    })
                }
            }
            ChatRole::Tool => {
                let mut obj = serde_json::Map::new();
                obj.insert("role".to_string(), serde_json::json!("tool"));
                obj.insert(
                    "tool_call_id".to_string(),
                    serde_json::json!(msg.tool_call_id.as_deref().unwrap_or_default()),
                );
                obj.insert("content".to_string(), serde_json::json!(msg.content));
                if let Some(name) = msg.name.as_deref().filter(|n| !n.is_empty()) {
                    obj.insert("name".to_string(), serde_json::json!(name));
                }
                serde_json::Value::Object(obj)
            }
        })
        .collect()
}

fn build_openai_tools_payload(tools: &[ToolDef]) -> Vec<serde_json::Value> {
    tools
        .iter()
        .map(|tool| {
            serde_json::json!({
                "type": "function",
                "function": {
                    "name": tool.name,
                    "description": tool.description,
                    "parameters": tool.parameters_schema,
                }
            })
        })
        .collect()
}

fn build_openai_tool_choice(choice: &ToolChoice) -> serde_json::Value {
    match choice {
        ToolChoice::Auto => serde_json::json!("auto"),
        ToolChoice::Required => serde_json::json!("required"),
        ToolChoice::None => serde_json::json!("none"),
        ToolChoice::Specific(name) => serde_json::json!({
            "type": "function",
            "function": {
                "name": name,
            }
        }),
    }
}

#[derive(Debug, Serialize)]
struct ResponseFormat {
    #[serde(rename = "type")]
    kind: &'static str,
}

#[derive(Debug, Serialize)]
struct TextBody<'a> {
    model: &'a str,
    messages: &'a [ChatMessage],
    stream: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_completion_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    response_format: Option<ResponseFormat>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning_effort: Option<&'static str>,
}

fn normalize_base_url(base_url: &str) -> &str {
    base_url.trim().trim_end_matches('/')
}

const LOCAL_NON_STREAM_TIMEOUT: Duration = Duration::from_secs(300);
const LOCAL_SSE_IDLE_TIMEOUT: Duration = Duration::from_secs(180);

fn is_http_404(err: &AppError) -> bool {
    err.code == "http" && err.message.starts_with("HTTP 404")
}

fn auth_headers(api_key: &str) -> Vec<(String, String)> {
    let trimmed = api_key.trim();
    if trimmed.is_empty() {
        Vec::new()
    } else {
        vec![("authorization".to_string(), format!("Bearer {trimmed}"))]
    }
}

fn handle_sse_payload<F>(
    payload: &str,
    last_usage: &mut Option<Usage>,
    emit: &mut F,
) -> AppResult<bool>
where
    F: FnMut(ChatEvent),
{
    let trimmed = payload.trim();
    if trimmed.is_empty() {
        return Ok(false);
    }
    if trimmed == "[DONE]" {
        return Ok(true);
    }

    let Ok(chunk) = serde_json::from_str::<ChatChunk>(trimmed) else {
        log::debug!("Ignoring non-JSON SSE chunk: {trimmed}");
        return Ok(false);
    };

    if let Some(err) = chunk.error {
        return Err(map_wire_stream_error(err));
    }

    if let Some(usage) = chunk.usage {
        *last_usage = Some(Usage {
            prompt_tokens: usage.prompt_tokens.unwrap_or(0),
            completion_tokens: usage.completion_tokens.unwrap_or(0),
        });
    }

    if let Some(delta) = chunk.choices.into_iter().next().and_then(|c| c.delta) {
        let reasoning_opt = delta
            .reasoning_content
            .filter(|s| !s.is_empty())
            .or_else(|| delta.reasoning.filter(|s| !s.is_empty()));
        if let Some(reasoning) = reasoning_opt {
            emit(ChatEvent::Reasoning { content: reasoning });
        }
        if let Some(content) = delta.content
            && !content.is_empty()
        {
            emit(ChatEvent::Delta { content });
        }
    }

    Ok(false)
}

pub struct OpenAICompatibleProvider {
    id: String,
    kind: ProviderKind,
    base_url: String,
    api_key: String,
    model_caps: HashMap<String, ModelCaps>,
    transport: Arc<dyn Transport>,
    limiter: Arc<Semaphore>,
    retry: RetryConfig,
    review: bool,
    response_schema: Option<serde_json::Value>,
}

impl OpenAICompatibleProvider {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        id: String,
        kind: ProviderKind,
        base_url: String,
        api_key: String,
        model_caps: HashMap<String, ModelCaps>,
        transport: Arc<dyn Transport>,
        limiter: Arc<Semaphore>,
        retry: RetryConfig,
    ) -> Self {
        Self {
            id,
            kind,
            base_url,
            api_key,
            model_caps,
            transport,
            limiter,
            retry,
            review: false,
            response_schema: None,
        }
    }

    pub(super) fn with_review_validation(mut self, enabled: bool) -> Self {
        self.review = enabled;
        self
    }

    pub(super) fn with_response_schema(mut self, schema: Option<serde_json::Value>) -> Self {
        self.response_schema = schema;
        self
    }

    fn from_legacy_http(http: &Client, base_url: &str, api_key: &str) -> Self {
        Self {
            id: "legacy".to_string(),
            kind: ProviderKind::OpenaiCompatible,
            base_url: base_url.to_string(),
            api_key: api_key.to_string(),
            model_caps: HashMap::new(),
            transport: Arc::new(DirectHttpTransport::new(http.clone())),
            limiter: Arc::new(Semaphore::new(8)),
            retry: RetryConfig::no_retry(),
            review: false,
            response_schema: None,
        }
    }

    fn non_stream_timeout(&self, default_secs: u64) -> Duration {
        if self.kind == ProviderKind::Local {
            LOCAL_NON_STREAM_TIMEOUT
        } else {
            Duration::from_secs(default_secs)
        }
    }

    fn stream_idle_timeout(&self) -> Duration {
        if self.kind == ProviderKind::Local {
            LOCAL_SSE_IDLE_TIMEOUT
        } else {
            crate::llm::transport::SSE_CHUNK_IDLE_TIMEOUT
        }
    }

    fn local_v1_fallback_base(&self) -> Option<String> {
        if self.kind != ProviderKind::Local {
            return None;
        }
        let base = normalize_base_url(&self.base_url);
        if base.ends_with("/v1") || base.contains("/v1/") {
            None
        } else {
            Some(format!("{base}/v1"))
        }
    }

    fn local_root_base(&self) -> Option<String> {
        if self.kind != ProviderKind::Local {
            return None;
        }
        let base = normalize_base_url(&self.base_url);
        Some(base.strip_suffix("/v1").unwrap_or(base).to_string())
    }

    fn parse_models_payload(&self, body: &[u8]) -> AppResult<Vec<ModelInfo>> {
        let parsed: ModelsResponse = serde_json::from_slice(body)
            .map_err(|e| AppError::http(format!("Invalid models response payload: {e}")))?;

        let mut seen = HashSet::new();
        let mut models = Vec::with_capacity(parsed.data.len() + parsed.models.len());
        for entry in parsed.data {
            let id = entry.id.trim().to_string();
            if !id.is_empty() && seen.insert(id.clone()) {
                let caps = self.capabilities(&id);
                models.push(ModelInfo { id, display_name: None, caps });
            }
        }
        for entry in parsed.models {
            let raw = entry
                .id
                .or(entry.name)
                .or(entry.model)
                .unwrap_or_default();
            let id = raw.trim().to_string();
            if !id.is_empty() && seen.insert(id.clone()) {
                let caps = self.capabilities(&id);
                models.push(ModelInfo { id, display_name: None, caps });
            }
        }
        Ok(models)
    }

    fn parse_non_stream_response(
        &self,
        body: &[u8],
        label: &str,
    ) -> AppResult<CompletionResponse> {
        let parsed: NonStreamResponse = serde_json::from_slice(body)
            .map_err(|e| AppError::http(format!("Invalid {label} completion response: {e}")))?;
        if let Some(err) = parsed.error {
            return Err(map_wire_stream_error(err));
        }
        let content = parsed
            .choices
            .into_iter()
            .next()
            // Preserve metered usage, but never let a truncated JSON prefix pass validation.
            .filter(|c| !self.review || c.finish_reason.as_deref().is_none_or(|s| s.eq_ignore_ascii_case("stop")))
            .and_then(|c| c.message)
            .and_then(|m| m.content)
            .unwrap_or_default();
        let usage = parsed.usage.map(|u| Usage {
            prompt_tokens: u.prompt_tokens.unwrap_or(0),
            completion_tokens: u.completion_tokens.unwrap_or(0),
        });
        Ok(CompletionResponse { content, usage })
    }

    fn parse_tool_response(&self, body: &[u8]) -> AppResult<ToolCompletionResponse> {
        let parsed: NonStreamResponse = serde_json::from_slice(body)
            .map_err(|e| AppError::http(format!("Invalid tool completion response: {e}")))?;
        if let Some(err) = parsed.error {
            return Err(map_wire_stream_error(err));
        }
        let usage = parsed
            .usage
            .map(|u| Usage {
                prompt_tokens: u.prompt_tokens.unwrap_or(0),
                completion_tokens: u.completion_tokens.unwrap_or(0),
            })
            .unwrap_or_default();

        let first = parsed.choices.into_iter().next();
        let finish_reason = first.as_ref().and_then(|c| c.finish_reason.clone());
        let msg = first.and_then(|c| c.message);

        let content = msg
            .as_ref()
            .and_then(|m| m.content.as_ref())
            .filter(|s| !s.is_empty())
            .cloned();
        let reasoning = msg.as_ref().and_then(|m| {
            m.reasoning_content
                .as_ref()
                .filter(|s| !s.is_empty())
                .cloned()
                .or_else(|| m.reasoning.as_ref().filter(|s| !s.is_empty()).cloned())
        });

        let mut tool_calls = Vec::new();
        if let Some(raw_calls) = msg.and_then(|m| m.tool_calls) {
            for (idx, tc) in raw_calls.into_iter().enumerate() {
                if let Some(func) = tc.function {
                    let arguments_json = match func.arguments {
                        Some(serde_json::Value::String(s)) => {
                            if s.trim().is_empty() {
                                "{}".to_string()
                            } else {
                                s
                            }
                        }
                        Some(serde_json::Value::Null) | None => "{}".to_string(),
                        Some(other) => serde_json::to_string(&other).unwrap_or_else(|_| "{}".to_string()),
                    };
                    let id = tc
                        .id
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_else(|| format!("call_{idx}"));
                    tool_calls.push(ToolCall {
                        id,
                        name: func.name,
                        arguments_json,
                    });
                }
            }
        }

        Ok(ToolCompletionResponse {
            content,
            reasoning,
            tool_calls,
            usage,
            finish_reason,
        })
    }
}

impl OpenAICompatibleProvider {
    async fn request_text(
        &self,
        req: TextCompletionRequest,
        reasoning_effort: Option<&'static str>,
        cancel: CancellationToken,
    ) -> AppResult<CompletionResponse> {
        if let Some(url) = ollama::endpoint(self.kind, &self.base_url) {
            return self.ollama_text(url, req, reasoning_effort == Some("none"), cancel).await;
        }
        let primary_url = format!("{}/chat/completions", normalize_base_url(&self.base_url));
        let is_reasoning = is_openai_native_reasoning_model(&req.model);
        let req_timeout = self.non_stream_timeout(180);

        let build_req = |target_url: &str, use_json_format: bool| -> AppResult<TransportRequest> {
            let body = serde_json::to_value(TextBody {
                model: &req.model,
                reasoning_effort,
                messages: &req.messages,
                stream: false,
                temperature: if is_reasoning {
                    None
                } else {
                    req.temperature.or(Some(0.2))
                },
                max_tokens: if is_reasoning { None } else { req.max_tokens },
                max_completion_tokens: if is_reasoning { req.max_tokens } else { None },
                response_format: if use_json_format {
                    Some(ResponseFormat {
                        kind: "json_object",
                    })
                } else {
                    None
                },
            })?;
            Ok(TransportRequest {
                method: TransportMethod::Post,
                url: target_url.to_string(),
                headers: auth_headers(&self.api_key),
                body: Some(body),
                timeout: Some(req_timeout),
            })
        };

        let mut active_url = primary_url;
        let resp = match send_with_retry_limited(
            self.transport.as_ref(),
            &self.limiter,
            build_req(&active_url, req.json_mode)?,
            &self.retry,
            &cancel,
        )
        .await
        {
            Ok(r) => r,
            Err(err)
                if is_http_404(&err)
                    && let Some(v1_base) = self.local_v1_fallback_base() =>
            {
                active_url = format!("{v1_base}/chat/completions");
                match send_with_retry_limited(
                    self.transport.as_ref(),
                    &self.limiter,
                    build_req(&active_url, req.json_mode)?,
                    &self.retry,
                    &cancel,
                )
                .await
                {
                    Ok(r) => r,
                    Err(e2)
                        if req.json_mode
                            && e2.code == "http"
                            && (e2.message.starts_with("HTTP 400")
                                || e2.message.starts_with("HTTP 422")) =>
                    {
                        send_with_retry_limited(
                            self.transport.as_ref(),
                            &self.limiter,
                            build_req(&active_url, false)?,
                            &self.retry,
                            &cancel,
                        )
                        .await?
                    }
                    Err(e2) => return Err(e2),
                }
            }
            Err(err)
                if req.json_mode
                    && err.code == "http"
                    && (err.message.starts_with("HTTP 400")
                        || err.message.starts_with("HTTP 422")) =>
            {
                send_with_retry_limited(
                    self.transport.as_ref(),
                    &self.limiter,
                    build_req(&active_url, false)?,
                    &self.retry,
                    &cancel,
                )
                .await?
            }
            Err(err) => return Err(err),
        };

        self.parse_non_stream_response(&resp.body, "text")
    }
}

#[async_trait]
impl ChatProvider for OpenAICompatibleProvider {
    fn id(&self) -> &str {
        &self.id
    }

    fn kind(&self) -> ProviderKind {
        self.kind
    }

    fn capabilities(&self, model: &str) -> ModelCaps {
        self.model_caps
            .get(model)
            .cloned()
            .unwrap_or_else(|| guess_model_caps(model))
    }

    async fn list_models(&self) -> AppResult<Vec<ModelInfo>> {
        let cancel = CancellationToken::new();
        let fetch_url = |url: String| async {
            send_with_retry_limited(
                self.transport.as_ref(),
                &self.limiter,
                TransportRequest {
                    method: TransportMethod::Get,
                    url,
                    headers: auth_headers(&self.api_key),
                    body: None,
                    timeout: Some(Duration::from_secs(20)),
                },
                &self.retry,
                &cancel,
            )
            .await
        };

        let primary_url = format!("{}/models", normalize_base_url(&self.base_url));
        let resp = match fetch_url(primary_url).await {
            Ok(r) => r,
            Err(err) if is_http_404(&err) && self.kind == ProviderKind::Local => {
                let v1_res = match self.local_v1_fallback_base() {
                    Some(v1_base) => Some(fetch_url(format!("{v1_base}/models")).await),
                    None => None,
                };
                match v1_res {
                    Some(Ok(r)) => r,
                    Some(Err(e)) if !is_http_404(&e) => return Err(e),
                    _ => {
                        if let Some(root) = self.local_root_base() {
                            fetch_url(format!("{root}/api/tags")).await?
                        } else {
                            return Err(err);
                        }
                    }
                }
            }
            Err(err) => return Err(err),
        };

        self.parse_models_payload(&resp.body)
    }

    async fn chat_stream(
        &self,
        req: ChatStreamRequest,
        cancel: CancellationToken,
        tx: mpsc::UnboundedSender<ChatEvent>,
    ) -> AppResult<Option<Usage>> {
        self.chat_stream_with_idle_timeout(req, cancel, tx, self.stream_idle_timeout())
            .await
    }

    async fn complete_text(
        &self,
        req: TextCompletionRequest,
        cancel: CancellationToken,
    ) -> AppResult<CompletionResponse> {
        self.request_text(req, None, cancel).await
    }

    async fn complete_verification(
        &self,
        req: TextCompletionRequest,
        cancel: CancellationToken,
    ) -> AppResult<CompletionResponse> {
        let ollama = crate::providers::is_loopback_base_url(&self.base_url)
            && reqwest::Url::parse(&self.base_url).is_ok_and(|url| url.port() == Some(11434));
        self.request_text(req, ollama.then_some("none"), cancel).await
    }

    async fn complete_multimodal(
        &self,
        req: MultimodalCompletionRequest,
        cancel: CancellationToken,
    ) -> AppResult<CompletionResponse> {
        let url = format!("{}/chat/completions", normalize_base_url(&self.base_url));
        let is_reasoning = is_openai_native_reasoning_model(&req.model);
        let req_timeout = self.non_stream_timeout(120);
        let body = serde_json::to_value(MultimodalBody {
            model: &req.model,
            messages: &req.messages,
            stream: false,
            temperature: if is_reasoning { None } else { req.temperature },
            max_tokens: if is_reasoning { None } else { req.max_tokens },
            max_completion_tokens: if is_reasoning { req.max_tokens } else { None },
        })?;

        let cancel_ref = &cancel;
        let send_to = |target_url: String, payload: serde_json::Value| async move {
            send_with_retry_limited(
                self.transport.as_ref(),
                &self.limiter,
                TransportRequest {
                    method: TransportMethod::Post,
                    url: target_url,
                    headers: auth_headers(&self.api_key),
                    body: Some(payload),
                    timeout: Some(req_timeout),
                },
                &self.retry,
                cancel_ref,
            )
            .await
        };

        let resp = match send_to(url, body.clone()).await {
            Ok(r) => r,
            Err(err)
                if is_http_404(&err)
                    && let Some(v1_base) = self.local_v1_fallback_base() =>
            {
                send_to(format!("{v1_base}/chat/completions"), body).await?
            }
            Err(err) => return Err(err),
        };

        self.parse_non_stream_response(&resp.body, "multimodal")
    }

    async fn complete_with_tools(
        &self,
        req: ToolCompletionRequest,
        cancel: CancellationToken,
    ) -> AppResult<ToolCompletionResponse> {
        let url = format!("{}/chat/completions", normalize_base_url(&self.base_url));
        let is_reasoning = is_openai_native_reasoning_model(&req.model);
        let req_timeout = self.non_stream_timeout(180);

        let mut body = serde_json::json!({
            "model": req.model,
            "messages": build_openai_tool_messages(&req.messages),
            "stream": false,
        });
        if !is_reasoning
            && let Some(temp) = req.temperature
        {
            body["temperature"] = serde_json::json!(temp);
        }
        if let Some(max_tokens) = req.max_tokens {
            if is_reasoning {
                body["max_completion_tokens"] = serde_json::json!(max_tokens);
            } else {
                body["max_tokens"] = serde_json::json!(max_tokens);
            }
        }
        if !req.tools.is_empty() {
            body["tools"] = serde_json::Value::Array(build_openai_tools_payload(&req.tools));
            body["tool_choice"] = build_openai_tool_choice(&req.tool_choice);
        }

        let cancel_ref = &cancel;
        let send_to = |target_url: String, payload: serde_json::Value| async move {
            send_with_retry_limited(
                self.transport.as_ref(),
                &self.limiter,
                TransportRequest {
                    method: TransportMethod::Post,
                    url: target_url,
                    headers: auth_headers(&self.api_key),
                    body: Some(payload),
                    timeout: Some(req_timeout),
                },
                &self.retry,
                cancel_ref,
            )
            .await
        };

        let resp = match send_to(url, body.clone()).await {
            Ok(r) => r,
            Err(err)
                if is_http_404(&err)
                    && let Some(v1_base) = self.local_v1_fallback_base() =>
            {
                send_to(format!("{v1_base}/chat/completions"), body).await?
            }
            Err(err) => return Err(err),
        };

        self.parse_tool_response(&resp.body)
    }

    async fn stream_with_tools(
        &self,
        req: ToolCompletionRequest,
        cancel: CancellationToken,
        tx: mpsc::UnboundedSender<ToolStreamEvent>,
    ) -> AppResult<ToolCompletionResponse> {
        self.stream_with_tools_idle_timeout(req, cancel, tx, self.stream_idle_timeout())
            .await
    }
}

// Legacy free-function wrappers (preserving M0/M1 signatures & unit tests)

pub async fn list_models(http: &Client, base_url: &str, api_key: &str) -> AppResult<Vec<String>> {
    let provider = OpenAICompatibleProvider::from_legacy_http(http, base_url, api_key);
    let models = provider.list_models().await?;
    Ok(models.into_iter().map(|m| m.id).collect())
}

pub async fn chat_stream<F>(
    http: &Client,
    base_url: &str,
    api_key: &str,
    model: &str,
    messages: &[ChatMessage],
    cancel: CancellationToken,
    mut emit: F,
) -> AppResult<Option<Usage>>
where
    F: FnMut(ChatEvent) + Send,
{
    if cancel.is_cancelled() {
        emit(ChatEvent::Done { usage: None });
        return Ok(None);
    }

    let provider = OpenAICompatibleProvider::from_legacy_http(http, base_url, api_key);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let req = ChatStreamRequest {
        model: model.to_string(),
        messages: messages.to_vec(),
        temperature: None,
        max_tokens: None,
    };

    let fut = provider.chat_stream(req, cancel, tx);
    tokio::pin!(fut);
    let mut result: Option<AppResult<Option<Usage>>> = None;

    loop {
        tokio::select! {
            res = &mut fut, if result.is_none() => {
                result = Some(res);
                while let Ok(ev) = rx.try_recv() {
                    emit(ev);
                }
                break;
            }
            maybe_ev = rx.recv() => {
                match maybe_ev {
                    Some(ev) => emit(ev),
                    None => break,
                }
            }
        }
    }

    while let Ok(ev) = rx.try_recv() {
        emit(ev);
    }

    result.unwrap_or(Ok(None))
}

pub async fn complete_multimodal(
    http: &Client,
    base_url: &str,
    api_key: &str,
    model: &str,
    messages: &[MultimodalMessage],
) -> AppResult<(String, Option<Usage>)> {
    let provider = OpenAICompatibleProvider::from_legacy_http(http, base_url, api_key);
    let out = provider
        .complete_multimodal(
            MultimodalCompletionRequest {
                model: model.to_string(),
                messages: messages.to_vec(),
                temperature: None,
                max_tokens: None,
            },
            CancellationToken::new(),
        )
        .await?;
    Ok((out.content, out.usage))
}

pub async fn complete_text(
    http: &Client,
    base_url: &str,
    api_key: &str,
    model: &str,
    messages: &[ChatMessage],
    json_mode: bool,
) -> AppResult<(String, Option<Usage>)> {
    let provider = OpenAICompatibleProvider::from_legacy_http(http, base_url, api_key);
    let out = provider
        .complete_text(
            TextCompletionRequest {
                model: model.to_string(),
                messages: messages.to_vec(),
                json_mode,
                temperature: Some(0.2),
                max_tokens: None,
            },
            CancellationToken::new(),
        )
        .await?;
    Ok((out.content, out.usage))
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DeepSeekBalanceInfo {
    pub currency: String,
    pub total_balance: String,
    pub granted_balance: String,
    pub topped_up_balance: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DeepSeekBalance {
    pub is_available: bool,
    pub balance_infos: Vec<DeepSeekBalanceInfo>,
}

#[derive(Debug, Deserialize)]
struct WireBalanceInfo {
    currency: String,
    total_balance: String,
    #[serde(default)]
    granted_balance: String,
    #[serde(default)]
    topped_up_balance: String,
}

#[derive(Debug, Deserialize)]
struct WireBalanceResponse {
    #[serde(default)]
    is_available: bool,
    #[serde(default)]
    balance_infos: Vec<WireBalanceInfo>,
}

pub async fn fetch_deepseek_balance_via_transport(
    transport: &dyn Transport,
    retry: &RetryConfig,
    base_url: &str,
    api_key: &str,
) -> AppResult<DeepSeekBalance> {
    let url = format!("{}/user/balance", normalize_base_url(base_url));
    let cancel = CancellationToken::new();
    let resp = send_with_retry(
        transport,
        TransportRequest {
            method: TransportMethod::Get,
            url,
            headers: auth_headers(api_key),
            body: None,
            timeout: Some(Duration::from_secs(10)),
        },
        retry,
        &cancel,
    )
    .await?;

    if !(200..300).contains(&resp.status) {
        return Err(map_http_status_error(
            resp.status,
            &resp.body_text(),
            resp.retry_after_secs(),
        ));
    }

    let parsed: WireBalanceResponse = serde_json::from_slice(&resp.body)
        .map_err(|e| AppError::http(format!("Invalid DeepSeek balance response payload: {e}")))?;

    Ok(DeepSeekBalance {
        is_available: parsed.is_available,
        balance_infos: parsed
            .balance_infos
            .into_iter()
            .map(|b| DeepSeekBalanceInfo {
                currency: b.currency,
                total_balance: b.total_balance,
                granted_balance: b.granted_balance,
                topped_up_balance: b.topped_up_balance,
            })
            .collect(),
    })
}

pub async fn fetch_deepseek_balance(
    http: &Client,
    base_url: &str,
    api_key: &str,
) -> AppResult<DeepSeekBalance> {
    let transport = DirectHttpTransport::new(http.clone());
    fetch_deepseek_balance_via_transport(&transport, &RetryConfig::no_retry(), base_url, api_key)
        .await
}

impl OpenAICompatibleProvider {
    async fn chat_stream_with_idle_timeout(
        &self,
        req: ChatStreamRequest,
        cancel: CancellationToken,
        tx: mpsc::UnboundedSender<ChatEvent>,
        idle_timeout: Duration,
    ) -> AppResult<Option<Usage>> {
        let primary_url = format!("{}/chat/completions", normalize_base_url(&self.base_url));
        let is_reasoning = is_openai_native_reasoning_model(&req.model);

        let build_stream_req = |target_url: &str, include_stream_opts: bool| -> AppResult<TransportRequest> {
            let body = serde_json::to_value(ChatCompletionRequest {
                model: &req.model,
                messages: &req.messages,
                stream: true,
                reasoning_effort: (ollama::endpoint(self.kind, &self.base_url).is_some()
                    && ollama::plain_qwen(&req.model)
                    && !self.capabilities(&req.model).reasoning)
                    .then_some("none"),
                stream_options: include_stream_opts.then_some(StreamOptions {
                    include_usage: true,
                }),
                temperature: if is_reasoning { None } else { req.temperature },
                max_tokens: if is_reasoning { None } else { req.max_tokens },
                max_completion_tokens: if is_reasoning { req.max_tokens } else { None },
            })?;
            Ok(TransportRequest {
                method: TransportMethod::Post,
                url: target_url.to_string(),
                headers: auth_headers(&self.api_key),
                body: Some(body),
                timeout: None,
            })
        };

        let mut active_url = primary_url;
        let (mut stream, mut _stream_permit, mut used_stream_opts) =
            match send_stream_with_retry_limited(
                self.transport.as_ref(),
                &self.limiter,
                build_stream_req(&active_url, true)?,
                &self.retry,
                &cancel,
            )
            .await
            {
                Ok((s, p)) => (s, p, true),
                Err(err)
                    if is_http_404(&err)
                        && let Some(v1_base) = self.local_v1_fallback_base() =>
                {
                    active_url = format!("{v1_base}/chat/completions");
                    match send_stream_with_retry_limited(
                        self.transport.as_ref(),
                        &self.limiter,
                        build_stream_req(&active_url, true)?,
                        &self.retry,
                        &cancel,
                    )
                    .await
                    {
                        Ok((s, p)) => (s, p, true),
                        Err(e2)
                            if e2.code == "http"
                                && (e2.message.starts_with("HTTP 400")
                                    || e2.message.starts_with("HTTP 422")) =>
                        {
                            let (s, p) = send_stream_with_retry_limited(
                                self.transport.as_ref(),
                                &self.limiter,
                                build_stream_req(&active_url, false)?,
                                &self.retry,
                                &cancel,
                            )
                            .await?;
                            (s, p, false)
                        }
                        Err(e2) => return Err(e2),
                    }
                }
                Err(err)
                    if err.code == "http"
                        && (err.message.starts_with("HTTP 400")
                            || err.message.starts_with("HTTP 422")) =>
                {
                    let (s, p) = send_stream_with_retry_limited(
                        self.transport.as_ref(),
                        &self.limiter,
                        build_stream_req(&active_url, false)?,
                        &self.retry,
                        &cancel,
                    )
                    .await?;
                    (s, p, false)
                }
                Err(err) => return Err(err),
            };

        let mut parser = SseParser::new();
        let mut last_usage: Option<Usage> = None;
        let mut done_seen = false;
        let mut emitted_content = false;

        loop {
            tokio::select! {
                _ = cancel.cancelled() => {
                    let _ = tx.send(ChatEvent::Done { usage: last_usage.clone() });
                    return Ok(last_usage);
                }
                next = tokio::time::timeout(idle_timeout, stream.next()) => {
                    match next {
                        Ok(Some(Ok(bytes))) => {
                            let mut retry_without_opts = false;
                            for payload in parser.try_push(&bytes)? {
                                let mut emit = |ev: ChatEvent| {
                                    if matches!(ev, ChatEvent::Delta { .. } | ChatEvent::Reasoning { .. }) {
                                        emitted_content = true;
                                    }
                                    let _ = tx.send(ev);
                                };
                                match handle_sse_payload(&payload, &mut last_usage, &mut emit) {
                                    Ok(true) => {
                                        done_seen = true;
                                        break;
                                    }
                                    Ok(false) => {}
                                    Err(err)
                                        if !emitted_content
                                            && used_stream_opts
                                            && err.message.to_ascii_lowercase().contains("stream_options") =>
                                    {
                                        retry_without_opts = true;
                                        break;
                                    }
                                    Err(err) => {
                                        if last_usage.is_some() {
                                            let _ = tx.send(ChatEvent::Done {
                                                usage: last_usage.clone(),
                                            });
                                        }
                                        return Err(err);
                                    }
                                }
                            }
                            if retry_without_opts {
                                drop(stream);
                                drop(_stream_permit);
                                parser = SseParser::new();
                                last_usage = None;
                                used_stream_opts = false;
                                let (s, p) = send_stream_with_retry_limited(
                                    self.transport.as_ref(),
                                    &self.limiter,
                                    build_stream_req(&active_url, false)?,
                                    &self.retry,
                                    &cancel,
                                )
                                .await?;
                                stream = s;
                                _stream_permit = p;
                                continue;
                            }
                            if done_seen {
                                break;
                            }
                        }
                        Ok(Some(Err(err))) => {
                            if last_usage.is_some() {
                                let _ = tx.send(ChatEvent::Done {
                                    usage: last_usage.clone(),
                                });
                            }
                            return Err(err);
                        }
                        Ok(None) => break,
                        Err(_) => {
                            if last_usage.is_some() {
                                let _ = tx.send(ChatEvent::Done {
                                    usage: last_usage.clone(),
                                });
                            }
                            return Err(AppError::network(format!(
                                "SSE stream stalled without chunks for {}s",
                                idle_timeout.as_secs()
                            )));
                        }
                    }
                }
            }
        }

        if !done_seen {
            for payload in parser.finish() {
                let mut emit = |ev: ChatEvent| {
                    let _ = tx.send(ev);
                };
                if handle_sse_payload(&payload, &mut last_usage, &mut emit)? {
                    break;
                }
            }
        }

        let _ = tx.send(ChatEvent::Done {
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

        let primary_url = format!("{}/chat/completions", normalize_base_url(&self.base_url));
        let is_reasoning = is_openai_native_reasoning_model(&req.model);

        let build_stream_req = |target_url: &str, include_stream_opts: bool| -> TransportRequest {
            let mut body = serde_json::json!({
                "model": req.model,
                "messages": build_openai_tool_messages(&req.messages),
                "stream": true,
            });
            if include_stream_opts {
                body["stream_options"] = serde_json::json!({ "include_usage": true });
            }
            if !is_reasoning
                && let Some(temp) = req.temperature
            {
                body["temperature"] = serde_json::json!(temp);
            }
            if let Some(max_tokens) = req.max_tokens {
                if is_reasoning {
                    body["max_completion_tokens"] = serde_json::json!(max_tokens);
                } else {
                    body["max_tokens"] = serde_json::json!(max_tokens);
                }
            }
            if !req.tools.is_empty() {
                body["tools"] = serde_json::Value::Array(build_openai_tools_payload(&req.tools));
                body["tool_choice"] = build_openai_tool_choice(&req.tool_choice);
            }
            TransportRequest {
                method: TransportMethod::Post,
                url: target_url.to_string(),
                headers: auth_headers(&self.api_key),
                body: Some(body),
                timeout: None,
            }
        };

        let mut active_url = primary_url;
        let (mut stream, mut _stream_permit, mut used_stream_opts) =
            match send_stream_with_retry_limited(
                self.transport.as_ref(),
                &self.limiter,
                build_stream_req(&active_url, true),
                &self.retry,
                &cancel,
            )
            .await
            {
                Ok((s, p)) => (s, p, true),
                Err(err)
                    if is_http_404(&err)
                        && let Some(v1_base) = self.local_v1_fallback_base() =>
                {
                    active_url = format!("{v1_base}/chat/completions");
                    match send_stream_with_retry_limited(
                        self.transport.as_ref(),
                        &self.limiter,
                        build_stream_req(&active_url, true),
                        &self.retry,
                        &cancel,
                    )
                    .await
                    {
                        Ok((s, p)) => (s, p, true),
                        Err(e2)
                            if e2.code == "http"
                                && (e2.message.starts_with("HTTP 400")
                                    || e2.message.starts_with("HTTP 422")) =>
                        {
                            let (s, p) = send_stream_with_retry_limited(
                                self.transport.as_ref(),
                                &self.limiter,
                                build_stream_req(&active_url, false),
                                &self.retry,
                                &cancel,
                            )
                            .await?;
                            (s, p, false)
                        }
                        Err(e2) => return Err(e2),
                    }
                }
                Err(err)
                    if err.code == "http"
                        && (err.message.starts_with("HTTP 400")
                            || err.message.starts_with("HTTP 422")) =>
                {
                    let (s, p) = send_stream_with_retry_limited(
                        self.transport.as_ref(),
                        &self.limiter,
                        build_stream_req(&active_url, false),
                        &self.retry,
                        &cancel,
                    )
                    .await?;
                    (s, p, false)
                }
                Err(err) => return Err(err),
            };

        let mut mode = IncomingStreamMode::Unknown(Vec::new());
        let mut parser = SseParser::new();
        let mut acc = OpenAiToolStreamAcc::default();
        let mut done_seen = false;

        loop {
            tokio::select! {
                _ = cancel.cancelled() => {
                    return Err(AppError::cancelled("Cancelled"));
                }
                next = tokio::time::timeout(idle_timeout, stream.next()) => {
                    match next {
                        Ok(Some(Ok(bytes))) => {
                            let mut retry_without_opts = false;
                            let mut sse_bytes_to_parse: Option<Vec<u8>> = None;

                            match &mut mode {
                                IncomingStreamMode::Unknown(pending) => {
                                    if pending.len().saturating_add(bytes.len()) > MAX_HTTP_RESPONSE_BYTES {
                                        return Err(AppError::http(format!(
                                            "Stream response body exceeded {MAX_HTTP_RESPONSE_BYTES} byte limit"
                                        )));
                                    }
                                    pending.extend_from_slice(&bytes);
                                    match looks_like_json_body(pending) {
                                        None => {}
                                        Some(true) => {
                                            let buf = std::mem::take(pending);
                                            mode = IncomingStreamMode::Json(buf);
                                        }
                                        Some(false) => {
                                            let buf = std::mem::take(pending);
                                            mode = IncomingStreamMode::Sse;
                                            sse_bytes_to_parse = Some(buf);
                                        }
                                    }
                                }
                                IncomingStreamMode::Json(buf) => {
                                    if buf.len().saturating_add(bytes.len()) > MAX_HTTP_RESPONSE_BYTES {
                                        return Err(AppError::http(format!(
                                            "Stream response body exceeded {MAX_HTTP_RESPONSE_BYTES} byte limit"
                                        )));
                                    }
                                    buf.extend_from_slice(&bytes);
                                }
                                IncomingStreamMode::Sse => {
                                    sse_bytes_to_parse = Some(bytes.to_vec());
                                }
                            }

                            if let Some(chunk_bytes) = sse_bytes_to_parse {
                                for payload in parser.try_push(&chunk_bytes)? {
                                    match handle_tool_sse_payload(&payload, &mut acc, &tx) {
                                        Ok(true) => {
                                            done_seen = true;
                                            break;
                                        }
                                        Ok(false) => {}
                                        Err(err)
                                            if !acc.emitted_any
                                                && used_stream_opts
                                                && err
                                                    .message
                                                    .to_ascii_lowercase()
                                                    .contains("stream_options") =>
                                        {
                                            retry_without_opts = true;
                                            break;
                                        }
                                        Err(err) => return Err(err),
                                    }
                                }
                            }

                            if retry_without_opts {
                                drop(stream);
                                drop(_stream_permit);
                                mode = IncomingStreamMode::Unknown(Vec::new());
                                parser = SseParser::new();
                                acc = OpenAiToolStreamAcc::default();
                                used_stream_opts = false;
                                let (s, p) = send_stream_with_retry_limited(
                                    self.transport.as_ref(),
                                    &self.limiter,
                                    build_stream_req(&active_url, false),
                                    &self.retry,
                                    &cancel,
                                )
                                .await?;
                                stream = s;
                                _stream_permit = p;
                                continue;
                            }
                            if done_seen {
                                break;
                            }
                        }
                        Ok(Some(Err(err))) => return Err(err),
                        Ok(None) => break,
                        Err(_) => {
                            return Err(AppError::network(format!(
                                "SSE tool stream stalled without chunks for {}s",
                                idle_timeout.as_secs()
                            )));
                        }
                    }
                }
            }
        }

        match mode {
            IncomingStreamMode::Json(raw) => {
                let resp = self.parse_tool_response(&raw)?;
                emit_tool_completion_as_stream_events(&resp, &tx);
                return Ok(resp);
            }
            IncomingStreamMode::Unknown(raw) => {
                if !raw.is_empty() && looks_like_json_body(&raw) == Some(true) {
                    let resp = self.parse_tool_response(&raw)?;
                    emit_tool_completion_as_stream_events(&resp, &tx);
                    return Ok(resp);
                }
            }
            IncomingStreamMode::Sse => {
                if !done_seen {
                    for payload in parser.finish() {
                        if handle_tool_sse_payload(&payload, &mut acc, &tx)? {
                            break;
                        }
                    }
                }
            }
        }

        let mut tool_calls = Vec::with_capacity(acc.tool_calls.len());
        for (idx, (id, name, args)) in acc.tool_calls {
            let clean_name = name.trim().to_string();
            if clean_name.is_empty() {
                continue;
            }
            let call_id = if id.trim().is_empty() {
                format!("call_{idx}")
            } else {
                id
            };
            let arguments_json = if args.trim().is_empty() {
                "{}".to_string()
            } else {
                args
            };
            tool_calls.push(ToolCall {
                id: call_id,
                name: clean_name,
                arguments_json,
            });
        }

        let _ = tx.send(ToolStreamEvent::Done(acc.finish_reason.clone()));
        Ok(ToolCompletionResponse {
            content: (!acc.text.is_empty()).then_some(acc.text),
            reasoning: (!acc.reasoning.is_empty()).then_some(acc.reasoning),
            tool_calls,
            usage: acc.usage,
            finish_reason: acc.finish_reason,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tokio::io::AsyncWriteExt;
    use tokio::net::TcpListener;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::llm::ChatRole;

    #[tokio::test]
    async fn chat_stream_emits_reasoning_delta_and_usage() {
        let server = MockServer::start().await;
        let sse_body = concat!(
            "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"Let me think\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"Hello \"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"world\"}}]}\n\n",
            "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":12,\"completion_tokens\":8}}\n\n",
            "data: [DONE]\n\n"
        );

        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .and(header("authorization", "Bearer sk-test"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(sse_body),
            )
            .mount(&server)
            .await;

        let http = crate::http_client();
        let messages = vec![ChatMessage {
            role: ChatRole::User,
            content: "Hi".to_string(),
        }];
        let mut events = Vec::new();

        let usage = chat_stream(
            &http,
            &server.uri(),
            "sk-test",
            "deepseek-reasoner",
            &messages,
            CancellationToken::new(),
            |ev| events.push(ev),
        )
        .await
        .unwrap();

        let expected_usage = Usage {
            prompt_tokens: 12,
            completion_tokens: 8,
        };
        assert_eq!(usage, Some(expected_usage.clone()));
        assert_eq!(
            events,
            vec![
                ChatEvent::Reasoning {
                    content: "Let me think".to_string()
                },
                ChatEvent::Delta {
                    content: "Hello ".to_string()
                },
                ChatEvent::Delta {
                    content: "world".to_string()
                },
                ChatEvent::Done {
                    usage: Some(expected_usage)
                },
            ]
        );
    }

    #[tokio::test]
    async fn chat_stream_maps_401_to_auth_and_500_to_http() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(401).set_body_string("Invalid API key"))
            .mount(&server)
            .await;

        let http = crate::http_client();
        let messages = vec![ChatMessage {
            role: ChatRole::User,
            content: "Hi".to_string(),
        }];

        let err = chat_stream(
            &http,
            &format!("{}/v1", server.uri()),
            "bad-key",
            "gpt-4o",
            &messages,
            CancellationToken::new(),
            |_| {},
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, "auth");

        server.reset().await;
        let long_body = "x".repeat(700);
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(ResponseTemplate::new(500).set_body_string(long_body))
            .mount(&server)
            .await;

        let err_500 = chat_stream(
            &http,
            &server.uri(),
            "sk-test",
            "gpt-4o",
            &messages,
            CancellationToken::new(),
            |_| {},
        )
        .await
        .unwrap_err();
        assert_eq!(err_500.code, "http");
        assert!(err_500.message.contains("500"));
        assert!(err_500.message.chars().count() < 550);
    }

    #[tokio::test]
    async fn chat_stream_cancellation_emits_done() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let _server_task = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let first_chunk = "data: {\"choices\":[{\"delta\":{\"content\":\"Part 1\"}}]}\n\n";
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{}\r\n",
                first_chunk.len(),
                first_chunk
            );
            socket.write_all(response.as_bytes()).await.unwrap();
            socket.flush().await.unwrap();
            tokio::time::sleep(Duration::from_secs(10)).await;
        });

        let http = crate::http_client();
        let messages = vec![ChatMessage {
            role: ChatRole::User,
            content: "Hi".to_string(),
        }];
        let cancel = CancellationToken::new();
        let cancel_clone = cancel.clone();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();

        let uri = format!("http://{addr}");
        let handle = tokio::spawn(async move {
            chat_stream(&http, &uri, "sk-test", "gpt-4o", &messages, cancel_clone, move |ev| {
                let _ = tx.send(ev);
            })
            .await
        });

        let first = tokio::time::timeout(Duration::from_secs(3), rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            first,
            ChatEvent::Delta {
                content: "Part 1".to_string()
            }
        );

        cancel.cancel();

        let second = tokio::time::timeout(Duration::from_secs(3), rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(second, ChatEvent::Done { usage: None });

        handle.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn list_models_parses_ids_and_maps_401() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/models"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [
                    { "id": "deepseek-chat" },
                    { "id": "deepseek-reasoner" }
                ]
            })))
            .mount(&server)
            .await;

        let http = crate::http_client();
        let models = list_models(&http, &server.uri(), "sk-test").await.unwrap();
        assert_eq!(models, vec!["deepseek-chat", "deepseek-reasoner"]);

        server.reset().await;
        Mock::given(method("GET"))
            .and(path("/models"))
            .respond_with(ResponseTemplate::new(401).set_body_string("unauthorized"))
            .mount(&server)
            .await;

        let err = list_models(&http, &server.uri(), "bad").await.unwrap_err();
        assert_eq!(err.code, "auth");
    }

    #[tokio::test]
    async fn fetch_deepseek_balance_parses_payload_and_maps_401() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/user/balance"))
            .and(header("authorization", "Bearer sk-ds"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "is_available": true,
                "balance_infos": [
                    {
                        "currency": "CNY",
                        "total_balance": "110.00",
                        "granted_balance": "10.00",
                        "topped_up_balance": "100.00"
                    }
                ]
            })))
            .mount(&server)
            .await;

        let http = crate::http_client();
        let bal = fetch_deepseek_balance(&http, &server.uri(), "sk-ds")
            .await
            .unwrap();
        assert!(bal.is_available);
        assert_eq!(bal.balance_infos.len(), 1);
        assert_eq!(bal.balance_infos[0].currency, "CNY");
        assert_eq!(bal.balance_infos[0].total_balance, "110.00");
        assert_eq!(bal.balance_infos[0].granted_balance, "10.00");
        assert_eq!(bal.balance_infos[0].topped_up_balance, "100.00");

        server.reset().await;
        Mock::given(method("GET"))
            .and(path("/user/balance"))
            .respond_with(ResponseTemplate::new(401).set_body_string("bad key"))
            .mount(&server)
            .await;

        let err = fetch_deepseek_balance(&http, &server.uri(), "bad")
            .await
            .unwrap_err();
        assert_eq!(err.code, "auth");
    }

    #[tokio::test]
    async fn chat_stream_errors_on_stalled_sse_chunk_idle_timeout() {
        use async_trait::async_trait;
        use bytes::Bytes;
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
                let s = futures_util::stream::once(async {
                    Ok(Bytes::from_static(
                        b"data: {\"choices\":[{\"delta\":{\"content\":\"Hi\"}}]}\n\n",
                    ))
                })
                .chain(futures_util::stream::pending());
                Ok(Box::pin(s))
            }
        }

        let provider = OpenAICompatibleProvider::new(
            "p1".to_string(),
            ProviderKind::OpenaiCompatible,
            "http://127.0.0.1:1".to_string(),
            "sk".to_string(),
            HashMap::new(),
            Arc::new(StalledStreamTransport),
            Arc::new(Semaphore::new(2)),
            RetryConfig::no_retry(),
        );
        let (tx, mut rx) = mpsc::unbounded_channel();
        let err = provider
            .chat_stream_with_idle_timeout(
                ChatStreamRequest {
                    model: "gpt-4o".to_string(),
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
        assert_eq!(
            rx.try_recv().unwrap(),
            ChatEvent::Delta {
                content: "Hi".to_string()
            }
        );
    }

    #[tokio::test]
    async fn complete_with_tools_serializes_openai_schema_and_parses_tool_calls() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .and(header("authorization", "Bearer sk-tool-test"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "choices": [{
                    "finish_reason": "tool_calls",
                    "message": {
                        "role": "assistant",
                        "content": null,
                        "reasoning_content": "Need to search course scope first.",
                        "tool_calls": [{
                            "id": "call_abc123",
                            "type": "function",
                            "function": {
                                "name": "rag_search_scope",
                                "arguments": "{\"query\":\"backpropagation\",\"limit\":4}"
                            }
                        }]
                    }
                }],
                "usage": { "prompt_tokens": 110, "completion_tokens": 28 }
            })))
            .mount(&server)
            .await;

        let provider = OpenAICompatibleProvider::new(
            "oa-1".to_string(),
            ProviderKind::Deepseek,
            server.uri(),
            "sk-tool-test".to_string(),
            HashMap::new(),
            Arc::new(DirectHttpTransport::new(crate::http_client())),
            Arc::new(Semaphore::new(4)),
            RetryConfig::no_retry(),
        );

        let tool_def = ToolDef {
            name: "rag_search_scope".to_string(),
            description: "Search indexed chunks in scope".to_string(),
            parameters_schema: serde_json::json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string" },
                    "limit": { "type": "integer" }
                },
                "required": ["query"]
            }),
        };

        let resp = provider
            .complete_with_tools(
                ToolCompletionRequest {
                    model: "deepseek-chat".to_string(),
                    messages: vec![
                        ToolChatMessage::system("You are a coach."),
                        ToolChatMessage::user("Explain chain rule"),
                        ToolChatMessage::assistant_tool_calls(
                            "",
                            vec![ToolCall {
                                id: "call_prev".to_string(),
                                name: "rag_search_scope".to_string(),
                                arguments_json: "{\"query\":\"chain rule\"}".to_string(),
                            }],
                        ),
                        ToolChatMessage::tool_result(
                            "call_prev",
                            "rag_search_scope",
                            "Chunk 1: d(f(g(x)))/dx = f'(g(x)) g'(x)",
                            false,
                        ),
                    ],
                    tools: vec![tool_def],
                    tool_choice: ToolChoice::Specific("rag_search_scope".to_string()),
                    temperature: Some(0.1),
                    max_tokens: Some(512),
                },
                CancellationToken::new(),
            )
            .await
            .unwrap();

        assert_eq!(resp.content, None);
        assert_eq!(
            resp.reasoning.as_deref(),
            Some("Need to search course scope first.")
        );
        assert_eq!(resp.finish_reason.as_deref(), Some("tool_calls"));
        assert_eq!(resp.tool_calls.len(), 1);
        assert_eq!(resp.tool_calls[0].id, "call_abc123");
        assert_eq!(resp.tool_calls[0].name, "rag_search_scope");
        assert_eq!(
            resp.tool_calls[0].arguments_json,
            "{\"query\":\"backpropagation\",\"limit\":4}"
        );
        assert_eq!(
            resp.usage,
            Usage {
                prompt_tokens: 110,
                completion_tokens: 28
            }
        );

        let recorded = server.received_requests().await.unwrap();
        assert_eq!(recorded.len(), 1);
        let body: serde_json::Value = serde_json::from_slice(&recorded[0].body).unwrap();
        assert_eq!(body["tools"][0]["type"], "function");
        assert_eq!(body["tools"][0]["function"]["name"], "rag_search_scope");
        assert_eq!(body["tool_choice"]["type"], "function");
        assert_eq!(body["tool_choice"]["function"]["name"], "rag_search_scope");
        assert_eq!(body["messages"][2]["role"], "assistant");
        assert_eq!(body["messages"][2]["tool_calls"][0]["id"], "call_prev");
        assert_eq!(body["messages"][3]["role"], "tool");
        assert_eq!(body["messages"][3]["tool_call_id"], "call_prev");
        assert_eq!(body["messages"][3]["name"], "rag_search_scope");
    }

    #[tokio::test]
    async fn reasoning_models_use_max_completion_tokens_omit_temp_and_keyless_omits_auth() {
        assert!(is_openai_native_reasoning_model("o1"));
        assert!(is_openai_native_reasoning_model("o3-mini"));
        assert!(is_openai_native_reasoning_model("openai/o4-mini"));
        assert!(is_openai_native_reasoning_model("gpt-5-mini"));
        assert!(!is_openai_native_reasoning_model("deepseek-reasoner"));
        assert!(!is_openai_native_reasoning_model("gpt-4o"));

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "choices": [{"message": {"content": "{\"ok\":true}"}}],
                "usage": {"prompt_tokens": 9, "completion_tokens": 4}
            })))
            .mount(&server)
            .await;

        let keyless_provider = OpenAICompatibleProvider::new(
            "local-ollama".to_string(),
            ProviderKind::OpenaiCompatible,
            server.uri(),
            String::new(),
            HashMap::new(),
            Arc::new(DirectHttpTransport::new(crate::http_client())),
            Arc::new(Semaphore::new(2)),
            RetryConfig::no_retry(),
        );
        let out = keyless_provider
            .complete_text(
                TextCompletionRequest {
                    model: "o3-mini".to_string(),
                    messages: vec![ChatMessage::user("hi")],
                    json_mode: false,
                    temperature: Some(0.3),
                    max_tokens: Some(1024),
                },
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(out.content, "{\"ok\":true}");

        let reqs = server.received_requests().await.unwrap();
        assert_eq!(reqs.len(), 1);
        assert!(reqs[0].headers.get("authorization").is_none());
        let body: serde_json::Value = serde_json::from_slice(&reqs[0].body).unwrap();
        assert!(body.get("temperature").is_none());
        assert!(body.get("max_tokens").is_none());
        assert_eq!(body["max_completion_tokens"], 1024);

        // DeepSeek reasoner still uses max_tokens
        server.reset().await;
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "choices": [{"message": {"content": "ok"}}]
            })))
            .mount(&server)
            .await;
        keyless_provider
            .complete_text(
                TextCompletionRequest {
                    model: "deepseek-reasoner".to_string(),
                    messages: vec![ChatMessage::user("hi")],
                    json_mode: false,
                    temperature: Some(0.3),
                    max_tokens: Some(512),
                },
                CancellationToken::new(),
            )
            .await
            .unwrap();
        let ds_reqs = server.received_requests().await.unwrap();
        let ds_body: serde_json::Value = serde_json::from_slice(&ds_reqs[0].body).unwrap();
        assert_eq!(ds_body["max_tokens"], 512);
        assert!(ds_body.get("max_completion_tokens").is_none());
    }

    #[tokio::test]
    async fn chat_stream_retries_without_stream_options_on_400_and_surfaces_sse_error_and_reasoning_alias() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use wiremock::{Request, Respond};

        struct StreamOptsStrictResponder(Arc<AtomicUsize>);
        impl Respond for StreamOptsStrictResponder {
            fn respond(&self, req: &Request) -> ResponseTemplate {
                let n = self.0.fetch_add(1, Ordering::SeqCst);
                let body: serde_json::Value = serde_json::from_slice(&req.body).unwrap();
                if n == 0 && body.get("stream_options").is_some() {
                    return ResponseTemplate::new(400)
                        .set_body_string(r#"{"error":{"message":"Unrecognized request argument: stream_options"}}"#);
                }
                let sse = concat!(
                    "data: {\"choices\":[{\"delta\":{\"reasoning\":\"Alias thought\"}}]}\n\n",
                    "data: {\"choices\":[{\"delta\":{\"content\":\"Answer\"}}]}\n\n",
                    "data: [DONE]\n\n"
                );
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(sse)
            }
        }

        let server = MockServer::start().await;
        let calls = Arc::new(AtomicUsize::new(0));
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(StreamOptsStrictResponder(Arc::clone(&calls)))
            .mount(&server)
            .await;

        let http = crate::http_client();
        let mut events = Vec::new();
        chat_stream(
            &http,
            &server.uri(),
            "",
            "local-vllm",
            &[ChatMessage::user("hi")],
            CancellationToken::new(),
            |ev| events.push(ev),
        )
        .await
        .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_eq!(
            events,
            vec![
                ChatEvent::Reasoning {
                    content: "Alias thought".to_string()
                },
                ChatEvent::Delta {
                    content: "Answer".to_string()
                },
                ChatEvent::Done { usage: None },
            ]
        );

        // Embedded SSE error chunk maps to AppError instead of silent completion
        server.reset().await;
        let err_sse = concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"Partial\"}}]}\n\n",
            "data: {\"error\":{\"message\":\"Upstream overloaded\",\"type\":\"rate_limit_error\",\"code\":429}}\n\n"
        );
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(err_sse),
            )
            .mount(&server)
            .await;

        let mut err_events = Vec::new();
        let err = chat_stream(
            &http,
            &server.uri(),
            "",
            "local-vllm",
            &[ChatMessage::user("hi")],
            CancellationToken::new(),
            |ev| err_events.push(ev),
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, "rate_limited");
        assert!(err.message.contains("Upstream overloaded"));
    }

    #[tokio::test]
    async fn stream_with_tools_assembles_fragmented_tool_calls_reasoning_text_and_usage() {
        let server = MockServer::start().await;
        let sse = concat!(
            "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"Check \"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"chunks\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"Searching...\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_a\",\"type\":\"function\",\"function\":{\"name\":\"rag_search_scope\",\"arguments\":\"{\\\"query\\\":\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"\\\"svd\\\"}\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":1,\"id\":\"call_b\",\"type\":\"function\",\"function\":{\"name\":\"fetch_chunks_by_id\",\"arguments\":\"{\\\"chunkIds\\\":[\\\"c1\\\"]}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":44,\"completion_tokens\":19}}\n\n",
            "data: [DONE]\n\n"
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

        let provider = OpenAICompatibleProvider::new(
            "oa-stream".to_string(),
            ProviderKind::OpenaiCompatible,
            server.uri(),
            "sk-test".to_string(),
            HashMap::new(),
            Arc::new(DirectHttpTransport::new(crate::http_client())),
            Arc::new(Semaphore::new(4)),
            RetryConfig::no_retry(),
        );
        let (tx, mut rx) = mpsc::unbounded_channel();
        let resp = provider
            .stream_with_tools(
                ToolCompletionRequest {
                    model: "deepseek-reasoner".to_string(),
                    messages: vec![ToolChatMessage::user("Find SVD chunks")],
                    tools: vec![ToolDef {
                        name: "rag_search_scope".to_string(),
                        description: "Search".to_string(),
                        parameters_schema: serde_json::json!({"type": "object"}),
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

        assert_eq!(resp.reasoning.as_deref(), Some("Check chunks"));
        assert_eq!(resp.content.as_deref(), Some("Searching..."));
        assert_eq!(resp.finish_reason.as_deref(), Some("tool_calls"));
        assert_eq!(resp.usage, Usage { prompt_tokens: 44, completion_tokens: 19 });
        assert_eq!(resp.tool_calls.len(), 2);
        assert_eq!(resp.tool_calls[0].id, "call_a");
        assert_eq!(resp.tool_calls[0].name, "rag_search_scope");
        assert_eq!(resp.tool_calls[0].arguments_json, r#"{"query":"svd"}"#);
        assert_eq!(resp.tool_calls[1].id, "call_b");
        assert_eq!(resp.tool_calls[1].name, "fetch_chunks_by_id");

        let mut events = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            events.push(ev);
        }
        assert!(events.contains(&ToolStreamEvent::ReasoningDelta("Check ".to_string())));
        assert!(events.contains(&ToolStreamEvent::TextDelta("Searching...".to_string())));
        assert!(events.contains(&ToolStreamEvent::Done(Some("tool_calls".to_string()))));

        // Pre-cancelled token returns cancelled error
        let cancel = CancellationToken::new();
        cancel.cancel();
        let (tx2, _rx2) = mpsc::unbounded_channel();
        let err = provider
            .stream_with_tools(
                ToolCompletionRequest {
                    model: "deepseek-reasoner".to_string(),
                    messages: vec![ToolChatMessage::user("cancelled")],
                    tools: vec![],
                    tool_choice: ToolChoice::Auto,
                    temperature: None,
                    max_tokens: None,
                },
                cancel,
                tx2,
            )
            .await
            .unwrap_err();
        assert_eq!(err.code, "cancelled");
    }

    #[tokio::test]
    async fn local_provider_falls_back_to_v1_and_ollama_tags_without_auth_header() {
        let server = MockServer::start().await;

        // Simulate bare Ollama root URL (no /v1 suffix configured):
        // GET /models -> 404, GET /v1/models -> 404, GET /api/tags -> 200 Ollama payload
        Mock::given(method("GET"))
            .and(path("/models"))
            .respond_with(ResponseTemplate::new(404).set_body_string("404 page not found"))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .respond_with(ResponseTemplate::new(404).set_body_string("404 page not found"))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/tags"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "models": [
                    { "name": "qwen2.5:14b" },
                    { "name": "gemma3:12b" },
                    { "name": "deepseek-r1:8b" }
                ]
            })))
            .mount(&server)
            .await;

        // POST /chat/completions -> 404, POST /v1/chat/completions -> 200
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(ResponseTemplate::new(404).set_body_string("404 page not found"))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "choices": [{
                    "message": { "role": "assistant", "content": "Local Ollama OK" }
                }],
                "usage": { "prompt_tokens": 12, "completion_tokens": 4 }
            })))
            .mount(&server)
            .await;

        let provider = OpenAICompatibleProvider::new(
            "local-ollama".to_string(),
            ProviderKind::Local,
            server.uri(),
            String::new(),
            HashMap::new(),
            Arc::new(DirectHttpTransport::new(crate::http_client())),
            Arc::new(Semaphore::new(4)),
            RetryConfig::no_retry(),
        );

        let models = provider.list_models().await.unwrap();
        let ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, vec!["qwen2.5:14b", "gemma3:12b", "deepseek-r1:8b"]);
        assert!(models[1].caps.vision);
        assert!(models[2].caps.reasoning);

        let out = provider
            .complete_text(
                TextCompletionRequest {
                    model: "qwen2.5:14b".to_string(),
                    messages: vec![ChatMessage {
                        role: ChatRole::User,
                        content: "ping".to_string(),
                    }],
                    json_mode: false,
                    temperature: Some(0.1),
                    max_tokens: Some(32),
                },
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(out.content, "Local Ollama OK");
    }
}
