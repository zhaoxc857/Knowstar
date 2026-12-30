//! ChatGPT plan usage via the public Responses API. The preview does not
//! accept temperature, max_output_tokens, previous_response_id or stored chats.
//! https://developers.openai.com/siwc/token-sharing-open-source/preview-limitations
mod events;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use reqwest::{Client, Request, Response, StatusCode, header};
use serde_json::{Value, json};
use tokio::sync::{Semaphore, mpsc};
use tokio_util::sync::CancellationToken;

use super::{
    ChatEvent, ChatMessage, ChatProvider, ChatRole, ChatStreamRequest, CompletionResponse,
    ModelCaps, ModelInfo, MultimodalCompletionRequest, MultimodalContent, TextCompletionRequest,
    ToolChoice, ToolCompletionRequest, ToolCompletionResponse, ToolStreamEvent, VisionContentPart,
};
use crate::error::{AppError, AppResult};
use crate::providers::ProviderKind;
use crate::secrets::SecretStore;
use events::Sink;

const MODELS: &str = "https://api.openai.com/v1/models";
const RESPONSES: &str = "https://api.openai.com/v1/responses";
const NAMESPACE: &str = "knowstar";
type BudgetCheck = Arc<dyn Fn() -> AppResult<()> + Send + Sync>;

pub struct ChatGptProvider {
    provider_id: String,
    secrets: Arc<dyn SecretStore>,
    caps: HashMap<String, ModelCaps>,
    limiter: Arc<Semaphore>,
    budget_check: Option<BudgetCheck>,
    client: AppResult<Client>,
    review: Option<super::gateway::ReviewSendGate>,
}

impl ChatGptProvider {
    // The gateway owns one HTTPS pool across the many single-use review providers.
    // Authorization remains per request and never becomes a client default.
    pub(super) fn http_client() -> AppResult<Client> {
        crate::http_client_builder()
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(Duration::from_secs(30))
            .read_timeout(Duration::from_secs(120))
            .build()
            .map_err(|_| AppError::network("Cannot initialize the ChatGPT client"))
    }

    pub(super) fn new(
        provider_id: String,
        secrets: Arc<dyn SecretStore>,
        caps: HashMap<String, ModelCaps>,
        limiter: Arc<Semaphore>,
        budget_check: Option<BudgetCheck>,
        client: AppResult<Client>,
    ) -> Self {
        Self {
            provider_id,
            secrets,
            caps,
            limiter,
            budget_check,
            client,
            review: None,
        }
    }

    pub(super) fn for_review(mut self) -> Self {
        self.review = Some(super::gateway::ReviewSendGate::default());
        self
    }

    fn request(&self, body: Option<&Value>, token: &str) -> AppResult<Request> {
        let client = self.client.as_ref().map_err(Clone::clone)?;
        let mut auth = header::HeaderValue::from_str(&format!("Bearer {token}"))
            .map_err(|_| AppError::new("chatgpt_reconnect", "Invalid ChatGPT credential"))?;
        auth.set_sensitive(true);
        let request = match body {
            Some(body) => client
                .post(RESPONSES)
                .header(header::ACCEPT, "text/event-stream")
                .json(body),
            None => client
                .get(MODELS)
                .header(header::ACCEPT, "application/json"),
        };
        request
            .header(header::AUTHORIZATION, auth)
            .build()
            .map_err(|_| AppError::invalid_input("Cannot construct the ChatGPT request"))
    }

    // The authorization server may rotate the refresh token. If the learner
    // cancels inference, allow this operation alone to finish saving the grant.
    async fn token(&self, rejected: Option<String>) -> AppResult<String> {
        let store = Arc::clone(&self.secrets);
        let id = self.provider_id.clone();
        tokio::spawn(async move {
            match rejected {
                Some(old) => crate::chatgpt::refresh_after_401(store.as_ref(), &id, &old).await,
                None => crate::chatgpt::access_token(store.as_ref(), &id).await,
            }
        })
        .await
        .map_err(|_| AppError::keyring("Could not access the ChatGPT account"))?
    }

