use std::collections::HashMap;

use chrono::{Datelike, TimeZone, Utc};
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
    Chatgpt,
    Deepseek,
    OpenaiCompatible,
    Anthropic,
    Gemini,
    Local,
}

impl ProviderKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Chatgpt => "chatgpt",
            Self::Deepseek => "deepseek",
            Self::OpenaiCompatible => "openai_compatible",
            Self::Anthropic => "anthropic",
            Self::Gemini => "gemini",
            Self::Local => "local",
        }
    }

    pub fn from_db(raw: &str) -> AppResult<Self> {
        match raw {
            "chatgpt" => Ok(Self::Chatgpt),
            "deepseek" => Ok(Self::Deepseek),
            "openai_compatible" => Ok(Self::OpenaiCompatible),
            "anthropic" => Ok(Self::Anthropic),
            "gemini" => Ok(Self::Gemini),
            "local" => Ok(Self::Local),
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chatgpt: Option<crate::chatgpt::AccountView>,
    pub models: Vec<ModelInfo>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TestResult {
    pub latency_ms: u64,
    pub model_count: usize,
}

pub fn is_loopback_base_url(base_url: &str) -> bool {
    let Ok(parsed) = reqwest::Url::parse(base_url.trim()) else {
        return false;
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return false;
    }
    matches!(
        parsed.host_str(),
        Some(h) if h.eq_ignore_ascii_case("localhost") || h == "127.0.0.1" || h == "[::1]"
    )
}

pub fn provider_allows_keyless(kind: ProviderKind, base_url: &str) -> bool {
    kind == ProviderKind::Local
        || (kind == ProviderKind::OpenaiCompatible && is_loopback_base_url(base_url))
}

fn validate_and_normalize_base_url(raw: &str) -> AppResult<String> {
    let trimmed = raw.trim().trim_end_matches('/');
    let parsed = reqwest::Url::parse(trimmed)
        .map_err(|e| AppError::invalid_input(format!("Invalid Base URL: {e}")))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(AppError::invalid_input(
            "Base URL must start with http:// or https://",
        ));
    }
    if parsed.host_str().is_none_or(|h| h.trim().is_empty()) {
        return Err(AppError::invalid_input(
            "Base URL must include a valid host",
        ));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(AppError::invalid_input(
            "Base URL must not embed credentials",
        ));
    }
    Ok(trimmed.to_string())
}

fn has_model_prefix_or_segment(lower_id: &str, needle: &str) -> bool {
    for seg in lower_id.split('/') {
        if seg == needle
            || seg
                .strip_prefix(needle)
                .is_some_and(|rest| rest.starts_with(['-', '_', '.', ':']))
        {
            return true;
        }
        for (idx, _) in seg.match_indices(needle) {
            let prev_ok = idx == 0
                || seg[..idx]
                    .chars()
                    .next_back()
                    .is_some_and(|c| matches!(c, '-' | '_' | ':' | '.'));
            let after_idx = idx + needle.len();
            let next_ok = after_idx == seg.len()
                || seg[after_idx..]
                    .chars()
                    .next()
                    .is_some_and(|c| matches!(c, '-' | '_' | ':' | '.'));
            if prev_ok && next_ok {
                return true;
            }
        }
    }
    false
}

fn is_embed_or_rerank_tokens(tokens: &[&str]) -> bool {
    tokens
        .iter()
        .any(|t| t.starts_with("embed") || *t == "bge" || t.starts_with("rerank"))
}

/// Default context window fallback per known model family when `ModelCaps.context_window` is `None`.
pub fn default_context_window_for_model(model_id: &str) -> Option<u32> {
    let id = model_id.trim().to_ascii_lowercase();
    let tokens: Vec<&str> = id
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect();
    if is_embed_or_rerank_tokens(&tokens) {
        return None;
    }
    if id.contains("claude-") || id.contains("claude_") {
        Some(200_000)
    } else if id.contains("gemini-1.5")
        || id.contains("gemini-2")
        || id.contains("gemini-3")
        || id.contains("gpt-4.1")
    {
        Some(1_000_000)
    } else if has_model_prefix_or_segment(&id, "gpt-5")
        || tokens.contains(&"o1")
        || tokens.contains(&"o3")
        || tokens.contains(&"o4")
    {
        Some(200_000)
    } else if id.contains("gpt-4o")
        || id.contains("gpt-4-turbo")
        || id.contains("qwen")
        || id.contains("llama-3.1")
        || id.contains("llama3.1")
        || id.contains("llama-3.2")
        || id.contains("llama3.2")
        || id.contains("llama-3.3")
        || id.contains("llama3.3")
        || id.contains("llama-4")
        || id.contains("llama4")
        || id.contains("gemma-3")
        || id.contains("gemma3")
        || id.contains("mistral")
        || id.contains("ministral")
        || id.contains("glm-4")
        || id.contains("glm4")
    {
        Some(128_000)
    } else if id.contains("deepseek") {
        Some(64_000)
    } else {
        None
    }
}

/// Resolves an effective context window for prompt budgeting, falling back to model-family defaults
/// and finally a conservative 32K floor when the provider omits `context_window`.
pub fn effective_context_window(caps: &ModelCaps, model_id: &str) -> u32 {
    caps.context_window
        .or_else(|| default_context_window_for_model(model_id))
        .unwrap_or(32_000)
}

pub fn guess_model_caps(model_id: &str) -> ModelCaps {
    let id = model_id.trim().to_ascii_lowercase();
    let tokens: Vec<&str> = id
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect();

    if is_embed_or_rerank_tokens(&tokens) {
        return ModelCaps {
            vision: false,
            json: false,
            tools: false,
            reasoning: false,
            context_window: None,
        };
    }

    let has_vl_token = tokens.iter().any(|t| {
        *t == "vl"
            || (t.starts_with("vl")
                && t.len() <= 4
                && t[2..].chars().all(|c| c.is_ascii_digit()))
    });
    let vision = has_vl_token
        || tokens.contains(&"vision")
        || tokens.contains(&"4o")
        || tokens.contains(&"omni")
        || tokens.contains(&"pixtral")
        || tokens.contains(&"llava")
        || tokens.contains(&"moondream")
        || tokens.contains(&"internvl")
        || (tokens.contains(&"minicpm") && tokens.contains(&"v"))
        || has_model_prefix_or_segment(&id, "gemma3")
        || has_model_prefix_or_segment(&id, "gemma-3")
        || has_model_prefix_or_segment(&id, "gpt-4.1")
        || has_model_prefix_or_segment(&id, "gpt-5")
        || tokens.contains(&"gemini")
        || (tokens.contains(&"claude")
            && !has_model_prefix_or_segment(&id, "claude-2")
            && !has_model_prefix_or_segment(&id, "claude-instant"));

    let reasoning = tokens.iter().any(|t| {
        matches!(
            *t,
            "reasoner"
                | "reasoning"
                | "r1"
                | "think"
                | "thinking"
                | "qwq"
                | "magistral"
                | "o1"
                | "o3"
                | "o4"
        )
    }) || has_model_prefix_or_segment(&id, "gpt-5")
        || has_model_prefix_or_segment(&id, "gemini-2.5")
        || has_model_prefix_or_segment(&id, "gemini-3")
        || has_model_prefix_or_segment(&id, "claude-3-7")
        || has_model_prefix_or_segment(&id, "claude-3.7")
        || has_model_prefix_or_segment(&id, "claude-sonnet-4")
        || has_model_prefix_or_segment(&id, "claude-opus-4")
        || has_model_prefix_or_segment(&id, "claude-haiku-4")
        || has_model_prefix_or_segment(&id, "claude-4");
    let context_window = default_context_window_for_model(model_id);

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

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredModel {
    #[serde(flatten)]
    caps: ModelCaps,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    display_name: Option<String>,
}

fn decode_model(id: String, json: &str) -> ModelInfo {
    let StoredModel { caps, display_name } = serde_json::from_str(json).unwrap_or_else(|_| StoredModel {
        caps: guess_model_caps(&id),
        display_name: None,
    });
    ModelInfo { id, display_name, caps }
}

// ChatGPT catalogs are authoritative per registration. Keep their order and
// localized labels, and discard withdrawn models instead of pinning stale IDs.
pub(crate) fn save_chatgpt_catalog(
    conn: &mut Connection,
    id: &str,
    models: &[ModelInfo],
) -> AppResult<()> {
    let tx = conn.transaction()?;
    require_chatgpt(&tx, id)?;
    tx.execute("DELETE FROM provider_model WHERE provider_id = ?1", [id])?;
    for model in models {
        let stored = StoredModel { caps: model.caps.clone(), display_name: model.display_name.clone() };
        tx.execute(
            "INSERT INTO provider_model (provider_id, model_id, caps_json, user_edited) VALUES (?1, ?2, ?3, 0)",
            params![id, model.id, serde_json::to_string(&stored)?],
        )?;
    }
    tx.commit()?;
    Ok(())
}

pub(crate) fn is_chatgpt(conn: &Connection, id: &str) -> AppResult<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM provider WHERE id = ?1 AND kind = 'chatgpt')", [id], |row| row.get(0)
    )?)
}

