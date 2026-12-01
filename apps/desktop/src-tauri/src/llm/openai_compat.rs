use futures_util::StreamExt;
use reqwest::{Client, StatusCode};
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::error::{AppError, AppResult};
use crate::llm::sse::SseParser;
use crate::llm::{ChatEvent, ChatMessage, MultimodalMessage, Usage};

#[derive(Debug, Deserialize)]
struct ModelsResponse {
    #[serde(default)]
    data: Vec<ModelEntry>,
}

#[derive(Debug, Deserialize)]
struct ModelEntry {
    id: String,
}

#[derive(Debug, Serialize)]
struct StreamOptions {
    include_usage: bool,
}

#[derive(Debug, Serialize)]
struct ChatCompletionRequest<'a> {
    model: &'a str,
    messages: &'a [ChatMessage],
    stream: bool,
    stream_options: StreamOptions,
}

#[derive(Debug, Deserialize)]
struct ChatChunk {
    #[serde(default)]
    choices: Vec<ChunkChoice>,
    usage: Option<ChunkUsage>,
}

#[derive(Debug, Deserialize)]
struct ChunkChoice {
    delta: Option<ChunkDelta>,
}

#[derive(Debug, Deserialize)]
struct ChunkDelta {
    content: Option<String>,
    reasoning_content: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ChunkUsage {
    prompt_tokens: Option<u64>,
    completion_tokens: Option<u64>,
}

fn normalize_base_url(base_url: &str) -> &str {
    base_url.trim().trim_end_matches('/')
}

fn truncate_body(body: &str, max_chars: usize) -> String {
    let trimmed = body.trim();
    if trimmed.chars().count() <= max_chars {
        trimmed.to_string()
    } else {
        let prefix: String = trimmed.chars().take(max_chars).collect();
        format!("{prefix}…")
    }
}

fn map_status_error(status: StatusCode, body: &str) -> AppError {
    if matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
        let detail = truncate_body(body, 200);
        if detail.is_empty() {
            AppError::auth(format!("HTTP {}", status.as_u16()))
        } else {
            AppError::auth(format!("HTTP {}: {detail}", status.as_u16()))
        }
    } else {
        let detail = truncate_body(body, 500);
        if detail.is_empty() {
            AppError::http(format!("HTTP {}", status.as_u16()))
        } else {
            AppError::http(format!("HTTP {}: {detail}", status.as_u16()))
        }
    }
}

pub async fn list_models(http: &Client, base_url: &str, api_key: &str) -> AppResult<Vec<String>> {
    let url = format!("{}/models", normalize_base_url(base_url));
    let resp = http.get(url).bearer_auth(api_key).send().await?;
    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(map_status_error(status, &body));
    }

    let parsed: ModelsResponse = resp.json().await.map_err(|e| {
        AppError::http(format!("Invalid models response payload: {e}"))
    })?;
    let mut seen = std::collections::HashSet::new();
    let mut ids = Vec::with_capacity(parsed.data.len());
    for entry in parsed.data {
        if seen.insert(entry.id.clone()) {
            ids.push(entry.id);
        }
    }
    Ok(ids)
}

fn handle_sse_payload<F>(payload: &str, last_usage: &mut Option<Usage>, emit: &mut F) -> bool
where
    F: FnMut(ChatEvent),
{
    let trimmed = payload.trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed == "[DONE]" {
        return true;
    }

    let Ok(chunk) = serde_json::from_str::<ChatChunk>(trimmed) else {
        log::debug!("Ignoring non-JSON SSE chunk: {trimmed}");
        return false;
    };

    if let Some(usage) = chunk.usage {
        *last_usage = Some(Usage {
            prompt_tokens: usage.prompt_tokens.unwrap_or(0),
            completion_tokens: usage.completion_tokens.unwrap_or(0),
        });
    }

    if let Some(delta) = chunk.choices.into_iter().next().and_then(|c| c.delta) {
        if let Some(reasoning) = delta.reasoning_content
            && !reasoning.is_empty()
        {
            emit(ChatEvent::Reasoning { content: reasoning });
        }
        if let Some(content) = delta.content
            && !content.is_empty()
        {
            emit(ChatEvent::Delta { content });
        }
    }

    false
}

