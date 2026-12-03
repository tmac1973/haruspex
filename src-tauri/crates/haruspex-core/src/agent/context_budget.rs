//! Deterministic pre-send context budget guard, self-calibrating token ratio,
//! largest-first tool trimming, and `RecallArchive` for `recall_result`.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use crate::agent::token_estimate::{
    estimate_messages_tokens, estimate_tokens, message_tokens, PER_MESSAGE_OVERHEAD_TOKENS,
};
use crate::agent::types::{ChatMessage, MessageContent};
use crate::sync_util::LockExt;
use crate::tools::ToolDefinition;

pub const PRESERVE_RECENT_TOOL_MESSAGES: usize = 3;
pub const PROTECTED_TURNS: usize = 4;
pub const OVERSIZED_MESSAGE_FRACTION: f64 = 0.25;
pub const OVERSIZED_MESSAGE_MAX_TOKENS: usize = 16_000;
pub const DROP_TARGET_FRACTION: f64 = 0.8;
pub const DROPPED_TURNS_NOTE: &str = "[Older messages were dropped to fit the context window.]";
const ASK_USER_TOOL: &str = "ask_user_question";
pub const RECALL_TOOL: &str = "recall_result";

const DEFAULT_CALIBRATION: f64 = 1.5;
const MIN_CALIBRATION: f64 = 1.0;
const MAX_CALIBRATION: f64 = 4.0;

/// Per-backend self-calibrating multiplier mapping byte estimates to real prompt tokens.
#[derive(Clone, Debug, Default)]
pub struct TokenCalibrationMap {
    inner: Arc<Mutex<HashMap<String, f64>>>,
}

impl TokenCalibrationMap {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get(&self, key: &str) -> f64 {
        *self
            .inner
            .lock_or_recover()
            .get(key)
            .unwrap_or(&DEFAULT_CALIBRATION)
    }

    pub fn record(&self, raw_estimate: usize, actual_prompt_tokens: usize, key: &str) {
        if raw_estimate == 0 || actual_prompt_tokens == 0 {
            return;
        }
        let ratio = (actual_prompt_tokens as f64 / raw_estimate as f64)
            .clamp(MIN_CALIBRATION, MAX_CALIBRATION);
        let mut map = self.inner.lock_or_recover();
        let current = *map.get(key).unwrap_or(&DEFAULT_CALIBRATION);
        let next = if ratio > current {
            ratio
        } else {
            current * 0.6 + ratio * 0.4
        };
        map.insert(key.to_string(), next);
    }
}

/// In-turn archive storing trimmed tool outputs so `recall_result` can retrieve them verbatim.
#[derive(Clone, Debug, Default)]
pub struct RecallArchive {
    entries: HashMap<String, (String, String)>,
    next_id: usize,
}

impl RecallArchive {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn store(&mut self, label: String, full_text: String) -> String {
        self.next_id += 1;
        let id = format!("r{}", self.next_id);
        self.entries.insert(id.clone(), (label, full_text));
        id
    }

    pub fn get(&self, id: &str) -> Option<&(String, String)> {
        self.entries.get(id)
    }

    pub fn stub_for(&self, id: &str, chars: usize, label: &str) -> String {
        format!(
            "[Trimmed to free context ({chars} chars from {label}). Call recall_result(id=\"{id}\") to read it back verbatim.]"
        )
    }
}

#[derive(Clone, Debug, Default)]
pub struct FitReport {
    pub trimmed_tools: bool,
    pub truncated_messages: usize,
    pub dropped_turns: usize,
    pub forced: bool,
    pub before_est: usize,
    pub after_est: usize,
}

fn already_cut(text: &str) -> bool {
    text.starts_with("[Trimmed") || text.starts_with("[Removed to fit context")
}

fn holds_skill_content(text: &str) -> bool {
    text.contains("<skill ") || text.contains("# Skill:")
}

fn tool_name_for(messages: &[ChatMessage], tool_idx: usize) -> Option<String> {
    let call_id = messages[tool_idx].tool_call_id.as_deref()?;
    for m in messages[..tool_idx].iter().rev() {
        if m.role == "assistant" {
            if let Some(calls) = &m.tool_calls {
                if let Some(found) = calls.iter().find(|c| c.id == call_id) {
                    return Some(found.function.name.clone());
                }
            }
        }
    }
    None
}

