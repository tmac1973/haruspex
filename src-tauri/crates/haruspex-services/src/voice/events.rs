//! What a conversation tells whoever runs it.

use serde::Serialize;
use std::sync::Arc;
use ts_rs::TS;

/// Why a conversation ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
pub enum ConversationStop {
    User,
    /// The microphone or the speakers went away.
    Device,
    /// No voice can speak any more.
    Speech,
}

/// Every event names its session, so a page acts only on the one it started.
#[derive(Clone, Debug, PartialEq, Serialize, TS)]
#[ts(export)]
#[serde(tag = "type")]
pub enum ConversationEvent {
    Started {
        session: u32,
    },
    /// The user began to speak, or their turn is over. Its `Utterance` or
    /// `Dismissed` follows.
    UserSpeaking {
        session: u32,
        seq: u32,
        speaking: bool,
    },
    /// What the user said. Speech that was `interrupted` stays paused until it
    /// is answered with `resume` or `hush`.
    Utterance {
        session: u32,
        seq: u32,
        text: String,
        /// Speech could be heard, or was waiting to be, at any time from the
        /// opening of this utterance until now.
        interrupted: bool,
        /// How long the room had been without speech when the first voice of
        /// this utterance came. 0 when it came over speech.
        quiet_ms: u32,
        /// Nothing can be missing from its start or its end: 200 ms of quiet
        /// was heard before it, and the user ended it. When it came over
        /// speech, taking out the echo may still have muted the first 300 ms.
        clean: bool,
    },
    /// An utterance that came to nothing. Speech carries on by itself.
    Dismissed {
        session: u32,
        seq: u32,
        /// It was Haruspex's own voice.
        own: bool,
        /// It couldn't be written down.
        failed: bool,
    },
    /// This sentence can be heard from now on.
    Speaking {
        session: u32,
        id: u32,
    },
    /// This sentence was heard to its end. It never comes for one that was cut
    /// short or that failed.
    Spoken {
        session: u32,
        id: u32,
    },
    /// Nothing is left to say.
    SpeechIdle {
        session: u32,
    },
    Held {
        session: u32,
        held: bool,
    },
    /// The echo can't be cancelled, so from now on it listens only when it
    /// isn't speaking.
    TakingTurns {
        session: u32,
    },
    /// What hears or speaks was replaced, and why: whisper took over from
    /// Cohere's Nano, or Kokoro from Pocket TTS.
    Notice {
        session: u32,
        message: String,
    },
    /// The microphone sends no sound at all, so it may be muted. It comes once,
    /// until sound has come back, and never while the conversation is held.
    NoSound {
        session: u32,
    },
    /// `id` is the sentence that couldn't be spoken, if it was one.
    Error {
        session: u32,
        message: String,
        id: Option<u32>,
    },
    Stopped {
        session: u32,
        reason: ConversationStop,
    },
}

/// Where a conversation's events go. It is called on the conversation's own
/// thread, so it must not wait.
pub type EventSink = Arc<dyn Fn(ConversationEvent) + Send + Sync>;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn events_carry_their_type_and_session() {
        let utterance = ConversationEvent::Utterance {
            session: 3,
            seq: 2,
            text: "Stop.".into(),
            interrupted: true,
            quiet_ms: 0,
            clean: true,
        };
        assert_eq!(
            serde_json::to_value(utterance).unwrap(),
            json!({
                "type": "Utterance", "session": 3, "seq": 2, "text": "Stop.",
                "interrupted": true, "quiet_ms": 0, "clean": true
            })
        );
        let stopped = ConversationEvent::Stopped {
            session: 1,
            reason: ConversationStop::Device,
        };
        assert_eq!(
            serde_json::to_value(stopped).unwrap(),
            json!({ "type": "Stopped", "session": 1, "reason": "Device" })
        );
    }
}
