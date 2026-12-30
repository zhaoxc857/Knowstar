//! Ollama's OpenAI-compatible route can silently use a much smaller context
//! than the model supports. Send the approved output and context budgets in
//! the same native request. There is no probe, fallback or extra model call.
use super::{
    AppError, AppResult, CancellationToken, ChatProvider, CompletionResponse, ModelCaps,
    OpenAICompatibleProvider, ProviderKind, TextCompletionRequest, TransportMethod,
    TransportRequest, Usage, auth_headers, send_with_retry_limited,
};
use crate::providers::{effective_context_window, is_loopback_base_url};
use serde::Deserialize;
use serde_json::json;

pub(crate) fn endpoint(kind: ProviderKind, base: &str) -> Option<String> {
    if kind != ProviderKind::Local || !is_loopback_base_url(base) {
        return None;
    }
    let mut url = reqwest::Url::parse(base.trim()).ok()?;
    if url.port() != Some(11434)
        || !matches!(url.path().trim_end_matches('/'), "" | "/v1")
        || url.query().is_some()
        || url.fragment().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    url.set_path("/api/chat");
    Some(url.into())
}

// Do not preallocate the model family's theoretical 128K context on a
// laptop. A smaller configured window still takes precedence.
pub(crate) fn review_window(caps: &ModelCaps, model: &str) -> u32 {
    effective_context_window(caps, model).min(16_384)
}

pub(super) fn plain_qwen(model: &str) -> bool {
    let name = model.to_ascii_lowercase();
    name.rsplit('/')
        .next()
        .is_some_and(|n| n.starts_with("qwen3"))
        && !name.contains("thinking")
}

#[derive(Deserialize)]
struct Reply {
    done: bool,
    done_reason: Option<String>,
    message: Message,
    prompt_eval_count: Option<u64>,
    eval_count: Option<u64>,
}

#[derive(Deserialize)]
struct Message {
    content: String,
}

fn decode(raw: &[u8]) -> AppResult<CompletionResponse> {
    let reply: Reply =
        serde_json::from_slice(raw).map_err(|_| AppError::http("Invalid local model response"))?;
    let usage =
        reply
            .prompt_eval_count
            .zip(reply.eval_count)
            .map(|(prompt_tokens, completion_tokens)| Usage {
                prompt_tokens,
                completion_tokens,
            });
    // Preserve usage even on truncation. Never publish the partial JSON.
    let complete = reply.done && reply.done_reason.as_deref().is_none_or(|s| s == "stop");
    Ok(CompletionResponse {
        content: if complete {
            reply.message.content
        } else {
            String::new()
        },
        usage,
    })
}

/// Single backslashes in syntactically valid JSON can be decoded as
/// backspaces, tabs or form feeds. Repair recognized TeX before parsing.
/// Never turn a malformed response into a publishable review batch.
fn structured_math(raw: &str) -> String {
    if !raw.contains('\\') || serde_json::from_str::<serde_json::Value>(raw).is_err() {
        return raw.to_owned();
    }
    crate::llm::repair::repair_unescaped_latex_in_json(raw)
}

impl OpenAICompatibleProvider {
    pub(super) async fn ollama_text(
        &self,
        url: String,
        req: TextCompletionRequest,
        verification: bool,
        cancel: CancellationToken,
    ) -> AppResult<CompletionResponse> {
        let caps = self.capabilities(&req.model);
        let mut window = review_window(&caps, &req.model);
        if !self.review {
            // Existing chapter jobs may have a larger planned input. Allocate
            // only as much as that request needs, within its configured cap.
            let estimate = crate::skills::executor::estimate_messages_tokens(&req.messages);
            let planned = (estimate as u32).saturating_add(req.max_tokens.unwrap_or(2048));
            window = window.max(planned.min(effective_context_window(&caps, &req.model)));
        }
        let mut body = json!({
            "model": req.model, "messages": req.messages, "stream": false,
            "options": {"num_ctx": window, "temperature": req.temperature.unwrap_or(0.2)}
        });
        if self.review && req.json_mode && self.response_schema.is_some() {
            body["options"]["repeat_penalty"] = json!(1.05);
            body["options"]["repeat_last_n"] = json!(128);
        }
        if let Some(tokens) = req.max_tokens {
            body["options"]["num_predict"] = json!(tokens);
        }
        if req.json_mode {
            body["format"] = self
                .response_schema
                .clone()
                .unwrap_or_else(|| json!("json"));
        }
        if (verification || !caps.reasoning) && plain_qwen(&req.model) {
            body["think"] = json!(false);
        }
        let response = send_with_retry_limited(
            self.transport.as_ref(),
            &self.limiter,
            TransportRequest {
                method: TransportMethod::Post,
                url,
                headers: auth_headers(&self.api_key),
                body: Some(body),
                timeout: Some(self.non_stream_timeout(180)),
            },
            &self.retry,
            &cancel,
        )
        .await?;
        let mut completion = decode(&response.body)?;
        if req.json_mode && self.response_schema.is_some() {
            completion.content = structured_math(&completion.content);
        }
        Ok(completion)
    }
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use crate::llm::transport::{ByteStream, TransportResponse};
    use serde_json::json;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Spy(Mutex<Vec<TransportRequest>>);

    #[test]
    fn only_standard_local_endpoints_use_the_native_api() {
        use super::endpoint;
        assert!(endpoint(ProviderKind::Local, "http://localhost:11434").is_some());
        assert!(endpoint(ProviderKind::OpenaiCompatible, "http://localhost:11434").is_none());
        for outside in [
            "http://remote.example:11434",
            "http://127.0.0.1:1234/v1",
            "http://127.0.0.1:11434/proxy/v1",
        ] {
            assert!(endpoint(ProviderKind::Local, outside).is_none());
        }
    }

