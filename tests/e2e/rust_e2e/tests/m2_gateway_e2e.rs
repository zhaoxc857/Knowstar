//! M2-A Rust E2E Tests: LLM Gateway (`Transport`, `ChatProvider`, retry/rate-limit, JSON repair)
//! and `AnthropicProvider` / `GeminiProvider` + `ProviderKind` DB/usage integration.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use knowstar_lib::db::open_db;
use knowstar_lib::llm::anthropic::AnthropicProvider;
use knowstar_lib::llm::gateway::{
    LlmGateway, RetryConfig, acquire_permit, compute_backoff_delay,
};
use knowstar_lib::llm::gemini::GeminiProvider;
use knowstar_lib::llm::repair::{
    MAX_REPAIR_RETRIES, complete_json_with_repair, extract_json_str, strip_code_fences,
};
use knowstar_lib::llm::transport::DirectHttpTransport;
use knowstar_lib::llm::{
    ChatEvent, ChatMessage, ChatProvider, ChatRole, ChatStreamRequest, ImageUrlDetail, ModelCaps,
    MultimodalCompletionRequest, MultimodalContent, MultimodalMessage, TextCompletionRequest,
    Usage, VisionContentPart,
};
use knowstar_lib::providers::{
    ProviderConfig, ProviderInput, ProviderKind, get_provider_config, get_usage_summary,
    guess_model_caps, load_model_caps_map, record_usage_for_task, save_fetched_models,
    upsert_provider,
};
use knowstar_lib::secrets::MemoryStore;
use knowstar_lib::settings::ModelRole;
use serde::Deserialize;
use tempfile::tempdir;
use tokio::sync::{Barrier, Semaphore, mpsc};
use tokio_util::sync::CancellationToken;
use wiremock::matchers::{body_partial_json, header, method, path, query_param};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

struct SequenceResponder {
    calls: Arc<AtomicUsize>,
    responses: Vec<(u16, Option<&'static str>, String)>,
}

impl Respond for SequenceResponder {
    fn respond(&self, _req: &Request) -> ResponseTemplate {
        let idx = self.calls.fetch_add(1, Ordering::SeqCst);
        let (status, retry_after, body) = self
            .responses
            .get(idx)
            .unwrap_or_else(|| self.responses.last().unwrap());
        let mut tpl = ResponseTemplate::new(*status).set_body_string(body.clone());
        if let Some(ra) = retry_after {
            tpl = tpl.insert_header("Retry-After", *ra);
        }
        tpl
    }
}

fn fast_gateway() -> LlmGateway {
    LlmGateway::with_transport(
        Arc::new(DirectHttpTransport::new(knowstar_lib::http_client())),
        RetryConfig {
            max_retries: 3,
            base_delay: Duration::from_millis(10),
            max_delay: Duration::from_millis(40),
            jitter_ratio: 0.1,
        },
        2,
    )
}

fn openai_cfg(id: &str, uri: &str) -> ProviderConfig {
    ProviderConfig {
        id: id.to_string(),
        kind: ProviderKind::OpenaiCompatible,
        base_url: uri.to_string(),
        api_key: "sk-e2e-test".to_string(),
    }
}

fn make_anthropic(uri: &str, retry: RetryConfig) -> AnthropicProvider {
    AnthropicProvider::new(
        "ant-e2e".to_string(),
        uri.to_string(),
        "sk-ant-e2e".to_string(),
        HashMap::new(),
        Arc::new(DirectHttpTransport::new(knowstar_lib::http_client())),
        Arc::new(Semaphore::new(4)),
        retry,
    )
}

fn make_gemini(uri: &str, retry: RetryConfig) -> GeminiProvider {
    GeminiProvider::new(
        "gem-e2e".to_string(),
        uri.to_string(),
        "AIza-e2e".to_string(),
        HashMap::new(),
        Arc::new(DirectHttpTransport::new(knowstar_lib::http_client())),
        Arc::new(Semaphore::new(4)),
        retry,
    )
}

struct ConcurrencyCountingResponder {
    in_flight: Arc<AtomicUsize>,
    max_seen: Arc<AtomicUsize>,
    delay: Duration,
}

impl Respond for ConcurrencyCountingResponder {
    fn respond(&self, _req: &Request) -> ResponseTemplate {
        let cur = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
        self.max_seen.fetch_max(cur, Ordering::SeqCst);
        std::thread::sleep(self.delay);
        self.in_flight.fetch_sub(1, Ordering::SeqCst);
        ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "choices": [{"message": {"content": "ok"}}],
            "usage": {"prompt_tokens": 2, "completion_tokens": 1}
        }))
    }
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
struct SampleJson {
    topic: String,
    score: u32,
}

// ===========================================================================
// M2-01 Tier 1: ChatProvider & Transport Abstraction (5 tests)
// ===========================================================================

