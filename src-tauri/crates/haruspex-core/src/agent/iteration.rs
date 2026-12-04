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
use crate::agent::tool_images::tool_images_message;
use crate::agent::types::{
    AgentTurnConfig, ChatMessage, PersistedArtifact, PersistedToolStep, WireToolCall,
    WireToolCallFunction,
};
use crate::events::CoreEvent;
use crate::text_util::truncate_with_note;
use crate::tools::{ToolExecContext, ToolOutput, ToolRegistry};

/// Mutable per-turn state updated across tool rounds.
pub struct ToolBatchState<'a> {
    pub messages: &'a mut Vec<ChatMessage>,
    pub nudges: &'a mut NudgeState,
    pub stuckness: &'a mut StucknessState,
    pub archive: &'a mut RecallArchive,
    pub loaded_families: &'a mut HashSet<String>,
    pub skill_gate: &'a mut SkillGate,
    pub tool_steps: &'a mut Vec<PersistedToolStep>,
}

/// What the model is told when a call is recorded for the caller, not executed.
const RECORDED_REPLY: &str = "Submitted.";

/// What the loop does with one tool call the model made.
enum CallGate {
    /// Dispatch it to the registry.
    Run,
    /// Keep it in the transcript for the caller to read; execute nothing.
    Record,
    /// Tell the model it may not call this tool here.
    Refuse(String),
}

/// Decide whether `name` may run in this turn.
///
/// The model chooses the name, so being absent from the offered list proves
/// nothing: every rule that shaped the offer is applied again here. A tool
/// the turn's window hosts was offered by that window, for this turn, so it
/// stands outside the registry's rules; a turn's deny list still covers it.
fn gate_call(
    config: &AgentTurnConfig,
    registry: &ToolRegistry,
    exec_ctx: &ToolExecContext,
    name: &str,
) -> CallGate {
    let refuse = || {
        CallGate::Refuse(format!(
            "Error: tool '{name}' is not permitted in this session"
        ))
    };
    if !config.is_tool_permitted(name) {
        return refuse();
    }
    let hosted = exec_ctx
        .external
        .as_ref()
        .is_some_and(|ext| ext.hosts(name));
    if !hosted && config.switched_off_tools.contains(name) {
        return refuse();
    }
    let is_forced_final = config.force_final_tool.as_deref() == Some(name);
    if !hosted && !config.is_in_override_tools(name) && !is_forced_final {
        return refuse();
    }
    if config.record_only_tools || (is_forced_final && !hosted && !registry.has_tool(name)) {
        return CallGate::Record;
    }
    if !hosted && !registry.is_callable_in_profile(name, config.profile) {
        return refuse();
    }
    CallGate::Run
}

/// Run a call the gate let through. In a turn with a write guard (a Code
/// turn), a registry tool that writes files or runs a command that may goes
/// through the guard: the folder's lease first, and the files saved for
/// Rewind around the write. A tool the window hosts takes the same lease
/// from there.
async fn run_tool(
    config: &AgentTurnConfig,
    registry: &ToolRegistry,
    exec_ctx: &ToolExecContext,
    name: &str,
    args: Value,
) -> ToolOutput {
    use crate::code_writes::turn_writes::{writes_of, Writes};
    // A job turn's own rules come first, whoever would run the tool.
    if let Some(scope) = config.job_scope.as_ref() {
        if let Some(out) = scope
            .intercept(name, &args, exec_ctx, registry.command_host())
            .await
        {
            return out;
        }
    }
    let hosted = exec_ctx
        .external
        .as_ref()
        .is_some_and(|ext| ext.hosts(name));
    let Some(guard) = config.write_guard.as_ref().filter(|_| !hosted) else {
        return registry.execute(name, args, exec_ctx).await;
    };
    match writes_of(name, &args) {
        Writes::Nothing => registry.execute(name, args, exec_ctx).await,
        Writes::Command => match guard.before_command().await {
            Ok(()) => registry.execute(name, args, exec_ctx).await,
            Err(refusal) => ToolOutput::err(refusal),
        },
        Writes::Files(paths) => {
            let before = match guard.before_write(&paths).await {
                Ok(before) => before,
                Err(refusal) => return ToolOutput::err(refusal),
            };
            let out = registry.execute(name, args, exec_ctx).await;
            guard.after_write(&paths, before).await;
            out
        }
    }
}

