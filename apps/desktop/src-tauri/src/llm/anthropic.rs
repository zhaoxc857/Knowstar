use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::{Semaphore, mpsc};
use tokio_util::sync::CancellationToken;

use crate::error::{AppError, AppResult};
use crate::llm::gateway::{
    RetryConfig, send_stream_with_retry_limited, send_with_retry_limited,
};
use crate::llm::sse::{SseEvent, SseParser, looks_like_json_body};
use crate::llm::transport::{
    MAX_HTTP_RESPONSE_BYTES, Transport, TransportMethod, TransportRequest,
};
use crate::llm::{
    CacheUsageStats, ChatEvent, ChatMessage, ChatProvider, ChatRole, ChatStreamRequest,
    CompletionResponse, ModelCaps, ModelInfo, MultimodalCompletionRequest, MultimodalContent,
    MultimodalMessage, TextCompletionRequest, ToolCall, ToolChatMessage, ToolChoice,
    ToolCompletionRequest, ToolCompletionResponse, ToolDef, ToolStreamEvent, Usage,
    VisionContentPart, emit_tool_completion_as_stream_events, parse_data_uri,
};
use crate::providers::{ProviderKind, guess_model_caps};

const ANTHROPIC_VERSION: &str = "2023-06-01";
const DEFAULT_MAX_TOKENS: u32 = 8192;
const MAX_ANTHROPIC_MODEL_PAGES: usize = 20;

const CURATED_CLAUDE_MODELS: &[&str] = &[
    "claude-sonnet-4-20250514",
    "claude-3-7-sonnet-20250219",
    "claude-3-5-sonnet-20241022",
    "claude-3-5-haiku-20241022",
    "claude-opus-4-20250514",
];

fn anthropic_endpoint(base_url: &str, suffix: &str) -> String {
    let base = base_url.trim().trim_end_matches('/');
    if base.ends_with("/v1") {
        format!("{base}/{suffix}")
    } else {
        format!("{base}/v1/{suffix}")
    }
}

fn anthropic_headers(api_key: &str) -> Vec<(String, String)> {
    vec![
        ("x-api-key".to_string(), api_key.to_string()),
        (
            "anthropic-version".to_string(),
            ANTHROPIC_VERSION.to_string(),
        ),
    ]
}

#[derive(Debug, Serialize)]
struct AnthropicWireMessage {
    role: &'static str,
    content: serde_json::Value,
}

fn ensure_leading_user_message(out: &mut Vec<AnthropicWireMessage>, block_array: bool) {
    // A tutor can start the conversation. Keep that question so a short first
    // reply still has its context on providers requiring a user-first exchange.
    if out.first().is_some_and(|msg| msg.role == "assistant") {
        let opener = "Start the conversation with your opening question or explanation.";
        let content = if block_array {
            json!([{ "type": "text", "text": opener }])
        } else {
            json!(opener)
        };
        out.insert(0, AnthropicWireMessage { role: "user", content });
    }
}

fn split_text_messages(
    messages: &[ChatMessage],
) -> AppResult<(Option<String>, Vec<AnthropicWireMessage>)> {
    let mut system_parts = Vec::new();
    let mut out: Vec<AnthropicWireMessage> = Vec::new();

    for msg in messages {
        match msg.role {
            ChatRole::System => {
                let t = msg.content.trim();
                if !t.is_empty() {
                    system_parts.push(msg.content.clone());
                }
            }
            ChatRole::User | ChatRole::Assistant | ChatRole::Tool => {
                let role = if msg.role == ChatRole::Assistant {
                    "assistant"
                } else {
                    "user"
                };
                if let Some(prev) = out.last_mut()
                    && prev.role == role
                    && let Some(prev_str) = prev.content.as_str()
                {
                    let merged = format!("{prev_str}\n\n{}", msg.content);
                    prev.content = serde_json::Value::String(merged);
                    continue;
                }
                out.push(AnthropicWireMessage {
                    role,
                    content: serde_json::Value::String(msg.content.clone()),
                });
            }
        }
    }

    if out.is_empty() {
        return Err(AppError::invalid_input(
            "Anthropic requests require at least one non-system message",
        ));
    }
    ensure_leading_user_message(&mut out, false);

    let system = if system_parts.is_empty() {
        None
    } else {
        Some(system_parts.join("\n\n"))
    };
    Ok((system, out))
}

fn multimodal_content_to_blocks(content: &MultimodalContent) -> AppResult<Vec<serde_json::Value>> {
    match content {
        MultimodalContent::Text(text) => Ok(vec![json!({ "type": "text", "text": text })]),
        MultimodalContent::Parts(parts) => {
            let mut blocks = Vec::with_capacity(parts.len());
            for part in parts {
                match part {
                    VisionContentPart::Text { text } => {
                        blocks.push(json!({ "type": "text", "text": text }));
                    }
                    VisionContentPart::ImageUrl { image_url } => {
                        if let Some((mime, data)) = parse_data_uri(&image_url.url) {
                            blocks.push(json!({
                                "type": "image",
                                "source": {
                                    "type": "base64",
                                    "media_type": mime,
                                    "data": data
                                }
                            }));
                        } else if image_url.url.starts_with("http://")
                            || image_url.url.starts_with("https://")
                        {
                            blocks.push(json!({
                                "type": "image",
                                "source": {
                                    "type": "url",
                                    "url": image_url.url
                                }
                            }));
                        } else {
                            return Err(AppError::invalid_input(
                                "Unsupported image URL format for Anthropic provider",
                            ));
                        }
                    }
                }
            }
            Ok(blocks)
        }
    }
}

fn split_multimodal_messages(
    messages: &[MultimodalMessage],
) -> AppResult<(Option<String>, Vec<AnthropicWireMessage>)> {
    let mut system_parts = Vec::new();
    let mut out: Vec<AnthropicWireMessage> = Vec::new();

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
                    "assistant"
                } else {
                    "user"
                };
                let blocks = multimodal_content_to_blocks(&msg.content)?;
                if let Some(prev) = out.last_mut()
                    && prev.role == role
                    && let Some(arr) = prev.content.as_array_mut()
                {
                    arr.extend(blocks);
                    continue;
                }
                out.push(AnthropicWireMessage {
                    role,
                    content: serde_json::Value::Array(blocks),
                });
            }
        }
    }

    if out.is_empty() {
        return Err(AppError::invalid_input(
            "Anthropic requests require at least one non-system message",
        ));
    }
    ensure_leading_user_message(&mut out, true);

    let system = if system_parts.is_empty() {
        None
    } else {
        Some(system_parts.join("\n\n"))
    };
    Ok((system, out))
}

fn parse_tool_input_object(arguments_json: &str) -> serde_json::Value {
    match serde_json::from_str::<serde_json::Value>(arguments_json) {
        Ok(serde_json::Value::Object(map)) => serde_json::Value::Object(map),
        Ok(other) if !other.is_null() => json!({ "value": other }),
        _ => json!({}),
    }
}

fn ensure_anthropic_input_schema(schema: &serde_json::Value) -> serde_json::Value {
    match schema {
        serde_json::Value::Object(map) => {
            let mut cloned = map.clone();
            if !cloned.contains_key("type") {
                cloned.insert("type".to_string(), json!("object"));
            }
            serde_json::Value::Object(cloned)
        }
        _ => json!({ "type": "object", "properties": {} }),
    }
}

fn push_or_merge_anthropic_blocks(
    out: &mut Vec<AnthropicWireMessage>,
    role: &'static str,
    blocks: Vec<serde_json::Value>,
) {
    if let Some(prev) = out.last_mut()
        && prev.role == role
    {
        match &mut prev.content {
            serde_json::Value::Array(arr) => {
                arr.extend(blocks);
                return;
            }
            serde_json::Value::String(prev_text) => {
                let mut combined = vec![json!({ "type": "text", "text": prev_text.clone() })];
                combined.extend(blocks);
                prev.content = serde_json::Value::Array(combined);
                return;
            }
            _ => {}
        }
    }
    out.push(AnthropicWireMessage {
        role,
        content: serde_json::Value::Array(blocks),
    });
}