/// Stub older tool results largest-first until `messages` fits `budget`.
/// Preserves the last `PRESERVE_RECENT_TOOL_MESSAGES` tool results, skill content,
/// and `ask_user_question` answers; trims `recall_result` replies last.
pub fn trim_old_tool_messages(
    messages: &mut [ChatMessage],
    budget: Option<usize>,
    tools: Option<&[ToolDefinition]>,
    mut archive: Option<&mut RecallArchive>,
) -> bool {
    let tool_indices: Vec<usize> = messages
        .iter()
        .enumerate()
        .filter_map(|(i, m)| (m.role == "tool").then_some(i))
        .collect();
    if tool_indices.len() <= PRESERVE_RECENT_TOOL_MESSAGES {
        return false;
    }
    let older = &tool_indices[..tool_indices.len() - PRESERVE_RECENT_TOOL_MESSAGES];
    let mut candidates: Vec<(usize, String, usize, bool, String)> = Vec::new();
    for &idx in older {
        let text = messages[idx].text();
        if already_cut(&text) || holds_skill_content(&text) {
            continue;
        }
        let name = tool_name_for(messages, idx).unwrap_or_else(|| "tool".into());
        if name == ASK_USER_TOOL {
            continue;
        }
        let recalled = name == RECALL_TOOL;
        candidates.push((idx, text, message_tokens(&messages[idx]), recalled, name));
    }
    if candidates.is_empty() {
        return false;
    }

    let make_stub = |archive: &mut Option<&mut RecallArchive>, label: &str, text: &str| -> String {
        if let Some(arch) = archive.as_deref_mut() {
            let id = arch.store(label.to_string(), text.to_string());
            arch.stub_for(&id, text.len(), label)
        } else {
            format!(
                "[Trimmed: {} chars dropped to free context. The result of {label} is no longer in scope — call the tool again if you still need it.]",
                text.len()
            )
        }
    };

    let Some(target) = budget else {
        for (idx, text, _, _, name) in candidates {
            let stub = make_stub(&mut archive, &name, &text);
            messages[idx].content = MessageContent::Text(stub);
        }
        return true;
    };

    let mut running = estimate_messages_tokens(messages, tools);
    if running <= target {
        return false;
    }
    candidates.sort_by(|a, b| a.3.cmp(&b.3).then_with(|| b.2.cmp(&a.2)));
    let mut trimmed = false;
    for (idx, text, tokens, _, name) in candidates {
        if running <= target {
            break;
        }
        let stub = make_stub(&mut archive, &name, &text);
        let stub_tokens = estimate_tokens(&stub) + PER_MESSAGE_OVERHEAD_TOKENS;
        if tokens <= stub_tokens {
            continue;
        }
        messages[idx].content = MessageContent::Text(stub);
        running = running.saturating_sub(tokens - stub_tokens);
        trimmed = true;
    }
    trimmed
}

fn head_tail_truncate(text: &str, max_chars: usize) -> String {
    if text.len() <= max_chars || max_chars < 64 {
        return text.to_string();
    }
    let head_len = max_chars * 2 / 3;
    let tail_len = max_chars - head_len;
    let head = text.chars().take(head_len).collect::<String>();
    let tail_chars: Vec<char> = text.chars().collect();
    let tail = tail_chars[tail_chars.len().saturating_sub(tail_len)..]
        .iter()
        .collect::<String>();
    let omitted = text.len().saturating_sub(head.len() + tail.len());
    format!("{head}\n\n[… {omitted} chars truncated to fit context …]\n\n{tail}")
}

/// Remove orphaned `tool` messages whose corresponding assistant `tool_call_id` was dropped.
pub fn sanitize_orphan_tool_results(messages: &mut Vec<ChatMessage>) {
    let mut valid_ids = HashSet::new();
    for m in messages.iter() {
        if m.role == "assistant" {
            if let Some(calls) = &m.tool_calls {
                for c in calls {
                    valid_ids.insert(c.id.clone());
                }
            }
        }
    }
    messages.retain(|m| {
        if m.role != "tool" {
            return true;
        }
        m.tool_call_id
            .as_deref()
            .map(|id| valid_ids.contains(id))
            .unwrap_or(false)
    });
}