#[tokio::test]
async fn t1_m2_01_1_direct_http_transport_and_chat_provider_complete_text() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .and(header("authorization", "Bearer sk-e2e-test"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "choices": [{"message": {"content": "Gateway hello"}}],
            "usage": {"prompt_tokens": 11, "completion_tokens": 4}
        })))
        .expect(1)
        .mount(&server)
        .await;

    let gw = fast_gateway();
    let provider = gw.provider_for(&openai_cfg("p-direct", &server.uri()), HashMap::new());
    assert_eq!(provider.id(), "p-direct");
    assert_eq!(provider.kind(), ProviderKind::OpenaiCompatible);

    let resp = provider
        .complete_text(
            TextCompletionRequest {
                model: "gpt-4o-mini".to_string(),
                messages: vec![ChatMessage {
                    role: ChatRole::User,
                    content: "Say hi".to_string(),
                }],
                json_mode: false,
                temperature: Some(0.1),
                max_tokens: Some(64),
            },
            CancellationToken::new(),
        )
        .await
        .expect("complete_text should succeed");

    assert_eq!(resp.content, "Gateway hello");
    assert_eq!(
        resp.usage,
        Some(Usage {
            prompt_tokens: 11,
            completion_tokens: 4
        })
    );
}

#[tokio::test]
async fn t1_m2_01_2_exponential_backoff_retry_on_429_retry_after_and_5xx() {
    let server = MockServer::start().await;
    let calls = Arc::new(AtomicUsize::new(0));
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(SequenceResponder {
            calls: Arc::clone(&calls),
            responses: vec![
                (429, Some("0"), "rate limited".to_string()),
                (502, None, "bad gateway".to_string()),
                (503, None, "service unavailable".to_string()),
                (
                    200,
                    None,
                    serde_json::json!({
                        "choices": [{"message": {"content": "recovered after backoff"}}],
                        "usage": {"prompt_tokens": 5, "completion_tokens": 3}
                    })
                    .to_string(),
                ),
            ],
        })
        .expect(4)
        .mount(&server)
        .await;

    let gw = fast_gateway();
    let provider = gw.provider_for(&openai_cfg("p-retry", &server.uri()), HashMap::new());
    let resp = provider
        .complete_text(
            TextCompletionRequest {
                model: "gpt-4o".to_string(),
                messages: vec![ChatMessage {
                    role: ChatRole::User,
                    content: "ping".to_string(),
                }],
                json_mode: false,
                temperature: None,
                max_tokens: None,
            },
            CancellationToken::new(),
        )
        .await
        .expect("should recover on 4th attempt");

    assert_eq!(resp.content, "recovered after backoff");
    assert_eq!(calls.load(Ordering::SeqCst), 4);

    let cfg = RetryConfig {
        max_retries: 4,
        base_delay: Duration::from_millis(100),
        max_delay: Duration::from_secs(2),
        jitter_ratio: 0.0,
    };
    assert_eq!(compute_backoff_delay(&cfg, 0, None), Duration::from_millis(100));
    assert_eq!(compute_backoff_delay(&cfg, 2, None), Duration::from_millis(400));
    assert_eq!(compute_backoff_delay(&cfg, 0, Some(1)), Duration::from_secs(1));
    assert_eq!(compute_backoff_delay(&cfg, 0, Some(10)), Duration::from_secs(2));
}

#[tokio::test]
async fn t1_m2_01_3_per_provider_semaphore_concurrency_limit() {
    let server = MockServer::start().await;
    let in_flight = Arc::new(AtomicUsize::new(0));
    let max_seen = Arc::new(AtomicUsize::new(0));
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ConcurrencyCountingResponder {
            in_flight: Arc::clone(&in_flight),
            max_seen: Arc::clone(&max_seen),
            delay: Duration::from_millis(60),
        })
        .expect(6)
        .mount(&server)
        .await;

    let gw = LlmGateway::with_transport(
        Arc::new(DirectHttpTransport::new(knowstar_lib::http_client())),
        RetryConfig::no_retry(),
        2,
    );

    assert!(Arc::ptr_eq(&gw.limiter_for("prov-a"), &gw.limiter_for("prov-a")));
    assert!(!Arc::ptr_eq(&gw.limiter_for("prov-a"), &gw.limiter_for("prov-b")));

    let provider = gw.provider_for(&openai_cfg("prov-a", &server.uri()), HashMap::new());
    let barrier = Arc::new(Barrier::new(6));
    let mut handles = Vec::new();
    for _ in 0..6 {
        let p = Arc::clone(&provider);
        let b = Arc::clone(&barrier);
        handles.push(tokio::spawn(async move {
            b.wait().await;
            p.complete_text(
                TextCompletionRequest {
                    model: "m".to_string(),
                    messages: vec![ChatMessage {
                        role: ChatRole::User,
                        content: "go".to_string(),
                    }],
                    json_mode: false,
                    temperature: None,
                    max_tokens: None,
                },
                CancellationToken::new(),
            )
            .await
        }));
    }

    for h in handles {
        h.await.unwrap().expect("queued request should succeed");
    }
    assert!(
        max_seen.load(Ordering::SeqCst) <= 2,
        "observed {} concurrent calls (> semaphore limit 2)",
        max_seen.load(Ordering::SeqCst)
    );
}

