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
///
/// It buffers raw bytes and decodes only whole lines, so a multi-byte UTF-8
/// character split across two network chunks stays intact.
#[derive(Default)]
pub struct SseLineParser {
    buffer: Vec<u8>,
    done: bool,
}

/// What one complete line holds.
enum SseLine {
    Data(String),
    Done,
    Other,
}

fn classify_line(raw: &[u8]) -> SseLine {
    let text = String::from_utf8_lossy(raw);
    let Some(rest) = text.trim().strip_prefix("data:") else {
        return SseLine::Other;
    };
    let data = rest.trim_start();
    if data == "[DONE]" {
        SseLine::Done
    } else {
        SseLine::Data(data.to_string())
    }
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
        self.buffer.extend_from_slice(bytes);
        let mut out = Vec::new();
        let mut start = 0;
        while let Some(offset) = self.buffer[start..].iter().position(|&b| b == b'\n') {
            let end = start + offset;
            let line = classify_line(&self.buffer[start..end]);
            start = end + 1;
            match line {
                SseLine::Data(data) => out.push(data),
                SseLine::Done => {
                    self.done = true;
                    self.buffer.clear();
                    return out;
                }
                SseLine::Other => {}
            }
        }
        self.buffer.drain(..start);
        out
    }

    /// Flush any remaining buffered line at EOF.
    pub fn finish(&mut self) -> Vec<String> {
        if self.done {
            return Vec::new();
        }
        let line = classify_line(&self.buffer);
        self.buffer.clear();
        match line {
            SseLine::Data(data) => vec![data],
            SseLine::Done => {
                self.done = true;
                Vec::new()
            }
            SseLine::Other => Vec::new(),
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn feed(chunks: &[&[u8]]) -> (Vec<String>, SseLineParser) {
        let mut parser = SseLineParser::new();
        let mut out = Vec::new();
        for chunk in chunks {
            out.extend(parser.push_bytes(chunk));
        }
        (out, parser)
    }

    #[test]
    fn multi_byte_chars_survive_a_split_at_every_byte() {
        for text in ["🦀 crab", "漢字テキスト", "a😀b€c"] {
            let frame = format!("data: {{\"t\":\"{text}\"}}\n");
            let bytes = frame.as_bytes();
            for cut in 0..=bytes.len() {
                let (out, _) = feed(&[&bytes[..cut], &bytes[cut..]]);
                assert_eq!(out, vec![format!("{{\"t\":\"{text}\"}}")], "cut at {cut}");
                assert!(!out[0].contains('\u{FFFD}'));
            }
        }
    }

    #[test]
    fn data_with_and_without_a_space() {
        let (out, _) = feed(&[b"data: one\ndata:two\n"]);
        assert_eq!(out, vec!["one", "two"]);
    }

    #[test]
    fn crlf_lines_and_other_fields() {
        let (out, _) = feed(&[b"event: x\r\ndata: one\r\n\r\n: comment\r\ndata:two\r\n"]);
        assert_eq!(out, vec!["one", "two"]);
    }

    #[test]
    fn a_line_split_across_chunks_waits_for_its_newline() {
        let mut parser = SseLineParser::new();
        assert!(parser.push_bytes(b"data: hal").is_empty());
        assert_eq!(parser.push_bytes(b"f\ndata: x"), vec!["half"]);
        assert_eq!(parser.push_bytes(b"y\n"), vec!["xy"]);
    }

    #[test]
    fn finish_flushes_a_trailing_line_without_newline() {
        let (out, mut parser) = feed(&[b"data: one\ndata: tail"]);
        assert_eq!(out, vec!["one"]);
        assert_eq!(parser.finish(), vec!["tail"]);
        assert!(parser.finish().is_empty());
    }

    #[test]
    fn finish_with_a_split_multi_byte_tail() {
        let bytes = "data: ☃".as_bytes();
        let (out, mut parser) = feed(&[&bytes[..bytes.len() - 1], &bytes[bytes.len() - 1..]]);
        assert!(out.is_empty());
        assert_eq!(parser.finish(), vec!["☃"]);
    }

    #[test]
    fn finish_ignores_blank_and_non_data_tails() {
        let (_, mut parser) = feed(&[b"data: a\n  "]);
        assert!(parser.finish().is_empty());
        let (_, mut parser) = feed(&[b"event: x"]);
        assert!(parser.finish().is_empty());
    }

    #[test]
    fn nothing_after_done() {
        let mut parser = SseLineParser::new();
        let out = parser.push_bytes(b"data: a\ndata: [DONE]\ndata: b\n");
        assert_eq!(out, vec!["a"]);
        assert!(parser.is_done());
        assert!(parser.push_bytes(b"data: c\n").is_empty());
        assert!(parser.finish().is_empty());
    }

    #[test]
    fn done_flushed_by_finish() {
        let (_, mut parser) = feed(&[b"data: [DONE]"]);
        assert!(!parser.is_done());
        assert!(parser.finish().is_empty());
        assert!(parser.is_done());
    }

    #[test]
    fn clip_error_body_keeps_short_text() {
        assert_eq!(clip_error_body("short"), "short");
        let exact = "é".repeat(MAX_ERROR_BODY_CHARS);
        assert_eq!(clip_error_body(&exact), exact);
    }

    #[test]
    fn clip_error_body_cuts_on_chars() {
        let long = "é".repeat(MAX_ERROR_BODY_CHARS + 5);
        let clipped = clip_error_body(&long);
        assert!(clipped.starts_with(&"é".repeat(MAX_ERROR_BODY_CHARS)));
        assert!(clipped.ends_with("… (+5 more chars)"));
    }

    #[test]
    fn parse_content_delta_with_finish_reason() {
        let data = json!({
            "choices": [{"delta": {"content": "hi"}, "finish_reason": "stop"}]
        })
        .to_string();
        let chunk = parse_sse_data(&data, None).unwrap();
        assert_eq!(chunk.delta.content.as_deref(), Some("hi"));
        assert_eq!(chunk.finish_reason.as_deref(), Some("stop"));
        assert!(chunk.error.is_none() && chunk.error_payload.is_none());
    }

    #[test]
    fn parse_usage_only_chunk() {
        let data = json!({
            "choices": [],
            "usage": {"prompt_tokens": 3, "completion_tokens": 4, "total_tokens": 7}
        })
        .to_string();
        let chunk = parse_sse_data(&data, None).unwrap();
        let usage = chunk.usage.unwrap();
        assert_eq!((usage.prompt_tokens, usage.completion_tokens), (3, 4));
        assert_eq!(usage.total_tokens, 7);
        assert_eq!(chunk.delta, StreamDelta::default());
        assert!(chunk.finish_reason.is_none());
    }

    #[test]
    fn parse_timings_only_chunk() {
        let data =
            json!({"timings": {"prompt_n": 10, "cache_n": 2, "predicted_ms": 1.5}}).to_string();
        let chunk = parse_sse_data(&data, None).unwrap();
        let timings = chunk.timings.unwrap();
        assert_eq!(timings.prompt_n, Some(10));
        assert_eq!(timings.cache_n, Some(2));
        assert_eq!(timings.predicted_ms, Some(1.5));
        assert!(chunk.usage.is_none());
    }

    #[test]
    fn parse_ignores_non_object_timings() {
        let data = json!({"timings": 5}).to_string();
        assert!(parse_sse_data(&data, None).is_none());
    }

    #[test]
    fn parse_rejects_empty_and_malformed() {
        assert!(parse_sse_data("", None).is_none());
        assert!(parse_sse_data("{not json", None).is_none());
        assert!(parse_sse_data("{}", None).is_none());
    }

    #[test]
    fn served_by_needs_model_and_provider() {
        let with = json!({"provider": "Acme", "choices": [{"delta": {}}]}).to_string();
        let chunk = parse_sse_data(&with, Some("m1")).unwrap();
        assert_eq!(
            chunk.served_by,
            Some(ServedBy {
                provider: "Acme".into(),
                model: "m1".into()
            })
        );
        assert!(parse_sse_data(&with, None).unwrap().served_by.is_none());
        assert!(parse_sse_data(&with, Some("")).unwrap().served_by.is_none());
        let empty = json!({"provider": "", "choices": [{"delta": {}}]}).to_string();
        assert!(parse_sse_data(&empty, Some("m1"))
            .unwrap()
            .served_by
            .is_none());
    }

    #[test]
    fn error_frame_keeps_a_partial_delta() {
        let data = json!({
            "error": {"message": "boom"},
            "choices": [{"delta": {"content": "par"}}]
        })
        .to_string();
        let chunk = parse_sse_data(&data, None).unwrap();
        assert_eq!(chunk.delta.content.as_deref(), Some("par"));
        assert_eq!(chunk.finish_reason.as_deref(), Some("error"));
        assert_eq!(chunk.error, Some(json!({"message": "boom"})));
        assert_eq!(chunk.error_payload.as_deref(), Some(data.as_str()));
    }

    #[test]
    fn error_frame_keeps_its_own_finish_reason() {
        let data = json!({
            "error": "bad",
            "choices": [{"delta": {}, "finish_reason": "length"}]
        })
        .to_string();
        let chunk = parse_sse_data(&data, None).unwrap();
        assert_eq!(chunk.finish_reason.as_deref(), Some("length"));
        assert_eq!(chunk.delta, StreamDelta::default());
    }
}
