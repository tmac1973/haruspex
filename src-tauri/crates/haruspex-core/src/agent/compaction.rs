//! Conversation compaction: 80% threshold, scaled keep-recent budget
//! (`min(25% ctx, 35% total)`, 4-turn floor), and `chat_model_view`.

use crate::agent::token_estimate::message_tokens;
use crate::agent::types::ChatMessage;

pub const COMPACTION_THRESHOLD: f64 = 0.8;
pub const PROTECTED_TURNS: usize = 4;
pub const KEEP_RECENT_FRACTION: f64 = 0.25;
pub const KEEP_RECENT_TOTAL_SHARE: f64 = 0.35;
/// How a summary message starts. The window's `SUMMARY_PREFIX`
/// (`agent/summaryMessage.ts`) is the same.
pub const SUMMARY_PREFIX: &str = "[Earlier conversation summary]";
/// How core's own summaries started before they matched the window's.
const OLD_SUMMARY_PREFIX: &str = "[Summary of earlier conversation]";

pub fn is_summary_message(m: &ChatMessage) -> bool {
    m.role == "system" && summary_text(&m.text()).is_some()
}

/// A summary message's text without its prefix, or None for another message.
pub fn summary_text(text: &str) -> Option<&str> {
    text.strip_prefix(SUMMARY_PREFIX)
        .or_else(|| text.strip_prefix(OLD_SUMMARY_PREFIX))
        .map(str::trim)
}

/// Model's view of a conversation: everything from the latest summary onward.
pub fn chat_model_view(messages: &[ChatMessage]) -> &[ChatMessage] {
    for i in (0..messages.len()).rev() {
        if is_summary_message(&messages[i]) {
            return &messages[i..];
        }
    }
    messages
}

pub fn should_compact(prompt_tokens: usize, context_size: usize) -> bool {
    if context_size == 0 || prompt_tokens == 0 {
        return false;
    }
    (prompt_tokens as f64) / (context_size as f64) >= COMPACTION_THRESHOLD
}

/// Partition `turns` (user/assistant messages) into `(compactable, kept)` honoring
/// the 4-turn floor and `min(25% context_size, 35% total_tokens)` keep-recent budget.
pub fn select_compactable_turns(
    turns: &[ChatMessage],
    context_size: usize,
) -> (&[ChatMessage], &[ChatMessage]) {
    let min_protected = PROTECTED_TURNS * 2;
    if turns.len() <= min_protected {
        return (&[], turns);
    }
    let total_tokens: usize = turns.iter().map(message_tokens).sum();
    let keep_budget = if context_size > 0 {
        ((context_size as f64 * KEEP_RECENT_FRACTION).floor() as usize)
            .min((total_tokens as f64 * KEEP_RECENT_TOTAL_SHARE).floor() as usize)
    } else {
        0
    };
    let mut protected_count = min_protected;
    if keep_budget > 0 {
        let mut kept_tokens: usize = turns[turns.len() - protected_count..]
            .iter()
            .map(message_tokens)
            .sum();
        while turns.len().saturating_sub(protected_count + 2) >= 2 {
            let next_pair = message_tokens(&turns[turns.len() - protected_count - 1])
                + message_tokens(&turns[turns.len() - protected_count - 2]);
            if kept_tokens + next_pair > keep_budget {
                break;
            }
            kept_tokens += next_pair;
            protected_count += 2;
        }
    }
    let split = turns.len() - protected_count;
    (&turns[..split], &turns[split..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_four_turn_floor_and_scaled_keep_budget() {
        let mut turns = Vec::new();
        for i in 0..10 {
            turns.push(ChatMessage::user(format!("u{i} {}", "a".repeat(200))));
            turns.push(ChatMessage::assistant(format!("a{i} {}", "b".repeat(200))));
        }
        let (compactable, kept) = select_compactable_turns(&turns, 32_768);
        assert!(kept.len() >= PROTECTED_TURNS * 2);
        assert!(!compactable.is_empty());
        assert_eq!(compactable.len() + kept.len(), turns.len());
    }

    #[test]
    fn should_compact_triggers_at_eighty_percent() {
        assert!(!should_compact(799, 1000));
        assert!(should_compact(800, 1000));
        assert!(!should_compact(100, 0));
    }
}
