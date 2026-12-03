pub mod anthropic;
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

use crate::error::AppResult;
use crate::providers::ProviderKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChatRole {
    System,
    User,
    Assistant,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatMessage {
    pub role: ChatRole,
    pub content: String,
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
    pub caps: ModelCaps,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Usage {
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum ChatEvent {
    Delta { content: String },
    Reasoning { content: String },
    Done { usage: Option<Usage> },
    Error { code: String, message: String },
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
    async fn complete_multimodal(
        &self,
        req: MultimodalCompletionRequest,
        cancel: CancellationToken,
    ) -> AppResult<CompletionResponse>;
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
    use super::parse_data_uri;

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
}