#[tokio::test]
async fn t1_m2_01_4_complete_json_with_repair_0_1_and_2_retries() {
    assert_eq!(MAX_REPAIR_RETRIES, 2);
    let server = MockServer::start().await;
    let calls = Arc::new(AtomicUsize::new(0));

    // Scenario A: 0 retries (immediate valid fenced JSON)
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(SequenceResponder {
            calls: Arc::clone(&calls),
            responses: vec![(
                200,
                None,
                serde_json::json!({
                    "choices": [{"message": {"content": "```json\n{\"topic\":\"Limits\",\"score\":9}\n```"}}],
                    "usage": {"prompt_tokens": 10, "completion_tokens": 5}
                })
                .to_string(),
            )],
        })
        .up_to_n_times(1)
        .mount(&server)
        .await;

    let gw = fast_gateway();
    let provider = gw.provider_for(&openai_cfg("p-json-0", &server.uri()), HashMap::new());
    let msgs = vec![ChatMessage {
        role: ChatRole::User,
        content: "Return JSON".to_string(),
    }];
    let (parsed, usage) = complete_json_with_repair(
        provider.as_ref(),
        "gpt-4o",
        &msgs,
        true,
        &CancellationToken::new(),
        |raw| serde_json::from_str::<SampleJson>(raw).map_err(|e| e.to_string()),
    )
    .await
    .expect("0-retry JSON should parse");
    assert_eq!(
        parsed,
        SampleJson {
            topic: "Limits".to_string(),
            score: 9
        }
    );
    assert_eq!(usage.prompt_tokens, 10);

    // Scenario B: 2 repair retries (1st: bad syntax, 2nd: schema invalid score=0, 3rd: valid)
    let server2 = MockServer::start().await;
    let calls2 = Arc::new(AtomicUsize::new(0));
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(SequenceResponder {
            calls: Arc::clone(&calls2),
            responses: vec![
                (
                    200,
                    None,
                    serde_json::json!({
                        "choices": [{"message": {"content": "not valid json at all"}}],
                        "usage": {"prompt_tokens": 4, "completion_tokens": 2}
                    })
                    .to_string(),
                ),
                (
                    200,
                    None,
                    serde_json::json!({
                        "choices": [{"message": {"content": "{\"topic\":\"Calculus\",\"score\":0}"}}],
                        "usage": {"prompt_tokens": 6, "completion_tokens": 3}
                    })
                    .to_string(),
                ),
                (
                    200,
                    None,
                    serde_json::json!({
                        "choices": [{"message": {"content": "{\"topic\":\"Calculus\",\"score\":95}"}}],
                        "usage": {"prompt_tokens": 8, "completion_tokens": 4}
                    })
                    .to_string(),
                ),
            ],
        })
        .expect(3)
        .mount(&server2)
        .await;

    let provider2 = gw.provider_for(&openai_cfg("p-json-2", &server2.uri()), HashMap::new());
    let (parsed2, usage2) = complete_json_with_repair(
        provider2.as_ref(),
        "gpt-4o",
        &msgs,
        true,
        &CancellationToken::new(),
        |raw| {
            let v: SampleJson = serde_json::from_str(raw).map_err(|e| e.to_string())?;
            if v.score == 0 {
                return Err("score must be > 0".to_string());
            }
            Ok(v)
        },
    )
    .await
    .expect("2-retry JSON repair should succeed");

    assert_eq!(
        parsed2,
        SampleJson {
            topic: "Calculus".to_string(),
            score: 95
        }
    );
    assert_eq!(
        usage2,
        Usage {
            prompt_tokens: 18,
            completion_tokens: 9
        }
    );
}

#[tokio::test]
async fn t1_m2_01_5_sse_streaming_delivers_deltas_reasoning_and_usage() {
    let server = MockServer::start().await;
    let sse = concat!(
        "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"Step 1 \"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\"Hello \"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\"World\"}}]}\n\n",
        "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":12,\"completion_tokens\":6}}\n\n",
        "data: [DONE]\n\n"
    );

    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(sse),
        )
        .expect(1)
        .mount(&server)
        .await;

    let gw = fast_gateway();
    let provider = gw.provider_for(&openai_cfg("p-sse", &server.uri()), HashMap::new());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let usage = provider
        .chat_stream(
            ChatStreamRequest {
                model: "deepseek-reasoner".to_string(),
                messages: vec![ChatMessage {
                    role: ChatRole::User,
                    content: "Explain".to_string(),
                }],
                temperature: None,
                max_tokens: None,
            },
            CancellationToken::new(),
            tx,
        )
        .await
        .expect("chat_stream should succeed");

    let mut events = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        events.push(ev);
    }

    assert_eq!(
        usage,
        Some(Usage {
            prompt_tokens: 12,
            completion_tokens: 6
        })
    );
    assert!(events.contains(&ChatEvent::Reasoning {
        content: "Step 1 ".to_string()
    }));
    let text: String = events
        .iter()
        .filter_map(|e| match e {
            ChatEvent::Delta { content } => Some(content.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(text, "Hello World");
    assert!(matches!(events.last(), Some(ChatEvent::Done { .. })));
}

// ===========================================================================
// M2-01 Tier 2: Gateway Boundary & Error Cases (5 tests)
// ===========================================================================

#[tokio::test]
async fn t2_m2_01_1_cancel_mid_backoff_returns_cancelled() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(
            ResponseTemplate::new(429)
                .insert_header("Retry-After", "5")
                .set_body_string("slow down"),
        )
        .expect(1)
        .mount(&server)
        .await;

    let gw = LlmGateway::with_transport(
        Arc::new(DirectHttpTransport::new(knowstar_lib::http_client())),
        RetryConfig {
            max_retries: 3,
            base_delay: Duration::from_secs(5),
            max_delay: Duration::from_secs(5),
            jitter_ratio: 0.0,
        },
        4,
    );
    let provider = gw.provider_for(&openai_cfg("p-cancel", &server.uri()), HashMap::new());
    let cancel = CancellationToken::new();
    let c2 = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(60)).await;
        c2.cancel();
    });

    let start = Instant::now();
    let err = provider
        .complete_text(
            TextCompletionRequest {
                model: "gpt-4o".to_string(),
                messages: vec![ChatMessage {
                    role: ChatRole::User,
                    content: "hi".to_string(),
                }],
                json_mode: false,
                temperature: None,
                max_tokens: None,
            },
            cancel,
        )
        .await
        .expect_err("cancel during backoff must abort");

    assert_eq!(err.code, "cancelled");
    assert!(start.elapsed() < Duration::from_secs(2));
}

