use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::tasks::ArtifactDetail;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct InteractiveTemplateView {
    pub id: String,
    pub slug: String,
    pub name: HashMap<String, String>,
    pub description: HashMap<String, String>,
    pub category: String,
    pub source: String,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct InteractiveTemplateDetail {
    pub id: String,
    pub slug: String,
    pub name: HashMap<String, String>,
    pub description: HashMap<String, String>,
    pub category: String,
    pub source: String,
    pub html_template: String,
    pub json_schema: String,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveInteractiveTemplateInput {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub slug: Option<String>,
    pub name: HashMap<String, String>,
    #[serde(default)]
    pub description: Option<HashMap<String, String>>,
    pub category: String,
    pub html_template: String,
    #[serde(default)]
    pub json_schema: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateInteractiveArtifactInput {
    #[serde(default)]
    pub course_id: Option<String>,
    #[serde(default)]
    pub material_id: Option<String>,
    #[serde(default)]
    pub plan_id: Option<String>,
    #[serde(default)]
    pub kp_id: Option<String>,
    #[serde(default)]
    pub template_slug: Option<String>,
    pub title: String,
    #[serde(default)]
    pub ks_data_json: Option<String>,
    #[serde(default)]
    pub raw_html: Option<String>,
    #[serde(default)]
    pub prompt: Option<String>,
    #[serde(default)]
    pub out_lang: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SandboxRuntimeError {
    pub artifact_id: String,
    pub message: String,
    #[serde(default)]
    pub line: Option<u32>,
    #[serde(default)]
    pub col: Option<u32>,
    #[serde(default)]
    pub stack: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct InteractiveRepairResult {
    pub artifact: ArtifactDetail,
    pub repair_round: u32,
    pub max_rounds: u32,
    pub repaired_summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SanitizedHtml {
    pub html: String,
    pub stripped_external_refs: Vec<String>,
}
