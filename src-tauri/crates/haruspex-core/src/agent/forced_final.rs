//! Forced final tool call (preserving `tools` for KV cache) and final answer synthesis.

use serde_json::json;
use tokio_util::sync::CancellationToken;

use crate::agent::context_budget::RecallArchive;
use crate::agent::model_call::{call_model_with_overflow_retry, ModelCallDeps, ModelCallOptions};
use crate::agent::parser::{resolve_tool_calls, ResolvedToolCall, ToolCallResolution};
use crate::agent::types::{AgentTurnConfig, ChatMessage};
use crate::inference::InferenceError;
use crate::tools::ToolDefinition;

/// True if `config.force_final_tool` has already been called during this turn.
pub fn force_final_tool_already_called(config: &AgentTurnConfig, messages: &[ChatMessage]) -> bool {
    let Some(name) = config.force_final_tool.as_deref() else {
        return false;
    };
    messages.iter().any(|m| {
        m.role == "assistant"
            && m.tool_calls
                .as_ref()
                .map(|calls| calls.iter().any(|c| c.function.name == name))
                .unwrap_or(false)
    })
}

/// Force the model to call `target_tool` via `tool_choice` while preserving the full
/// `offered_tools` list so the server's KV cache prefix at token 0 stays valid.
pub async fn request_forced_final_tool(
    config: &AgentTurnConfig,
    target_tool: &str,
    offered_tools: &[ToolDefinition],
    messages: &mut Vec<ChatMessage>,
    deps: &ModelCallDeps<'_>,
    archive: Option<&mut RecallArchive>,
    cancel: CancellationToken,
) -> Result<Option<(ResolvedToolCall, Vec<crate::agent::types::WireToolCall>)>, InferenceError> {
    messages.push(ChatMessage::user(format!(
        "You have finished investigating. Call the {target_tool} tool now with everything you found. Submitting partial or empty results is acceptable — do NOT reply with prose, and do not investigate further."
    )));

    let opts = ModelCallOptions {
        // Preserve full offered_tools list to avoid invalidating KV cache at peak context.
        tools: Some(offered_tools),
        tool_choice: Some(json!({
            "type": "function",
            "function": { "name": target_tool }
        })),
        max_tokens: config.max_response_tokens,
        emit_deltas: false,
        provisional: true,
    };

    let response =
        call_model_with_overflow_retry(config, messages, &opts, deps, archive, cancel).await?;
    let resolution = resolve_tool_calls(&response, Some(offered_tools));
    if let ToolCallResolution::Calls(calls) = resolution {
        if let Some(found) = calls.into_iter().find(|c| c.name == target_tool) {
            return Ok(Some((found, response.tool_calls)));
        }
    }
    Ok(None)
}

const BUDGET_SPENT_PROMPT: &str = "You have reached the end of the tool-calling budget for this turn. Write the complete final answer now based on everything gathered so far.";

const STUCK_PROMPT: &str = "This turn is being wrapped up because you kept repeating the same step. Do not call a tool. Write the complete final answer now based on everything gathered so far, and say what is not finished.";

/// For a turn that hit no limit: the model must not be told it did, or it
/// reports a budget the user never set.
const NO_ANSWER_PROMPT: &str = "[Haruspex check] Your last reply had no answer in it. Do not call a tool in this reply. Write your answer now from everything gathered so far. If the task is not finished, say what is done and what is left.";

/// Tool-less final synthesis call after hitting max iterations or a stuckness stop.
/// Includes automatic context-overflow retry via `call_model_with_overflow_retry`.
/// Returns the text, its usage, and whether the output limit cut it off.
pub async fn stream_final_synthesis(
    config: &AgentTurnConfig,
    messages: &mut Vec<ChatMessage>,
    deps: &ModelCallDeps<'_>,
    archive: Option<&mut RecallArchive>,
    cancel: CancellationToken,
    stop_reason: Option<&str>,
) -> Result<(String, Option<crate::inference::StreamUsage>, bool), InferenceError> {
    let prompt = match (&config.cap_prompts, stop_reason) {
        (Some(p), Some("cost_cap")) => p.cost.clone(),
        (Some(p), Some("max_iterations")) => p.rounds.clone(),
        (_, Some("max_iterations" | "cost_cap")) => BUDGET_SPENT_PROMPT.to_string(),
        (_, Some(reason)) if reason.starts_with("stuck") => STUCK_PROMPT.to_string(),
        _ => NO_ANSWER_PROMPT.to_string(),
    };
    messages.push(ChatMessage::user(prompt));
    let opts = ModelCallOptions {
        tools: None,
        tool_choice: None,
        max_tokens: config.max_response_tokens,
        emit_deltas: true,
        provisional: false,
    };
    let response =
        call_model_with_overflow_retry(config, messages, &opts, deps, archive, cancel).await?;
    let cut = response.finish_reason == "length";
    Ok((response.content.unwrap_or_default(), response.usage, cut))
}
