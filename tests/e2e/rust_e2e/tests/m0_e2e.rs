use std::collections::HashMap;
use std::time::Duration;

use knowstar_lib::db::{open_db, run_migrations};
use knowstar_lib::llm::{ChatEvent, ChatMessage, ChatRole, ModelCaps, Usage, openai_compat};
use knowstar_lib::providers::{
    ProviderInput, ProviderKind, delete_provider, list_providers, save_fetched_models,
    set_model_caps, upsert_provider,
};
use knowstar_lib::secrets::{MemoryStore, SecretStore};
use knowstar_lib::settings::{
    AppSettings, ModelRef, ModelRole, Theme, get_settings, set_settings,
};
use knowstar_lib::sidecar::SidecarManager;
use reqwest::Client;
use tempfile::tempdir;
use tokio::io::AsyncWriteExt;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[test]
fn t1_m0_06_sqlite_wal_fk_and_idempotent_migrations() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("nested").join("knowstar_e2e.db");

    let mut conn = open_db(&db_path).expect("open_db should create parent dirs and migrate");
    let journal: String = conn
        .query_row("PRAGMA journal_mode;", [], |r| r.get(0))
        .unwrap();
    assert_eq!(journal.to_ascii_lowercase(), "wal");

    let fk: i32 = conn
        .query_row("PRAGMA foreign_keys;", [], |r| r.get(0))
        .unwrap();
    assert_eq!(fk, 1);

    let version: i32 = conn
        .query_row("PRAGMA user_version;", [], |r| r.get(0))
        .unwrap();
    assert!(version >= 1);

    for table in ["kv", "provider", "provider_model", "llm_usage"] {
        let count: i32 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
                [table],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 1, "missing table {table}");
    }

    run_migrations(&mut conn).expect("re-running migrations must be idempotent");
    let version_after: i32 = conn
        .query_row("PRAGMA user_version;", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version_after, version);
}

#[test]
fn t1_m0_07_memory_secret_store_crud_and_idempotent_delete() {
    let store = MemoryStore::new();
    assert_eq!(store.get("prov-a").unwrap(), None);
    store.set("prov-a", "sk-secret-123").unwrap();
    assert_eq!(store.get("prov-a").unwrap().as_deref(), Some("sk-secret-123"));
    store.delete("prov-a").unwrap();
    assert_eq!(store.get("prov-a").unwrap(), None);
    store.delete("prov-a").unwrap();
}

#[test]
fn t1_m0_09_settings_and_provider_caps_and_delete_cascade() {
    let dir = tempdir().unwrap();
    let mut conn = open_db(&dir.path().join("settings.db")).unwrap();
    let secrets = MemoryStore::new();

    // Invalid language rejected
    let bad = AppSettings {
        ui_lang: "fr-FR".to_string(),
        ..AppSettings::default()
    };
    assert_eq!(set_settings(&conn, &bad).unwrap_err().code, "invalid_input");

    // Provider validation boundaries (T2-M0-04)
    assert_eq!(
        upsert_provider(
            &conn,
            &secrets,
            ProviderInput {
                id: None,
                name: "   ".to_string(),
                kind: ProviderKind::Deepseek,
                base_url: "https://api.deepseek.com".to_string(),
                api_key: None,
            }
        )
        .unwrap_err()
        .code,
        "invalid_input"
    );
    assert_eq!(
        upsert_provider(
            &conn,
            &secrets,
            ProviderInput {
                id: None,
                name: "Bad URL".to_string(),
                kind: ProviderKind::OpenaiCompatible,
                base_url: "ftp://invalid.local".to_string(),
                api_key: None,
            }
        )
        .unwrap_err()
        .code,
        "invalid_input"
    );

    let p = upsert_provider(
        &conn,
        &secrets,
        ProviderInput {
            id: None,
            name: "DeepSeek".to_string(),
            kind: ProviderKind::Deepseek,
            base_url: "https://api.deepseek.com/".to_string(),
            api_key: Some("sk-initial".to_string()),
        },
    )
    .unwrap();
    assert!(p.has_key);

    // Blank apiKey preserves existing key
    let p_updated = upsert_provider(
        &conn,
        &secrets,
        ProviderInput {
            id: Some(p.id.clone()),
            name: "DeepSeek Main".to_string(),
            kind: ProviderKind::Deepseek,
            base_url: "https://api.deepseek.com".to_string(),
            api_key: Some("   ".to_string()),
        },
    )
    .unwrap();
    assert!(p_updated.has_key);
    assert_eq!(secrets.get(&p.id).unwrap().as_deref(), Some("sk-initial"));

    save_fetched_models(
        &mut conn,
        &p.id,
        &["deepseek-chat".to_string(), "deepseek-reasoner".to_string()],
    )
    .unwrap();

    let custom = ModelCaps {
        vision: true,
        json: false,
        tools: true,
        reasoning: true,
        context_window: Some(64_000),
    };
    set_model_caps(&conn, &p.id, "deepseek-chat", &custom).unwrap();

    let refetched = save_fetched_models(
        &mut conn,
        &p.id,
        &["deepseek-chat".to_string(), "gpt-4o-mini".to_string()],
    )
    .unwrap();
    assert_eq!(refetched[0].caps, custom);

    let mut roles = HashMap::new();
    roles.insert(
        ModelRole::Main,
        ModelRef {
            provider_id: p.id.clone(),
            model: "deepseek-chat".to_string(),
        },
    );
    set_settings(
        &conn,
        &AppSettings {
            ui_lang: "en-US".to_string(),
            output_lang: Some("zh-CN".to_string()),
            theme: Theme::Dark,
            roles,
            pandoc_path: None,
            typst_path: None,
            onboarding_completed: false,
            ..AppSettings::default()
        },
    )
    .unwrap();
    let loaded = get_settings(&conn).unwrap();
    assert_eq!(loaded.ui_lang, "en-US");
    assert_eq!(loaded.theme, Theme::Dark);
    assert!(loaded.roles.contains_key(&ModelRole::Main));

    delete_provider(&conn, &secrets, &p.id).unwrap();
    assert!(list_providers(&conn, &secrets).unwrap().is_empty());
    assert_eq!(secrets.get(&p.id).unwrap(), None);
    assert!(!get_settings(&conn).unwrap().roles.contains_key(&ModelRole::Main));
}