fn split_tool_messages(
    messages: &[ToolChatMessage],
) -> AppResult<(Option<String>, Vec<AnthropicWireMessage>)> {
    let mut system_parts = Vec::new();
    let mut out: Vec<AnthropicWireMessage> = Vec::new();

    for msg in messages {
        match msg.role {
            ChatRole::System => {
                if !msg.content.trim().is_empty() {
                    system_parts.push(msg.content.clone());
                }
            }
            ChatRole::User => {
                push_or_merge_anthropic_blocks(
                    &mut out,
                    "user",
                    vec![json!({ "type": "text", "text": msg.content })],
                );
            }
            ChatRole::Assistant => {
                let mut blocks = Vec::new();
                if !msg.content.is_empty() {
                    blocks.push(json!({ "type": "text", "text": msg.content }));
                }
                if let Some(calls) = msg.tool_calls.as_ref() {
                    for tc in calls {
                        blocks.push(json!({
                            "type": "tool_use",
                            "id": tc.id,
                            "name": tc.name,
                            "input": parse_tool_input_object(&tc.arguments_json),
                        }));
                    }
                }
                if blocks.is_empty() {
                    blocks.push(json!({ "type": "text", "text": "" }));
                }
                push_or_merge_anthropic_blocks(&mut out, "assistant", blocks);
            }
            ChatRole::Tool => {
                let mut block = serde_json::Map::new();
                block.insert("type".to_string(), json!("tool_result"));
                block.insert(
                    "tool_use_id".to_string(),
                    json!(msg.tool_call_id.as_deref().unwrap_or_default()),
                );
                block.insert("content".to_string(), json!(msg.content));
                if msg.is_error == Some(true) {
                    block.insert("is_error".to_string(), json!(true));
                }
                push_or_merge_anthropic_blocks(
                    &mut out,
                    "user",
                    vec![serde_json::Value::Object(block)],
                );
            }
        }
    }

    if out.is_empty() {
        return Err(AppError::invalid_input(
            "Anthropic requests require at least one non-system message",
        ));
    }
    ensure_leading_user_message(&mut out, true);

    // Guard against orphaned `tool_result` blocks whose preceding `tool_use` was truncated away.
    let mut seen_tool_use_ids = HashSet::new();
    for wire_msg in &mut out {
        if wire_msg.role == "assistant" {
            if let Some(blocks) = wire_msg.content.as_array() {
                for b in blocks {
                    if b.get("type").and_then(|v| v.as_str()) == Some("tool_use")
                        && let Some(id) = b.get("id").and_then(|v| v.as_str())
                    {
                        seen_tool_use_ids.insert(id.to_string());
                    }
                }
            }
        } else if let Some(blocks) = wire_msg.content.as_array_mut() {
            for b in blocks {
                let orphan_content = if b.get("type").and_then(|v| v.as_str()) == Some("tool_result")
                {
                    let tuid = b
                        .get("tool_use_id")
                        .and_then(|v| v.as_str())
                        .unwrap_or_default();
                    if !seen_tool_use_ids.contains(tuid) {
                        Some(
                            b.get("content")
                                .and_then(|v| v.as_str())
                                .unwrap_or_default()
                                .to_string(),
                        )
                    } else {
                        None
                    }
                } else {
                    None
                };
                if let Some(txt) = orphan_content {
                    *b = json!({
                        "type": "text",
                        "text": format!("[Tool Result]\n{txt}"),
                    });
                }
            }
        }
    }

    let system = if system_parts.is_empty() {
        None
    } else {
        Some(system_parts.join("\n\n"))
    };
    Ok((system, out))
}

fn build_cached_system_blocks(system: &str) -> serde_json::Value {
    json!([{
        "type": "text",
        "text": system,
        "cache_control": { "type": "ephemeral" }
    }])
}

fn build_anthropic_tools_payload(tools: &[ToolDef]) -> Vec<serde_json::Value> {
    let mut payload: Vec<serde_json::Value> = tools
        .iter()
        .map(|tool| {
            json!({
                "name": tool.name,
                "description": tool.description,
                "input_schema": ensure_anthropic_input_schema(&tool.parameters_schema),
            })
        })
        .collect();
    if let Some(last) = payload.last_mut()
        && let Some(obj) = last.as_object_mut()
    {
        obj.insert("cache_control".to_string(), json!({ "type": "ephemeral" }));
    }
    payload
}

fn build_anthropic_tool_choice(choice: &ToolChoice) -> serde_json::Value {
    match choice {
        ToolChoice::Auto => json!({ "type": "auto" }),
        ToolChoice::Required => json!({ "type": "any" }),
        ToolChoice::None => json!({ "type": "none" }),
        ToolChoice::Specific(name) => json!({ "type": "tool", "name": name }),
    }
}

#[derive(Debug, Deserialize)]
struct AnthropicModelsResponse {
    #[serde(default)]
    data: Vec<AnthropicModelEntry>,
    #[serde(default)]
    has_more: bool,
    last_id: Option<String>,
    after_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct AnthropicModelEntry {
    id: String,
}

#[derive(Debug, Deserialize)]
struct AnthropicUsage {
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    #[serde(default)]
    cache_read_input_tokens: Option<u64>,
    #[serde(default)]
    cache_creation_input_tokens: Option<u64>,
}

fn merge_anthropic_cache_usage(u: &AnthropicUsage, cache: &mut CacheUsageStats) {
    if let Some(read) = u.cache_read_input_tokens {
        cache.cache_read_input_tokens = read;
    }
    if let Some(created) = u.cache_creation_input_tokens {
        cache.cache_creation_input_tokens = created;
    }
}

fn log_anthropic_cache_usage(context: &str, model: &str, usage: Option<&Usage>, cache: &CacheUsageStats) {
    if cache.cache_read_input_tokens > 0 || cache.cache_creation_input_tokens > 0 {
        let prompt = usage.map(|u| u.prompt_tokens).unwrap_or(0);
        let completion = usage.map(|u| u.completion_tokens).unwrap_or(0);
        log::info!(
            "[anthropic] {context} model={model} prompt_tokens={prompt} completion_tokens={completion} cache_read_input_tokens={} cache_creation_input_tokens={}",
            cache.cache_read_input_tokens,
            cache.cache_creation_input_tokens
        );
    }
}

#[derive(Debug, Deserialize)]
struct AnthropicContentBlock {
    #[serde(rename = "type")]
    kind: String,
    text: Option<String>,
    thinking: Option<String>,
    id: Option<String>,
    name: Option<String>,
    input: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
struct AnthropicMessageResponse {
    #[serde(default)]
    content: Vec<AnthropicContentBlock>,
    stop_reason: Option<String>,
    usage: Option<AnthropicUsage>,
}

#[derive(Debug, Deserialize)]
struct AnthropicStreamContentBlock {
    #[serde(rename = "type")]
    kind: Option<String>,
    id: Option<String>,
    name: Option<String>,
    text: Option<String>,
    thinking: Option<String>,
    input: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
struct AnthropicStreamEnvelope {
    #[serde(rename = "type")]
    kind: Option<String>,
    index: Option<usize>,
    content_block: Option<AnthropicStreamContentBlock>,
    message: Option<AnthropicStreamMessage>,
    delta: Option<AnthropicStreamDelta>,
    usage: Option<AnthropicUsage>,
    error: Option<AnthropicStreamError>,
}

#[derive(Debug, Deserialize)]
struct AnthropicStreamMessage {
    usage: Option<AnthropicUsage>,
}

#[derive(Debug, Deserialize)]
struct AnthropicStreamDelta {
    #[serde(rename = "type")]
    kind: Option<String>,
    text: Option<String>,
    thinking: Option<String>,
    partial_json: Option<String>,
    stop_reason: Option<String>,
}

#[derive(Default)]
struct AnthropicToolStreamAcc {
    text: String,
    reasoning: String,
    tool_calls: BTreeMap<usize, (String, String, String)>,
    usage: Usage,
    cache_usage: CacheUsageStats,
    finish_reason: Option<String>,
}

enum AnthropicStreamMode {
    Unknown(Vec<u8>),
    Sse,
    Json(Vec<u8>),
}

#[derive(Debug, Deserialize)]
struct AnthropicStreamError {
    #[serde(rename = "type")]
    kind: Option<String>,
    message: Option<String>,
}

pub struct AnthropicProvider {
    id: String,
    base_url: String,
    api_key: String,
    model_caps: HashMap<String, ModelCaps>,
    transport: Arc<dyn Transport>,
    limiter: Arc<Semaphore>,
    retry: RetryConfig,
    review: bool,
}

impl AnthropicProvider {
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

