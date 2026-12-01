use std::collections::HashMap;

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::db::now_millis;
use crate::error::{AppError, AppResult};
use crate::llm::{ModelCaps, ModelInfo, Usage};
use crate::secrets::SecretStore;
use crate::settings::{ModelRole, clear_provider_roles};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    Deepseek,
    OpenaiCompatible,
}

impl ProviderKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Deepseek => "deepseek",
            Self::OpenaiCompatible => "openai_compatible",
        }
    }

    pub fn from_db(raw: &str) -> AppResult<Self> {
        match raw {
            "deepseek" => Ok(Self::Deepseek),
            "openai_compatible" => Ok(Self::OpenaiCompatible),
            other => Err(AppError::db(format!("Unknown provider kind: {other}"))),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderInput {
    pub id: Option<String>,
    pub name: String,
    pub kind: ProviderKind,
    pub base_url: String,
    pub api_key: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ProviderView {
    pub id: String,
    pub name: String,
    pub kind: ProviderKind,
    pub base_url: String,
    pub has_key: bool,
    pub models: Vec<ModelInfo>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TestResult {
    pub latency_ms: u64,
    pub model_count: usize,
}

pub fn guess_model_caps(model_id: &str) -> ModelCaps {
    let id = model_id.to_ascii_lowercase();
    let vision = id.contains("vl")
        || id.contains("vision")
        || id.contains("4o")
        || id.contains("omni")
        || id.contains("gemini")
        || id.contains("claude");
    let reasoning = id.contains("reasoner")
        || id.contains("r1")
        || id.contains("think")
        || id.contains("qwq")
        || id.contains("o1")
        || id.contains("o3")
        || id.contains("o4");

    ModelCaps {
        vision,
        json: true,
        tools: true,
        reasoning,
        context_window: None,
    }
}

fn load_models_for_provider(conn: &Connection, provider_id: &str) -> AppResult<Vec<ModelInfo>> {
    let mut stmt = conn.prepare(
        "SELECT model_id, caps_json FROM provider_model WHERE provider_id = ?1 ORDER BY rowid ASC",
    )?;
    let rows = stmt.query_map([provider_id], |row| {
        let id: String = row.get(0)?;
        let caps_json: String = row.get(1)?;
        Ok((id, caps_json))
    })?;

    let mut models = Vec::new();
    for row in rows {
        let (id, caps_json) = row?;
        let caps: ModelCaps = serde_json::from_str(&caps_json)?;
        models.push(ModelInfo { id, caps });
    }
    Ok(models)
}

pub fn get_model_caps(
    conn: &Connection,
    provider_id: &str,
    model_id: &str,
) -> AppResult<Option<ModelCaps>> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT caps_json FROM provider_model WHERE provider_id = ?1 AND model_id = ?2",
            params![provider_id, model_id],
            |row| row.get(0),
        )
        .optional()?;
    match raw {
        Some(json) => Ok(Some(serde_json::from_str(&json)?)),
        None => Ok(None),
    }
}

fn get_provider_view(
    conn: &Connection,
    secrets: &dyn SecretStore,
    id: &str,
) -> AppResult<ProviderView> {
    let row: Option<(String, String, String)> = conn
        .query_row(
            "SELECT name, kind, base_url FROM provider WHERE id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;

    let (name, kind_raw, base_url) = row.ok_or_else(|| AppError::provider_not_found(id))?;
    let kind = ProviderKind::from_db(&kind_raw)?;
    let has_key = secrets.get(id)?.is_some();
    let models = load_models_for_provider(conn, id)?;

    Ok(ProviderView {
        id: id.to_string(),
        name,
        kind,
        base_url,
        has_key,
        models,
    })
}

pub fn list_providers(conn: &Connection, secrets: &dyn SecretStore) -> AppResult<Vec<ProviderView>> {
    let mut stmt = conn.prepare(
        "SELECT id, name, kind, base_url FROM provider ORDER BY created_at ASC, id ASC",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
        ))
    })?;

    let mut out = Vec::new();
    for row in rows {
        let (id, name, kind_raw, base_url) = row?;
        let kind = ProviderKind::from_db(&kind_raw)?;
        let has_key = secrets.get(&id)?.is_some();
        let models = load_models_for_provider(conn, &id)?;
        out.push(ProviderView {
            id,
            name,
            kind,
            base_url,
            has_key,
            models,
        });
    }
    Ok(out)
}

