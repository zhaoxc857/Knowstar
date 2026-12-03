use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio_util::sync::CancellationToken;

use crate::error::{AppError, AppResult};
use crate::llm::anthropic::AnthropicProvider;
use crate::llm::gemini::GeminiProvider;
use crate::llm::openai_compat::OpenAICompatibleProvider;
use crate::llm::transport::{ByteStream, DirectHttpTransport, Transport, TransportRequest, TransportResponse};
use crate::llm::{ChatProvider, ModelCaps};
use crate::providers::{ProviderConfig, ProviderKind};

#[derive(Debug, Clone)]
pub struct RetryConfig {
    pub max_retries: usize,
    pub base_delay: Duration,
    pub max_delay: Duration,
    pub jitter_ratio: f64,
}

impl Default for RetryConfig {
    fn default() -> Self {
        Self {
            max_retries: 3,
            base_delay: Duration::from_millis(500),
            max_delay: Duration::from_secs(16),
            jitter_ratio: 0.25,
        }
    }
}

impl RetryConfig {
    pub fn no_retry() -> Self {
        Self {
            max_retries: 0,
            base_delay: Duration::ZERO,
            max_delay: Duration::ZERO,
            jitter_ratio: 0.0,
        }
    }
}

pub fn truncate_body(body: &str, max_chars: usize) -> String {
    let trimmed = body.trim();
    if trimmed.chars().count() <= max_chars {
        trimmed.to_string()
    } else {
        let prefix: String = trimmed.chars().take(max_chars).collect();
        format!("{prefix}…")
    }
}

pub fn map_http_status_error(status: u16, body: &str, retry_after_secs: Option<u64>) -> AppError {
    if matches!(status, 401 | 403) {
        let detail = truncate_body(body, 200);
        if detail.is_empty() {
            AppError::auth(format!("HTTP {status}"))
        } else {
            AppError::auth(format!("HTTP {status}: {detail}"))
        }
    } else if status == 429 {
        let detail = truncate_body(body, 500);
        let hint = retry_after_secs
            .map(|s| format!(" (retry-after: {s}s)"))
            .unwrap_or_default();
        if detail.is_empty() {
            AppError::rate_limited(format!("HTTP 429{hint}"))
        } else {
            AppError::rate_limited(format!("HTTP 429{hint}: {detail}"))
        }
    } else {
        let detail = truncate_body(body, 500);
        if detail.is_empty() {
            AppError::http(format!("HTTP {status}"))
        } else {
            AppError::http(format!("HTTP {status}: {detail}"))
        }
    }
}

fn is_retryable_status(status: u16) -> bool {
    status == 429 || status == 408 || ((500..=599).contains(&status) && status != 501)
}

fn parse_retry_after_from_message(msg: &str) -> Option<u64> {
    let idx = msg.find("(retry-after: ")?;
    let rest = &msg[idx + "(retry-after: ".len()..];
    let end = rest.find("s)")?;
    rest[..end].trim().parse::<u64>().ok()
}

fn is_retryable_stream_err(err: &AppError) -> (bool, Option<u64>) {
    match err.code {
        "network" => (true, None),
        "rate_limited" => (true, parse_retry_after_from_message(&err.message)),
        "http" => {
            if let Some(rest) = err.message.strip_prefix("HTTP ") {
                let code_str: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
                if let Ok(status) = code_str.parse::<u16>() {
                    return (is_retryable_status(status), None);
                }
            }
            (false, None)
        }
        _ => (false, None),
    }
}

pub fn compute_backoff_delay(
    cfg: &RetryConfig,
    attempt: usize,
    retry_after_secs: Option<u64>,
) -> Duration {
    if let Some(secs) = retry_after_secs {
        let d = Duration::from_secs(secs);
        return if cfg.max_delay.is_zero() {
            d
        } else {
            d.min(cfg.max_delay)
        };
    }

    if cfg.base_delay.is_zero() {
        return Duration::ZERO;
    }

    let shift = (attempt as u32).min(20);
    let factor = 1u32.checked_shl(shift).unwrap_or(u32::MAX);
    let raw = cfg.base_delay.saturating_mul(factor);
    let capped = if cfg.max_delay.is_zero() {
        raw
    } else {
        raw.min(cfg.max_delay)
    };

    if cfg.jitter_ratio <= 0.0 {
        return capped;
    }

    let ratio = cfg.jitter_ratio.clamp(0.0, 1.0);
    let jitter_mul = 1.0 - ratio + fastrand::f64() * (2.0 * ratio);
    let jittered = Duration::from_secs_f64((capped.as_secs_f64() * jitter_mul).max(0.0));
    if cfg.max_delay.is_zero() {
        jittered
    } else {
        jittered.min(cfg.max_delay)
    }
}

