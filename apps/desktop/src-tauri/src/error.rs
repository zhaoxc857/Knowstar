use std::fmt;

#[derive(Debug, Clone, serde::Serialize, PartialEq, Eq)]
pub struct AppError {
    pub code: &'static str,
    pub message: String,
}

pub type AppResult<T> = Result<T, AppError>;

impl AppError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    pub fn provider_not_found(id: &str) -> Self {
        Self::new("provider_not_found", format!("Provider not found: {id}"))
    }

    pub fn no_api_key(id: &str) -> Self {
        Self::new("no_api_key", format!("No API key configured for provider: {id}"))
    }

    pub fn role_not_configured(role: &str) -> Self {
        Self::new("role_not_configured", format!("Model role not configured: {role}"))
    }

    pub fn auth(message: impl Into<String>) -> Self {
        Self::new("auth", message)
    }

    pub fn http(message: impl Into<String>) -> Self {
        Self::new("http", message)
    }

    pub fn rate_limited(message: impl Into<String>) -> Self {
        Self::new("rate_limited", message)
    }

    pub fn json_invalid(message: impl Into<String>) -> Self {
        Self::new("json_invalid", message)
    }

    pub fn network(message: impl Into<String>) -> Self {
        Self::new("network", message)
    }

    pub fn sidecar_unavailable(message: impl Into<String>) -> Self {
        Self::new("sidecar_unavailable", message)
    }

    pub fn db(message: impl Into<String>) -> Self {
        Self::new("db", message)
    }

    pub fn keyring(message: impl Into<String>) -> Self {
        Self::new("keyring", message)
    }

    pub fn invalid_input(message: impl Into<String>) -> Self {
        Self::new("invalid_input", message)
    }

    pub fn cancelled(message: impl Into<String>) -> Self {
        Self::new("cancelled", message)
    }

    pub fn unknown(message: impl Into<String>) -> Self {
        Self::new("unknown", message)
    }

    pub fn file_not_found(path: &str) -> Self {
        Self::new("file_not_found", format!("File not found: {path}"))
    }

    pub fn unsupported_format(message: impl Into<String>) -> Self {
        Self::new("unsupported_format", message)
    }

    pub fn legacy_format_needs_libreoffice(message: impl Into<String>) -> Self {
        Self::new("legacy_format_needs_libreoffice", message)
    }

    pub fn parse_failed(message: impl Into<String>) -> Self {
        Self::new("parse_failed", message)
    }

    pub fn ocr_failed(message: impl Into<String>) -> Self {
        Self::new("ocr_failed", message)
    }

    pub fn embed_failed(message: impl Into<String>) -> Self {
        Self::new("embed_failed", message)
    }

    pub fn course_not_found(id: &str) -> Self {
        Self::new("course_not_found", format!("Course not found: {id}"))
    }

    pub fn material_not_found(id: &str) -> Self {
        Self::new("material_not_found", format!("Material not found: {id}"))
    }

    pub fn plan_not_found(id: &str) -> Self {
        Self::new("plan_not_found", format!("Study plan not found: {id}"))
    }

    pub fn task_interrupted(message: impl Into<String>) -> Self {
        Self::new("task_interrupted", message)
    }

    pub fn task_not_found(id: &str) -> Self {
        Self::new("task_not_found", format!("Task not found: {id}"))
    }

    pub fn task_invalid_state(message: impl Into<String>) -> Self {
        Self::new("task_invalid_state", message)
    }

    pub fn skill_not_found(id: &str) -> Self {
        Self::new("skill_not_found", format!("Skill not found: {id}"))
    }

    pub fn skill_invalid(message: impl Into<String>) -> Self {
        Self::new("skill_invalid", message)
    }

    pub fn artifact_not_found(id: &str) -> Self {
        Self::new("artifact_not_found", format!("Artifact not found: {id}"))
    }

    pub fn export_tool_missing(tool: &str) -> Self {
        Self::new(
            "export_tool_missing",
            format!("Required export tool not found: {tool}"),
        )
    }

    pub fn export_failed(message: impl Into<String>) -> Self {
        Self::new("export_failed", message)
    }

    pub fn export_tool_busy(message: impl Into<String>) -> Self {
        Self::new("export_tool_busy", message)
    }

    pub fn question_not_found(id: &str) -> Self {
        Self::new("question_not_found", format!("Question not found: {id}"))
    }

    pub fn attempt_not_found(id: &str) -> Self {
        Self::new("attempt_not_found", format!("Attempt not found: {id}"))
    }

    pub fn mistake_not_found(id: &str) -> Self {
        Self::new("mistake_not_found", format!("Mistake not found: {id}"))
    }

    pub fn review_card_not_found(id: &str) -> Self {
        Self::new(
            "review_card_not_found",
            format!("Review card not found: {id}"),
        )
    }

    pub fn plan_task_not_found(id: &str) -> Self {
        Self::new(
            "plan_task_not_found",
            format!("Plan daily task not found: {id}"),
        )
    }

    pub fn tutor_session_not_found(id: &str) -> Self {
        Self::new(
            "tutor_session_not_found",
            format!("Tutor session not found: {id}"),
        )
    }

    pub fn template_not_found(id: &str) -> Self {
        Self::new("template_not_found", format!("Template not found: {id}"))
    }

    pub fn sandbox_invalid(reason: impl std::fmt::Display) -> Self {
        Self::new("sandbox_invalid", format!("Invalid sandbox HTML: {reason}"))
    }

    pub fn repair_limit_exceeded() -> Self {
        Self::new(
            "repair_limit_exceeded",
            "Maximum repair rounds (2) exceeded",
        )
    }

    pub fn package_invalid(reason: impl std::fmt::Display) -> Self {
        Self::new(
            "package_invalid",
            format!("Invalid skill package: {reason}"),
        )
    }

    pub fn research_project_not_found(id: &str) -> Self {
        Self::new(
            "research_project_not_found",
            format!("Research project not found: {id}"),
        )
    }

    pub fn paper_not_found(id: &str) -> Self {
        Self::new("paper_not_found", format!("Paper not found: {id}"))
    }

    pub fn paper_note_not_found(id: &str) -> Self {
        Self::new(
            "paper_note_not_found",
            format!("Paper note not found: {id}"),
        )
    }

    pub fn ssrf_blocked(reason: impl std::fmt::Display) -> Self {
        Self::new(
            "ssrf_blocked",
            format!("Blocked unsafe or private network URL: {reason}"),
        )
    }

    pub fn download_too_large() -> Self {
        Self::new(
            "download_too_large",
            "Downloaded file exceeds maximum allowed size (100 MB)",
        )
    }

    pub fn invalid_pdf() -> Self {
        Self::new(
            "invalid_pdf",
            "Downloaded content is not a valid PDF (%PDF- header missing)",
        )
    }

    pub fn bibtex_parse_failed(reason: impl std::fmt::Display) -> Self {
        Self::new(
            "bibtex_parse_failed",
            format!("Failed to parse bibliography entries: {reason}"),
        )
    }

    pub fn zotero_import_failed(reason: impl std::fmt::Display) -> Self {
        Self::new(
            "zotero_import_failed",
            format!("Zotero import failed: {reason}"),
        )
    }

    pub fn backup_busy(message: impl Into<String>) -> Self {
        Self::new("backup_busy", message)
    }

    pub fn backup_rollback_incomplete(message: impl Into<String>) -> Self {
        Self::new("backup_rollback_incomplete", message)
    }

    pub fn dataset_spec_frozen(message: impl Into<String>) -> Self {
        Self::new("dataset_spec_frozen", message)
    }

    pub fn dataset_spec_conflict(message: impl Into<String>) -> Self {
        Self::new("dataset_spec_conflict", message)
    }
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}] {}", self.code, self.message)
    }
}

impl std::error::Error for AppError {}

impl From<rusqlite::Error> for AppError {
    fn from(err: rusqlite::Error) -> Self {
        Self::db(err.to_string())
    }
}

impl From<keyring::Error> for AppError {
    fn from(err: keyring::Error) -> Self {
        Self::keyring(err.to_string())
    }
}

impl From<reqwest::Error> for AppError {
    fn from(err: reqwest::Error) -> Self {
        Self::network(err.to_string())
    }
}

impl From<serde_json::Error> for AppError {
    fn from(err: serde_json::Error) -> Self {
        Self::unknown(err.to_string())
    }
}

impl From<std::io::Error> for AppError {
    fn from(err: std::io::Error) -> Self {
        Self::unknown(err.to_string())
    }
}
