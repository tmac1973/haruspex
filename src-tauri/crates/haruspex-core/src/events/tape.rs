//! What each running turn has published so far, for a page that comes to it
//! after it started: a session opened mid-turn, or a page that wasn't told
//! of the start in time. The page applies the tape, then the stream's events
//! that are newer than it ([`super::EventBus::tape`]).
//!
//! Text is kept joined up, and only the last state of what changes in place
//! (a step's progress line, a subtask's card), so a long turn's tape stays
//! about as large as the turn. It is dropped when the turn ends.

use std::collections::HashMap;

use super::CoreEvent;

/// Running turns' tapes, by session.
#[derive(Debug, Default)]
pub(super) struct Tapes(HashMap<String, Tape>);

#[derive(Debug)]
struct Tape {
    turn_id: String,
    events: Vec<CoreEvent>,
}

impl Tapes {
    pub(super) fn start(&mut self, session_id: &str, turn_id: &str) {
        let tape = Tape {
            turn_id: turn_id.to_string(),
            events: Vec::new(),
        };
        self.0.insert(session_id.to_string(), tape);
    }

    pub(super) fn end(&mut self, session_id: &str, turn_id: &str) {
        if self.0.get(session_id).is_some_and(|t| t.turn_id == turn_id) {
            self.0.remove(session_id);
        }
    }

    pub(super) fn of(&self, session_id: &str, turn_id: &str) -> Option<Vec<CoreEvent>> {
        let tape = self.0.get(session_id).filter(|t| t.turn_id == turn_id)?;
        Some(tape.events.clone())
    }

    pub(super) fn record(&mut self, event: &CoreEvent) {
        if self.0.is_empty() {
            return;
        }
        let Some((session, turn)) = belongs_to(event) else {
            return;
        };
        // A subtask's session is named after its parent's, whose card shows
        // its steps and tokens.
        let parent = session.split_once('#').map(|(parent, _)| parent);
        let Some(tape) = self.0.get_mut(parent.unwrap_or(session)) else {
            return;
        };
        if parent.is_some() {
            if shown_on_a_card(event) {
                tape.push_subtask(event);
            }
        } else if turn.is_none_or(|t| t == tape.turn_id) {
            tape.push(event);
        }
    }
}

