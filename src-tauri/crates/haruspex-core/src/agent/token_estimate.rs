//! Conservative byte-based token estimation for pre-send context budgeting.

use crate::agent::types::ChatMessage;
use crate::tools::ToolDefinition;

/// Bytes per token (real English ~4 bytes/token; 3.5 over-estimates safely).
pub const TOKEN_BYTES_RATIO: f64 = 3.5;
/// Per-message role/delimiter framing overhead.
pub const PER_MESSAGE_OVERHEAD_TOKENS: usize = 4;
/// Conservative per-image token estimate for multimodal VLMs.
pub const IMAGE_PART_TOKENS: usize = 1024;

pub fn estimate_tokens(text: &str) -> usize {
    if text.is_empty() {
        return 0;
    }
    ((text.len() as f64) / TOKEN_BYTES_RATIO).ceil() as usize
}

pub fn message_tokens(m: &ChatMessage) -> usize {
    let mut t = estimate_tokens(&m.text()) + PER_MESSAGE_OVERHEAD_TOKENS;
    t += m.content.image_count() * IMAGE_PART_TOKENS;
    if let Some(calls) = &m.tool_calls {
        if let Ok(s) = serde_json::to_string(calls) {
            t += estimate_tokens(&s);
        }
    }
    if let Some(details) = &m.reasoning_details {
        if let Ok(s) = serde_json::to_string(details) {
            t += estimate_tokens(&s);
        }
    }
    t
}

pub fn estimate_messages_tokens(
    messages: &[ChatMessage],
    tools: Option<&[ToolDefinition]>,
) -> usize {
    let mut total: usize = messages.iter().map(message_tokens).sum();
    if let Some(ts) = tools {
        if !ts.is_empty() {
            if let Ok(s) = serde_json::to_string(ts) {
                total += estimate_tokens(&s);
            }
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::types::{ImageUrlPart, MessageContent, MessageContentPart};

    #[test]
    fn counts_images_and_reasoning_details() {
        let m = ChatMessage::user(MessageContent::Parts(vec![
            MessageContentPart::Text {
                text: "hello".into(),
            },
            MessageContentPart::ImageUrl {
                image_url: ImageUrlPart {
                    url: "data:image/png;base64,AAA".into(),
                },
            },
        ]));
        assert!(message_tokens(&m) >= IMAGE_PART_TOKENS + PER_MESSAGE_OVERHEAD_TOKENS);
    }
}
