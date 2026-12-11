use std::pin::Pin;
use std::time::Duration;

use async_trait::async_trait;
use bytes::{Bytes, BytesMut};
use futures_util::{Stream, StreamExt};
use reqwest::Client;
use tokio_util::sync::CancellationToken;

use crate::error::{AppError, AppResult};
use crate::llm::gateway::map_http_status_error;

pub const SSE_HEADER_TIMEOUT: Duration = Duration::from_secs(60);
pub const SSE_CHUNK_IDLE_TIMEOUT: Duration = Duration::from_secs(90);
pub const MAX_HTTP_RESPONSE_BYTES: usize = 32 * 1024 * 1024;
const MAX_STREAM_ERROR_BODY_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportMethod {
    Get,
    Post,
}

#[derive(Debug, Clone)]
pub struct TransportRequest {
    pub method: TransportMethod,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<serde_json::Value>,
    pub timeout: Option<Duration>,
}

#[derive(Debug, Clone)]
pub struct TransportResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Bytes,
}

impl TransportResponse {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub fn retry_after_secs(&self) -> Option<u64> {
        self.header("retry-after")
            .and_then(|v| v.trim().parse::<u64>().ok())
    }

    pub fn body_text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

pub type ByteStream = Pin<Box<dyn Stream<Item = AppResult<Bytes>> + Send>>;

#[async_trait]
pub trait Transport: Send + Sync {
    async fn send(&self, req: TransportRequest) -> AppResult<TransportResponse>;
    async fn send_stream(
        &self,
        req: TransportRequest,
        cancel: CancellationToken,
    ) -> AppResult<ByteStream>;
}

#[derive(Debug, Clone)]
pub struct DirectHttpTransport {
    client: Client,
}

impl DirectHttpTransport {
    pub fn new(client: Client) -> Self {
        Self { client }
    }

    fn build_request(&self, req: TransportRequest) -> reqwest::RequestBuilder {
        let mut builder = match req.method {
            TransportMethod::Get => self.client.get(&req.url),
            TransportMethod::Post => self.client.post(&req.url),
        };
        for (k, v) in req.headers {
            builder = builder.header(k, v);
        }
        if let Some(body) = req.body {
            builder = builder.json(&body);
        }
        if let Some(timeout) = req.timeout {
            builder = builder.timeout(timeout);
        }
        builder
    }
}

#[async_trait]
impl Transport for DirectHttpTransport {
    async fn send(&self, req: TransportRequest) -> AppResult<TransportResponse> {
        self.send_with_max_bytes(req, MAX_HTTP_RESPONSE_BYTES).await
    }

    async fn send_stream(
        &self,
        req: TransportRequest,
        cancel: CancellationToken,
    ) -> AppResult<ByteStream> {
        if cancel.is_cancelled() {
            return Err(AppError::cancelled("Cancelled"));
        }

        let builder = self.build_request(req);
        self.send_stream_with_header_timeout(builder, cancel, SSE_HEADER_TIMEOUT)
            .await
    }
}

impl DirectHttpTransport {
    async fn send_with_max_bytes(
        &self,
        req: TransportRequest,
        max_bytes: usize,
    ) -> AppResult<TransportResponse> {
        let resp = self
            .build_request(req)
            .send()
            .await
            .map_err(|e| AppError::network(e.to_string()))?;

        let status = resp.status().as_u16();
        let headers = resp
            .headers()
            .iter()
            .filter_map(|(k, v)| {
                v.to_str()
                    .ok()
                    .map(|val| (k.as_str().to_ascii_lowercase(), val.to_string()))
            })
            .collect();

        if let Some(content_len) = resp.content_length()
            && content_len > max_bytes as u64
        {
            return Err(AppError::http(format!(
                "HTTP response body too large ({content_len} bytes > {max_bytes} byte limit)"
            )));
        }

        let init_cap = resp
            .content_length()
            .and_then(|n| usize::try_from(n).ok())
            .map(|n| n.min(max_bytes).min(64 * 1024))
            .unwrap_or(0);
        let mut buf = BytesMut::with_capacity(init_cap);
        let mut stream = resp.bytes_stream();
        while let Some(item) = stream.next().await {
            let chunk = item.map_err(|e| AppError::network(e.to_string()))?;
            if buf.len().saturating_add(chunk.len()) > max_bytes {
                return Err(AppError::http(format!(
                    "HTTP response body exceeded {max_bytes} byte limit"
                )));
            }
            buf.extend_from_slice(&chunk);
        }

        Ok(TransportResponse {
            status,
            headers,
            body: buf.freeze(),
        })
    }