    fn fallback_models(&self) -> Vec<ModelInfo> {
        CURATED_CLAUDE_MODELS
            .iter()
            .map(|id| ModelInfo {
                id: (*id).to_string(),
                display_name: None,
                caps: self.capabilities(id),
            })
            .collect()
    }

    fn handle_sse_event<F>(
        ev: &SseEvent,
        last_usage: &mut Option<Usage>,
        cache_usage: &mut CacheUsageStats,
        emit: &mut F,
    ) -> AppResult<bool>
    where
        F: FnMut(ChatEvent),
    {
        let trimmed = ev.data.trim();
        if trimmed.is_empty() {
            return Ok(false);
        }
        let Ok(parsed) = serde_json::from_str::<AnthropicStreamEnvelope>(trimmed) else {
            log::debug!("Ignoring non-JSON Anthropic SSE event: {trimmed}");
            return Ok(false);
        };

        let event_type = ev
            .event
            .as_deref()
            .or(parsed.kind.as_deref())
            .unwrap_or_default();

        match event_type {
            "message_start" => {
                if let Some(u) = parsed.message.and_then(|m| m.usage) {
                    let current = last_usage.get_or_insert_with(Usage::default);
                    if let Some(inp) = u.input_tokens {
                        current.prompt_tokens = inp;
                    }
                    if let Some(out) = u.output_tokens {
                        current.completion_tokens = out;
                    }
                    merge_anthropic_cache_usage(&u, cache_usage);
                }
            }
            "content_block_delta" => {
                if let Some(delta) = parsed.delta {
                    match delta.kind.as_deref() {
                        Some("text_delta") => {
                            if let Some(text) = delta.text
                                && !text.is_empty()
                            {
                                emit(ChatEvent::Delta { content: text });
                            }
                        }
                        Some("thinking_delta") => {
                            if let Some(thinking) = delta.thinking
                                && !thinking.is_empty()
                            {
                                emit(ChatEvent::Reasoning { content: thinking });
                            }
                        }
                        _ => {}
                    }
                }
            }
            "message_delta" => {
                if let Some(u) = parsed.usage {
                    let current = last_usage.get_or_insert_with(Usage::default);
                    if let Some(inp) = u.input_tokens {
                        current.prompt_tokens = inp;
                    }
                    if let Some(out) = u.output_tokens {
                        current.completion_tokens = out;
                    }
                    merge_anthropic_cache_usage(&u, cache_usage);
                }
            }
            "message_stop" => return Ok(true),
            "error" => {
                let err_kind = parsed
                    .error
                    .as_ref()
                    .and_then(|e| e.kind.as_deref())
                    .unwrap_or("api_error");
                let err_msg = parsed
                    .error
                    .as_ref()
                    .and_then(|e| e.message.clone())
                    .unwrap_or_else(|| "Anthropic stream error".to_string());
                return match err_kind {
                    "authentication_error" | "permission_error" => Err(AppError::auth(err_msg)),
                    "rate_limit_error" => Err(AppError::rate_limited(err_msg)),
                    _ => Err(AppError::http(err_msg)),
                };
            }
            _ => {}
        }

        Ok(false)
    }

    fn parse_tool_response(&self, body: &[u8]) -> AppResult<ToolCompletionResponse> {
        let parsed: AnthropicMessageResponse = serde_json::from_slice(body)
            .map_err(|e| AppError::http(format!("Invalid Anthropic tool response: {e}")))?;

        let mut text_parts = Vec::new();
        let mut thinking_parts = Vec::new();
        let mut tool_calls = Vec::new();

        for (idx, block) in parsed.content.into_iter().enumerate() {
            match block.kind.as_str() {
                "text" => {
                    if let Some(text) = block.text
                        && !text.is_empty()
                    {
                        text_parts.push(text);
                    }
                }
                "thinking" => {
                    if let Some(thinking) = block.thinking
                        && !thinking.is_empty()
                    {
                        thinking_parts.push(thinking);
                    }
                }
                "tool_use" => {
                    if let Some(name) = block.name {
                        let id = block
                            .id
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or_else(|| format!("toolu_{idx}"));
                        let input_val = block.input.unwrap_or_else(|| json!({}));
                        let arguments_json = serde_json::to_string(&input_val)
                            .unwrap_or_else(|_| "{}".to_string());
                        tool_calls.push(ToolCall {
                            id,
                            name,
                            arguments_json,
                        });
                    }
                }
                _ => {}
            }
        }

        let content = if text_parts.is_empty() {
            None
        } else {
            Some(text_parts.join(""))
        };
        let reasoning = if thinking_parts.is_empty() {
            None
        } else {
            Some(thinking_parts.join("\n"))
        };
        let mut cache_usage = CacheUsageStats::default();
        let usage = parsed
            .usage
            .map(|u| {
                merge_anthropic_cache_usage(&u, &mut cache_usage);
                Usage {
                    prompt_tokens: u.input_tokens.unwrap_or(0),
                    completion_tokens: u.output_tokens.unwrap_or(0),
                }
            })
            .unwrap_or_default();
        log_anthropic_cache_usage("complete_with_tools", &self.id, Some(&usage), &cache_usage);

        Ok(ToolCompletionResponse {
            content,
            reasoning,
            tool_calls,
            usage,
            finish_reason: parsed.stop_reason,
        })
    }

