//! What a turn appends, kept apart from what the model is sent.
//!
//! The loop's `messages` is the model's view: the pre-send fit stubs old tool
//! results in it, cuts long messages and drops old turns from its front. So
//! its length before a turn no longer marks where the turn began, and its
//! messages are not the ones the turn wrote. A caller that keeps the thread
//! (a Code session) needs each message as it was appended, which is what
//! this records. It is shared, so the caller can read it while the turn runs
//! and after a turn that failed or was stopped.

use std::sync::{Arc, Mutex};

use crate::agent::types::ChatMessage;
use crate::sync_util::LockExt;

#[derive(Default)]
struct State {
    /// How many of the loop's messages are already accounted for.
    seen: usize,
    appended: Vec<ChatMessage>,
    /// Which of `appended` are the user's own words, by index.
    from_user: Vec<usize>,
}

/// The messages one turn has appended, in order.
#[derive(Clone, Default)]
pub struct TurnTranscript {
    state: Arc<Mutex<State>>,
}

impl std::fmt::Debug for TurnTranscript {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TurnTranscript")
            .field("appended", &self.state.lock_or_recover().appended.len())
            .finish()
    }
}

impl TurnTranscript {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record every message added to `messages` since the last call. Call it
    /// before anything that may rewrite `messages` (the pre-send fit), and
    /// whenever the caller should be able to see what has been added.
    pub fn record(&self, messages: &[ChatMessage]) {
        let mut state = self.state.lock_or_recover();
        let from = state.seen.min(messages.len());
        state.appended.extend_from_slice(&messages[from..]);
        state.seen = messages.len();
    }

    /// [`Self::record`], for messages that are the user's own words: what they
    /// sent while the turn ran, or said when it stopped to ask. The loop's own
    /// prompts to the model are `user` messages too, and a thread keeps only
    /// the user's.
    pub fn record_from_user(&self, messages: &[ChatMessage]) {
        let mut state = self.state.lock_or_recover();
        let from = state.seen.min(messages.len());
        for message in &messages[from..] {
            let index = state.appended.len();
            state.from_user.push(index);
            state.appended.push(message.clone());
        }
        state.seen = messages.len();
    }

    /// Forget the last `count` messages recorded, which the loop took out of
    /// its own list: an answer's parts, about to be one message.
    pub fn take_back(&self, count: usize) {
        let mut state = self.state.lock_or_recover();
        let keep = state.appended.len().saturating_sub(count);
        state.appended.truncate(keep);
        state.seen = state.seen.saturating_sub(count);
    }

    /// The indices in [`Self::appended`] of the user's own words.
    pub fn from_user(&self) -> Vec<usize> {
        self.state.lock_or_recover().from_user.clone()
    }

    /// Take `messages` as it stands for already recorded: at the start of a
    /// turn, and after a fit has changed how many there are.
    pub fn mark_seen(&self, messages: &[ChatMessage]) {
        self.state.lock_or_recover().seen = messages.len();
    }

    /// What the turn has appended so far.
    pub fn appended(&self) -> Vec<ChatMessage> {
        self.state.lock_or_recover().appended.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(transcript: &TurnTranscript) -> Vec<String> {
        transcript.appended().iter().map(|m| m.text()).collect()
    }

    #[test]
    fn records_what_is_added_and_survives_a_fit_that_drops_and_rewrites() {
        let mut messages = vec![
            ChatMessage::system("system"),
            ChatMessage::user("old turn"),
            ChatMessage::assistant("old answer"),
            ChatMessage::user("opening"),
        ];
        let transcript = TurnTranscript::new();
        transcript.mark_seen(&messages);

        messages.push(ChatMessage::assistant("calling a tool"));
        messages.push(ChatMessage::tool("c1", "a long result"));
        transcript.record(&messages);
        assert_eq!(texts(&transcript), ["calling a tool", "a long result"]);

        // The fit drops the old turn and stubs the tool result in place.
        messages.drain(1..3);
        messages[3] = ChatMessage::tool("c1", "[stubbed]");
        transcript.mark_seen(&messages);

        messages.push(ChatMessage::assistant("the answer"));
        transcript.record(&messages);
        // Nothing twice, nothing missing, and the result as it was written.
        assert_eq!(
            texts(&transcript),
            ["calling a tool", "a long result", "the answer"]
        );
        // A second pass with nothing new adds nothing.
        transcript.record(&messages);
        assert_eq!(transcript.appended().len(), 3);

        // The user's own words are told apart from the loop's prompts.
        messages.push(ChatMessage::user("a prompt of the loop's"));
        transcript.record(&messages);
        messages.push(ChatMessage::user("use tabs"));
        transcript.record_from_user(&messages);
        assert_eq!(transcript.from_user(), [4]);
    }
}