    async fn send_stream_with_header_timeout(
        &self,
        builder: reqwest::RequestBuilder,
        cancel: CancellationToken,
        header_timeout: Duration,
    ) -> AppResult<ByteStream> {
        let resp = tokio::select! {
            _ = cancel.cancelled() => return Err(AppError::cancelled("Cancelled")),
            res = tokio::time::timeout(header_timeout, builder.send()) => {
                match res {
                    Ok(inner) => inner.map_err(|e| AppError::network(e.to_string()))?,
                    Err(_) => {
                        return Err(AppError::network(format!(
                            "Timed out after {}s waiting for LLM stream headers",
                            header_timeout.as_secs()
                        )));
                    }
                }
            }
        };

        let status = resp.status().as_u16();
        if !(200..300).contains(&status) {
            let retry_after = resp
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.trim().parse::<u64>().ok());
            let mut err_buf = Vec::new();
            let mut err_stream = resp.bytes_stream();
            while let Some(Ok(chunk)) = err_stream.next().await {
                let remaining = MAX_STREAM_ERROR_BODY_BYTES.saturating_sub(err_buf.len());
                if remaining == 0 {
                    break;
                }
                let take = chunk.len().min(remaining);
                err_buf.extend_from_slice(&chunk[..take]);
                if err_buf.len() >= MAX_STREAM_ERROR_BODY_BYTES {
                    break;
                }
            }
            let body = String::from_utf8_lossy(&err_buf);
            return Err(map_http_status_error(status, &body, retry_after));
        }

        let stream = resp
            .bytes_stream()
            .map(|item| item.map_err(|e| AppError::network(e.to_string())));

        Ok(Box::pin(stream))
    }
}

#[cfg(test)]
mod tests {
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    #[tokio::test]
    async fn direct_http_transport_send_collects_status_headers_and_body() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/echo"))
            .and(header("x-custom", "abc"))
            .respond_with(
                ResponseTemplate::new(429)
                    .insert_header("Retry-After", "3")
                    .set_body_string("slow down"),
            )
            .mount(&server)
            .await;

        let transport = DirectHttpTransport::new(Client::new());
        let resp = transport
            .send(TransportRequest {
                method: TransportMethod::Post,
                url: format!("{}/echo", server.uri()),
                headers: vec![("x-custom".to_string(), "abc".to_string())],
                body: Some(serde_json::json!({"ok": true})),
                timeout: Some(Duration::from_secs(5)),
            })
            .await
            .unwrap();

        assert_eq!(resp.status, 429);
        assert_eq!(resp.retry_after_secs(), Some(3));
        assert_eq!(resp.body_text(), "slow down");
    }

    #[tokio::test]
    async fn direct_http_transport_send_stream_maps_401_and_streams_bytes() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/stream-ok"))
            .respond_with(ResponseTemplate::new(200).set_body_string("chunk1chunk2"))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/stream-auth"))
            .respond_with(ResponseTemplate::new(401).set_body_string("bad key"))
            .mount(&server)
            .await;

        let transport = DirectHttpTransport::new(Client::new());
        let mut stream = transport
            .send_stream(
                TransportRequest {
                    method: TransportMethod::Get,
                    url: format!("{}/stream-ok", server.uri()),
                    headers: vec![],
                    body: None,
                    timeout: None,
                },
                CancellationToken::new(),
            )
            .await
            .unwrap();

        let mut collected = Vec::new();
        while let Some(chunk) = stream.next().await {
            collected.extend_from_slice(&chunk.unwrap());
        }
        assert_eq!(String::from_utf8_lossy(&collected), "chunk1chunk2");

        let err = match transport
            .send_stream(
                TransportRequest {
                    method: TransportMethod::Get,
                    url: format!("{}/stream-auth", server.uri()),
                    headers: vec![],
                    body: None,
                    timeout: None,
                },
                CancellationToken::new(),
            )
            .await
        {
            Ok(_) => panic!("expected auth error"),
            Err(e) => e,
        };
        assert_eq!(err.code, "auth");
    }

    #[tokio::test]
    async fn direct_http_transport_send_stream_times_out_on_stalled_headers() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/slow-headers"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_delay(Duration::from_secs(2))
                    .set_body_string("late"),
            )
            .mount(&server)
            .await;

        let transport = DirectHttpTransport::new(Client::new());
        let builder = transport.build_request(TransportRequest {
            method: TransportMethod::Get,
            url: format!("{}/slow-headers", server.uri()),
            headers: vec![],
            body: None,
            timeout: None,
        });
        let err = match transport
            .send_stream_with_header_timeout(
                builder,
                CancellationToken::new(),
                Duration::from_millis(80),
            )
            .await
        {
            Ok(_) => panic!("expected header timeout error"),
            Err(e) => e,
        };
        assert_eq!(err.code, "network");
        assert!(err.message.contains("Timed out"));
    }

    #[tokio::test]
    async fn direct_http_transport_rejects_oversized_non_stream_body() {
        assert_eq!(MAX_HTTP_RESPONSE_BYTES, 32 * 1024 * 1024);
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/huge"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![b'a'; 2048]))
            .mount(&server)
            .await;

        let transport = DirectHttpTransport::new(Client::new());
        let err = transport
            .send_with_max_bytes(
                TransportRequest {
                    method: TransportMethod::Get,
                    url: format!("{}/huge", server.uri()),
                    headers: vec![],
                    body: None,
                    timeout: Some(Duration::from_secs(5)),
                },
                512,
            )
            .await
            .unwrap_err();
        assert_eq!(err.code, "http");
        assert!(err.message.contains("byte limit"));
    }
}
