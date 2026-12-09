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
    Fast,
}

impl ModelRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Main => "main",
            Self::Reasoner => "reasoner",
            Self::Vision => "vision",
            Self::Fast => "fast",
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
    #[serde(default)]
    pub pandoc_path: Option<String>,
    #[serde(default)]
    pub typst_path: Option<String>,
    #[serde(default)]
    pub onboarding_completed: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            ui_lang: detect_default_lang(),
            output_lang: None,
            theme: Theme::System,
            roles: HashMap::new(),
            pandoc_path: None,
            typst_path: None,
            onboarding_completed: false,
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

pub fn normalize_optional_path(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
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

    let normalized = AppSettings {
        ui_lang: settings.ui_lang.clone(),
        output_lang: settings.output_lang.clone(),
        theme: settings.theme,
        roles: settings.roles.clone(),
        pandoc_path: normalize_optional_path(settings.pandoc_path.as_deref()),
        typst_path: normalize_optional_path(settings.typst_path.as_deref()),
        onboarding_completed: settings.onboarding_completed,
    };

    let json = serde_json::to_string(&normalized)?;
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
        assert!(!defaults.onboarding_completed);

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
            pandoc_path: Some("  /custom/pandoc  ".to_string()),
            typst_path: Some("   ".to_string()),
            onboarding_completed: true,
        };
        set_settings(&conn, &updated).unwrap();

        let reloaded = get_settings(&conn).unwrap();
        assert_eq!(reloaded.ui_lang, "en-US");
        assert_eq!(reloaded.output_lang, Some("zh-CN".to_string()));
        assert_eq!(reloaded.theme, Theme::Dark);
        assert_eq!(reloaded.roles, updated.roles);
        assert_eq!(reloaded.pandoc_path, Some("/custom/pandoc".to_string()));
        assert_eq!(reloaded.typst_path, None);
        assert!(reloaded.onboarding_completed);
    }

    #[test]
    fn legacy_settings_json_defaults_onboarding_completed_to_false() {
        let legacy_json = r#"{"uiLang":"zh-CN","outputLang":null,"theme":"light","roles":{}}"#;
        let parsed: AppSettings = serde_json::from_str(legacy_json).unwrap();
        assert!(!parsed.onboarding_completed);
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

    #[test]
    fn model_role_fast_roundtrip_and_legacy_settings_compatibility() {
        let conn = open_memory().unwrap();
        // Existing persisted settings without "fast" must deserialize cleanly
        let legacy_json = r#"{"uiLang":"en-US","outputLang":null,"theme":"dark","roles":{"main":{"providerId":"p1","model":"gpt-4o"}}}"#;
        let legacy: AppSettings = serde_json::from_str(legacy_json).unwrap();
        assert_eq!(legacy.roles.len(), 1);
        assert!(!legacy.roles.contains_key(&ModelRole::Fast));

        let mut roles = legacy.roles;
        roles.insert(
            ModelRole::Fast,
            ModelRef {
                provider_id: "p1".to_string(),
                model: "gpt-4o-mini".to_string(),
            },
        );
        let updated = AppSettings { roles, ..legacy };
        set_settings(&conn, &updated).unwrap();

        let reloaded = get_settings(&conn).unwrap();
        assert_eq!(ModelRole::Fast.as_str(), "fast");
        assert_eq!(
            reloaded.roles.get(&ModelRole::Fast).map(|r| r.model.as_str()),
            Some("gpt-4o-mini")
        );
    }
}