    async fn send(&self, body: Option<&Value>) -> AppResult<Response> {
        let client = self.client.as_ref().map_err(Clone::clone)?;
        self.exchange(
            body,
            |old| self.token(old),
            |request| client.execute(request),
        )
        .await
    }

    // Only a pre-stream 401 permits a single replay. A failure after the first
    // response byte must never restart a generation or rerun a tool call.
    async fn exchange<T, R>(
        &self,
        body: Option<&Value>,
        get_token: impl Fn(Option<String>) -> T,
        execute: impl Fn(Request) -> R,
    ) -> AppResult<Response>
    where
        T: Future<Output = AppResult<String>>,
        R: Future<Output = reqwest::Result<Response>>,
    {
        let mut token = get_token(None).await?;
        let mut refreshed = false;
        loop {
            let request = self.request(body, &token)?;
            if body.is_some()
                && let Some(check) = &self.budget_check
            {
                check()?;
            }
            if body.is_some() && let Some(gate) = &self.review {
                gate.claim()?;
            }
            let response = execute(request).await.map_err(|error| {
                if error.is_connect() {
                    AppError::new("chatgpt_unreachable", "Could not establish a connection to ChatGPT")
                } else {
                    AppError::network("ChatGPT request failed")
                }
            })?;
            let status = response.status();
            if status.is_success() {
                return Ok(response);
            }
            if status == StatusCode::UNAUTHORIZED
                && !refreshed
                && (self.review.is_none() || body.is_none())
            {
                drop(response);
                token = get_token(Some(token)).await?;
                refreshed = true;
                continue;
            }
            let id = request_id(&response);
            let error = read_json(response, 64 * 1024).await.unwrap_or(Value::Null);
            return Err(api_error(status, &error, id.as_deref()));
        }
    }

    fn catalog(&self, data: Value) -> AppResult<Vec<ModelInfo>> {
        let rows = data["models"]
            .as_array()
            .ok_or_else(|| AppError::json_invalid("Missing ChatGPT model catalog"))?;
        let mut seen = HashSet::new();
        let mut models = Vec::new();
        for row in rows.iter().filter(|row| row["visibility"] == "list") {
            let Some(slug) = row["slug"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty() && seen.insert(*s))
            else {
                continue;
            };
            let mut caps = self.capabilities(slug);
            if let Some(inputs) = row["input_modalities"].as_array() {
                caps.vision = inputs.iter().any(|v| v == "image");
            }
            if let Some(window) = row["context_window"]
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .filter(|n| *n > 0)
            {
                caps.context_window = Some(window);
            }
            if let Some(levels) = row["supported_reasoning_levels"].as_array() {
                caps.reasoning = !levels.is_empty();
            }
            models.push(ModelInfo {
                id: slug.to_owned(),
                display_name: row["display_name"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
                caps,
            });
        }
        Ok(models)
    }

    async fn infer(
        &self,
        body: Value,
        cancel: CancellationToken,
        sink: Sink<'_>,
    ) -> AppResult<events::Completion> {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(AppError::cancelled("Cancelled")),
            res = async {
                let _permit = self.limiter.acquire().await.map_err(|_| AppError::cancelled("Gateway closed"))?;
                let response = self.send(Some(&body)).await?;
                events::read(response, sink).await
            } => res,
        }
    }
}

async fn read_json(mut response: Response, limit: usize) -> AppResult<Value> {
    let mut data = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| AppError::network("ChatGPT response interrupted"))?
    {
        if data.len().saturating_add(chunk.len()) > limit {
            return Err(AppError::http("ChatGPT response too large"));
        }
        data.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&data).map_err(|_| AppError::json_invalid("Invalid ChatGPT response"))
}

fn request_id(response: &Response) -> Option<String> {
    response
        .headers()
        .get("x-request-id")?
        .to_str()
        .ok()
        .filter(|s| {
            s.len() <= 128
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        })
        .map(str::to_owned)
}