#[tokio::test]
async fn t2_m2_01_2_json_invalid_after_more_than_2_malformed_attempts() {
    let server = MockServer::start().await;
    let calls = Arc::new(AtomicUsize::new(0));
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(SequenceResponder {
            calls: Arc::clone(&calls),
            responses: vec![
                (
                    200,
                    None,
                    serde_json::json!({
                        "choices": [{"message": {"content": "{bad1"}}],
                        "usage": {"prompt_tokens": 1, "completion_tokens": 1}
                    })
                    .to_string(),
                ),
                (
                    200,
                    None,
                    serde_json::json!({
                        "choices": [{"message": {"content": "{bad2"}}],
                        "usage": {"prompt_tokens": 1, "completion_tokens": 1}
                    })
                    .to_string(),
                ),
                (
                    200,
                    None,
                    serde_json::json!({
                        "choices": [{"message": {"content": "{bad3"}}],
                        "usage": {"prompt_tokens": 1, "completion_tokens": 1}
                    })
                    .to_string(),
                ),
            ],
        })
        .expect(3)
        .mount(&server)
        .await;

    let gw = fast_gateway();
    let provider = gw.provider_for(&openai_cfg("p-bad-json", &server.uri()), HashMap::new());
    let err = complete_json_with_repair(
        provider.as_ref(),
        "gpt-4o",
        &[ChatMessage {
            role: ChatRole::User,
            content: "json".to_string(),
        }],
        false,
        &CancellationToken::new(),
        |raw| serde_json::from_str::<SampleJson>(raw).map_err(|e| e.to_string()),
    )
    .await
    .expect_err("must fail with json_invalid after >2 retries");

    assert_eq!(err.code, "json_invalid");
    assert_eq!(calls.load(Ordering::SeqCst), MAX_REPAIR_RETRIES + 1);
}

#[tokio::test]
async fn t2_m2_01_3_401_and_403_not_retried_and_mapped_to_auth() {
    for status in [401u16, 403u16] {
        let server = MockServer::start().await;
        let calls = Arc::new(AtomicUsize::new(0));
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(SequenceResponder {
                calls: Arc::clone(&calls),
                responses: vec![(status, None, "unauthorized".to_string())],
            })
            .expect(1)
            .mount(&server)
            .await;

        let gw = fast_gateway();
        let provider = gw.provider_for(&openai_cfg("p-auth", &server.uri()), HashMap::new());
        let err = provider
            .complete_text(
                TextCompletionRequest {
                    model: "gpt-4o".to_string(),
                    messages: vec![ChatMessage {
                        role: ChatRole::User,
                        content: "hi".to_string(),
                    }],
                    json_mode: false,
                    temperature: None,
                    max_tokens: None,
                },
                CancellationToken::new(),
            )
            .await
            .expect_err("401/403 should fail immediately");

        assert_eq!(err.code, "auth");
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }
}

#[test]
fn t2_m2_01_4_extract_json_str_fenced_with_braces_and_backticks_in_strings() {
    let raw = concat!(
        "Sure! Here is the structured result [1] with notes:\n",
        "```json\n",
        "{\n",
        "  \"title\": \"Code ```block``` and {braces} inside string\",\n",
        "  \"nested\": {\"expr\": \"f(x) = {a + b}\"},\n",
        "  \"escaped\": \"quote \\\" and brace }\"\n",
        "}\n",
        "```\n",
        "Hope that helps!"
    );

    let stripped = strip_code_fences(raw);
    assert!(stripped.starts_with('{'));
    let extracted = extract_json_str(raw);
    let val: serde_json::Value =
        serde_json::from_str(extracted).expect("extracted JSON must parse cleanly");
    assert_eq!(
        val["title"],
        "Code ```block``` and {braces} inside string"
    );
    assert_eq!(val["nested"]["expr"], "f(x) = {a + b}");
    assert_eq!(val["escaped"], "quote \" and brace }");
}

