//! Final-answer validation & nudge checks before accepting a prose reply as done.

use crate::agent::heuristics::{
    diversity_nudge_prompt, file_write_nudge_prompt, looks_like_clarifying_question,
    looks_like_image_only_request, phantom_image_nudge_prompt, research_nudge_prompt,
    wrote_remote_image_markdown,
};
use crate::agent::nudges::NudgeState;
use crate::agent::types::{AgentTurnConfig, ChatMessage};
use crate::events::{CoreEvent, EventBus};

/// Inspect a candidate prose answer (no tool calls emitted).
/// If a quality/safety nudge should fire, appends the corrective user message,
/// publishes `CoreEvent::Nudge`, arms narrate-recovery, and returns `true`
/// so the loop continues for another iteration.
pub fn maybe_nudge_before_final_answer(
    config: &AgentTurnConfig,
    answer_text: &str,
    user_prompt: &str,
    used_tools: bool,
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

    // 2. Research nudge: only called image_search on a non-image-only question.
    let image_only = looks_like_image_only_request(user_prompt);
    if nudges.needs_research_nudge(used_tools, image_only) {
        nudges.research_nudged = true;
        nudges.arm_narrate_recovery();
        messages.push(ChatMessage::assistant(answer_text));
        messages.push(ChatMessage::user(research_nudge_prompt()));
        bus.publish(CoreEvent::Nudge {
            session_id: config.session_id.clone(),
            turn_id: config.turn_id.clone(),
            reason: "research_needed".into(),
        });
        return true;
    }

    // 3. Diversity nudge: ran web_search but opened <= 1 page.
    if nudges.needs_diversity_nudge() {
        nudges.diversity_nudged = true;
        nudges.arm_narrate_recovery();
        messages.push(ChatMessage::assistant(answer_text));
        messages.push(ChatMessage::user(diversity_nudge_prompt(
            nudges.fetched_urls.len(),
        )));
        bus.publish(CoreEvent::Nudge {
            session_id: config.session_id.clone(),
            turn_id: config.turn_id.clone(),
            reason: "source_diversity".into(),
        });
        return true;
    }

    // 4. File-write hallucination nudge (unless asking a clarifying question).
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
