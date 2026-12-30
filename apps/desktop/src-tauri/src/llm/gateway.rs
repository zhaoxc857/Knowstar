use std::collections::HashMap;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc};
use tokio_util::sync::CancellationToken;

use crate::error::{AppError, AppResult};
use crate::llm::anthropic::AnthropicProvider;
use crate::llm::gemini::GeminiProvider;
use crate::llm::openai_compat::OpenAICompatibleProvider;
use crate::llm::repair::complete_json_with_repair_opts;
use crate::llm::transport::{ByteStream, DirectHttpTransport, Transport, TransportRequest, TransportResponse};
use crate::llm::{
    ChatMessage, ChatProvider, ChatRole, CompletionResponse, ModelCaps, TextCompletionRequest,
    ToolCall, ToolChatMessage, ToolChoice, ToolCompletionRequest, ToolCompletionResponse,
    ToolStreamEvent, emit_tool_completion_as_stream_events,
};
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
    let jitter_mul = 1.0 - ratio + jitter_unit_f64() * (2.0 * ratio);
    let jittered = Duration::from_secs_f64((capped.as_secs_f64() * jitter_mul).max(0.0));
    if cfg.max_delay.is_zero() {
        jittered
    } else {
        jittered.min(cfg.max_delay)
    }
}

fn jitter_unit_f64() -> f64 {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
    let bits = hasher.finish() >> 11;
    (bits as f64) * (1.0 / ((1u64 << 53) as f64))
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
    send_with_retry_inner(transport, None, req, retry, cancel).await
}

pub async fn send_with_retry_limited(
    transport: &dyn Transport,
    limiter: &Arc<Semaphore>,
    req: TransportRequest,
    retry: &RetryConfig,
    cancel: &CancellationToken,
) -> AppResult<TransportResponse> {
    send_with_retry_inner(transport, Some(limiter), req, retry, cancel).await
}