#[tokio::test]
async fn t2_m2_01_5_semaphore_cancellation_while_waiting_for_permit() {
    let gw = LlmGateway::with_transport(
        Arc::new(DirectHttpTransport::new(knowstar_lib::http_client())),
        RetryConfig::no_retry(),
        1,
    );
    let limiter = gw.limiter_for("prov-busy");
    let _held = acquire_permit(&limiter, &CancellationToken::new())
        .await
        .expect("first permit should acquire");

    let cancel = CancellationToken::new();
    let cancel_bg = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(35)).await;
        cancel_bg.cancel();
    });

    let err = acquire_permit(&limiter, &cancel)
        .await
        .expect_err("waiting acquire_permit must fail on cancellation");
    assert_eq!(err.code, "cancelled");
}

// ===========================================================================
// M2-02 Tier 1: Anthropic & Gemini Providers + DB + Usage (5 tests)
// ===========================================================================

#[tokio::test]
async fn t1_m2_02_1_anthropic_messages_non_stream_headers_and_system_hoist() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .and(header("x-api-key", "sk-ant-e2e"))
        .and(header("anthropic-version", "2023-06-01"))
        .and(body_partial_json(serde_json::json!({
            "model": "claude-sonnet-4-20250514",
            "system": "Be concise",
            "stream": false,
            "messages": [
                {"role": "user", "content": "Part 1\n\nPart 2"}
            ]
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "content": [{"type": "text", "text": "Anthropic answer"}],
            "usage": {"input_tokens": 22, "output_tokens": 9}
        })))
        .expect(1)
        .mount(&server)
        .await;

    let provider = make_anthropic(&server.uri(), RetryConfig::no_retry());
    assert_eq!(provider.kind(), ProviderKind::Anthropic);

    let resp = provider
        .complete_text(
            TextCompletionRequest {
                model: "claude-sonnet-4-20250514".to_string(),
                messages: vec![
                    ChatMessage {
                        role: ChatRole::System,
                        content: "Be concise".to_string(),
                    },
                    ChatMessage {
                        role: ChatRole::User,
                        content: "Part 1".to_string(),
                    },
                    ChatMessage {
                        role: ChatRole::User,
                        content: "Part 2".to_string(),
                    },
                ],
                json_mode: false,
                temperature: Some(0.2),
                max_tokens: Some(1024),
            },
            CancellationToken::new(),
        )
        .await
        .expect("Anthropic complete_text should succeed");

    assert_eq!(resp.content, "Anthropic answer");
    assert_eq!(
        resp.usage,
        Some(Usage {
            prompt_tokens: 22,
            completion_tokens: 9
        })
    );
}

#[tokio::test]
async fn t1_m2_02_2_anthropic_sse_thinking_delta_text_delta_and_usage() {
    let server = MockServer::start().await;
    let sse = concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":31,\"output_tokens\":0}}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"Derive limit\"}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"Final proof\"}}\n\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"usage\":{\"output_tokens\":14}}\n\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n\n"
    );

    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .and(header("x-api-key", "sk-ant-e2e"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(sse),
        )
        .expect(1)
        .mount(&server)
        .await;

    let provider = make_anthropic(&server.uri(), RetryConfig::no_retry());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let usage = provider
        .chat_stream(
            ChatStreamRequest {
                model: "claude-3-7-sonnet-20250219".to_string(),
                messages: vec![ChatMessage {
                    role: ChatRole::User,
                    content: "Prove theorem".to_string(),
                }],
                temperature: None,
                max_tokens: None,
            },
            CancellationToken::new(),
            tx,
        )
        .await
        .expect("Anthropic SSE stream should succeed");

    assert_eq!(
        usage,
        Some(Usage {
            prompt_tokens: 31,
            completion_tokens: 14
        })
    );
    let mut events = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        events.push(ev);
    }
    assert!(events.contains(&ChatEvent::Reasoning {
        content: "Derive limit".to_string()
    }));
    assert!(events.contains(&ChatEvent::Delta {
        content: "Final proof".to_string()
    }));
    assert!(matches!(events.last(), Some(ChatEvent::Done { .. })));
}

