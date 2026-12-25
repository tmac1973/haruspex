//! Typed inference error variants and 400 context-overflow parsing.

use serde::{Deserialize, Serialize};

/// Structured inference failure returned by [`super::client::InferenceClient`].
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, ts_rs::TS)]
#[ts(export)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum InferenceError {
    /// Backend returned HTTP 400 indicating the prompt exceeded its context window.
    ContextOverflow {
        message: String,
        #[ts(optional = nullable)]
        actual_tokens: Option<u32>,
        #[ts(optional = nullable)]
        limit_tokens: Option<u32>,
    },
    /// Backend returned HTTP 429 and retries were exhausted (or non-retryable).
    RateLimited {
        message: String,
        #[ts(optional = nullable)]
        retry_after_secs: Option<u32>,
    },
    /// Request was cancelled via [`tokio_util::sync::CancellationToken`].
    Cancelled { message: String },
    /// Non-2xx HTTP status (other than parsed context overflow / rate limit).
    HttpStatus { status: u16, message: String },
    /// Transport / TLS / DNS / timeout failure.
    Network { message: String },
    /// Malformed response body or in-band SSE error object.
    InvalidResponse { message: String },
    /// Required API key missing or unreadable from [`crate::secrets::SecretStore`].
    MissingApiKey { message: String },
    /// Haruspex itself failed mid-turn (a tool panicked): not the backend's doing.
    Internal { message: String },
}

impl InferenceError {
    /// Whether the request or its turn was cancelled, rather than failed.
    pub fn is_cancelled(&self) -> bool {
        matches!(self, Self::Cancelled { .. })
    }
}

impl std::fmt::Display for InferenceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ContextOverflow { message, .. }
            | Self::RateLimited { message, .. }
            | Self::Cancelled { message }
            | Self::HttpStatus { message, .. }
            | Self::Network { message }
            | Self::InvalidResponse { message }
            | Self::MissingApiKey { message }
            | Self::Internal { message } => write!(f, "{message}"),
        }
    }
}

impl std::error::Error for InferenceError {}

/// Extract human-readable error message from a JSON error body if present.
pub fn extract_error_message(body: &str) -> String {
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(body) {
        if let Some(msg) = val
            .get("error")
            .and_then(|e| e.get("message").or(Some(e)))
            .and_then(|m| m.as_str())
        {
            return msg.to_string();
        }
        if let Some(msg) = val.get("message").and_then(|m| m.as_str()) {
            return msg.to_string();
        }
    }
    let trimmed = body.trim();
    if trimmed.is_empty() {
        "Empty error response".to_string()
    } else {
        trimmed.chars().take(500).collect()
    }
}

/// Detect llama.cpp / OpenAI / OpenRouter / Anthropic 400 context-overflow errors
/// and extract `(actual_tokens, limit_tokens)` when reported.
pub fn parse_context_overflow(status: u16, body: &str) -> Option<InferenceError> {
    if status != 400 && status != 413 {
        return None;
    }
    let msg = extract_error_message(body);
    let lower = msg.to_ascii_lowercase();
    let is_overflow = lower.contains("exceed_context_size")
        || lower.contains("exceeds the available context size")
        || lower.contains("context length exceeded")
        || lower.contains("maximum context length")
        || lower.contains("context window")
        || lower.contains("prompt is too long")
        || lower.contains("too many tokens")
        || body
            .to_ascii_lowercase()
            .contains("exceed_context_size_error");
    if !is_overflow {
        return None;
    }

    // Try structured llama.cpp fields first: `{"error": {"n_prompt_tokens": X, "n_ctx": Y}}`.
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(body) {
        let err_obj = val.get("error").unwrap_or(&val);
        let actual = err_obj
            .get("n_prompt_tokens")
            .and_then(|v| v.as_u64())
            .map(|n| n as u32);
        let limit = err_obj
            .get("n_ctx")
            .and_then(|v| v.as_u64())
            .map(|n| n as u32);
        if actual.is_some() || limit.is_some() {
            return Some(InferenceError::ContextOverflow {
                message: msg,
                actual_tokens: actual,
                limit_tokens: limit,
            });
        }
    }

    // Fallback: extract token counts from common prose patterns.
    let (actual_tokens, limit_tokens) = extract_token_pair(&lower);
    Some(InferenceError::ContextOverflow {
        message: msg,
        actual_tokens,
        limit_tokens,
    })
}

fn extract_token_pair(lower: &str) -> (Option<u32>, Option<u32>) {
    // Pattern 1: "request (41234 tokens) exceeds the available context size (32768 tokens)"
    // Pattern 2: "maximum context length is 32768 tokens ... resulted in 41234 tokens"
    // Pattern 3: "prompt is too long: 41234 tokens > 32768 maximum"
    let nums: Vec<u32> = lower
        .split(|c: char| !c.is_ascii_digit())
        .filter(|s| !s.is_empty())
        .filter_map(|s| s.parse::<u32>().ok())
        .filter(|&n| n >= 256)
        .collect();
    if nums.len() >= 2 {
        if lower.contains("maximum context length is") {
            return (Some(nums[1]), Some(nums[0]));
        }
        return (Some(nums[0]), Some(nums[1]));
    }
    if nums.len() == 1 {
        return (None, Some(nums[0]));
    }
    (None, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_llama_cpp_structured_overflow() {
        let body = r#"{"error":{"code":400,"message":"request (41200 tokens) exceeds the available context size (32768 tokens), try increasing it","type":"exceed_context_size_error","n_prompt_tokens":41200,"n_ctx":32768}}"#;
        let err = parse_context_overflow(400, body).expect("should parse overflow");
        match err {
            InferenceError::ContextOverflow {
                actual_tokens,
                limit_tokens,
                ..
            } => {
                assert_eq!(actual_tokens, Some(41200));
                assert_eq!(limit_tokens, Some(32768));
            }
            other => panic!("expected ContextOverflow, got {other:?}"),
        }
    }

    #[test]
    fn parses_openai_prose_overflow() {
        let body = r#"{"error":{"message":"This model's maximum context length is 128000 tokens. However, your messages resulted in 140500 tokens."}}"#;
        let err = parse_context_overflow(400, body).expect("should parse overflow");
        match err {
            InferenceError::ContextOverflow {
                actual_tokens,
                limit_tokens,
                ..
            } => {
                assert_eq!(actual_tokens, Some(140500));
                assert_eq!(limit_tokens, Some(128000));
            }
            other => panic!("expected ContextOverflow, got {other:?}"),
        }
    }

    #[test]
    fn ignores_non_overflow_400() {
        let body = r#"{"error":{"message":"Invalid JSON in request body"}}"#;
        assert!(parse_context_overflow(400, body).is_none());
    }
}
