//! A Code turn no page started: on the server, the one that tells a session
//! a background command it watched, or a background task it started, has
//! ended (`host_tools::{command_watch, task_notices}` in services). In the app the window runs
//! that turn and keeps the thread; with no window, core runs it, adds it to
//! the session's saved thread itself, and says so with
//! `CoreEvent::CodeSessionTurn`. A page that has the session open follows
//! the turn as its own and saves it as it saves its own turns; core's save
//! then leaves what the page saved alone.
//!
//! A page that has the session open but missed the turn may still hold the
//! thread as it was before it, and save that over core's copy before it reads
//! the thread again. Core keeps each turn it saved until a page has read it
//! ([`UnseenTurns`]), and puts it back into such a save.
//!
//! The thread is the page's `CodeSessionSnapshot` (`src/lib/code/session.ts`);
//! what a turn keeps in it follows `collectTurnMessages`
//! (`src/lib/stores/code/coreOutcome.ts`).

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use serde_json::{json, Map, Value};

use crate::agent::CommandReach;
use crate::agent::HostTurnOptions;
use crate::code::turn::{history_from_stored_thread, was_stopped, TurnHistoryMessage};
use crate::code::{CodeSendTurnRequest, CodeTurnService};
use crate::events::CoreEvent;
use crate::sync_util::LockExt;

/// The thread version the page writes and reads (`CODE_SESSION_VERSION`).
const CODE_SESSION_VERSION: u64 = 1;

/// What a compacted thread's summary is headed with (`SUMMARY_HEADER`).
const SUMMARY_HEADER: &str = "[Summary of this session's earlier turns. Files may have changed since: read a file again rather than relying on this.]";

pub use crate::notice_turn::NoticeEnd;

/// What a Code turn no page started may use, as `user`: their command
/// reach when nothing else decides it (`command_reach_for`), with the tools
/// a browser's Code turn of theirs would be denied there. Auto-fix's turn
/// on the server runs with this.
pub fn unattended_policy(
    core: &crate::HaruspexCore,
    user: Option<&str>,
) -> (HashSet<String>, CommandReach) {
    match core.command_reach_for(user) {
        CommandReach::Own => (HashSet::new(), CommandReach::Own),
        CommandReach::Confined(folders) => {
            crate::tools::reach::confined_policy(folders.as_ref().clone(), false)
        }
        CommandReach::Denied => crate::tools::reach::denied_policy(),
    }
}

impl CodeTurnService {
    /// Run a turn in `session_id` that opens with `body` (and `images`, data
    /// URLs), as `user`, with
    /// the tools and command reach of `policy`, and add it to the session's
    /// saved thread. Waits for the turn to end.
    pub async fn run_notice_turn(
        &self,
        user: Option<&str>,
        session_id: &str,
        (body, images): (String, Vec<String>),
        policy: (HashSet<String>, CommandReach),
    ) -> NoticeEnd {
        let scope = match self.core().scopes.get(user) {
            Ok(scope) => scope,
            Err(e) => return NoticeEnd::Gone(e),
        };
        let row = match scope.db.load_code_session(session_id) {
            Ok(row) => row,
            Err(e) => return NoticeEnd::Gone(e),
        };
        if self.session_busy(session_id) {
            return NoticeEnd::Busy;
        }
        let repo_root = match self.core().folder_for(user, &row.root) {
            Ok(path) => path.to_string_lossy().into_owned(),
            Err(e) => return NoticeEnd::Gone(e),
        };
        let thread = parse_thread(&row.thread);
        let checkpoint_at = thread_messages(&thread).len();
        let req = CodeSendTurnRequest {
            session_id: session_id.to_string(),
            repo_root,
            content: body.clone(),
            thinking_enabled: None,
            reasoning_effort: row.reasoning_effort.clone(),
            images: (!images.is_empty()).then_some(images),
            history: Some(model_history(&thread)),
            read_only: row.read_only,
            custom_instructions: None,
            max_iterations: None,
            title: (!row.title.is_empty()).then(|| row.title.clone()),
            checkpoint_at: Some(checkpoint_at as i64),
            name_from: None,
            spoken: None,
            shown: None,
            user_id: user.map(str::to_string),
        };
        // A page that follows the turn answers its questions; with none,
        // they are declined (`code::notice_prompts`).
        let (prompts, prompts_turn) = self.notice_delegate(user, session_id);
        let host = HostTurnOptions {
            notice: true,
            ..Default::default()
        };
        let ack = match self.start_turn(req, Some(prompts), None, policy, host) {
            Ok(ack) => ack,
            Err(e) => return NoticeEnd::Failed(e),
        };
        let turn_id = ack.turn_id;
        let _ = prompts_turn.set(turn_id.clone());
        scope.events.publish(CoreEvent::CodeSessionTurn {
            session_id: session_id.to_string(),
            turn_id: turn_id.clone(),
            finished: false,
            opening: Some(body.clone()),
        });
        let outcome = self.wait_for_turn(session_id, &turn_id).await;
        let superseded = !self.is_latest_turn(session_id, &turn_id);
        let end = match outcome {
            Some(outcome) if !superseded => {
                let ending = Ending::of(outcome.error.as_deref());
                let kept = kept_messages(&outcome.added, &outcome.from_user, ending);
                let (end, wrote) = save_turn(&scope.db, session_id, checkpoint_at, &body, &kept);
                if wrote {
                    self.unseen_turns().note(session_id, body.as_str(), kept);
                }
                end
            }
            _ => NoticeEnd::Busy,
        };
        self.follow_notice_turn(session_id, &turn_id, false);
        scope.events.publish(CoreEvent::CodeSessionTurn {
            session_id: session_id.to_string(),
            turn_id,
            finished: true,
            opening: None,
        });
        end
    }
}

