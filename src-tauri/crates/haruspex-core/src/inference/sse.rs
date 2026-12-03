//! Incremental SSE line parser and OpenAI-compatible [`StreamChunk`] types.

use serde::{Deserialize, Serialize};
use serde_json::Value;

const MAX_ERROR_BODY_CHARS: usize = 1000;

fn clip_error_body(text: &str) -> String {
    let char_count = text.chars().count();
    if char_count > MAX_ERROR_BODY_CHARS {
        let head: String = text.chars().take(MAX_ERROR_BODY_CHARS).collect();
        format!(
            "{head}… (+{} more chars)",
            char_count - MAX_ERROR_BODY_CHARS
        )
    } else {
        text.to_string()
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq, ts_rs::TS)]
#[ts(export)]
pub struct ToolCallFunctionDelta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub arguments: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq, ts_rs::TS)]
#[ts(export)]
pub struct ToolCallDelta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub index: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub r#type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub function: Option<ToolCallFunctionDelta>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, ts_rs::TS)]
#[ts(export)]
pub struct StreamDelta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub content: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reasoning_content: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reasoning: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "unknown[]")]
    pub reasoning_details: Option<Vec<Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub tool_calls: Option<Vec<ToolCallDelta>>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, ts_rs::TS)]
#[ts(export)]
pub struct PromptTimings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cache_n: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub prompt_n: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub prompt_ms: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub predicted_n: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub predicted_ms: Option<f64>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq, ts_rs::TS)]
#[ts(export)]
pub struct ServedBy {
    pub provider: String,
    pub model: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, ts_rs::TS)]
#[ts(export)]
pub struct StreamUsage {
    #[serde(default)]
    pub prompt_tokens: u32,
    #[serde(default)]
    pub completion_tokens: u32,
    #[serde(default)]
    pub total_tokens: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "unknown")]
    pub prompt_tokens_details: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "unknown")]
    pub completion_tokens_details: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cost: Option<f64>,
}

/// Lossless OpenAI / llama.cpp / OpenRouter SSE stream chunk.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, ts_rs::TS)]
#[ts(export)]
pub struct StreamChunk {
    pub delta: StreamDelta,
    pub finish_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub usage: Option<StreamUsage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub timings: Option<PromptTimings>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub served_by: Option<ServedBy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "unknown")]
    pub error: Option<Value>,
    #[serde(
        default,
        rename = "errorPayload",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional, rename = "errorPayload")]
    pub error_payload: Option<String>,
}

/// Incremental SSE `data:` line parser tolerating single-newline delimiters and
/// optional space after `data:`.
#[derive(Default)]
pub struct SseLineParser {
    buffer: String,
    done: bool,
}

impl SseLineParser {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed raw bytes and collect all complete `data:` payloads (stops on `[DONE]`).
    pub fn push_bytes(&mut self, bytes: &[u8]) -> Vec<String> {
        if self.done {
            return Vec::new();
        }
        self.buffer.push_str(&String::from_utf8_lossy(bytes));
        let mut out = Vec::new();
        while let Some(nl) = self.buffer.find('\n') {
            let line = self.buffer[..nl].trim().to_string();
            self.buffer.drain(..=nl);
            if let Some(rest) = line.strip_prefix("data:") {
                let data = rest.trim_start();
                if data == "[DONE]" {
                    self.done = true;
                    break;
                }
                out.push(data.to_string());
            }
        }
        out
    }

    /// Flush any remaining buffered line at EOF.
    pub fn finish(&mut self) -> Vec<String> {
        if self.done || self.buffer.trim().is_empty() {
            return Vec::new();
        }
        let line = self.buffer.trim().to_string();
        self.buffer.clear();
        if let Some(rest) = line.strip_prefix("data:") {
            let data = rest.trim_start();
            if data == "[DONE]" {
                self.done = true;
                return Vec::new();
            }
            return vec![data.to_string()];
        }
        Vec::new()
    }

    pub fn is_done(&self) -> bool {
        self.done
    }
}

fn prompt_timings_of(parsed: &Value) -> Option<PromptTimings> {
    let t = parsed.get("timings")?;
    if !t.is_object() {
        return None;
    }
    serde_json::from_value::<PromptTimings>(t.clone()).ok()
}

fn served_by_of(parsed: &Value, model: Option<&str>) -> Option<ServedBy> {
    let model = model.filter(|s| !s.is_empty())?;
    let provider = parsed
        .get("provider")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())?;
    Some(ServedBy {
        provider: provider.to_string(),
        model: model.to_string(),
    })
}

/// Parse one SSE `data:` JSON payload into a [`StreamChunk`], or `None` if
/// empty/malformed.
pub fn parse_sse_data(data: &str, model: Option<&str>) -> Option<StreamChunk> {
    let parsed: Value = serde_json::from_str(data).ok()?;
    let served_by = served_by_of(&parsed, model);
    let usage = parsed
        .get("usage")
        .and_then(|u| serde_json::from_value::<StreamUsage>(u.clone()).ok());
    let timings = prompt_timings_of(&parsed);

    if let Some(error) = parsed.get("error").cloned() {
        let choice = parsed.get("choices").and_then(|c| c.get(0));
        let delta = choice
            .and_then(|c| c.get("delta"))
            .and_then(|d| serde_json::from_value::<StreamDelta>(d.clone()).ok())
            .unwrap_or_default();
        let finish_reason = choice
            .and_then(|c| c.get("finish_reason"))
            .and_then(|f| f.as_str())
            .map(str::to_string)
            .or_else(|| Some("error".to_string()));
        return Some(StreamChunk {
            delta,
            finish_reason,
            usage,
            timings,
            served_by,
            error: Some(error),
            error_payload: Some(clip_error_body(data)),
        });
    }

    if let Some(choice) = parsed.get("choices").and_then(|c| c.get(0)) {
        let delta = choice
            .get("delta")
            .and_then(|d| serde_json::from_value::<StreamDelta>(d.clone()).ok())
            .unwrap_or_default();
        let finish_reason = choice
            .get("finish_reason")
            .and_then(|f| f.as_str())
            .map(str::to_string);
        return Some(StreamChunk {
            delta,
            finish_reason,
            usage,
            timings,
            served_by,
            error: None,
            error_payload: None,
        });
    }

    if usage.is_some() || timings.is_some() {
        return Some(StreamChunk {
            delta: StreamDelta::default(),
            finish_reason: None,
            usage,
            timings,
            served_by,
            error: None,
            error_payload: None,
        });
    }

    None
}
