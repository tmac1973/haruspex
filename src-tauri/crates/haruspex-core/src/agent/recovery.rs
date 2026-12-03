//! Malformed/truncated tool-call recovery and narrate-recovery prompts.

use crate::agent::nudges::{NudgeState, MAX_MALFORMED_TOOL_CALL_RETRIES, MAX_TRUNCATION_RETRIES};
use crate::agent::types::ChatMessage;
use crate::events::{CoreEvent, EventBus};

/// Handle a rejected tool-call resolution (`ToolCallResolution::Rejected`).
/// Returns `true` if a recovery nudge was appended and the loop should retry.
pub fn try_recover_rejected_tool_call(
    reason: &str,
    messages: &mut Vec<ChatMessage>,
    nudges: &mut NudgeState,
    bus: &EventBus,
    session_id: &str,
    turn_id: &str,
) -> bool {
    if reason.contains("output limit") || reason.contains("truncated") {
        if nudges.truncation_retries >= MAX_TRUNCATION_RETRIES {
            return false;
        }
        nudges.truncation_retries += 1;
        messages.push(ChatMessage::user(format!(
            "[Haruspex check] Your tool call was rejected because {reason}. Emit a smaller, complete tool call (or split large edits with fs_edit_text)."
        )));
        nudges.arm_narrate_recovery();
        bus.publish(CoreEvent::Nudge {
            session_id: session_id.to_string(),
            turn_id: turn_id.to_string(),
            reason: "truncated_tool_call".into(),
        });
        return true;
    }

    if nudges.malformed_tool_call_retries >= MAX_MALFORMED_TOOL_CALL_RETRIES {
        return false;
    }
    nudges.malformed_tool_call_retries += 1;
    messages.push(ChatMessage::user(format!(
        "[Haruspex check] Your tool call could not be parsed ({reason}). Retry with valid JSON tool arguments."
    )));
    nudges.arm_narrate_recovery();
    bus.publish(CoreEvent::Nudge {
        session_id: session_id.to_string(),
        turn_id: turn_id.to_string(),
        reason: "malformed_tool_call".into(),
    });
    true
}

/// If a prior nudge armed narrate-recovery and the model replied with prose instead
/// of calling a tool, push one corrective prompt to force tool execution.
pub fn try_narrate_recovery(
    messages: &mut Vec<ChatMessage>,
    nudges: &mut NudgeState,
    bus: &EventBus,
    session_id: &str,
    turn_id: &str,
) -> bool {
    if !nudges.consume_narrate_recovery() {
        return false;
    }
    messages.push(ChatMessage::user(
        "STOP. Do not describe what you are going to do — emit the tool_calls block right now.",
    ));
    bus.publish(CoreEvent::Nudge {
        session_id: session_id.to_string(),
        turn_id: turn_id.to_string(),
        reason: "narrate_recovery".into(),
    });
    true
}