/// Mechanically fit `messages` into `raw_budget` tokens (calibrated by `calibration`):
/// 1. Stub older tool results largest-first.
/// 2. Head/tail truncate oversized non-system messages.
/// 3. Drop oldest non-system turns (keeping `PROTECTED_TURNS` pairs) and insert
///    `DROPPED_TURNS_NOTE` as a post-system user note (preserving system KV cache!).
pub fn fit_messages_to_budget(
    messages: &mut Vec<ChatMessage>,
    context_budget_tokens: usize,
    calibration: f64,
    tools: Option<&[ToolDefinition]>,
    archive: Option<&mut RecallArchive>,
) -> FitReport {
    let effective_budget = ((context_budget_tokens as f64) / calibration.max(1.0)).floor() as usize;
    let before_est = estimate_messages_tokens(messages, tools);
    let mut report = FitReport {
        before_est,
        after_est: before_est,
        ..Default::default()
    };
    if effective_budget == 0 || before_est <= effective_budget {
        return report;
    }

    report.trimmed_tools = trim_old_tool_messages(messages, Some(effective_budget), tools, archive);
    let mut est = estimate_messages_tokens(messages, tools);

    if est > effective_budget {
        let cap_tokens = (((effective_budget as f64) * OVERSIZED_MESSAGE_FRACTION) as usize)
            .clamp(256, OVERSIZED_MESSAGE_MAX_TOKENS);
        let cap_chars = (cap_tokens as f64 * 3.5) as usize;
        for m in messages.iter_mut() {
            if m.role == "system" {
                continue;
            }
            if message_tokens(m) > cap_tokens {
                let text = m.text();
                if text.len() > cap_chars {
                    m.content = MessageContent::Text(head_tail_truncate(&text, cap_chars));
                    report.truncated_messages += 1;
                }
            }
        }
        est = estimate_messages_tokens(messages, tools);
    }

    if est > effective_budget {
        let drop_target = ((effective_budget as f64) * DROP_TARGET_FRACTION) as usize;
        let first_non_sys = messages
            .iter()
            .position(|m| m.role != "system")
            .unwrap_or(messages.len());
        let min_keep = PROTECTED_TURNS * 2;
        while est > drop_target && messages.len().saturating_sub(first_non_sys) > min_keep {
            messages.remove(first_non_sys);
            report.dropped_turns += 1;
            sanitize_orphan_tool_results(messages);
            est = estimate_messages_tokens(messages, tools);
        }
        if report.dropped_turns > 0 {
            let insert_at = messages
                .iter()
                .position(|m| m.role != "system")
                .unwrap_or(messages.len());
            let already_has_note = messages
                .get(insert_at)
                .map(|m| m.text() == DROPPED_TURNS_NOTE)
                .unwrap_or(false);
            if !already_has_note {
                messages.insert(insert_at, ChatMessage::user(DROPPED_TURNS_NOTE));
            }
        }
    }

    report.after_est = estimate_messages_tokens(messages, tools);
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calibration_adopts_increases_immediately_and_eases_decreases() {
        let map = TokenCalibrationMap::new();
        assert!((map.get("k") - 1.5).abs() < 1e-6);
        map.record(100, 250, "k");
        assert!((map.get("k") - 2.5).abs() < 1e-6);
        map.record(100, 100, "k");
        assert!(map.get("k") > 1.5 && map.get("k") < 2.5);
    }

    #[test]
    fn dropped_turns_note_placed_after_system_message() {
        let mut msgs = vec![ChatMessage::system("System prompt")];
        for i in 0..20 {
            msgs.push(ChatMessage::user(format!(
                "user turn {i} {}",
                "x".repeat(400)
            )));
            msgs.push(ChatMessage::assistant(format!(
                "assistant turn {i} {}",
                "y".repeat(400)
            )));
        }
        let report = fit_messages_to_budget(&mut msgs, 2000, 1.0, None, None);
        assert!(report.dropped_turns > 0);
        assert_eq!(msgs[0].role, "system");
        assert_eq!(msgs[1].text(), DROPPED_TURNS_NOTE);
    }
}