pub fn upsert_provider(
    conn: &Connection,
    secrets: &dyn SecretStore,
    input: ProviderInput,
) -> AppResult<ProviderView> {
    let name = input.name.trim().to_string();
    if name.is_empty() {
        return Err(AppError::invalid_input("Provider name cannot be empty"));
    }

    let base_url = input.base_url.trim().trim_end_matches('/').to_string();
    if !(base_url.starts_with("http://") || base_url.starts_with("https://")) {
        return Err(AppError::invalid_input(
            "Base URL must start with http:// or https://",
        ));
    }

    let now = now_millis();
    let existing_id = input
        .id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    let id = match existing_id {
        Some(id) => {
            let changed = conn.execute(
                "UPDATE provider SET name = ?1, kind = ?2, base_url = ?3, updated_at = ?4 WHERE id = ?5",
                params![name, input.kind.as_str(), base_url, now, id],
            )?;
            if changed == 0 {
                return Err(AppError::provider_not_found(&id));
            }
            id
        }
        None => {
            let id = Uuid::now_v7().to_string();
            conn.execute(
                "INSERT INTO provider (id, name, kind, base_url, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![id, name, input.kind.as_str(), base_url, now, now],
            )?;
            id
        }
    };

    if let Some(key) = input
        .api_key
        .as_deref()
        .map(str::trim)
        .filter(|k| !k.is_empty())
    {
        secrets.set(&id, key)?;
    }

    get_provider_view(conn, secrets, &id)
}

pub fn delete_provider(conn: &Connection, secrets: &dyn SecretStore, id: &str) -> AppResult<()> {
    let exists: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM provider WHERE id = ?1)",
            [id],
            |r| r.get(0),
        )?;
    if !exists {
        return Err(AppError::provider_not_found(id));
    }

    secrets.delete(id)?;
    clear_provider_roles(conn, id)?;
    conn.execute("DELETE FROM provider WHERE id = ?1", [id])?;
    Ok(())
}

pub fn get_provider_credentials(
    conn: &Connection,
    secrets: &dyn SecretStore,
    id: &str,
) -> AppResult<(String, String)> {
    let base_url: Option<String> = conn
        .query_row("SELECT base_url FROM provider WHERE id = ?1", [id], |r| {
            r.get(0)
        })
        .optional()?;
    let base_url = base_url.ok_or_else(|| AppError::provider_not_found(id))?;
    let api_key = secrets
        .get(id)?
        .filter(|k| !k.trim().is_empty())
        .ok_or_else(|| AppError::no_api_key(id))?;
    Ok((base_url, api_key))
}

