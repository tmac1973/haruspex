//! Single-iteration tool-batch executor with parallel read-only dispatch,
//! built-in `load_tools` / `recall_result` handling, secret redaction, and stuckness tracking.

use std::collections::HashSet;

use futures_util::future::join_all;
use serde_json::Value;

use crate::agent::context_budget::{RecallArchive, RECALL_TOOL};
use crate::agent::deferred::{execute_load_tools, mcp_family_definitions, LOAD_TOOLS_NAME};
use crate::agent::feedback_trace::trace_from_messages;
use crate::agent::heuristics::extract_fetched_image_urls;
use crate::agent::nudges::NudgeState;
use crate::agent::parser::ResolvedToolCall;
use crate::agent::recall::execute_recall_result;
use crate::agent::step_progress::StepProgress;
use crate::agent::stuckness::StucknessState;
use crate::agent::tool_images::{tool_images_message, without_attached_notes};
use crate::agent::types::{
    AgentTurnConfig, ChatMessage, PersistedArtifact, PersistedToolStep, WireToolCall,
    WireToolCallFunction,
};
use crate::events::CoreEvent;
use crate::text_util::truncate_with_note;
use crate::tools::native::feedback::{with_trace, FEEDBACK_TOOL};
use crate::tools::native::skill_copy::{files_of, COPY_SKILL_FILES_TOOL};
use crate::tools::native::todo::TODO_WRITE;
use crate::tools::turn_skills::{TurnSkills, LOAD_SKILL};
use crate::tools::{ToolExecContext, ToolOutput, ToolRegistry};

/// Mutable per-turn state updated across tool rounds.
pub struct ToolBatchState<'a> {
    pub messages: &'a mut Vec<ChatMessage>,
    pub nudges: &'a mut NudgeState,
    pub stuckness: &'a mut StucknessState,
    pub archive: &'a mut RecallArchive,
    pub loaded_families: &'a mut HashSet<String>,
    pub tool_steps: &'a mut Vec<PersistedToolStep>,
}

/// What the model is told when a call is recorded for the caller, not executed.
const RECORDED_REPLY: &str = "Submitted.";

/// The result of a call the user's Stop came before.
fn not_run() -> ToolOutput {
    ToolOutput::err("Not run: the turn was stopped.")
}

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
    if !hosted && !config.is_registry_tool_permitted(name) {
        return refuse();
    }
    let is_forced_final = config.force_final_tool.as_deref() == Some(name);
    if !hosted && !config.is_in_override_tools(name) && !is_forced_final {
        return refuse();
    }
    // A camera tool runs only for a model the cameras may be shown to,
    // whoever offered it (`_cameraGate.ts` makes the same check).
    if name.starts_with("camera_") {
        if let Some(why) = exec_ctx
            .db
            .as_deref()
            .and_then(|db| crate::camera::camera_access_refusal(db, &config.descriptor))
        {
            return CallGate::Refuse(format!("Error: {why}"));
        }
    }
    if config.record_only_tools || (is_forced_final && !hosted && !registry.has_tool(name)) {
        return CallGate::Record;
    }
    if !hosted && !registry.is_callable_in_profile(name, config.profile) {
        return refuse();
    }
    CallGate::Run
}

/// Hold back each call of a round to a tool a skill covers, when the
/// conversation doesn't hold that skill yet: a model that reaches for the
/// tool directly still gets the skill's steps. The first such call's result is
/// the skill itself, and the others point at it. None for a call to run.
///
/// Each skill holds calls back once in a turn, and a skill that can't be read
/// holds none.
fn hold_for_skills(
    skills: &TurnSkills,
    calls: &[ResolvedToolCall],
    runs: impl Fn(&str) -> bool,
) -> Vec<Option<ToolOutput>> {
    // A skill this very round loads is read only after it.
    let mut read: Vec<String> = calls
        .iter()
        .filter(|c| c.name == LOAD_SKILL && runs(LOAD_SKILL))
        .filter_map(|c| c.arguments.get("name").and_then(Value::as_str))
        .map(|name| name.trim().to_string())
        .collect();
    let mut hold = |tool: &str| -> Option<ToolOutput> {
        let skill = skills.unread_for(tool).filter(|_| runs(tool))?;
        if !read.contains(&skill) {
            let text = match skills.load(&skill) {
                Ok(text) => text,
                Err(e) => {
                    log::warn!("[agent] {tool} runs without the {skill} skill: {e}");
                    return None;
                }
            };
            read.push(skill.clone());
            return Some(ToolOutput::ok(format!(
                "{text}\n\nThis {tool} call was not run. The \"{skill}\" skill covers {tool}, and \
                 its instructions are above. Follow them: make the call again as they say, or \
                 answer instead if they say to."
            )));
        }
        Some(ToolOutput::ok(format!(
            "This {tool} call was not run. The \"{skill}\" skill covers {tool}, and this round \
             loaded it. Follow its instructions: make the call again as they say, or answer \
             instead if they say to."
        )))
    };
    let held: Vec<Option<ToolOutput>> = calls.iter().map(|c| hold(&c.name)).collect();
    for skill in &read {
        skills.held_back_for(skill);
    }
    held
}

