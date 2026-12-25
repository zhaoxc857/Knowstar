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
