use super::*;
use crate::db::open_memory;
use crate::llm::{ModelCaps, ModelInfo};
use crate::providers::{ProviderInput, ProviderKind};
use crate::secrets::MemoryStore;

fn grant(enabled: bool) -> oidc::Grant {
    oidc::Grant {
        client_id: "oaiapp_example".into(),
        subject: "test-user".into(),
        email: Some("test@example.invalid".into()),
        access_token: "fictional-access".repeat(300),
        refresh_token: Some("fictional-refresh".into()),
        expires_at_ms: now_millis() + 3_600_000,
        plan_enabled: enabled,
    }
}

pub(crate) fn register_test_plan(db: &mut rusqlite::Connection, store: &MemoryStore) {
    storage::save(store, "p", None, grant(true)).unwrap();
    db.execute("INSERT INTO provider (id,name,kind,base_url,created_at,updated_at)
        VALUES ('p','ChatGPT','chatgpt','https://example.invalid',1,1)", []).unwrap();
    providers::save_chatgpt_catalog(db, "p", &[ModelInfo {
        id: "example".into(),
        display_name: Some("Example".into()),
        caps: ModelCaps {
            context_window: Some(32_768),
            ..providers::guess_model_caps("example")
        },
    }]).unwrap();
}

#[tokio::test]
async fn credentials_are_separate_from_the_workspace_and_require_plan_consent() {
    let store = MemoryStore::new();
    let host = storage::host(&store).unwrap();
    assert_eq!(host, storage::host(&store).unwrap());
    assert!(host.starts_with("urn:uuid:"));
    storage::save(&store, "p", None, grant(false)).unwrap();
    let view = account_view(&store, "p");
    assert!(view.connected && !view.plan_enabled);
    assert_eq!(
        access_token(&store, "p").await.unwrap_err().code,
        "chatgpt_permission"
    );
    let old = storage::read(&store, "p").unwrap().unwrap();
    let mut other = grant(true);
    other.subject = "another-user".into();
    assert_eq!(
        storage::save(&store, "p", Some(&old), other)
            .unwrap_err()
            .code,
        "chatgpt_account_mismatch"
    );
    assert!(!account_view(&store, "p").plan_enabled);
    storage::save(&store, "p", Some(&old), grant(true)).unwrap();
    assert!(old.session.unwrap().tokens(&store).is_err());
    let access = access_token(&store, "p").await.unwrap();
    assert_eq!(access, grant(true).access_token);
    assert_eq!(
        refresh_after_401(&store, "p", "superseded").await.unwrap(),
        access
    );
    let account = storage::read(&store, "p").unwrap().unwrap();
    storage::clear(&store, "p", account, false).unwrap();
    assert!(!account_view(&store, "p").connected);
    assert_eq!(
        storage::read(&store, "p").unwrap().unwrap().client_id,
        "oaiapp_example"
    );
    assert_eq!(
        access_token(&store, "p").await.unwrap_err().code,
        "chatgpt_reconnect"
    );
}

#[test]
fn chatgpt_catalog_has_stable_labels_and_no_static_key_or_manual_override() {
    let mut db = open_memory().unwrap();
    let store = MemoryStore::new();
    storage::save(&store, "p", None, grant(true)).unwrap();
    db.execute("INSERT INTO provider (id, name, kind, base_url, created_at, updated_at) VALUES ('p','ChatGPT','chatgpt','https://example.invalid',1,1)", []).unwrap();
    let config = providers::get_provider_config(&db, &store, "p").unwrap();
    assert_eq!(config.base_url, BASE_URL);
    assert!(config.api_key.is_empty());
    let manual = ProviderInput {
        id: Some("p".into()),
        name: "API".into(),
        kind: ProviderKind::OpenaiCompatible,
        base_url: "https://example.invalid".into(),
        api_key: Some("fake".into()),
    };
    assert!(providers::upsert_provider(&db, &store, manual).is_err());
    let model = ModelInfo {
        id: "example".into(),
        display_name: Some("Example".into()),
        caps: ModelCaps {
            vision: true,
            tools: true,
            ..providers::guess_model_caps("example")
        },
    };
    providers::save_chatgpt_catalog(&mut db, "p", std::slice::from_ref(&model)).unwrap();
    let view = providers::list_providers(&db, &store).unwrap().remove(0);
    assert!(view.has_key);
    assert_eq!(view.models, vec![model.clone()]);
    let rendered = serde_json::to_string(&view).unwrap();
    for field in ["fictional-", "oaiapp_", "test-user", "refresh_token"] {
        assert!(!rendered.contains(field));
    }
    assert!(providers::set_model_caps(&db, "p", "other", &model.caps).is_err());
    providers::save_chatgpt_catalog(&mut db, "p", &[]).unwrap();
    assert!(
        providers::get_provider_view(&db, &store, "p")
            .unwrap()
            .models
            .is_empty()
    );
    assert_eq!(
        providers::estimate_usage_cost_cny(Some("chatgpt"), "gpt", 1000, 500, now_millis()),
        0.0
    );
}

#[test]
fn vault_failure_during_rotation_preserves_the_previous_set() {
    struct FailCommit<'a>(&'a MemoryStore);
    impl SecretStore for FailCommit<'_> {
        fn get(&self, key: &str) -> AppResult<Option<String>> {
            self.0.get(key)
        }
        fn set(&self, key: &str, value: &str) -> AppResult<()> {
            if key.starts_with("siwc.profile.") {
                return Err(AppError::unknown("write failed"));
            }
            self.0.set(key, value)
        }
        fn delete(&self, key: &str) -> AppResult<()> {
            self.0.delete(key)
        }
    }
    let store = MemoryStore::new();
    storage::save(&store, "p", None, grant(true)).unwrap();
    let old = storage::read(&store, "p").unwrap().unwrap();
    let mut next = grant(true);
    next.access_token = "replacement".into();
    assert!(storage::save(&FailCommit(&store), "p", Some(&old), next).is_err());
    let session = storage::read(&store, "p")
        .unwrap()
        .unwrap()
        .session
        .unwrap();
    assert_eq!(
        session.tokens(&store).unwrap().access,
        grant(true).access_token
    );
}

