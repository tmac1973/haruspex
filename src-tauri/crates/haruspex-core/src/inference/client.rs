//! Direct `reqwest` HTTP/SSE OpenAI-compatible inference client.
//!
//! Eliminates WebView CORS and self-signed TLS limits for local `llama-server`,
//! LAN remote servers, and OpenRouter, with `CancellationToken` abort support,
//! 429/5xx retry backoff, 400 context-overflow parsing, and [`SecretRedactor`]
//! scrubbing on every error and log line.

use std::collections::HashMap;
use std::time::Duration;

use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::secrets::SecretRedactor;

use super::anthropic::{self, AnthropicStream};
use super::errors::{extract_error_message, parse_context_overflow, InferenceError};
use super::sse::{parse_sse_data, SseLineParser, StreamChunk};

const DEFAULT_MAX_RETRIES: u32 = 3;
const RETRY_BASE_DELAY_MS: u64 = 500;
const MAX_RETRY_DELAY_SECS: u64 = 30;

/// TLS verification mode for an inference request.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq, ts_rs::TS)]
#[ts(export)]
#[serde(tag = "mode", rename_all = "camelCase")]
pub enum InferenceTlsMode {
    /// Standard system/WebPKI certificate verification.
    #[default]
    System,
    /// Accept self-signed certificates (for trusted LAN inference servers).
    InsecureLan,
    /// Trust an additional PEM-encoded CA certificate.
    CustomCa { pem: String },
}

/// The protocol a request speaks to its server.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub enum Wire {
    /// OpenAI chat completions: llama-server, OpenRouter, most servers.
    #[default]
    OpenAi,
    /// The Anthropic Messages API. The caller still builds an OpenAI body
    /// and URL; the client translates both ways (see [`anthropic`]).
    Anthropic,
}

/// Wire request passed to [`InferenceClient::chat_completion`] or
/// [`InferenceClient::chat_completion_stream`].
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatRequest {
    pub url: String,
    #[serde(default)]
    pub headers: HashMap<String, String>,
    pub body: Value,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub tls_mode: Option<InferenceTlsMode>,
    #[serde(default)]
    pub max_retries: Option<u32>,
    #[serde(default)]
    pub wire: Wire,
}

/// What goes on the wire for a [`ChatRequest`]: its own URL, headers and
/// body, or their Messages API translation.
struct Outgoing {
    url: String,
    headers: HashMap<String, String>,
    body: Value,
}

impl Outgoing {
    fn of(req: &ChatRequest) -> Self {
        match req.wire {
            Wire::OpenAi => Self {
                url: req.url.clone(),
                headers: req.headers.clone(),
                body: req.body.clone(),
            },
            Wire::Anthropic => Self {
                url: anthropic::messages_url(&req.url),
                headers: anthropic::messages_headers(&req.headers),
                body: anthropic::to_messages_request(&req.body),
            },
        }
    }
}

/// OpenAI-compatible HTTP/SSE client with secret redaction.
#[derive(Clone, Default)]
pub struct InferenceClient {
    redactor: SecretRedactor,
}

impl InferenceClient {
    pub fn new(redactor: SecretRedactor) -> Self {
        Self { redactor }
    }

    pub fn redactor(&self) -> &SecretRedactor {
        &self.redactor
    }

    fn build_http_client(
        &self,
        tls_mode: Option<&InferenceTlsMode>,
    ) -> Result<reqwest::Client, InferenceError> {
        let mut builder = reqwest::Client::builder().connect_timeout(Duration::from_secs(30));
        match tls_mode.unwrap_or(&InferenceTlsMode::System) {
            InferenceTlsMode::System => {}
            InferenceTlsMode::InsecureLan => {
                builder = builder.danger_accept_invalid_certs(true);
            }
            InferenceTlsMode::CustomCa { pem } => {
                let cert = reqwest::Certificate::from_pem(pem.as_bytes()).map_err(|e| {
                    InferenceError::Network {
                        message: self
                            .redactor
                            .redact(&format!("Invalid custom CA certificate: {e}")),
                    }
                })?;
                builder = builder.add_root_certificate(cert);
            }
        }
        builder.build().map_err(|e| InferenceError::Network {
            message: self
                .redactor
                .redact(&format!("Failed to build HTTP client: {e}")),
        })
    }

    fn register_request_secrets(&self, req: &ChatRequest) {
        for (k, v) in &req.headers {
            if k.eq_ignore_ascii_case("authorization")
                || k.eq_ignore_ascii_case("x-api-key")
                || k.eq_ignore_ascii_case("api-key")
            {
                let token = v
                    .strip_prefix("Bearer ")
                    .or_else(|| v.strip_prefix("bearer "))
                    .unwrap_or(v);
                self.redactor.register(token);
            }
        }
    }