pub async fn chat_stream<F>(
    http: &Client,
    base_url: &str,
    api_key: &str,
    model: &str,
    messages: &[ChatMessage],
    cancel: CancellationToken,
    mut emit: F,
) -> AppResult<Option<Usage>>
where
    F: FnMut(ChatEvent) + Send,
{
    let url = format!("{}/chat/completions", normalize_base_url(base_url));
    let body = ChatCompletionRequest {
        model,
        messages,
        stream: true,
        stream_options: StreamOptions {
            include_usage: true,
        },
    };

    let req = http.post(url).bearer_auth(api_key).json(&body);
    let resp = tokio::select! {
        _ = cancel.cancelled() => {
            emit(ChatEvent::Done { usage: None });
            return Ok(None);
        }
        res = req.send() => res?,
    };

    let status = resp.status();
    if !status.is_success() {
        let text = resp.text().await.unwrap_or_default();
        return Err(map_status_error(status, &text));
    }

    let mut stream = resp.bytes_stream();
    let mut parser = SseParser::new();
    let mut last_usage: Option<Usage> = None;
    let mut done_seen = false;

    loop {
        tokio::select! {
            _ = cancel.cancelled() => {
                emit(ChatEvent::Done { usage: last_usage.clone() });
                return Ok(last_usage);
            }
            next = stream.next() => {
                match next {
                    Some(Ok(bytes)) => {
                        for payload in parser.push(&bytes) {
                            if handle_sse_payload(&payload, &mut last_usage, &mut emit) {
                                done_seen = true;
                                break;
                            }
                        }
                        if done_seen {
                            break;
                        }
                    }
                    Some(Err(err)) => return Err(err.into()),
                    None => break,
                }
            }
        }
    }

    if !done_seen {
        for payload in parser.finish() {
            if handle_sse_payload(&payload, &mut last_usage, &mut emit) {
                break;
            }
        }
    }

    emit(ChatEvent::Done {
        usage: last_usage.clone(),
    });
    Ok(last_usage)
}

#[derive(Debug, Serialize)]
struct MultimodalCompletionRequest<'a> {
    model: &'a str,
    messages: &'a [MultimodalMessage],
    stream: bool,
}

#[derive(Debug, Deserialize)]
struct NonStreamChoice {
    message: Option<NonStreamMessage>,
}

#[derive(Debug, Deserialize)]
struct NonStreamMessage {
    content: Option<String>,
}

#[derive(Debug, Deserialize)]
struct NonStreamResponse {
    #[serde(default)]
    choices: Vec<NonStreamChoice>,
    usage: Option<ChunkUsage>,
}

