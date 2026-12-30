//! Sign in with ChatGPT for locally hosted open-source clients.
//! https://developers.openai.com/siwc/token-sharing-open-source
mod oidc;
mod storage;

use serde::Serialize;
use std::sync::Mutex;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::db::now_millis;
use crate::error::{AppError, AppResult};
use crate::providers::{self, ProviderView};
use crate::secrets::SecretStore;
use crate::state::AppState;

pub(crate) const BASE_URL: &str = "https://api.openai.com/v1";
const REFRESH_MARGIN_MS: i64 = 60_000;

// The desktop uses Tauri's single-instance plugin. Serialize credential rotation
// across all callers (including simultaneous task and tutor requests). Never
// hold a database guard across a network or browser operation.
static SESSION_WRITER: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static PENDING: Mutex<Option<CancellationToken>> = Mutex::new(None);

#[derive(Serialize, Debug, Clone, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct AccountView {
    email: Option<String>,
    pub connected: bool,
    pub plan_enabled: bool,
}

pub(crate) fn reserved(id: &str) -> bool {
    // Protect the vault namespace even for restored workspace provider IDs.
    id.to_ascii_lowercase().starts_with("siwc.")
}

fn reconnect() -> AppError {
    AppError::new("chatgpt_reconnect", "Reconnect the ChatGPT account")
}

fn denied() -> AppError {
    AppError::new("chatgpt_permission", "ChatGPT plan permission is required")
}

fn busy() -> AppError {
    AppError::new("chatgpt_busy", "An account action is in progress")
}

fn missing() -> AppError {
    AppError::new(
        "chatgpt_registration_missing",
        "Registration is absent on this device",
    )
}

pub(crate) fn account_view(store: &dyn SecretStore, id: &str) -> AccountView {
    let Ok(Some(account)) = storage::read(store, id) else {
        return AccountView::default();
    };
    AccountView {
        email: account.email,
        connected: account.session.is_some(),
        plan_enabled: account.session.is_some_and(|s| s.plan_enabled),
    }
}

pub(crate) fn require_authorization(store: &dyn SecretStore, id: &str) -> AppResult<()> {
    let account = storage::read(store, id)?.ok_or_else(missing)?;
    if !account.session.ok_or_else(reconnect)?.plan_enabled {
        return Err(denied());
    }
    Ok(())
}

async fn token(store: &dyn SecretStore, id: &str, rejected: Option<&str>) -> AppResult<String> {
    let _guard = SESSION_WRITER.lock().await;
    let profile = storage::read(store, id)?.ok_or_else(missing)?;
    let session = profile.session.as_ref().ok_or_else(reconnect)?;
    if !session.plan_enabled {
        return Err(denied());
    }
    let tokens = session.tokens(store)?;
    if session.expires_at_ms > now_millis() + REFRESH_MARGIN_MS
        && rejected != Some(tokens.access.as_str())
    {
        return Ok(tokens.access);
    }
    let Some(refresh) = tokens.refresh.as_deref() else {
        if session.expires_at_ms > now_millis() && rejected.is_none() {
            return Ok(tokens.access);
        }
        storage::clear(store, id, profile, false)?;
        return Err(reconnect());
    };
    let grant = match oidc::refresh(&profile.client_id, refresh, &profile.subject).await {
        Ok(grant) => grant,
        Err(err) => {
            if err.code == "chatgpt_reconnect" {
                storage::clear(store, id, profile, false)?;
            }
            return Err(err);
        }
    };
    let result = if grant.plan_enabled {
        Ok(grant.access_token.clone())
    } else {
        Err(denied())
    };
    storage::save(store, id, Some(&profile), grant)?;
    result
}

pub(crate) async fn access_token(store: &dyn SecretStore, id: &str) -> AppResult<String> {
    token(store, id, None).await
}

pub(crate) async fn refresh_after_401(
    store: &dyn SecretStore,
    id: &str,
    rejected: &str,
) -> AppResult<String> {
    token(store, id, Some(rejected)).await
}

struct AccountAction;

impl AccountAction {
    fn begin() -> AppResult<(Self, CancellationToken)> {
        let mut pending = PENDING.lock().map_err(|_| busy())?;
        if pending.is_some() {
            return Err(busy());
        }
        let token = CancellationToken::new();
        *pending = Some(token.clone());
        Ok((Self, token))
    }
}

impl Drop for AccountAction {
    fn drop(&mut self) {
        if let Ok(mut pending) = PENDING.lock() {
            *pending = None;
        }
    }
}

pub(crate) fn cancel() -> AppResult<()> {
    if let Some(token) = PENDING.lock().map_err(|_| busy())?.as_ref() {
        token.cancel();
    }
    Ok(())
}

