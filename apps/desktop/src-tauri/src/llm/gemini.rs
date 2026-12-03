use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt;
use serde::Deserialize;
use serde_json::json;
use tokio::sync::{Semaphore, mpsc};
use tokio_util::sync::CancellationToken;

use crate::error::{AppError, AppResult};
use crate::llm::gateway::{
    RetryConfig, acquire_permit, map_http_status_error, send_stream_with_retry, send_with_retry,
};
use crate::llm::sse::SseParser;
use crate::llm::transport::{Transport, TransportMethod, TransportRequest};
use crate::llm::{
    ChatEvent, ChatMessage, ChatProvider, ChatRole, ChatStreamRequest, CompletionResponse,
    ModelCaps, ModelInfo, MultimodalCompletionRequest, MultimodalContent, MultimodalMessage,
    TextCompletionRequest, Usage, VisionContentPart, parse_data_uri,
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
            ChatRole::User => {
                contents.push(json!({
                    "role": "user",
                    "parts": [{ "text": msg.content }]
                }));
            }
            ChatRole::Assistant => {
                contents.push(json!({
                    "role": "model",
                    "parts": [{ "text": msg.content }]
                }));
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
            ChatRole::User | ChatRole::Assistant => {
                let role = if msg.role == ChatRole::User {
                    "user"
                } else {
                    "model"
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
                contents.push(json!({
                    "role": role,
                    "parts": parts
                }));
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

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GeminiModelsResponse {
    #[serde(default)]
    models: Vec<GeminiModelEntry>,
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
struct GeminiCandidate {
    content: Option<GeminiContent>,
}

#[derive(Debug, Deserialize)]
struct GeminiContent {
    #[serde(default)]
    parts: Vec<GeminiPart>,
}

#[derive(Debug, Deserialize)]
struct GeminiPart {
    text: Option<String>,
    thought: Option<bool>,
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
        }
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
        let _permit = acquire_permit(&self.limiter, &cancel).await?;

        let url = format!("{}/models", gemini_base_url(&self.base_url));
        let resp = send_with_retry(
            self.transport.as_ref(),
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

        let mut seen = HashSet::new();
        let mut models = Vec::new();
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
                models.push(ModelInfo { id, caps });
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
        let _permit = acquire_permit(&self.limiter, &cancel).await?;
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

        let resp = match send_with_retry(
            self.transport.as_ref(),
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
                send_with_retry(
                    self.transport.as_ref(),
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
        let _permit = acquire_permit(&self.limiter, &cancel).await?;
        let model_id = req.model.strip_prefix("models/").unwrap_or(&req.model);
        let url = format!(
            "{}/models/{model_id}:generateContent",
            gemini_base_url(&self.base_url)
        );
        let body = build_multimodal_payload(&req.messages, req.temperature, req.max_tokens)?;

        let resp = send_with_retry(
            self.transport.as_ref(),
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
}

impl GeminiProvider {
    async fn chat_stream_with_idle_timeout(
        &self,
        req: ChatStreamRequest,
        cancel: CancellationToken,
        tx: mpsc::UnboundedSender<ChatEvent>,
        idle_timeout: Duration,
    ) -> AppResult<Option<Usage>> {
        let _permit = acquire_permit(&self.limiter, &cancel).await?;
        let body = build_text_payload(&req.messages, false, req.temperature, req.max_tokens)?;
        let model_id = req.model.strip_prefix("models/").unwrap_or(&req.model);
        let url = format!(
            "{}/models/{model_id}:streamGenerateContent?alt=sse",
            gemini_base_url(&self.base_url)
        );

        let mut stream = send_stream_with_retry(
            self.transport.as_ref(),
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
                            for payload in parser.push(&bytes) {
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
}

#[cfg(test)]
mod tests {
    use wiremock::matchers::{body_partial_json, header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::llm::ImageUrlDetail;
    use crate::llm::transport::DirectHttpTransport;

    fn make_gemini(uri: &str) -> GeminiProvider {
        GeminiProvider::new(
            "gem-1".to_string(),
            uri.to_string(),
            "AIza-test".to_string(),
            HashMap::new(),
            Arc::new(DirectHttpTransport::new(reqwest::Client::new())),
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
}