#[tokio::test]
async fn t1_m2_02_3_gemini_generate_content_and_stream_sse() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1beta/models/gemini-2.5-pro:generateContent"))
        .and(header("x-goog-api-key", "AIza-e2e"))
        .and(body_partial_json(serde_json::json!({
            "systemInstruction": {"parts": [{"text": "Rigorous math"}]},
            "contents": [
                {"role": "user", "parts": [{"text": "Q1"}]},
                {"role": "model", "parts": [{"text": "A1"}]},
                {"role": "user", "parts": [{"text": "Q2"}]}
            ],
            "generationConfig": {"responseMimeType": "application/json"}
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "candidates": [{"content": {"parts": [{"text": "{\"ok\":true}"}]}}],
            "usageMetadata": {"promptTokenCount": 19, "candidatesTokenCount": 5}
        })))
        .expect(1)
        .mount(&server)
        .await;

    let sse = concat!(
        "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"Reasoning\",\"thought\":true}]}}]}\n\n",
        "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"Answer\"}]}}],\"usageMetadata\":{\"promptTokenCount\":12,\"candidatesTokenCount\":8}}\n\n"
    );
    Mock::given(method("POST"))
        .and(path("/v1beta/models/gemini-2.5-flash:streamGenerateContent"))
        .and(query_param("alt", "sse"))
        .and(header("x-goog-api-key", "AIza-e2e"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(sse),
        )
        .expect(1)
        .mount(&server)
        .await;

    let provider = make_gemini(&server.uri(), RetryConfig::no_retry());
    assert_eq!(provider.kind(), ProviderKind::Gemini);

    let text_resp = provider
        .complete_text(
            TextCompletionRequest {
                model: "gemini-2.5-pro".to_string(),
                messages: vec![
                    ChatMessage {
                        role: ChatRole::System,
                        content: "Rigorous math".to_string(),
                    },
                    ChatMessage {
                        role: ChatRole::User,
                        content: "Q1".to_string(),
                    },
                    ChatMessage {
                        role: ChatRole::Assistant,
                        content: "A1".to_string(),
                    },
                    ChatMessage {
                        role: ChatRole::User,
                        content: "Q2".to_string(),
                    },
                ],
                json_mode: true,
                temperature: Some(0.0),
                max_tokens: Some(512),
            },
            CancellationToken::new(),
        )
        .await
        .expect("Gemini generateContent should succeed");
    assert_eq!(text_resp.content, "{\"ok\":true}");
    assert_eq!(
        text_resp.usage,
        Some(Usage {
            prompt_tokens: 19,
            completion_tokens: 5
        })
    );

    let (tx, mut rx) = mpsc::unbounded_channel();
    let stream_usage = provider
        .chat_stream(
            ChatStreamRequest {
                model: "gemini-2.5-flash".to_string(),
                messages: vec![ChatMessage {
                    role: ChatRole::User,
                    content: "Stream".to_string(),
                }],
                temperature: None,
                max_tokens: None,
            },
            CancellationToken::new(),
            tx,
        )
        .await
        .expect("Gemini streamGenerateContent should succeed");
    assert_eq!(
        stream_usage,
        Some(Usage {
            prompt_tokens: 12,
            completion_tokens: 8
        })
    );

    let mut events = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        events.push(ev);
    }
    assert!(events.contains(&ChatEvent::Reasoning {
        content: "Reasoning".to_string()
    }));
    assert!(events.contains(&ChatEvent::Delta {
        content: "Answer".to_string()
    }));
}

#[test]
fn t1_m2_02_4_provider_kind_anthropic_gemini_db_roundtrip_and_caps() {
    let dir = tempdir().unwrap();
    let mut conn = open_db(&dir.path().join("providers.db")).unwrap();
    let secrets = MemoryStore::new();

    let ant = upsert_provider(
        &conn,
        &secrets,
        ProviderInput {
            id: None,
            name: "Anthropic Prod".to_string(),
            kind: ProviderKind::Anthropic,
            base_url: "https://api.anthropic.com/".to_string(),
            api_key: Some("sk-ant-123".to_string()),
        },
    )
    .expect("upsert anthropic");
    assert_eq!(ant.kind, ProviderKind::Anthropic);
    assert!(ant.has_key);

    let gem = upsert_provider(
        &conn,
        &secrets,
        ProviderInput {
            id: None,
            name: "Gemini Prod".to_string(),
            kind: ProviderKind::Gemini,
            base_url: "https://generativelanguage.googleapis.com".to_string(),
            api_key: Some("AIza-123".to_string()),
        },
    )
    .expect("upsert gemini");
    assert_eq!(gem.kind, ProviderKind::Gemini);

    let ant_models = save_fetched_models(
        &mut conn,
        &ant.id,
        &["claude-sonnet-4-20250514".to_string()],
    )
    .unwrap();
    assert_eq!(ant_models[0].caps.context_window, Some(200_000));
    assert!(ant_models[0].caps.vision);
    assert!(ant_models[0].caps.reasoning);

    let gem_models = save_fetched_models(
        &mut conn,
        &gem.id,
        &["gemini-2.5-pro".to_string()],
    )
    .unwrap();
    assert_eq!(gem_models[0].caps.context_window, Some(1_000_000));
    assert!(gem_models[0].caps.vision);
    assert!(gem_models[0].caps.reasoning);

    assert_eq!(
        guess_model_caps("claude-3-5-haiku-20241022"),
        ModelCaps {
            vision: true,
            json: true,
            tools: true,
            reasoning: false,
            context_window: Some(200_000),
        }
    );

    let loaded_ant = get_provider_config(&conn, &secrets, &ant.id).unwrap();
    assert_eq!(loaded_ant.kind, ProviderKind::Anthropic);
    assert_eq!(loaded_ant.api_key, "sk-ant-123");
    let caps_map = load_model_caps_map(&conn, &gem.id).unwrap();
    assert!(caps_map.contains_key("gemini-2.5-pro"));
}