    fn handle_tool_sse_event(
        ev: &SseEvent,
        acc: &mut AnthropicToolStreamAcc,
        tx: &mpsc::UnboundedSender<ToolStreamEvent>,
    ) -> AppResult<bool> {
        let trimmed = ev.data.trim();
        if trimmed.is_empty() {
            return Ok(false);
        }
        let Ok(parsed) = serde_json::from_str::<AnthropicStreamEnvelope>(trimmed) else {
            log::debug!("Ignoring non-JSON Anthropic tool SSE event: {trimmed}");
            return Ok(false);
        };

        let event_type = ev
            .event
            .as_deref()
            .or(parsed.kind.as_deref())
            .unwrap_or_default();

        match event_type {
            "message_start" => {
                if let Some(u) = parsed.message.and_then(|m| m.usage) {
                    if let Some(inp) = u.input_tokens {
                        acc.usage.prompt_tokens = inp;
                    }
                    if let Some(out) = u.output_tokens {
                        acc.usage.completion_tokens = out;
                    }
                    merge_anthropic_cache_usage(&u, &mut acc.cache_usage);
                    let _ = tx.send(ToolStreamEvent::Usage(acc.usage.clone()));
                }
            }
            "content_block_start" => {
                if let Some(cb) = parsed.content_block {
                    let index = parsed.index.unwrap_or(acc.tool_calls.len());
                    match cb.kind.as_deref() {
                        Some("tool_use") => {
                            let id = cb
                                .id
                                .filter(|s| !s.trim().is_empty())
                                .unwrap_or_else(|| format!("toolu_{index}"));
                            let name = cb.name.unwrap_or_default();
                            let initial_args = cb
                                .input
                                .filter(|v| !v.as_object().is_some_and(|m| m.is_empty()))
                                .and_then(|v| serde_json::to_string(&v).ok())
                                .unwrap_or_default();
                            acc.tool_calls.insert(
                                index,
                                (id.clone(), name.clone(), initial_args.clone()),
                            );
                            let _ = tx.send(ToolStreamEvent::ToolCallDelta {
                                index,
                                id: Some(id),
                                name: (!name.is_empty()).then_some(name),
                                arguments_delta: initial_args,
                            });
                        }
                        Some("text") => {
                            if let Some(text) = cb.text
                                && !text.is_empty()
                            {
                                acc.text.push_str(&text);
                                let _ = tx.send(ToolStreamEvent::TextDelta(text));
                            }
                        }
                        Some("thinking") => {
                            if let Some(thinking) = cb.thinking
                                && !thinking.is_empty()
                            {
                                acc.reasoning.push_str(&thinking);
                                let _ = tx.send(ToolStreamEvent::ReasoningDelta(thinking));
                            }
                        }
                        _ => {}
                    }
                }
            }
            "content_block_delta" => {
                if let Some(delta) = parsed.delta {
                    match delta.kind.as_deref() {
                        Some("text_delta") => {
                            if let Some(text) = delta.text
                                && !text.is_empty()
                            {
                                acc.text.push_str(&text);
                                let _ = tx.send(ToolStreamEvent::TextDelta(text));
                            }
                        }
                        Some("thinking_delta") => {
                            if let Some(thinking) = delta.thinking
                                && !thinking.is_empty()
                            {
                                acc.reasoning.push_str(&thinking);
                                let _ = tx.send(ToolStreamEvent::ReasoningDelta(thinking));
                            }
                        }
                        Some("input_json_delta") => {
                            if let Some(partial) = delta.partial_json
                                && !partial.is_empty()
                            {
                                let index = parsed.index.unwrap_or_else(|| {
                                    acc.tool_calls.keys().next_back().copied().unwrap_or(0)
                                });
                                let entry = acc.tool_calls.entry(index).or_default();
                                entry.2.push_str(&partial);
                                let _ = tx.send(ToolStreamEvent::ToolCallDelta {
                                    index,
                                    id: None,
                                    name: None,
                                    arguments_delta: partial,
                                });
                            }
                        }
                        _ => {}
                    }
                }
            }
            "message_delta" => {
                if let Some(sr) = parsed
                    .delta
                    .and_then(|d| d.stop_reason)
                    .filter(|s| !s.is_empty())
                {
                    acc.finish_reason = Some(sr);
                }
                if let Some(u) = parsed.usage {
                    if let Some(inp) = u.input_tokens {
                        acc.usage.prompt_tokens = inp;
                    }
                    if let Some(out) = u.output_tokens {
                        acc.usage.completion_tokens = out;
                    }
                    merge_anthropic_cache_usage(&u, &mut acc.cache_usage);
                    let _ = tx.send(ToolStreamEvent::Usage(acc.usage.clone()));
                }
            }
            "message_stop" => return Ok(true),
            "error" => {
                let err_kind = parsed
                    .error
                    .as_ref()
                    .and_then(|e| e.kind.as_deref())
                    .unwrap_or("api_error");
                let err_msg = parsed
                    .error
                    .as_ref()
                    .and_then(|e| e.message.clone())
                    .unwrap_or_else(|| "Anthropic stream error".to_string());
                return match err_kind {
                    "authentication_error" | "permission_error" => Err(AppError::auth(err_msg)),
                    "rate_limit_error" => Err(AppError::rate_limited(err_msg)),
                    _ => Err(AppError::http(err_msg)),
                };
            }
            _ => {}
        }

        Ok(false)
    }
}

#[async_trait]
impl ChatProvider for AnthropicProvider {
    fn id(&self) -> &str {
        &self.id
    }

    fn kind(&self) -> ProviderKind {
        ProviderKind::Anthropic
    }

    fn capabilities(&self, model: &str) -> ModelCaps {
        self.model_caps
            .get(model)
            .cloned()
            .unwrap_or_else(|| guess_model_caps(model))
    }