#[tokio::test]
async fn t1_m0_08_and_t2_m0_01_02_wiremock_sse_utf8_crlf_errors_and_cancel() {
    let server = MockServer::start().await;
    let sse_body = concat!(
        "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"思考中\"}}]}\r\n\r\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\"Hello \"}}]}\r\n\r\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\"世界\"}}]}\r\n\r\n",
        "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":5}}\r\n\r\n",
        "data: [DONE]\r\n\r\n"
    );

    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .and(header("authorization", "Bearer sk-e2e"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(sse_body),
        )
        .mount(&server)
        .await;

    let http = Client::new();
    let msgs = vec![ChatMessage {
        role: ChatRole::User,
        content: "Hi".to_string(),
    }];
    let mut events = Vec::new();
    let usage = openai_compat::chat_stream(
        &http,
        &server.uri(),
        "sk-e2e",
        "deepseek-reasoner",
        &msgs,
        CancellationToken::new(),
        |ev| events.push(ev),
    )
    .await
    .unwrap();

    assert_eq!(
        usage,
        Some(Usage {
            prompt_tokens: 10,
            completion_tokens: 5
        })
    );
    assert_eq!(
        events,
        vec![
            ChatEvent::Reasoning {
                content: "思考中".to_string()
            },
            ChatEvent::Delta {
                content: "Hello ".to_string()
            },
            ChatEvent::Delta {
                content: "世界".to_string()
            },
            ChatEvent::Done {
                usage: Some(Usage {
                    prompt_tokens: 10,
                    completion_tokens: 5
                })
            },
        ]
    );

    // 401 -> auth, 500 -> http
    server.reset().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(401).set_body_string("bad key"))
        .mount(&server)
        .await;
    let err_auth = openai_compat::chat_stream(
        &http,
        &server.uri(),
        "bad",
        "m",
        &msgs,
        CancellationToken::new(),
        |_| {},
    )
    .await
    .unwrap_err();
    assert_eq!(err_auth.code, "auth");

    server.reset().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(500).set_body_string("server boom"))
        .mount(&server)
        .await;
    let err_http = openai_compat::chat_stream(
        &http,
        &server.uri(),
        "sk-e2e",
        "m",
        &msgs,
        CancellationToken::new(),
        |_| {},
    )
    .await
    .unwrap_err();
    assert_eq!(err_http.code, "http");

    // Mid-UTF-8 chunk split + missing trailing newline on EOF (T2-M0-01)
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server_task = tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let part1 = b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n";
        let sse_line = "data: {\"choices\":[{\"delta\":{\"content\":\"中文\"}}]}";
        let bytes = sse_line.as_bytes();
        // Split right inside the 3-byte UTF-8 sequence of '中'
        let split_at = bytes.windows(3).position(|w| w == "中".as_bytes()).unwrap() + 1;
        sock.write_all(part1).await.unwrap();
        sock.write_all(&bytes[..split_at]).await.unwrap();
        sock.flush().await.unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
        sock.write_all(&bytes[split_at..]).await.unwrap();
        sock.flush().await.unwrap();
        sock.shutdown().await.unwrap();
    });

    let mut split_events = Vec::new();
    openai_compat::chat_stream(
        &http,
        &format!("http://{addr}"),
        "sk-e2e",
        "m",
        &msgs,
        CancellationToken::new(),
        |ev| split_events.push(ev),
    )
    .await
    .unwrap();
    server_task.await.unwrap();
    assert_eq!(
        split_events,
        vec![
            ChatEvent::Delta {
                content: "中文".to_string()
            },
            ChatEvent::Done { usage: None }
        ]
    );
}

#[tokio::test]
async fn t1_m0_10_live_sidecar_manager_ping() {
    let mgr = SidecarManager::new(None);
    let info = mgr.ping().await.expect("SidecarManager::ping should succeed against live sidecar");
    assert!(!info.version.is_empty());
    assert!(info.python.starts_with("3.12"));
}