    async fn send_with_retries(
        &self,
        req: &ChatRequest,
        cancel: &CancellationToken,
    ) -> Result<reqwest::Response, InferenceError> {
        self.register_request_secrets(req);
        let client = self.build_http_client(req.tls_mode.as_ref())?;
        let max_retries = req.max_retries.unwrap_or(DEFAULT_MAX_RETRIES);
        let out = Outgoing::of(req);

        for attempt in 0..=max_retries {
            if cancel.is_cancelled() {
                return Err(InferenceError::Cancelled {
                    message: "Request cancelled".into(),
                });
            }

            let mut rb = client.post(&out.url).json(&out.body);
            for (k, v) in &out.headers {
                rb = rb.header(k, v);
            }

            let send_res = tokio::select! {
                biased;
                _ = cancel.cancelled() => {
                    return Err(InferenceError::Cancelled { message: "Request cancelled".into() });
                }
                res = rb.send() => res,
            };

            let response = match send_res {
                Ok(resp) => resp,
                Err(e) => {
                    let msg = self.redactor.redact(&format!("HTTP request failed: {e}"));
                    if attempt < max_retries {
                        sleep_cancellable(backoff_duration(attempt, None), cancel).await?;
                        continue;
                    }
                    return Err(InferenceError::Network { message: msg });
                }
            };

            let status = response.status().as_u16();
            if response.status().is_success() {
                return Ok(response);
            }

            let retry_after = response
                .headers()
                .get("retry-after")
                .and_then(|h| h.to_str().ok())
                .and_then(|s| s.trim().parse::<u64>().ok());

            let body = tokio::select! {
                biased;
                _ = cancel.cancelled() => {
                    return Err(InferenceError::Cancelled { message: "Request cancelled".into() });
                }
                text = response.text() => text.unwrap_or_default(),
            };
            let scrubbed_body = self.redactor.redact(&body);

            if let Some(overflow) = parse_context_overflow(status, &scrubbed_body) {
                return Err(overflow);
            }

            let retriable = status == 429 || status == 408 || status >= 500;
            if retriable && attempt < max_retries {
                sleep_cancellable(backoff_duration(attempt, retry_after), cancel).await?;
                continue;
            }

            let msg = self.redactor.redact(&extract_error_message(&scrubbed_body));
            if status == 429 {
                return Err(InferenceError::RateLimited {
                    message: msg,
                    retry_after_secs: retry_after.map(|s| s as u32),
                });
            }
            return Err(InferenceError::HttpStatus {
                status,
                message: msg,
            });
        }

        Err(InferenceError::Network {
            message: "Exhausted inference retries".into(),
        })
    }

    /// Execute a non-streaming OpenAI-compatible chat completion and return the raw JSON body.
    pub async fn chat_completion(
        &self,
        req: &ChatRequest,
        cancel: CancellationToken,
    ) -> Result<Value, InferenceError> {
        let response = self.send_with_retries(req, &cancel).await?;
        let text = tokio::select! {
            biased;
            _ = cancel.cancelled() => {
                return Err(InferenceError::Cancelled { message: "Request cancelled".into() });
            }
            res = response.text() => res.map_err(|e| InferenceError::Network {
                message: self.redactor.redact(&format!("Failed reading response body: {e}")),
            })?,
        };
        let value =
            serde_json::from_str::<Value>(&text).map_err(|e| InferenceError::InvalidResponse {
                message: self
                    .redactor
                    .redact(&format!("Invalid JSON in completion response: {e}")),
            })?;
        match req.wire {
            Wire::OpenAi => Ok(value),
            Wire::Anthropic => anthropic::to_completion_response(&value).map_err(|message| {
                InferenceError::InvalidResponse {
                    message: self.redactor.redact(&message),
                }
            }),
        }
    }

