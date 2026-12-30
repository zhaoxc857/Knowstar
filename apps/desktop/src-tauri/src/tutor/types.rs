use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::llm::Usage;
use crate::settings::ModelRole;
use crate::tasks::ResolvedChunk;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TutorSession {
    pub id: String,
    pub title: String,
    pub scope_type: String,
    pub scope_id: Option<String>,
    pub material_id: Option<String>,
    pub kp_id: Option<String>,
    pub mistake_id: Option<String>,
    pub artifact_id: Option<String>,
    pub provider_id: Option<String>,
    pub model_id: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateTutorSessionInput {
    pub title: Option<String>,
    pub scope_type: Option<String>,
    pub scope_id: Option<String>,
    pub material_id: Option<String>,
    pub kp_id: Option<String>,
    pub mistake_id: Option<String>,
    pub artifact_id: Option<String>,
    pub provider_id: Option<String>,
    pub model_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TutorMessage {
    pub id: String,
    pub session_id: String,
    pub role: String,
    pub content: String,
    pub citations: Vec<ResolvedChunk>,
    pub citations_json: Option<String>,
    pub context_snippet: Option<String>,
    /// The original page-summary request and any interruption belong to the
    /// question, which survives even when there was no assistant text.
    pub target_page: Option<i32>,
    pub finish_reason: Option<String>,
    pub token_in: u64,
    pub token_out: u64,
    pub created_at: String,
    #[serde(default)]
    pub auto_selected_skill_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TutorSessionDetail {
    pub session: TutorSession,
    pub messages: Vec<TutorMessage>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TutorSendInput {
    pub session_id: String,
    pub content: String,
    /// An edit/retry replaces the visible conversation from this question onwards.
    pub replace_from_message_id: Option<String>,
    pub expected_last_message_id: Option<String>,
    /// One-based page for the reader's explicit page summary action only.
    pub target_page: Option<i32>,
    /// Prefer this physical reader page for ordinary questions, without restricting the answer.
    pub reader_page: Option<i32>,
    pub context_snippet: Option<String>,
    pub out_lang: Option<String>,
    pub role: Option<ModelRole>,
    pub provider_id: Option<String>,
    pub model_id: Option<String>,
    pub material_id: Option<String>,
    pub kp_id: Option<String>,
    pub mistake_id: Option<String>,
    pub artifact_id: Option<String>,
    pub top_k: Option<u32>,
    #[serde(default)]
    pub addon_skill_ids: Option<Vec<String>>,
    #[serde(default)]
    pub smart_skill_mode: Option<bool>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TutorSendAck {
    pub stream_id: String,
    pub user_message_id: String,
    pub assistant_message_id: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(
    tag = "phase",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum TutorProgress {
    SelectingSkills,
    GatheringContext,
    Generating {
        source_count: usize,
        context_trimmed: bool,
    },
    CheckingCitations,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LlmDeltaPayload {
    pub stream_id: String,
    pub session_id: String,
    pub message_id: String,
    pub delta: String,
    pub reasoning_delta: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub progress: Option<TutorProgress>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LlmDonePayload {
    pub stream_id: String,
    pub session_id: String,
    pub message_id: String,
    pub content: String,
    pub citations: Vec<ResolvedChunk>,
    pub usage: Option<Usage>,
    pub cancelled: bool,
    #[serde(default)]
    pub auto_selected_skill_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LlmErrorPayload {
    pub stream_id: String,
    pub session_id: String,
    pub message_id: String,
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TutorStreamEvent {
    Delta(LlmDeltaPayload),
    Done(LlmDonePayload),
    Error(LlmErrorPayload),
}

pub type TutorEmitter = Arc<dyn Fn(TutorStreamEvent) + Send + Sync>;