pub fn save_fetched_models(
    conn: &mut Connection,
    provider_id: &str,
    model_ids: &[String],
) -> AppResult<Vec<ModelInfo>> {
    let exists: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM provider WHERE id = ?1)",
        [provider_id],
        |r| r.get(0),
    )?;
    if !exists {
        return Err(AppError::provider_not_found(provider_id));
    }

    let tx = conn.transaction()?;

    let mut existing: HashMap<String, (String, i64)> = HashMap::new();
    {
        let mut stmt = tx.prepare(
            "SELECT model_id, caps_json, user_edited FROM provider_model WHERE provider_id = ?1",
        )?;
        let rows = stmt.query_map([provider_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })?;
        for row in rows {
            let (model_id, caps_json, user_edited) = row?;
            existing.insert(model_id, (caps_json, user_edited));
        }
    }

    tx.execute(
        "DELETE FROM provider_model WHERE provider_id = ?1",
        [provider_id],
    )?;

    let mut out = Vec::with_capacity(model_ids.len());
    for model_id in model_ids {
        let (caps, caps_json, user_edited) = match existing.get(model_id) {
            Some((prev_json, 1)) => {
                let parsed: ModelCaps = serde_json::from_str(prev_json)?;
                (parsed, prev_json.clone(), 1i64)
            }
            _ => {
                let guessed = guess_model_caps(model_id);
                let json = serde_json::to_string(&guessed)?;
                (guessed, json, 0i64)
            }
        };

        tx.execute(
            "INSERT INTO provider_model (provider_id, model_id, caps_json, user_edited) VALUES (?1, ?2, ?3, ?4)",
            params![provider_id, model_id, caps_json, user_edited],
        )?;

        out.push(ModelInfo {
            id: model_id.clone(),
            caps,
        });
    }

    tx.commit()?;
    Ok(out)
}

pub fn set_model_caps(
    conn: &Connection,
    provider_id: &str,
    model_id: &str,
    caps: &ModelCaps,
) -> AppResult<()> {
    let exists: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM provider WHERE id = ?1)",
        [provider_id],
        |r| r.get(0),
    )?;
    if !exists {
        return Err(AppError::provider_not_found(provider_id));
    }

    let model_id = model_id.trim();
    if model_id.is_empty() {
        return Err(AppError::invalid_input("Model ID cannot be empty"));
    }

    let caps_json = serde_json::to_string(caps)?;
    conn.execute(
        "INSERT INTO provider_model (provider_id, model_id, caps_json, user_edited)
         VALUES (?1, ?2, ?3, 1)
         ON CONFLICT(provider_id, model_id)
         DO UPDATE SET caps_json = excluded.caps_json, user_edited = 1",
        params![provider_id, model_id, caps_json],
    )?;
    Ok(())
}

