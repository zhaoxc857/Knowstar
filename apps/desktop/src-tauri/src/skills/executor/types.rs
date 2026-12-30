use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::llm::ModelCaps;
use crate::providers::ProviderConfig;
use crate::settings::ModelRole;
use crate::skills::loader::SkillStepDef;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopeSectionItem {
    pub id: String,
    pub material_id: String,
    pub material_title: String,
    pub course_id: String,
    pub material_ord: i64,
    pub ord: i64,
    pub title: String,
    pub page_start: i32,
    pub page_end: i32,
    pub is_virtual: bool,
    pub section_ids: Vec<String>,
    pub est_tokens: usize,
}

#[derive(Debug, Clone)]
pub struct ScopeContext {
    pub scope_kind: String,
    pub course_id: Option<String>,
    pub material_id: Option<String>,
    pub plan_id: Option<String>,
    pub default_title: String,
    pub materials: Vec<(String, String, String, i32, i64)>, // (id, course_id, title, page_count, ord)
    pub sections: Vec<ScopeSectionItem>,
    pub(crate) order: super::context::ScopeOrder,
    // Only populated for outlines that differ from physical page order.
    pub(crate) section_ranks: HashMap<String, usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RetrievedChunk {
    pub id: String,
    pub material_id: String,
    pub material_title: String,
    pub section_id: String,
    pub section_title: String,
    pub page_start: i32,
    pub page_end: i32,
    pub ord: i64,
    pub material_ord: i64,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnowledgePointPayloadItem {
    pub title: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default = "default_two")]
    pub difficulty: i32,
    #[serde(default = "default_two")]
    pub importance: i32,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub section_id: Option<String>,
    #[serde(default)]
    pub chunk_ids: Vec<String>,
    #[serde(default)]
    pub prerequisites: Vec<String>,
}

fn default_two() -> i32 {
    2
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnowledgePointsEnvelope {
    pub knowledge_points: Vec<KnowledgePointPayloadItem>,
}

fn default_basic_difficulty() -> String {
    "basic".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestionPayloadItem {
    #[serde(default, alias = "kp_id")]
    pub kp_id: Option<String>,
    #[serde(default, alias = "kp_ids")]
    pub kp_ids: Vec<String>,
    #[serde(default, alias = "kp_title")]
    pub kp_title: Option<String>,
    pub kind: String,
    #[serde(default = "default_basic_difficulty")]
    pub difficulty: String,
    pub stem: String,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default, alias = "answer_key")]
    pub answer_key: String,
    #[serde(default)]
    pub rubric: Option<String>,
    #[serde(default)]
    pub explanation: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default, alias = "section_id")]
    pub section_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestionsEnvelope {
    pub questions: Vec<QuestionPayloadItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MistakeClassificationItem {
    #[serde(default, alias = "mistake_id")]
    pub mistake_id: Option<String>,
    #[serde(alias = "error_type")]
    pub error_type: String,
    #[serde(default, alias = "error_reason")]
    pub error_reason: Option<String>,
    #[serde(default)]
    pub diagnosis: Option<String>,
    #[serde(default, alias = "kp_id")]
    pub kp_id: Option<String>,
    #[serde(default, alias = "kp_title")]
    pub kp_title: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MistakeClassificationEnvelope {
    #[serde(default)]
    pub classifications: Vec<MistakeClassificationItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FlashcardPayloadItem {
    pub front: String,
    pub back: String,
    #[serde(default)]
    pub hint: Option<String>,
    #[serde(default)]
    pub citations: Vec<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default, alias = "kp_id")]
    pub kp_id: Option<String>,
    #[serde(default, alias = "kp_title")]
    pub kp_title: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FlashcardsEnvelope {
    pub flashcards: Vec<FlashcardPayloadItem>,
}

pub fn normalize_question_kind(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "mcq" => Some("mcq"),
        "tf" | "true_false" | "truefalse" => Some("tf"),
        "single_choice" | "single" => Some("single_choice"),
        "multi_choice" | "multiple_choice" | "multi" => Some("multi_choice"),
        "fill_blank" | "fill_in_blank" | "blank" => Some("fill_blank"),
        "short_answer" | "essay" => Some("short_answer"),
        "calculation" | "calc" => Some("calculation"),
        "proof" => Some("proof"),
        _ => None,
    }
}

pub fn normalize_question_difficulty(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "basic" | "easy" | "brief" => Some("basic"),
        "intermediate" | "medium" | "standard" => Some("intermediate"),
        "challenge" | "hard" | "deep" | "advanced" => Some("challenge"),
        _ => None,
    }
}

pub struct ResolvedRoleTarget {
    pub role: ModelRole,
    pub config: ProviderConfig,
    pub model_caps: HashMap<String, ModelCaps>,
    pub model: String,
}

pub struct ReduceInputs<'a> {
    pub task_id: &'a str,
    pub step_id: &'a str,
    pub step: &'a SkillStepDef,
    pub map_outputs: &'a [serde_json::Value],
    pub env: &'a minijinja::Environment<'a>,
    pub base_ctx: &'a serde_json::Value,
}
