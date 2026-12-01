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
