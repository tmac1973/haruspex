//! Shell tab history trimming & compaction helpers.

use crate::agent::token_estimate::estimate_messages_tokens;
use crate::agent::types::ChatMessage;

pub const SHELL_TRIM_NOTE: &str =
    "[Earlier shell troubleshooting turns were trimmed to stay within the context window.]";

/// Trim oldest non-system shell turns while keeping the newest `min_keep_messages`
/// intact so the terminal troubleshooting context stays within `budget_tokens`.
pub fn trim_shell_history(
    messages: &mut Vec<ChatMessage>,
    budget_tokens: usize,
    min_keep_messages: usize,
) -> usize {
    if budget_tokens == 0 || estimate_messages_tokens(messages, None) <= budget_tokens {
        return 0;
    }
    let first_non_sys = messages
        .iter()
        .position(|m| m.role != "system")
        .unwrap_or(messages.len());
    let mut dropped = 0usize;
    while estimate_messages_tokens(messages, None) > budget_tokens
        && messages.len().saturating_sub(first_non_sys) > min_keep_messages
    {
        messages.remove(first_non_sys);
        dropped += 1;
    }
    if dropped > 0 {
        let already = messages
            .get(first_non_sys)
            .map(|m| m.text() == SHELL_TRIM_NOTE)
            .unwrap_or(false);
        if !already {
            messages.insert(first_non_sys, ChatMessage::user(SHELL_TRIM_NOTE));
        }
    }
    dropped
}