    /// Execute a streaming SSE chat completion, invoking `on_chunk` for each parsed [`StreamChunk`].
    pub async fn chat_completion_stream<F>(
        &self,
        req: &ChatRequest,
        cancel: CancellationToken,
        mut on_chunk: F,
    ) -> Result<(), InferenceError>
    where
        F: FnMut(StreamChunk),
    {
        let response = self.send_with_retries(req, &cancel).await?;
        let mut stream = response.bytes_stream();
        let mut parser = SseLineParser::new();
        let model = req.model.as_deref();
        let mut messages = (req.wire == Wire::Anthropic).then(|| AnthropicStream::new(model));
        let mut handle = |data: &str| {
            let chunk = match messages.as_mut() {
                Some(m) => m.push(data),
                None => parse_sse_data(data, model),
            };
            if let Some(chunk) = chunk {
                on_chunk(chunk);
            }
        };

        while !parser.is_done() {
            let next = tokio::select! {
                biased;
                _ = cancel.cancelled() => {
                    return Err(InferenceError::Cancelled { message: "Stream cancelled".into() });
                }
                item = stream.next() => item,
            };
            let Some(chunk_res) = next else {
                break;
            };
            let bytes = chunk_res.map_err(|e| InferenceError::Network {
                message: self.redactor.redact(&format!("Stream read error: {e}")),
            })?;
            for data in parser.push_bytes(&bytes) {
                handle(&data);
            }
        }

        for data in parser.finish() {
            handle(&data);
        }
        // A Messages stream reports a failure in-band (an `error` event or a
        // refusal); what was streamed before it stays with the caller.
        if let Some(message) = messages.as_mut().and_then(AnthropicStream::take_error) {
            return Err(InferenceError::InvalidResponse {
                message: self.redactor.redact(&message),
            });
        }
        Ok(())
    }
}

fn backoff_duration(attempt: u32, retry_after_secs: Option<u64>) -> Duration {
    if let Some(secs) = retry_after_secs {
        return Duration::from_secs(secs.min(MAX_RETRY_DELAY_SECS));
    }
    let ms = RETRY_BASE_DELAY_MS.saturating_mul(1u64 << attempt.min(5));
    Duration::from_millis(ms.min(MAX_RETRY_DELAY_SECS * 1000))
}