/// Put the turn in the session's thread as it stands now: a page that
/// followed it may have saved it, or part of it, while it ran. True with
/// `Saved` when core wrote it, false when the page had.
fn save_turn(
    db: &crate::db::UserDb,
    session_id: &str,
    at: usize,
    opening: &str,
    kept: &[Value],
) -> (NoticeEnd, bool) {
    let row = match db.load_code_session(session_id) {
        Ok(row) => row,
        Err(e) => return (NoticeEnd::Gone(e), false),
    };
    let now = crate::time_util::now_ms_u64();
    let Some(thread) = place_turn(&row.thread, at, opening, kept.to_vec(), now) else {
        return (NoticeEnd::Saved, false);
    };
    match db.save_code_session(session_id, &thread, None) {
        Ok(()) => (NoticeEnd::Saved, true),
        Err(e) => (NoticeEnd::Gone(e), false),
    }
}

/// A notice turn core saved into a session's thread: its opening and the
/// messages it kept.
#[derive(Clone, Debug)]
struct UnseenTurn {
    /// Its content, as the thread holds it.
    opening: Value,
    kept: Vec<Value>,
}

/// The notice turns core saved that no page has read yet, by session. A
/// page reads them when it loads the session, or saves a thread that holds
/// them; until then, a thread a page saves without them gets them back.
#[derive(Clone, Default)]
pub(crate) struct UnseenTurns(Arc<Mutex<HashMap<String, Vec<UnseenTurn>>>>);

impl UnseenTurns {
    pub(crate) fn note(&self, session_id: &str, opening: impl Into<Value>, kept: Vec<Value>) {
        self.0
            .lock_or_recover()
            .entry(session_id.to_string())
            .or_default()
            .push(UnseenTurn {
                opening: opening.into(),
                kept,
            });
    }

    fn seen(&self, session_id: &str) {
        self.0.lock_or_recover().remove(session_id);
    }

    /// `raw`, a thread a page is saving, with the turns core saved that it
    /// lacks put back after its messages; None when it lacks none. Those it
    /// holds are seen.
    fn complete(&self, session_id: &str, raw: &str) -> Option<String> {
        let mut unseen = self.0.lock_or_recover();
        let turns = unseen.get_mut(session_id)?;
        let messages = thread_messages(&parse_thread(raw));
        let holds = |opening: &Value| messages.iter().any(|m| is_message(m, "user", opening));
        turns.retain(|t| !holds(&t.opening));
        if turns.is_empty() {
            unseen.remove(session_id);
            return None;
        }
        let mut out = raw.to_string();
        for turn in turns.iter() {
            let at = thread_messages(&parse_thread(&out)).len();
            let now = crate::time_util::now_ms_u64();
            if let Some(next) = place_turn(&out, at, turn.opening.clone(), turn.kept.clone(), now) {
                out = next;
            }
        }
        Some(out)
    }
}