pub(crate) fn require_chatgpt(conn: &Connection, id: &str) -> AppResult<()> {
    if !is_chatgpt(conn, id)? {
        return Err(AppError::provider_not_found(id));
    }
    Ok(())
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
        models.push(decode_model(id, &caps_json));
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

fn read_has_key_graceful(secrets: &dyn SecretStore, id: &str) -> bool {
    match secrets.get(id) {
        Ok(Some(k)) => !k.trim().is_empty(),
        Ok(None) => false,
        Err(err) => {
            log::warn!("Keyring read failed for provider '{id}', degrading has_key=false: {err}");
            false
        }
    }
}

fn connection_state(secrets: &dyn SecretStore, id: &str, kind: ProviderKind)
    -> (bool, Option<crate::chatgpt::AccountView>)
{
    if kind == ProviderKind::Chatgpt {
        let view = crate::chatgpt::account_view(secrets, id);
        return (view.connected && view.plan_enabled, Some(view));
    }
    (!crate::chatgpt::reserved(id) && read_has_key_graceful(secrets, id), None)
}

pub(crate) fn get_provider_view(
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
    let (has_key, chatgpt) = connection_state(secrets, id, kind);
    let models = load_models_for_provider(conn, id)?;

    Ok(ProviderView {
        id: id.to_string(),
        name,
        kind,
        base_url,
        has_key,
        chatgpt,
        models,
    })
}

pub fn list_providers(conn: &Connection, secrets: &dyn SecretStore) -> AppResult<Vec<ProviderView>> {
    let mut stmt = conn.prepare(
        "SELECT id, name, kind, base_url FROM provider ORDER BY created_at ASC, id ASC",
    )?;
    let provider_rows: Vec<(String, String, String, String)> = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;

    let mut models_by_provider: HashMap<String, Vec<ModelInfo>> = HashMap::new();
    if !provider_rows.is_empty() {
        let mut model_stmt = conn.prepare(
            "SELECT provider_id, model_id, caps_json FROM provider_model ORDER BY rowid ASC",
        )?;
        let model_rows = model_stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        for m_row in model_rows {
            let (pid, mid, caps_json) = m_row?;
            models_by_provider.entry(pid).or_default().push(decode_model(mid, &caps_json));
        }
    }

    let mut out = Vec::with_capacity(provider_rows.len());
    for (id, name, kind_raw, base_url) in provider_rows {
        let kind = ProviderKind::from_db(&kind_raw)?;
        let (has_key, chatgpt) = connection_state(secrets, &id, kind);
        let models = models_by_provider.remove(&id).unwrap_or_default();
        out.push(ProviderView {
            id,
            name,
            kind,
            base_url,
            has_key,
            chatgpt,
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
    if input.kind == ProviderKind::Chatgpt {
        return Err(AppError::invalid_input("Connect ChatGPT using browser sign-in"));
    }
    let name = input.name.trim().to_string();
    if name.is_empty() {
        return Err(AppError::invalid_input("Provider name cannot be empty"));
    }

    let base_url = validate_and_normalize_base_url(&input.base_url)?;

    let now = now_millis();
    let existing_id = input
        .id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    let tx = conn.unchecked_transaction()?;
    let updating = existing_id.is_some();
    let id = match existing_id {
        Some(id) => {
            if crate::chatgpt::reserved(&id) || is_chatgpt(&tx, &id)? {
                return Err(AppError::invalid_input("Cannot edit an OAuth registration as an API provider"));
            }
            let changed = tx.execute(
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
            tx.execute(
                "INSERT INTO provider (id, name, kind, base_url, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![id, name, input.kind.as_str(), base_url, now, now],
            )?;
            id
        }
    };

    let mut view = get_provider_view(&tx, secrets, &id)?;
    let Some(key) = input
        .api_key
        .as_deref()
        .map(str::trim)
        .filter(|k| !k.is_empty())
    else {
        tx.commit()?;
        return Ok(view);
    };

    // Keep database changes uncommitted until the external store has succeeded.
    let previous = if updating { secrets.get(&id)? } else { None };
    secrets.set(&id, key)?;
    if let Err(err) = tx.commit() {
        let compensation = match previous {
            Some(old) => secrets.set(&id, &old),
            None => secrets.delete(&id),
        };
        if compensation.is_err() {
            return Err(AppError::db(
                "Provider commit failed and the previous key could not be restored",
            ));
        }
        return Err(err.into());
    }
    view.has_key = true;
    Ok(view)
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

    conn.execute_batch("SAVEPOINT sp_delete_provider;")?;
    let db_res = (|| -> AppResult<()> {
        clear_provider_roles(conn, id)?;
        conn.execute("DELETE FROM provider WHERE id = ?1", [id])?;
        Ok(())
    })();
    match db_res {
        Ok(()) => {
            conn.execute_batch("RELEASE SAVEPOINT sp_delete_provider;")?;
        }
        Err(err) => {
            let _ = conn.execute_batch(
                "ROLLBACK TO SAVEPOINT sp_delete_provider; RELEASE SAVEPOINT sp_delete_provider;",
            );
            return Err(err);
        }
    }

    if !crate::chatgpt::reserved(id) && let Err(err) = secrets.delete(id) {
        log::warn!("Failed to delete keyring secret for deleted provider '{id}': {err}");
    }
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
    if kind == ProviderKind::Chatgpt {
        crate::chatgpt::require_authorization(secrets, id)?;
        return Ok(ProviderConfig {
            id: id.to_string(),
            kind,
            base_url: crate::chatgpt::BASE_URL.to_string(),
            // The adapter loads and renews credentials just in time, never from config.
            api_key: String::new(),
        });
    }
    if crate::chatgpt::reserved(id) {
        return Err(AppError::invalid_input("Reserved credential identifier"));
    }
    let allows_keyless_local = provider_allows_keyless(kind, &base_url);
    let stored_key = match secrets.get(id) {
        Ok(opt) => opt.map(|k| k.trim().to_string()).filter(|k| !k.is_empty()),
        Err(err) if allows_keyless_local => {
            log::warn!(
                "Keyring read failed for local loopback provider '{id}', continuing keyless: {err}"
            );
            None
        }
        Err(err) => return Err(err),
    };
    let api_key = match stored_key {
        Some(k) => k,
        None if allows_keyless_local => String::new(),
        None => return Err(AppError::no_api_key(id)),
    };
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

    let settings = crate::settings::get_settings(&tx)?;
    let mut retained = load_models_for_provider(&tx, provider_id)?;
    let pinned: std::collections::HashSet<_> = settings
        .roles
        .values()
        .chain(settings.role_fallbacks.values())
        .filter(|binding| binding.provider_id == provider_id)
        .map(|binding| binding.model.as_str())
        .collect();
    // A partial model list must not invalidate manual, edited or bound models.
    tx.execute(
        "DELETE FROM provider_model WHERE provider_id = ?1 AND user_edited = 0",
        [provider_id],
    )?;
    let mut seen = std::collections::HashSet::new();
    retained.retain(|model| pinned.contains(model.id.as_str()));
    for model_id in model_ids
        .iter()
        .map(|id| id.trim())
        .chain(retained.iter().map(|model| model.id.as_str()))
    {
        if model_id.is_empty() || !seen.insert(model_id.to_string()) {
            continue;
        }
        let caps = guess_model_caps(model_id);
        tx.execute(
            "INSERT OR IGNORE INTO provider_model (provider_id, model_id, caps_json, user_edited)
             VALUES (?1, ?2, ?3, 0)",
            params![provider_id, model_id, serde_json::to_string(&caps)?],
        )?;
    }
    let mut models = load_models_for_provider(&tx, provider_id)?;
    let order: HashMap<_, _> = model_ids
        .iter()
        .enumerate()
        .rev()
        .map(|(i, id)| (id.trim(), i))
        .collect();
    models.sort_by_key(|m| order.get(m.id.as_str()).copied().unwrap_or(usize::MAX));
    tx.commit()?;
    Ok(models)
}

pub fn set_model_caps(
    conn: &Connection,
    provider_id: &str,
    model_id: &str,
    caps: &ModelCaps,
) -> AppResult<()> {
    if is_chatgpt(conn, provider_id)? {
        return Err(AppError::invalid_input("ChatGPT model capabilities are managed by the catalog"));
    }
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
    let kind: Option<String> = conn
        .query_row(
            "SELECT kind FROM provider WHERE id = ?1",
            [provider_id],
            |row| row.get(0),
        )
        .optional()?;
    let cost = estimate_usage_cost_cny(
        kind.as_deref(),
        model,
        usage.prompt_tokens,
        usage.completion_tokens,
        now,
    );
    conn.execute(
        "INSERT INTO llm_usage (id, provider_id, model, role, prompt_tokens, completion_tokens, created_at, task_id, task_step_id, provider_kind, estimated_cny)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![
            id,
            provider_id,
            model,
            role.as_str(),
            usage.prompt_tokens as i64,
            usage.completion_tokens as i64,
            now,
            task_id,
            task_step_id,
            kind,
            cost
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

/// Reference FX rate used to convert USD-billed provider pricing tables into CNY estimates.
const USD_TO_CNY: f64 = 7.25;

/// Returns `(input_usd_per_1m, output_usd_per_1m)` for non-DeepSeek model families
/// (OpenAI, Anthropic, Gemini) when recognized by model ID or provider kind.
fn usd_rates_per_1m(provider_kind: Option<&str>, model_lower: &str) -> Option<(f64, f64)> {
    // Anthropic Claude (3.5 / 3.7 / 4 Sonnet, Haiku, Opus)
    if provider_kind == Some("anthropic") || model_lower.contains("claude") {
        return Some(if model_lower.contains("opus") {
            (15.0, 75.0)
        } else if model_lower.contains("haiku") {
            if model_lower.contains("haiku-4") || model_lower.contains("4-5-haiku") {
                (1.0, 5.0)
            } else {
                (0.80, 4.0)
            }
        } else {
            // Sonnet 3.5 / 3.7 / 4 default
            (3.0, 15.0)
        });
    }

    // Google Gemini (1.5 / 2.0 / 2.5 Flash & Pro)
    if provider_kind == Some("gemini") || model_lower.contains("gemini") {
        return Some(if model_lower.contains("2.5-pro") {
            (1.25, 10.0)
        } else if model_lower.contains("2.5-flash-lite") {
            (0.10, 0.40)
        } else if model_lower.contains("2.5-flash") {
            (0.30, 2.50)
        } else if model_lower.contains("2.0-flash-lite") {
            (0.075, 0.30)
        } else if model_lower.contains("2.0-flash") {
            (0.10, 0.40)
        } else if model_lower.contains("1.5-pro") {
            (1.25, 5.0)
        } else if model_lower.contains("pro") {
            (1.25, 10.0)
        } else {
            (0.15, 0.60)
        });
    }

    // OpenAI GPT-4o / GPT-4.1 / o1 / o3 / o4-mini (including OpenAI-compatible gateways/proxies)
    let is_openai_o_series = |prefix: &str| {
        model_lower == prefix
            || model_lower.starts_with(&format!("{prefix}-"))
            || model_lower.contains(&format!("/{prefix}"))
    };

    if model_lower.contains("gpt-4.1-nano") {
        Some((0.10, 0.40))
    } else if model_lower.contains("gpt-4.1-mini") {
        Some((0.40, 1.60))
    } else if model_lower.contains("gpt-4o-mini") {
        Some((0.15, 0.60))
    } else if model_lower.contains("gpt-4o") {
        Some((2.50, 10.0))
    } else if is_openai_o_series("o4-mini")
        || model_lower.contains("o4-mini")
        || is_openai_o_series("o3-mini")
        || model_lower.contains("o3-mini")
        || is_openai_o_series("o1-mini")
        || model_lower.contains("o1-mini")
    {
        Some((1.10, 4.40))
    } else if model_lower.contains("gpt-4.1") || is_openai_o_series("o3") {
        Some((2.0, 8.0))
    } else if is_openai_o_series("o1") {
        Some((15.0, 60.0))
    } else {
        None
    }
}

/// Estimates request cost in CNY across DeepSeek (official peak/off-peak CNY rates) and
/// OpenAI, Anthropic, and Gemini model families (converted from standard USD per-1M-token rates).
pub(crate) fn estimate_usage_cost_cny(
    provider_kind: Option<&str>,
    model: &str,
    prompt_tokens: u64,
    completion_tokens: u64,
    created_at_ms: i64,
) -> f64 {
    // Plan usage is reported by ChatGPT, not charged at per-token API prices here.
    if matches!(provider_kind, Some("local" | "chatgpt")) {
        return 0.0;
    }
    let model_lower = model.to_ascii_lowercase();
    let is_deepseek =
        provider_kind == Some("deepseek") || model_lower.contains("deepseek");
    if is_deepseek {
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

        return ((prompt_tokens as f64) * in_peak + (completion_tokens as f64) * out_peak) * factor
            / 1_000_000.0;
    }

    if let Some((in_usd, out_usd)) = usd_rates_per_1m(provider_kind, &model_lower) {
        let usd = ((prompt_tokens as f64) * in_usd + (completion_tokens as f64) * out_usd)
            / 1_000_000.0;
        return usd * USD_TO_CNY;
    }

    0.0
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
        let mut cost_stmt = conn.prepare(USAGE_COST_QUERY)?;
        for row in cost_stmt.query_map([i64::MIN], usage_cost_from_row)? {
            let (ts, cost) = row?;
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

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MonthlyBudgetStatus {
    pub month_cost_cny: f64,
    pub monthly_budget_cny: Option<f64>,
    pub budget_hard_stop: bool,
    pub utilization_ratio: Option<f64>,
    pub warning: bool,
    pub exceeded: bool,
}

#[derive(Debug, Clone)]
pub struct ResolvedFallbackTarget {
    pub config: ProviderConfig,
    pub model_caps: HashMap<String, ModelCaps>,
    pub model: String,
}

pub fn current_month_start_millis(now_ms: i64) -> i64 {
    let dt = Utc
        .timestamp_millis_opt(now_ms)
        .single()
        .unwrap_or_else(Utc::now);
    Utc.with_ymd_and_hms(dt.year(), dt.month(), 1, 0, 0, 0)
        .single()
        .map(|start| start.timestamp_millis())
        .unwrap_or(0)
}

const USAGE_COST_QUERY: &str = "SELECT created_at, estimated_cny, provider_kind, model,
    COALESCE(prompt_tokens, 0), COALESCE(completion_tokens, 0) FROM llm_usage WHERE created_at >= ?1";

fn usage_cost_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<(i64, f64)> {
    let ts = row.get(0)?;
    let cost = match row.get::<_, Option<f64>>(1)? {
        Some(cost) => cost,
        None => estimate_usage_cost_cny(
            row.get::<_, Option<String>>(2)?.as_deref(),
            &row.get::<_, String>(3)?,
            row.get::<_, i64>(4)?.max(0) as u64,
            row.get::<_, i64>(5)?.max(0) as u64,
            ts,
        ),
    };
    Ok((ts, cost))
}

pub fn get_month_cost_cny(conn: &Connection, month_start_ms: i64) -> AppResult<f64> {
    let mut stmt = conn.prepare(USAGE_COST_QUERY)?;
    let mut total_cny = 0.0_f64;
    for row in stmt.query_map([month_start_ms], usage_cost_from_row)? {
        total_cny += row?.1;
    }
    Ok(total_cny)
}

/// Evaluates current calendar month's `llm_usage` spend against `AppSettings.monthly_budget_cny`.
/// Returns `Err(AppError { code: "budget_exceeded", .. })` when `budget_hard_stop == true` and
/// current month spend meets or exceeds `monthly_budget_cny`; otherwise returns a status summary
/// (with `warning: true` at >= 80% utilization).
pub fn check_monthly_budget(conn: &Connection) -> AppResult<MonthlyBudgetStatus> {
    check_monthly_budget_at(conn, now_millis())
}

pub fn budget_exempt(cfg: &ProviderConfig) -> bool {
    cfg.kind == ProviderKind::Local && is_loopback_base_url(&cfg.base_url)
}

pub fn enforce_request_budget(conn: &Connection) -> AppResult<()> {
    let settings = crate::settings::get_settings(conn)?;
    if settings.budget_hard_stop && settings.monthly_budget_cny.is_some() {
        check_monthly_budget(conn)?;
    }
    Ok(())
}

pub fn check_monthly_budget_at(conn: &Connection, now_ms: i64) -> AppResult<MonthlyBudgetStatus> {
    let settings = crate::settings::get_settings(conn)?;
    let month_start = current_month_start_millis(now_ms);
    let month_cost_cny = get_month_cost_cny(conn, month_start)?;

    let Some(limit) = settings.monthly_budget_cny else {
        return Ok(MonthlyBudgetStatus {
            month_cost_cny,
            monthly_budget_cny: None,
            budget_hard_stop: settings.budget_hard_stop,
            utilization_ratio: None,
            warning: false,
            exceeded: false,
        });
    };

    let utilization_ratio = if limit > 0.0 {
        Some(month_cost_cny / limit)
    } else if month_cost_cny > 0.0 {
        Some(f64::INFINITY)
    } else {
        Some(1.0)
    };
    let exceeded = month_cost_cny >= limit;
    let warning = exceeded || utilization_ratio.is_some_and(|r| r >= 0.8);

    if exceeded && settings.budget_hard_stop {
        return Err(AppError::new(
            "budget_exceeded",
            format!(
                "Monthly LLM budget exceeded (¥{month_cost_cny:.2} / ¥{limit:.2}). Adjust budget limits in Settings > Models to continue."
            ),
        ));
    }

    if warning {
        log::warn!(
            "Monthly LLM budget warning: ¥{month_cost_cny:.2} / ¥{limit:.2} (hard_stop={})",
            settings.budget_hard_stop
        );
    }

    Ok(MonthlyBudgetStatus {
        month_cost_cny,
        monthly_budget_cny: Some(limit),
        budget_hard_stop: settings.budget_hard_stop,
        utilization_ratio,
        warning,
        exceeded,
    })
}

/// Resolves an optional configured fallback provider + model for `role` from `AppSettings.role_fallbacks`.
/// Returns `Ok(None)` if no fallback is configured, if it points to the same `(provider_id, model)`
/// as the primary target, or if the fallback provider is no longer available.
pub fn resolve_role_fallback_target(
    conn: &Connection,
    secrets: &dyn SecretStore,
    role: ModelRole,
    primary_provider_id: &str,
    primary_model: &str,
) -> AppResult<Option<ResolvedFallbackTarget>> {
    let settings = crate::settings::get_settings(conn)?;
    let Some(model_ref) = settings.role_fallbacks.get(role.as_str()) else {
        return Ok(None);
    };
    if is_chatgpt(conn, primary_provider_id)? || is_chatgpt(conn, &model_ref.provider_id)? {
        // Never switch billing paths implicitly when a subscription hits a limit.
        return Ok(None);
    }
    if model_ref.provider_id == primary_provider_id && model_ref.model == primary_model {
        return Ok(None);
    }
    let config = match get_provider_config(conn, secrets, &model_ref.provider_id) {
        Ok(cfg) => cfg,
        Err(err) => {
            log::warn!(
                "Skipping unavailable fallback provider '{}' for role '{}': {}",
                model_ref.provider_id,
                role.as_str(),
                err.message
            );
            return Ok(None);
        }
    };
    let model_caps = load_model_caps_map(conn, &model_ref.provider_id).unwrap_or_default();
    Ok(Some(ResolvedFallbackTarget {
        config,
        model_caps,
        model: model_ref.model.clone(),
    }))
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

        // Neither a partial page nor an empty page may remove manual or bound entries.
        let mut settings = AppSettings::default();
        settings.roles.insert(
            ModelRole::Fast,
            ModelRef {
                provider_id: prov.id.clone(),
                model: "gpt-4o".into(),
            },
        );
        set_settings(&conn, &settings).unwrap();
        let partial = save_fetched_models(&mut conn, &prov.id, &["listed".into()]).unwrap();
        assert_eq!(partial.len(), 3);
        let empty = save_fetched_models(&mut conn, &prov.id, &[]).unwrap();
        assert_eq!(empty.len(), 2);
        assert!(
            empty
                .iter()
                .any(|m| m.id == "deepseek-chat" && m.caps == custom_caps)
        );
        assert!(empty.iter().any(|m| m.id == "gpt-4o"));
    }

    #[test]
    fn provider_write_failure_rolls_back_edits_and_history_retains_local_cost() {
        struct Reject;
        impl SecretStore for Reject {
            fn get(&self, _: &str) -> AppResult<Option<String>> {
                Ok(None)
            }
            fn set(&self, _: &str, _: &str) -> AppResult<()> {
                Err(AppError::keyring("failed"))
            }
            fn delete(&self, _: &str) -> AppResult<()> {
                Ok(())
            }
        }
        let conn = open_memory().unwrap();
        let input = ProviderInput {
            id: None,
            name: "Local".into(),
            kind: ProviderKind::Local,
            base_url: "http://127.0.0.1:11434/v1".into(),
            api_key: Some("fixture".into()),
        };
        let secrets = MemoryStore::new();
        assert!(upsert_provider(&conn, &Reject, input.clone()).is_err());
        assert!(list_providers(&conn, &secrets).unwrap().is_empty());
        let saved = upsert_provider(&conn, &secrets, input.clone()).unwrap();
        let remote = ProviderInput {
            id: Some(saved.id.clone()),
            name: "Remote".into(),
            kind: ProviderKind::Deepseek,
            ..input
        };
        assert!(upsert_provider(&conn, &Reject, remote.clone()).is_err());
        assert_eq!(
            list_providers(&conn, &secrets).unwrap().as_slice(),
            std::slice::from_ref(&saved)
        );
        record_usage(
            &conn,
            &saved.id,
            "deepseek-r1:8b",
            ModelRole::Main,
            &Usage {
                prompt_tokens: 1_000_000,
                completion_tokens: 0,
            },
        )
        .unwrap();
        upsert_provider(&conn, &secrets, remote).unwrap();
        assert_eq!(get_month_cost_cny(&conn, 0).unwrap(), 0.0);
        delete_provider(&conn, &secrets, &saved.id).unwrap();
        assert_eq!(
            get_usage_summary(&conn, Some(0)).unwrap().total_cost_cny,
            0.0
        );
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

    #[test]
    fn multi_provider_cost_estimation_and_context_window_fallbacks() {
        let ts = 352_800_i64 * 1000;

        // OpenAI GPT-4o / GPT-4.1 / o3 / o4-mini
        let gpt4o = estimate_usage_cost_cny(Some("openai_compatible"), "gpt-4o", 1_000_000, 1_000_000, ts);
        assert!((gpt4o - 12.5 * USD_TO_CNY).abs() < 1e-6);

        let gpt4o_mini = estimate_usage_cost_cny(Some("openai_compatible"), "gpt-4o-mini", 1_000_000, 1_000_000, ts);
        assert!((gpt4o_mini - 0.75 * USD_TO_CNY).abs() < 1e-6);

        let gpt41 = estimate_usage_cost_cny(Some("openai_compatible"), "gpt-4.1", 1_000_000, 1_000_000, ts);
        assert!((gpt41 - 10.0 * USD_TO_CNY).abs() < 1e-6);

        let o4_mini = estimate_usage_cost_cny(Some("openai_compatible"), "o4-mini", 1_000_000, 1_000_000, ts);
        assert!((o4_mini - 5.5 * USD_TO_CNY).abs() < 1e-6);

        let o3_mini = estimate_usage_cost_cny(Some("openai_compatible"), "o3-mini", 1_000_000, 1_000_000, ts);
        assert!((o3_mini - 5.5 * USD_TO_CNY).abs() < 1e-6);

        let o3 = estimate_usage_cost_cny(Some("openai_compatible"), "o3", 1_000_000, 1_000_000, ts);
        assert!((o3 - 10.0 * USD_TO_CNY).abs() < 1e-6);

        // Anthropic Sonnet / Haiku / Opus
        let sonnet = estimate_usage_cost_cny(Some("anthropic"), "claude-sonnet-4-20250514", 1_000_000, 1_000_000, ts);
        assert!((sonnet - 18.0 * USD_TO_CNY).abs() < 1e-6);

        let haiku = estimate_usage_cost_cny(Some("anthropic"), "claude-3-5-haiku-20241022", 1_000_000, 1_000_000, ts);
        assert!((haiku - 4.8 * USD_TO_CNY).abs() < 1e-6);

        let opus = estimate_usage_cost_cny(Some("anthropic"), "claude-opus-4-20250514", 1_000_000, 1_000_000, ts);
        assert!((opus - 90.0 * USD_TO_CNY).abs() < 1e-6);

        // Gemini 2.0 Flash / 2.5 Flash / 2.5 Pro
        let g20 = estimate_usage_cost_cny(Some("gemini"), "gemini-2.0-flash", 1_000_000, 1_000_000, ts);
        assert!((g20 - 0.50 * USD_TO_CNY).abs() < 1e-6);

        let g25_flash = estimate_usage_cost_cny(Some("gemini"), "gemini-2.5-flash", 1_000_000, 1_000_000, ts);
        assert!((g25_flash - 2.80 * USD_TO_CNY).abs() < 1e-6);

        let g25_pro = estimate_usage_cost_cny(Some("gemini"), "gemini-2.5-pro", 1_000_000, 1_000_000, ts);
        assert!((g25_pro - 11.25 * USD_TO_CNY).abs() < 1e-6);

        // Unknown local model returns 0.0
        let local = estimate_usage_cost_cny(Some("openai_compatible"), "my-local-model", 1_000_000, 1_000_000, ts);
        assert_eq!(local, 0.0);

        // Context window fallbacks when ModelCaps.context_window is None
        let empty_caps = ModelCaps {
            vision: false,
            json: true,
            tools: false,
            reasoning: false,
            context_window: None,
        };
        assert_eq!(effective_context_window(&empty_caps, "gpt-4o"), 128_000);
        assert_eq!(effective_context_window(&empty_caps, "gpt-4.1-mini"), 1_000_000);
        assert_eq!(effective_context_window(&empty_caps, "o4-mini"), 200_000);
        assert_eq!(effective_context_window(&empty_caps, "claude-3-7-sonnet-20250219"), 200_000);
        assert_eq!(effective_context_window(&empty_caps, "gemini-2.5-flash"), 1_000_000);
        assert_eq!(effective_context_window(&empty_caps, "deepseek-chat"), 64_000);
        assert_eq!(effective_context_window(&empty_caps, "unknown-local"), 32_000);

        // Explicit caps.context_window takes precedence
        let explicit_caps = ModelCaps {
            context_window: Some(16_384),
            ..empty_caps
        };
        assert_eq!(effective_context_window(&explicit_caps, "gpt-4o"), 16_384);
    }

    #[test]
    fn local_keyless_url_validation_dedup_models_keyring_resilience_and_embed_caps_exclusion() {
        struct FlakyKeyring;
        impl SecretStore for FlakyKeyring {
            fn get(&self, _key: &str) -> AppResult<Option<String>> {
                Err(AppError::keyring("dbus secret service locked"))
            }
            fn set(&self, _key: &str, _value: &str) -> AppResult<()> {
                Ok(())
            }
            fn delete(&self, _key: &str) -> AppResult<()> {
                Ok(())
            }
        }

        let mut conn = open_memory().unwrap();
        let secrets = MemoryStore::new();

        // 1. Invalid URLs rejected via url::Url
        for bad in ["ftp://localhost:11434", "http://", "https://bad host/v1", "http://u:p@localhost/v1"] {
            let err = upsert_provider(
                &conn,
                &secrets,
                ProviderInput {
                    id: None,
                    name: "Bad".to_string(),
                    kind: ProviderKind::OpenaiCompatible,
                    base_url: bad.to_string(),
                    api_key: None,
                },
            )
            .unwrap_err();
            assert_eq!(err.code, "invalid_input", "expected invalid_input for {bad}");
        }

        // 2. Local loopback OpenAI-compatible works keyless across localhost, 127.0.0.1, [::1]
        for url in [
            "http://localhost:11434/v1",
            "http://127.0.0.1:1234/v1",
            "http://[::1]:8000/v1",
        ] {
            let p = upsert_provider(
                &conn,
                &secrets,
                ProviderInput {
                    id: None,
                    name: "Local".to_string(),
                    kind: ProviderKind::OpenaiCompatible,
                    base_url: url.to_string(),
                    api_key: None,
                },
            )
            .unwrap();
            let cfg = get_provider_config(&conn, &secrets, &p.id).unwrap();
            assert_eq!(cfg.api_key, "");
        }

        // Non-loopback OpenAI-compatible still requires API key
        let remote = upsert_provider(
            &conn,
            &secrets,
            ProviderInput {
                id: None,
                name: "Remote".to_string(),
                kind: ProviderKind::OpenaiCompatible,
                base_url: "https://api.openai.com/v1".to_string(),
                api_key: None,
            },
        )
        .unwrap();
        assert_eq!(
            get_provider_config(&conn, &secrets, &remote.id)
                .unwrap_err()
                .code,
            "no_api_key"
        );

        // 3. save_fetched_models deduplicates in first-seen order without PK conflict
        let deduped = save_fetched_models(
            &mut conn,
            &remote.id,
            &[
                "gpt-4o".to_string(),
                "deepseek-r1".to_string(),
                "gpt-4o".to_string(),
                "  deepseek-r1  ".to_string(),
            ],
        )
        .unwrap();
        let ids: Vec<&str> = deduped.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, vec!["gpt-4o", "deepseek-r1"]);

        // 4. list_providers batch-loads models and degrades cleanly when keyring fails
        let listed = list_providers(&conn, &FlakyKeyring).unwrap();
        assert_eq!(listed.len(), 4);
        let remote_view = listed.iter().find(|p| p.id == remote.id).unwrap();
        assert!(!remote_view.has_key);
        assert_eq!(remote_view.models.len(), 2);

        // 5. guess_model_caps uses token/prefix boundaries and excludes embed/bge/rerank
        for non_chat in [
            "text-embedding-3-large",
            "nomic-embed-text",
            "BAAI/bge-m3",
            "BAAI/bge-reranker-v2-m3",
            "gemini-embedding-001",
        ] {
            let caps = guess_model_caps(non_chat);
            assert!(!caps.vision && !caps.json && !caps.tools && !caps.reasoning, "{non_chat}");
        }
        let devstral = guess_model_caps("devstral-small-2505");
        assert!(!devstral.vision && !devstral.reasoning);
        let v01 = guess_model_caps("llama-3-8b-v0.1");
        assert!(!v01.reasoning);
        let qwen_vl = guess_model_caps("qwen2.5-vl-72b-instruct");
        assert!(qwen_vl.vision);
    }

    #[test]
    fn monthly_budget_guard_warns_or_blocks_on_hard_stop_and_ignores_prior_month() {
        let conn = open_memory().unwrap();
        let secrets = MemoryStore::new();
        let p = upsert_provider(
            &conn,
            &secrets,
            ProviderInput {
                id: None,
                name: "Anthropic".to_string(),
                kind: ProviderKind::Anthropic,
                base_url: "https://api.anthropic.com".to_string(),
                api_key: Some("sk-ant".to_string()),
            },
        )
        .unwrap();

        // 2026-06-15T12:00:00Z
        let june_mid_ms = Utc
            .with_ymd_and_hms(2026, 6, 15, 12, 0, 0)
            .single()
            .unwrap()
            .timestamp_millis();
        // 2026-05-20T12:00:00Z (previous month)
        let may_ms = Utc
            .with_ymd_and_hms(2026, 5, 20, 12, 0, 0)
            .single()
            .unwrap()
            .timestamp_millis();

        // Large usage in May (~¥130.50) must NOT count toward June budget
        conn.execute(
            "INSERT INTO llm_usage (id, provider_id, model, role, prompt_tokens, completion_tokens, created_at)
             VALUES ('u_may', ?1, 'claude-sonnet-4-20250514', 'main', 1000000, 1000000, ?2)",
            params![&p.id, may_ms],
        )
        .unwrap();
        // Current month (June) usage: 100k input + 100k output on Sonnet = $1.80 = ¥13.05
        conn.execute(
            "INSERT INTO llm_usage (id, provider_id, model, role, prompt_tokens, completion_tokens, created_at)
             VALUES ('u_jun', ?1, 'claude-sonnet-4-20250514', 'main', 100000, 100000, ?2)",
            params![&p.id, june_mid_ms],
        )
        .unwrap();

        // 1. Soft budget of ¥10.00 (hard_stop = false) -> returns Ok with warning & exceeded
        set_settings(
            &conn,
            &AppSettings {
                monthly_budget_cny: Some(10.0),
                budget_hard_stop: false,
                ..AppSettings::default()
            },
        )
        .unwrap();
        let soft = check_monthly_budget_at(&conn, june_mid_ms).unwrap();
        assert!(soft.month_cost_cny > 13.0 && soft.month_cost_cny < 13.5);
        assert!(soft.warning);
        assert!(soft.exceeded);

        // 2. Hard stop enabled with ¥10.00 budget -> returns Err(budget_exceeded)
        set_settings(
            &conn,
            &AppSettings {
                monthly_budget_cny: Some(10.0),
                budget_hard_stop: true,
                ..AppSettings::default()
            },
        )
        .unwrap();
        let err = check_monthly_budget_at(&conn, june_mid_ms).unwrap_err();
        assert_eq!(err.code, "budget_exceeded");
        assert!(err.message.contains("10.00"));

        // 3. Generous budget of ¥100.00 -> May spend ignored, June spend is well under limit
        set_settings(
            &conn,
            &AppSettings {
                monthly_budget_cny: Some(100.0),
                budget_hard_stop: true,
                ..AppSettings::default()
            },
        )
        .unwrap();
        let ok = check_monthly_budget_at(&conn, june_mid_ms).unwrap();
        assert!(!ok.warning);
        assert!(!ok.exceeded);
    }

    #[test]
    fn delete_provider_clears_role_fallbacks_and_resolve_fallback_skips_identical_primary() {
        let conn = open_memory().unwrap();
        let secrets = MemoryStore::new();
        let p1 = upsert_provider(
            &conn,
            &secrets,
            ProviderInput {
                id: None,
                name: "Primary".to_string(),
                kind: ProviderKind::Deepseek,
                base_url: "https://api.deepseek.com".to_string(),
                api_key: Some("sk-1".to_string()),
            },
        )
        .unwrap();
        let p2 = upsert_provider(
            &conn,
            &secrets,
            ProviderInput {
                id: None,
                name: "Backup".to_string(),
                kind: ProviderKind::Anthropic,
                base_url: "https://api.anthropic.com".to_string(),
                api_key: Some("sk-2".to_string()),
            },
        )
        .unwrap();

        let mut fallbacks = HashMap::new();
        fallbacks.insert(
            "main".to_string(),
            ModelRef {
                provider_id: p2.id.clone(),
                model: "claude-sonnet-4-20250514".to_string(),
            },
        );
        set_settings(
            &conn,
            &AppSettings {
                role_fallbacks: fallbacks,
                ..AppSettings::default()
            },
        )
        .unwrap();

        let fb = resolve_role_fallback_target(&conn, &secrets, ModelRole::Main, &p1.id, "deepseek-chat")
            .unwrap()
            .expect("should resolve backup target");
        assert_eq!(fb.config.id, p2.id);
        assert_eq!(fb.model, "claude-sonnet-4-20250514");

        // Identical to primary -> returns None
        assert!(
            resolve_role_fallback_target(
                &conn,
                &secrets,
                ModelRole::Main,
                &p2.id,
                "claude-sonnet-4-20250514"
            )
            .unwrap()
            .is_none()
        );

        // Deleting backup provider cleans role_fallbacks too
        delete_provider(&conn, &secrets, &p2.id).unwrap();
        let reloaded = get_settings(&conn).unwrap();
        assert!(!reloaded.role_fallbacks.contains_key("main"));
    }

    #[test]
    fn local_provider_supports_keyless_lan_optional_token_zero_cost_and_open_weights_caps() {
        let conn = open_memory().unwrap();
        let secrets = MemoryStore::new();

        // Keyless local provider works on both loopback and LAN/Docker endpoints
        for url in [
            "http://127.0.0.1:11434/v1/",
            "http://192.168.1.88:11434/v1",
            "http://host.docker.internal:8000/v1",
        ] {
            let created = upsert_provider(
                &conn,
                &secrets,
                ProviderInput {
                    id: None,
                    name: "Ollama LAN".to_string(),
                    kind: ProviderKind::Local,
                    base_url: url.to_string(),
                    api_key: None,
                },
            )
            .unwrap();
            assert_eq!(created.kind, ProviderKind::Local);
            assert!(!created.has_key);
            let cfg = get_provider_config(&conn, &secrets, &created.id).unwrap();
            assert_eq!(cfg.kind, ProviderKind::Local);
            assert_eq!(cfg.api_key, "");
        }

        // Optional Bearer token is preserved when supplied for auth-protected local vLLM/llama.cpp
        let authed_local = upsert_provider(
            &conn,
            &secrets,
            ProviderInput {
                id: None,
                name: "vLLM Local".to_string(),
                kind: ProviderKind::Local,
                base_url: "http://127.0.0.1:8000/v1".to_string(),
                api_key: Some("local-vllm-token".to_string()),
            },
        )
        .unwrap();
        assert!(authed_local.has_key);
        let authed_cfg = get_provider_config(&conn, &secrets, &authed_local.id).unwrap();
        assert_eq!(authed_cfg.api_key, "local-vllm-token");

        // Local models always estimate ¥0.00 cost even if model name contains "deepseek" or "qwen"
        let ts = 352_800_i64 * 1000;
        assert_eq!(
            estimate_usage_cost_cny(Some("local"), "deepseek-r1:14b", 2_000_000, 2_000_000, ts),
            0.0
        );
        record_usage(
            &conn,
            &authed_local.id,
            "deepseek-r1:32b",
            ModelRole::Reasoner,
            &Usage {
                prompt_tokens: 500_000,
                completion_tokens: 500_000,
            },
        )
        .unwrap();
        let summary = get_usage_summary(&conn, Some(0)).unwrap();
        assert_eq!(summary.total_cost_cny, 0.0);

        // Open-weights local model capability & context window guessing
        let gemma3 = guess_model_caps("gemma3:12b");
        assert!(gemma3.vision);
        assert_eq!(gemma3.context_window, Some(128_000));

        let phi_r = guess_model_caps("phi4-reasoning:14b");
        assert!(phi_r.reasoning);

        let llama33 = guess_model_caps("llama3.3:70b");
        assert_eq!(llama33.context_window, Some(128_000));
    }
}
