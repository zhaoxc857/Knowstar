use std::collections::HashMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::error::{AppError, AppResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    Queued,
    Running,
    Paused,
    AwaitingApproval,
    Completed,
    Failed,
    Cancelled,
}

impl TaskStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Paused => "paused",
            Self::AwaitingApproval => "awaiting_approval",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    pub fn from_db(raw: &str) -> AppResult<Self> {
        match raw {
            "queued" => Ok(Self::Queued),
            "running" => Ok(Self::Running),
            "paused" => Ok(Self::Paused),
            "awaiting_approval" => Ok(Self::AwaitingApproval),
            "completed" => Ok(Self::Completed),
            "failed" => Ok(Self::Failed),
            "cancelled" => Ok(Self::Cancelled),
            other => Err(AppError::db(format!("Unknown task status: {other}"))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStepStatus {
    Pending,
    Running,
    Completed,
    Failed,
    Skipped,
    Paused,
}

impl TaskStepStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Running => "running",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Skipped => "skipped",
            Self::Paused => "paused",
        }
    }

    pub fn from_db(raw: &str) -> AppResult<Self> {
        match raw {
            "pending" => Ok(Self::Pending),
            "running" => Ok(Self::Running),
            "completed" => Ok(Self::Completed),
            "failed" => Ok(Self::Failed),
            "skipped" => Ok(Self::Skipped),
            "paused" => Ok(Self::Paused),
            other => Err(AppError::db(format!("Unknown task_step status: {other}"))),
        }
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CostEstimate {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chapter_quote_id: Option<String>,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub estimated_cost_cny: f64,
    pub currency: String,
    pub step_count: usize,
    pub role_used: String,
    pub model_used: String,
    pub is_deepseek_pricing: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TaskView {
    pub id: String,
    pub kind: String,
    pub skill_id: Option<String>,
    pub scope_kind: String,
    pub scope_id: String,
    pub title: String,
    pub status: TaskStatus,
    pub total_steps: i64,
    pub completed_steps: i64,
    pub progress_pct: f64,
    pub actual_prompt_tokens: u64,
    pub actual_completion_tokens: u64,
    pub actual_cost_cny: f64,
    pub error_code: Option<String>,
    pub error_message: Option<String>,
    pub artifact_id: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TaskStepView {
    pub id: String,
    pub task_id: String,
    pub step_key: String,
    pub ord: i64,
    pub title: String,
    pub step_kind: String,
    pub status: TaskStepStatus,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub attempts: i64,
    pub error_code: Option<String>,
    pub error_message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review_reply_rejected: Option<bool>,
    pub checkpoint_payload_json: Option<String>,
    pub checkpoint_decision_json: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TaskDetailView {
    pub task: TaskView,
    pub steps: Vec<TaskStepView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub guide_units: Option<Vec<GuideUnit>>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GuideUnit {
    pub index: usize,
    pub title: String,
    pub material_title: String,
    pub content_md: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct KnowledgePointView {
    pub id: String,
    pub course_id: String,
    pub material_id: Option<String>,
    pub section_id: Option<String>,
    pub title: String,
    pub summary: String,
    pub difficulty: i32,
    pub importance: i32,
    pub tags: Vec<String>,
    pub chunk_ids: Vec<String>,
    pub prereq_ids: Vec<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactSummary {
    pub id: String,
    pub course_id: Option<String>,
    pub material_id: Option<String>,
    pub plan_id: Option<String>,
    pub task_id: Option<String>,
    pub skill_id: String,
    pub stage: String,
    pub output_type: String,
    pub title: String,
    pub out_lang: String,
    pub detail_tier: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedChunk {
    pub chunk_id: String,
    pub material_id: String,
    pub material_title: String,
    pub section_id: String,
    pub section_title: String,
    pub page_start: i32,
    pub page_end: i32,
    pub bbox_json: Option<String>,
    pub snippet: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactDetail {
    pub summary: ArtifactSummary,
    pub content_md: String,
    pub section_ids: Vec<String>,
    pub citations: HashMap<String, ResolvedChunk>,
    pub metadata_json: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunSkillRequest {
    pub skill_id: String,
    pub scope_kind: String,
    pub scope_id: String,
    #[serde(default)]
    pub section_ids: Option<Vec<String>>,
    #[serde(default)]
    pub detail: Option<String>,
    #[serde(default)]
    pub out_lang: Option<String>,
    #[serde(default)]
    pub custom_prompt: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case", rename_all_fields = "camelCase")]
pub enum TaskEvent {
    Started {
        task: TaskView,
    },
    StepStarted {
        task_id: String,
        step_id: String,
        step_key: String,
        title: String,
        completed_steps: i64,
        total_steps: i64,
    },
    StepCompleted {
        task_id: String,
        step_id: String,
        step_key: String,
        completed_steps: i64,
        total_steps: i64,
    },
    StepFailed {
        task_id: String,
        step_id: String,
        step_key: String,
        code: String,
        message: String,
    },
    Completed {
        task: TaskView,
        artifact_id: Option<String>,
    },
    Failed {
        task: TaskView,
        code: String,
        message: String,
    },
    Cancelled {
        task: TaskView,
    },
}

pub type TaskEmitter = Arc<dyn Fn(TaskEvent) + Send + Sync>;

pub fn noop_emitter() -> TaskEmitter {
    Arc::new(|_| {})
}

pub const AGENT_STREAM_EVENT_NAME: &str = "ks:agent-stream";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AgentStreamPayload {
    /// Identifies one frontend invocation, including an opening before it has a session ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_id: Option<String>,
    pub agent_id: String,
    pub event: crate::tasks::agent_loop::AgentLoopLiveEvent,
}

pub type AgentStreamEmitter = Arc<dyn Fn(AgentStreamPayload) + Send + Sync>;
