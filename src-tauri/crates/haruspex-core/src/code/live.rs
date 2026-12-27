//! A Code session's turn as every page that has the session open sees it.
//! The page that sent a turn follows it and saves it. Any other page (the
//! desktop's window, a browser, one opened mid-turn) is told a turn runs
//! (`CoreEvent::CodeSessionTurn`), reads what it has done so far
//! ([`CodeTurnService::turn_live`]) and follows the stream from there.
//!
//! Once the turn is over, core waits for the page that sent it to save it,
//! then says so, and the others read the thread again ([`TurnKeeper`]). When
//! that page is gone, core saves the answer itself.

use std::time::Duration;

use serde::Serialize;
use serde_json::Value;

use crate::code::notice::{
    is_message, kept_messages, parse_thread, place_turn, thread_messages, Ending, UnseenTurns,
};
use crate::code::turn::{TurnRecord, TurnRecords};
use crate::code::CodeTurnService;
use crate::events::CoreEvent;
use crate::scope::UserScope;
use crate::sync_util::LockExt;

/// How long the page that sent a turn has to save it before core does. The
/// page first gives the folder back and reads its git state.
pub(crate) const SAVE_WAIT: Duration = Duration::from_secs(5);
const SAVE_CHECK: Duration = Duration::from_millis(250);

/// A running turn, for a page that didn't send it.
#[derive(Clone, Debug, Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct CodeTurnLive {
    pub turn_id: String,
    /// The message it opened with, as stored content.
    pub opening: String,
    /// Where that message is in the session's thread.
    #[ts(type = "number | null")]
    pub at: Option<i64>,
    /// No page sent it: the turn that says a watched background command has
    /// ended.
    pub notice: bool,
    /// What it has published so far, joined up.
    pub events: Vec<CoreEvent>,
    /// The number of the last event in `events`: the stream's later ones go
    /// on from there.
    #[ts(type = "number")]
    pub seq: u64,
}

impl CodeTurnService {
    /// The turn that runs in `user`'s session `session_id` now, or None.
    pub fn turn_live(&self, user: Option<&str>, session_id: &str) -> Option<CodeTurnLive> {
        let record = self.latest_turn(session_id)?;
        let (events, seq) = self
            .core()
            .scopes
            .get(user)
            .ok()?
            .events
            .tape(session_id, &record.turn_id)?;
        Some(CodeTurnLive {
            turn_id: record.turn_id,
            opening: record.opening,
            at: record.at,
            notice: record.notice,
            events,
            seq,
        })
    }

    /// Take the notice that background subtask `subtask_id` has ended: true
    /// for the first page that asks, so that only one gives the agent a turn
    /// with it.
    pub fn take_subtask_notice(&self, session_id: &str, subtask_id: &str) -> bool {
        self.notices_taken()
            .lock_or_recover()
            .insert((session_id.to_string(), subtask_id.to_string()))
    }
}

/// Tells the pages that have the session open about a turn, and sees that it
/// is saved.
pub(crate) struct TurnKeeper {
    pub(crate) scope: UserScope,
    pub(crate) turns: TurnRecords,
    pub(crate) unseen: UnseenTurns,
    pub(crate) session_id: String,
    pub(crate) record: TurnRecord,
    /// How long its page has to save it ([`SAVE_WAIT`]).
    pub(crate) wait: Duration,
}

impl TurnKeeper {
    fn publish(&self, finished: bool) {
        self.scope.events.publish(CoreEvent::CodeSessionTurn {
            session_id: self.session_id.clone(),
            turn_id: self.record.turn_id.clone(),
            finished,
            opening: None,
        });
    }

    /// The turn has started. A notice turn says so itself (`code::notice`).
    pub(crate) fn started(&self) {
        if !self.record.notice {
            self.publish(false);
        }
    }

    /// The turn is over: wait until it is in the saved thread, save it if its
    /// page doesn't, and say it has finished.
    pub(crate) async fn settle(&self) {
        if self.record.notice {
            return;
        }
        if let Some(at) = self.record.at.and_then(|at| usize::try_from(at).ok()) {
            self.see_saved(at).await;
        }
        self.publish(true);
    }