/// Human-readable display label (query / URL / path / command) for a tool step.
pub fn format_tool_step_label(tool_name: &str, args: &serde_json::Map<String, Value>) -> String {
    let pick = |key: &str| -> Option<String> {
        args.get(key)
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(160).collect())
    };
    match tool_name {
        "web_search" => pick("query"),
        "fetch_url" => pick("url"),
        "notebook_create" => pick("title").map(|t| format!("Create notebook: {t}")),
        "notebook_add_card" => {
            let kind = pick("kind").unwrap_or_else(|| "card".into());
            let title = pick("title").or_else(|| pick("notebook"));
            match title {
                Some(t) => Some(format!("Add {kind}: {t}")),
                None => Some(format!("Add {kind}")),
            }
        }
        "notebook_read" => pick("notebook").map(|n| format!("Read notebook: {n}")),
        "notebook_search" => pick("query").map(|q| format!("Search notebooks: {q}")),
        "notebook_list" => Some("List notebooks".into()),
        "notebook_edit_card" => pick("title").or_else(|| pick("card_id")),
        "notebook_delete_card" => pick("card_id"),
        "fs_move" => match (
            pick("from").or_else(|| pick("src")),
            pick("to").or_else(|| pick("dst")),
        ) {
            (Some(a), Some(b)) => Some(format!("{a} → {b}")),
            (Some(a), None) => Some(a),
            _ => None,
        },
        "run_python" => pick("code").map(|c| {
            c.lines()
                .map(str::trim)
                .find(|l| !l.is_empty() && !l.starts_with('#'))
                .unwrap_or("python")
                .chars()
                .take(120)
                .collect()
        }),
        "load_tools" => pick("family").or_else(|| pick("name")),
        "recall_result" => pick("id").or_else(|| pick("call_id")),
        _ => pick("query")
            .or_else(|| pick("url"))
            .or_else(|| pick("path"))
            .or_else(|| pick("command"))
            .or_else(|| pick("pattern"))
            .or_else(|| pick("glob"))
            .or_else(|| pick("name")),
    }
    .unwrap_or_else(|| tool_name.to_string())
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
            let label = exec_ctx
                .redactor
                .redact(&format_tool_step_label(&call.name, &call.arguments));
            let args = Value::Object(call.arguments.clone());
            async move {
                exec_ctx.bus.publish(CoreEvent::ToolStep {
                    session_id: config.session_id.clone(),
                    turn_id: config.turn_id.clone(),
                    step_id: step_id.clone(),
                    tool_name: tool_name.clone(),
                    status: "running".into(),
                    label: Some(label),
                    detail: None,
                    images: None,
                });
                match gate_call(config, registry, exec_ctx, &tool_name) {
                    CallGate::Refuse(message) => ToolOutput::err(message),
                    CallGate::Record => ToolOutput::ok(RECORDED_REPLY),
                    CallGate::Run => run_tool(config, registry, exec_ctx, &tool_name, args).await,
                }
            }
        });
        join_all(futs).await
    } else {
        let mut outs = Vec::with_capacity(calls.len());
        for call in calls {
            let label = exec_ctx
                .redactor
                .redact(&format_tool_step_label(&call.name, &call.arguments));
            exec_ctx.bus.publish(CoreEvent::ToolStep {
                session_id: config.session_id.clone(),
                turn_id: config.turn_id.clone(),
                step_id: call.id.clone(),
                tool_name: call.name.clone(),
                status: "running".into(),
                label: Some(label),
                detail: None,
                images: None,
            });
            let args = Value::Object(call.arguments.clone());
            let out = if call.name == LOAD_TOOLS_NAME {
                if config.tool_allowlist.is_some() {
                    ToolOutput::err("Error: tool 'load_tools' is not permitted in this session")
                } else {
                    let text = execute_load_tools(
                        &args,
                        registry,
                        exec_ctx.external.is_some(),
                        state.loaded_families,
                        state.skill_gate.loaded_set_mut(),
                        &config.skill_docs,
                    );
                    ToolOutput::ok(exec_ctx.redactor.redact(&text))
                }
            } else if call.name == RECALL_TOOL {
                let text = execute_recall_result(&args, state.archive);
                ToolOutput::ok(exec_ctx.redactor.redact(&text))
            } else {
                match gate_call(config, registry, exec_ctx, &call.name) {
                    CallGate::Refuse(message) => ToolOutput::err(message),
                    CallGate::Record => ToolOutput::ok(RECORDED_REPLY),
                    CallGate::Run => run_tool(config, registry, exec_ctx, &call.name, args).await,
                }
            };
            outs.push(out);
        }
        outs
    };

    let mut model_images = Vec::new();
    for (call, mut out) in calls.iter().zip(raw_outputs) {
        model_images.append(&mut out.model_images);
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

        let label = exec_ctx
            .redactor
            .redact(&format_tool_step_label(&call.name, &call.arguments));
        let detail_text = truncate_with_note(&scrubbed_content, 16_000)
            .unwrap_or_else(|| scrubbed_content.clone());
        let detail_redacted = exec_ctx.redactor.redact(&detail_text);
        let status_str = if out.is_error { "error" } else { "done" };
        let step_images = if out.images.is_empty() {
            None
        } else {
            Some(out.images.clone())
        };
        let step_artifacts = if out.images.is_empty() {
            None
        } else {
            Some(
                out.images
                    .iter()
                    .enumerate()
                    .map(|(i, data_url)| {
                        let mime = data_url
                            .strip_prefix("data:")
                            .and_then(|s| s.split(';').next())
                            .filter(|s| !s.is_empty())
                            .unwrap_or("image/png")
                            .to_string();
                        PersistedArtifact {
                            kind: "image".into(),
                            mime,
                            data_url: data_url.clone(),
                            alt: Some(format!("plot {}", i + 1)),
                        }
                    })
                    .collect(),
            )
        };
        exec_ctx.bus.publish(CoreEvent::ToolStep {
            session_id: config.session_id.clone(),
            turn_id: config.turn_id.clone(),
            step_id: call.id.clone(),
            tool_name: call.name.clone(),
            status: status_str.into(),
            label: Some(label.clone()),
            detail: Some(detail_redacted.clone()),
            images: step_images,
        });
        state.tool_steps.push(PersistedToolStep {
            id: call.id.clone(),
            tool_name: call.name.clone(),
            query: label,
            status: "done".into(),
            result: Some(detail_redacted),
            args: Some(Value::Object(call.arguments.clone())),
            artifacts: step_artifacts,
        });

        state.messages.push(ChatMessage::tool(&call.id, annotated));
    }
    // After every result of the round, so no tool message is separated from
    // the assistant message that called it.
    if config.descriptor.vision {
        state.messages.extend(tool_images_message(&model_images));
    }

    calls.len() as u32
}