#[test]
fn t1_m2_02_5_record_usage_for_task_persists_task_and_step_ids() {
    let dir = tempdir().unwrap();
    let conn = open_db(&dir.path().join("usage.db")).unwrap();
    let secrets = MemoryStore::new();

    let ant = upsert_provider(
        &conn,
        &secrets,
        ProviderInput {
            id: None,
            name: "Anthropic".to_string(),
            kind: ProviderKind::Anthropic,
            base_url: "https://api.anthropic.com".to_string(),
            api_key: Some("sk-ant-u".to_string()),
        },
    )
    .unwrap();

    record_usage_for_task(
        &conn,
        &ant.id,
        "claude-sonnet-4-20250514",
        ModelRole::Main,
        &Usage {
            prompt_tokens: 1500,
            completion_tokens: 450,
        },
        Some("task-uuid-1"),
        Some("step-uuid-2"),
    )
    .expect("record_usage_for_task should succeed");

    let (tid, sid, pt, ct): (Option<String>, Option<String>, i64, i64) = conn
        .query_row(
            "SELECT task_id, task_step_id, prompt_tokens, completion_tokens FROM llm_usage WHERE provider_id = ?1",
            [&ant.id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap();
    assert_eq!(tid.as_deref(), Some("task-uuid-1"));
    assert_eq!(sid.as_deref(), Some("step-uuid-2"));
    assert_eq!(pt, 1500);
    assert_eq!(ct, 450);

    let summary = get_usage_summary(&conn, None).unwrap();
    assert_eq!(summary.total_requests, 1);
    assert_eq!(summary.total_prompt_tokens, 1500);
    assert_eq!(summary.total_completion_tokens, 450);
}

// ===========================================================================
// M2-02 Tier 2: Anthropic & Gemini Boundary & Error Cases (5 tests)
// ===========================================================================

#[tokio::test]
async fn t2_m2_02_1_anthropic_list_models_404_fallback_vs_401_auth_error() {
    let server_404 = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(404).set_body_string("not found"))
        .expect(1)
        .mount(&server_404)
        .await;

    let p404 = make_anthropic(&server_404.uri(), RetryConfig::no_retry());
    let fallback = p404
        .list_models()
        .await
        .expect("404 should fall back to curated Claude list");
    assert!(!fallback.is_empty());
    assert!(fallback.iter().any(|m| m.id.contains("claude-")));

    let server_401 = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(401).set_body_string("invalid x-api-key"))
        .expect(1)
        .mount(&server_401)
        .await;

    let p401 = make_anthropic(&server_401.uri(), RetryConfig::no_retry());
    let err = p401
        .list_models()
        .await
        .expect_err("401 must NOT fall back to curated models");
    assert_eq!(err.code, "auth");
}

#[tokio::test]
async fn t2_m2_02_2_anthropic_empty_text_triggers_repair_turn() {
    let server = MockServer::start().await;
    let calls = Arc::new(AtomicUsize::new(0));
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(SequenceResponder {
            calls: Arc::clone(&calls),
            responses: vec![
                (
                    200,
                    None,
                    serde_json::json!({
                        "content": [],
                        "usage": {"input_tokens": 5, "output_tokens": 0}
                    })
                    .to_string(),
                ),
                (
                    200,
                    None,
                    serde_json::json!({
                        "content": [{"type": "text", "text": "{\"topic\":\"Recovered\",\"score\":7}"}],
                        "usage": {"input_tokens": 12, "output_tokens": 6}
                    })
                    .to_string(),
                ),
            ],
        })
        .expect(2)
        .mount(&server)
        .await;

    let provider = make_anthropic(&server.uri(), RetryConfig::no_retry());
    let (parsed, usage) = complete_json_with_repair(
        &provider,
        "claude-sonnet-4-20250514",
        &[ChatMessage {
            role: ChatRole::User,
            content: "Output JSON".to_string(),
        }],
        true,
        &CancellationToken::new(),
        |raw| serde_json::from_str::<SampleJson>(raw).map_err(|e| e.to_string()),
    )
    .await
    .expect("empty Anthropic response should trigger repair turn and recover");

    assert_eq!(
        parsed,
        SampleJson {
            topic: "Recovered".to_string(),
            score: 7
        }
    );
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(usage.prompt_tokens, 17);
    assert_eq!(usage.completion_tokens, 6);
}

#[tokio::test]
async fn t2_m2_02_3_gemini_json_mode_400_422_fallback_without_response_mime_type() {
    for status in [400u16, 422u16] {
        let server = MockServer::start().await;
        let calls = Arc::new(AtomicUsize::new(0));
        Mock::given(method("POST"))
            .and(path("/v1beta/models/gemini-2.5-flash:generateContent"))
            .respond_with(SequenceResponder {
                calls: Arc::clone(&calls),
                responses: vec![
                    (status, None, "responseMimeType unsupported".to_string()),
                    (
                        200,
                        None,
                        serde_json::json!({
                            "candidates": [{"content": {"parts": [{"text": "{\"fallback\":true}"}]}}],
                            "usageMetadata": {"promptTokenCount": 7, "candidatesTokenCount": 3}
                        })
                        .to_string(),
                    ),
                ],
            })
            .expect(2)
            .mount(&server)
            .await;

        let provider = make_gemini(&server.uri(), RetryConfig::no_retry());
        let resp = provider
            .complete_text(
                TextCompletionRequest {
                    model: "gemini-2.5-flash".to_string(),
                    messages: vec![ChatMessage {
                        role: ChatRole::User,
                        content: "Return JSON".to_string(),
                    }],
                    json_mode: true,
                    temperature: None,
                    max_tokens: None,
                },
                CancellationToken::new(),
            )
            .await
            .expect("Gemini should retry without responseMimeType on 400/422");

        assert_eq!(resp.content, "{\"fallback\":true}");
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }
}

