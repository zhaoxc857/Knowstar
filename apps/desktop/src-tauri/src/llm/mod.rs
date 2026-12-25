pub mod anthropic;
mod budget;
pub(crate) use budget::{estimate_tool_response_usage, fit_tool_request};
pub(crate) mod chatgpt;
pub mod gateway;
pub mod gemini;
pub mod openai_compat;
pub mod outline;
pub mod repair;
pub mod sse;
pub mod transport;
pub mod vision_bridge;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::error::{AppError, AppResult};
use crate::providers::ProviderKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChatRole {
    System,
    User,
    Assistant,
    Tool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatMessage {
    pub role: ChatRole,
    pub content: String,
}

impl ChatMessage {
    pub fn system(content: impl Into<String>) -> Self {
        Self {
            role: ChatRole::System,
            content: content.into(),
        }
    }

    pub fn user(content: impl Into<String>) -> Self {
        Self {
            role: ChatRole::User,
            content: content.into(),
        }
    }

    pub fn assistant(content: impl Into<String>) -> Self {
        Self {
            role: ChatRole::Assistant,
            content: content.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelCaps {
    pub vision: bool,
    pub json: bool,
    pub tools: bool,
    pub reasoning: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelInfo {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    pub caps: ModelCaps,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Usage {
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
}

pub type UsageStats = Usage;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CacheUsageStats {
    pub cache_read_input_tokens: u64,
    pub cache_creation_input_tokens: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolDef {
    pub name: String,
    pub description: String,
    pub parameters_schema: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments_json: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolResult {
    pub call_id: String,
    pub name: String,
    pub content: String,
    #[serde(default)]
    pub is_error: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolChoice {
    #[default]
    Auto,
    Required,
    None,
    Specific(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolChatMessage {
    pub role: ChatRole,
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<Vec<ToolCall>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_error: Option<bool>,
}

impl ToolChatMessage {
    pub fn system(content: impl Into<String>) -> Self {
        Self {
            role: ChatRole::System,
            content: content.into(),
            tool_calls: None,
            tool_call_id: None,
            name: None,
            is_error: None,
        }
    }

    pub fn user(content: impl Into<String>) -> Self {
        Self {
            role: ChatRole::User,
            content: content.into(),
            tool_calls: None,
            tool_call_id: None,
            name: None,
            is_error: None,
        }
    }

    pub fn assistant(content: impl Into<String>) -> Self {
        Self {
            role: ChatRole::Assistant,
            content: content.into(),
            tool_calls: None,
            tool_call_id: None,
            name: None,
            is_error: None,
        }
    }

    pub fn assistant_tool_calls(content: impl Into<String>, tool_calls: Vec<ToolCall>) -> Self {
        Self {
            role: ChatRole::Assistant,
            content: content.into(),
            tool_calls: if tool_calls.is_empty() {
                None
            } else {
                Some(tool_calls)
            },
            tool_call_id: None,
            name: None,
            is_error: None,
        }
    }

    pub fn tool_result(
        call_id: impl Into<String>,
        name: impl Into<String>,
        content: impl Into<String>,
        is_error: bool,
    ) -> Self {
        Self {
            role: ChatRole::Tool,
            content: content.into(),
            tool_calls: None,
            tool_call_id: Some(call_id.into()),
            name: Some(name.into()),
            is_error: if is_error { Some(true) } else { None },
        }
    }

    pub fn from_tool_result(res: &ToolResult) -> Self {
        Self::tool_result(
            res.call_id.clone(),
            res.name.clone(),
            res.content.clone(),
            res.is_error,
        )
    }
}

impl From<ChatMessage> for ToolChatMessage {
    fn from(msg: ChatMessage) -> Self {
        Self {
            role: msg.role,
            content: msg.content,
            tool_calls: None,
            tool_call_id: None,
            name: None,
            is_error: None,
        }
    }
}

impl From<&ChatMessage> for ToolChatMessage {
    fn from(msg: &ChatMessage) -> Self {
        Self {
            role: msg.role,
            content: msg.content.clone(),
            tool_calls: None,
            tool_call_id: None,
            name: None,
            is_error: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ToolCompletionRequest {
    pub model: String,
    pub messages: Vec<ToolChatMessage>,
    pub tools: Vec<ToolDef>,
    pub tool_choice: ToolChoice,
    pub temperature: Option<f32>,
    pub max_tokens: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolCompletionResponse {
    pub content: Option<String>,
    pub reasoning: Option<String>,
    pub tool_calls: Vec<ToolCall>,
    pub usage: UsageStats,
    pub finish_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum ChatEvent {
    Delta { content: String },
    Reasoning { content: String },
    Done { usage: Option<Usage> },
    Error { code: String, message: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolStreamEvent {
    TextDelta(String),
    ReasoningDelta(String),
    ToolCallDelta {
        index: usize,
        id: Option<String>,
        name: Option<String>,
        arguments_delta: String,
    },
    Usage(Usage),
    Done(Option<String>),
}

pub(crate) fn emit_tool_completion_as_stream_events(
    resp: &ToolCompletionResponse,
    tx: &mpsc::UnboundedSender<ToolStreamEvent>,
) {
    if let Some(ref reasoning) = resp.reasoning
        && !reasoning.is_empty()
    {
        let _ = tx.send(ToolStreamEvent::ReasoningDelta(reasoning.clone()));
    }
    if let Some(ref content) = resp.content
        && !content.is_empty()
    {
        let _ = tx.send(ToolStreamEvent::TextDelta(content.clone()));
    }
    for (index, tc) in resp.tool_calls.iter().enumerate() {
        let _ = tx.send(ToolStreamEvent::ToolCallDelta {
            index,
            id: Some(tc.id.clone()),
            name: Some(tc.name.clone()),
            arguments_delta: tc.arguments_json.clone(),
        });
    }
    if resp.usage.prompt_tokens > 0 || resp.usage.completion_tokens > 0 {
        let _ = tx.send(ToolStreamEvent::Usage(resp.usage.clone()));
    }
    let _ = tx.send(ToolStreamEvent::Done(resp.finish_reason.clone()));
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ImageUrlDetail {
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum VisionContentPart {
    Text { text: String },
    ImageUrl { image_url: ImageUrlDetail },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum MultimodalContent {
    Text(String),
    Parts(Vec<VisionContentPart>),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MultimodalMessage {
    pub role: ChatRole,
    pub content: MultimodalContent,
}

#[derive(Debug, Clone)]
pub struct ChatStreamRequest {
    pub model: String,
    pub messages: Vec<ChatMessage>,
    pub temperature: Option<f32>,
    pub max_tokens: Option<u32>,
}

#[derive(Debug, Clone)]
pub struct TextCompletionRequest {
    pub model: String,
    pub messages: Vec<ChatMessage>,
    pub json_mode: bool,
    pub temperature: Option<f32>,
    pub max_tokens: Option<u32>,
}

#[derive(Debug, Clone)]
pub struct MultimodalCompletionRequest {
    pub model: String,
    pub messages: Vec<MultimodalMessage>,
    pub temperature: Option<f32>,
    pub max_tokens: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionResponse {
    pub content: String,
    pub usage: Option<Usage>,
}

#[async_trait]
pub trait ChatProvider: Send + Sync {
    fn id(&self) -> &str;
    fn kind(&self) -> ProviderKind;
    fn capabilities(&self, model: &str) -> ModelCaps;
    async fn list_models(&self) -> AppResult<Vec<ModelInfo>>;
    async fn chat_stream(
        &self,
        req: ChatStreamRequest,
        cancel: CancellationToken,
        tx: mpsc::UnboundedSender<ChatEvent>,
    ) -> AppResult<Option<Usage>>;
    async fn complete_text(
        &self,
        req: TextCompletionRequest,
        cancel: CancellationToken,
    ) -> AppResult<CompletionResponse>;
    /// Short, structured verification. Providers may turn off optional
    /// reasoning for this call without changing normal answer generation.
    async fn complete_verification(
        &self,
        req: TextCompletionRequest,
        cancel: CancellationToken,
    ) -> AppResult<CompletionResponse> {
        self.complete_text(req, cancel).await
    }
    async fn complete_multimodal(
        &self,
        req: MultimodalCompletionRequest,
        cancel: CancellationToken,
    ) -> AppResult<CompletionResponse>;
    async fn complete_with_tools(
        &self,
        _req: ToolCompletionRequest,
        _cancel: CancellationToken,
    ) -> AppResult<ToolCompletionResponse> {
        Err(AppError::new(
            "tools_unsupported",
            format!("Provider '{}' does not support native tool calling", self.id()),
        ))
    }
    async fn stream_with_tools(
        &self,
        req: ToolCompletionRequest,
        cancel: CancellationToken,
        tx: mpsc::UnboundedSender<ToolStreamEvent>,
    ) -> AppResult<ToolCompletionResponse> {
        let resp = self.complete_with_tools(req, cancel).await?;
        emit_tool_completion_as_stream_events(&resp, &tx);
        Ok(resp)
    }
}

/// Parses a base64 data URI (`data:<mime>[;<param>=<val>]*;base64,<data>`) into `(mime_type, base64_data)`.
pub fn parse_data_uri(url: &str) -> Option<(&str, &str)> {
    let rest = url.strip_prefix("data:")?;
    let (meta, raw_data) = rest.split_once(',')?;
    let mut segments = meta.split(';').map(str::trim);
    let mime = segments.next()?;
    if mime.is_empty()
        || !segments
            .next_back()
            .is_some_and(|s| s.eq_ignore_ascii_case("base64"))
    {
        return None;
    }
    let data = raw_data.trim();
    if data.is_empty() {
        return None;
    }
    Some((mime, data))
}

#[cfg(test)]
mod tests {
    use super::{
        ChatMessage, ChatRole, ToolCall, ToolChatMessage, ToolChoice, ToolResult, parse_data_uri,
    };

    #[test]
    fn parse_data_uri_strips_charset_and_media_parameters() {
        assert_eq!(
            parse_data_uri("data:image/png;base64,QUJD"),
            Some(("image/png", "QUJD"))
        );
        assert_eq!(
            parse_data_uri("data:image/png;charset=utf-8;base64,QUJD"),
            Some(("image/png", "QUJD"))
        );
        assert_eq!(
            parse_data_uri("data:image/jpeg; charset=utf-8; base64, WFlZ "),
            Some(("image/jpeg", "WFlZ"))
        );
        assert_eq!(parse_data_uri("data:;base64,QUJD"), None);
        assert_eq!(parse_data_uri("data:image/png,QUJD"), None);
        assert_eq!(parse_data_uri("data:image/png;base64,"), None);
    }

    #[test]
    fn chat_role_tool_and_tool_chat_message_roundtrip_serde() {
        assert_eq!(serde_json::to_string(&ChatRole::Tool).unwrap(), "\"tool\"");
        assert_eq!(
            serde_json::from_str::<ChatRole>("\"tool\"").unwrap(),
            ChatRole::Tool
        );

        let plain = ChatMessage::user("hello");
        let converted: ToolChatMessage = plain.clone().into();
        assert_eq!(converted.role, ChatRole::User);
        assert_eq!(converted.content, "hello");
        assert!(converted.tool_calls.is_none());
        let json = serde_json::to_value(&converted).unwrap();
        assert!(json.get("toolCalls").is_none());
        assert!(json.get("toolCallId").is_none());
        assert!(json.get("name").is_none());

        let assistant_calls = ToolChatMessage::assistant_tool_calls(
            "",
            vec![ToolCall {
                id: "call_1".to_string(),
                name: "rag_search_scope".to_string(),
                arguments_json: r#"{"query":"svd"}"#.to_string(),
            }],
        );
        assert_eq!(assistant_calls.role, ChatRole::Assistant);
        assert_eq!(assistant_calls.tool_calls.as_ref().unwrap().len(), 1);

        let result_msg = ToolChatMessage::from_tool_result(&ToolResult {
            call_id: "call_1".to_string(),
            name: "rag_search_scope".to_string(),
            content: "found 2 chunks".to_string(),
            is_error: false,
        });
        assert_eq!(result_msg.role, ChatRole::Tool);
        assert_eq!(result_msg.tool_call_id.as_deref(), Some("call_1"));
        assert_eq!(result_msg.name.as_deref(), Some("rag_search_scope"));
        assert_eq!(result_msg.is_error, None);

        let parsed_choice: ToolChoice =
            serde_json::from_str(&serde_json::to_string(&ToolChoice::Required).unwrap()).unwrap();
        assert_eq!(parsed_choice, ToolChoice::Required);
    }
}