async fn send_with_retry_inner(
    transport: &dyn Transport,
    limiter: Option<&Arc<Semaphore>>,
    req: TransportRequest,
    retry: &RetryConfig,
    cancel: &CancellationToken,
) -> AppResult<TransportResponse> {
    for attempt in 0..=retry.max_retries {
        if cancel.is_cancelled() {
            return Err(AppError::cancelled("Cancelled"));
        }

        let permit = match limiter {
            Some(lim) => Some(acquire_permit(lim, cancel).await?),
            None => None,
        };

        let res = tokio::select! {
            _ = cancel.cancelled() => return Err(AppError::cancelled("Cancelled")),
            r = transport.send(req.clone()) => r,
        };
        // Always release the concurrency slot before inspecting status or sleeping in backoff.
        drop(permit);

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

pub async fn send_stream_with_retry_limited(
    transport: &dyn Transport,
    limiter: &Arc<Semaphore>,
    req: TransportRequest,
    retry: &RetryConfig,
    cancel: &CancellationToken,
) -> AppResult<(ByteStream, OwnedSemaphorePermit)> {
    for attempt in 0..=retry.max_retries {
        if cancel.is_cancelled() {
            return Err(AppError::cancelled("Cancelled"));
        }

        let permit = acquire_permit(limiter, cancel).await?;
        match transport.send_stream(req.clone(), cancel.clone()).await {
            Ok(stream) => return Ok((stream, permit)),
            Err(err) => {
                // Release semaphore slot immediately before backoff sleep.
                drop(permit);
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

#[derive(Debug, Clone)]
pub struct CircuitBreakerConfig {
    pub failure_threshold: u32,
    pub cooldown: Duration,
}

impl Default for CircuitBreakerConfig {
    fn default() -> Self {
        Self {
            failure_threshold: 3,
            cooldown: Duration::from_secs(60),
        }
    }
}

#[derive(Debug, Clone, Default)]
struct ProviderCircuitState {
    consecutive_failures: u32,
    open_until: Option<Instant>,
}

/// Returns true for transient provider/transport failures (429 rate limit, network error,
/// 408/5xx HTTP status) eligible for circuit-breaker tracking and automatic failover.
/// Never fails over on auth (401/403), cancellation, invalid input, or budget_exceeded.
pub fn is_failover_eligible_error(err: &AppError) -> bool {
    let (retryable, _) = is_retryable_stream_err(err);
    retryable
}

type BudgetCheck = Arc<dyn Fn() -> AppResult<()> + Send + Sync>;

/// Run after queueing, immediately before *each* network attempt. Discovery
/// GETs never generate tokens and must remain available to reconfigure models.
struct MeteredTransport {
    inner: Arc<dyn Transport>,
    check: BudgetCheck,
}

#[async_trait::async_trait]
impl Transport for MeteredTransport {
    async fn send(&self, req: TransportRequest) -> AppResult<TransportResponse> {
        if req.method == super::transport::TransportMethod::Post {
            (self.check)()?;
        }
        self.inner.send(req).await
    }

    async fn send_stream(
        &self,
        req: TransportRequest,
        cancel: CancellationToken,
    ) -> AppResult<ByteStream> {
        (self.check)()?;
        self.inner.send_stream(req, cancel).await
    }
}

/// One instance belongs to one confirmed subrequest. Provider-specific fallbacks
/// (JSON mode, endpoint aliases, etc.) also go through this gate.
#[derive(Default)]
pub(super) struct ReviewSendGate(AtomicBool);

impl ReviewSendGate {
    pub(super) fn claim(&self) -> AppResult<()> {
        if self.0.swap(true, std::sync::atomic::Ordering::AcqRel) {
            return Err(AppError::new(
                "review_confirmation_required",
                "Review request already attempted",
            ));
        }
        Ok(())
    }
}

struct ReviewTransport {
    inner: AppResult<Arc<dyn Transport>>,
    gate: ReviewSendGate,
}

#[async_trait::async_trait]
impl Transport for ReviewTransport {
    async fn send(&self, req: TransportRequest) -> AppResult<TransportResponse> {
        if req.method == super::transport::TransportMethod::Post {
            self.gate.claim()?;
        }
        self.inner.as_ref().map_err(Clone::clone)?.send(req).await
    }

    async fn send_stream(
        &self,
        req: TransportRequest,
        cancel: CancellationToken,
    ) -> AppResult<ByteStream> {
        self.gate.claim()?;
        self.inner.as_ref().map_err(Clone::clone)?.send_stream(req, cancel).await
    }
}

pub struct LlmGateway {
    transport: Arc<dyn Transport>,
    review_transport: AppResult<Arc<dyn Transport>>,
    budget_check: Option<BudgetCheck>,
    chatgpt_store: Arc<dyn crate::secrets::SecretStore>,
    chatgpt_http: std::sync::OnceLock<AppResult<reqwest::Client>>,
    retry: RetryConfig,
    default_concurrency: usize,
    limiters: Mutex<HashMap<String, Arc<Semaphore>>>,
    circuit_breaker: CircuitBreakerConfig,
    circuits: Mutex<HashMap<String, ProviderCircuitState>>,
}

impl LlmGateway {
    pub fn new(http: reqwest::Client) -> Self {
        Self {
            transport: Arc::new(DirectHttpTransport::new(http)),
            // Never forward a confirmed POST to a redirect or replay at the HTTP layer.
            review_transport: crate::http_client_builder()
                .redirect(reqwest::redirect::Policy::none())
                .retry(reqwest::retry::never())
                .connect_timeout(Duration::from_secs(15))
                .build()
                .map(|client| Arc::new(DirectHttpTransport::new(client)) as Arc<dyn Transport>)
                .map_err(|_| AppError::network("Cannot initialize the review client")),
            budget_check: None,
            chatgpt_store: Arc::new(crate::secrets::MemoryStore::new()),
            chatgpt_http: std::sync::OnceLock::new(),
            retry: RetryConfig::default(),
            default_concurrency: 5,
            limiters: Mutex::new(HashMap::new()),
            circuit_breaker: CircuitBreakerConfig::default(),
            circuits: Mutex::new(HashMap::new()),
        }
    }

    pub fn with_transport(
        transport: Arc<dyn Transport>,
        retry: RetryConfig,
        default_concurrency: usize,
    ) -> Self {
        Self {
            review_transport: Ok(Arc::clone(&transport)),
            transport,
            budget_check: None,
            chatgpt_store: Arc::new(crate::secrets::MemoryStore::new()),
            chatgpt_http: std::sync::OnceLock::new(),
            retry,
            default_concurrency: default_concurrency.max(1),
            limiters: Mutex::new(HashMap::new()),
            circuit_breaker: CircuitBreakerConfig::default(),
            circuits: Mutex::new(HashMap::new()),
        }
    }

    pub(crate) fn with_chatgpt_store(mut self, store: Arc<dyn crate::secrets::SecretStore>) -> Self {
        self.chatgpt_store = store;
        self
    }

    pub fn with_budget_check(
        mut self,
        check: impl Fn() -> AppResult<()> + Send + Sync + 'static,
    ) -> Self {
        self.budget_check = Some(Arc::new(check));
        self
    }

    pub fn with_circuit_breaker(mut self, cfg: CircuitBreakerConfig) -> Self {
        self.circuit_breaker = CircuitBreakerConfig {
            failure_threshold: cfg.failure_threshold.max(1),
            cooldown: cfg.cooldown,
        };
        self
    }

    pub fn is_provider_circuit_open(&self, provider_id: &str) -> bool {
        let mut map = self
            .circuits
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(state) = map.get_mut(provider_id) else {
            return false;
        };
        if let Some(until) = state.open_until {
            if Instant::now() < until {
                return true;
            }
            // Cooldown elapsed: allow half-open probe
            state.open_until = None;
            state.consecutive_failures = 0;
        }
        false
    }

    pub fn record_provider_success(&self, provider_id: &str) {
        let mut map = self
            .circuits
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        map.remove(provider_id);
    }

    pub fn record_provider_failure(&self, provider_id: &str, err: &AppError) {
        if !is_failover_eligible_error(err) {
            return;
        }
        let mut map = self
            .circuits
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let entry = map.entry(provider_id.to_string()).or_default();
        entry.consecutive_failures = entry.consecutive_failures.saturating_add(1);
        if entry.consecutive_failures >= self.circuit_breaker.failure_threshold {
            let until = Instant::now() + self.circuit_breaker.cooldown;
            entry.open_until = Some(until);
            log::warn!(
                "Circuit breaker opened for provider '{}' after {} consecutive transient failures (cooldown={}s)",
                provider_id,
                entry.consecutive_failures,
                self.circuit_breaker.cooldown.as_secs()
            );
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
        self.provider_with_retry(cfg, model_caps, self.retry.clone())
    }

    pub(crate) fn provider_with_retry(
        &self,
        cfg: &ProviderConfig,
        model_caps: HashMap<String, ModelCaps>,
        retry: RetryConfig,
    ) -> Arc<dyn ChatProvider> {
        self.build_provider(cfg, model_caps, retry, false, None)
    }

    pub(crate) fn provider_for_schema(
        &self,
        cfg: &ProviderConfig,
        model_caps: HashMap<String, ModelCaps>,
        schema: serde_json::Value,
    ) -> Arc<dyn ChatProvider> {
        self.build_provider(cfg, model_caps, self.retry.clone(), false, Some(schema))
    }

    /// Construct only after the caller validates the frozen model, consent and receipt.
    /// Never share this provider between separate authorized subrequests.
    pub fn provider_for_review(
        &self,
        cfg: &ProviderConfig,
        model_caps: HashMap<String, ModelCaps>,
    ) -> Arc<dyn ChatProvider> {
        self.provider_for_review_schema(cfg, model_caps, None)
    }

    pub(crate) fn provider_for_review_schema(
        &self,
        cfg: &ProviderConfig,
        model_caps: HashMap<String, ModelCaps>,
        schema: Option<serde_json::Value>,
    ) -> Arc<dyn ChatProvider> {
        self.build_provider(cfg, model_caps, RetryConfig::no_retry(), true, schema)
    }

    fn build_provider(
        &self,
        cfg: &ProviderConfig,
        model_caps: HashMap<String, ModelCaps>,
        retry: RetryConfig,
        review: bool,
        schema: Option<serde_json::Value>,
    ) -> Arc<dyn ChatProvider> {
        let limiter = self.limiter_for(&cfg.id);
        let mut transport: Arc<dyn Transport> = if review {
            Arc::new(ReviewTransport {
                inner: self.review_transport.clone(),
                gate: ReviewSendGate::default(),
            })
        } else {
            Arc::clone(&self.transport)
        };
        if let Some(check) = &self.budget_check
            && !crate::providers::budget_exempt(cfg)
        {
            transport = Arc::new(MeteredTransport {
                inner: transport,
                check: Arc::clone(check),
            });
        }
        match cfg.kind {
            ProviderKind::Chatgpt => {
                let provider = crate::llm::chatgpt::ChatGptProvider::new(
                    cfg.id.clone(),
                    Arc::clone(&self.chatgpt_store),
                    model_caps,
                    limiter,
                    self.budget_check.clone(),
                    self.chatgpt_http.get_or_init(super::chatgpt::ChatGptProvider::http_client).clone(),
                );
                Arc::new(if review { provider.for_review() } else { provider })
            }
            ProviderKind::Deepseek | ProviderKind::OpenaiCompatible | ProviderKind::Local => {
                Arc::new(OpenAICompatibleProvider::new(
                    cfg.id.clone(),
                    cfg.kind,
                    cfg.base_url.clone(),
                    cfg.api_key.clone(),
                    model_caps,
                    transport,
                    limiter,
                    retry,
                ).with_review_validation(review).with_response_schema(schema))
            }
            ProviderKind::Anthropic => Arc::new(AnthropicProvider::new(
                cfg.id.clone(),
                cfg.base_url.clone(),
                cfg.api_key.clone(),
                model_caps,
                transport,
                limiter,
                retry,
            ).with_review_validation(review)),
            ProviderKind::Gemini => Arc::new(GeminiProvider::new(
                cfg.id.clone(),
                cfg.base_url.clone(),
                cfg.api_key.clone(),
                model_caps,
                transport,
                limiter,
                retry,
            ).with_review_validation(review)),
        }
    }

    /// Executes a tool-enabled completion using native provider function calling when supported,
    /// transparently falling back to structured JSON-action dispatch via `complete_json_with_repair`
    /// when `caps.tools` is false or the provider rejects native tool calling with HTTP 400/422.
    pub async fn complete_with_tools(
        &self,
        provider: &dyn ChatProvider,
        req: ToolCompletionRequest,
        cancel: CancellationToken,
    ) -> AppResult<ToolCompletionResponse> {
        let caps = provider.capabilities(&req.model);

        if caps.tools {
            match provider.complete_with_tools(req.clone(), cancel.clone()).await {
                Ok(resp) => return Ok(resp),
                Err(err) if is_unsupported_tools_error(&err) => {
                    log::info!(
                        "Native tool calling unsupported for provider '{}' model '{}' ({}); falling back to JSON-action dispatch",
                        provider.id(),
                        req.model,
                        err.message
                    );
                }
                Err(err) => return Err(err),
            }
        }

        complete_with_tools_json_fallback(provider, &req, caps.json, &cancel).await
    }

    /// Streams a tool-enabled completion via provider SSE (`stream_with_tools`), emitting live
    /// reasoning, text, and tool call deltas while accumulating the final `ToolCompletionResponse`.
    /// Transparently falls back to `complete_with_tools` (and JSON-action dispatch when `caps.tools`
    /// is false or unsupported by the upstream endpoint).
    pub async fn stream_with_tools(
        &self,
        provider: &dyn ChatProvider,
        req: ToolCompletionRequest,
        cancel: CancellationToken,
        tx: mpsc::UnboundedSender<ToolStreamEvent>,
    ) -> AppResult<ToolCompletionResponse> {
        if cancel.is_cancelled() {
            return Err(AppError::cancelled("Cancelled"));
        }

        let caps = provider.capabilities(&req.model);
        if caps.tools {
            let (inner_tx, mut inner_rx) = mpsc::unbounded_channel();
            let mut emitted_any = false;
            let fwd = async {
                while let Some(ev) = inner_rx.recv().await {
                    if matches!(
                        ev,
                        ToolStreamEvent::TextDelta(_)
                            | ToolStreamEvent::ReasoningDelta(_)
                            | ToolStreamEvent::ToolCallDelta { .. }
                    ) {
                        emitted_any = true;
                    }
                    let _ = tx.send(ev);
                }
            };
            let (stream_res, ()) = tokio::join!(
                provider.stream_with_tools(req.clone(), cancel.clone(), inner_tx),
                fwd
            );
            match stream_res {
                Ok(resp) => return Ok(resp),
                Err(err) if !emitted_any && is_unsupported_tools_error(&err) => {
                    log::info!(
                        "Streaming tool calling unsupported for provider '{}' model '{}' ({}); falling back to complete_with_tools",
                        provider.id(),
                        req.model,
                        err.message
                    );
                    let resp = self.complete_with_tools(provider, req, cancel).await?;
                    emit_tool_completion_as_stream_events(&resp, &tx);
                    return Ok(resp);
                }
                Err(err) => return Err(err),
            }
        }

        // When `caps.tools` is false and no tool calling is needed on this turn, stream plain text
        // via `stream_with_tools` with empty tools (which also handles non-SSE JSON proxies and
        // falls back cleanly if streaming is unsupported).
        if req.tools.is_empty() || matches!(req.tool_choice, ToolChoice::None) {
            let plain_msgs: Vec<ToolChatMessage> = convert_tool_messages_to_plain(&req.messages)
                .into_iter()
                .map(ToolChatMessage::from)
                .collect();
            let plain_req = ToolCompletionRequest {
                model: req.model.clone(),
                messages: plain_msgs,
                tools: Vec::new(),
                tool_choice: ToolChoice::None,
                temperature: req.temperature,
                max_tokens: req.max_tokens,
            };
            let (inner_tx, mut inner_rx) = mpsc::unbounded_channel();
            let mut emitted_any = false;
            let fwd = async {
                while let Some(ev) = inner_rx.recv().await {
                    if matches!(
                        ev,
                        ToolStreamEvent::TextDelta(_)
                            | ToolStreamEvent::ReasoningDelta(_)
                            | ToolStreamEvent::ToolCallDelta { .. }
                    ) {
                        emitted_any = true;
                    }
                    let _ = tx.send(ev);
                }
            };
            let (stream_res, ()) = tokio::join!(
                provider.stream_with_tools(plain_req, cancel.clone(), inner_tx),
                fwd
            );
            match stream_res {
                Ok(resp) => return Ok(resp),
                Err(err) if !emitted_any && is_unsupported_tools_error(&err) => {
                    log::info!(
                        "Plain stream fallback failed before output for provider '{}' ({}); falling back to complete_with_tools",
                        provider.id(),
                        err.message
                    );
                }
                Err(err) => return Err(err),
            }
        }

        let resp = complete_with_tools_json_fallback(provider, &req, caps.json, &cancel).await?;
        emit_tool_completion_as_stream_events(&resp, &tx);
        Ok(resp)
    }

    /// One approved generation, without a second generation for tool fallback
    /// or JSON repair. Fit the actual JSON protocol before sending it.
    pub(crate) async fn single_tool_turn(
        &self,
        provider: &dyn ChatProvider,
        mut req: ToolCompletionRequest,
        window: u32,
        remaining: u64,
        cancel: CancellationToken,
    ) -> AppResult<(ToolCompletionResponse, usize)> {
        if cancel.is_cancelled() {
            return Err(AppError::cancelled("Cancelled"));
        }
        let caps = provider.capabilities(&req.model);
        let result = if caps.tools || req.tools.is_empty() {
            let used = crate::llm::fit_tool_request(&mut req, window, remaining)?;
            let (tx, mut rx) = mpsc::unbounded_channel();
            let (stream, ()) = tokio::join!(
                provider.stream_with_tools(req, cancel, tx),
                async { while rx.recv().await.is_some() {} }
            );
            stream.map(|response| (response, used))
        } else {
            let mut plain = ToolCompletionRequest {
                model: req.model.clone(),
                messages: build_json_action_fallback_messages(&req)
                    .into_iter()
                    .map(ToolChatMessage::from)
                    .collect(),
                tools: Vec::new(),
                tool_choice: ToolChoice::None,
                temperature: req.temperature,
                max_tokens: req.max_tokens,
            };
            let used = crate::llm::fit_tool_request(&mut plain, window, remaining)?;
            let text_req = TextCompletionRequest {
                model: plain.model,
                messages: convert_tool_messages_to_plain(&plain.messages),
                json_mode: caps.json,
                temperature: plain.temperature,
                max_tokens: plain.max_tokens,
            };
            provider.complete_text(text_req, cancel).await.and_then(|resp| {
                let names: Vec<_> = req.tools.iter().map(|t| t.name.as_str()).collect();
                let candidate = crate::llm::repair::extract_json_str(&resp.content);
                // Preserve usage on malformed proposals. No tool and no final
                // question means the caller will reject the proposal.
                let action = parse_json_action_payload(candidate, &names, &req.tool_choice)
                    .unwrap_or_else(|_| ParsedJsonAction::Final(String::new()));
                action_response(action, resp.usage.unwrap_or_default()).map(|r| (r, used))
            })
        };
        match &result {
            Ok(_) => self.record_provider_success(provider.id()),
            Err(error) => self.record_provider_failure(provider.id(), error),
        }
        result
    }

    /// Executes `complete_text` with per-provider circuit breaking and automatic failover to
    /// an optional backup `(provider, model)` on transient 429/5xx/network errors.
    /// Returns `(response, used_fallback)`.
    pub async fn complete_text_with_failover(
        &self,
        primary: &dyn ChatProvider,
        fallback: Option<(&dyn ChatProvider, &str)>,
        req: TextCompletionRequest,
        cancel: CancellationToken,
    ) -> AppResult<(CompletionResponse, bool)> {
        if let Some((fb_prov, fb_model)) = fallback
            && self.is_provider_circuit_open(primary.id())
        {
            log::warn!(
                "Circuit open for primary provider '{}'; routing directly to fallback '{}' ({})",
                primary.id(),
                fb_prov.id(),
                fb_model
            );
            let mut fb_req = req;
            fb_req.model = fb_model.to_string();
            let res = fb_prov.complete_text(fb_req, cancel).await;
            match &res {
                Ok(_) => self.record_provider_success(fb_prov.id()),
                Err(e) => self.record_provider_failure(fb_prov.id(), e),
            }
            return res.map(|r| (r, true));
        }

        match primary.complete_text(req.clone(), cancel.clone()).await {
            Ok(resp) => {
                self.record_provider_success(primary.id());
                Ok((resp, false))
            }
            Err(err) => {
                self.record_provider_failure(primary.id(), &err);
                if is_failover_eligible_error(&err)
                    && let Some((fb_prov, fb_model)) = fallback
                {
                    log::warn!(
                        "Primary provider '{}' failed with transient error ({}: {}); failing over to '{}' ({})",
                        primary.id(),
                        err.code,
                        err.message,
                        fb_prov.id(),
                        fb_model
                    );
                    let mut fb_req = req;
                    fb_req.model = fb_model.to_string();
                    let res = fb_prov.complete_text(fb_req, cancel).await;
                    match &res {
                        Ok(_) => self.record_provider_success(fb_prov.id()),
                        Err(e) => self.record_provider_failure(fb_prov.id(), e),
                    }
                    return res.map(|r| (r, true));
                }
                Err(err)
            }
        }
    }

    /// Executes `complete_with_tools` with circuit breaking and automatic failover to an optional
    /// backup `(provider, model)` on transient errors. Returns `(response, used_fallback)`.
    pub async fn complete_with_tools_with_failover(
        &self,
        primary: &dyn ChatProvider,
        fallback: Option<(&dyn ChatProvider, &str)>,
        req: ToolCompletionRequest,
        cancel: CancellationToken,
    ) -> AppResult<(ToolCompletionResponse, bool)> {
        if let Some((fb_prov, fb_model)) = fallback
            && self.is_provider_circuit_open(primary.id())
        {
            log::warn!(
                "Circuit open for primary provider '{}'; routing tool completion to fallback '{}' ({})",
                primary.id(),
                fb_prov.id(),
                fb_model
            );
            let mut fb_req = req;
            fb_req.model = fb_model.to_string();
            let res = self.complete_with_tools(fb_prov, fb_req, cancel).await;
            match &res {
                Ok(_) => self.record_provider_success(fb_prov.id()),
                Err(e) => self.record_provider_failure(fb_prov.id(), e),
            }
            return res.map(|r| (r, true));
        }

        match self
            .complete_with_tools(primary, req.clone(), cancel.clone())
            .await
        {
            Ok(resp) => {
                self.record_provider_success(primary.id());
                Ok((resp, false))
            }
            Err(err) => {
                self.record_provider_failure(primary.id(), &err);
                if is_failover_eligible_error(&err)
                    && let Some((fb_prov, fb_model)) = fallback
                {
                    log::warn!(
                        "Primary provider '{}' tool completion failed ({}: {}); failing over to '{}' ({})",
                        primary.id(),
                        err.code,
                        err.message,
                        fb_prov.id(),
                        fb_model
                    );
                    let mut fb_req = req;
                    fb_req.model = fb_model.to_string();
                    let res = self.complete_with_tools(fb_prov, fb_req, cancel).await;
                    match &res {
                        Ok(_) => self.record_provider_success(fb_prov.id()),
                        Err(e) => self.record_provider_failure(fb_prov.id(), e),
                    }
                    return res.map(|r| (r, true));
                }
                Err(err)
            }
        }
    }

    /// Executes `stream_with_tools` with circuit breaking and automatic failover to an optional
    /// backup `(provider, model)` when the primary circuit is open or fails transiently BEFORE
    /// emitting any stream output deltas. Returns `(response, used_fallback)`.
    pub async fn stream_with_tools_with_failover(
        &self,
        primary: &dyn ChatProvider,
        fallback: Option<(&dyn ChatProvider, &str)>,
        req: ToolCompletionRequest,
        cancel: CancellationToken,
        tx: mpsc::UnboundedSender<ToolStreamEvent>,
    ) -> AppResult<(ToolCompletionResponse, bool)> {
        if let Some((fb_prov, fb_model)) = fallback
            && self.is_provider_circuit_open(primary.id())
        {
            log::warn!(
                "Circuit open for primary provider '{}'; routing tool stream to fallback '{}' ({})",
                primary.id(),
                fb_prov.id(),
                fb_model
            );
            let mut fb_req = req;
            fb_req.model = fb_model.to_string();
            let res = self.stream_with_tools(fb_prov, fb_req, cancel, tx).await;
            match &res {
                Ok(_) => self.record_provider_success(fb_prov.id()),
                Err(e) => self.record_provider_failure(fb_prov.id(), e),
            }
            return res.map(|r| (r, true));
        }

        let (inner_tx, mut inner_rx) = mpsc::unbounded_channel();
        let mut emitted_any = false;
        let fwd = async {
            while let Some(ev) = inner_rx.recv().await {
                if matches!(
                    ev,
                    ToolStreamEvent::TextDelta(_)
                        | ToolStreamEvent::ReasoningDelta(_)
                        | ToolStreamEvent::ToolCallDelta { .. }
                ) {
                    emitted_any = true;
                }
                let _ = tx.send(ev);
            }
        };
        let (primary_res, ()) = tokio::join!(
            self.stream_with_tools(primary, req.clone(), cancel.clone(), inner_tx),
            fwd
        );

        match primary_res {
            Ok(resp) => {
                self.record_provider_success(primary.id());
                Ok((resp, false))
            }
            Err(err) => {
                self.record_provider_failure(primary.id(), &err);
                if !emitted_any
                    && is_failover_eligible_error(&err)
                    && let Some((fb_prov, fb_model)) = fallback
                {
                    log::warn!(
                        "Primary provider '{}' stream failed before output ({}: {}); failing over to '{}' ({})",
                        primary.id(),
                        err.code,
                        err.message,
                        fb_prov.id(),
                        fb_model
                    );
                    let mut fb_req = req;
                    fb_req.model = fb_model.to_string();
                    let res = self.stream_with_tools(fb_prov, fb_req, cancel, tx).await;
                    match &res {
                        Ok(_) => self.record_provider_success(fb_prov.id()),
                        Err(e) => self.record_provider_failure(fb_prov.id(), e),
                    }
                    return res.map(|r| (r, true));
                }
                Err(err)
            }
        }
    }
}

pub fn is_unsupported_tools_error(err: &AppError) -> bool {
    if err.code == "tools_unsupported" || err.code == "stream_unsupported" {
        return true;
    }
    if err.code != "http" {
        return false;
    }
    if !(err.message.starts_with("HTTP 400") || err.message.starts_with("HTTP 422")) {
        return false;
    }
    let lower = err.message.to_ascii_lowercase();
    const FATAL_NON_TOOL_MARKERS: &[&str] = &[
        "context_length",
        "maximum context",
        "token limit",
        "model_not_found",
        "does not exist",
        "insufficient_quota",
        "billing",
        "content_filter",
        "safety",
    ];
    !FATAL_NON_TOOL_MARKERS
        .iter()
        .any(|marker| lower.contains(marker))
}

enum ParsedJsonAction {
    ToolCalls(Vec<ToolCall>),
    Final(String),
}

fn convert_tool_messages_to_plain(messages: &[ToolChatMessage]) -> Vec<ChatMessage> {
    messages
        .iter()
        .map(|msg| match msg.role {
            ChatRole::System => ChatMessage::system(msg.content.clone()),
            ChatRole::User => ChatMessage::user(msg.content.clone()),
            ChatRole::Assistant => {
                if let Some(calls) = msg.tool_calls.as_ref().filter(|c| !c.is_empty()) {
                    if calls.len() == 1 {
                        let tc = &calls[0];
                        let args: serde_json::Value = serde_json::from_str(&tc.arguments_json)
                            .unwrap_or_else(|_| serde_json::json!({}));
                        ChatMessage::assistant(
                            serde_json::json!({
                                "action": "tool_call",
                                "tool_name": tc.name,
                                "arguments": args,
                            })
                            .to_string(),
                        )
                    } else {
                        let wire_calls: Vec<serde_json::Value> = calls
                            .iter()
                            .map(|tc| {
                                let args: serde_json::Value =
                                    serde_json::from_str(&tc.arguments_json)
                                        .unwrap_or_else(|_| serde_json::json!({}));
                                serde_json::json!({
                                    "tool_name": tc.name,
                                    "arguments": args,
                                })
                            })
                            .collect();
                        ChatMessage::assistant(
                            serde_json::json!({
                                "action": "tool_call",
                                "tool_calls": wire_calls,
                            })
                            .to_string(),
                        )
                    }
                } else {
                    ChatMessage::assistant(msg.content.clone())
                }
            }
            ChatRole::Tool => {
                let name = msg.name.as_deref().unwrap_or("tool");
                let call_id = msg.tool_call_id.as_deref().unwrap_or("");
                let status = if msg.is_error == Some(true) {
                    "error"
                } else {
                    "ok"
                };
                ChatMessage::user(format!(
                    "[Tool Result | tool={name} | call_id={call_id} | status={status}]\n{}",
                    msg.content
                ))
            }
        })
        .collect()
}

fn build_json_action_fallback_messages(req: &ToolCompletionRequest) -> Vec<ChatMessage> {
    let tools_spec: Vec<serde_json::Value> = req
        .tools
        .iter()
        .map(|t| {
            serde_json::json!({
                "name": t.name,
                "description": t.description,
                "parameters": t.parameters_schema,
            })
        })
        .collect();
    let tools_json =
        serde_json::to_string_pretty(&tools_spec).unwrap_or_else(|_| "[]".to_string());

    let choice_directive = match &req.tool_choice {
        ToolChoice::Auto => {
            "You may either invoke one of the available tools (`action: \"tool_call\"`) OR produce your final answer (`action: \"final\"`).".to_string()
        }
        ToolChoice::Required => {
            "You MUST invoke a tool now (`action: \"tool_call\"`); do NOT return `action: \"final\"` on this turn.".to_string()
        }
        ToolChoice::None => {
            "Do NOT call any tool on this turn; you MUST return `action: \"final\"`.".to_string()
        }
        ToolChoice::Specific(name) => {
            format!(
                "You MUST call the exact tool \"{name}\" now (`action: \"tool_call\"`, `tool_name: \"{name}\"`)."
            )
        }
    };

    let protocol_prompt = format!(
        "Tool-Calling JSON Action Protocol (strict JSON output only; no markdown fences or prose):\n\
         {choice_directive}\n\
         Available tools:\n\
         {tools_json}\n\n\
         Respond with EXACTLY ONE JSON object matching one of these two shapes:\n\
         1. Call a tool:\n\
            {{\"action\":\"tool_call\",\"tool_name\":\"<exact tool name>\",\"arguments\":{{...}}}}\n\
         2. Finish without calling a tool:\n\
            {{\"action\":\"final\",\"content\":\"<your complete response>\"}}"
    );

    let mut plain = convert_tool_messages_to_plain(&req.messages);
    if let Some(first_sys) = plain.iter_mut().find(|m| m.role == ChatRole::System) {
        if first_sys.content.trim().is_empty() {
            first_sys.content = protocol_prompt;
        } else {
            first_sys.content = format!("{}\n\n{protocol_prompt}", first_sys.content);
        }
    } else {
        plain.insert(0, ChatMessage::system(protocol_prompt));
    }
    plain
}

fn parse_json_action_payload(
    raw: &str,
    allowed_tool_names: &[&str],
    tool_choice: &ToolChoice,
) -> Result<ParsedJsonAction, String> {
    let val: serde_json::Value =
        serde_json::from_str(raw).map_err(|e| format!("Invalid JSON: {e}"))?;
    let obj = val
        .as_object()
        .ok_or_else(|| "Expected a top-level JSON object".to_string())?;
    let action = obj
        .get("action")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .ok_or_else(|| "Missing string field 'action' ('tool_call' or 'final')".to_string())?;

    match action {
        "tool_call" => {
            if matches!(tool_choice, ToolChoice::None) {
                return Err(
                    "Tool calls are disabled for this turn (tool_choice=none); return {\"action\":\"final\",\"content\":\"...\"}."
                        .to_string(),
                );
            }

            let mut parsed_calls = Vec::new();
            if let Some(arr) = obj.get("tool_calls").and_then(|v| v.as_array()) {
                for (idx, item) in arr.iter().enumerate() {
                    let item_obj = item
                        .as_object()
                        .ok_or_else(|| format!("tool_calls[{idx}] must be an object"))?;
                    let tool_name = item_obj
                        .get("tool_name")
                        .or_else(|| item_obj.get("name"))
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| format!("tool_calls[{idx}] missing non-empty 'tool_name'"))?;
                    let args = item_obj
                        .get("arguments")
                        .cloned()
                        .unwrap_or_else(|| serde_json::json!({}));
                    parsed_calls.push((tool_name.to_string(), args));
                }
            } else {
                let tool_name = obj
                    .get("tool_name")
                    .or_else(|| obj.get("name"))
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        "Missing non-empty string field 'tool_name' for action='tool_call'"
                            .to_string()
                    })?;
                let args = obj
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| serde_json::json!({}));
                parsed_calls.push((tool_name.to_string(), args));
            }

            if parsed_calls.is_empty() {
                return Err("action='tool_call' must specify at least one tool call".to_string());
            }

            let turn_uid = uuid::Uuid::now_v7().simple().to_string();
            let mut calls = Vec::with_capacity(parsed_calls.len());
            for (idx, (tool_name, args)) in parsed_calls.into_iter().enumerate() {
                if !allowed_tool_names.iter().any(|allowed| *allowed == tool_name) {
                    return Err(format!(
                        "Unknown tool_name '{tool_name}'. Allowed tools: {}",
                        allowed_tool_names.join(", ")
                    ));
                }
                if let ToolChoice::Specific(expected) = tool_choice
                    && tool_name != *expected
                {
                    return Err(format!(
                        "Expected specific tool_name '{expected}', got '{tool_name}'"
                    ));
                }
                if !args.is_object() {
                    return Err(format!(
                        "Field 'arguments' for tool '{tool_name}' must be a JSON object"
                    ));
                }
                let arguments_json =
                    serde_json::to_string(&args).unwrap_or_else(|_| "{}".to_string());
                calls.push(ToolCall {
                    id: format!("json_call_{turn_uid}_{idx}"),
                    name: tool_name,
                    arguments_json,
                });
            }

            Ok(ParsedJsonAction::ToolCalls(calls))
        }
        "final" => {
            match tool_choice {
                ToolChoice::Required => {
                    return Err(
                        "Tool call is required on this turn; return {\"action\":\"tool_call\",...}."
                            .to_string(),
                    );
                }
                ToolChoice::Specific(expected) => {
                    return Err(format!(
                        "Tool '{expected}' must be called on this turn; return {{\"action\":\"tool_call\",\"tool_name\":\"{expected}\",\"arguments\":{{...}}}}."
                    ));
                }
                ToolChoice::Auto | ToolChoice::None => {}
            }
            let content = obj
                .get("content")
                .and_then(|v| v.as_str())
                .ok_or_else(|| "Missing string field 'content' for action='final'".to_string())?;
            Ok(ParsedJsonAction::Final(content.to_string()))
        }
        other => Err(format!(
            "Unsupported action '{other}'; expected 'tool_call' or 'final'"
        )),
    }
}

async fn complete_with_tools_json_fallback(
    provider: &dyn ChatProvider,
    req: &ToolCompletionRequest,
    json_mode: bool,
    cancel: &CancellationToken,
) -> AppResult<ToolCompletionResponse> {
    if req.tools.is_empty() || matches!(req.tool_choice, ToolChoice::None) {
        let plain = convert_tool_messages_to_plain(&req.messages);
        let resp = provider
            .complete_text(
                TextCompletionRequest {
                    model: req.model.clone(),
                    messages: plain,
                    json_mode: false,
                    temperature: req.temperature,
                    max_tokens: req.max_tokens,
                },
                cancel.clone(),
            )
            .await?;
        let content = if resp.content.is_empty() {
            None
        } else {
            Some(resp.content)
        };
        return Ok(ToolCompletionResponse {
            content,
            reasoning: None,
            tool_calls: Vec::new(),
            usage: resp.usage.unwrap_or_default(),
            finish_reason: Some("stop".to_string()),
        });
    }

    let messages = build_json_action_fallback_messages(req);
    let allowed_names: Vec<&str> = req.tools.iter().map(|t| t.name.as_str()).collect();
    let tool_choice = req.tool_choice.clone();

    let (action, usage) = complete_json_with_repair_opts(
        provider,
        &req.model,
        &messages,
        json_mode,
        req.temperature,
        req.max_tokens,
        cancel,
        |candidate| parse_json_action_payload(candidate, &allowed_names, &tool_choice),
    )
    .await?;

    action_response(action, usage)
}

fn action_response(
    action: ParsedJsonAction,
    usage: crate::llm::Usage,
) -> AppResult<ToolCompletionResponse> {
    match action {
        ParsedJsonAction::ToolCalls(tool_calls) => Ok(ToolCompletionResponse {
            content: None,
            reasoning: None,
            tool_calls,
            usage,
            finish_reason: Some("tool_calls".to_string()),
        }),
        ParsedJsonAction::Final(content) => Ok(ToolCompletionResponse {
            content: if content.is_empty() {
                None
            } else {
                Some(content)
            },
            reasoning: None,
            tool_calls: Vec::new(),
            usage,
            finish_reason: Some("stop".to_string()),
        }),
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
            Arc::new(DirectHttpTransport::new(crate::http_client())),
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

    fn review_request() -> TextCompletionRequest {
        TextCompletionRequest {
            model: "gpt-4o".into(),
            messages: vec![ChatMessage::user("fixture")],
            json_mode: true,
            temperature: None,
            max_tokens: Some(40),
        }
    }

    #[tokio::test]
    async fn review_rejects_explicit_truncation_even_for_valid_json_but_keeps_usage() {
        use serde_json::json;
        for (kind, reason, complete) in [
            (ProviderKind::OpenaiCompatible, "length", false),
            (ProviderKind::Deepseek, "content_filter", false),
            (ProviderKind::Anthropic, "max_tokens", false),
            (ProviderKind::Gemini, "MAX_TOKENS", false),
            (ProviderKind::OpenaiCompatible, "stop", true),
            (ProviderKind::Anthropic, "end_turn", true),
            (ProviderKind::Gemini, "STOP", true),
        ] {
            let server = MockServer::start().await;
            let body = match kind {
                ProviderKind::Gemini => json!({
                    "candidates":[{"finishReason":reason,"content":{"parts":[{"text":"{}"}]}}],
                    "usageMetadata":{"promptTokenCount":10,"candidatesTokenCount":7}
                }),
                ProviderKind::Anthropic => json!({
                    "stop_reason":reason,"content":[{"type":"text","text":"{}"}],
                    "usage":{"input_tokens":10,"output_tokens":7}
                }),
                _ => json!({
                    "choices":[{"finish_reason":reason,"message":{"content":"{}"}}],
                    "usage":{"prompt_tokens":10,"completion_tokens":7}
                }),
            };
            Mock::given(method("POST"))
                .respond_with(ResponseTemplate::new(200).set_body_json(body))
                .mount(&server).await;
            let mut cfg = cfg_for("review", &server.uri());
            cfg.kind = kind;
            let gw = fast_gateway();
            let p = gw.provider_for_review(&cfg, HashMap::new());
            let result = p.complete_text(review_request(), CancellationToken::new()).await.unwrap();
            assert_eq!(result.usage.unwrap().completion_tokens, 7);
            assert_eq!(result.content, if complete { "{}" } else { "" }, "{kind:?} {reason}");
            assert_eq!(server.received_requests().await.unwrap().len(), 1);
        }
    }

    #[tokio::test]
    async fn review_never_replays_a_post_or_follows_redirects() {
        for status in [400, 404, 422, 429, 500, 503, 307, 200] {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .respond_with(ResponseTemplate::new(status)
                    .insert_header("Location", "/redirect")
                    .set_body_string("broken json"))
                .mount(&server).await;
            let mut cfg = cfg_for("review", &server.uri());
            if status == 404 {
                cfg.kind = ProviderKind::Local;
            }
            let gw = LlmGateway::new(crate::http_client());
            let p = gw.provider_for_review(&cfg, HashMap::new());
            let first = p.complete_text(review_request(), CancellationToken::new()).await;
            assert!(first.is_err(), "status {status}");
            let mut changed = review_request();
            changed.model = "another-model".into();
            assert!(p.complete_text(changed, CancellationToken::new()).await.is_err());
            assert_eq!(server.received_requests().await.unwrap().len(), 1, "status {status}");
        }
    }

    #[tokio::test]
    async fn review_budget_and_cancel_stop_before_send_and_bad_output_retains_usage() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "choices":[{"message":{"content":"invalid JSON"}}],
                "usage":{"prompt_tokens":50,"completion_tokens":7}
            })))
            .mount(&server).await;
        let cfg = cfg_for("review", &server.uri());
        let blocked = fast_gateway().with_budget_check(|| Err(AppError::new("budget_exceeded", "stop")));
        let p = blocked.provider_for_review(&cfg, HashMap::new());
        let err = p.complete_text(review_request(), CancellationToken::new()).await.unwrap_err();
        assert_eq!(err.code, "budget_exceeded");
        let gw = fast_gateway();
        let p = gw.provider_for_review(&cfg, HashMap::new());
        let stop = CancellationToken::new();
        stop.cancel();
        assert_eq!(p.complete_text(review_request(), stop).await.unwrap_err().code, "cancelled");
        assert!(server.received_requests().await.unwrap().is_empty());

        let p = gw.provider_for_review(&cfg, HashMap::new());
        let (a, b) = tokio::join!(
            p.complete_text(review_request(), CancellationToken::new()),
            p.complete_text(review_request(), CancellationToken::new()),
        );
        assert_ne!(a.is_ok(), b.is_ok());
        let res = a.or(b).unwrap();
        assert!(serde_json::from_str::<serde_json::Value>(&res.content).is_err());
        assert_eq!(res.usage.unwrap().completion_tokens, 7);
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn review_stream_failure_cannot_be_replayed_as_non_streaming() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(503))
            .mount(&server).await;
        let p = fast_gateway().provider_for_review(&cfg_for("review", &server.uri()), HashMap::new());
        let req = review_request();
        let _ = p.chat_stream(super::super::ChatStreamRequest {
            model: req.model, messages: req.messages, temperature: None, max_tokens: Some(8),
        }, CancellationToken::new(), mpsc::unbounded_channel().0).await;
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
        assert!(p.complete_text(review_request(), CancellationToken::new()).await.is_err());
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn monthly_budget_blocks_concurrent_posts_and_streams_on_retry_but_not_local() {
        use crate::settings::{AppSettings, set_settings};
        let conn = crate::db::open_memory().unwrap();
        let hard_stop = AppSettings {
            monthly_budget_cny: Some(0.0),
            budget_hard_stop: true,
            ..Default::default()
        };
        set_settings(&conn, &hard_stop).unwrap();
        let conn = Mutex::new(conn);
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(SequenceStatusResponder {
                calls: Arc::new(AtomicUsize::new(0)),
                responses: vec![
                    (429, Some("0"), "retry".into()),
                    (
                        200,
                        None,
                        r#"{"choices":[{"message":{"content":"ok"}}]}"#.into(),
                    ),
                ],
            })
            .mount(&server)
            .await;
        let gw = fast_gateway().with_budget_check(move || {
            crate::providers::enforce_request_budget(&conn.lock().unwrap())
        });
        let remote = cfg_for("r", &server.uri());
        let cloud = gw.provider_for(&remote, HashMap::new());
        let request = TextCompletionRequest {
            model: "gpt-4o".into(),
            messages: vec![ChatMessage::user("test")],
            json_mode: false,
            temperature: None,
            max_tokens: Some(8),
        };
        let cancel = CancellationToken::new();
        let (a, b) = tokio::join!(
            cloud.complete_text(request.clone(), cancel.clone()),
            cloud.chat_stream(
                super::super::ChatStreamRequest {
                    model: request.model.clone(),
                    messages: request.messages.clone(),
                    temperature: None,
                    max_tokens: Some(8),
                },
                cancel.clone(),
                mpsc::unbounded_channel().0
            ),
        );
        assert_eq!(a.unwrap_err().code, "budget_exceeded");
        assert_eq!(b.unwrap_err().code, "budget_exceeded");
        assert!(server.received_requests().await.unwrap().is_empty());

        // The first attempt hits HTTP 429 and the budget is exhausted by the retry.
        let checks = AtomicUsize::new(0);
        let retries = fast_gateway().with_budget_check(move || {
            if checks.fetch_add(1, Ordering::SeqCst) == 0 {
                Ok(())
            } else {
                Err(AppError::new("budget_exceeded", "hard stop"))
            }
        });
        let cloud = retries.provider_for(&remote, HashMap::new());
        let result = cloud.complete_text(request.clone(), cancel.clone()).await;
        assert_eq!(result.unwrap_err().code, "budget_exceeded");
        let local = gw.provider_for(
            &ProviderConfig {
                kind: ProviderKind::Local,
                ..remote
            },
            HashMap::new(),
        );
        assert_eq!(
            local.complete_text(request, cancel).await.unwrap().content,
            "ok"
        );
        assert_eq!(server.received_requests().await.unwrap().len(), 2);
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

    #[tokio::test]
    async fn complete_with_tools_falls_back_to_json_action_on_http_400_unsupported_tools() {
        let server = MockServer::start().await;
        let calls = Arc::new(AtomicUsize::new(0));
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(SequenceStatusResponder {
                calls: Arc::clone(&calls),
                responses: vec![
                    (
                        400,
                        None,
                        r#"{"error":{"message":"deepseek-reasoner does not support Function Calling"}}"#
                            .to_string(),
                    ),
                    (
                        200,
                        None,
                        serde_json::json!({
                            "choices": [{
                                "message": {
                                    "content": r#"{"action":"tool_call","tool_name":"rag_search_scope","arguments":{"query":"eigenvalues"}}"#
                                }
                            }],
                            "usage": { "prompt_tokens": 50, "completion_tokens": 20 }
                        })
                        .to_string(),
                    ),
                ],
            })
            .mount(&server)
            .await;

        let gw = fast_gateway();
        let provider = gw.provider_for(&cfg_for("ds", &server.uri()), HashMap::new());

        let resp = gw
            .complete_with_tools(
                provider.as_ref(),
                ToolCompletionRequest {
                    model: "deepseek-reasoner".to_string(),
                    messages: vec![ToolChatMessage::user("Find eigenvalue definition")],
                    tools: vec![crate::llm::ToolDef {
                        name: "rag_search_scope".to_string(),
                        description: "Search course chunks".to_string(),
                        parameters_schema: serde_json::json!({
                            "type": "object",
                            "properties": { "query": { "type": "string" } },
                            "required": ["query"]
                        }),
                    }],
                    tool_choice: ToolChoice::Auto,
                    temperature: Some(0.1),
                    max_tokens: Some(512),
                },
                CancellationToken::new(),
            )
            .await
            .unwrap();

        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_eq!(resp.tool_calls.len(), 1);
        assert_eq!(resp.tool_calls[0].name, "rag_search_scope");
        let parsed_args: serde_json::Value =
            serde_json::from_str(&resp.tool_calls[0].arguments_json).unwrap();
        assert_eq!(parsed_args["query"], "eigenvalues");
        assert_eq!(resp.finish_reason.as_deref(), Some("tool_calls"));
        assert_eq!(resp.usage.prompt_tokens, 50);
    }

    #[tokio::test]
    async fn complete_with_tools_uses_json_fallback_directly_when_caps_tools_is_false() {
        let server = MockServer::start().await;
        let calls = Arc::new(AtomicUsize::new(0));
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(SequenceStatusResponder {
                calls: Arc::clone(&calls),
                responses: vec![
                    // First response is malformed prose -> complete_json_with_repair repairs it!
                    (
                        200,
                        None,
                        serde_json::json!({
                            "choices": [{"message": {"content": "Not valid JSON yet"}}],
                            "usage": { "prompt_tokens": 10, "completion_tokens": 4 }
                        })
                        .to_string(),
                    ),
                    (
                        200,
                        None,
                        serde_json::json!({
                            "choices": [{"message": {"content": r#"{"action":"final","content":"Here is your hint."}"#}}],
                            "usage": { "prompt_tokens": 20, "completion_tokens": 8 }
                        })
                        .to_string(),
                    ),
                ],
            })
            .mount(&server)
            .await;

        let gw = fast_gateway();
        let mut caps = HashMap::new();
        caps.insert(
            "custom-reasoner".to_string(),
            ModelCaps {
                vision: false,
                json: true,
                tools: false,
                reasoning: true,
                context_window: Some(64_000),
            },
        );
        let provider = gw.provider_for(&cfg_for("p-notools", &server.uri()), caps);

        let resp = gw
            .complete_with_tools(
                provider.as_ref(),
                ToolCompletionRequest {
                    model: "custom-reasoner".to_string(),
                    messages: vec![ToolChatMessage::user("Help me understand")],
                    tools: vec![crate::llm::ToolDef {
                        name: "rag_search_scope".to_string(),
                        description: "Search course chunks".to_string(),
                        parameters_schema: serde_json::json!({
                            "type": "object",
                            "properties": { "query": { "type": "string" } }
                        }),
                    }],
                    tool_choice: ToolChoice::Auto,
                    temperature: None,
                    max_tokens: None,
                },
                CancellationToken::new(),
            )
            .await
            .unwrap();

        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert!(resp.tool_calls.is_empty());
        assert_eq!(resp.content.as_deref(), Some("Here is your hint."));
        assert_eq!(resp.finish_reason.as_deref(), Some("stop"));
        assert_eq!(resp.usage.prompt_tokens, 30);
        assert_eq!(resp.usage.completion_tokens, 12);

        // Confirm neither request sent native `tools` array since caps.tools == false.
        let recorded = server.received_requests().await.unwrap();
        for req in recorded {
            let body: serde_json::Value = serde_json::from_slice(&req.body).unwrap();
            assert!(body.get("tools").is_none());
        }
    }

    #[tokio::test]
    async fn complete_with_tools_does_not_fallback_on_context_length_400_or_401() {
        let server = MockServer::start().await;
        let calls = Arc::new(AtomicUsize::new(0));
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(SequenceStatusResponder {
                calls: Arc::clone(&calls),
                responses: vec![(
                    400,
                    None,
                    r#"{"error":{"message":"context_length_exceeded: maximum context length is 64000"}}"#
                        .to_string(),
                )],
            })
            .mount(&server)
            .await;

        let gw = fast_gateway();
        let provider = gw.provider_for(&cfg_for("p-ctx", &server.uri()), HashMap::new());
        let err = gw
            .complete_with_tools(
                provider.as_ref(),
                ToolCompletionRequest {
                    model: "gpt-4o".to_string(),
                    messages: vec![ToolChatMessage::user("hello")],
                    tools: vec![crate::llm::ToolDef {
                        name: "rag_search_scope".to_string(),
                        description: "Search".to_string(),
                        parameters_schema: serde_json::json!({ "type": "object" }),
                    }],
                    tool_choice: ToolChoice::Auto,
                    temperature: None,
                    max_tokens: None,
                },
                CancellationToken::new(),
            )
            .await
            .unwrap_err();

        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(err.code, "http");
        assert!(err.message.contains("context_length_exceeded"));
    }

    #[tokio::test]
    async fn complete_with_tools_uses_native_path_when_supported_and_repairs_required_choice_in_fallback()
    {
        // 1. Native path succeeds in a single call when caps.tools == true
        let server = MockServer::start().await;
        let calls = Arc::new(AtomicUsize::new(0));
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(SequenceStatusResponder {
                calls: Arc::clone(&calls),
                responses: vec![(
                    200,
                    None,
                    serde_json::json!({
                        "choices": [{
                            "finish_reason": "tool_calls",
                            "message": {
                                "role": "assistant",
                                "content": null,
                                "tool_calls": [{
                                    "id": "call_native_1",
                                    "type": "function",
                                    "function": {
                                        "name": "fetch_chunks_by_id",
                                        "arguments": "{\"chunkIds\":[\"c1\"]}"
                                    }
                                }]
                            }
                        }],
                        "usage": { "prompt_tokens": 12, "completion_tokens": 9 }
                    })
                    .to_string(),
                )],
            })
            .mount(&server)
            .await;

        let gw = fast_gateway();
        let provider = gw.provider_for(&cfg_for("p-native", &server.uri()), HashMap::new());
        let native_resp = gw
            .complete_with_tools(
                provider.as_ref(),
                ToolCompletionRequest {
                    model: "gpt-4o".to_string(),
                    messages: vec![ToolChatMessage::user("Verify c1")],
                    tools: vec![crate::llm::ToolDef {
                        name: "fetch_chunks_by_id".to_string(),
                        description: "Fetch chunks".to_string(),
                        parameters_schema: serde_json::json!({
                            "type": "object",
                            "properties": { "chunkIds": { "type": "array", "items": { "type": "string" } } }
                        }),
                    }],
                    tool_choice: ToolChoice::Required,
                    temperature: Some(0.0),
                    max_tokens: None,
                },
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(native_resp.tool_calls[0].id, "call_native_1");

        // 2. HTTP 422 fallback enforces ToolChoice::Required via repair loop
        server.reset().await;
        let calls2 = Arc::new(AtomicUsize::new(0));
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(SequenceStatusResponder {
                calls: Arc::clone(&calls2),
                responses: vec![
                    (422, None, r#"{"detail":"tools parameter not supported"}"#.to_string()),
                    (
                        200,
                        None,
                        serde_json::json!({
                            "choices": [{"message": {"content": r#"{"action":"final","content":"skipping tool"}"#}}],
                            "usage": { "prompt_tokens": 10, "completion_tokens": 5 }
                        })
                        .to_string(),
                    ),
                    (
                        200,
                        None,
                        serde_json::json!({
                            "choices": [{"message": {"content": r#"{"action":"tool_call","tool_name":"fetch_chunks_by_id","arguments":{"chunkIds":["c1"]}}"#}}],
                            "usage": { "prompt_tokens": 15, "completion_tokens": 8 }
                        })
                        .to_string(),
                    ),
                ],
            })
            .mount(&server)
            .await;

        let fallback_resp = gw
            .complete_with_tools(
                provider.as_ref(),
                ToolCompletionRequest {
                    model: "gpt-4o".to_string(),
                    messages: vec![ToolChatMessage::user("Verify c1")],
                    tools: vec![crate::llm::ToolDef {
                        name: "fetch_chunks_by_id".to_string(),
                        description: "Fetch chunks".to_string(),
                        parameters_schema: serde_json::json!({
                            "type": "object",
                            "properties": { "chunkIds": { "type": "array", "items": { "type": "string" } } }
                        }),
                    }],
                    tool_choice: ToolChoice::Required,
                    temperature: Some(0.0),
                    max_tokens: None,
                },
                CancellationToken::new(),
            )
            .await
            .unwrap();

        assert_eq!(calls2.load(Ordering::SeqCst), 3);
        assert_eq!(fallback_resp.tool_calls.len(), 1);
        assert_eq!(fallback_resp.tool_calls[0].name, "fetch_chunks_by_id");
        assert_eq!(fallback_resp.usage.prompt_tokens, 25);
    }

    #[tokio::test]
    async fn retry_backoff_releases_semaphore_permit_and_fallback_generates_unique_ids_with_params() {
        // 1. Concurrency=1: first request gets 429 with 3s backoff; second request must NOT block on that sleep!
        struct BackoffPermitTransport {
            calls: AtomicUsize,
            first_entered_backoff: Arc<tokio::sync::Notify>,
        }

        #[async_trait]
        impl Transport for BackoffPermitTransport {
            async fn send(&self, req: TransportRequest) -> AppResult<TransportResponse> {
                let n = self.calls.fetch_add(1, Ordering::SeqCst);
                if req.url.contains("slow") && n == 0 {
                    self.first_entered_backoff.notify_one();
                    return Ok(TransportResponse {
                        status: 429,
                        headers: vec![("retry-after".to_string(), "3".to_string())],
                        body: Bytes::from_static(b"rate limited"),
                    });
                }
                Ok(TransportResponse {
                    status: 200,
                    headers: vec![],
                    body: Bytes::from_static(b"{\"ok\":true}"),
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

        let notify = Arc::new(tokio::sync::Notify::new());
        let transport = Arc::new(BackoffPermitTransport {
            calls: AtomicUsize::new(0),
            first_entered_backoff: Arc::clone(&notify),
        });
        let limiter = Arc::new(Semaphore::new(1));
        let retry = RetryConfig {
            max_retries: 1,
            base_delay: Duration::from_secs(3),
            max_delay: Duration::from_secs(3),
            jitter_ratio: 0.0,
        };
        let cancel_slow = CancellationToken::new();
        let cancel_slow_bg = cancel_slow.clone();
        let t_slow = Arc::clone(&transport);
        let lim_slow = Arc::clone(&limiter);
        let retry_slow = retry.clone();
        let slow_handle = tokio::spawn(async move {
            send_with_retry_limited(
                t_slow.as_ref(),
                &lim_slow,
                TransportRequest {
                    method: crate::llm::transport::TransportMethod::Get,
                    url: "https://api.example.com/slow".to_string(),
                    headers: vec![],
                    body: None,
                    timeout: None,
                },
                &retry_slow,
                &cancel_slow_bg,
            )
            .await
        });

        notify.notified().await;
        tokio::task::yield_now().await;

        let started = Instant::now();
        let fast_resp = send_with_retry_limited(
            transport.as_ref(),
            &limiter,
            TransportRequest {
                method: crate::llm::transport::TransportMethod::Get,
                url: "https://api.example.com/fast".to_string(),
                headers: vec![],
                body: None,
                timeout: None,
            },
            &RetryConfig::no_retry(),
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(fast_resp.status, 200);
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "fast request should not wait for 3s backoff sleep"
        );
        cancel_slow.cancel();
        let _ = slow_handle.await;

        // 2. JSON-action fallback generates unique IDs across rounds and forwards temperature/max_tokens
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "choices": [{
                    "message": {
                        "content": r#"{"action":"tool_call","tool_name":"rag_search_scope","arguments":{"query":"svd"}}"#
                    }
                }],
                "usage": { "prompt_tokens": 10, "completion_tokens": 6 }
            })))
            .mount(&server)
            .await;

        let mut caps = HashMap::new();
        caps.insert(
            "no-tools".to_string(),
            ModelCaps {
                vision: false,
                json: true,
                tools: false,
                reasoning: false,
                context_window: Some(32_000),
            },
        );
        let gw = fast_gateway();
        let provider = gw.provider_for(&cfg_for("p-fb", &server.uri()), caps);
        let make_req = || ToolCompletionRequest {
            model: "no-tools".to_string(),
            messages: vec![ToolChatMessage::user("search")],
            tools: vec![crate::llm::ToolDef {
                name: "rag_search_scope".to_string(),
                description: "Search".to_string(),
                parameters_schema: serde_json::json!({ "type": "object" }),
            }],
            tool_choice: ToolChoice::Auto,
            temperature: Some(0.42),
            max_tokens: Some(777),
        };
        let r1 = gw
            .complete_with_tools(provider.as_ref(), make_req(), CancellationToken::new())
            .await
            .unwrap();
        let r2 = gw
            .complete_with_tools(provider.as_ref(), make_req(), CancellationToken::new())
            .await
            .unwrap();
        assert_ne!(r1.tool_calls[0].id, r2.tool_calls[0].id);

        let recorded = server.received_requests().await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&recorded[0].body).unwrap();
        assert_eq!(body["max_tokens"], 777);
        assert!((body["temperature"].as_f64().unwrap() - 0.42).abs() < 1e-5);
    }

    #[tokio::test]
    async fn stream_with_tools_falls_back_to_json_action_when_caps_tools_false_or_http_400() {
        // 1. caps.tools == false -> JSON-action fallback emits ToolStreamEvent::ToolCallDelta + Done
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "choices": [{
                    "message": {
                        "content": r#"{"action":"tool_call","tool_name":"rag_search_scope","arguments":{"query":"eigenvalues"}}"#
                    }
                }],
                "usage": { "prompt_tokens": 18, "completion_tokens": 9 }
            })))
            .mount(&server)
            .await;

        let mut caps = HashMap::new();
        caps.insert(
            "no-tools-model".to_string(),
            ModelCaps {
                vision: false,
                json: true,
                tools: false,
                reasoning: false,
                context_window: Some(32_000),
            },
        );
        let gw = fast_gateway();
        let provider = gw.provider_for(&cfg_for("p-stream-fb", &server.uri()), caps);
        let (tx, mut rx) = mpsc::unbounded_channel();
        let resp = gw
            .stream_with_tools(
                provider.as_ref(),
                ToolCompletionRequest {
                    model: "no-tools-model".to_string(),
                    messages: vec![ToolChatMessage::user("Search eigenvalues")],
                    tools: vec![crate::llm::ToolDef {
                        name: "rag_search_scope".to_string(),
                        description: "Search".to_string(),
                        parameters_schema: serde_json::json!({ "type": "object" }),
                    }],
                    tool_choice: ToolChoice::Auto,
                    temperature: Some(0.1),
                    max_tokens: Some(256),
                },
                CancellationToken::new(),
                tx,
            )
            .await
            .unwrap();

        assert_eq!(resp.tool_calls.len(), 1);
        assert_eq!(resp.tool_calls[0].name, "rag_search_scope");
        let mut events = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            events.push(ev);
        }
        assert!(events.iter().any(|e| matches!(
            e,
            ToolStreamEvent::ToolCallDelta {
                name: Some(n),
                ..
            } if n == "rag_search_scope"
        )));
        assert!(events.iter().any(|e| matches!(e, ToolStreamEvent::Done(_))));

        // 2. caps.tools == true, upstream returns HTTP 400 rejecting native tools -> falls back to JSON-action!
        let server2 = MockServer::start().await;
        struct RejectNativeToolsResponder;
        impl Respond for RejectNativeToolsResponder {
            fn respond(&self, req: &Request) -> ResponseTemplate {
                let body: serde_json::Value = serde_json::from_slice(&req.body).unwrap();
                if body.get("tools").is_some() {
                    return ResponseTemplate::new(400)
                        .set_body_string(r#"{"error":{"message":"tools parameter not supported"}}"#);
                }
                ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "choices": [{
                        "message": {
                            "content": r#"{"action":"final","content":"Fallback stream answer"}"#
                        }
                    }],
                    "usage": { "prompt_tokens": 12, "completion_tokens": 5 }
                }))
            }
        }
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(RejectNativeToolsResponder)
            .mount(&server2)
            .await;

        let provider2 = gw.provider_for(&cfg_for("p-stream-400", &server2.uri()), HashMap::new());
        let (tx2, mut rx2) = mpsc::unbounded_channel();
        let resp2 = gw
            .stream_with_tools(
                provider2.as_ref(),
                ToolCompletionRequest {
                    model: "gpt-4o".to_string(),
                    messages: vec![ToolChatMessage::user("Answer")],
                    tools: vec![crate::llm::ToolDef {
                        name: "rag_search_scope".to_string(),
                        description: "Search".to_string(),
                        parameters_schema: serde_json::json!({ "type": "object" }),
                    }],
                    tool_choice: ToolChoice::Auto,
                    temperature: Some(0.1),
                    max_tokens: Some(256),
                },
                CancellationToken::new(),
                tx2,
            )
            .await
            .unwrap();
        assert_eq!(resp2.content.as_deref(), Some("Fallback stream answer"));
        let mut ev2 = Vec::new();
        while let Ok(ev) = rx2.try_recv() {
            ev2.push(ev);
        }
        assert!(ev2.contains(&ToolStreamEvent::TextDelta("Fallback stream answer".to_string())));
    }

    #[tokio::test]
    async fn circuit_breaker_opens_after_transient_failures_fails_over_and_recovers_after_cooldown() {
        let primary_srv = MockServer::start().await;
        let backup_srv = MockServer::start().await;
        let primary_calls = Arc::new(AtomicUsize::new(0));
        let backup_calls = Arc::new(AtomicUsize::new(0));

        // Primary fails twice with 503, then recovers on call 3 (after cooldown)
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(SequenceStatusResponder {
                calls: Arc::clone(&primary_calls),
                responses: vec![
                    (503, None, "service unavailable".to_string()),
                    (429, Some("0"), "rate limited".to_string()),
                    (
                        200,
                        None,
                        serde_json::json!({
                            "choices": [{"message": {"content": "from-primary-recovered"}}],
                            "usage": {"prompt_tokens": 5, "completion_tokens": 3}
                        })
                        .to_string(),
                    ),
                ],
            })
            .mount(&primary_srv)
            .await;

        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(SequenceStatusResponder {
                calls: Arc::clone(&backup_calls),
                responses: vec![(
                    200,
                    None,
                    serde_json::json!({
                        "choices": [{"message": {"content": "from-backup"}}],
                        "usage": {"prompt_tokens": 4, "completion_tokens": 2}
                    })
                    .to_string(),
                )],
            })
            .mount(&backup_srv)
            .await;

        let gw = LlmGateway::with_transport(
            Arc::new(DirectHttpTransport::new(crate::http_client())),
            RetryConfig::no_retry(),
            4,
        )
        .with_circuit_breaker(CircuitBreakerConfig {
            failure_threshold: 2,
            cooldown: Duration::from_millis(80),
        });

        let primary = gw.provider_for(&cfg_for("p-prim", &primary_srv.uri()), HashMap::new());
        let backup = gw.provider_for(&cfg_for("p-back", &backup_srv.uri()), HashMap::new());

        let make_req = || TextCompletionRequest {
            model: "primary-model".to_string(),
            messages: vec![ChatMessage::user("hello")],
            json_mode: false,
            temperature: None,
            max_tokens: None,
        };

        // Call 1: Primary 503 -> automatic failover to backup (failures=1, circuit still closed)
        let (r1, used_fb1) = gw
            .complete_text_with_failover(
                primary.as_ref(),
                Some((backup.as_ref(), "backup-model")),
                make_req(),
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert!(used_fb1);
        assert_eq!(r1.content, "from-backup");
        assert!(!gw.is_provider_circuit_open("p-prim"));
        assert_eq!(primary_calls.load(Ordering::SeqCst), 1);

        // Call 2: Primary 429 -> automatic failover to backup (failures=2 -> circuit OPENS!)
        let (r2, used_fb2) = gw
            .complete_text_with_failover(
                primary.as_ref(),
                Some((backup.as_ref(), "backup-model")),
                make_req(),
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert!(used_fb2);
        assert_eq!(r2.content, "from-backup");
        assert!(gw.is_provider_circuit_open("p-prim"));
        assert_eq!(primary_calls.load(Ordering::SeqCst), 2);

        // Call 3 (during cooldown): skips primary completely and goes straight to backup!
        let (r3, used_fb3) = gw
            .complete_text_with_failover(
                primary.as_ref(),
                Some((backup.as_ref(), "backup-model")),
                make_req(),
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert!(used_fb3);
        assert_eq!(r3.content, "from-backup");
        assert_eq!(
            primary_calls.load(Ordering::SeqCst),
            2,
            "open circuit must bypass primary during cooldown"
        );
        assert_eq!(backup_calls.load(Ordering::SeqCst), 3);

        // Wait for cooldown to expire -> half-open probe hits primary, succeeds, and closes circuit!
        tokio::time::sleep(Duration::from_millis(100)).await;
        let (r4, used_fb4) = gw
            .complete_text_with_failover(
                primary.as_ref(),
                Some((backup.as_ref(), "backup-model")),
                make_req(),
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert!(!used_fb4);
        assert_eq!(r4.content, "from-primary-recovered");
        assert!(!gw.is_provider_circuit_open("p-prim"));
        assert_eq!(primary_calls.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn auth_error_never_fails_over_or_trips_circuit_breaker() {
        let primary_srv = MockServer::start().await;
        let backup_srv = MockServer::start().await;
        let backup_calls = Arc::new(AtomicUsize::new(0));

        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(ResponseTemplate::new(401).set_body_string("bad api key"))
            .mount(&primary_srv)
            .await;
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(SequenceStatusResponder {
                calls: Arc::clone(&backup_calls),
                responses: vec![(
                    200,
                    None,
                    serde_json::json!({
                        "choices": [{"message": {"content": "should-not-run"}}]
                    })
                    .to_string(),
                )],
            })
            .mount(&backup_srv)
            .await;

        let gw = LlmGateway::with_transport(
            Arc::new(DirectHttpTransport::new(crate::http_client())),
            RetryConfig::no_retry(),
            4,
        )
        .with_circuit_breaker(CircuitBreakerConfig {
            failure_threshold: 1,
            cooldown: Duration::from_secs(30),
        });

        let primary = gw.provider_for(&cfg_for("p-auth", &primary_srv.uri()), HashMap::new());
        let backup = gw.provider_for(&cfg_for("p-back", &backup_srv.uri()), HashMap::new());

        let err = gw
            .complete_text_with_failover(
                primary.as_ref(),
                Some((backup.as_ref(), "backup-model")),
                TextCompletionRequest {
                    model: "m".to_string(),
                    messages: vec![ChatMessage::user("hi")],
                    json_mode: false,
                    temperature: None,
                    max_tokens: None,
                },
                CancellationToken::new(),
            )
            .await
            .unwrap_err();
        assert_eq!(err.code, "auth");
        assert!(!gw.is_provider_circuit_open("p-auth"));
        assert_eq!(backup_calls.load(Ordering::SeqCst), 0);
    }
}
