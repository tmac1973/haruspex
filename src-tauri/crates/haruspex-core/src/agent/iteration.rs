//! Single-iteration tool-batch executor with parallel read-only dispatch,
//! built-in `load_tools` / `recall_result` handling, secret redaction, and stuckness tracking.

use std::collections::HashSet;

use futures_util::future::join_all;
use serde_json::Value;

use crate::agent::context_budget::{RecallArchive, RECALL_TOOL};
use crate::agent::deferred::{execute_load_tools, execute_recall_result, LOAD_TOOLS_NAME};
use crate::agent::heuristics::extract_fetched_image_urls;
use crate::agent::nudges::NudgeState;
use crate::agent::parser::ResolvedToolCall;
use crate::agent::skill_gate::SkillGate;
use crate::agent::stuckness::StucknessState;
use crate::agent::types::{AgentTurnConfig, ChatMessage, WireToolCall, WireToolCallFunction};
use crate::events::CoreEvent;
use crate::tools::{ToolExecContext, ToolOutput, ToolRegistry};

/// Mutable per-turn state updated across tool rounds.
pub struct ToolBatchState<'a> {
    pub messages: &'a mut Vec<ChatMessage>,
    pub nudges: &'a mut NudgeState,
    pub stuckness: &'a mut StucknessState,
    pub archive: &'a mut RecallArchive,
    pub loaded_families: &'a mut HashSet<String>,
    pub skill_gate: &'a mut SkillGate,
}

/// Append the assistant tool-call message, execute all calls (parallelizing
/// `parallel_safe` batches when every call in the batch is safe), scrub all
/// outputs and `CoreEvent::ToolStep` payloads with `SecretRedactor`, and
/// append the resulting `tool` messages.
pub async fn execute_tool_batch(
    config: &AgentTurnConfig,
    assistant_content: Option<String>,
    calls: &[ResolvedToolCall],
    registry: &ToolRegistry,
    exec_ctx: &ToolExecContext,
    state: &mut ToolBatchState<'_>,
) -> u32 {
    // Preserve the wire form (`use_tool`) in conversation history when unwrapped.
    let wire_calls: Vec<WireToolCall> = calls
        .iter()
        .map(|c| {
            let (name, args_map) = match &c.wire {
                Some((w_name, w_args)) => (w_name.clone(), w_args),
                None => (c.name.clone(), &c.arguments),
            };
            WireToolCall {
                id: c.id.clone(),
                kind: "function".into(),
                function: WireToolCallFunction {
                    name,
                    arguments: serde_json::to_string(args_map).unwrap_or_else(|_| "{}".into()),
                },
            }
        })
        .collect();
    state.messages.push(ChatMessage::assistant_with_tools(
        assistant_content,
        wire_calls,
    ));

    let all_parallel_safe = calls.len() > 1
        && calls.iter().all(|c| {
            c.name != LOAD_TOOLS_NAME && c.name != RECALL_TOOL && registry.is_parallel_safe(&c.name)
        });

    let raw_outputs: Vec<ToolOutput> = if all_parallel_safe {
        let futs = calls.iter().map(|call| {
            let step_id = call.id.clone();
            let tool_name = call.name.clone();
            let args = Value::Object(call.arguments.clone());
            async move {
                exec_ctx.bus.publish(CoreEvent::ToolStep {
                    session_id: config.session_id.clone(),
                    turn_id: config.turn_id.clone(),
                    step_id: step_id.clone(),
                    tool_name: tool_name.clone(),
                    status: "running".into(),
                    label: Some(tool_name.clone()),
                    detail: None,
                });
                registry.execute(&tool_name, args, exec_ctx).await
            }
        });
        join_all(futs).await
    } else {
        let mut outs = Vec::with_capacity(calls.len());
        for call in calls {
            exec_ctx.bus.publish(CoreEvent::ToolStep {
                session_id: config.session_id.clone(),
                turn_id: config.turn_id.clone(),
                step_id: call.id.clone(),
                tool_name: call.name.clone(),
                status: "running".into(),
                label: Some(call.name.clone()),
                detail: None,
            });
            let args = Value::Object(call.arguments.clone());
            let out = if call.name == LOAD_TOOLS_NAME {
                let text = execute_load_tools(
                    &args,
                    registry,
                    exec_ctx.external.is_some(),
                    state.loaded_families,
                    state.skill_gate.loaded_set_mut(),
                    &config.skill_docs,
                );
                ToolOutput::ok(exec_ctx.redactor.redact(&text))
            } else if call.name == RECALL_TOOL {
                let text = execute_recall_result(&args, state.archive);
                ToolOutput::ok(exec_ctx.redactor.redact(&text))
            } else {
                registry.execute(&call.name, args, exec_ctx).await
            };
            outs.push(out);
        }
        outs
    };

    for (call, out) in calls.iter().zip(raw_outputs) {
        let scrubbed_content = exec_ctx.redactor.redact(&out.content);
        let mut hero_images = out.fetched_image_urls.clone();
        hero_images.extend(extract_fetched_image_urls(&scrubbed_content));
        let args_url = call.arguments.get("url").and_then(|v| v.as_str());
        state
            .nudges
            .record_tool_outcome(&call.name, out.is_error, args_url, &hero_images);

        let annotated = state.stuckness.record_tool_call(
            &call.name,
            &call.arguments,
            &scrubbed_content,
            out.is_error,
            out.is_blocked_web_read,
        );

        let preview: String = scrubbed_content.chars().take(200).collect();
        exec_ctx.bus.publish(CoreEvent::ToolStep {
            session_id: config.session_id.clone(),
            turn_id: config.turn_id.clone(),
            step_id: call.id.clone(),
            tool_name: call.name.clone(),
            status: if out.is_error { "error" } else { "done" }.into(),
            label: Some(call.name.clone()),
            detail: Some(exec_ctx.redactor.redact(&preview)),
        });

        state.messages.push(ChatMessage::tool(&call.id, annotated));
    }

    calls.len() as u32
}