    async fn see_saved(&self, at: usize) {
        let outcome = self.record.outcome();
        let ending = Ending::of(outcome.error.as_deref());
        let kept = kept_messages(&outcome.added, &outcome.from_user, ending);
        let opening = serde_json::to_value(crate::agent::stored::decode_stored_message_content(
            &self.record.opening,
        ))
        .unwrap_or_default();
        let deadline = tokio::time::Instant::now() + self.wait;
        loop {
            // Another turn has the session: its pages read the thread at its end.
            if !self.is_latest() {
                return;
            }
            let Ok(row) = self.scope.db.load_code_session(&self.session_id) else {
                return;
            };
            if holds_turn(&row.thread, at, &opening, &kept) {
                return;
            }
            if tokio::time::Instant::now() >= deadline {
                // A stopped or failed turn's steps were saved as it ran.
                if ending == Ending::Complete {
                    self.save(&row.thread, at, opening, kept);
                }
                return;
            }
            tokio::time::sleep(SAVE_CHECK).await;
        }
    }

    fn is_latest(&self) -> bool {
        self.turns
            .lock_or_recover()
            .get(&self.session_id)
            .is_some_and(|r| r.turn_id == self.record.turn_id)
    }

    fn save(&self, raw: &str, at: usize, opening: Value, kept: Vec<Value>) {
        let now = crate::time_util::now_ms_u64();
        let Some(thread) = place_turn(raw, at, opening.clone(), kept.clone(), now) else {
            return;
        };
        match self
            .scope
            .db
            .save_code_session(&self.session_id, &thread, None)
        {
            Ok(()) => self.unseen.note(&self.session_id, opening, kept),
            Err(e) => log::warn!("[code] saving a turn whose page is gone failed: {e}"),
        }
    }
}

/// Whether a saved thread has the turn that opened at `at`: its last message,
/// or its opening when it left nothing else.
fn holds_turn(raw: &str, at: usize, opening: &Value, kept: &[Value]) -> bool {
    let messages = thread_messages(&parse_thread(raw));
    let since = messages.get(at..).unwrap_or_default();
    let null = Value::Null;
    let (role, last) = match kept.last() {
        Some(last) => (last["role"].as_str().unwrap_or_default(), last),
        None => ("user", &null),
    };
    let content = last.get("content").unwrap_or(opening);
    since
        .iter()
        .any(|m| is_message(m, role, content) && m.get("tool_call_id") == last.get("tool_call_id"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_thread_holds_a_turn_once_its_last_message_is_in_it() {
        let thread = |messages: Value| json!({ "version": 1, "messages": messages }).to_string();
        let ask = json!({ "role": "user", "content": "build it" });
        let done = json!({ "role": "assistant", "content": "Done." });
        let opening = json!("build it");

        let part = thread(json!([ask]));
        assert!(!holds_turn(&part, 0, &opening, std::slice::from_ref(&done)));
        // A turn that left nothing but its opening.
        assert!(holds_turn(&part, 0, &opening, &[]));
        assert!(!holds_turn(&part, 1, &opening, &[]));

        let whole = thread(json!([ask, done]));
        assert!(holds_turn(&whole, 0, &opening, std::slice::from_ref(&done)));
        // The answer to an earlier turn is not this one's.
        let later = thread(json!([ask, done, ask]));
        assert!(!holds_turn(
            &later,
            2,
            &opening,
            std::slice::from_ref(&done)
        ));

        // A stopped turn ends on a call's result, told apart by its call.
        let result = |id: &str| json!({ "role": "tool", "tool_call_id": id, "content": "Stopped" });
        let stopped = thread(json!([ask, result("a")]));
        assert!(holds_turn(&stopped, 0, &opening, &[result("a")]));
        assert!(!holds_turn(&stopped, 0, &opening, &[result("b")]));

        // The opening's pictures are kept in parts.
        let parts = json!([{ "type": "text", "text": "build it" },
            { "type": "image_url", "image_url": { "url": "data:x" } }]);
        let shown = thread(json!([{ "role": "user", "content": parts }]));
        assert!(holds_turn(&shown, 0, &parts, &[]));
    }
}