async fn sleep_cancellable(
    dur: Duration,
    cancel: &CancellationToken,
) -> Result<(), InferenceError> {
    tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(InferenceError::Cancelled {
            message: "Request cancelled during retry backoff".into(),
        }),
        _ = tokio::time::sleep(dur) => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::Arc;

    use axum::http::StatusCode;
    use axum::response::IntoResponse;
    use axum::routing::post;
    use axum::Router;
    use serde_json::json;

    async fn spawn_server(app: Router) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        format!("http://{addr}/v1/chat/completions")
    }

    #[tokio::test]
    async fn streams_sse_tokens_reasoning_tool_calls_and_usage() {
        let app = Router::new().route(
            "/v1/chat/completions",
            post(|| async {
                let body = concat!(
                    "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"think\",\"reasoning_details\":[{\"type\":\"reasoning.text\",\"text\":\"think\"}]}}]}\n\n",
                    "data: {\"choices\":[{\"delta\":{\"content\":\"Hello \"}}],\"provider\":\"TestProvider\"}\n\n",
                    "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"web_search\",\"arguments\":\"{\\\"q\\\":\\\"rust\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
                    "data: {\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":5,\"total_tokens\":15},\"timings\":{\"prompt_n\":10,\"predicted_n\":5}}\n\n",
                    "data: [DONE]\n\n"
                );
                ([(axum::http::header::CONTENT_TYPE, "text/event-stream")], body)
            }),
        );
        let url = spawn_server(app).await;
        let client = InferenceClient::default();
        let req = ChatRequest {
            url,
            headers: HashMap::new(),
            body: json!({"model": "test", "stream": true, "messages": []}),
            model: Some("test-model".into()),
            tls_mode: None,
            max_retries: Some(0),
            wire: Default::default(),
        };
        let mut chunks = Vec::new();
        client
            .chat_completion_stream(&req, CancellationToken::new(), |c| chunks.push(c))
            .await
            .unwrap();
        assert_eq!(chunks.len(), 4);
        assert_eq!(chunks[0].delta.reasoning_content.as_deref(), Some("think"));
        assert!(chunks[0].delta.reasoning_details.is_some());
        assert_eq!(chunks[1].delta.content.as_deref(), Some("Hello "));
        assert_eq!(
            chunks[1].served_by.as_ref().map(|s| s.provider.as_str()),
            Some("TestProvider")
        );
        assert_eq!(chunks[2].finish_reason.as_deref(), Some("tool_calls"));
        assert_eq!(
            chunks[2].delta.tool_calls.as_ref().unwrap()[0]
                .function
                .as_ref()
                .unwrap()
                .name
                .as_deref(),
            Some("web_search")
        );
        assert_eq!(chunks[3].usage.as_ref().unwrap().total_tokens, 15);
        assert_eq!(chunks[3].timings.as_ref().unwrap().predicted_n, Some(5));
    }

    #[tokio::test]
    async fn surfaces_in_band_sse_error() {
        let app = Router::new().route(
            "/v1/chat/completions",
            post(|| async {
                let body = "data: {\"error\":{\"code\":502,\"message\":\"upstream died\"}}\n\ndata: [DONE]\n\n";
                ([(axum::http::header::CONTENT_TYPE, "text/event-stream")], body)
            }),
        );
        let url = spawn_server(app).await;
        let client = InferenceClient::default();
        let req = ChatRequest {
            url,
            headers: HashMap::new(),
            body: json!({}),
            model: None,
            tls_mode: None,
            max_retries: Some(0),
            wire: Default::default(),
        };
        let mut chunks = Vec::new();
        client
            .chat_completion_stream(&req, CancellationToken::new(), |c| chunks.push(c))
            .await
            .unwrap();
        assert_eq!(chunks.len(), 1);
        assert!(chunks[0].error.is_some());
        assert_eq!(chunks[0].finish_reason.as_deref(), Some("error"));
    }

    #[tokio::test]
    async fn parses_400_context_overflow() {
        let app = Router::new().route(
            "/v1/chat/completions",
            post(|| async {
                (
                    StatusCode::BAD_REQUEST,
                    r#"{"error":{"message":"request (42000 tokens) exceeds the available context size (32768 tokens)","n_prompt_tokens":42000,"n_ctx":32768}}"#,
                )
            }),
        );
        let url = spawn_server(app).await;
        let client = InferenceClient::default();
        let req = ChatRequest {
            url,
            headers: HashMap::new(),
            body: json!({}),
            model: None,
            tls_mode: None,
            max_retries: Some(0),
            wire: Default::default(),
        };
        let err = client
            .chat_completion(&req, CancellationToken::new())
            .await
            .unwrap_err();
        match err {
            InferenceError::ContextOverflow {
                actual_tokens,
                limit_tokens,
                ..
            } => {
                assert_eq!(actual_tokens, Some(42000));
                assert_eq!(limit_tokens, Some(32768));
            }
            other => panic!("expected ContextOverflow, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn retries_429_and_scrubs_secrets_on_error() {
        let hits = Arc::new(AtomicU32::new(0));
        let hits_clone = Arc::clone(&hits);
        let app = Router::new().route(
            "/v1/chat/completions",
            post(move || {
                let n = hits_clone.fetch_add(1, Ordering::SeqCst);
                async move {
                    if n == 0 {
                        (
                            StatusCode::TOO_MANY_REQUESTS,
                            [("retry-after", "0")],
                            r#"{"error":{"message":"rate limited"}}"#,
                        )
                            .into_response()
                    } else {
                        (
                            StatusCode::UNAUTHORIZED,
                            r#"{"error":{"message":"bad key sk-top-secret-9999 on Bearer sk-top-secret-9999"}}"#,
                        )
                            .into_response()
                    }
                }
            }),
        );
        let url = spawn_server(app).await;
        let client = InferenceClient::default();
        let mut headers = HashMap::new();
        headers.insert("Authorization".into(), "Bearer sk-top-secret-9999".into());
        let req = ChatRequest {
            url,
            headers,
            body: json!({}),
            model: None,
            tls_mode: None,
            max_retries: Some(2),
            wire: Default::default(),
        };
        let err = client
            .chat_completion(&req, CancellationToken::new())
            .await
            .unwrap_err();
        assert_eq!(hits.load(Ordering::SeqCst), 2);
        let msg = err.to_string();
        assert!(
            !msg.contains("sk-top-secret-9999"),
            "secret leaked in error: {msg}"
        );
        assert!(msg.contains("[REDACTED]"));
    }

    #[tokio::test]
    async fn cancellation_token_aborts_during_retry_backoff() {
        let app = Router::new().route(
            "/v1/chat/completions",
            post(|| async {
                (
                    StatusCode::TOO_MANY_REQUESTS,
                    [("retry-after", "20")],
                    r#"{"error":{"message":"slow down"}}"#,
                )
            }),
        );
        let url = spawn_server(app).await;
        let client = InferenceClient::default();
        let cancel = CancellationToken::new();
        let cancel_clone = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(50)).await;
            cancel_clone.cancel();
        });
        let req = ChatRequest {
            url,
            headers: HashMap::new(),
            body: json!({}),
            model: None,
            tls_mode: None,
            max_retries: Some(2),
            wire: Default::default(),
        };
        let err = client.chat_completion(&req, cancel).await.unwrap_err();
        assert!(matches!(err, InferenceError::Cancelled { .. }));
    }
}