// Never propagate arbitrary server messages, admission detail, HTTP bodies or
// reqwest Debug output. Keep bounded diagnostic identifiers for support.
pub(crate) fn api_error(status: StatusCode, data: &Value, request_id: Option<&str>) -> AppError {
    let (shape, error) =
        if let Some(err) = data.pointer("/response/error").filter(|v| v.is_object()) {
            ("response.error", err)
        } else if data["error"].is_object() {
            ("error", &data["error"])
        } else if data.get("detail").is_some() {
            ("detail", data)
        } else {
            ("event", data)
        };
    let code = error["code"]
        .as_str()
        .filter(|s| {
            s.len() <= 96
                && s.bytes()
                    .all(|b| b.is_ascii_lowercase() || b == b'_' || b.is_ascii_digit())
        })
        .unwrap_or("unknown");
    let kind = match code {
        "subscription_sharing_usage_limit_exceeded" | "rate_limit_exceeded" => "chatgpt_limit",
        "subscription_sharing_invalid_user" | "invalid_api_key" | "invalid_token" => {
            "chatgpt_reconnect"
        }
        "subscription_sharing_user_not_eligible"
        | "subscription_sharing_route_not_supported"
        | "chatpass_v2_scope_not_authorized"
        | "chatpass_v2_invalid_authorization_context" => "chatgpt_permission",
        "subscription_sharing_unsupported_capability"
        | "model_not_found"
        | "context_length_exceeded" => "chatgpt_model",
        "subscription_sharing_usage_unavailable" | "subscription_sharing_user_unavailable" => {
            "http"
        }
        _ => match status.as_u16() {
            401 => "chatgpt_reconnect",
            403 => "chatgpt_permission",
            429 => "chatgpt_limit",
            400 | 404 | 422 => "chatgpt_model",
            _ => "http",
        },
    };
    let mut diagnostic = format!("HTTP {} ChatGPT {shape} ({code})", status.as_u16());
    if let Some(param) = error["param"].as_str().filter(|s| {
        s.len() <= 96
            && s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._[]".contains(&b))
    }) {
        diagnostic.push_str(&format!(" param={param}"));
    }
    if let Some(id) = request_id {
        diagnostic.push_str(&format!(" request_id={id}"));
    }
    AppError::new(kind, diagnostic)
}

fn role(role: ChatRole) -> AppResult<&'static str> {
    match role {
        ChatRole::System => Ok("developer"),
        ChatRole::User => Ok("user"),
        ChatRole::Assistant => Ok("assistant"),
        ChatRole::Tool => Err(AppError::invalid_input("Tool output requires a call ID")),
    }
}

fn body(model: &str, input: Vec<Value>) -> Value {
    json!({"model": model, "input":input, "stream":true, "store":false})
}

fn text_body(model: &str, messages: Vec<ChatMessage>, json_mode: bool) -> AppResult<Value> {
    let mut input = Vec::new();
    if json_mode {
        input.push(json!({"role":"developer","content":"Return only a valid JSON object."}));
    }
    for msg in messages {
        input.push(json!({"role":role(msg.role)?, "content":msg.content}));
    }
    let mut data = body(model, input);
    if json_mode {
        data["text"] = json!({"format":{"type":"json_object"}});
    }
    Ok(data)
}

fn multimodal_body(req: MultimodalCompletionRequest) -> AppResult<Value> {
    let mut input = Vec::new();
    for message in req.messages {
        let content = match message.content {
            MultimodalContent::Text(s) => Value::String(s),
            MultimodalContent::Parts(parts) => Value::Array(
                parts
                    .into_iter()
                    .map(|part| match part {
                        VisionContentPart::Text { text } => {
                            json!({"type":"input_text","text":text})
                        }
                        VisionContentPart::ImageUrl { image_url } => {
                            json!({"type":"input_image","image_url":image_url.url})
                        }
                    })
                    .collect(),
            ),
        };
        input.push(json!({"role":role(message.role)?, "content":content}));
    }
    Ok(body(&req.model, input))
}