    async fn list_models(&self) -> AppResult<Vec<ModelInfo>> {
        let cancel = CancellationToken::new();
        let base_url = anthropic_endpoint(&self.base_url, "models");
        let mut seen = HashSet::new();
        let mut seen_cursors = HashSet::new();
        let mut models = Vec::new();
        let mut after_cursor: Option<String> = None;

        for page_idx in 0..MAX_ANTHROPIC_MODEL_PAGES {
            let url = match after_cursor.as_deref() {
                None => base_url.clone(),
                Some(cursor) => {
                    if let Ok(mut parsed_url) = reqwest::Url::parse(&base_url) {
                        parsed_url.query_pairs_mut().append_pair("after_id", cursor);
                        parsed_url.into()
                    } else {
                        format!("{base_url}?after_id={cursor}")
                    }
                }
            };

            let resp = match send_with_retry_limited(
                self.transport.as_ref(),
                &self.limiter,
                TransportRequest {
                    method: TransportMethod::Get,
                    url,
                    headers: anthropic_headers(&self.api_key),
                    body: None,
                    timeout: Some(Duration::from_secs(20)),
                },
                &self.retry,
                &cancel,
            )
            .await
            {
                Ok(r) => r,
                Err(err) if err.code == "auth" => return Err(err),
                Err(err)
                    if page_idx == 0
                        && err.code == "http"
                        && (err.message.starts_with("HTTP 404")
                            || err.message.starts_with("HTTP 405")
                            || err.message.starts_with("HTTP 501")) =>
                {
                    return Ok(self.fallback_models());
                }
                Err(_) if page_idx > 0 && !models.is_empty() => break,
                Err(err) => return Err(err),
            };

            let parsed: AnthropicModelsResponse = serde_json::from_slice(&resp.body)
                .map_err(|e| AppError::http(format!("Invalid Anthropic models payload: {e}")))?;

            let last_entry_id = parsed.data.last().map(|e| e.id.clone());
            for entry in parsed.data {
                if seen.insert(entry.id.clone()) {
                    let caps = self.capabilities(&entry.id);
                    models.push(ModelInfo { id: entry.id, display_name: None, caps });
                }
            }

            if !parsed.has_more {
                break;
            }
            let next_cursor = parsed
                .after_id
                .or(parsed.last_id)
                .or(last_entry_id)
                .map(|c| c.trim().to_string())
                .filter(|c| !c.is_empty());
            match next_cursor {
                Some(c) if seen_cursors.insert(c.clone()) => {
                    after_cursor = Some(c);
                }
                _ => break,
            }
        }

        if models.is_empty() {
            return Ok(self.fallback_models());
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
        let (mut system, messages) = split_text_messages(&req.messages)?;

        if req.json_mode {
            const JSON_MODE_DIRECTIVE: &str = "Respond ONLY with valid raw JSON matching the requested schema (object or array). Do not wrap the response in markdown code fences or include any prose before or after the JSON.";
            system = Some(match system {
                Some(existing) if !existing.trim().is_empty() => {
                    format!("{existing}\n\n{JSON_MODE_DIRECTIVE}")
                }
                _ => JSON_MODE_DIRECTIVE.to_string(),
            });
        }

        let mut payload = json!({
            "model": req.model,
            "messages": messages,
            "max_tokens": req.max_tokens.unwrap_or(DEFAULT_MAX_TOKENS),
            "stream": false
        });
        if let Some(sys) = system {
            payload["system"] = json!(sys);
        }
        if let Some(temp) = req.temperature.or(Some(0.2)) {
            payload["temperature"] = json!(temp);
        }

        let url = anthropic_endpoint(&self.base_url, "messages");
        let resp = send_with_retry_limited(
            self.transport.as_ref(),
            &self.limiter,
            TransportRequest {
                method: TransportMethod::Post,
                url,
                headers: anthropic_headers(&self.api_key),
                body: Some(payload),
                timeout: Some(Duration::from_secs(180)),
            },
            &self.retry,
            &cancel,
        )
        .await?;

        let parsed: AnthropicMessageResponse = serde_json::from_slice(&resp.body)
            .map_err(|e| AppError::http(format!("Invalid Anthropic completion response: {e}")))?;
        let mut content = parsed
            .content
            .into_iter()
            .filter(|b| b.kind == "text")
            .filter_map(|b| b.text)
            .collect::<Vec<_>>()
            .join("");
        if self.review && parsed.stop_reason.as_deref().is_some_and(|s| s != "end_turn") {
            content.clear();
        }
        if req.json_mode && !content.trim().is_empty() {
            let extracted = crate::llm::repair::extract_json_str(&content);
            if serde_json::from_str::<serde_json::Value>(extracted).is_ok() {
                content = extracted.to_string();
            } else {
                let repaired = crate::llm::repair::repair_unescaped_latex_in_json(extracted);
                if serde_json::from_str::<serde_json::Value>(&repaired).is_ok() {
                    content = repaired;
                }
            }
        }
        let usage = parsed.usage.map(|u| Usage {
            prompt_tokens: u.input_tokens.unwrap_or(0),
            completion_tokens: u.output_tokens.unwrap_or(0),
        });
        Ok(CompletionResponse { content, usage })
    }

    async fn complete_multimodal(
        &self,
        req: MultimodalCompletionRequest,
        cancel: CancellationToken,
    ) -> AppResult<CompletionResponse> {
        let (system, messages) = split_multimodal_messages(&req.messages)?;

        let mut payload = json!({
            "model": req.model,
            "messages": messages,
            "max_tokens": req.max_tokens.unwrap_or(DEFAULT_MAX_TOKENS),
            "stream": false
        });
        if let Some(sys) = system {
            payload["system"] = json!(sys);
        }
        if let Some(temp) = req.temperature {
            payload["temperature"] = json!(temp);
        }

        let url = anthropic_endpoint(&self.base_url, "messages");
        let resp = send_with_retry_limited(
            self.transport.as_ref(),
            &self.limiter,
            TransportRequest {
                method: TransportMethod::Post,
                url,
                headers: anthropic_headers(&self.api_key),
                body: Some(payload),
                timeout: Some(Duration::from_secs(120)),
            },
            &self.retry,
            &cancel,
        )
        .await?;

        let parsed: AnthropicMessageResponse = serde_json::from_slice(&resp.body).map_err(|e| {
            AppError::http(format!("Invalid Anthropic multimodal response: {e}"))
        })?;
        let complete = !self.review || parsed.stop_reason.as_deref().is_none_or(|s| s == "end_turn");
        let content = parsed
            .content
            .into_iter()
            .filter(|b| complete && b.kind == "text")
            .filter_map(|b| b.text)
            .collect::<Vec<_>>()
            .join("");
        let usage = parsed.usage.map(|u| Usage {
            prompt_tokens: u.input_tokens.unwrap_or(0),
            completion_tokens: u.output_tokens.unwrap_or(0),
        });
        Ok(CompletionResponse { content, usage })
    }

    async fn complete_with_tools(
        &self,
        req: ToolCompletionRequest,
        cancel: CancellationToken,
    ) -> AppResult<ToolCompletionResponse> {
        let (system, messages) = split_tool_messages(&req.messages)?;

        let mut payload = json!({
            "model": req.model,
            "messages": messages,
            "max_tokens": req.max_tokens.unwrap_or(DEFAULT_MAX_TOKENS),
            "stream": false
        });
        if let Some(sys) = system {
            payload["system"] = build_cached_system_blocks(&sys);
        }
        if let Some(temp) = req.temperature {
            payload["temperature"] = json!(temp);
        }
        if !req.tools.is_empty() {
            payload["tools"] = serde_json::Value::Array(build_anthropic_tools_payload(&req.tools));
            payload["tool_choice"] = build_anthropic_tool_choice(&req.tool_choice);
        }

        let url = anthropic_endpoint(&self.base_url, "messages");
        let resp = send_with_retry_limited(
            self.transport.as_ref(),
            &self.limiter,
            TransportRequest {
                method: TransportMethod::Post,
                url,
                headers: anthropic_headers(&self.api_key),
                body: Some(payload),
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

impl AnthropicProvider {
    async fn chat_stream_with_idle_timeout(
        &self,
        req: ChatStreamRequest,
        cancel: CancellationToken,
        tx: mpsc::UnboundedSender<ChatEvent>,
        idle_timeout: Duration,
    ) -> AppResult<Option<Usage>> {
        let (system, messages) = split_text_messages(&req.messages)?;

        let mut payload = json!({
            "model": req.model,
            "messages": messages,
            "max_tokens": req.max_tokens.unwrap_or(DEFAULT_MAX_TOKENS),
            "stream": true
        });
        if let Some(sys) = system {
            payload["system"] = build_cached_system_blocks(&sys);
        }
        if let Some(temp) = req.temperature {
            payload["temperature"] = json!(temp);
        }

        let url = anthropic_endpoint(&self.base_url, "messages");
        let (mut stream, _stream_permit) = send_stream_with_retry_limited(
            self.transport.as_ref(),
            &self.limiter,
            TransportRequest {
                method: TransportMethod::Post,
                url,
                headers: anthropic_headers(&self.api_key),
                body: Some(payload),
                timeout: None,
            },
            &self.retry,
            &cancel,
        )
        .await?;

        let mut parser = SseParser::new();
        let mut last_usage: Option<Usage> = None;
        let mut cache_usage = CacheUsageStats::default();
        let mut done_seen = false;
        let mut emit = |ev: ChatEvent| {
            let _ = tx.send(ev);
        };

        loop {
            tokio::select! {
                _ = cancel.cancelled() => {
                    log_anthropic_cache_usage("chat_stream", &req.model, last_usage.as_ref(), &cache_usage);
                    emit(ChatEvent::Done { usage: last_usage.clone() });
                    return Ok(last_usage);
                }
                next = tokio::time::timeout(idle_timeout, stream.next()) => {
                    match next {
                        Ok(Some(Ok(bytes))) => {
                            for ev in parser.try_push_events(&bytes)? {
                                if Self::handle_sse_event(&ev, &mut last_usage, &mut cache_usage, &mut emit)? {
                                    done_seen = true;
                                    break;
                                }
                            }
                            if done_seen {
                                break;
                            }
                        }
                        Ok(Some(Err(err))) => return Err(err),
                        Ok(None) => break,
                        Err(_) => {
                            return Err(AppError::network(format!(
                                "Anthropic SSE stream stalled without chunks for {}s",
                                idle_timeout.as_secs()
                            )));
                        }
                    }
                }
            }
        }

        if !done_seen {
            for ev in parser.finish_events() {
                if Self::handle_sse_event(&ev, &mut last_usage, &mut cache_usage, &mut emit)? {
                    break;
                }
            }
        }

        log_anthropic_cache_usage("chat_stream", &req.model, last_usage.as_ref(), &cache_usage);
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

        let (system, messages) = split_tool_messages(&req.messages)?;
        let mut payload = json!({
            "model": req.model,
            "messages": messages,
            "max_tokens": req.max_tokens.unwrap_or(DEFAULT_MAX_TOKENS),
            "stream": true
        });
        if let Some(sys) = system {
            payload["system"] = build_cached_system_blocks(&sys);
        }
        if let Some(temp) = req.temperature {
            payload["temperature"] = json!(temp);
        }
        if !req.tools.is_empty() {
            payload["tools"] = serde_json::Value::Array(build_anthropic_tools_payload(&req.tools));
            payload["tool_choice"] = build_anthropic_tool_choice(&req.tool_choice);
        }

        let url = anthropic_endpoint(&self.base_url, "messages");
        let (mut stream, _stream_permit) = send_stream_with_retry_limited(
            self.transport.as_ref(),
            &self.limiter,
            TransportRequest {
                method: TransportMethod::Post,
                url,
                headers: anthropic_headers(&self.api_key),
                body: Some(payload),
                timeout: None,
            },
            &self.retry,
            &cancel,
        )
        .await?;

        let mut mode = AnthropicStreamMode::Unknown(Vec::new());
        let mut parser = SseParser::new();
        let mut acc = AnthropicToolStreamAcc::default();
        let mut done_seen = false;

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
                                AnthropicStreamMode::Unknown(pending) => {
                                    if pending.len().saturating_add(bytes.len()) > MAX_HTTP_RESPONSE_BYTES {
                                        return Err(AppError::http(format!(
                                            "Anthropic stream response exceeded {MAX_HTTP_RESPONSE_BYTES} byte limit"
                                        )));
                                    }
                                    pending.extend_from_slice(&bytes);
                                    match looks_like_json_body(pending) {
                                        None => {}
                                        Some(true) => {
                                            let buf = std::mem::take(pending);
                                            mode = AnthropicStreamMode::Json(buf);
                                        }
                                        Some(false) => {
                                            let buf = std::mem::take(pending);
                                            mode = AnthropicStreamMode::Sse;
                                            sse_bytes_to_parse = Some(buf);
                                        }
                                    }
                                }
                                AnthropicStreamMode::Json(buf) => {
                                    if buf.len().saturating_add(bytes.len()) > MAX_HTTP_RESPONSE_BYTES {
                                        return Err(AppError::http(format!(
                                            "Anthropic stream response exceeded {MAX_HTTP_RESPONSE_BYTES} byte limit"
                                        )));
                                    }
                                    buf.extend_from_slice(&bytes);
                                }
                                AnthropicStreamMode::Sse => {
                                    sse_bytes_to_parse = Some(bytes.to_vec());
                                }
                            }

                            if let Some(chunk_bytes) = sse_bytes_to_parse {
                                for ev in parser.try_push_events(&chunk_bytes)? {
                                    if Self::handle_tool_sse_event(&ev, &mut acc, &tx)? {
                                        done_seen = true;
                                        break;
                                    }
                                }
                            }
                            if done_seen {
                                break;
                            }
                        }
                        Ok(Some(Err(err))) => return Err(err),
                        Ok(None) => break,
                        Err(_) => {
                            return Err(AppError::network(format!(
                                "Anthropic SSE tool stream stalled without chunks for {}s",
                                idle_timeout.as_secs()
                            )));
                        }
                    }
                }
            }
        }