async fn sleep_with_cancel(delay: Duration, cancel: &CancellationToken) -> AppResult<()> {
    if cancel.is_cancelled() {
        return Err(AppError::cancelled("Cancelled"));
    }
    if delay.is_zero() {
        tokio::task::yield_now().await;
        return if cancel.is_cancelled() {
            Err(AppError::cancelled("Cancelled"))
        } else {
            Ok(())
        };
    }
    tokio::select! {
        _ = cancel.cancelled() => Err(AppError::cancelled("Cancelled")),
        _ = tokio::time::sleep(delay) => Ok(()),
    }
}

pub async fn acquire_permit(
    limiter: &Arc<Semaphore>,
    cancel: &CancellationToken,
) -> AppResult<OwnedSemaphorePermit> {
    if cancel.is_cancelled() {
        return Err(AppError::cancelled("Cancelled"));
    }
    tokio::select! {
        _ = cancel.cancelled() => Err(AppError::cancelled("Cancelled")),
        res = Arc::clone(limiter).acquire_owned() => {
            res.map_err(|_| AppError::unknown("Provider concurrency limiter closed"))
        }
    }
}

pub async fn send_with_retry(
    transport: &dyn Transport,
    req: TransportRequest,
    retry: &RetryConfig,
    cancel: &CancellationToken,
) -> AppResult<TransportResponse> {
    for attempt in 0..=retry.max_retries {
        if cancel.is_cancelled() {
            return Err(AppError::cancelled("Cancelled"));
        }

        let res = tokio::select! {
            _ = cancel.cancelled() => return Err(AppError::cancelled("Cancelled")),
            r = transport.send(req.clone()) => r,
        };

        match res {
            Ok(resp) => {
                if (200..300).contains(&resp.status) {
                    return Ok(resp);
                }
                if matches!(resp.status, 401 | 403) {
                    return Err(map_http_status_error(resp.status, &resp.body_text(), None));
                }
                if is_retryable_status(resp.status) && attempt < retry.max_retries {
                    let retry_after = if resp.status == 429 {
                        resp.retry_after_secs()
                    } else {
                        None
                    };
                    let delay = compute_backoff_delay(retry, attempt, retry_after);
                    sleep_with_cancel(delay, cancel).await?;
                    continue;
                }
                return Err(map_http_status_error(
                    resp.status,
                    &resp.body_text(),
                    resp.retry_after_secs(),
                ));
            }
            Err(err) => {
                if err.code == "network" && attempt < retry.max_retries {
                    let delay = compute_backoff_delay(retry, attempt, None);
                    sleep_with_cancel(delay, cancel).await?;
                    continue;
                }
                return Err(err);
            }
        }
    }

    Err(AppError::unknown("Retry loop terminated unexpectedly"))
}

pub async fn send_stream_with_retry(
    transport: &dyn Transport,
    req: TransportRequest,
    retry: &RetryConfig,
    cancel: &CancellationToken,
) -> AppResult<ByteStream> {
    for attempt in 0..=retry.max_retries {
        if cancel.is_cancelled() {
            return Err(AppError::cancelled("Cancelled"));
        }

        match transport.send_stream(req.clone(), cancel.clone()).await {
            Ok(stream) => return Ok(stream),
            Err(err) => {
                if err.code == "auth" || err.code == "cancelled" {
                    return Err(err);
                }
                let (retryable, retry_after) = is_retryable_stream_err(&err);
                if retryable && attempt < retry.max_retries {
                    let delay = compute_backoff_delay(retry, attempt, retry_after);
                    sleep_with_cancel(delay, cancel).await?;
                    continue;
                }
                return Err(err);
            }
        }
    }

    Err(AppError::unknown("Stream retry loop terminated unexpectedly"))
}

pub struct LlmGateway {
    transport: Arc<dyn Transport>,
    retry: RetryConfig,
    default_concurrency: usize,
    limiters: Mutex<HashMap<String, Arc<Semaphore>>>,
}

impl LlmGateway {
    pub fn new(http: reqwest::Client) -> Self {
        Self {
            transport: Arc::new(DirectHttpTransport::new(http)),
            retry: RetryConfig::default(),
            default_concurrency: 5,
            limiters: Mutex::new(HashMap::new()),
        }
    }

    pub fn with_transport(
        transport: Arc<dyn Transport>,
        retry: RetryConfig,
        default_concurrency: usize,
    ) -> Self {
        Self {
            transport,
            retry,
            default_concurrency: default_concurrency.max(1),
            limiters: Mutex::new(HashMap::new()),
        }
    }