/// The tool call being run, as the tool sees it.
struct ToolCallScope {
    /// Its step's id.
    id: String,
    /// The turn's write guard, when it has one (a Code turn).
    write_guard: Option<std::sync::Arc<crate::code_writes::TurnWriteGuard>>,
    /// Where it shows its progress on its step.
    progress: StepProgress,
    /// The tools its turn may not use, which a sub-agent it starts may not
    /// use either.
    denied_tools: std::collections::HashSet<String>,
    /// The server user whose turn it is, if any.
    user: Option<String>,
    /// The tools its turn is held to (a guest's), if any.
    allowlist: Option<std::collections::HashSet<String>>,
}

tokio::task_local! {
    static TOOL_CALL: ToolCallScope;
}

/// The id of the tool call the running tool answers (its step's id), for a
/// tool that reports on its own step (`delegate`'s subtask card). None
/// outside a model turn's tool call.
pub fn current_tool_call_id() -> Option<String> {
    TOOL_CALL.try_with(|call| call.id.clone()).ok()
}

/// Where the running tool shows a progress line on its step, for a tool
/// that takes long enough for a spinner alone to look stuck. None outside a
/// model turn's tool call. Take it before spawning: the scope is the task's.
pub fn current_step_progress() -> Option<StepProgress> {
    TOOL_CALL.try_with(|call| call.progress.clone()).ok()
}

/// The write guard of the turn whose tool call is running, for a tool that
/// writes the folder on the turn's behalf (a writing subtask's changes).
pub fn current_write_guard() -> Option<std::sync::Arc<crate::code_writes::TurnWriteGuard>> {
    TOOL_CALL
        .try_with(|call| call.write_guard.clone())
        .ok()
        .flatten()
}

/// The tools the turn whose tool call is running may not use, for a tool
/// that starts a sub-agent (`delegate`): a child never gets a tool its parent
/// was denied. Empty outside a model turn's tool call.
pub fn current_denied_tools() -> std::collections::HashSet<String> {
    TOOL_CALL
        .try_with(|call| call.denied_tools.clone())
        .unwrap_or_default()
}

/// The server user whose turn's tool call is running, for a host that
/// follows up on the call later (a watched background command). None
/// outside a model turn's tool call, and on the desktop.
pub fn current_turn_user() -> Option<String> {
    TOOL_CALL.try_with(|call| call.user.clone()).ok().flatten()
}

/// The tools the turn whose tool call is running is held to (a guest's),
/// for a host that follows up on the call later with a turn of its own (a
/// background task's notice). None outside a model turn's tool call.
pub fn current_tool_allowlist() -> Option<Vec<String>> {
    let mut tools: Vec<String> = TOOL_CALL
        .try_with(|call| call.allowlist.clone())
        .ok()
        .flatten()?
        .into_iter()
        .collect();
    tools.sort();
    Some(tools)
}

/// Where the commands of the turn whose tool call is running run: what
/// `run_command` holds itself to, and what a sub-agent inherits.
pub fn current_command_reach() -> crate::agent::types::CommandReach {
    crate::tools::reach::current()
}

