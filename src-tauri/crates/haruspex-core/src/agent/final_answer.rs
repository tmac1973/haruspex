//! Final-answer validation & nudge checks before accepting a prose reply as done.

use crate::agent::heuristics::{
    file_write_nudge_prompt, looks_like_clarifying_question, phantom_image_nudge_prompt,
    wrote_remote_image_markdown,
};
use crate::agent::nudges::NudgeState;
use crate::agent::types::{AgentTurnConfig, ChatMessage};
use crate::events::{CoreEvent, EventBus};

/// Inspect a candidate prose answer (no tool calls emitted).
/// Only for an answer that is wrong as written: a nudge here throws away the
/// answer the user has watched stream. Advice on how much to read goes in the
/// tool results instead (`NudgeState::search_hint`), before the model writes.
/// If a nudge should fire, appends the corrective user message,
/// publishes `CoreEvent::Nudge`, arms narrate-recovery, and returns `true`
/// so the loop continues for another iteration.
pub fn maybe_nudge_before_final_answer(
    config: &AgentTurnConfig,
    answer_text: &str,
    messages: &mut Vec<ChatMessage>,
    nudges: &mut NudgeState,
    bus: &EventBus,
) -> bool {
    // 1. Phantom image nudge: remote markdown image written without calling image_search
    //    and not present in fetched hero_image URLs.
    let wrote_unverified_image =
        wrote_remote_image_markdown(answer_text, &nudges.fetched_image_urls);
    if nudges.needs_phantom_image_nudge(wrote_unverified_image) {
        nudges.phantom_image_nudged = true;
        nudges.arm_narrate_recovery();
        messages.push(ChatMessage::assistant(answer_text));
        messages.push(ChatMessage::user(phantom_image_nudge_prompt()));
        bus.publish(CoreEvent::Nudge {
            session_id: config.session_id.clone(),
            turn_id: config.turn_id.clone(),
            reason: "phantom_image".into(),
        });
        return true;
    }

    // 2. File-write hallucination nudge (unless asking a clarifying question).
    if nudges.needs_file_write_nudge(config.expects_file_output)
        && !looks_like_clarifying_question(answer_text)
    {
        nudges.file_write_retries += 1;
        nudges.arm_narrate_recovery();
        messages.push(ChatMessage::assistant(answer_text));
        messages.push(ChatMessage::user(file_write_nudge_prompt()));
        bus.publish(CoreEvent::Nudge {
            session_id: config.session_id.clone(),
            turn_id: config.turn_id.clone(),
            reason: "file_write_missing".into(),
        });
        return true;
    }

    false
}
