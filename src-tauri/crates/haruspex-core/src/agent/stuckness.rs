//! Generalized stuckness / doom-loop detector matching `src/lib/agent/loop/stuckness.ts`.

use serde_json::{Map, Value};

pub const IDENTICAL_REPEAT_HINT_THRESHOLD: usize = 2;
pub const IDENTICAL_REPEAT_STOP_THRESHOLD: usize = 3;
pub const PING_PONG_HINT_CALLS: usize = 4;
pub const PING_PONG_STOP_CALLS: usize = 6;
pub const ERROR_STREAK_HINT_THRESHOLD: usize = 3;
pub const ERROR_STREAK_STOP_THRESHOLD: usize = 6;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StuckReason {
    RepeatedTool,
    PingPong,
    ErrorStreak,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StuckEvent {
    pub reason: StuckReason,
    pub detail: String,
}

/// Deterministic JSON serialization with recursively sorted object keys.
pub fn stable_json(value: &Value) -> String {
    match value {
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => value.to_string(),
        Value::Array(items) => {
            let inner: Vec<String> = items.iter().map(stable_json).collect();
            format!("[{}]", inner.join(","))
        }
        Value::Object(map) => {
            let mut entries: Vec<(&String, &Value)> = map.iter().collect();
            entries.sort_by(|a, b| a.0.cmp(b.0));
            let inner: Vec<String> = entries
                .into_iter()
                .map(|(k, v)| format!("{}:{}", Value::String(k.clone()), stable_json(v)))
                .collect();
            format!("{{{}}}", inner.join(","))
        }
    }
}

fn signature_for(tool_name: &str, args: &Map<String, Value>) -> String {
    if tool_name == "run_command" {
        let mut cloned = args.clone();
        if let Some(Value::String(cmd)) = cloned.get("command") {
            cloned.insert("command".into(), Value::String(cmd.trim().to_string()));
        }
        return format!("{tool_name}:{}", stable_json(&Value::Object(cloned)));
    }
    format!("{tool_name}:{}", stable_json(&Value::Object(args.clone())))
}

#[derive(Clone, Debug, Default)]
pub struct StucknessState {
    last_sig: Option<String>,
    identical_count: usize,
    recent_calls: Vec<(String, String)>,
    consecutive_errors: usize,
    stuck: Option<StuckEvent>,
}

impl StucknessState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn stuck_event(&self) -> Option<&StuckEvent> {
        self.stuck.as_ref()
    }

    pub fn reset_after_continue(&mut self) {
        self.last_sig = None;
        self.identical_count = 0;
        self.recent_calls.clear();
        self.consecutive_errors = 0;
        self.stuck = None;
    }

    /// Record one completed tool call and return `result` plus any appended hint.
    pub fn record_tool_call(
        &mut self,
        tool_name: &str,
        args: &Map<String, Value>,
        result: &str,
        is_error: bool,
        is_blocked_web_read: bool,
    ) -> String {
        let sig = signature_for(tool_name, args);
        if self.last_sig.as_deref() == Some(sig.as_str()) {
            self.identical_count += 1;
        } else {
            self.last_sig = Some(sig.clone());
            self.identical_count = 1;
        }
        self.recent_calls.push((sig, tool_name.to_string()));
        if self.recent_calls.len() > PING_PONG_STOP_CALLS {
            self.recent_calls.remove(0);
        }

        let effective_err = !is_blocked_web_read && is_error;
        if !is_blocked_web_read {
            self.consecutive_errors = if effective_err {
                self.consecutive_errors + 1
            } else {
                0
            };
        }

        self.latch_stuck(tool_name);
        if self.stuck.is_some() {
            return result.to_string();
        }
        let mut out = result.to_string();
        if self.identical_count >= IDENTICAL_REPEAT_HINT_THRESHOLD {
            out.push_str(&format!(
                "\n\n[Haruspex hint] You have called {tool_name} with the same arguments twice in a row. Try a different approach or report what you found."
            ));
        } else if self.is_ping_pong(PING_PONG_HINT_CALLS).is_some() {
            out.push_str(
                "\n\n[Haruspex hint] You are alternating between the same two tool calls without progress. Try a different approach.",
            );
        } else if effective_err && self.consecutive_errors >= ERROR_STREAK_HINT_THRESHOLD {
            out.push_str(&format!(
                "\n\n[Haruspex hint] You have hit {} consecutive tool errors in this turn. Stop and re-evaluate your assumptions before retrying.",
                self.consecutive_errors
            ));
        }
        out
    }

    fn is_ping_pong(&self, count: usize) -> Option<(String, String)> {
        if self.recent_calls.len() < count {
            return None;
        }
        let slice = &self.recent_calls[self.recent_calls.len() - count..];
        let (a_sig, a_name) = &slice[0];
        let (b_sig, b_name) = &slice[1];
        if a_sig == b_sig {
            return None;
        }
        for (i, (sig, _)) in slice.iter().enumerate().skip(2) {
            let expected = if i % 2 == 0 { a_sig } else { b_sig };
            if sig != expected {
                return None;
            }
        }
        Some((a_name.clone(), b_name.clone()))
    }

    fn latch_stuck(&mut self, tool_name: &str) {
        if self.stuck.is_some() {
            return;
        }
        if self.identical_count >= IDENTICAL_REPEAT_STOP_THRESHOLD {
            self.stuck = Some(StuckEvent {
                reason: StuckReason::RepeatedTool,
                detail: format!(
                    "repeated {tool_name} with the same arguments {} times in a row",
                    self.identical_count
                ),
            });
            return;
        }
        if let Some((a, b)) = self.is_ping_pong(PING_PONG_STOP_CALLS) {
            self.stuck = Some(StuckEvent {
                reason: StuckReason::PingPong,
                detail: format!("alternating between {a} and {b} without progress"),
            });
            return;
        }
        if self.consecutive_errors >= ERROR_STREAK_STOP_THRESHOLD {
            self.stuck = Some(StuckEvent {
                reason: StuckReason::ErrorStreak,
                detail: format!("{} consecutive tool errors", self.consecutive_errors),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn detects_identical_repeats_and_error_streaks() {
        let mut s = StucknessState::new();
        let args = json!({"b": 1, "a": 2}).as_object().unwrap().clone();
        let r1 = s.record_tool_call("fs_read_text", &args, "ok", false, false);
        assert!(!r1.contains("Haruspex hint"));
        let r2 = s.record_tool_call("fs_read_text", &args, "ok", false, false);
        assert!(r2.contains("Haruspex hint"));
        assert!(s.stuck_event().is_none());
        let _ = s.record_tool_call("fs_read_text", &args, "ok", false, false);
        assert_eq!(s.stuck_event().unwrap().reason, StuckReason::RepeatedTool);
    }

    #[test]
    fn a_blocked_web_read_neither_adds_to_an_error_streak_nor_ends_it() {
        let mut s = StucknessState::new();
        let mut call = |n: usize, blocked: bool| {
            let args = json!({ "n": n }).as_object().unwrap().clone();
            s.record_tool_call("t", &args, "no", true, blocked);
            s.stuck_event().map(|e| e.reason.clone())
        };
        for n in 0..5 {
            assert_eq!(call(n, false), None);
        }
        for n in 5..15 {
            assert_eq!(call(n, true), None);
        }
        assert_eq!(call(15, false), Some(StuckReason::ErrorStreak));
    }
}