pub(crate) async fn sign_in(
    app: &tauri::AppHandle,
    state: &AppState,
    existing: Option<String>,
) -> AppResult<ProviderView> {
    let (_action, cancel) = AccountAction::begin()?;
    let store = state.secrets.as_ref();
    let host = storage::host(store)?;
    let previous = if let Some(id) = existing.as_deref() {
        providers::require_chatgpt(&*state.db_read()?, id)?;
        Some(storage::read(store, id)?.ok_or_else(missing)?)
    } else {
        None
    };
    let consent = previous
        .as_ref()
        .and_then(|p| p.session.as_ref())
        .is_some_and(|s| !s.plan_enabled);
    let grant = oidc::sign_in(
        app,
        &host,
        previous.as_ref().map(|p| p.client_id.as_str()),
        consent,
        cancel.clone(),
    )
    .await?;
    let id = existing
        .clone()
        .unwrap_or_else(|| Uuid::new_v4().to_string());
    let enabled = grant.plan_enabled;
    {
        let _guard = SESSION_WRITER.lock().await;
        if cancel.is_cancelled() {
            return Err(AppError::new("chatgpt_cancelled", "Login cancelled"));
        }
        let latest = storage::read(store, &id)?;
        if existing.is_some() && latest.is_none() {
            return Err(missing());
        }
        let conn = state
            .db
            .lock()
            .map_err(|_| AppError::db("DB lock poisoned"))?;
        let tx = conn.unchecked_transaction()?;
        if existing.is_some() {
            providers::require_chatgpt(&tx, &id)?;
            tx.execute("DELETE FROM provider_model WHERE provider_id = ?1", [&id])?;
        } else {
            // Use an opaque label so exports contain neither identities nor OAuth data.
            let label = format!("ChatGPT · {}", &id[..8]);
            tx.execute(
                "INSERT INTO provider(id, name, kind, base_url, created_at, updated_at)
                 VALUES (?1, ?2, 'chatgpt', ?3, ?4, ?4)",
                rusqlite::params![id, label, BASE_URL, now_millis()],
            )?;
        }
        storage::save(store, &id, latest.as_ref(), grant)?;
        if let Err(err) = tx.commit() {
            if existing.is_none()
                && let Some(account) = storage::read(store, &id)?
            {
                storage::clear(store, &id, account, true)?;
            }
            return Err(err.into());
        }
    }
    if enabled {
        // A failed catalog request must not discard a verified registration.
        // The settings screen offers a separate catalog refresh.
        tokio::select! {
            _ = cancel.cancelled() => {},
            _ = fetch_catalog(state, &id) => {},
        }
    }
    let conn = state.db_read()?;
    providers::get_provider_view(&conn, store, &id)
}

pub(crate) async fn fetch_catalog(
    state: &AppState,
    id: &str,
) -> AppResult<Vec<crate::llm::ModelInfo>> {
    let cfg = {
        let conn = state.db_read()?;
        providers::require_chatgpt(&conn, id)?;
        providers::get_provider_config(&conn, state.secrets.as_ref(), id)?
    };
    let models = state
        .llm
        .provider_for(&cfg, Default::default())
        .list_models()
        .await?;
    let _guard = SESSION_WRITER.lock().await;
    require_authorization(state.secrets.as_ref(), id)?;
    let mut conn = state
        .db
        .lock()
        .map_err(|_| AppError::db("DB lock poisoned"))?;
    providers::save_chatgpt_catalog(&mut conn, id, &models)?;
    Ok(models)
}

pub(crate) async fn disconnect(state: &AppState, id: &str, forget: bool) -> AppResult<()> {
    let (_action, _) = AccountAction::begin()?;
    let _guard = SESSION_WRITER.lock().await;
    {
        let conn = state.db_read()?;
        providers::require_chatgpt(&conn, id)?;
    }
    let store = state.secrets.as_ref();
    let mut unconfirmed = false;
    if let Some(account) = storage::read(store, id)? {
        if let Some(session) = account.session.as_ref() {
            unconfirmed = match session.tokens(store) {
                Ok(tokens) => match tokens.refresh {
                    Some(refresh) => oidc::revoke(&account.client_id, &refresh).await.is_err(),
                    None => false,
                },
                Err(_) => true,
            };
        }
        storage::clear(store, id, account, forget)?;
    }
    if forget {
        let conn = state
            .db
            .lock()
            .map_err(|_| AppError::db("DB lock poisoned"))?;
        providers::delete_provider(&conn, store, id)?;
    }
    if unconfirmed {
        return Err(AppError::new(
            "chatgpt_revoke_unconfirmed",
            "Local sign-out succeeded. Check ChatGPT login connections.",
        ));
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests;
