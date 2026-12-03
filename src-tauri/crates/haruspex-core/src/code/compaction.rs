//! Deterministic Code-session compaction (`COMPACT_AT = 0.75`, `KEEP_RECENT = 0.25`)
//! and `build_action_lines` summarizing file reads/edits/commands.

use serde_json::Value;

use crate::agent::types::ChatMessage;

pub const COMPACT_AT: f64 = 0.75;
pub const KEEP_RECENT: f64 = 0.25;

pub fn should_compact_code(prompt_tokens: usize, context_size: usize) -> bool {
    if context_size == 0 || prompt_tokens == 0 {
        return false;
    }
    (prompt_tokens as f64) / (context_size as f64) >= COMPACT_AT
}

/// Deterministically extract concise action lines (files read, edited, written,
/// commands run) from assistant tool calls so compaction preserves exact file paths.
pub fn build_action_lines(messages: &[ChatMessage]) -> Vec<String> {
    let mut lines = Vec::new();
    for m in messages {
        if m.role != "assistant" {
            continue;
        }
        let Some(calls) = &m.tool_calls else {
            continue;
        };
        for tc in calls {
            let args: Value = serde_json::from_str(&tc.function.arguments).unwrap_or(Value::Null);
            let detail = args
                .get("path")
                .or_else(|| args.get("command"))
                .or_else(|| args.get("pattern"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if detail.is_empty() {
                lines.push(format!("- {}", tc.function.name));
            } else {
                lines.push(format!("- {} `{}`", tc.function.name, detail));
            }
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::types::{WireToolCall, WireToolCallFunction};

    #[test]
    fn builds_deterministic_action_lines_and_thresholds() {
        assert!(!should_compact_code(749, 1000));
        assert!(should_compact_code(750, 1000));

        let msg = ChatMessage::assistant_with_tools(
            None,
            vec![WireToolCall {
                id: "1".into(),
                kind: "function".into(),
                function: WireToolCallFunction {
                    name: "fs_edit_text".into(),
                    arguments: r#"{"path":"src/main.rs"}"#.into(),
                },
            }],
        );
        assert_eq!(
            build_action_lines(&[msg]),
            vec!["- fs_edit_text `src/main.rs`"]
        );
    }
}