/// The session of an event a page follows a turn by, and its turn when it
/// names one.
fn belongs_to(event: &CoreEvent) -> Option<(&str, Option<&str>)> {
    match event {
        CoreEvent::TokenDelta {
            session_id,
            turn_id,
            ..
        }
        | CoreEvent::ReasoningDelta {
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
        | CoreEvent::SteeringTaken {
            session_id,
            turn_id,
            ..
        }
        | CoreEvent::SubtaskUpdate {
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
        } => Some((session_id, Some(turn_id))),
        CoreEvent::UsageUpdate { session_id, .. }
        | CoreEvent::ContextManaged { session_id, .. }
        | CoreEvent::PromptRequest { session_id, .. }
        | CoreEvent::PromptResolved { session_id, .. } => Some((session_id, None)),
        _ => None,
    }
}

fn shown_on_a_card(event: &CoreEvent) -> bool {
    matches!(
        event,
        CoreEvent::ToolStep { .. }
            | CoreEvent::UsageUpdate { .. }
            | CoreEvent::PromptRequest { .. }
            | CoreEvent::PromptResolved { .. }
    )
}

/// Whether both are the same step's.
fn same_step(a: &CoreEvent, b: &CoreEvent) -> bool {
    match (a, b) {
        (
            CoreEvent::ToolStep {
                session_id: s1,
                step_id: i1,
                ..
            },
            CoreEvent::ToolStep {
                session_id: s2,
                step_id: i2,
                ..
            },
        ) => i1 == i2 && s1 == s2,
        _ => false,
    }
}

fn is_progress(event: &CoreEvent) -> bool {
    matches!(event, CoreEvent::ToolStep { status, .. } if status == "progress")
}

impl Tape {
    fn push(&mut self, event: &CoreEvent) {
        match event {
            CoreEvent::TokenDelta {
                delta, provisional, ..
            } => {
                if let Some(CoreEvent::TokenDelta {
                    delta: text,
                    provisional: kind,
                    ..
                }) = self.events.last_mut()
                {
                    if kind == provisional {
                        text.push_str(delta);
                        return;
                    }
                }
            }
            CoreEvent::ReasoningDelta { delta, .. } => {
                if let Some(CoreEvent::ReasoningDelta { delta: text, .. }) = self.events.last_mut()
                {
                    text.push_str(delta);
                    return;
                }
            }
            // A step's start and its end both matter: the text before it is
            // placed when it starts. Of its progress, only the last line.
            CoreEvent::ToolStep { .. } => {
                let line = |e: &CoreEvent| is_progress(e) && same_step(e, event);
                if let Some(at) = self.events.iter().rposition(line) {
                    self.events.remove(at);
                }
            }
            CoreEvent::SubtaskUpdate { step_id, .. } => {
                let card = |e: &CoreEvent| matches!(e, CoreEvent::SubtaskUpdate { step_id: s, .. } if s == step_id);
                if let Some(at) = self.events.iter().position(card) {
                    self.events[at] = event.clone();
                    return;
                }
            }
            CoreEvent::PromptResolved { prompt_id, .. } => {
                self.events.retain(
                    |e| !matches!(e, CoreEvent::PromptRequest { prompt_id: p, .. } if p == prompt_id),
                );
                return;
            }
            _ => {}
        }
        self.events.push(event.clone());
    }

    /// A subtask's card shows each of its steps once, as it is now.
    fn push_subtask(&mut self, event: &CoreEvent) {
        if let Some(at) = self.events.iter().rposition(|e| same_step(e, event)) {
            self.events[at] = event.clone();
        } else {
            self.push(event);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::EventBus;
    use super::*;
    use serde_json::{json, Value};

    fn event(v: Value) -> CoreEvent {
        serde_json::from_value(v).unwrap()
    }

    fn text(turn: &str, delta: &str) -> CoreEvent {
        event(
            json!({ "type": "tokenDelta", "session_id": "s1", "turn_id": turn,
            "delta": delta, "provisional": false }),
        )
    }

    fn step(session: &str, id: &str, status: &str) -> CoreEvent {
        event(
            json!({ "type": "toolStep", "session_id": session, "turn_id": "t1",
            "step_id": id, "tool_name": "run_command", "status": status }),
        )
    }

    /// `kind` and, for a step, its id and status; for text, the text.
    fn shape(events: &[CoreEvent]) -> Vec<String> {
        events
            .iter()
            .map(|e| match e {
                CoreEvent::TokenDelta { delta, .. } => format!("text {delta}"),
                CoreEvent::ToolStep {
                    step_id, status, ..
                } => format!("step {step_id} {status}"),
                CoreEvent::PromptRequest { prompt_id, .. } => format!("prompt {prompt_id}"),
                other => serde_json::to_value(other).unwrap()["type"]
                    .as_str()
                    .unwrap()
                    .to_string(),
            })
            .collect()
    }

    #[test]
    fn a_tape_holds_the_turn_so_far_and_where_the_stream_goes_on() {
        let bus = EventBus::new(16);
        bus.publish(text("t1", "before it was kept"));
        bus.tape_start("s1", "t1");
        for e in [
            event(
                json!({ "type": "toolRoundStart", "session_id": "s1", "turn_id": "t1", "round": 1 }),
            ),
            text("t1", "Look"),
            text("t1", "ing"),
            // The turn before it is still ending.
            text("t0", "old"),
            step("s1", "a", "running"),
            step("s1", "a", "progress"),
            step("s1", "a", "progress"),
            step("s1", "a", "done"),
            step("s1", "b", "running"),
            step("s1", "b", "progress"),
        ] {
            bus.publish(e);
        }
        let (events, seq) = bus.tape("s1", "t1").unwrap();
        assert_eq!(
            shape(&events),
            [
                "toolRoundStart",
                "text Looking",
                "step a running",
                "step a done",
                "step b running",
                "step b progress",
            ]
        );
        assert_eq!(seq, bus.last_seq());

        assert!(bus.tape("s1", "t0").is_none());
        // The turn before it can't end this one's.
        bus.tape_end("s1", "t0");
        assert!(bus.tape("s1", "t1").is_some());
        bus.tape_end("s1", "t1");
        assert!(bus.tape("s1", "t1").is_none());
    }

    #[test]
    fn a_subtasks_card_and_an_open_prompt_are_as_they_are_now() {
        let bus = EventBus::new(16);
        bus.tape_start("s1", "t1");
        let card = |status: &str| {
            event(
                json!({ "type": "subtaskUpdate", "session_id": "s1", "turn_id": "t1",
                "step_id": "d", "subtask": { "id": "d", "session": "s1#subtask-1", "label": "l",
                "task": "t", "mode": "read", "status": status, "startedAt": null, "endedAt": null } }),
            )
        };
        let prompt = |id: &str| {
            event(
                json!({ "type": "promptRequest", "session_id": "s1", "prompt_id": id,
                "kind": "ask_user", "payload": {} }),
            )
        };
        for e in [
            step("s1", "d", "running"),
            card("queued"),
            step("s1#subtask-1", "x", "running"),
            event(
                json!({ "type": "tokenDelta", "session_id": "s1#subtask-1", "turn_id": "t9",
                "delta": "its own words", "provisional": false }),
            ),
            card("running"),
            step("s1#subtask-1", "x", "done"),
            step("another", "x", "done"),
            prompt("p1"),
            prompt("p2"),
            event(json!({ "type": "promptResolved", "session_id": "s1", "prompt_id": "p1" })),
        ] {
            bus.publish(e);
        }
        let (events, _) = bus.tape("s1", "t1").unwrap();
        assert_eq!(
            shape(&events),
            [
                "step d running",
                "subtaskUpdate",
                "step x done",
                "prompt p2"
            ]
        );
        let CoreEvent::SubtaskUpdate { subtask, .. } = &events[1] else {
            panic!("{events:?}");
        };
        assert_eq!(subtask.status, "running");
    }
}
