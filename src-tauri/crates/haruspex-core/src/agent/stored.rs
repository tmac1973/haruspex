//! How a message is kept in SQLite, and what a forced tool call answered:
//! shared by Chat, Code, Shell and memory, which all read stored turns.

use crate::agent::{ChatMessage, ImageUrlPart, MessageContent, MessageContentPart};

pub const MULTIMODAL_PREFIX: &str = "\u{0000}MM\u{0000}";

/// Decode a message content string persisted in SQLite (`\x00MM\x00{json}` for
/// multimodal image+text messages, or plain UTF-8 text).
pub fn decode_stored_message_content(raw: &str) -> MessageContent {
    let Some(json_str) = raw.strip_prefix(MULTIMODAL_PREFIX) else {
        return MessageContent::Text(raw.to_string());
    };
    let Ok(val) = serde_json::from_str::<serde_json::Value>(json_str) else {
        return MessageContent::Text(raw.to_string());
    };
    if let Some(arr) = val.as_array() {
        let mut parts = Vec::with_capacity(arr.len());
        for item in arr {
            match item.get("type").and_then(|v| v.as_str()) {
                Some("text") => {
                    if let Some(t) = item.get("text").and_then(|v| v.as_str()) {
                        parts.push(MessageContentPart::Text {
                            text: t.to_string(),
                        });
                    }
                }
                Some("image_url") => {
                    if let Some(url) = item
                        .get("image_url")
                        .and_then(|o| o.get("url"))
                        .and_then(|v| v.as_str())
                    {
                        parts.push(MessageContentPart::ImageUrl {
                            image_url: ImageUrlPart {
                                url: url.to_string(),
                            },
                        });
                    }
                }
                _ => {}
            }
        }
        if !parts.is_empty() {
            return MessageContent::Parts(parts);
        }
    }
    MessageContent::Text(raw.to_string())
}

/// Encode text + optional image URLs into the SQLite storage representation
/// matching the frontend's `\x00MM\x00[...]` multimodal format.
pub fn encode_stored_message_content(text: &str, images: &[String]) -> String {
    if images.is_empty() {
        return text.to_string();
    }
    let mut parts = Vec::with_capacity(images.len() + 1);
    if !text.is_empty() {
        parts.push(serde_json::json!({ "type": "text", "text": text }));
    }
    for url in images {
        parts.push(serde_json::json!({ "type": "image_url", "image_url": { "url": url } }));
    }
    format!(
        "{MULTIMODAL_PREFIX}{}",
        serde_json::to_string(&parts).unwrap_or_else(|_| "[]".into())
    )
}

/// A message's content parts (`[{ type: "text" | "image_url", ... }]`) in
/// the SQLite storage representation, as [`encode_stored_message_content`]
/// writes it.
pub fn encode_stored_message_parts(parts: &serde_json::Value) -> String {
    format!("{MULTIMODAL_PREFIX}{parts}")
}

/// A message's content in the SQLite storage representation, whatever it holds.
pub fn stored_content(content: &MessageContent) -> String {
    match content {
        MessageContent::Text(text) => text.clone(),
        parts @ MessageContent::Parts(_) => encode_stored_message_parts(
            &serde_json::to_value(parts).unwrap_or(serde_json::Value::Null),
        ),
    }
}

/// The arguments of the last call to `target` in a turn's messages: what a
/// turn forced to answer with a tool answered.
pub fn forced_tool_args(messages: &[ChatMessage], target: &str) -> Option<serde_json::Value> {
    messages
        .iter()
        .rev()
        .filter_map(|m| m.tool_calls.as_ref())
        .flatten()
        .rev()
        .find(|tc| tc.function.name == target)
        .and_then(|tc| serde_json::from_str::<serde_json::Value>(&tc.function.arguments).ok())
}