/// The files a call writes, as it names them: `check_3d`'s .glb too, at its
/// `out` or, with neither `out` nor `glb: false`, beside its module under
/// the module's name. `Err` for a command, which may write anything.
fn written_paths(name: &str, args: &Value) -> Result<Vec<String>, ()> {
    use crate::code_writes::turn_writes::{writes_of, Writes};
    match (name, writes_of(name, args)) {
        ("check_3d", writes) => {
            let mut paths = match writes {
                Writes::Files(paths) => paths,
                _ => Vec::new(),
            };
            if let Some(out) = args.get("out").and_then(Value::as_str) {
                if !paths.iter().any(|p| p == out) {
                    paths.push(out.to_string());
                }
            }
            Ok(paths)
        }
        (_, Writes::Files(paths)) => Ok(paths),
        (_, Writes::Command) => Err(()),
        (_, Writes::Nothing) => Ok(Vec::new()),
    }
}

/// Why a call writes outside the turn's `allowed` files (project paths in
/// `folder`), or None when it doesn't. A command may write anything, so none
/// runs. Mirrors `writeOutsideLimit` in the window.
pub fn writable_refusal(
    name: &str,
    args: &Value,
    allowed: &[String],
    folder: &str,
) -> Option<String> {
    use crate::delegate_holds::project_key;
    let Ok(paths) = written_paths(name, args) else {
        return Some("This turn may not run commands; it writes only its own files.".into());
    };
    let outside = paths
        .iter()
        .find(|p| project_key(p, folder).is_none_or(|key| !allowed.contains(&key)))?;
    let list = if allowed.is_empty() {
        "nothing".to_string()
    } else {
        allowed.join(", ")
    };
    let named = project_key(outside, folder).unwrap_or_else(|| outside.trim().to_string());
    Some(format!(
        "You may write only: {list}. Write {named}'s content into one of those instead."
    ))
}