fn tools_body(req: ToolCompletionRequest) -> AppResult<Value> {
    let mut input = Vec::new();
    for message in req.messages {
        if message.role == ChatRole::Tool {
            let id = message
                .tool_call_id
                .as_deref()
                .filter(|id| !id.is_empty())
                .ok_or_else(|| AppError::invalid_input("Tool output requires a call ID"))?;
            input
                .push(json!({"type":"function_call_output","call_id":id,"output":message.content}));
            continue;
        }
        if !message.content.is_empty() {
            input.push(json!({"role":role(message.role)?, "content":message.content}));
        }
        for call in message.tool_calls.into_iter().flatten() {
            input.push(json!({"type":"function_call", "namespace":NAMESPACE,
                "call_id":call.id, "name":call.name, "arguments":call.arguments_json}));
        }
    }
    let mut data = body(&req.model, input);
    if req.tool_choice == ToolChoice::None {
        return Ok(data);
    }
    let tools: Vec<_> = req
        .tools
        .iter()
        .filter(|t| !matches!(&req.tool_choice, ToolChoice::Specific(name) if *name != t.name))
        .map(|t| {
            json!({"type":"function","name":t.name,"description":t.description,
                       "parameters":t.parameters_schema,"strict":false})
        })
        .collect();
    let required = matches!(
        req.tool_choice,
        ToolChoice::Required | ToolChoice::Specific(_)
    );
    if !tools.is_empty() {
        data["tools"] = json!([{"type":"namespace","name":NAMESPACE,
            "description":"KnowStar study tools.", "tools":tools}]);
        data["tool_choice"] = json!(if required { "required" } else { "auto" });
    } else if required {
        return Err(AppError::invalid_input("Requested tool is unavailable"));
    }
    Ok(data)
}

fn as_text(events::Completion { response, usage }: events::Completion) -> AppResult<CompletionResponse> {
    let content = response
        .content
        .filter(|v| !v.is_empty())
        .ok_or_else(|| AppError::http("ChatGPT completed without text"))?;
    Ok(CompletionResponse { content, usage })
}

#[async_trait]
impl ChatProvider for ChatGptProvider {
    fn id(&self) -> &str {
        &self.provider_id
    }

    fn kind(&self) -> ProviderKind {
        ProviderKind::Chatgpt
    }

    fn capabilities(&self, model: &str) -> ModelCaps {
        self.caps
            .get(model)
            .cloned()
            .unwrap_or_else(|| crate::providers::guess_model_caps(model))
    }

    async fn list_models(&self) -> AppResult<Vec<ModelInfo>> {
        let _permit = self
            .limiter
            .acquire()
            .await
            .map_err(|_| AppError::cancelled("Gateway closed"))?;
        let response = self.send(None).await?;
        self.catalog(read_json(response, super::transport::MAX_HTTP_RESPONSE_BYTES).await?)
    }

    async fn chat_stream(
        &self,
        req: ChatStreamRequest,
        cancel: CancellationToken,
        tx: mpsc::UnboundedSender<ChatEvent>,
    ) -> AppResult<Option<super::Usage>> {
        let data = text_body(&req.model, req.messages, false)?;
        let result = self.infer(data, cancel, Sink::Chat(&tx)).await?;
        Ok(result.usage)
    }

    async fn complete_text(
        &self,
        req: TextCompletionRequest,
        cancel: CancellationToken,
    ) -> AppResult<CompletionResponse> {
        let data = text_body(&req.model, req.messages, req.json_mode)?;
        as_text(self.infer(data, cancel, Sink::Quiet).await?)
    }

    async fn complete_multimodal(
        &self,
        req: MultimodalCompletionRequest,
        cancel: CancellationToken,
    ) -> AppResult<CompletionResponse> {
        as_text(
            self.infer(multimodal_body(req)?, cancel, Sink::Quiet)
                .await?,
        )
    }

    async fn complete_with_tools(
        &self,
        req: ToolCompletionRequest,
        cancel: CancellationToken,
    ) -> AppResult<ToolCompletionResponse> {
        self.infer(tools_body(req)?, cancel, Sink::Quiet)
            .await
            .map(|output| output.response)
    }

    async fn stream_with_tools(
        &self,
        req: ToolCompletionRequest,
        cancel: CancellationToken,
        tx: mpsc::UnboundedSender<ToolStreamEvent>,
    ) -> AppResult<ToolCompletionResponse> {
        self.infer(tools_body(req)?, cancel, Sink::Tools(&tx))
            .await
            .map(|output| output.response)
    }
}
