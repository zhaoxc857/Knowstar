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
    Anthropic,
    Gemini,
}

impl ProviderKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Deepseek => "deepseek",
            Self::OpenaiCompatible => "openai_compatible",
            Self::Anthropic => "anthropic",
            Self::Gemini => "gemini",
        }
    }

    pub fn from_db(raw: &str) -> AppResult<Self> {
        match raw {
            "deepseek" => Ok(Self::Deepseek),
            "openai_compatible" => Ok(Self::OpenaiCompatible),
            "anthropic" => Ok(Self::Anthropic),
            "gemini" => Ok(Self::Gemini),
            other => Err(AppError::db(format!("Unknown provider kind: {other}"))),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ProviderConfig {
    pub id: String,
    pub kind: ProviderKind,
    pub base_url: String,
    pub api_key: String,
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
        || id.contains("o4")
        || id.contains("gemini-2.5")
        || id.contains("claude-3-7")
        || id.contains("claude-3.7")
        || id.contains("claude-sonnet-4")
        || id.contains("claude-opus-4")
        || id.contains("claude-haiku-4");
    let context_window = if id.contains("claude-") {
        Some(200_000)
    } else if id.contains("gemini-1.5") || id.contains("gemini-2") {
        Some(1_000_000)
    } else if id.contains("deepseek") {
        Some(64_000)
    } else {
        None
    };

    ModelCaps {
        vision,
        json: true,
        tools: true,
        reasoning,
        context_window,
    }
}

pub fn load_model_caps_map(
    conn: &Connection,
    provider_id: &str,
) -> AppResult<HashMap<String, ModelCaps>> {
    let models = load_models_for_provider(conn, provider_id)?;
    Ok(models.into_iter().map(|m| (m.id, m.caps)).collect())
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

pub fn get_provider_config(
    conn: &Connection,
    secrets: &dyn SecretStore,
    id: &str,
) -> AppResult<ProviderConfig> {
    let row: Option<(String, String)> = conn
        .query_row(
            "SELECT kind, base_url FROM provider WHERE id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let (kind_raw, base_url) = row.ok_or_else(|| AppError::provider_not_found(id))?;
    let kind = ProviderKind::from_db(&kind_raw)?;
    let api_key = secrets
        .get(id)?
        .filter(|k| !k.trim().is_empty())
        .ok_or_else(|| AppError::no_api_key(id))?;
    Ok(ProviderConfig {
        id: id.to_string(),
        kind,
        base_url,
        api_key,
    })
}

pub fn get_provider_credentials(
    conn: &Connection,
    secrets: &dyn SecretStore,
    id: &str,
) -> AppResult<(String, String)> {
    let cfg = get_provider_config(conn, secrets, id)?;
    Ok((cfg.base_url, cfg.api_key))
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
    record_usage_for_task(conn, provider_id, model, role, usage, None, None)
}

pub fn record_usage_for_task(
    conn: &Connection,
    provider_id: &str,
    model: &str,
    role: ModelRole,
    usage: &Usage,
    task_id: Option<&str>,
    task_step_id: Option<&str>,
) -> AppResult<()> {
    let id = Uuid::now_v7().to_string();
    let now = now_millis();
    conn.execute(
        "INSERT INTO llm_usage (id, provider_id, model, role, prompt_tokens, completion_tokens, created_at, task_id, task_step_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            id,
            provider_id,
            model,
            role.as_str(),
            usage.prompt_tokens as i64,
            usage.completion_tokens as i64,
            now,
            task_id,
            task_step_id
        ],
    )?;
    Ok(())
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ProviderUsageSummary {
    pub provider_id: String,
    pub provider_name: String,
    pub requests: u64,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct UsageSummary {
    pub total_requests: u64,
    pub total_prompt_tokens: u64,
    pub total_completion_tokens: u64,
    pub today_requests: u64,
    pub today_prompt_tokens: u64,
    pub today_completion_tokens: u64,
    pub today_cost_cny: f64,
    pub total_cost_cny: f64,
    pub by_provider: Vec<ProviderUsageSummary>,
}

/// Beijing time (UTC+8) peak hours for DeepSeek API: Mon-Fri 09:00-12:00 & 14:00-18:00.
/// Off-peak hours receive a 50% discount.
fn is_deepseek_peak_beijing(created_at_ms: i64) -> bool {
    let beijing_secs = (created_at_ms / 1000).saturating_add(8 * 3600);
    let days_since_epoch = beijing_secs.div_euclid(86_400);
    // 1970-01-01 was Thursday (index 3 when Mon=0..Sun=6).
    let weekday = (days_since_epoch + 3).rem_euclid(7);
    let hour = beijing_secs.rem_euclid(86_400) / 3600;
    weekday < 5 && ((9..12).contains(&hour) || (14..18).contains(&hour))
}

/// Estimates request cost in CNY using DeepSeek official peak/off-peak per-1M-token rates.
pub(crate) fn estimate_usage_cost_cny(
    provider_kind: Option<&str>,
    model: &str,
    prompt_tokens: u64,
    completion_tokens: u64,
    created_at_ms: i64,
) -> f64 {
    let model_lower = model.to_ascii_lowercase();
    let is_deepseek =
        provider_kind == Some("deepseek") || model_lower.contains("deepseek");
    if !is_deepseek {
        return 0.0;
    }

    // Peak CNY prices per 1M tokens: (input_cache_miss, output)
    let (in_peak, out_peak) = if model_lower.contains("v4-pro") || model_lower.contains("pro") {
        (9.0, 27.0)
    } else if model_lower.contains("reasoner") || model_lower.contains("r1") {
        (4.0, 16.0)
    } else {
        // deepseek-flash / deepseek-chat default
        (2.0, 8.0)
    };

    let factor = if is_deepseek_peak_beijing(created_at_ms) {
        1.0
    } else {
        0.5
    };

    ((prompt_tokens as f64) * in_peak + (completion_tokens as f64) * out_peak) * factor / 1_000_000.0
}

pub fn get_usage_summary(conn: &Connection, since_ms: Option<i64>) -> AppResult<UsageSummary> {
    let cutoff = since_ms.unwrap_or_else(|| now_millis().saturating_sub(86_400_000));

    let (total_requests, total_prompt, total_completion): (i64, i64, i64) = conn.query_row(
        "SELECT COUNT(*), COALESCE(SUM(prompt_tokens), 0), COALESCE(SUM(completion_tokens), 0)
         FROM llm_usage",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;

    let (today_requests, today_prompt, today_completion): (i64, i64, i64) = conn.query_row(
        "SELECT COUNT(*), COALESCE(SUM(prompt_tokens), 0), COALESCE(SUM(completion_tokens), 0)
         FROM llm_usage
         WHERE created_at >= ?1",
        [cutoff],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;

    let mut today_cost_cny = 0.0f64;
    let mut total_cost_cny = 0.0f64;
    {
        let mut cost_stmt = conn.prepare(
            "SELECT p.kind, u.model, COALESCE(u.prompt_tokens, 0), COALESCE(u.completion_tokens, 0), u.created_at
             FROM llm_usage u
             LEFT JOIN provider p ON p.id = u.provider_id",
        )?;
        let cost_rows = cost_stmt.query_map([], |r| {
            Ok((
                r.get::<_, Option<String>>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?.max(0) as u64,
                r.get::<_, i64>(3)?.max(0) as u64,
                r.get::<_, i64>(4)?,
            ))
        })?;
        for row in cost_rows {
            let (kind, model, pt, ct, ts) = row?;
            let cost = estimate_usage_cost_cny(kind.as_deref(), &model, pt, ct, ts);
            total_cost_cny += cost;
            if ts >= cutoff {
                today_cost_cny += cost;
            }
        }
    }

    let mut stmt = conn.prepare(
        "SELECT u.provider_id, COALESCE(p.name, u.provider_id),
                COUNT(*), COALESCE(SUM(u.prompt_tokens), 0), COALESCE(SUM(u.completion_tokens), 0)
         FROM llm_usage u
         LEFT JOIN provider p ON p.id = u.provider_id
         GROUP BY u.provider_id
         ORDER BY (COALESCE(SUM(u.prompt_tokens), 0) + COALESCE(SUM(u.completion_tokens), 0)) DESC",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(ProviderUsageSummary {
            provider_id: r.get(0)?,
            provider_name: r.get(1)?,
            requests: r.get::<_, i64>(2)?.max(0) as u64,
            prompt_tokens: r.get::<_, i64>(3)?.max(0) as u64,
            completion_tokens: r.get::<_, i64>(4)?.max(0) as u64,
        })
    })?;
    let mut by_provider = Vec::new();
    for row in rows {
        by_provider.push(row?);
    }

    Ok(UsageSummary {
        total_requests: total_requests.max(0) as u64,
        total_prompt_tokens: total_prompt.max(0) as u64,
        total_completion_tokens: total_completion.max(0) as u64,
        today_requests: today_requests.max(0) as u64,
        today_prompt_tokens: today_prompt.max(0) as u64,
        today_completion_tokens: today_completion.max(0) as u64,
        today_cost_cny,
        total_cost_cny,
        by_provider,
    })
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

    #[test]
    fn usage_summary_aggregates_total_today_and_provider() {
        let conn = open_memory().unwrap();
        let secrets = MemoryStore::new();
        let p = upsert_provider(
            &conn,
            &secrets,
            ProviderInput {
                id: None,
                name: "DeepSeek".to_string(),
                kind: ProviderKind::Deepseek,
                base_url: "https://api.deepseek.com".to_string(),
                api_key: Some("sk-1".to_string()),
            },
        )
        .unwrap();

        record_usage(
            &conn,
            &p.id,
            "deepseek-chat",
            ModelRole::Main,
            &Usage {
                prompt_tokens: 120,
                completion_tokens: 80,
            },
        )
        .unwrap();
        record_usage(
            &conn,
            &p.id,
            "deepseek-reasoner",
            ModelRole::Reasoner,
            &Usage {
                prompt_tokens: 300,
                completion_tokens: 500,
            },
        )
        .unwrap();

        let summary = get_usage_summary(&conn, Some(0)).unwrap();
        assert_eq!(summary.total_requests, 2);
        assert_eq!(summary.total_prompt_tokens, 420);
        assert_eq!(summary.total_completion_tokens, 580);
        assert_eq!(summary.today_requests, 2);
        assert!(summary.today_cost_cny > 0.0);
        assert!((summary.today_cost_cny - summary.total_cost_cny).abs() < 1e-9);
        assert_eq!(summary.by_provider.len(), 1);
        assert_eq!(summary.by_provider[0].provider_name, "DeepSeek");

        let future_summary = get_usage_summary(&conn, Some(i64::MAX)).unwrap();
        assert_eq!(future_summary.total_requests, 2);
        assert_eq!(future_summary.today_requests, 0);
        assert_eq!(future_summary.today_cost_cny, 0.0);
        assert!(future_summary.total_cost_cny > 0.0);

        // Verify peak vs off-peak DeepSeek Flash pricing:
        // 1970-01-05 (Monday) 10:00 Beijing = 02:00 UTC = 4*86400 + 2*3600 = 352800s (peak)
        let peak_ms = 352_800_i64 * 1000;
        // 1970-01-05 (Monday) 22:00 Beijing = 14:00 UTC = 4*86400 + 14*3600 = 396000s (off-peak)
        let off_peak_ms = 396_000_i64 * 1000;
        let peak_cost = estimate_usage_cost_cny(
            Some("deepseek"),
            "deepseek-flash",
            1_000_000,
            1_000_000,
            peak_ms,
        );
        let off_peak_cost = estimate_usage_cost_cny(
            Some("deepseek"),
            "deepseek-flash",
            1_000_000,
            1_000_000,
            off_peak_ms,
        );
        assert!((peak_cost - 10.0).abs() < 1e-6);
        assert!((off_peak_cost - 5.0).abs() < 1e-6);
    }

    #[test]
    fn anthropic_and_gemini_round_trip_and_caps_guessing() {
        let conn = open_memory().unwrap();
        let secrets = MemoryStore::new();

        let ant = upsert_provider(
            &conn,
            &secrets,
            ProviderInput {
                id: None,
                name: "Anthropic".to_string(),
                kind: ProviderKind::Anthropic,
                base_url: "https://api.anthropic.com/".to_string(),
                api_key: Some("sk-ant-test".to_string()),
            },
        )
        .unwrap();
        assert_eq!(ant.kind, ProviderKind::Anthropic);
        assert_eq!(ant.base_url, "https://api.anthropic.com");

        let gem = upsert_provider(
            &conn,
            &secrets,
            ProviderInput {
                id: None,
                name: "Gemini".to_string(),
                kind: ProviderKind::Gemini,
                base_url: "https://generativelanguage.googleapis.com".to_string(),
                api_key: Some("AIza-test".to_string()),
            },
        )
        .unwrap();
        assert_eq!(gem.kind, ProviderKind::Gemini);

        let listed = list_providers(&conn, &secrets).unwrap();
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].kind, ProviderKind::Anthropic);
        assert_eq!(listed[1].kind, ProviderKind::Gemini);

        let ant_cfg = get_provider_config(&conn, &secrets, &ant.id).unwrap();
        assert_eq!(ant_cfg.kind, ProviderKind::Anthropic);
        assert_eq!(ant_cfg.api_key, "sk-ant-test");

        let gem_cfg = get_provider_config(&conn, &secrets, &gem.id).unwrap();
        assert_eq!(gem_cfg.kind, ProviderKind::Gemini);
        assert_eq!(gem_cfg.api_key, "AIza-test");

        let c37 = guess_model_caps("claude-3-7-sonnet-20250219");
        assert!(c37.vision);
        assert!(c37.reasoning);
        assert_eq!(c37.context_window, Some(200_000));

        let c4 = guess_model_caps("claude-sonnet-4-20250514");
        assert!(c4.vision);
        assert!(c4.reasoning);
        assert_eq!(c4.context_window, Some(200_000));

        let g_pro = guess_model_caps("gemini-2.5-pro");
        assert!(g_pro.vision);
        assert!(g_pro.reasoning);
        assert_eq!(g_pro.context_window, Some(1_000_000));

        let g_flash = guess_model_caps("gemini-2.5-flash");
        assert!(g_flash.vision);
        assert!(g_flash.reasoning);
        assert_eq!(g_flash.context_window, Some(1_000_000));
    }
}