    #[test]
    fn structured_math_keeps_tex_and_prose_without_rescuing_malformed_json() {
        let raw = r#"{"f1":"$A+\bar{A}=1$，$a\times b$，\bar{B}，\frac{1}{2}","f2":"one\nnext\ttextbook","f3":"$\\bar{C}$"}"#;
        let fixed = super::structured_math(raw);
        let value: serde_json::Value = serde_json::from_str(&fixed).unwrap();
        assert_eq!(
            value["f1"],
            r"$A+\bar{A}=1$，$a\times b$，\bar{B}，\frac{1}{2}"
        );
        assert_eq!(value["f2"], "one\nnext\ttextbook");
        assert_eq!(value["f3"], r"$\bar{C}$");
        for broken in [r#"{"f1":"\sqrt{1}"}"#, r#"{"f1":"\bar{A}"#] {
            assert_eq!(super::structured_math(broken), broken);
        }
    }

    #[test]
    fn truncated_json_keeps_exact_local_usage_and_is_not_published() {
        let truncated = json!({"done":true,"done_reason":"length","message":{"content":"{}"},"prompt_eval_count":1096,"eval_count":3000});
        let result = super::decode(&serde_json::to_vec(&truncated).unwrap()).unwrap();
        assert!(result.content.is_empty());
        assert_eq!(result.usage.unwrap().completion_tokens, 3000);
    }

    #[async_trait]
    impl Transport for Spy {
        async fn send(&self, req: TransportRequest) -> AppResult<TransportResponse> {
            self.0.lock().unwrap().push(req);
            Ok(TransportResponse {
                status: 200,
                headers: vec![],
                body: bytes::Bytes::from_static(br#"{"done":true,"done_reason":"stop","message":{"content":"{\"ok\":true}"},"prompt_eval_count":921,"eval_count":23}"#),
            })
        }

        async fn send_stream(
            &self,
            req: TransportRequest,
            _: CancellationToken,
        ) -> AppResult<ByteStream> {
            self.0.lock().unwrap().push(req);
            Ok(Box::pin(futures_util::stream::once(async {
                Ok(bytes::Bytes::from_static(b"data: [DONE]\n\n"))
            })))
        }
    }

    #[tokio::test]
    async fn stream_honors_nonreasoning_local_qwen_only() {
        for (port, reasoning, model, suppress) in [
            (11434, false, "qwen3.5:9b", true),
            (11434, true, "qwen3.5:9b", false),
            (11434, false, "qwen3-thinking:4b", false),
            (11434, false, "another", false),
            (8080, false, "qwen3.5:9b", false),
        ] {
            let spy = Arc::new(Spy::default());
            let mut caps = guess_model_caps(model);
            caps.reasoning = reasoning;
            let provider = OpenAICompatibleProvider::new(
                "test-local".into(),
                ProviderKind::Local,
                format!("http://127.0.0.1:{port}/v1"),
                String::new(),
                [(model.to_string(), caps)].into(),
                spy.clone(),
                Arc::new(Semaphore::new(1)),
                RetryConfig::no_retry(),
            );
            let (tx, _rx) = mpsc::unbounded_channel();
            provider
                .chat_stream(
                    ChatStreamRequest {
                        model: model.into(),
                        messages: vec![ChatMessage::user("test")],
                        temperature: None,
                        max_tokens: Some(3000),
                    },
                    CancellationToken::new(),
                    tx,
                )
                .await
                .unwrap();
            let calls = spy.0.lock().unwrap();
            assert_eq!(calls.len(), 1);
            let body = calls[0].body.as_ref().unwrap();
            assert_eq!(
                body.get("reasoning_effort"),
                suppress.then(|| json!("none")).as_ref()
            );
            assert_eq!(body["max_tokens"], 3000);
        }
    }

    #[tokio::test]
    async fn local_json_request_honors_budget_and_avoids_unrequested_thinking() {
        let spy = Arc::new(Spy::default());
        let model = "qwen3.5:4b".to_string();
        let mut caps = guess_model_caps(&model);
        caps.context_window = Some(8192);
        caps.reasoning = false;
        let provider = OpenAICompatibleProvider::new(
            "test-local".into(),
            ProviderKind::Local,
            "http://127.0.0.1:11434/v1/".into(),
            String::new(),
            [(model.clone(), caps)].into(),
            spy.clone(),
            Arc::new(Semaphore::new(1)),
            RetryConfig::no_retry(),
        )
        .with_review_validation(true);
        let result = provider
            .complete_text(
                TextCompletionRequest {
                    model,
                    messages: vec![ChatMessage::user("test")],
                    json_mode: true,
                    temperature: Some(0.0),
                    max_tokens: Some(3200),
                },
                CancellationToken::new(),
            )
            .await
            .unwrap();
        let calls = spy.0.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].url, "http://127.0.0.1:11434/api/chat");
        let body = calls[0].body.as_ref().unwrap();
        assert_eq!(body["format"], "json");
        assert!(body["options"].get("repeat_penalty").is_none());
        assert_eq!(body["options"]["num_ctx"], 8192);
        assert_eq!(body["options"]["num_predict"], 3200);
        assert_eq!(body["think"], false);
        assert_eq!(result.content, r#"{"ok":true}"#);
        assert_eq!(
            result.usage,
            Some(Usage {
                prompt_tokens: 921,
                completion_tokens: 23
            })
        );
    }
}
