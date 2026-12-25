//! What guests do, for the owner: Settings → Guest chat's panel and the
//! sidebar (`src/lib/remote/activityEvents.ts`). A guest's turn runs in core
//! (`haruspex_core::http_api::guests`); this follows core's events for guest
//! chats (`guest-<id>-<chat>`) and tells the windows as `remote://activity`.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use haruspex_core::events::CoreEvent;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

/// Emitted to the windows for each thing a guest's turn does.
pub const EVENT_ACTIVITY: &str = "remote://activity";

/// How often the answer so far is sent while it streams.
const ANSWER_EVERY: Duration = Duration::from_millis(250);

/// What the owner's Settings → Guest chat panel is told about a guest's turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum GuestActivity {
    /// A guest asked something. `conversation_id` and `title` are the chat
    /// it was saved to, for the sidebar.
    Prompt {
        session_id: String,
        label: Option<String>,
        prompt: String,
        conversation_id: String,
        title: String,
    },
    /// The model started on it.
    Admitted { session_id: String },
    /// The answer so far.
    Answer { session_id: String, text: String },
    /// The turn ended, with what it wrote or why it failed.
    Finished {
        session_id: String,
        failed: bool,
        text: String,
    },
}

/// The guest a guest chat's conversation belongs to: `guest-<id>-<chat>`.
pub fn guest_of(conversation_id: &str) -> Option<&str> {
    let rest = conversation_id.strip_prefix("guest-")?;
    let (id, chat) = rest.rsplit_once('-')?;
    (!id.is_empty() && chat.parse::<u32>().is_ok()).then_some(id)
}

/// A guest turn being followed.
struct Turn {
    turn_id: String,
    text: String,
    sent: Option<Instant>,
}

/// A new turn's guest name, prompt and chat title.
type TurnStart<'a> = &'a dyn Fn(&str) -> (Option<String>, String, String);

/// What the activity for `event` is, given what has been followed so far.
/// `start` gives a new turn's prompt, its title and the guest's name.
fn follow(
    turns: &mut HashMap<String, Turn>,
    event: &CoreEvent,
    now: Instant,
    start: TurnStart<'_>,
) -> Vec<GuestActivity> {
    let (session, turn_id) = match event {
        CoreEvent::TokenDelta {
            session_id,
            turn_id,
            ..
        }
        | CoreEvent::ToolRoundStart {
            session_id,
            turn_id,
            ..
        }
        | CoreEvent::ToolStep {
            session_id,
            turn_id,
            ..
        }
        | CoreEvent::TurnComplete {
            session_id,
            turn_id,
            ..
        }
        | CoreEvent::TurnError {
            session_id,
            turn_id,
            ..
        } => (session_id.as_str(), turn_id.as_str()),
        _ => return Vec::new(),
    };
    let Some(guest) = guest_of(session) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let is_new = turns.get(session).is_none_or(|t| t.turn_id != turn_id);
    if is_new {
        let (label, prompt, title) = start(session);
        out.push(GuestActivity::Prompt {
            session_id: guest.to_string(),
            label,
            prompt,
            conversation_id: session.to_string(),
            title,
        });
        out.push(GuestActivity::Admitted {
            session_id: guest.to_string(),
        });
        turns.insert(
            session.to_string(),
            Turn {
                turn_id: turn_id.to_string(),
                text: String::new(),
                sent: None,
            },
        );
    }
    let turn = turns.get_mut(session).expect("followed above");
    match event {
        CoreEvent::ToolRoundStart { round, .. } if *round > 1 => turn.text.clear(),
        CoreEvent::TokenDelta { delta, .. } => {
            turn.text.push_str(delta);
            if turn
                .sent
                .is_none_or(|at| now.duration_since(at) >= ANSWER_EVERY)
            {
                turn.sent = Some(now);
                out.push(GuestActivity::Answer {
                    session_id: guest.to_string(),
                    text: turn.text.clone(),
                });
            }
        }
        CoreEvent::TurnComplete { .. } => {
            let text = std::mem::take(&mut turn.text);
            turns.remove(session);
            out.push(GuestActivity::Finished {
                session_id: guest.to_string(),
                failed: false,
                text,
            });
        }
        CoreEvent::TurnError { message, .. } => {
            turns.remove(session);
            out.push(GuestActivity::Finished {
                session_id: guest.to_string(),
                failed: true,
                text: message.clone(),
            });
        }
        _ => {}
    }
    out
}

