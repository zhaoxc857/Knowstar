use std::collections::HashMap;

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::db::now_millis;
use crate::error::{AppError, AppResult};

const SETTINGS_KEY: &str = "settings";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    Light,
    Dark,
    System,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModelRole {
    Main,
    Reasoner,
    Vision,
}

impl ModelRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Main => "main",
            Self::Reasoner => "reasoner",
            Self::Vision => "vision",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelRef {
    pub provider_id: String,
    pub model: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSettings {
    pub ui_lang: String,
    pub output_lang: Option<String>,
    pub theme: Theme,
    #[serde(default)]
    pub roles: HashMap<ModelRole, ModelRef>,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            ui_lang: detect_default_lang(),
            output_lang: None,
            theme: Theme::System,
            roles: HashMap::new(),
        }
    }
}

pub fn detect_default_lang() -> String {
    match sys_locale::get_locale() {
        Some(locale) if locale.to_ascii_lowercase().starts_with("zh") => "zh-CN".to_string(),
        _ => "en-US".to_string(),
    }
}

fn is_valid_lang(lang: &str) -> bool {
    matches!(lang, "zh-CN" | "en-US")
}

pub fn get_settings(conn: &Connection) -> AppResult<AppSettings> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT value FROM kv WHERE key = ?1",
            [SETTINGS_KEY],
            |row| row.get(0),
        )
        .optional()?;

    match raw {
        Some(json) => Ok(serde_json::from_str(&json)?),
        None => Ok(AppSettings::default()),
    }
}

pub fn set_settings(conn: &Connection, settings: &AppSettings) -> AppResult<()> {
    if !is_valid_lang(&settings.ui_lang) {
        return Err(AppError::invalid_input(format!(
            "Unsupported uiLang: {}",
            settings.ui_lang
        )));
    }
    if let Some(ref output_lang) = settings.output_lang
        && !is_valid_lang(output_lang)
    {
        return Err(AppError::invalid_input(format!(
            "Unsupported outputLang: {output_lang}"
        )));
    }

    let json = serde_json::to_string(settings)?;
    let now = now_millis();
    conn.execute(
        "INSERT INTO kv (key, value, updated_at) VALUES (?1, ?2, ?3)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
        params![SETTINGS_KEY, json, now],
    )?;
    Ok(())
}

pub fn clear_provider_roles(conn: &Connection, provider_id: &str) -> AppResult<()> {
    let mut settings = get_settings(conn)?;
    let before = settings.roles.len();
    settings
        .roles
        .retain(|_, model_ref| model_ref.provider_id != provider_id);
    if settings.roles.len() != before {
        set_settings(conn, &settings)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::open_memory;

    #[test]
    fn settings_defaults_and_roundtrip() {
        let conn = open_memory().unwrap();
        let defaults = get_settings(&conn).unwrap();
        assert!(matches!(defaults.ui_lang.as_str(), "zh-CN" | "en-US"));
        assert_eq!(defaults.output_lang, None);
        assert_eq!(defaults.theme, Theme::System);
        assert!(defaults.roles.is_empty());

        let mut roles = HashMap::new();
        roles.insert(
            ModelRole::Main,
            ModelRef {
                provider_id: "prov-1".to_string(),
                model: "deepseek-chat".to_string(),
            },
        );
        roles.insert(
            ModelRole::Reasoner,
            ModelRef {
                provider_id: "prov-1".to_string(),
                model: "deepseek-reasoner".to_string(),
            },
        );

        let updated = AppSettings {
            ui_lang: "en-US".to_string(),
            output_lang: Some("zh-CN".to_string()),
            theme: Theme::Dark,
            roles,
        };
        set_settings(&conn, &updated).unwrap();

        let reloaded = get_settings(&conn).unwrap();
        assert_eq!(reloaded, updated);
    }

    #[test]
    fn settings_rejects_invalid_language() {
        let conn = open_memory().unwrap();
        let bad = AppSettings {
            ui_lang: "fr-FR".to_string(),
            ..AppSettings::default()
        };
        let err = set_settings(&conn, &bad).unwrap_err();
        assert_eq!(err.code, "invalid_input");
    }
}