#[tokio::test]
async fn t2_m2_02_4_gemini_multimodal_rejects_non_data_uri() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1beta/models/gemini-2.5-flash:generateContent"))
        .and(body_partial_json(serde_json::json!({
            "contents": [{
                "role": "user",
                "parts": [
                    {"text": "Read"},
                    {"inlineData": {"mimeType": "image/png", "data": "QUJD"}}
                ]
            }]
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "candidates": [{"content": {"parts": [{"text": "diagram ok"}]}}]
        })))
        .expect(1)
        .mount(&server)
        .await;

    let provider = make_gemini(&server.uri(), RetryConfig::no_retry());
    let err = provider
        .complete_multimodal(
            MultimodalCompletionRequest {
                model: "gemini-2.5-flash".to_string(),
                messages: vec![MultimodalMessage {
                    role: ChatRole::User,
                    content: MultimodalContent::Parts(vec![VisionContentPart::ImageUrl {
                        image_url: ImageUrlDetail {
                            url: "https://example.com/slide.png".to_string(),
                        },
                    }]),
                }],
                temperature: None,
                max_tokens: None,
            },
            CancellationToken::new(),
        )
        .await
        .expect_err("Gemini must reject non-data URI");
    assert_eq!(err.code, "invalid_input");

    let ok = provider
        .complete_multimodal(
            MultimodalCompletionRequest {
                model: "gemini-2.5-flash".to_string(),
                messages: vec![MultimodalMessage {
                    role: ChatRole::User,
                    content: MultimodalContent::Parts(vec![
                        VisionContentPart::Text {
                            text: "Read".to_string(),
                        },
                        VisionContentPart::ImageUrl {
                            image_url: ImageUrlDetail {
                                url: "data:image/png;base64,QUJD".to_string(),
                            },
                        },
                    ]),
                }],
                temperature: None,
                max_tokens: None,
            },
            CancellationToken::new(),
        )
        .await
        .expect("data URI should succeed");
    assert_eq!(ok.content, "diagram ok");
}

#[tokio::test]
async fn t2_m2_02_5_gemini_mid_stream_error_payload_maps_to_app_error() {
    let server = MockServer::start().await;
    let sse = concat!(
        "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"Partial\"}]}}]}\n\n",
        "data: {\"error\":{\"code\":429,\"message\":\"Resource exhausted\",\"status\":\"RESOURCE_EXHAUSTED\"}}\n\n"
    );

    Mock::given(method("POST"))
        .and(path("/v1beta/models/gemini-2.5-flash:streamGenerateContent"))
        .and(query_param("alt", "sse"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(sse),
        )
        .expect(1)
        .mount(&server)
        .await;

    let provider = make_gemini(&server.uri(), RetryConfig::no_retry());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let err = provider
        .chat_stream(
            ChatStreamRequest {
                model: "gemini-2.5-flash".to_string(),
                messages: vec![ChatMessage {
                    role: ChatRole::User,
                    content: "Hi".to_string(),
                }],
                temperature: None,
                max_tokens: None,
            },
            CancellationToken::new(),
            tx,
        )
        .await
        .expect_err("mid-stream Gemini error payload must return AppError");

    assert_eq!(err.code, "rate_limited");
    assert_eq!(
        rx.try_recv().ok(),
        Some(ChatEvent::Delta {
            content: "Partial".to_string()
        })
    );

    // Also verify Anthropic mid-stream `event: error` SSE mapping
    let ant_server = MockServer::start().await;
    let ant_sse = concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":4,\"output_tokens\":0}}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"Partial\"}}\n\n",
        "event: error\n",
        "data: {\"type\":\"error\",\"error\":{\"type\":\"rate_limit_error\",\"message\":\"Anthropic rate limit\"}}\n\n"
    );
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(ant_sse),
        )
        .expect(1)
        .mount(&ant_server)
        .await;

    let ant_provider = make_anthropic(&ant_server.uri(), RetryConfig::no_retry());
    let (ant_tx, mut ant_rx) = mpsc::unbounded_channel();
    let ant_err = ant_provider
        .chat_stream(
            ChatStreamRequest {
                model: "claude-sonnet-4-20250514".to_string(),
                messages: vec![ChatMessage {
                    role: ChatRole::User,
                    content: "Hi".to_string(),
                }],
                temperature: None,
                max_tokens: None,
            },
            CancellationToken::new(),
            ant_tx,
        )
        .await
        .expect_err("mid-stream Anthropic error event must return AppError");

    assert_eq!(ant_err.code, "rate_limited");
    assert_eq!(
        ant_rx.try_recv().ok(),
        Some(ChatEvent::Delta {
            content: "Partial".to_string()
        })
    );
}