        match mode {
            AnthropicStreamMode::Json(raw) => {
                let resp = self.parse_tool_response(&raw)?;
                emit_tool_completion_as_stream_events(&resp, &tx);
                return Ok(resp);
            }
            AnthropicStreamMode::Unknown(raw) => {
                if !raw.is_empty() && looks_like_json_body(&raw) == Some(true) {
                    let resp = self.parse_tool_response(&raw)?;
                    emit_tool_completion_as_stream_events(&resp, &tx);
                    return Ok(resp);
                }
            }
            AnthropicStreamMode::Sse => {
                if !done_seen {
                    for ev in parser.finish_events() {
                        if Self::handle_tool_sse_event(&ev, &mut acc, &tx)? {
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
                format!("toolu_{idx}")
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

        log_anthropic_cache_usage("stream_with_tools", &req.model, Some(&acc.usage), &acc.cache_usage);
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
    use wiremock::matchers::{body_partial_json, header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::llm::ImageUrlDetail;
    use crate::llm::transport::DirectHttpTransport;

    fn make_anthropic(uri: &str) -> AnthropicProvider {
        AnthropicProvider::new(
            "ant-1".to_string(),
            uri.to_string(),
            "sk-ant-test".to_string(),
            HashMap::new(),
            Arc::new(DirectHttpTransport::new(crate::http_client())),
            Arc::new(Semaphore::new(4)),
            RetryConfig::no_retry(),
        )
    }

    #[tokio::test]
    async fn chat_stream_hoists_system_sends_headers_and_emits_thinking_text_and_usage() {
        let server = MockServer::start().await;
        let sse = concat!(
            "event: message_start\n",
            "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":21,\"output_tokens\":0}}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"Step 1\"}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"text_delta\",\"text\":\"Answer\"}}\n\n",
            "event: message_delta\n",
            "data: {\"type\":\"message_delta\",\"usage\":{\"output_tokens\":9}}\n\n",
            "event: message_stop\n",
            "data: {\"type\":\"message_stop\"}\n\n"
        );

        Mock::given(method("POST"))
            .and(path("/v1/messages"))
            .and(header("x-api-key", "sk-ant-test"))
            .and(header("anthropic-version", "2023-06-01"))
            .and(body_partial_json(serde_json::json!({
                "model": "claude-sonnet-4-20250514",
                "system": [{
                    "type": "text",
                    "text": "Be concise",
                    "cache_control": { "type": "ephemeral" }
                }],
                "max_tokens": 8192,
                "messages": [{"role": "user", "content": "Explain"}]
            })))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(sse),
            )
            .mount(&server)
            .await;

        let provider = make_anthropic(&server.uri());
        let (tx, mut rx) = mpsc::unbounded_channel();
        let usage = provider
            .chat_stream(
                ChatStreamRequest {
                    model: "claude-sonnet-4-20250514".to_string(),
                    messages: vec![
                        ChatMessage {
                            role: ChatRole::System,
                            content: "Be concise".to_string(),
                        },
                        ChatMessage {
                            role: ChatRole::User,
                            content: "Explain".to_string(),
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
            prompt_tokens: 21,
            completion_tokens: 9,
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
                    content: "Step 1".to_string()
                },
                ChatEvent::Delta {
                    content: "Answer".to_string()
                },
                ChatEvent::Done {
                    usage: Some(expected)
                },
            ]
        );
    }

    #[tokio::test]
    async fn complete_multimodal_sends_base64_image_source() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/messages"))
            .and(header("x-api-key", "sk-ant-test"))
            .and(body_partial_json(serde_json::json!({
                "messages": [{
                    "role": "user",
                    "content": [
                        {"type": "text", "text": "Describe"},
                        {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "QUJD"}}
                    ]
                }]
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "content": [
                    {"type": "thinking", "thinking": "hmm"},
                    {"type": "text", "text": "Diagram of A"}
                ],
                "usage": {"input_tokens": 100, "output_tokens": 15}
            })))
            .mount(&server)
            .await;

        let provider = make_anthropic(&server.uri());
        let resp = provider
            .complete_multimodal(
                MultimodalCompletionRequest {
                    model: "claude-3-7-sonnet-20250219".to_string(),
                    messages: vec![MultimodalMessage {
                        role: ChatRole::User,
                        content: MultimodalContent::Parts(vec![
                            VisionContentPart::Text {
                                text: "Describe".to_string(),
                            },
                            VisionContentPart::ImageUrl {
                                image_url: ImageUrlDetail {
                                    url: "data:image/png;base64,QUJD".to_string(),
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
        assert_eq!(resp.content, "Diagram of A");
        assert_eq!(
            resp.usage,
            Some(Usage {
                prompt_tokens: 100,
                completion_tokens: 15
            })
        );
    }

    #[tokio::test]
    async fn list_models_parses_live_falls_back_on_404_and_never_falls_back_on_401() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .and(header("x-api-key", "sk-ant-test"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [{"id": "claude-sonnet-4-20250514"}]
            })))
            .mount(&server)
            .await;

        let provider = make_anthropic(&server.uri());
        let models = provider.list_models().await.unwrap();
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, "claude-sonnet-4-20250514");
        assert!(models[0].caps.reasoning);

        server.reset().await;
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .respond_with(ResponseTemplate::new(404).set_body_string("not found"))
            .mount(&server)
            .await;

        let fallback = provider.list_models().await.unwrap();
        assert!(fallback.len() >= 4);
        assert!(fallback.iter().any(|m| m.id == "claude-sonnet-4-20250514"));

        server.reset().await;
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .respond_with(ResponseTemplate::new(401).set_body_string("invalid key"))
            .mount(&server)
            .await;

        let err = provider.list_models().await.unwrap_err();
        assert_eq!(err.code, "auth");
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

        let provider = AnthropicProvider::new(
            "ant1".to_string(),
            "http://127.0.0.1:1".to_string(),
            "sk-ant".to_string(),
            HashMap::new(),
            Arc::new(StalledStreamTransport),
            Arc::new(Semaphore::new(2)),
            RetryConfig::no_retry(),
        );
        let (tx, _rx) = mpsc::unbounded_channel();
        let err = provider
            .chat_stream_with_idle_timeout(
                ChatStreamRequest {
                    model: "claude-sonnet-4-20250514".to_string(),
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
    async fn complete_text_json_mode_avoids_assistant_prefill_and_extracts_object_or_array() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/messages"))
            .and(header("x-api-key", "sk-ant-test"))
            .and(body_partial_json(serde_json::json!({
                "model": "claude-sonnet-4-20250514",
                "messages": [
                    {"role": "user", "content": "Return key/value JSON."}
                ]
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "content": [
                    {"type": "text", "text": "```json\n{\"status\": \"ok\", \"count\": 3}\n```"}
                ],
                "usage": {"input_tokens": 42, "output_tokens": 11}
            })))
            .mount(&server)
            .await;

        let provider = make_anthropic(&server.uri());
        let resp = provider
            .complete_text(
                TextCompletionRequest {
                    model: "claude-sonnet-4-20250514".to_string(),
                    messages: vec![
                        ChatMessage {
                            role: ChatRole::System,
                            content: "Extract metadata.".to_string(),
                        },
                        ChatMessage {
                            role: ChatRole::User,
                            content: "Return key/value JSON.".to_string(),
                        },
                    ],
                    json_mode: true,
                    temperature: Some(0.1),
                    max_tokens: Some(512),
                },
                CancellationToken::new(),
            )
            .await
            .unwrap();

        let parsed: serde_json::Value = serde_json::from_str(&resp.content).unwrap();
        assert_eq!(parsed["status"], "ok");
        assert_eq!(parsed["count"], 3);
        assert_eq!(
            resp.usage,
            Some(Usage {
                prompt_tokens: 42,
                completion_tokens: 11
            })
        );

        let recorded = server.received_requests().await.unwrap();
        assert_eq!(recorded.len(), 1);
        let body: serde_json::Value = serde_json::from_slice(&recorded[0].body).unwrap();
        assert_eq!(body["messages"].as_array().unwrap().len(), 1);
        assert_eq!(body["messages"][0]["role"], "user");
        let sys = body["system"].as_str().unwrap_or("");
        assert!(sys.contains("Extract metadata."));
        assert!(sys.contains("Respond ONLY with valid raw JSON"));

        // JSON array response is preserved intact without corrupting with '{' prefill!
        server.reset().await;
        Mock::given(method("POST"))
            .and(path("/v1/messages"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "content": [
                    {"type": "text", "text": "[\"alpha\", \"beta\"]"}
                ]
            })))
            .mount(&server)
            .await;

        let resp2 = provider
            .complete_text(
                TextCompletionRequest {
                    model: "claude-sonnet-4-20250514".to_string(),
                    messages: vec![ChatMessage {
                        role: ChatRole::User,
                        content: "Return JSON array".to_string(),
                    }],
                    json_mode: true,
                    temperature: None,
                    max_tokens: None,
                },
                CancellationToken::new(),
            )
            .await
            .unwrap();
        let parsed2: Vec<String> = serde_json::from_str(&resp2.content).unwrap();
        assert_eq!(parsed2, vec!["alpha", "beta"]);
    }

    #[tokio::test]
    async fn preserves_leading_assistant_and_paginates_list_models() {
        use wiremock::{Request, Respond};

        // 1. Keep the opening question when the assistant spoke first.
        let (_, text_msgs) = split_text_messages(&[
            ChatMessage::assistant("Do you agree?"),
            ChatMessage::user("Yes"),
        ])
        .unwrap();
        assert_eq!(text_msgs.len(), 3);
        assert_eq!(text_msgs[0].role, "user");
        assert_eq!(text_msgs[1].role, "assistant");
        assert_eq!(text_msgs[1].content, "Do you agree?");
        assert_eq!(text_msgs[2].content, "Yes");

        // Orphaned tool_result without preceding tool_use degrades safely to text block
        let (_, tool_msgs) = split_tool_messages(&[
            ToolChatMessage::assistant("Orphaned"),
            ToolChatMessage::tool_result("missing_call", "rag_search", "chunk text", false),
            ToolChatMessage::user("Next question"),
        ])
        .unwrap();
        assert_eq!(tool_msgs[0].role, "user");
        assert_eq!(tool_msgs[0].content[0]["type"], "text");
        assert_eq!(tool_msgs[1].content[0]["text"], "Orphaned");

        // 2. list_models consumes has_more + last_id/after_id pagination
        struct PagedAnthropicModels;
        impl Respond for PagedAnthropicModels {
            fn respond(&self, req: &Request) -> ResponseTemplate {
                if req.url.query() == Some("after_id=claude-sonnet-4-20250514") {
                    ResponseTemplate::new(200).set_body_json(json!({
                        "data": [{"id": "claude-opus-4-20250514"}],
                        "has_more": false,
                        "last_id": "claude-opus-4-20250514"
                    }))
                } else {
                    ResponseTemplate::new(200).set_body_json(json!({
                        "data": [{"id": "claude-sonnet-4-20250514"}],
                        "has_more": true,
                        "last_id": "claude-sonnet-4-20250514"
                    }))
                }
            }
        }

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .respond_with(PagedAnthropicModels)
            .mount(&server)
            .await;

        let provider = make_anthropic(&server.uri());
        let models = provider.list_models().await.unwrap();
        let ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(
            ids,
            vec!["claude-sonnet-4-20250514", "claude-opus-4-20250514"]
        );
    }

    #[tokio::test]
    async fn complete_with_tools_serializes_anthropic_blocks_and_parses_tool_use() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/messages"))
            .and(header("x-api-key", "sk-ant-test"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "content": [
                    { "type": "thinking", "thinking": "Checking cited chunk first." },
                    { "type": "text", "text": "Fetching chunk c-1." },
                    {
                        "type": "tool_use",
                        "id": "toolu_01XYZ",
                        "name": "fetch_chunks_by_id",
                        "input": { "chunkIds": ["c-1", "c-2"] }
                    }
                ],
                "stop_reason": "tool_use",
                "usage": { "input_tokens": 95, "output_tokens": 37 }
            })))
            .mount(&server)
            .await;

        let provider = make_anthropic(&server.uri());
        let resp = provider
            .complete_with_tools(
                ToolCompletionRequest {
                    model: "claude-sonnet-4-20250514".to_string(),
                    messages: vec![
                        ToolChatMessage::system("Audit claims strictly."),
                        ToolChatMessage::user("Verify section 4."),
                        ToolChatMessage::assistant_tool_calls(
                            "Running linters.",
                            vec![
                                ToolCall {
                                    id: "toolu_prev_1".to_string(),
                                    name: "run_manuscript_linters".to_string(),
                                    arguments_json: "{\"projectId\":\"p1\"}".to_string(),
                                },
                                ToolCall {
                                    id: "toolu_prev_2".to_string(),
                                    name: "lookup_result_facts".to_string(),
                                    arguments_json: "{\"factCodes\":[\"N001\"]}".to_string(),
                                },
                            ],
                        ),
                        ToolChatMessage::tool_result(
                            "toolu_prev_1",
                            "run_manuscript_linters",
                            "0 errors",
                            false,
                        ),
                        ToolChatMessage::tool_result(
                            "toolu_prev_2",
                            "lookup_result_facts",
                            "Not found",
                            true,
                        ),
                    ],
                    tools: vec![ToolDef {
                        name: "fetch_chunks_by_id".to_string(),
                        description: "Fetch chunks verbatim".to_string(),
                        parameters_schema: json!({
                            "type": "object",
                            "properties": {
                                "chunkIds": { "type": "array", "items": { "type": "string" } }
                            },
                            "required": ["chunkIds"]
                        }),
                    }],
                    tool_choice: ToolChoice::Required,
                    temperature: Some(0.0),
                    max_tokens: Some(1024),
                },
                CancellationToken::new(),
            )
            .await
            .unwrap();

        assert_eq!(resp.content.as_deref(), Some("Fetching chunk c-1."));
        assert_eq!(
            resp.reasoning.as_deref(),
            Some("Checking cited chunk first.")
        );
        assert_eq!(resp.finish_reason.as_deref(), Some("tool_use"));
        assert_eq!(resp.tool_calls.len(), 1);
        assert_eq!(resp.tool_calls[0].id, "toolu_01XYZ");
        assert_eq!(resp.tool_calls[0].name, "fetch_chunks_by_id");
        let parsed_args: serde_json::Value =
            serde_json::from_str(&resp.tool_calls[0].arguments_json).unwrap();
        assert_eq!(parsed_args["chunkIds"], json!(["c-1", "c-2"]));
        assert_eq!(
            resp.usage,
            Usage {
                prompt_tokens: 95,
                completion_tokens: 37
            }
        );

        let recorded = server.received_requests().await.unwrap();
        assert_eq!(recorded.len(), 1);
        let body: serde_json::Value = serde_json::from_slice(&recorded[0].body).unwrap();
        assert_eq!(
            body["system"],
            json!([{
                "type": "text",
                "text": "Audit claims strictly.",
                "cache_control": { "type": "ephemeral" }
            }])
        );
        assert_eq!(body["tools"][0]["name"], "fetch_chunks_by_id");
        assert_eq!(body["tools"][0]["input_schema"]["type"], "object");
        assert_eq!(
            body["tools"][0]["cache_control"],
            json!({ "type": "ephemeral" })
        );
        assert_eq!(body["tool_choice"], json!({ "type": "any" }));
        // Assistant turn has text + 2 tool_use blocks
        assert_eq!(body["messages"][1]["role"], "assistant");
        assert_eq!(body["messages"][1]["content"][0]["type"], "text");
        assert_eq!(body["messages"][1]["content"][1]["type"], "tool_use");
        assert_eq!(body["messages"][1]["content"][2]["type"], "tool_use");
        // Two consecutive ChatRole::Tool results must merge into ONE Anthropic user message!
        assert_eq!(body["messages"].as_array().unwrap().len(), 3);
        assert_eq!(body["messages"][2]["role"], "user");
        assert_eq!(body["messages"][2]["content"][0]["type"], "tool_result");
        assert_eq!(
            body["messages"][2]["content"][0]["tool_use_id"],
            "toolu_prev_1"
        );
        assert_eq!(body["messages"][2]["content"][1]["type"], "tool_result");
        assert_eq!(body["messages"][2]["content"][1]["is_error"], true);
    }

    #[tokio::test]
    async fn stream_with_tools_handles_thinking_text_input_json_delta_and_usage() {
        let server = MockServer::start().await;
        let sse = concat!(
            "event: message_start\n",
            "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":60,\"output_tokens\":0}}}\n\n",
            "event: content_block_start\n",
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\"}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"Inspecting claim.\"}}\n\n",
            "event: content_block_start\n",
            "data: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"text_delta\",\"text\":\"Checking chunk.\"}}\n\n",
            "event: content_block_start\n",
            "data: {\"type\":\"content_block_start\",\"index\":2,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu_stream_1\",\"name\":\"fetch_chunks_by_id\",\"input\":{}}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"index\":2,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"chunkIds\\\":[\"}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"index\":2,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"\\\"c-9\\\"]}\"}}\n\n",
            "event: message_delta\n",
            "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":28}}\n\n",
            "event: message_stop\n",
            "data: {\"type\":\"message_stop\"}\n\n"
        );

        Mock::given(method("POST"))
            .and(path("/v1/messages"))
            .and(body_partial_json(json!({ "stream": true })))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(sse),
            )
            .mount(&server)
            .await;

        let provider = make_anthropic(&server.uri());
        let (tx, mut rx) = mpsc::unbounded_channel();
        let resp = provider
            .stream_with_tools(
                ToolCompletionRequest {
                    model: "claude-sonnet-4-20250514".to_string(),
                    messages: vec![ToolChatMessage::user("Verify c-9")],
                    tools: vec![ToolDef {
                        name: "fetch_chunks_by_id".to_string(),
                        description: "Fetch chunks".to_string(),
                        parameters_schema: json!({"type": "object"}),
                    }],
                    tool_choice: ToolChoice::Auto,
                    temperature: None,
                    max_tokens: Some(1024),
                },
                CancellationToken::new(),
                tx,
            )
            .await
            .unwrap();

        assert_eq!(resp.reasoning.as_deref(), Some("Inspecting claim."));
        assert_eq!(resp.content.as_deref(), Some("Checking chunk."));
        assert_eq!(resp.finish_reason.as_deref(), Some("tool_use"));
        assert_eq!(resp.usage, Usage { prompt_tokens: 60, completion_tokens: 28 });
        assert_eq!(resp.tool_calls.len(), 1);
        assert_eq!(resp.tool_calls[0].id, "toolu_stream_1");
        assert_eq!(resp.tool_calls[0].name, "fetch_chunks_by_id");
        let args: serde_json::Value =
            serde_json::from_str(&resp.tool_calls[0].arguments_json).unwrap();
        assert_eq!(args["chunkIds"], json!(["c-9"]));

        let mut events = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            events.push(ev);
        }
        assert!(events.contains(&ToolStreamEvent::ReasoningDelta("Inspecting claim.".to_string())));
        assert!(events.contains(&ToolStreamEvent::TextDelta("Checking chunk.".to_string())));
        assert!(events.contains(&ToolStreamEvent::Done(Some("tool_use".to_string()))));
    }

    #[tokio::test]
    async fn prompt_caching_marks_system_and_last_tool_and_parses_cache_tokens_cleanly() {
        let server = MockServer::start().await;
        let sse = concat!(
            "event: message_start\n",
            "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":50,\"output_tokens\":0,\"cache_creation_input_tokens\":1200,\"cache_read_input_tokens\":8400}}}\n\n",
            "event: content_block_start\n",
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Cached answer.\"}}\n\n",
            "event: message_delta\n",
            "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":14,\"cache_read_input_tokens\":8400}}\n\n",
            "event: message_stop\n",
            "data: {\"type\":\"message_stop\"}\n\n"
        );

        Mock::given(method("POST"))
            .and(path("/v1/messages"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(sse),
            )
            .mount(&server)
            .await;

        let provider = make_anthropic(&server.uri());
        let (tx, _rx) = mpsc::unbounded_channel();
        let resp = provider
            .stream_with_tools(
                ToolCompletionRequest {
                    model: "claude-sonnet-4-20250514".to_string(),
                    messages: vec![
                        ToolChatMessage::system("Stable static system instructions."),
                        ToolChatMessage::user("Solve problem 1."),
                    ],
                    tools: vec![
                        ToolDef {
                            name: "rag_search_scope".to_string(),
                            description: "Search chunks".to_string(),
                            parameters_schema: json!({"type": "object"}),
                        },
                        ToolDef {
                            name: "fetch_chunks_by_id".to_string(),
                            description: "Fetch exact chunks".to_string(),
                            parameters_schema: json!({"type": "object"}),
                        },
                    ],
                    tool_choice: ToolChoice::Auto,
                    temperature: None,
                    max_tokens: Some(512),
                },
                CancellationToken::new(),
                tx,
            )
            .await
            .unwrap();

        assert_eq!(resp.content.as_deref(), Some("Cached answer."));
        assert_eq!(resp.usage, Usage { prompt_tokens: 50, completion_tokens: 14 });

        let recorded = server.received_requests().await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&recorded[0].body).unwrap();
        assert_eq!(
            body["system"],
            json!([{
                "type": "text",
                "text": "Stable static system instructions.",
                "cache_control": { "type": "ephemeral" }
            }])
        );
        // Only the LAST tool definition gets cache_control
        assert!(body["tools"][0].get("cache_control").is_none());
        assert_eq!(
            body["tools"][1]["cache_control"],
            json!({ "type": "ephemeral" })
        );

        // Verify cache token parsing directly via SSE helper
        let mut cache_stats = CacheUsageStats::default();
        let mut last_usage = None;
        let mut noop = |_ev: ChatEvent| {};
        let start_ev = SseEvent {
            event: Some("message_start".to_string()),
            data: r#"{"type":"message_start","message":{"usage":{"input_tokens":50,"output_tokens":0,"cache_creation_input_tokens":1200,"cache_read_input_tokens":8400}}}"#.to_string(),
        };
        AnthropicProvider::handle_sse_event(&start_ev, &mut last_usage, &mut cache_stats, &mut noop).unwrap();
        assert_eq!(cache_stats.cache_creation_input_tokens, 1200);
        assert_eq!(cache_stats.cache_read_input_tokens, 8400);
    }
}
