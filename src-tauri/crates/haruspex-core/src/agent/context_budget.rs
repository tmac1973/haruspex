//! Deterministic pre-send context budget guard, self-calibrating token ratio,
//! largest-first tool trimming, and `RecallArchive` for `recall_result`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex};

use crate::agent::receipt::receipt_for;
use crate::agent::token_estimate::{
    estimate_messages_tokens, estimate_tokens, message_tokens, PER_MESSAGE_OVERHEAD_TOKENS,
    TOKEN_BYTES_RATIO,
};
use crate::agent::types::{ChatMessage, MessageContent, MessageContentPart};
use crate::skills::content::holds_skill;
use crate::sync_util::LockExt;
use crate::tools::native::todo::{is_open, TODO_WRITE};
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
    /// The estimated tokens this tool round's recalls may hand back between
    /// them (no limit when `None`), and how many they have.
    round_room: Option<usize>,
    round_used: usize,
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

    /// Keep `text` before it is cut or stubbed. A result that was cut before
    /// names the id of its whole text: that id is returned, so the cut copy
    /// never takes the whole one's place.
    pub fn keep(&mut self, label: &str, text: &str) -> String {
        let known = self.entries.iter().find(|(id, (_, whole))| {
            whole.len() > text.len()
                && [" id=", " with id "]
                    .iter()
                    .any(|named| text.contains(&format!("{RECALL_TOOL}{named}\"{id}\"")))
        });
        match known {
            Some((id, _)) => id.clone(),
            None => self.store(label.to_string(), text.to_string()),
        }
    }

    pub fn get(&self, id: &str) -> Option<&(String, String)> {
        self.entries.get(id.trim())
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// A new tool round starts, whose recalls have `room` tokens between them.
    pub fn start_round(&mut self, room: Option<usize>) {
        self.round_room = room;
        self.round_used = 0;
    }

    /// The tokens this round's recalls may still hand back.
    pub fn room_left(&self) -> usize {
        self.round_room
            .map_or(usize::MAX, |room| room.saturating_sub(self.round_used))
    }

    /// Whether a recall has handed anything back this round.
    pub fn recalled_this_round(&self) -> bool {
        self.round_used > 0
    }

    /// Count `tokens` of recalled text against this round.
    pub fn spend(&mut self, tokens: usize) {
        self.round_used += tokens;
    }

    pub fn stub_for(&self, id: &str, chars: usize, label: &str) -> String {
        let receipt = self
            .get(id)
            .map(|(_, text)| receipt_for(text))
            .unwrap_or_default();
        format!(
            "[Trimmed to free context ({chars} chars from {label}). {receipt} Call recall_result(id=\"{id}\") to read it back verbatim.]"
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

impl FitReport {
    /// What the fit did, in one sentence for the user. None when it changed
    /// nothing.
    pub fn notice(&self) -> Option<String> {
        if self.dropped_turns > 0 {
            return Some("Left out the oldest messages to fit the model's context.".into());
        }
        let what = match (
            self.truncated_messages > 0 || self.forced,
            self.trimmed_tools,
        ) {
            (true, true) => "long messages and older tool results",
            (true, false) => "long messages",
            (false, true) => "older tool results",
            (false, false) => return None,
        };
        Some(format!("Shortened {what} to fit the model's context."))
    }
}

fn already_cut(text: &str) -> bool {
    text.starts_with("[Trimmed") || text.starts_with("[Removed to fit context")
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

/// The call a tool result answers, for its stub: its tool and what it was
/// about, `run_command(npm test)`.
fn describe_tool_call(messages: &[ChatMessage], tool_idx: usize) -> String {
    const ABOUT: [&str; 6] = ["path", "pattern", "query", "command", "url", "id"];
    let id = messages[tool_idx].tool_call_id.as_deref();
    let call = messages[..tool_idx]
        .iter()
        .rev()
        .filter_map(|m| m.tool_calls.as_ref())
        .flatten()
        .find(|c| Some(c.id.as_str()) == id);
    let Some(call) = call else {
        return "tool".into();
    };
    let args: serde_json::Value =
        serde_json::from_str(&call.function.arguments).unwrap_or_default();
    match ABOUT
        .iter()
        .find_map(|key| args.get(key).and_then(|v| v.as_str()))
    {
        Some(about) => format!(
            "{}({})",
            call.function.name,
            about.chars().take(120).collect::<String>()
        ),
        None => call.function.name.clone(),
    }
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
        if already_cut(&text) || holds_skill("tool", &text) {
            continue;
        }
        let name = tool_name_for(messages, idx).unwrap_or_else(|| "tool".into());
        if name == ASK_USER_TOOL {
            continue;
        }
        let recalled = name == RECALL_TOOL;
        let label = describe_tool_call(messages, idx);
        candidates.push((idx, text, message_tokens(&messages[idx]), recalled, label));
    }
    if candidates.is_empty() {
        return false;
    }

    let make_stub = |archive: &mut Option<&mut RecallArchive>, label: &str, text: &str| -> String {
        if let Some(arch) = archive.as_deref_mut() {
            let id = arch.keep(label, text);
            arch.stub_for(&id, text.len(), label)
        } else {
            format!(
                "[Trimmed: {} chars dropped to free context. The result of {label} is no longer in scope — call the tool again if you still need it.]",
                text.len()
            )
        }
    };

    let Some(target) = budget else {
        for (idx, text, _, _, label) in candidates {
            let stub = make_stub(&mut archive, &label, &text);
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
    for (idx, text, tokens, _, label) in candidates {
        if running <= target {
            break;
        }
        let stub = make_stub(&mut archive, &label, &text);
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

/// `text` cut to about `max_bytes`: its start and its end, with a note
/// between them that ends with `hint`. Bytes, as the token estimate counts.
pub(crate) fn head_tail_truncate(text: &str, max_bytes: usize, hint: &str) -> String {
    if text.len() <= max_bytes || max_bytes < 64 {
        return text.to_string();
    }
    let mut head_end = max_bytes * 2 / 3;
    let mut tail_start = text.len() - (max_bytes - head_end);
    while !text.is_char_boundary(head_end) {
        head_end -= 1;
    }
    while !text.is_char_boundary(tail_start) {
        tail_start += 1;
    }
    let omitted = text[head_end..tail_start].chars().count();
    format!(
        "{}\n\n[… {omitted} chars truncated to fit context{hint} …]\n\n{}",
        &text[..head_end],
        &text[tail_start..]
    )
}

/// Put `text` in place of a message's words. Its pictures stay.
fn replace_text(content: &mut MessageContent, text: String) {
    match content {
        MessageContent::Text(old) => *old = text,
        MessageContent::Parts(parts) => {
            parts.retain(|p| matches!(p, MessageContentPart::ImageUrl { .. }));
            parts.insert(0, MessageContentPart::Text { text });
        }
    }
}

/// Keep the whole text of the tool result at `idx` before it is cut, and say
/// how to read it back. Empty for any other message, or with no archive.
fn keep_before_cut(
    messages: &[ChatMessage],
    idx: usize,
    archive: &mut Option<&mut RecallArchive>,
) -> String {
    if messages[idx].role != "tool" {
        return String::new();
    }
    let Some(archive) = archive.as_deref_mut() else {
        return String::new();
    };
    let id = archive.keep(&describe_tool_call(messages, idx), &messages[idx].text());
    format!("; exact full text: recall_result id=\"{id}\"")
}

/// The message at `idx` and what must go with it: a round of tool calls, its
/// calls message and every result, goes whole.
fn dropping_unit(messages: &[ChatMessage], idx: usize) -> Vec<usize> {
    let calls = |m: &ChatMessage, id: &str| {
        m.tool_calls
            .as_ref()
            .is_some_and(|calls| calls.iter().any(|c| c.id == id))
    };
    let call_idx = match (messages[idx].role.as_str(), &messages[idx].tool_call_id) {
        ("tool", Some(id)) => match messages[..idx].iter().rposition(|m| calls(m, id)) {
            Some(at) => at,
            None => return vec![idx],
        },
        _ => idx,
    };
    if messages[call_idx].tool_calls.is_none() {
        return vec![idx];
    }
    let mut unit = vec![call_idx];
    // Results follow their call directly, and a server may reuse ids later.
    for (i, m) in messages.iter().enumerate().skip(call_idx + 1) {
        let answers = m.role == "tool"
            && m.tool_call_id
                .as_deref()
                .is_some_and(|id| calls(&messages[call_idx], id));
        if !answers {
            break;
        }
        unit.push(i);
    }
    unit
}

/// The id of the call that wrote the newest to-do list and where it is, while
/// that list has work left.
fn open_todo_call(messages: &[ChatMessage]) -> Option<(usize, String)> {
    let (at, id, open) = messages.iter().enumerate().rev().find_map(|(at, m)| {
        let calls = m.tool_calls.as_ref()?;
        calls
            .iter()
            .rev()
            .filter(|c| c.function.name == TODO_WRITE)
            .find_map(|c| Some((at, c.id.clone(), is_open(&c.function.arguments)?)))
    })?;
    open.then_some((at, id))
}

/// What stays of message `i` when its round is dropped and the round holds
/// the open to-do list (`todo`): the list's own call, or its result.
fn todo_part(messages: &[ChatMessage], i: usize, todo: &(usize, String)) -> Option<ChatMessage> {
    let (at, id) = todo;
    let message = &messages[i];
    if i > *at {
        return (message.tool_call_id.as_ref() == Some(id)).then(|| message.clone());
    }
    let mut call = message.clone();
    call.tool_calls.as_mut()?.retain(|c| c.id == *id);
    Some(call)
}

/// Drop the oldest messages until the estimate is under `target`. The last
/// `PROTECTED_TURNS` pairs stay, and so do the message the turn answers
/// (`asked`, by how it starts) and the latest user message: one long turn is
/// that message and then only tool rounds, so it can be the oldest here. In
/// the turn itself, the user's answers to questions stay, and a dropped
/// round leaves the words the user has already read. The newest to-do list
/// stays while it has work left, without the calls it was sent with: it is
/// what the model has of its plan. Returns how many went.
fn drop_oldest_turns(
    messages: &mut Vec<ChatMessage>,
    target: usize,
    tools: Option<&[ToolDefinition]>,
    asked: Option<&str>,
) -> usize {
    let order: Vec<usize> = (0..messages.len())
        .filter(|&i| messages[i].role != "system" && messages[i].text() != DROPPED_TURNS_NOTE)
        .collect();
    let protected = PROTECTED_TURNS * 2;
    if order.len() <= protected {
        return 0;
    }
    let latest_user = order
        .iter()
        .rev()
        .copied()
        .find(|&i| messages[i].role == "user");
    let asked_at = asked_position(messages, asked).or(latest_user);
    let mut keep: HashSet<usize> = order[order.len() - protected..].iter().copied().collect();
    keep.extend(latest_user);
    keep.extend(asked_at);

    let in_turn = |i: usize| asked_at.is_some_and(|at| i > at);
    let asks_user = |m: &ChatMessage| {
        m.tool_calls
            .as_ref()
            .is_some_and(|calls| calls.iter().any(|c| c.function.name == ASK_USER_TOOL))
    };
    let mut running = estimate_messages_tokens(messages, tools);
    let mut gone: HashSet<usize> = HashSet::new();
    let mut words: BTreeMap<usize, ChatMessage> = BTreeMap::new();
    let todo = open_todo_call(messages);
    let mut list: BTreeMap<usize, ChatMessage> = BTreeMap::new();
    for &idx in &order {
        if running <= target {
            break;
        }
        if gone.contains(&idx) {
            continue;
        }
        let unit = dropping_unit(messages, idx);
        if unit.iter().any(|i| keep.contains(i))
            || unit.iter().any(|&i| in_turn(i) && asks_user(&messages[i]))
        {
            continue;
        }
        let holds_list = todo.as_ref().filter(|(at, _)| unit.contains(at));
        // Nothing but the list: there is no more to take out of it.
        let calls_at = |at: usize| messages[at].tool_calls.as_ref().map_or(0, Vec::len);
        if holds_list.is_some_and(|(at, _)| calls_at(*at) == 1) {
            continue;
        }
        for i in unit {
            gone.insert(i);
            running = running.saturating_sub(message_tokens(&messages[i]));
            if let Some(kept) = holds_list.and_then(|todo| todo_part(messages, i, todo)) {
                running += message_tokens(&kept);
                list.insert(i, kept);
                continue;
            }
            let text = messages[i].text();
            if in_turn(i) && messages[i].tool_calls.is_some() && !text.trim().is_empty() {
                let said = ChatMessage::assistant(text.trim());
                running += message_tokens(&said);
                words.insert(i, said);
            }
        }
    }
    while running > target {
        let Some((_, said)) = words.pop_first() else {
            break;
        };
        running = running.saturating_sub(message_tokens(&said));
    }
    if gone.is_empty() {
        return 0;
    }
    *messages = std::mem::take(messages)
        .into_iter()
        .enumerate()
        .filter_map(|(i, m)| {
            if gone.contains(&i) {
                list.remove(&i).or_else(|| words.remove(&i))
            } else {
                Some(m)
            }
        })
        .collect();
    sanitize_orphan_tool_results(messages);
    gone.len()
}

/// Where the message the turn answers is: the last user message that starts
/// as `asked` does. The loop's own prompts are user messages too, and a cut
/// keeps a message's start.
fn asked_position(messages: &[ChatMessage], asked: Option<&str>) -> Option<usize> {
    let start: String = asked?.chars().take(40).collect();
    if start.trim().is_empty() {
        return None;
    }
    messages
        .iter()
        .rposition(|m| m.role == "user" && m.text().starts_with(&start))
}

const REMOVED: &str = "[Removed to fit context";

/// The last resort: cut messages until the estimate is under `budget`. First
/// any message over a quarter of the budget, halved, biggest first; then
/// every other one replaced with a marker; then the system prompt, halved.
/// A question under that quarter is never cut.
fn force_fit(
    messages: &mut [ChatMessage],
    budget: usize,
    tools: Option<&[ToolDefinition]>,
    asked: Option<&str>,
    archive: &mut Option<&mut RecallArchive>,
) {
    let big = (budget as f64 * OVERSIZED_MESSAGE_FRACTION) as usize;
    let question =
        asked_position(messages, asked).or_else(|| messages.iter().rposition(|m| m.role == "user"));
    for _ in 0..100 {
        if estimate_messages_tokens(messages, tools) <= budget {
            return;
        }
        let pick = (0..messages.len())
            .filter(|&i| {
                let text = messages[i].text();
                !text.is_empty() && !text.starts_with(REMOVED)
            })
            .filter_map(|i| {
                let tokens = estimate_tokens(&messages[i].text());
                let tier = if messages[i].role == "system" {
                    1
                } else if tokens > big {
                    3
                } else if Some(i) == question {
                    return None;
                } else {
                    2
                };
                Some((tier, tokens, i))
            })
            .max();
        let Some((tier, _, i)) = pick else {
            return;
        };
        let text = messages[i].text();
        let hint = keep_before_cut(messages, i, archive);
        let half = text.len() / 2;
        let cut = (tier != 2)
            .then(|| head_tail_truncate(&text, half, &hint))
            .filter(|cut| cut.len() < text.len())
            .unwrap_or_else(|| format!("{REMOVED}{hint}.]"));
        replace_text(&mut messages[i].content, cut);
    }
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
/// 3. Drop oldest non-system turns (see [`drop_oldest_turns`]) and insert
///    `DROPPED_TURNS_NOTE` as a post-system user note (preserving system KV cache!).
/// 4. Cut what is left until it fits.
pub fn fit_messages_to_budget(
    messages: &mut Vec<ChatMessage>,
    context_budget_tokens: usize,
    calibration: f64,
    tools: Option<&[ToolDefinition]>,
    archive: Option<&mut RecallArchive>,
) -> FitReport {
    fit_turn_to_budget(
        messages,
        context_budget_tokens,
        calibration,
        tools,
        archive,
        None,
    )
}

/// [`fit_messages_to_budget`] for a turn that answers the user message
/// `asked`, which stays however many messages follow it.
pub fn fit_turn_to_budget(
    messages: &mut Vec<ChatMessage>,
    context_budget_tokens: usize,
    calibration: f64,
    tools: Option<&[ToolDefinition]>,
    mut archive: Option<&mut RecallArchive>,
    asked: Option<&str>,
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

    report.trimmed_tools = trim_old_tool_messages(
        messages,
        Some(effective_budget),
        tools,
        archive.as_deref_mut(),
    );
    let mut est = estimate_messages_tokens(messages, tools);

    if est > effective_budget {
        let cap_tokens = (((effective_budget as f64) * OVERSIZED_MESSAGE_FRACTION) as usize)
            .clamp(256, OVERSIZED_MESSAGE_MAX_TOKENS);
        let cap_bytes = (cap_tokens as f64 * TOKEN_BYTES_RATIO) as usize;
        for i in 0..messages.len() {
            let text = messages[i].text();
            if messages[i].role == "system"
                || message_tokens(&messages[i]) <= cap_tokens
                || text.len() <= cap_bytes
                || holds_skill(&messages[i].role, &text)
            {
                continue;
            }
            let hint = keep_before_cut(messages, i, &mut archive);
            let cut = head_tail_truncate(&text, cap_bytes, &hint);
            replace_text(&mut messages[i].content, cut);
            report.truncated_messages += 1;
        }
        est = estimate_messages_tokens(messages, tools);
    }

    if est > effective_budget {
        let drop_target = ((effective_budget as f64) * DROP_TARGET_FRACTION) as usize;
        report.dropped_turns = drop_oldest_turns(messages, drop_target, tools, asked);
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

    // When the tools leave the messages almost nothing, no cut would help: the
    // estimate runs high, so what is left may still fit.
    let tools_only = estimate_messages_tokens(&[], tools);
    if estimate_messages_tokens(messages, tools) > effective_budget
        && tools_only < effective_budget * 3 / 4
    {
        report.forced = true;
        force_fit(messages, effective_budget, tools, asked, &mut archive);
    }

    report.after_est = estimate_messages_tokens(messages, tools);
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::types::{WireToolCall, WireToolCallFunction};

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
    fn the_notice_says_in_plain_words_what_the_fit_did() {
        let notice = |trimmed_tools, truncated_messages, dropped_turns, forced| {
            FitReport {
                trimmed_tools,
                truncated_messages,
                dropped_turns,
                forced,
                ..Default::default()
            }
            .notice()
        };
        assert_eq!(notice(false, 0, 0, false), None);
        for (said, expected) in [
            (notice(true, 0, 0, false), "Shortened older tool results"),
            (notice(false, 2, 0, false), "Shortened long messages"),
            (notice(false, 0, 0, true), "Shortened long messages"),
            (
                notice(true, 1, 0, false),
                "Shortened long messages and older tool results",
            ),
            (notice(true, 1, 3, true), "Left out the oldest messages"),
        ] {
            assert_eq!(
                said.unwrap(),
                format!("{expected} to fit the model's context.")
            );
        }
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

    const TASK: &str = "TASK: write the manual, then list its pages.";

    /// A tool round: a call of `name`, and `results` results of `bytes`.
    fn round(id: &str, name: &str, results: usize, bytes: usize) -> Vec<ChatMessage> {
        let calls = (0..results)
            .map(|i| WireToolCall {
                id: format!("{id}-{i}"),
                kind: "function".into(),
                function: WireToolCallFunction {
                    name: name.into(),
                    arguments: format!(r#"{{"path":"{id}-{i}.md"}}"#),
                },
            })
            .collect();
        let mut out = vec![ChatMessage::assistant_with_tools(None, calls)];
        out.extend((0..results).map(|i| {
            ChatMessage::tool(
                format!("{id}-{i}"),
                format!("RESULT {id}-{i} {}", "word ".repeat(bytes / 5)),
            )
        }));
        out
    }

    fn all_text(messages: &[ChatMessage]) -> String {
        messages
            .iter()
            .map(|m| m.text())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn a_long_turn_keeps_the_message_it_answers() {
        let mut msgs = vec![ChatMessage::system("s"), ChatMessage::user(TASK)];
        for i in 0..12 {
            let mut one = round(&format!("w{i}"), "fs_write_text", 1, 40);
            one[0].tool_calls.as_mut().unwrap()[0].function.arguments = "x".repeat(3_000);
            msgs.extend(one);
        }
        // The loop's own prompt is the latest user message.
        msgs.push(ChatMessage::user("Continue."));
        let report = fit_turn_to_budget(&mut msgs, 6_000, 1.0, None, None, Some(TASK));
        assert!(report.dropped_turns > 0);
        assert!(report.after_est <= 6_000);
        assert_eq!(msgs[1].text(), DROPPED_TURNS_NOTE);
        assert_eq!(msgs[2].text(), TASK);
        assert_eq!(msgs.last().unwrap().text(), "Continue.");
        // Every call left has its result, and every result its call.
        for (i, m) in msgs.iter().enumerate() {
            if m.tool_calls.is_some() {
                assert_eq!(msgs[i + 1].role, "tool");
            }
        }
    }

    #[test]
    fn a_large_batch_of_results_keeps_the_newest() {
        let mut msgs = vec![ChatMessage::system("s"), ChatMessage::user(TASK)];
        msgs.extend(round("r", "fs_read_text", 12, 16_000));
        let mut archive = RecallArchive::new();
        let report = fit_messages_to_budget(&mut msgs, 14_000, 1.5, None, Some(&mut archive));
        assert!(report.after_est <= 14_000 * 2 / 3, "{report:?}");
        assert_eq!(msgs.len(), 15, "nothing was dropped");
        assert!(all_text(&msgs).contains("RESULT r-11"));
        assert!(archive.get("r1").unwrap().0.contains("fs_read_text(r-"));
    }

    #[test]
    fn a_prompt_that_nothing_can_be_dropped_from_is_cut_to_fit() {
        let mut msgs = vec![ChatMessage::system("s"), ChatMessage::user(TASK)];
        for i in 0..6 {
            msgs.push(ChatMessage::assistant(format!("{i} {}", "a ".repeat(900))));
        }
        let report = fit_messages_to_budget(&mut msgs, 1_200, 1.0, None, None);
        assert!(report.forced);
        assert!(report.after_est <= 1_200, "{report:?}");
        assert_eq!(msgs[0].text(), "s");
        assert_eq!(msgs[1].text(), TASK);
    }

    #[test]
    fn a_question_is_not_cut_when_the_tools_alone_fill_the_budget() {
        let tools = [ToolDefinition::function(
            "big",
            "d".repeat(8_000),
            serde_json::json!({}),
        )];
        let mut msgs = vec![
            ChatMessage::system("s".repeat(3_000)),
            ChatMessage::user(TASK),
        ];
        let report = fit_messages_to_budget(&mut msgs, 2_000, 1.0, Some(&tools), None);
        assert!(!report.forced);
        assert_eq!(msgs[0].text().len(), 3_000);
        assert_eq!(msgs[1].text(), TASK);
    }

    #[test]
    fn a_question_the_user_answered_and_words_already_read_outlive_their_round() {
        let mut msgs = vec![ChatMessage::system("s"), ChatMessage::user(TASK)];
        msgs.extend(round("q", ASK_USER_TOOL, 1, 40));
        let mut said = round("a", "fs_read_text", 1, 6_000);
        said[0].content = "Page one is done.".into();
        msgs.extend(said);
        // Long arguments, which no stub shortens: whole rounds have to go.
        for i in 0..8 {
            let mut one = round(&format!("b{i}"), "fs_write_text", 1, 40);
            one[0].tool_calls.as_mut().unwrap()[0].function.arguments = "x".repeat(3_000);
            msgs.extend(one);
        }
        let report = fit_messages_to_budget(&mut msgs, 5_900, 1.0, None, None);
        let text = all_text(&msgs);
        assert!(report.dropped_turns > 0, "{report:?}");
        assert!(text.contains("RESULT q-0"));
        assert!(text.contains("Page one is done."));
        assert!(!text.contains("a-0"));
    }

    /// A round that writes the to-do list beside a write with long arguments.
    fn list_round(id: &str, last: &str) -> Vec<ChatMessage> {
        let mut out = round(id, "fs_write_text", 2, 40);
        let calls = out[0].tool_calls.as_mut().unwrap();
        calls[0].function.arguments = "x".repeat(3_000);
        calls[1].function.name = TODO_WRITE.into();
        calls[1].function.arguments = serde_json::json!({ "todos": [
            { "content": format!("first of {id}"), "status": "completed" },
            { "content": format!("last of {id}"), "status": last }
        ] })
        .to_string();
        out
    }

    /// The calls left, each as its name and arguments.
    fn calls_left(messages: &[ChatMessage]) -> Vec<(String, String)> {
        messages
            .iter()
            .filter_map(|m| m.tool_calls.as_ref())
            .flatten()
            .map(|c| (c.function.name.clone(), c.function.arguments.clone()))
            .collect()
    }

    #[test]
    fn the_newest_to_do_list_outlives_its_round_while_it_has_work_left() {
        for (last, stays) in [("in_progress", true), ("completed", false)] {
            let mut msgs = vec![ChatMessage::system("s"), ChatMessage::user(TASK)];
            msgs.extend(list_round("old", "pending"));
            msgs.extend(list_round("new", last));
            for i in 0..8 {
                let mut one = round(&format!("b{i}"), "fs_write_text", 1, 40);
                one[0].tool_calls.as_mut().unwrap()[0].function.arguments = "x".repeat(3_000);
                msgs.extend(one);
            }
            let mut again = Vec::new();
            for _ in 0..2 {
                let report = fit_messages_to_budget(&mut msgs, 5_900, 1.0, None, None);
                assert!(report.after_est <= 5_900, "{report:?}");
                again.push(report.dropped_turns > 0);
                let left = calls_left(&msgs);
                let lists: Vec<_> = left.iter().filter(|(name, _)| name == TODO_WRITE).collect();
                assert_eq!(lists.len(), usize::from(stays), "{last}");
                assert!(lists.iter().all(|(_, args)| args.contains("last of new")));
                // Every call left has its result, right after it.
                for (i, m) in msgs.iter().enumerate() {
                    for (k, call) in m.tool_calls.iter().flatten().enumerate() {
                        let answer = msgs[i + 1 + k].tool_call_id.as_ref();
                        assert_eq!(answer, Some(&call.id));
                    }
                }
            }
            // The second fit had nothing to do.
            assert_eq!(again, [true, false]);
        }
    }

    #[test]
    fn a_long_message_in_any_script_gets_shorter_and_keeps_its_pictures() {
        for letter in ["a", "字"] {
            let text = format!("START{}END", letter.repeat(6_000));
            let cut = head_tail_truncate(&text, 4_000, "");
            assert!(cut.len() < 4_100, "{letter}: {}", cut.len());
            assert!(cut.starts_with("START") && cut.ends_with("END"));
            assert!(!cut.contains("… 0 chars"));
        }
        let mut content = MessageContent::from_user_input("long", &["data:a".to_string()]);
        replace_text(&mut content, "cut".into());
        assert_eq!(content.text(), "cut");
        assert_eq!(content.image_urls(), ["data:a"]);
    }

    #[test]
    fn a_result_cut_and_then_stubbed_reads_back_whole() {
        let mut archive = RecallArchive::new();
        let whole = format!("start {} end", "x".repeat(5_000));
        let id = archive.keep("run_command(npm test)", &whole);
        let cut = head_tail_truncate(&whole, 500, &format!("; recall_result id=\"{id}\""));
        assert_eq!(archive.keep("run_command(npm test)", &cut), id);
        assert_eq!(archive.get(&id).unwrap().1, whole);
        assert_ne!(archive.keep("other", "another result"), id);
    }

    /// A turn that loaded a skill and then read `pages` pages, each of which
    /// quotes the skill tag, and the skill's text.
    fn turn_with_a_skill(pages: usize) -> (Vec<ChatMessage>, String) {
        let skill = format!(
            "<skill_content name=\"waves\">\n{}\n</skill_content>",
            "step ".repeat(4_000)
        );
        let page = format!(
            "About <skill_content name=\"x\">. {}",
            "word ".repeat(4_000)
        );
        let mut messages = vec![ChatMessage::system("s"), ChatMessage::user("make waves")];
        for i in 0..=pages {
            let id = format!("c{i}");
            let (name, text) = match i {
                0 => ("load_skill", &skill),
                _ => ("fetch_url", &page),
            };
            messages.push(ChatMessage::assistant_with_tools(
                None,
                vec![WireToolCall {
                    id: id.clone(),
                    kind: "function".into(),
                    function: WireToolCallFunction {
                        name: name.into(),
                        arguments: "{}".into(),
                    },
                }],
            ));
            messages.push(ChatMessage::tool(&id, text.clone()));
        }
        (messages, skill)
    }

    fn result_of(messages: &[ChatMessage], id: &str) -> String {
        let found = messages
            .iter()
            .find(|m| m.tool_call_id.as_deref() == Some(id));
        found.map(|m| m.text()).unwrap_or_default()
    }

    #[test]
    fn a_loaded_skill_is_not_stubbed_and_a_page_that_quotes_one_is() {
        let (mut messages, skill) = turn_with_a_skill(PRESERVE_RECENT_TOOL_MESSAGES + 1);
        let over_by_little = estimate_messages_tokens(&messages, None) - 100;
        let report = fit_turn_to_budget(&mut messages, over_by_little, 1.0, None, None, None);
        assert!(report.trimmed_tools, "{report:?}");
        assert_eq!(result_of(&messages, "c0"), skill);
        assert!(already_cut(&result_of(&messages, "c1")));
    }

    #[test]
    fn a_loaded_skill_is_not_cut_short_when_a_long_page_is() {
        let (mut messages, skill) = turn_with_a_skill(1);
        let over_by_little = estimate_messages_tokens(&messages, None) - 100;
        let report = fit_turn_to_budget(&mut messages, over_by_little, 1.0, None, None, None);
        assert_eq!(report.truncated_messages, 1, "{report:?}");
        assert_eq!(result_of(&messages, "c0"), skill);
        assert!(result_of(&messages, "c1").contains("truncated to fit context"));
    }
}