    pub fn transport(&self) -> &Arc<dyn Transport> {
        &self.transport
    }

    pub fn retry_config(&self) -> &RetryConfig {
        &self.retry
    }

    pub fn limiter_for(&self, provider_id: &str) -> Arc<Semaphore> {
        let mut map = self
            .limiters
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Arc::clone(
            map.entry(provider_id.to_string())
                .or_insert_with(|| Arc::new(Semaphore::new(self.default_concurrency))),
        )
    }

    pub fn provider_for(
        &self,
        cfg: &ProviderConfig,
        model_caps: HashMap<String, ModelCaps>,
    ) -> Arc<dyn ChatProvider> {
        let limiter = self.limiter_for(&cfg.id);
        let transport = Arc::clone(&self.transport);
        let retry = self.retry.clone();
        match cfg.kind {
            ProviderKind::Deepseek | ProviderKind::OpenaiCompatible => {
                Arc::new(OpenAICompatibleProvider::new(
                    cfg.id.clone(),
                    cfg.kind,
                    cfg.base_url.clone(),
                    cfg.api_key.clone(),
                    model_caps,
                    transport,
                    limiter,
                    retry,
                ))
            }
            ProviderKind::Anthropic => Arc::new(AnthropicProvider::new(
                cfg.id.clone(),
                cfg.base_url.clone(),
                cfg.api_key.clone(),
                model_caps,
                transport,
                limiter,
                retry,
            )),
            ProviderKind::Gemini => Arc::new(GeminiProvider::new(
                cfg.id.clone(),
                cfg.base_url.clone(),
                cfg.api_key.clone(),
                model_caps,
                transport,
                limiter,
                retry,
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Instant;

    use async_trait::async_trait;
    use bytes::Bytes;
    use tokio::sync::Barrier;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

    use super::*;
    use crate::llm::{ChatMessage, ChatRole, TextCompletionRequest};

    struct SequenceStatusResponder {
        calls: Arc<AtomicUsize>,
        responses: Vec<(u16, Option<&'static str>, String)>,
    }

    impl Respond for SequenceStatusResponder {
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
            Arc::new(DirectHttpTransport::new(reqwest::Client::new())),
            RetryConfig {
                max_retries: 2,
                base_delay: Duration::from_millis(5),
                max_delay: Duration::from_millis(25),
                jitter_ratio: 0.1,
            },
            5,
        )
    }

    fn cfg_for(id: &str, uri: &str) -> ProviderConfig {
        ProviderConfig {
            id: id.to_string(),
            kind: ProviderKind::OpenaiCompatible,
            base_url: uri.to_string(),
            api_key: "sk-test".to_string(),
        }
    }

    #[tokio::test]
    async fn retries_429_with_retry_after_and_5xx_then_succeeds() {
        let server = MockServer::start().await;
        let calls = Arc::new(AtomicUsize::new(0));
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(SequenceStatusResponder {
                calls: Arc::clone(&calls),
                responses: vec![
                    (429, Some("0"), "rate limited".to_string()),
                    (503, None, "unavailable".to_string()),
                    (
                        200,
                        None,
                        serde_json::json!({
                            "choices": [{"message": {"content": "recovered"}}],
                            "usage": {"prompt_tokens": 3, "completion_tokens": 2}
                        })
                        .to_string(),
                    ),
                ],
            })
            .expect(3)
            .mount(&server)
            .await;

        let gw = fast_gateway();
        let provider = gw.provider_for(&cfg_for("p1", &server.uri()), HashMap::new());
        let out = provider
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
            .unwrap();
        assert_eq!(out.content, "recovered");
        assert_eq!(calls.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn exhausted_429_returns_rate_limited_code() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(
                ResponseTemplate::new(429)
                    .insert_header("Retry-After", "0")
                    .set_body_string("too many requests"),
            )
            .expect(3)
            .mount(&server)
            .await;

        let gw = fast_gateway();
        let provider = gw.provider_for(&cfg_for("p1", &server.uri()), HashMap::new());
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
            .unwrap_err();
        assert_eq!(err.code, "rate_limited");
    }

    #[tokio::test]
    async fn auth_401_and_403_never_retry() {
        let server = MockServer::start().await;
        for status in [401u16, 403u16] {
            server.reset().await;
            Mock::given(method("POST"))
                .and(path("/chat/completions"))
                .respond_with(ResponseTemplate::new(status).set_body_string("denied"))
                .expect(1)
                .mount(&server)
                .await;

            let gw = fast_gateway();
            let provider = gw.provider_for(&cfg_for("p1", &server.uri()), HashMap::new());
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
                .unwrap_err();
            assert_eq!(err.code, "auth");
        }
    }

    #[tokio::test]
    async fn cancellation_aborts_retry_backoff_immediately() {
        struct CancelProbeTransport {
            attempts: Arc<AtomicUsize>,
            first_attempt_sent: Arc<tokio::sync::Notify>,
        }

        #[async_trait]
        impl Transport for CancelProbeTransport {
            async fn send(&self, _req: TransportRequest) -> AppResult<TransportResponse> {
                self.attempts.fetch_add(1, Ordering::SeqCst);
                self.first_attempt_sent.notify_one();
                Ok(TransportResponse {
                    status: 503,
                    headers: Vec::new(),
                    body: Bytes::from_static(b"down"),
                })
            }

            async fn send_stream(
                &self,
                _req: TransportRequest,
                _cancel: CancellationToken,
            ) -> AppResult<ByteStream> {
                unreachable!()
            }
        }

        let attempts = Arc::new(AtomicUsize::new(0));
        let first_attempt_sent = Arc::new(tokio::sync::Notify::new());
        let gw = LlmGateway::with_transport(
            Arc::new(CancelProbeTransport {
                attempts: Arc::clone(&attempts),
                first_attempt_sent: Arc::clone(&first_attempt_sent),
            }),
            RetryConfig {
                max_retries: 3,
                base_delay: Duration::from_secs(30),
                max_delay: Duration::from_secs(30),
                jitter_ratio: 0.0,
            },
            5,
        );
        let provider = gw.provider_for(&cfg_for("p1", "https://mock.local"), HashMap::new());
        let cancel = CancellationToken::new();
        let cancel_clone = cancel.clone();
        tokio::spawn(async move {
            first_attempt_sent.notified().await;
            tokio::task::yield_now().await;
            cancel_clone.cancel();
        });

        let started = Instant::now();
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
            .unwrap_err();
        assert_eq!(err.code, "cancelled");
        assert_eq!(attempts.load(Ordering::SeqCst), 1);
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    struct ConcurrencyProbeTransport {
        active_a: Arc<AtomicUsize>,
        max_a: Arc<AtomicUsize>,
        barrier_b: Arc<Barrier>,
    }

    #[async_trait]
    impl Transport for ConcurrencyProbeTransport {
        async fn send(&self, req: TransportRequest) -> AppResult<TransportResponse> {
            if req.url.contains("provider-a") {
                let cur = self.active_a.fetch_add(1, Ordering::SeqCst) + 1;
                self.max_a.fetch_max(cur, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(40)).await;
                self.active_a.fetch_sub(1, Ordering::SeqCst);
            } else {
                self.barrier_b.wait().await;
            }
            Ok(TransportResponse {
                status: 200,
                headers: vec![],
                body: Bytes::from(
                    serde_json::json!({
                        "choices": [{"message": {"content": "ok"}}]
                    })
                    .to_string(),
                ),
            })
        }

        async fn send_stream(
            &self,
            _req: TransportRequest,
            _cancel: CancellationToken,
        ) -> AppResult<ByteStream> {
            unreachable!()
        }
    }

    #[tokio::test]
    async fn per_provider_semaphore_bounds_concurrency_without_blocking_other_providers() {
        let active_a = Arc::new(AtomicUsize::new(0));
        let max_a = Arc::new(AtomicUsize::new(0));
        let barrier_b = Arc::new(Barrier::new(2));

        let gw = Arc::new(LlmGateway::with_transport(
            Arc::new(ConcurrencyProbeTransport {
                active_a: Arc::clone(&active_a),
                max_a: Arc::clone(&max_a),
                barrier_b: Arc::clone(&barrier_b),
            }),
            RetryConfig::no_retry(),
            2,
        ));

        let prov_a = gw.provider_for(&cfg_for("prov-a", "https://provider-a.local"), HashMap::new());
        let prov_b = gw.provider_for(&cfg_for("prov-b", "https://provider-b.local"), HashMap::new());

        let mut handles = Vec::new();
        for _ in 0..6 {
            let p = Arc::clone(&prov_a);
            handles.push(tokio::spawn(async move {
                p.complete_text(
                    TextCompletionRequest {
                        model: "m".to_string(),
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
                .unwrap();
            }));
        }
        for _ in 0..2 {
            let p = Arc::clone(&prov_b);
            handles.push(tokio::spawn(async move {
                p.complete_text(
                    TextCompletionRequest {
                        model: "m".to_string(),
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
                .unwrap();
            }));
        }

        for h in handles {
            h.await.unwrap();
        }
        assert!(max_a.load(Ordering::SeqCst) <= 2);
        assert_eq!(max_a.load(Ordering::SeqCst), 2);
    }
}