pub fn record_usage(
    conn: &Connection,
    provider_id: &str,
    model: &str,
    role: ModelRole,
    usage: &Usage,
) -> AppResult<()> {
    let id = Uuid::now_v7().to_string();
    let now = now_millis();
    conn.execute(
        "INSERT INTO llm_usage (id, provider_id, model, role, prompt_tokens, completion_tokens, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            id,
            provider_id,
            model,
            role.as_str(),
            usage.prompt_tokens as i64,
            usage.completion_tokens as i64,
            now
        ],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::open_memory;
    use crate::secrets::MemoryStore;
    use crate::settings::{AppSettings, ModelRef, get_settings, set_settings};

    #[test]
    fn upsert_without_api_key_has_no_key_and_preserves_existing_key() {
        let conn = open_memory().unwrap();
        let secrets = MemoryStore::new();

        // Create without apiKey -> has_key == false
        let created = upsert_provider(
            &conn,
            &secrets,
            ProviderInput {
                id: None,
                name: "DeepSeek".to_string(),
                kind: ProviderKind::Deepseek,
                base_url: "https://api.deepseek.com/".to_string(),
                api_key: None,
            },
        )
        .unwrap();
        assert!(!created.has_key);
        assert_eq!(created.base_url, "https://api.deepseek.com");

        // Update with apiKey -> has_key == true
        let with_key = upsert_provider(
            &conn,
            &secrets,
            ProviderInput {
                id: Some(created.id.clone()),
                name: "DeepSeek".to_string(),
                kind: ProviderKind::Deepseek,
                base_url: "https://api.deepseek.com".to_string(),
                api_key: Some("sk-initial".to_string()),
            },
        )
        .unwrap();
        assert!(with_key.has_key);

        // Update without apiKey (or blank) -> preserves existing key
        let updated = upsert_provider(
            &conn,
            &secrets,
            ProviderInput {
                id: Some(created.id.clone()),
                name: "DeepSeek Prod".to_string(),
                kind: ProviderKind::Deepseek,
                base_url: "https://api.deepseek.com".to_string(),
                api_key: Some("   ".to_string()),
            },
        )
        .unwrap();
        assert!(updated.has_key);
        assert_eq!(updated.name, "DeepSeek Prod");
        assert_eq!(
            secrets.get(&created.id).unwrap(),
            Some("sk-initial".to_string())
        );
    }

    #[test]
    fn fetch_models_preserves_user_edited_caps_and_guesses_new_ones() {
        let mut conn = open_memory().unwrap();
        let secrets = MemoryStore::new();
        let prov = upsert_provider(
            &conn,
            &secrets,
            ProviderInput {
                id: None,
                name: "OpenAI".to_string(),
                kind: ProviderKind::OpenaiCompatible,
                base_url: "https://api.example.com/v1".to_string(),
                api_key: Some("sk-123".to_string()),
            },
        )
        .unwrap();

        let initial = save_fetched_models(
            &mut conn,
            &prov.id,
            &["deepseek-chat".to_string(), "deepseek-reasoner".to_string()],
        )
        .unwrap();
        assert!(!initial[0].caps.reasoning);
        assert!(initial[1].caps.reasoning);

        // User edits deepseek-chat caps manually
        let custom_caps = ModelCaps {
            vision: true,
            json: false,
            tools: false,
            reasoning: true,
            context_window: Some(128_000),
        };
        set_model_caps(&conn, &prov.id, "deepseek-chat", &custom_caps).unwrap();

        // Re-fetching models must preserve deepseek-chat user-edited caps
        let refetched = save_fetched_models(
            &mut conn,
            &prov.id,
            &[
                "deepseek-chat".to_string(),
                "deepseek-reasoner".to_string(),
                "gpt-4o".to_string(),
            ],
        )
        .unwrap();
        assert_eq!(refetched[0].caps, custom_caps);
        assert!(refetched[1].caps.reasoning);
        assert!(refetched[2].caps.vision);
    }

    #[test]
    fn delete_provider_clears_secret_and_referencing_roles() {
        let mut conn = open_memory().unwrap();
        let secrets = MemoryStore::new();
        let p1 = upsert_provider(
            &conn,
            &secrets,
            ProviderInput {
                id: None,
                name: "P1".to_string(),
                kind: ProviderKind::Deepseek,
                base_url: "https://api.deepseek.com".to_string(),
                api_key: Some("sk-p1".to_string()),
            },
        )
        .unwrap();
        let p2 = upsert_provider(
            &conn,
            &secrets,
            ProviderInput {
                id: None,
                name: "P2".to_string(),
                kind: ProviderKind::OpenaiCompatible,
                base_url: "https://api.example.com/v1".to_string(),
                api_key: Some("sk-p2".to_string()),
            },
        )
        .unwrap();
        save_fetched_models(&mut conn, &p1.id, &["deepseek-chat".to_string()]).unwrap();

        let mut settings = AppSettings::default();
        settings.roles.insert(
            ModelRole::Main,
            ModelRef {
                provider_id: p1.id.clone(),
                model: "deepseek-chat".to_string(),
            },
        );
        settings.roles.insert(
            ModelRole::Vision,
            ModelRef {
                provider_id: p2.id.clone(),
                model: "gpt-4o".to_string(),
            },
        );
        set_settings(&conn, &settings).unwrap();

        delete_provider(&conn, &secrets, &p1.id).unwrap();

        assert_eq!(secrets.get(&p1.id).unwrap(), None);
        assert_eq!(list_providers(&conn, &secrets).unwrap().len(), 1);

        let updated_settings = get_settings(&conn).unwrap();
        assert!(!updated_settings.roles.contains_key(&ModelRole::Main));
        assert!(updated_settings.roles.contains_key(&ModelRole::Vision));
    }
}
