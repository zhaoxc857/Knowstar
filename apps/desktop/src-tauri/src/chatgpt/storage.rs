//! Only account labels and model catalogs belong in the workspace. OAuth
//! identity and credentials live in the OS vault, outside workspace backups.
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{oidc::Grant, reconnect};
use crate::error::{AppError, AppResult};
use crate::secrets::SecretStore;

const HOST_KEY: &str = "siwc.host.v1";
const MAX_PARTS: usize = 128;
// Windows Credential Manager has a small per-credential size limit. Keep
// each encoded part below it even when stored as UTF-16.
const PART_BYTES: usize = 900;

#[derive(Deserialize, Serialize)]
pub(super) struct Account {
    pub client_id: String,
    pub subject: String,
    pub email: Option<String>,
    pub session: Option<Session>,
}

#[derive(Deserialize, Serialize)]
pub(super) struct Session {
    generation: Uuid,
    count: usize,
    pub expires_at_ms: i64,
    pub plan_enabled: bool,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Tokens {
    pub access: String,
    pub refresh: Option<String>,
}

fn vault_error() -> AppError {
    AppError::new(
        "chatgpt_storage",
        "Cannot access the ChatGPT entry in the system credential store",
    )
}

pub(super) fn host(store: &dyn SecretStore) -> AppResult<String> {
    if let Some(value) = store.get(HOST_KEY)? {
        let id = Uuid::parse_str(&value).map_err(|_| vault_error())?;
        return Ok(id.urn().to_string());
    }
    let id = Uuid::new_v4().urn().to_string();
    store.set(HOST_KEY, &id)?;
    Ok(id)
}

fn entry(id: &str) -> String {
    format!("siwc.profile.{id}")
}

fn write(store: &dyn SecretStore, id: &str, account: &Account) -> AppResult<()> {
    let data = serde_json::to_string(account).map_err(|_| vault_error())?;
    store.set(&entry(id), &data)
}

pub(super) fn read(store: &dyn SecretStore, id: &str) -> AppResult<Option<Account>> {
    store
        .get(&entry(id))?
        .map(|raw| serde_json::from_str(&raw).map_err(|_| vault_error()))
        .transpose()
}

impl Session {
    fn part(&self, index: usize) -> String {
        format!("siwc.tokens.{}.{index}", self.generation)
    }

    fn clear(&self, store: &dyn SecretStore) -> AppResult<()> {
        let mut failed = false;
        for i in 0..self.count.min(MAX_PARTS) {
            failed |= store.delete(&self.part(i)).is_err();
        }
        if failed { Err(vault_error()) } else { Ok(()) }
    }

    pub fn tokens(&self, store: &dyn SecretStore) -> AppResult<Tokens> {
        if !(1..=MAX_PARTS).contains(&self.count) {
            return Err(vault_error());
        }
        let mut buf = Vec::new();
        for i in 0..self.count {
            let part = store.get(&self.part(i))?.ok_or_else(reconnect)?;
            STANDARD
                .decode_vec(part, &mut buf)
                .map_err(|_| vault_error())?;
        }
        serde_json::from_slice(&buf).map_err(|_| vault_error())
    }
}

pub(super) fn save(
    store: &dyn SecretStore,
    id: &str,
    previous: Option<&Account>,
    grant: Grant,
) -> AppResult<()> {
    if let Some(old) = previous
        && (old.subject != grant.subject || old.client_id != grant.client_id)
    {
        return Err(AppError::new(
            "chatgpt_account_mismatch",
            "Choose the original account or add another account",
        ));
    }
    let data = serde_json::to_vec(&Tokens {
        access: grant.access_token,
        refresh: grant.refresh_token,
    })
    .map_err(|_| vault_error())?;
    let mut next = Session {
        generation: Uuid::new_v4(),
        count: data.len().div_ceil(PART_BYTES),
        expires_at_ms: grant.expires_at_ms,
        plan_enabled: grant.plan_enabled,
    };
    if next.count > MAX_PARTS {
        return Err(vault_error());
    }
    // Stage a complete replacement first. A failed write leaves the previous
    // generation readable. The one profile entry is the commit point.
    for (i, bytes) in data.chunks(PART_BYTES).enumerate() {
        if let Err(err) = store.set(&next.part(i), &STANDARD.encode(bytes)) {
            next.count = i;
            let _ = next.clear(store);
            return Err(err);
        }
    }
    let profile = Account {
        client_id: grant.client_id,
        subject: grant.subject,
        email: grant
            .email
            .or_else(|| previous.and_then(|p| p.email.clone())),
        session: Some(next),
    };
    if let Err(err) = write(store, id, &profile) {
        if let Some(staged) = profile.session {
            let _ = staged.clear(store);
        }
        return Err(err);
    }
    if let Some(old) = previous.and_then(|p| p.session.as_ref())
        && old.clear(store).is_err()
    {
        log::warn!("Could not retire a previous ChatGPT credential generation");
    }
    Ok(())
}

pub(super) fn clear(
    store: &dyn SecretStore,
    id: &str,
    mut profile: Account,
    forget: bool,
) -> AppResult<()> {
    let old = profile.session.take();
    if forget {
        store.delete(&entry(id))?;
    } else {
        write(store, id, &profile)?;
    }
    if let Some(old) = old {
        old.clear(store)?;
    }
    Ok(())
}