impl CodeTurnService {
    /// A page read session `session_id`: the turns core saved there are its.
    pub fn notice_turns_seen(&self, session_id: &str) {
        self.unseen_turns().seen(session_id);
    }

    /// The thread to store when a page saves `thread` in `session_id`: with
    /// any notice turn core saved that the page missed put back.
    pub fn thread_to_save<'a>(
        &self,
        session_id: &str,
        thread: &'a str,
    ) -> std::borrow::Cow<'a, str> {
        match self.unseen_turns().complete(session_id, thread) {
            Some(out) => std::borrow::Cow::Owned(out),
            None => std::borrow::Cow::Borrowed(thread),
        }
    }
}

/// A stored thread, or an empty object when there is none.
pub(crate) fn parse_thread(raw: &str) -> Value {
    serde_json::from_str::<Value>(raw)
        .ok()
        .filter(|v| v.get("version").and_then(Value::as_u64) == Some(CODE_SESSION_VERSION))
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}))
}

pub(crate) fn thread_messages(thread: &Value) -> Vec<Value> {
    thread
        .get("messages")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// What the model is sent of the thread (`modelThread`): all of it, or the
/// summary of a compacted thread and the messages after it.
fn model_history(thread: &Value) -> Vec<TurnHistoryMessage> {
    let messages = thread_messages(thread);
    let compaction = thread.get("compaction").filter(|c| c.is_object());
    let at = compaction
        .and_then(|c| c.get("at"))
        .and_then(Value::as_u64)
        .map(|at| at as usize)
        .filter(|at| *at > 0 && *at <= messages.len());
    let summary = compaction
        .and_then(|c| c.get("summary"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty());
    match (at, summary) {
        (Some(at), Some(summary)) => {
            let mut out = vec![TurnHistoryMessage {
                role: "system".into(),
                content: format!("{SUMMARY_HEADER}\n\n{summary}"),
                tool_calls: None,
                tool_call_id: None,
            }];
            out.extend(history_from_stored_thread(messages[at..].to_vec()));
            out
        }
        _ => history_from_stored_thread(messages),
    }
}

/// How the turn ended, as `turnResultFromOutcome` reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Ending {
    Complete,
    Stopped,
    Failed,
}

impl Ending {
    /// How a turn that ended with `error` ended.
    pub(crate) fn of(error: Option<&str>) -> Self {
        match error {
            None => Ending::Complete,
            Some(e) if was_stopped(e) => Ending::Stopped,
            Some(_) => Ending::Failed,
        }
    }
}

/// What the page answers a call stopped before it returned with
/// (`STOPPED_CALL_RESULT`).
const STOPPED_CALL_RESULT: &str =
    "Stopped by the user before it finished. Do not run it again unless asked.";

/// One message as the page's thread holds it.
fn thread_message(m: &TurnHistoryMessage) -> Value {
    let content = crate::agent::stored::decode_stored_message_content(&m.content);
    let mut out = Map::new();
    out.insert("role".into(), Value::String(m.role.clone()));
    out.insert(
        "content".into(),
        serde_json::to_value(&content).unwrap_or(Value::String(String::new())),
    );
    if let Some(calls) = m.tool_calls.as_ref().filter(|c| !c.is_empty()) {
        out.insert(
            "tool_calls".into(),
            serde_json::to_value(calls).unwrap_or(Value::Null),
        );
    }
    if let Some(id) = &m.tool_call_id {
        out.insert("tool_call_id".into(), Value::String(id.clone()));
    }
    Value::Object(out)
}

/// The messages a turn appended that belong in the saved thread
/// (`collectTurnMessages`): whole call/result batches, the user's steering
/// and the answer it interrupted, and the answer the turn ended on. A
/// stopped turn keeps its unfinished calls, answered as stopped.
pub(crate) fn kept_messages(
    added: &[TurnHistoryMessage],
    from_user: &[usize],
    ending: Ending,
) -> Vec<Value> {
    let stopped = ending == Ending::Stopped;
    let steered: HashSet<usize> = from_user.iter().copied().collect();
    let answered: HashSet<&str> = added
        .iter()
        .filter(|m| m.role == "tool")
        .filter_map(|m| m.tool_call_id.as_deref())
        .collect();
    let mut kept_calls: HashSet<String> = HashSet::new();
    let mut owed: Vec<String> = Vec::new();
    let mut out = Vec::new();
    let pay = |out: &mut Vec<Value>, owed: &mut Vec<String>| {
        for id in owed.drain(..) {
            out.push(json!({ "role": "tool", "tool_call_id": id, "content": STOPPED_CALL_RESULT }));
        }
    };
    for (i, m) in added.iter().enumerate() {
        if m.role != "tool" {
            pay(&mut out, &mut owed);
        }
        let calls = m.tool_calls.as_ref().filter(|c| !c.is_empty());
        if m.role == "tool" {
            if m.tool_call_id
                .as_ref()
                .is_some_and(|id| kept_calls.contains(id))
            {
                out.push(thread_message(m));
            }
        } else if let (true, Some(calls)) = (m.role == "assistant", calls) {
            let missing: Vec<String> = calls
                .iter()
                .filter(|c| !answered.contains(c.id.as_str()))
                .map(|c| c.id.clone())
                .collect();
            if missing.is_empty() || stopped {
                kept_calls.extend(calls.iter().map(|c| c.id.clone()));
                owed = missing;
                out.push(thread_message(m));
            }
        } else if steered.contains(&i) || (m.role == "assistant" && steered.contains(&(i + 1))) {
            out.push(thread_message(m));
        }
    }
    pay(&mut out, &mut owed);
    if ending == Ending::Complete {
        let answer = added
            .last()
            .filter(|m| m.role == "assistant" && m.tool_calls.as_ref().is_none_or(Vec::is_empty));
        if let Some(answer) = answer {
            let text = crate::agent::stored::decode_stored_message_content(&answer.content).text();
            out.push(json!({ "role": "assistant", "content": text }));
        }
    }
    out
}

/// Whether `m` is `role`'s message with `content`, pictures aside.
pub(crate) fn is_message(m: &Value, role: &str, content: &Value) -> bool {
    m.get("role").and_then(Value::as_str) == Some(role)
        && text_of(m.get("content")) == text_of(Some(content))
}

/// A stored message's text, whether it is one string or in parts.
fn text_of(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(parts)) => parts
            .iter()
            .filter_map(|p| p.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// The keys of a thread's index-keyed sidecars (`messageSteps` and the
/// rest), as `fork_thread` names them.
const INDEX_KEYED: [&str; 4] = [
    "messageSteps",
    "messageStats",
    "messageStops",
    "messageHistorySent",
];

/// `raw` with the turn in it: its opening message at `at` and `kept` after
/// it. None when a page that followed the turn has saved all of it already.
/// What a page saved of it part way through (its opening, the steps so far)
/// is replaced. Otherwise the turn goes after the thread's messages. A thread
/// the page can't read (none yet, or another version) starts again.
pub(crate) fn place_turn(
    raw: &str,
    at: usize,
    opening: impl Into<Value>,
    kept: Vec<Value>,
    now_ms: u64,
) -> Option<String> {
    let opening = opening.into();
    let mut thread = match parse_thread(raw) {
        Value::Object(map) => map,
        _ => Map::new(),
    };
    let mut messages = thread
        .get("messages")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let ours = messages
        .get(at)
        .is_some_and(|m| is_message(m, "user", &opening));
    if ours {
        if messages.len() >= at + 1 + kept.len() {
            return None;
        }
        messages.truncate(at);
        // A checkpoint's steps sat on its last message, which is gone.
        for key in INDEX_KEYED {
            if let Some(Value::Object(map)) = thread.get_mut(key) {
                map.retain(|k, _| k.parse::<usize>().is_ok_and(|i| i < at));
            }
        }
    }
    messages.push(json!({ "role": "user", "content": opening }));
    messages.extend(kept);
    thread.insert("version".into(), json!(CODE_SESSION_VERSION));
    thread.insert("savedAt".into(), json!(now_ms));
    thread.insert("messages".into(), Value::Array(messages));
    for key in INDEX_KEYED {
        thread.entry(key).or_insert_with(|| json!({}));
    }
    Some(Value::Object(thread).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::{WireToolCall, WireToolCallFunction};

    fn msg(role: &str, content: &str) -> TurnHistoryMessage {
        TurnHistoryMessage {
            role: role.into(),
            content: content.into(),
            tool_calls: None,
            tool_call_id: None,
        }
    }

    fn call(ids: &[&str]) -> TurnHistoryMessage {
        TurnHistoryMessage {
            tool_calls: Some(
                ids.iter()
                    .map(|id| WireToolCall {
                        id: (*id).into(),
                        kind: "function".into(),
                        function: WireToolCallFunction {
                            name: "fs_read_text".into(),
                            arguments: "{}".into(),
                        },
                    })
                    .collect(),
            ),
            ..msg("assistant", "")
        }
    }

    fn result(id: &str) -> TurnHistoryMessage {
        TurnHistoryMessage {
            tool_call_id: Some(id.into()),
            ..msg("tool", "ok")
        }
    }

    fn roles(kept: &[Value]) -> Vec<String> {
        kept.iter()
            .map(|m| {
                let role = m["role"].as_str().unwrap();
                match (m.get("tool_calls"), m.get("tool_call_id")) {
                    (Some(_), _) => format!("{role}+calls"),
                    (_, Some(id)) => format!("{role}:{}", id.as_str().unwrap()),
                    _ => format!("{role}:{}", m["content"].as_str().unwrap_or("")),
                }
            })
            .collect()
    }

    /// A finished turn keeps its whole call batches and its answer; the
    /// loop's own nudges and a batch with a missing result go.
    #[test]
    fn a_finished_turn_keeps_its_calls_and_answer() {
        let added = vec![
            call(&["a"]),
            result("a"),
            msg("user", "nudge from the loop"),
            call(&["b", "c"]),
            result("b"),
            msg("assistant", "The build passes."),
        ];
        let kept = kept_messages(&added, &[], Ending::Complete);
        assert_eq!(
            roles(&kept),
            ["assistant+calls", "tool:a", "assistant:The build passes."]
        );
    }

    /// Steering is the user's own words, so it stays, with the answer it
    /// interrupted.
    #[test]
    fn steering_and_the_answer_it_cut_stay() {
        let added = vec![
            msg("assistant", "Looking"),
            msg("user", "check the tests too"),
            msg("assistant", "Done."),
        ];
        let kept = kept_messages(&added, &[1], Ending::Complete);
        assert_eq!(
            roles(&kept),
            [
                "assistant:Looking",
                "user:check the tests too",
                "assistant:Done."
            ]
        );
    }

    /// A stopped turn answers its unfinished calls as stopped; a failed one
    /// keeps only whole batches, and neither has an answer.
    #[test]
    fn a_stopped_turn_answers_its_open_calls() {
        let added = vec![call(&["a", "b"]), result("a")];
        assert_eq!(
            roles(&kept_messages(&added, &[], Ending::Stopped)),
            ["assistant+calls", "tool:a", "tool:b"]
        );
        assert!(kept_messages(&added, &[], Ending::Failed).is_empty());
    }

    /// The turn goes after the thread's messages, and what else the page
    /// keeps (steps, compaction, usage) is left as it was.
    #[test]
    fn the_turn_is_appended_to_the_saved_thread() {
        let raw = json!({
            "version": 1,
            "savedAt": 1,
            "messages": [{ "role": "user", "content": "build it" }],
            "messageSteps": { "0": [] },
            "messageStats": {},
            "messageStops": {},
            "messageHistorySent": {},
            "compaction": null,
            "usage": { "costUsd": 0.5 }
        })
        .to_string();
        let kept = vec![json!({ "role": "assistant", "content": "It passed." })];
        let out: Value =
            serde_json::from_str(&place_turn(&raw, 1, "A background", kept, 9).unwrap()).unwrap();
        let messages = out["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 3);
        assert_eq!(
            messages[1],
            json!({ "role": "user", "content": "A background" })
        );
        assert_eq!(messages[2]["content"], "It passed.");
        assert_eq!(out["messageSteps"], json!({ "0": [] }));
        assert_eq!(out["usage"]["costUsd"], 0.5);
        assert_eq!(out["savedAt"], 9);

        // Nothing the page can read: the thread starts with this turn.
        let out: Value =
            serde_json::from_str(&place_turn("{}", 0, "notice", vec![], 9).unwrap()).unwrap();
        assert_eq!(out["version"], 1);
        assert_eq!(out["messages"].as_array().unwrap().len(), 1);
        assert_eq!(out["messageStats"], json!({}));
    }

    /// A page that missed core's turn and saves its old thread gets the
    /// turn put back; once a page has it (a save that holds it, or a load),
    /// its saves are kept as they are, so a rewind past it stays.
    #[test]
    fn a_stale_save_keeps_the_turn_core_saved() {
        let unseen = UnseenTurns::default();
        let answer = json!({ "role": "assistant", "content": "It passed." });
        unseen.note("s1", "notice", vec![answer.clone()]);
        let earlier = json!({ "role": "user", "content": "build it" });
        let stale =
            json!({ "version": 1, "messages": [earlier], "messageSteps": { "0": ["card"] } })
                .to_string();

        let out: Value = serde_json::from_str(&unseen.complete("s1", &stale).unwrap()).unwrap();
        let notice = json!({ "role": "user", "content": "notice" });
        assert_eq!(out["messages"], json!([earlier, notice, answer]));
        assert_eq!(out["messageSteps"], json!({ "0": ["card"] }));
        // Another session's saves are its own.
        assert_eq!(unseen.complete("s2", &stale), None);

        // A save that holds the turn: seen, and later saves are left alone.
        assert_eq!(unseen.complete("s1", &out.to_string()), None);
        assert_eq!(unseen.complete("s1", &stale), None);

        unseen.note("s1", "notice", vec![answer]);
        unseen.seen("s1");
        assert_eq!(unseen.complete("s1", &stale), None);
    }

    /// A page that followed the turn saved it: all of it is left alone;
    /// part of it (a checkpoint, with steps on its last message) is
    /// replaced by the whole turn.
    #[test]
    fn what_a_following_page_saved_is_kept_or_completed() {
        let answer = json!({ "role": "assistant", "content": "It passed." });
        let thread = |messages: Value, steps: Value| {
            json!({ "version": 1, "messages": messages, "messageSteps": steps }).to_string()
        };
        let earlier = json!({ "role": "user", "content": "build it" });
        let notice = json!({ "role": "user", "content": "notice" });

        let whole = thread(json!([earlier, notice, answer]), json!({ "2": ["card"] }));
        assert_eq!(
            place_turn(&whole, 1, "notice", vec![answer.clone()], 9),
            None
        );

        let call = json!({ "role": "assistant", "content": "", "tool_calls": [] });
        let part = thread(
            json!([earlier, notice, call]),
            json!({ "0": ["old"], "2": ["partial"] }),
        );
        let out: Value = serde_json::from_str(
            &place_turn(&part, 1, "notice", vec![call.clone(), answer.clone()], 9).unwrap(),
        )
        .unwrap();
        assert_eq!(out["messages"], json!([earlier, notice, call, answer]));
        assert_eq!(out["messageSteps"], json!({ "0": ["old"] }));

        // Something else where the turn began: it goes after the thread.
        let moved = thread(
            json!([earlier, { "role": "user", "content": "other" }]),
            json!({}),
        );
        let out: Value = serde_json::from_str(
            &place_turn(&moved, 1, "notice", vec![answer.clone()], 9).unwrap(),
        )
        .unwrap();
        assert_eq!(out["messages"].as_array().unwrap().len(), 4);
    }

    /// A compacted thread is sent as the page sends it: the summary, then
    /// the messages after the cut.
    #[test]
    fn a_compacted_thread_is_sent_from_its_summary() {
        let thread = json!({
            "version": 1,
            "messages": [
                { "role": "user", "content": "one" },
                { "role": "assistant", "content": "two" },
                { "role": "user", "content": "three" }
            ],
            "compaction": { "at": 2, "summary": "They set up the repo.", "summarizedAt": 0 }
        });
        let history = model_history(&thread);
        assert_eq!(history.len(), 2);
        assert_eq!(history[0].role, "system");
        assert!(history[0].content.ends_with("They set up the repo."));
        assert_eq!(history[1].content, "three");

        let whole = model_history(&json!({ "version": 1, "messages": thread["messages"] }));
        assert_eq!(whole.len(), 3);
    }
}