#[test]
fn synthetic_credential_marker_never_leaks_across_backup_diagnostics_errors_or_provider_views() {
    use std::io::{Cursor, Read};
    use tempfile::tempdir;
    use zip::ZipArchive;

    const SYNTH_MARKER: &str = "ks_synth_cred_marker_01928374";

    let workspace = tempdir().unwrap();
    let db_path = workspace.path().join("knowstar.db");
    let mut db = crate::db::open_db(&db_path).unwrap();
    let store = MemoryStore::new();

    let provider_id = "2f8a4c91-0000-4000-8000-000000000001";
    let opaque_label = format!("ChatGPT · {}", &provider_id[..8]);
    let now = now_millis();
    db.execute(
        "INSERT INTO provider (id, name, kind, base_url, created_at, updated_at)
         VALUES (?1, ?2, 'chatgpt', ?3, ?4, ?4)",
        rusqlite::params![provider_id, opaque_label, BASE_URL, now],
    )
    .unwrap();

    let synth_grant = oidc::Grant {
        client_id: format!("oaiapp_{SYNTH_MARKER}"),
        subject: format!("sub_{SYNTH_MARKER}"),
        email: Some("learner@example.invalid".into()),
        access_token: format!("at_{SYNTH_MARKER}_jwt_payload"),
        refresh_token: Some(format!("rt_{SYNTH_MARKER}_rotating")),
        expires_at_ms: now + 3_600_000,
        plan_enabled: true,
    };
    storage::save(&store, provider_id, None, synth_grant).unwrap();

    let model = ModelInfo {
        id: "gpt-5".into(),
        display_name: Some("GPT-5".into()),
        caps: ModelCaps {
            vision: true,
            tools: true,
            ..providers::guess_model_caps("gpt-5")
        },
    };
    providers::save_chatgpt_catalog(&mut db, provider_id, std::slice::from_ref(&model)).unwrap();

    // (iv) providers::list_providers ProviderView JSON must never contain SYNTH_MARKER
    let provider_views = providers::list_providers(&db, &store).unwrap();
    assert_eq!(provider_views.len(), 1);
    let provider_views_json = serde_json::to_string(&provider_views).unwrap();
    assert!(
        !provider_views_json.contains(SYNTH_MARKER),
        "ProviderView JSON leaked synthetic credential marker: {provider_views_json}"
    );

    // (i) Workspace .ksbackup encrypted & decrypted ZIP (manifest.json + raw knowstar.db bytes)
    let passphrase = "unit-test-backup-passphrase";
    let (plain_zip, manifest) =
        crate::backup::snapshot::build_workspace_snapshot_zip(&db, workspace.path(), "0.6.1", false)
            .unwrap();
    assert!(
        !serde_json::to_string(&manifest).unwrap().contains(SYNTH_MARKER),
        "BackupManifest leaked synthetic credential marker"
    );
    let encrypted_ksbackup = crate::backup::crypto::encrypt_bytes(&plain_zip, passphrase).unwrap();
    let (_, decrypted_zip) =
        crate::backup::crypto::decrypt_bytes(&encrypted_ksbackup, passphrase).unwrap();

    let mut archive = ZipArchive::new(Cursor::new(decrypted_zip)).unwrap();
    let mut saw_manifest = false;
    let mut saw_db = false;
    for idx in 0..archive.len() {
        let mut entry = archive.by_index(idx).unwrap();
        let name = entry.name().unwrap().into_owned();
        let mut raw = Vec::new();
        entry.read_to_end(&mut raw).unwrap();
        if name == "manifest.json" {
            saw_manifest = true;
        } else if name == "knowstar.db" {
            saw_db = true;
        }
        assert!(
            !raw.windows(SYNTH_MARKER.len())
                .any(|w| w == SYNTH_MARKER.as_bytes()),
            "Decrypted .ksbackup entry '{name}' leaked raw synthetic credential marker bytes"
        );
    }
    assert!(saw_manifest && saw_db, ".ksbackup must contain manifest.json and knowstar.db");

    // (iii) OIDC & Responses API AppError messages must strip server bodies/credentials
    let oidc_err_body = serde_json::json!({
        "error": "invalid_grant",
        "error_description": format!("refresh token {SYNTH_MARKER} was revoked"),
        "access_token": SYNTH_MARKER,
        "refresh_token": SYNTH_MARKER,
        "id_token": SYNTH_MARKER,
        "client_secret": SYNTH_MARKER,
        "code_verifier": SYNTH_MARKER,
    });
    let oidc_err = oidc::token_error(&oidc_err_body);
    assert_eq!(oidc_err.code, "chatgpt_reconnect");
    assert!(
        !oidc_err.message.contains(SYNTH_MARKER) && !oidc_err.to_string().contains(SYNTH_MARKER),
        "OIDC token_error leaked synthetic credential marker: {oidc_err}"
    );

    let responses_err_body = serde_json::json!({
        "error": {
            "code": "invalid_token",
            "message": format!("Bearer {SYNTH_MARKER} rejected by gateway"),
            "param": format!("Header_{SYNTH_MARKER}"),
        },
        "detail": format!("upstream secret {SYNTH_MARKER}"),
    });
    let responses_err = crate::llm::chatgpt::api_error(
        reqwest::StatusCode::UNAUTHORIZED,
        &responses_err_body,
        Some("req_clean_001"),
    );
    assert_eq!(responses_err.code, "chatgpt_reconnect");
    assert!(
        !responses_err.message.contains(SYNTH_MARKER)
            && !responses_err.to_string().contains(SYNTH_MARKER),
        "Responses api_error leaked synthetic credential marker: {responses_err}"
    );

    // (ii) diagnostics::redact_sensitive_text & DiagnosticsProviderSummary JSON
    let diag_summaries = crate::diagnostics::summarize_providers_for_diagnostics(provider_views);
    let diag_summaries_json = serde_json::to_string(&diag_summaries).unwrap();
    assert!(
        !diag_summaries_json.contains(SYNTH_MARKER),
        "DiagnosticsProviderSummary JSON leaked synthetic credential marker: {diag_summaries_json}"
    );

    let simulated_diag_log = format!(
        concat!(
            "oauth exchange access_token={m} access-token={m} ",
            "refresh_token=\"{m}\" \"refresh-token\":\"{m}\" ",
            "\"id_token\":\"{m}\" id-token={m} ",
            "client_secret={m} \"client-secret\":\"{m}\" ",
            "code_verifier={m} Authorization: Bearer {m}"
        ),
        m = SYNTH_MARKER
    );
    let redacted_log = crate::diagnostics::redact_sensitive_text(&simulated_diag_log);
    assert!(
        !redacted_log.contains(SYNTH_MARKER),
        "diagnostics::redact_sensitive_text leaked synthetic credential marker: {redacted_log}"
    );
}