pub async fn complete_multimodal(
    http: &Client,
    base_url: &str,
    api_key: &str,
    model: &str,
    messages: &[MultimodalMessage],
) -> AppResult<(String, Option<Usage>)> {
    let url = format!("{}/chat/completions", normalize_base_url(base_url));
    let body = MultimodalCompletionRequest {
        model,
        messages,
        stream: false,
    };

    let resp = http.post(url).bearer_auth(api_key).json(&body).send().await?;
    let status = resp.status();
    if !status.is_success() {
        let text = resp.text().await.unwrap_or_default();
        return Err(map_status_error(status, &text));
    }

    let parsed: NonStreamResponse = resp.json().await.map_err(|e| {
        AppError::http(format!("Invalid multimodal completion response: {e}"))
    })?;

    let content = parsed
        .choices
        .into_iter()
        .next()
        .and_then(|c| c.message)
        .and_then(|m| m.content)
        .unwrap_or_default();

    let usage = parsed.usage.map(|u| Usage {
        prompt_tokens: u.prompt_tokens.unwrap_or(0),
        completion_tokens: u.completion_tokens.unwrap_or(0),
    });

    Ok((content, usage))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tokio::io::AsyncWriteExt;
    use tokio::net::TcpListener;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::llm::ChatRole;

    #[tokio::test]
    async fn chat_stream_emits_reasoning_delta_and_usage() {
        let server = MockServer::start().await;
        let sse_body = concat!(
            "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"Let me think\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"Hello \"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"world\"}}]}\n\n",
            "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":12,\"completion_tokens\":8}}\n\n",
            "data: [DONE]\n\n"
        );

        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .and(header("authorization", "Bearer sk-test"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(sse_body),
            )
            .mount(&server)
            .await;

        let http = Client::new();
        let messages = vec![ChatMessage {
            role: ChatRole::User,
            content: "Hi".to_string(),
        }];
        let mut events = Vec::new();

        let usage = chat_stream(
            &http,
            &server.uri(),
            "sk-test",
            "deepseek-reasoner",
            &messages,
            CancellationToken::new(),
            |ev| events.push(ev),
        )
        .await
        .unwrap();

        let expected_usage = Usage {
            prompt_tokens: 12,
            completion_tokens: 8,
        };
        assert_eq!(usage, Some(expected_usage.clone()));
        assert_eq!(
            events,
            vec![
                ChatEvent::Reasoning {
                    content: "Let me think".to_string()
                },
                ChatEvent::Delta {
                    content: "Hello ".to_string()
                },
                ChatEvent::Delta {
                    content: "world".to_string()
                },
                ChatEvent::Done {
                    usage: Some(expected_usage)
                },
            ]
        );
    }

    #[tokio::test]
    async fn chat_stream_maps_401_to_auth_and_500_to_http() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(401).set_body_string("Invalid API key"))
            .mount(&server)
            .await;

        let http = Client::new();
        let messages = vec![ChatMessage {
            role: ChatRole::User,
            content: "Hi".to_string(),
        }];

        let err = chat_stream(
            &http,
            &format!("{}/v1", server.uri()),
            "bad-key",
            "gpt-4o",
            &messages,
            CancellationToken::new(),
            |_| {},
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, "auth");

        server.reset().await;
        let long_body = "x".repeat(700);
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(ResponseTemplate::new(500).set_body_string(long_body))
            .mount(&server)
            .await;

        let err_500 = chat_stream(
            &http,
            &server.uri(),
            "sk-test",
            "gpt-4o",
            &messages,
            CancellationToken::new(),
            |_| {},
        )
        .await
        .unwrap_err();
        assert_eq!(err_500.code, "http");
        assert!(err_500.message.contains("500"));
        assert!(err_500.message.chars().count() < 550);
    }

    #[tokio::test]
    async fn chat_stream_cancellation_emits_done() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let _server_task = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let first_chunk = "data: {\"choices\":[{\"delta\":{\"content\":\"Part 1\"}}]}\n\n";
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{}\r\n",
                first_chunk.len(),
                first_chunk
            );
            socket.write_all(response.as_bytes()).await.unwrap();
            socket.flush().await.unwrap();
            // Hold stream open until test completes
            tokio::time::sleep(Duration::from_secs(10)).await;
        });

        let http = Client::new();
        let messages = vec![ChatMessage {
            role: ChatRole::User,
            content: "Hi".to_string(),
        }];
        let cancel = CancellationToken::new();
        let cancel_clone = cancel.clone();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();

        let uri = format!("http://{addr}");
        let handle = tokio::spawn(async move {
            chat_stream(&http, &uri, "sk-test", "gpt-4o", &messages, cancel_clone, move |ev| {
                let _ = tx.send(ev);
            })
            .await
        });

        let first = tokio::time::timeout(Duration::from_secs(3), rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            first,
            ChatEvent::Delta {
                content: "Part 1".to_string()
            }
        );

        cancel.cancel();

        let second = tokio::time::timeout(Duration::from_secs(3), rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(second, ChatEvent::Done { usage: None });

        handle.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn list_models_parses_ids_and_maps_401() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/models"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [
                    { "id": "deepseek-chat" },
                    { "id": "deepseek-reasoner" }
                ]
            })))
            .mount(&server)
            .await;

        let http = Client::new();
        let models = list_models(&http, &server.uri(), "sk-test").await.unwrap();
        assert_eq!(models, vec!["deepseek-chat", "deepseek-reasoner"]);

        server.reset().await;
        Mock::given(method("GET"))
            .and(path("/models"))
            .respond_with(ResponseTemplate::new(401).set_body_string("unauthorized"))
            .mount(&server)
            .await;

        let err = list_models(&http, &server.uri(), "bad").await.unwrap_err();
        assert_eq!(err.code, "auth");
    }
}
