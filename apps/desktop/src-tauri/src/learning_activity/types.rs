use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalProfile {
    pub workspace_id: String,
    pub nickname: String,
    pub signature: String,
    pub avatar: Option<String>,
    pub revision: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileInput {
    pub nickname: String,
    pub signature: String,
    pub avatar: Option<String>,
    pub expected_revision: i64,
    pub generation: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StudySettings {
    pub enabled: bool,
    pub timezone: String,
    pub started_at: i64,
    pub idle_seconds: i64,
    pub generation: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StudyFilter {
    pub from: Option<String>,
    pub to: Option<String>,
    pub course_id: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StudyDay {
    pub day: String,
    pub effective_ms: i64,
    pub auto_ms: i64,
    pub manual_exclusive_ms: i64,
    pub manual_raw_ms: i64,
    pub activity_count: i64,
    pub has_manual: bool,
    pub coverage: String,
    pub time_level: i64,
    pub activity_level: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StudyCourse {
    pub course_id: Option<String>,
    pub title: String,
    pub deleted: bool,
    pub effective_ms: i64,
    pub activity_count: i64,
    pub completed_tasks: i64,
    pub total_tasks: i64,
    pub mastery: Option<f64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StudySummary {
    pub timezone: String,
    pub today: String,
    pub days: Vec<StudyDay>,
    pub courses: Vec<StudyCourse>,
    pub effective_ms: i64,
    pub activity_count: i64,
    pub learning_days: i64,
    pub streak: i64,
    pub streak_end: String,
    pub notes: i64,
    pub attempts: i64,
    pub reviews: i64,
    pub focuses: i64,
    pub artifacts: i64,
    pub metric_version: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StudyRecord {
    pub id: String,
    pub record_type: String,
    pub revision: i64,
    pub kind: String,
    pub source: String,
    pub course_id: Option<String>,
    pub course_title: Option<String>,
    pub material_id: Option<String>,
    pub entity_type: Option<String>,
    pub entity_id: Option<String>,
    pub available: bool,
    pub start_ms: i64,
    pub end_ms: i64,
    pub effective_ms: i64,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManualInput {
    pub day: String,
    pub start: String,
    pub end: String,
    pub course_id: Option<String>,
    pub kind: String,
    pub note: Option<String>,
    pub id: Option<String>,
    pub expected_revision: Option<i64>,
    pub client_request_id: String,
    pub timezone: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StudyConflict {
    pub course_id: Option<String>,
    pub course_title: Option<String>,
    pub start_ms: i64,
    pub end_ms: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManualPreview {
    pub raw_ms: i64,
    pub added_ms: i64,
    pub conflicts: Vec<StudyConflict>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteInput {
    pub id: String,
    pub record_type: String,
    pub expected_revision: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StudyPulse {
    pub action: String,
    pub session_id: String,
    pub generation: u64,
    pub kind: String,
    pub course_id: Option<String>,
    pub material_id: Option<String>,
    pub entity_id: Option<String>,
    pub active: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GrowthRow {
    pub course_id: Option<String>,
    pub course_title: String,
    pub kp_id: Option<String>,
    pub kp_title: Option<String>,
    pub mastery: Option<f64>,
    pub evidence: i64,
    pub previous_evidence: i64,
    pub mistakes: i64,
    pub previous_mistakes: i64,
    pub reviews: i64,
    pub previous_reviews: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GoalSettings {
    pub enabled: bool,
    pub weekly_minutes: i64,
    pub weekly_days: i64,
    pub achievements: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GoalProgress {
    pub week_start: String,
    pub week_end: String,
    pub effective_ms: i64,
    pub learning_days: i64,
    pub badges: Vec<String>,
}