/// Why this turn may not write what the call writes: a file a running 3D
/// delegate holds (`delegate_holds`), unless the turn is that delegate.
fn held_refusal(config: &AgentTurnConfig, name: &str, args: &Value) -> Option<String> {
    let folder = config.workdir.as_ref()?.to_string_lossy().to_string();
    let paths = written_paths(name, args).ok()?;
    if paths.is_empty() {
        return None;
    }
    crate::delegate_holds::held_refusal(&folder, &paths, &config.session_id)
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
    if let Some(allowed) = config.writable_paths.as_deref() {
        let folder = config
            .workdir
            .as_ref()
            .map(|w| w.to_string_lossy().to_string())
            .unwrap_or_default();
        if let Some(why) = writable_refusal(name, &args, allowed, &folder) {
            return ToolOutput::err(why);
        }
    }
    if let Some(why) = held_refusal(config, name, &args) {
        return ToolOutput::err(why);
    }
    // A job turn's own rules come first, whoever would run the tool.
    let nobody;
    let mut exec_ctx = exec_ctx;
    if let Some(scope) = config.job_scope.as_ref() {
        // A window may be open, and its user still isn't at this run.
        if !scope.attended && registry.runs_in_core(name) {
            nobody = ToolExecContext {
                interaction: std::sync::Arc::new(crate::tools::HeadlessInteractionDelegate),
                ..exec_ctx.clone()
            };
            exec_ctx = &nobody;
        }
        if let Some(out) = scope
            .intercept(
                name,
                &args,
                exec_ctx,
                // Held to the turn's reach: a job's commands are its owner's.
                crate::tools::reach::host_for(&config.command_reach, registry.command_host()),
                registry.deploy_host(),
            )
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
            guard
                .after_write(current_tool_call_id(), &paths, before)
                .await;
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
        "notebook_edit_card" => pick("title").or_else(|| pick("card")),
        "notebook_delete_card" => pick("card"),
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
        COPY_SKILL_FILES_TOOL => {
            let files = files_of(&Value::Object(args.clone())).join(", ");
            (!files.is_empty()).then(|| files.chars().take(160).collect())
        }
        "load_tools" => pick("family").or_else(|| pick("name")),
        "recall_result" => pick("id").or_else(|| pick("call_id")),
        TODO_WRITE => crate::tools::native::todo::progress(args),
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

/// Each message's role and text, for [`TurnSkills::sync`].
pub(crate) fn messages_by_role(messages: &[ChatMessage]) -> impl Iterator<Item = (&str, String)> {
    messages.iter().map(|m| (m.role.as_str(), m.text()))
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

    // Taken now, before this round's results join the transcript.
    let traces: Vec<Option<Vec<Value>>> = calls
        .iter()
        .map(|c| {
            (c.name == FEEDBACK_TOOL).then(|| {
                trace_from_messages(
                    state.messages,
                    c.arguments.get("tool").and_then(Value::as_str),
                )
            })
        })
        .collect();

    // The calls held back for a skill the model hasn't read, and its text.
    let mut held: Vec<Option<ToolOutput>> = match &config.skills {
        Some(skills) => {
            skills.sync(messages_by_role(state.messages));
            hold_for_skills(skills, calls, |name| {
                matches!(gate_call(config, registry, exec_ctx, name), CallGate::Run)
            })
        }
        None => calls.iter().map(|_| None).collect(),
    };
    let was_held: Vec<bool> = held.iter().map(Option::is_some).collect();

    let all_parallel_safe = calls.len() > 1
        && calls.iter().all(|c| {
            c.name != LOAD_TOOLS_NAME && c.name != RECALL_TOOL && registry.is_parallel_safe(&c.name)
        });

    let raw_outputs: Vec<ToolOutput> = if all_parallel_safe {
        let futs = calls
            .iter()
            .zip(&traces)
            .zip(&mut held)
            .map(|((call, trace), held)| {
                let held = held.take();
                let step_id = call.id.clone();
                let tool_name = call.name.clone();
                let label = exec_ctx
                    .redactor
                    .redact(&format_tool_step_label(&call.name, &call.arguments));
                let args = Value::Object(call.arguments.clone());
                async move {
                    if exec_ctx.cancel.is_cancelled() {
                        return not_run();
                    }
                    exec_ctx.bus.publish(CoreEvent::ToolStep {
                        session_id: config.session_id.clone(),
                        turn_id: config.turn_id.clone(),
                        step_id: step_id.clone(),
                        tool_name: tool_name.clone(),
                        status: "running".into(),
                        label: Some(label.clone()),
                        detail: None,
                        images: None,
                        args: None,
                        task: None,
                    });
                    if let Some(out) = held {
                        return out;
                    }
                    match gate_call(config, registry, exec_ctx, &tool_name) {
                        CallGate::Refuse(message) => ToolOutput::err(message),
                        CallGate::Record => ToolOutput::ok(RECORDED_REPLY),
                        CallGate::Run => {
                            TOOL_CALL
                                .scope(
                                    ToolCallScope {
                                        progress: StepProgress::new(
                                            exec_ctx.bus.clone(),
                                            exec_ctx.redactor.clone(),
                                            &config.session_id,
                                            &config.turn_id,
                                            &step_id,
                                            &tool_name,
                                            &label,
                                        ),
                                        id: step_id,
                                        write_guard: config.write_guard.clone(),
                                        denied_tools: config.denied_tools.clone(),
                                        user: exec_ctx.bus.user().map(str::to_string),
                                        allowlist: config.tool_allowlist.clone(),
                                    },
                                    crate::tools::reach::with_reach(
                                        config.command_reach.clone(),
                                        crate::path_util::with_folder_unconfined(
                                            config.reaches_outside_folder(),
                                            // Boxed: one more scope inline
                                            // overflows a debug build's stack.
                                            Box::pin(with_trace(
                                                trace.clone().unwrap_or_default(),
                                                run_tool(
                                                    config, registry, exec_ctx, &tool_name, args,
                                                ),
                                            )),
                                        ),
                                    ),
                                )
                                .await
                        }
                    }
                }
            });
        join_all(futs).await
    } else {
        let mut outs = Vec::with_capacity(calls.len());
        for ((call, trace), held) in calls.iter().zip(traces).zip(&mut held) {
            // Stop, pressed while an earlier call of the reply ran.
            if exec_ctx.cancel.is_cancelled() {
                outs.push(not_run());
                continue;
            }
            let label = exec_ctx
                .redactor
                .redact(&format_tool_step_label(&call.name, &call.arguments));
            exec_ctx.bus.publish(CoreEvent::ToolStep {
                session_id: config.session_id.clone(),
                turn_id: config.turn_id.clone(),
                step_id: call.id.clone(),
                tool_name: call.name.clone(),
                status: "running".into(),
                label: Some(label.clone()),
                detail: None,
                images: None,
                args: None,
                task: None,
            });
            let args = Value::Object(call.arguments.clone());
            let out = if let Some(out) = held.take() {
                out
            } else if call.name == LOAD_TOOLS_NAME {
                if config.tool_allowlist.is_some() || config.lean.is_some() {
                    ToolOutput::err("Error: tool 'load_tools' is not permitted in this session")
                } else {
                    let mcp = mcp_family_definitions(config, registry, exec_ctx.external.as_ref());
                    let text = execute_load_tools(
                        &args,
                        config,
                        registry,
                        exec_ctx.external.as_ref(),
                        state.loaded_families,
                        &mcp,
                    );
                    ToolOutput::ok(exec_ctx.redactor.redact(&text))
                }
            } else if call.name == RECALL_TOOL {
                execute_recall_result(&args, state.archive)
            } else {
                match gate_call(config, registry, exec_ctx, &call.name) {
                    CallGate::Refuse(message) => ToolOutput::err(message),
                    CallGate::Record => ToolOutput::ok(RECORDED_REPLY),
                    CallGate::Run => {
                        TOOL_CALL
                            .scope(
                                ToolCallScope {
                                    id: call.id.clone(),
                                    write_guard: config.write_guard.clone(),
                                    denied_tools: config.denied_tools.clone(),
                                    user: exec_ctx.bus.user().map(str::to_string),
                                    allowlist: config.tool_allowlist.clone(),
                                    progress: StepProgress::new(
                                        exec_ctx.bus.clone(),
                                        exec_ctx.redactor.clone(),
                                        &config.session_id,
                                        &config.turn_id,
                                        &call.id,
                                        &call.name,
                                        &label,
                                    ),
                                },
                                crate::tools::reach::with_reach(
                                    config.command_reach.clone(),
                                    crate::path_util::with_folder_unconfined(
                                        config.reaches_outside_folder(),
                                        // Boxed: one more scope inline
                                        // overflows a debug build's stack.
                                        Box::pin(with_trace(
                                            trace.unwrap_or_default(),
                                            run_tool(config, registry, exec_ctx, &call.name, args),
                                        )),
                                    ),
                                ),
                            )
                            .await
                    }
                }
            };
            outs.push(out);
        }
        outs
    };

    let mut model_images = Vec::new();
    let vision = config.descriptor.vision;
    for ((call, mut out), was_held) in calls.iter().zip(raw_outputs).zip(was_held) {
        // A cut result whose whole text the turn keeps: archived here, and
        // its id named where the result says how to read it back.
        if let Some(kept) = out.keep_whole.take() {
            let (label, whole) = *kept;
            let id = state.archive.store(label, whole);
            out.content = out
                .content
                .replace(crate::tools::delegates::RECALL_ID_SLOT, &id);
        }
        // A model that can't see gets no pictures (below), so a result that
        // promises one says it was left out.
        if !vision && !out.model_images.is_empty() {
            out.content = without_attached_notes(&out.content);
        }
        model_images.append(&mut out.model_images);
        let scrubbed_content = exec_ctx.redactor.redact(&out.content);
        let mut hero_images = out.fetched_image_urls.clone();
        hero_images.extend(extract_fetched_image_urls(&scrubbed_content));
        let args_url = call.arguments.get("url").and_then(|v| v.as_str());
        // A call held back for its skill did nothing, and the model is asked
        // to make it again, so it counts neither as done nor as a repeat.
        let annotated = if was_held {
            scrubbed_content.clone()
        } else {
            state
                .nudges
                .record_tool_outcome(&call.name, out.is_error, args_url, &hero_images);
            let mut annotated = state.stuckness.record_tool_call(
                &call.name,
                &call.arguments,
                &scrubbed_content,
                out.is_error,
                out.is_blocked_web_read,
            );
            // Here, not after the answer: a nudge then would throw away the
            // answer the user has watched stream.
            if let Some(hint) = state.nudges.search_hint(&call.name, out.is_error) {
                annotated.push_str("\n\n");
                annotated.push_str(hint);
            }
            annotated
        };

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
        // The task card first, as the window's hosted tools put theirs.
        let step_artifacts: Vec<PersistedArtifact> = out
            .task
            .iter()
            .map(|task| PersistedArtifact::task(task))
            .chain(out.images.iter().enumerate().map(|(i, data_url)| {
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
                    task_id: None,
                    label: None,
                }
            }))
            .collect();
        let step_artifacts = (!step_artifacts.is_empty()).then_some(step_artifacts);
        exec_ctx.bus.publish(CoreEvent::ToolStep {
            session_id: config.session_id.clone(),
            turn_id: config.turn_id.clone(),
            step_id: call.id.clone(),
            tool_name: call.name.clone(),
            status: status_str.into(),
            label: Some(label.clone()),
            detail: Some(detail_redacted.clone()),
            images: step_images,
            args: None,
            task: out.task.as_deref().cloned(),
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
    if vision {
        state.messages.extend(tool_images_message(&model_images));
    }

    calls.len() as u32
}

#[cfg(test)]
mod camera_gate_tests {
    use super::*;
    use crate::db::InstanceDb;
    use crate::events::EventBus;
    use crate::inference::{BackendDescriptor, BackendKind, ModelCapabilityTier, ReasoningMode};
    use crate::secrets::SecretRedactor;
    use crate::settings::{put_section_value, SettingsSection};
    use crate::tools::native::default_tool_registry;
    use crate::tools::{HeadlessInteractionDelegate, NoopScreenCaptureService, ToolModeProfile};
    use serde_json::json;
    use std::sync::Arc;
    use tokio_util::sync::CancellationToken;

    fn config(kind: BackendKind, base_url: &str) -> AgentTurnConfig {
        AgentTurnConfig::new(
            "s",
            "t",
            BackendDescriptor {
                kind,
                capability_tier: ModelCapabilityTier::Medium,
                base_url: base_url.into(),
                api_key: None,
                api_key_error: None,
                model_id: "m".into(),
                calibration_key: None,
                context_size: 8192,
                vision: false,
                qwen_tuning: false,
                sampling_family: None,
                discovered_sampling: None,
                reasoning_mode: ReasoningMode::None,
                reasoning_supported: false,
                reasoning_effort: None,
                allow_parallel: true,
                parallel_slots: None,
                model_reasoning: Default::default(),
                lane_model: None,
            },
        )
    }

    fn exec_ctx(db: Arc<InstanceDb>) -> ToolExecContext {
        ToolExecContext {
            descriptor: None,
            user_images: Vec::new(),
            user_audio: Vec::new(),
            skills: None,
            session_id: "s".into(),
            turn_id: "t".into(),
            profile: ToolModeProfile::Chat,
            pty_session: None,
            deep_research: false,
            read_only: false,
            workdir: None,
            interaction: Arc::new(HeadlessInteractionDelegate),
            external: None,
            screen: Arc::new(NoopScreenCaptureService),
            db: Some(db),
            user_db: None,
            user_paths: None,
            bus: EventBus::default(),
            redactor: SecretRedactor::new(),
            cancel: CancellationToken::new(),
        }
    }

    fn refusal(gate: CallGate) -> Option<String> {
        match gate {
            CallGate::Refuse(why) => Some(why),
            _ => None,
        }
    }

    #[test]
    fn a_camera_tool_runs_only_for_a_model_the_cameras_may_be_shown_to() {
        let db = Arc::new(InstanceDb::open_in_memory());
        let registry = default_tool_registry();
        let ctx = exec_ctx(db.clone());
        let gate = |config: &AgentTurnConfig| gate_call(config, &registry, &ctx, "camera_log");
        let local = config(BackendKind::Local, "http://127.0.0.1:8765");
        let server = config(BackendKind::Remote, "http://compute:3000/v1");

        assert_eq!(
            refusal(gate(&local)).as_deref(),
            Some("Error: No cameras are set up. Add one in Settings → Cameras.")
        );
        let cameras = json!([{ "id": "porch", "name": "Porch", "permission": "allow" }]);
        put_section_value(
            &db,
            SettingsSection::Cameras,
            &json!({ "cameras": cameras }),
        )
        .unwrap();
        assert!(matches!(gate(&local), CallGate::Run));
        assert_eq!(
            refusal(gate(&server)),
            Some(format!("Error: {}", crate::camera::NOT_LOCAL))
        );
        // A tool with another name is not held to the camera rule.
        assert!(refusal(gate_call(&server, &registry, &ctx, "notebook_list")).is_none());

        put_section_value(
            &db,
            SettingsSection::Cameras,
            &json!({ "cameras": cameras, "cameraTrustedServers": ["http://compute:3000/v1"] }),
        )
        .unwrap();
        assert!(matches!(gate(&server), CallGate::Run));
        let cloud = config(BackendKind::Openrouter, "https://openrouter.ai/api/v1");
        assert!(refusal(gate(&cloud)).is_some());
    }
}

#[cfg(test)]
mod writable_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_writable_limit_refuses_other_files_and_any_command() {
        let allowed = vec![
            "assets/crate.js".to_string(),
            "assets/crate.anim.js".to_string(),
            "assets/crate.glb".to_string(),
        ];
        let write = |path: &str| json!({ "path": path, "content": "x" });
        assert_eq!(
            writable_refusal("fs_write_text", &write("./assets/crate.js"), &allowed, "/p"),
            None
        );
        assert_eq!(
            writable_refusal(
                "fs_write_text",
                &write("/p/assets/crate.anim.js"),
                &allowed,
                "/p"
            ),
            None
        );
        assert_eq!(
            writable_refusal("fs_write_text", &write("src/main.js"), &allowed, "/p").as_deref(),
            Some("You may write only: assets/crate.js, assets/crate.anim.js, assets/crate.glb. Write src/main.js's content into one of those instead.")
        );
        assert!(writable_refusal("fs_write_text", &write("/etc/x"), &allowed, "/p").is_some());
        // Every file of a skill that is copied counts.
        let copy = |files: &[&str]| json!({ "skill": "s", "files": files, "to": "assets" });
        for (files, refused) in [
            (vec!["x/crate.js"], false),
            (vec!["crate.js", "b.js"], true),
        ] {
            let why = writable_refusal(COPY_SKILL_FILES_TOOL, &copy(&files), &allowed, "/p");
            assert_eq!(why.is_some(), refused, "{files:?}: {why:?}");
        }
        // check_3d writes its `out`.
        assert_eq!(
            writable_refusal(
                "check_3d",
                &json!({ "path": "assets/crate.js", "out": "assets/crate.glb" }),
                &allowed,
                "/p"
            ),
            None
        );
        assert!(writable_refusal(
            "check_3d",
            &json!({ "path": "assets/crate.js", "out": "assets/other.glb" }),
            &allowed,
            "/p"
        )
        .is_some());
        assert_eq!(
            writable_refusal(
                "run_command",
                &json!({ "command": "touch x" }),
                &allowed,
                "/p"
            )
            .as_deref(),
            Some("This turn may not run commands; it writes only its own files.")
        );
        assert_eq!(
            writable_refusal(
                "fs_read_text",
                &json!({ "path": "src/main.js" }),
                &allowed,
                "/p"
            ),
            None
        );
        assert_eq!(
            writable_refusal("fs_write_text", &write("a.js"), &[], "/p").as_deref(),
            Some("You may write only: nothing. Write a.js's content into one of those instead.")
        );
    }

    #[test]
    fn a_native_delegate_may_not_write_the_glb_check_3d_makes_by_default() {
        // A native 3D delegate holds only its two modules. check_3d without
        // `glb: false` writes the module's .glb beside it, which slipped past
        // when only `out` counted.
        let allowed = vec![
            "src/models/tree.js".to_string(),
            "src/models/tree.anim.js".to_string(),
        ];
        assert_eq!(
            writable_refusal(
                "check_3d",
                &json!({ "path": "src/models/tree.js" }),
                &allowed,
                "/p"
            )
            .as_deref(),
            Some("You may write only: src/models/tree.js, src/models/tree.anim.js. Write src/models/tree.glb's content into one of those instead.")
        );
        assert_eq!(
            writable_refusal(
                "check_3d",
                &json!({ "path": "src/models/tree.js", "anim": "src/models/tree.anim.js", "glb": false }),
                &allowed,
                "/p"
            ),
            None
        );
        // A .glb made another way, checked as it is, writes nothing.
        assert_eq!(
            writable_refusal("check_3d", &json!({ "path": "assets/x.glb" }), &[], "/p"),
            None
        );
    }
}