/// Follow guest turns for as long as the app runs.
pub fn start(app: AppHandle) {
    let core = app
        .state::<Arc<haruspex_core::HaruspexCore>>()
        .inner()
        .clone();
    let mut rx = core.events.subscribe();
    tauri::async_runtime::spawn(async move {
        let mut turns: HashMap<String, Turn> = HashMap::new();
        while let Some(ev) = rx.recv().await {
            let start = |conversation_id: &str| {
                let conversation = core
                    .scopes
                    .local()
                    .db
                    .get_conversation(conversation_id)
                    .ok();
                let title = conversation
                    .as_ref()
                    .map(|c| c.title.clone())
                    .unwrap_or_default();
                let prompt = conversation
                    .as_ref()
                    .and_then(|c| c.messages.iter().rev().find(|m| m.role == "user"))
                    .map(|m| m.content.clone())
                    .unwrap_or_default();
                let label = guest_of(conversation_id).and_then(|id| {
                    app.state::<haruspex_core::http_api::AuthConfig>()
                        .guests()
                        .name(id)
                });
                (label, prompt, title)
            };
            for activity in follow(&mut turns, &ev.event, Instant::now(), &start) {
                let _ = app.emit(EVENT_ACTIVITY, &activity);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn delta(session: &str, turn: &str, text: &str) -> CoreEvent {
        CoreEvent::TokenDelta {
            session_id: session.into(),
            turn_id: turn.into(),
            delta: text.into(),
            provisional: false,
        }
    }

    fn named(_: &str) -> (Option<String>, String, String) {
        (
            Some("Ana".into()),
            "what is a beetle".into(),
            "Ana: what is a beetle".into(),
        )
    }

    #[test]
    fn a_guest_chat_is_named_by_its_conversation() {
        assert_eq!(guest_of("guest-abc123-0"), Some("abc123"));
        assert_eq!(guest_of("guest-abc123-12"), Some("abc123"));
        assert_eq!(guest_of("guest-abc123-x"), None);
        assert_eq!(guest_of("remote-abc"), None);
        assert_eq!(guest_of("owner-chat"), None);
    }

    #[test]
    fn a_guest_turn_is_told_from_prompt_to_finish() {
        let mut turns = HashMap::new();
        let t0 = Instant::now();
        let first = follow(&mut turns, &delta("guest-abc-0", "t1", "A "), t0, &named);
        assert_eq!(
            first,
            vec![
                GuestActivity::Prompt {
                    session_id: "abc".into(),
                    label: Some("Ana".into()),
                    prompt: "what is a beetle".into(),
                    conversation_id: "guest-abc-0".into(),
                    title: "Ana: what is a beetle".into(),
                },
                GuestActivity::Admitted {
                    session_id: "abc".into()
                },
                GuestActivity::Answer {
                    session_id: "abc".into(),
                    text: "A ".into()
                },
            ]
        );
        // Too soon to send again; the text still grows.
        assert!(follow(
            &mut turns,
            &delta("guest-abc-0", "t1", "beetle"),
            t0,
            &named
        )
        .is_empty());
        let done = CoreEvent::TurnComplete {
            session_id: "guest-abc-0".into(),
            turn_id: "t1".into(),
            stop_reason: None,
        };
        assert_eq!(
            follow(&mut turns, &done, t0 + ANSWER_EVERY, &named),
            vec![GuestActivity::Finished {
                session_id: "abc".into(),
                failed: false,
                text: "A beetle".into()
            }]
        );
        assert!(turns.is_empty());
    }

    #[test]
    fn an_owner_chat_is_not_a_guest_s() {
        let mut turns = HashMap::new();
        assert!(follow(
            &mut turns,
            &delta("chat-1", "t1", "hi"),
            Instant::now(),
            &named
        )
        .is_empty());
        let failed = CoreEvent::TurnError {
            session_id: "guest-abc-1".into(),
            turn_id: "t2".into(),
            message: "The model went away.".into(),
            cancelled: false,
        };
        let out = follow(&mut turns, &failed, Instant::now(), &named);
        assert_eq!(
            out.last(),
            Some(&GuestActivity::Finished {
                session_id: "abc".into(),
                failed: true,
                text: "The model went away.".into()
            })
        );
    }
}
