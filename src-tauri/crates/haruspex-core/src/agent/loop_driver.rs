//! Core Rust agent loop (`run_agent_loop`) with explicit per-turn
//! `InteractionDelegate`, optional `ExternalToolDelegate`, `EventBus` emission,
//! `SecretRedactor` scrubbing, `SteeringQueue`, nudges, stuckness, and `CancellationToken`.

use std::collections::HashSet;
use std::sync::Arc;

use tokio_util::sync::CancellationToken;

use crate::agent::context_budget::{RecallArchive, TokenCalibrationMap, RECALL_TOOL};
use crate::agent::deferred::{
    load_tools_definition, recall_result_definition, use_tool_definition,
};
use crate::agent::final_answer::maybe_nudge_before_final_answer;
use crate::agent::forced_final::{
    force_final_tool_already_called, request_forced_final_tool, stream_final_synthesis,
};
use crate::agent::heuristics::has_non_thinking_content;
use crate::agent::iteration::{execute_tool_batch, ToolBatchState};
use crate::agent::model_call::{
    call_model_with_overflow_retry, ModelCallDeps, ModelCallOptions, INTERRUPTED,
};
use crate::agent::nudges::{NudgeState, MAX_MID_ANSWER_LENGTH_CONTINUES};
use crate::agent::parser::{resolve_tool_calls, strip_think_blocks, ToolCallResolution};
use crate::agent::recovery::{try_narrate_recovery, try_recover_rejected_tool_call};
use crate::agent::skill_gate::SkillGate;
use crate::agent::stored::stored_content;
use crate::agent::stuckness::StucknessState;
use crate::agent::token_estimate::{estimate_messages_tokens, estimate_tokens};
use crate::agent::types::{
    AgentTurnConfig, AgentTurnResult, ChatMessage, MessageContent, ModelResponse,
};
use crate::db::InstanceDb;
use crate::events::{CoreEvent, EventBus};
use crate::inference::{InferenceClient, InferenceError};
use crate::inference_queue::InferenceQueue;
use crate::secrets::SecretRedactor;
use crate::tools::mcp::families::{connected_families, family_of};
use crate::tools::{
    CheckpointDecision, CheckpointRequest, ExternalToolDelegate, InteractionDelegate,
    ScreenCaptureService, ToolDefinition, ToolExecContext, ToolModeProfile, ToolPolicy,
    ToolRegistry,
};

const STUCK_CONTINUE_NUDGE: &str =
    "The user chose to continue after repeated tool calls or errors. Do not repeat the same failing call — try a meaningfully different approach, or explain clearly what is blocking you.";

/// Why a turn stopped whose answer the output limit cut off.
pub const CUT_OFF_STOP: &str = "length";

/// Steps a "continue" on a stuck turn adds when the turn has no limit of its own
/// (the window offers the same, `routeCoreCheckpoint`).
const DEFAULT_STEP_INCREMENT: u32 = 10;

/// How often a turn asks again after a reply with nothing in it.
const MAX_EMPTY_REPLY_RETRIES: u32 = 1;

const EMPTY_REPLY_NUDGE: &str =
    "Your last reply was empty. Carry on with the task: call the next tool, or write your answer.";

/// How often a Code turn asks again after a reply with only reasoning in it.
/// Counted over the whole turn, so a model that is done and only thinks can't
/// keep it going.
const MAX_REASONING_ONLY_RETRIES: u32 = 2;

/// Leaves the model both ways out: a turn whose work is done answers here.
const REASONING_ONLY_NUDGE: &str = "Your last reply had only thinking in it, so no tool ran and nothing was written. If the task is not finished, call the next tool now. If it is finished, write your answer.";

/// What a turn ends with when the model gave it nothing to show.
const EMPTY_ANSWER_ERROR: &str =
    "The model sent back an empty reply, so the turn stopped. Send \"continue\" to carry on.";

/// How often a turn asks again after a reply that ran out of room while it
/// was still thinking.
const MAX_THINKING_CUTOFF_RETRIES: u32 = 2;

/// Some models draft a whole program in their reasoning and hit the output
/// limit before they call a tool. More room only makes them think longer.
const THINKING_CUTOFF_NUDGE: &str = "Your last reply ran out of room while you were still thinking, so no tool ran and nothing was written. Do not draft code or long text in your thinking. Act now: call the next tool. Write a large file in several smaller writes.";

/// What a turn ends with when every reply ran out of room while thinking.
const THINKING_CUTOFF_ERROR: &str = "The model used up its reply thinking and never wrote anything, so the turn stopped. Send \"continue\" to carry on.";

/// What a turn asks after a reply that ran out of room in its answer.
const CUT_ANSWER_PROMPT: &str = "Your reply was cut off at the output limit. Continue it exactly where it stopped. Do not repeat anything or comment on the cut.";

fn is_blank(text: Option<&str>) -> bool {
    text.is_none_or(|t| t.trim().is_empty())
}

/// Shared runtime services required by [`run_agent_loop`] and [`super::ephemeral::run_ephemeral_turn`].
pub struct AgentRuntime<'a> {
    pub client: &'a InferenceClient,
    pub queue: &'a InferenceQueue,
    pub bus: &'a EventBus,
    pub redactor: &'a SecretRedactor,
    pub registry: &'a ToolRegistry,
    pub calibrations: &'a TokenCalibrationMap,
    pub screen: Arc<dyn ScreenCaptureService>,
    pub db: Option<Arc<InstanceDb>>,
    /// The turn's user's tables.
    pub user_db: Option<crate::db::UserDb>,
    /// The turn's user's folders.
    pub user_paths: Option<crate::scope::UserPaths>,
}

/// The tools the turn's external delegate hosts for it, less any the turn
/// may not use.
fn hosted_tools(
    config: &AgentTurnConfig,
    registry: &ToolRegistry,
    external: Option<&Arc<dyn ExternalToolDelegate>>,
) -> Vec<ToolDefinition> {
    external
        .map(|ext| ext.hosted_definitions())
        .unwrap_or_default()
        .into_iter()
        .filter(|d| {
            config.is_tool_permitted(&d.function.name) && !registry.runs_in_core(&d.function.name)
        })
        .collect()
}

/// An external delegate with nothing hosted: what a turn held to an allowlist
/// (a guest's) gets. Its tools are the registry's own, so a name on its list
/// must never reach a tool the Desktop window hosts under that name.
struct WithoutHostedTools(Arc<dyn ExternalToolDelegate>);

#[async_trait::async_trait]
impl ExternalToolDelegate for WithoutHostedTools {
    fn supports(&self, tool_name: &str) -> bool {
        !self.0.hosts(tool_name) && self.0.supports(tool_name)
    }

    async fn execute(
        &self,
        session_id: &str,
        tool_name: &str,
        args: serde_json::Value,
        cancel: CancellationToken,
    ) -> Result<crate::tools::ToolOutput, String> {
        self.0.execute(session_id, tool_name, args, cancel).await
    }
}

/// The delegate a turn's tools see: `external`, without its hosted tools when
/// the turn is held to an allowlist.
fn turn_external(
    config: &AgentTurnConfig,
    external: Option<Arc<dyn ExternalToolDelegate>>,
) -> Option<Arc<dyn ExternalToolDelegate>> {
    let external = external?;
    if config.tool_allowlist.is_none() || config.allowlist_keeps_hosted {
        return Some(external);
    }
    Some(Arc::new(WithoutHostedTools(external)))
}

/// `defs` with the turn's hosted tools: each replaces a tool of the same name,
/// since that call runs in the WebView and its schema is the one to show.
fn with_hosted_tools(
    mut defs: Vec<ToolDefinition>,
    hosted: Vec<ToolDefinition>,
) -> Vec<ToolDefinition> {
    if hosted.is_empty() {
        return defs;
    }
    let names: HashSet<&str> = hosted.iter().map(|d| d.function.name.as_str()).collect();
    defs.retain(|d| !names.contains(d.function.name.as_str()));
    defs.extend(hosted);
    defs
}

/// Whether the turn holds its MCP servers back as families until loaded:
/// one that defers, and isn't held to an allowlist (which can't load any).
fn holds_back_mcp(config: &AgentTurnConfig, policy: &ToolPolicy) -> bool {
    config.tool_allowlist.is_none() && policy.defers()
}

/// `defs` less the MCP tools of servers whose family isn't loaded. A tool
/// whose server the bridge doesn't know stays.
fn without_unloaded_mcp(
    defs: Vec<ToolDefinition>,
    registry: &ToolRegistry,
    loaded_families: &HashSet<String>,
) -> Vec<ToolDefinition> {
    let Some(bridge) = registry.mcp_bridge() else {
        return defs;
    };
    let families = connected_families(bridge.as_ref());
    defs.into_iter()
        .filter(|d| {
            family_of(&families, &d.function.name).is_none_or(|f| loaded_families.contains(&f))
        })
        .collect()
}

/// The tools a turn's first model call offers, for measuring its prompt.
pub(crate) fn tools_at_start(
    config: &AgentTurnConfig,
    registry: &ToolRegistry,
    external: Option<Arc<dyn ExternalToolDelegate>>,
    lean: bool,
) -> Vec<ToolDefinition> {
    let external = turn_external(config, external);
    build_offered_tools(config, registry, &HashSet::new(), external.as_ref(), lean)
}

fn build_offered_tools(
    config: &AgentTurnConfig,
    registry: &ToolRegistry,
    loaded_families: &HashSet<String>,
    external: Option<&Arc<dyn ExternalToolDelegate>>,
    lean: bool,
) -> Vec<ToolDefinition> {
    let hosted = hosted_tools(config, registry, external);
    if let Some(explicit) = &config.override_tools {
        let explicit = explicit
            .iter()
            .filter(|d| config.is_registry_tool_permitted(&d.function.name))
            .cloned()
            .collect();
        return with_hosted_tools(explicit, hosted);
    }
    let policy = ToolPolicy {
        tier: config.descriptor.capability_tier,
        profile: config.profile,
        allowlist: config.tool_allowlist.clone(),
        loaded_families: loaded_families.clone(),
        external_available: external.is_some() && config.tool_allowlist.is_none(),
        defer: config.defer_tools,
    };
    let defs: Vec<ToolDefinition> = registry
        .offered_definitions(&policy)
        .into_iter()
        .filter(|d| config.is_registry_tool_permitted(&d.function.name))
        .collect();
    let defs = with_hosted_tools(defs, hosted);
    let mcp_held = holds_back_mcp(config, &policy);
    let mut defs = if mcp_held {
        without_unloaded_mcp(defs, registry, loaded_families)
    } else {
        defs
    };
    if config.tool_allowlist.is_none()
        && policy.defers()
        && (!registry.deferred_families().is_empty() || mcp_held)
    {
        defs.push(load_tools_definition());
        defs.push(use_tool_definition());
    }
    // Lean mode keeps the tool list short: its stubs say to run the tool again.
    if !lean && (config.tool_allowlist.is_none() || config.is_tool_permitted(RECALL_TOOL)) {
        defs.push(recall_result_definition());
    }
    defs
}

/// Add the user's own words to the turn: what they sent while it ran, or
/// said when it stopped to ask. Marked as theirs in the turn's transcript.
fn push_user_words(config: &AgentTurnConfig, messages: &mut Vec<ChatMessage>, words: ChatMessage) {
    if let Some(keep) = &config.on_user_words {
        keep.taken(&words.content);
    }
    if let Some(transcript) = &config.transcript {
        transcript.record(messages);
    }
    messages.push(words);
    if let Some(transcript) = &config.transcript {
        transcript.record_from_user(messages);
    }
}

/// The user's words and pictures at a pause, or None when they sent neither.
fn pause_words(steering: Option<String>, images: &[String]) -> Option<ChatMessage> {
    let text = steering
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_default();
    (!text.is_empty() || !images.is_empty())
        .then(|| ChatMessage::user(MessageContent::from_user_input(text, images)))
}

/// A cut-off reply's next part, as it joins the parts before it: without
/// reasoning of its own.
fn next_part(text: String) -> String {
    if text.to_ascii_lowercase().contains("<think>") {
        strip_think_blocks(&text).trim_start().to_string()
    } else {
        text
    }
}

/// Make the parts of a cut-off answer one message again: `messages` ends with
/// each part but the last and the prompt for the next. Parts the user's own
/// words came after stay as they are.
fn join_answer(config: &AgentTurnConfig, messages: &mut Vec<ChatMessage>, parts: &[String]) {
    let mut first = parts.len() - 1;
    while first > 0 {
        let is_part = messages.len() >= 2
            && messages[messages.len() - 1].text() == CUT_ANSWER_PROMPT
            && messages[messages.len() - 2].role == "assistant";
        if !is_part {
            break;
        }
        if let Some(transcript) = &config.transcript {
            transcript.record(messages);
            transcript.take_back(2);
        }
        messages.truncate(messages.len() - 2);
        first -= 1;
    }
    messages.push(ChatMessage::assistant(answer_text(
        &parts[first..].concat(),
    )));
}

fn offers_recall(tools: &[ToolDefinition]) -> bool {
    tools.iter().any(|t| t.function.name == RECALL_TOOL)
}

/// How many tokens this round's recalls may add before the context fit would
/// trim again, by the plain estimate. None with no known window.
fn recall_room(
    config: &AgentTurnConfig,
    messages: &[ChatMessage],
    tools: &[ToolDefinition],
    response: &ModelResponse,
    calibration: f64,
) -> Option<usize> {
    let context_size = config.descriptor.context_size as usize;
    if context_size == 0 {
        return None;
    }
    let budget = context_size.saturating_sub(
        config
            .response_room
            .reserve(context_size, config.max_response_tokens as usize),
    );
    let calls: usize = response
        .tool_calls
        .iter()
        .map(|c| estimate_tokens(&c.function.arguments) + estimate_tokens(&c.function.name))
        .sum();
    let prompt = estimate_messages_tokens(messages, Some(tools))
        + estimate_tokens(response.content.as_deref().unwrap_or_default())
        + calls;
    Some(((budget as f64 / calibration.max(1.0)) as usize).saturating_sub(prompt))
}

/// A reply as it is saved and shown: without the blank lines a model often
/// leaves at its start after its reasoning, and the trailing whitespace.
fn answer_text(reply: &str) -> String {
    reply
        .trim_start_matches(['\n', '\r'])
        .trim_end()
        .to_string()
}

/// Execute a full multi-round agent turn in pure Rust.
///
/// Every caller passes an explicit per-turn `interaction: Arc<dyn InteractionDelegate>`
/// so concurrent Desktop turns, unattended jobs, and Owner/Guest web turns never
/// hijack one another's prompts or approvals.
pub async fn run_agent_loop(
    config: AgentTurnConfig,
    mut messages: Vec<ChatMessage>,
    runtime: &AgentRuntime<'_>,
    interaction: Arc<dyn InteractionDelegate>,
    external: Option<Arc<dyn ExternalToolDelegate>>,
    cancel: CancellationToken,
) -> Result<AgentTurnResult, InferenceError> {
    let external = turn_external(&config, external);
    // The turn's own messages start after everything it was given.
    if let Some(transcript) = &config.transcript {
        transcript.mark_seen(&messages);
    }
    let record = |messages: &[ChatMessage]| {
        if let Some(transcript) = &config.transcript {
            transcript.record(messages);
        }
    };
    let asked = messages.iter().rev().find(|m| m.role == "user");
    let user_images = asked.map(|m| m.content.image_urls()).unwrap_or_default();
    let asked_text = asked.map(|m| m.content.text());
    let user_audio = crate::agent::types::latest_user_audio(&messages);

    // Tells every client the turn is over without an answer, and why.
    let failed = |err: InferenceError| {
        runtime.bus.publish(CoreEvent::TurnError {
            session_id: config.session_id.clone(),
            turn_id: config.turn_id.clone(),
            message: runtime.redactor.redact(&err.to_string()),
            cancelled: err.is_cancelled(),
        });
        err
    };

    let mut nudges = NudgeState::new();
    let mut stuckness = StucknessState::new();
    let mut archive = RecallArchive::new();
    let mut loaded_families = HashSet::new();
    let mut skill_gate = SkillGate::new();

    let mut iterations: u32 = 0;
    let mut tool_calls_executed: u32 = 0;
    let mut last_usage = None;
    let mut final_answer = String::new();
    let mut stop_reason: Option<String> = None;
    let mut tool_steps = Vec::new();
    // `end_turn_when` ended the turn: no forced final tool, no wrap-up.
    let mut ended_by_caller = false;
    // The last reply ran out of room with only reasoning in it.
    let mut thinking_cut_off = false;
    // The answer so far, when the output limit cuts it: a part per reply.
    let mut answer_parts: Vec<String> = Vec::new();
    // The next reply goes on with a cut answer, in the same round for a view.
    let mut continues_answer = false;
    let lean = runtime
        .db
        .as_deref()
        .is_some_and(crate::agent::deferred::lean_mode);

    let exec_ctx = ToolExecContext {
        descriptor: Some(config.descriptor.clone()),
        user_images,
        user_audio,
        session_id: config.session_id.clone(),
        turn_id: config.turn_id.clone(),
        profile: config.profile,
        pty_session: config.pty_session,
        deep_research: config.deep_research,
        read_only: config.read_only,
        workdir: config.workdir.clone(),
        db: runtime.db.clone(),
        user_db: runtime.user_db.clone(),
        user_paths: runtime.user_paths.clone(),
        bus: runtime.bus.clone(),
        redactor: runtime.redactor.clone(),
        screen: runtime.screen.clone(),
        interaction,
        external: external.clone(),
        cancel: cancel.clone(),
    };

    let deps = ModelCallDeps {
        client: runtime.client,
        queue: runtime.queue,
        bus: runtime.bus,
        redactor: runtime.redactor,
        calibrations: runtime.calibrations,
        asked: asked_text,
    };

    let calibration = || {
        let key = config.descriptor.calibration_key.as_deref();
        runtime.calibrations.get(key.unwrap_or(""))
    };

    // With no limit the loop runs until the model answers (or gets stuck);
    // `initial_budget` is then only the step a "continue" adds.
    let initial_budget = config
        .max_iterations
        .unwrap_or(DEFAULT_STEP_INCREMENT)
        .max(1);
    let mut max_iters: Option<u32> = config.max_iterations.map(|n| n.max(1));
    // What the calls so far cost, as the server reported it.
    let mut spent_usd: Option<f64> = None;
    let mut spent_tokens = 0_u64;
    while max_iters.is_none_or(|limit| iterations < limit) {
        if config
            .max_cost_usd
            .is_some_and(|max| spent_usd.unwrap_or(0.0) >= max)
        {
            stop_reason = Some("cost_cap".into());
            break;
        }
        if cancel.is_cancelled() {
            return Err(failed(InferenceError::Cancelled {
                message: "Turn cancelled".into(),
            }));
        }

        iterations += 1;
        thinking_cut_off = false;
        if !std::mem::take(&mut continues_answer) {
            runtime.bus.publish(CoreEvent::ToolRoundStart {
                session_id: config.session_id.clone(),
                turn_id: config.turn_id.clone(),
                round: iterations,
            });
        }

        let steered = config.steering.drain_all();
        let taken: Vec<String> = steered.iter().map(stored_content).collect();
        for words in steered {
            push_user_words(&config, &mut messages, ChatMessage::user(words));
        }
        // Once they are kept, so whoever is told can read them back.
        if !taken.is_empty() {
            runtime.bus.publish(CoreEvent::SteeringTaken {
                session_id: config.session_id.clone(),
                turn_id: config.turn_id.clone(),
                count: taken.len() as u32,
                messages: Some(taken),
            });
        }

        let offered_tools = build_offered_tools(
            &config,
            runtime.registry,
            &loaded_families,
            external.as_ref(),
            lean,
        );
        let can_recall = offers_recall(&offered_tools);
        let opts = ModelCallOptions {
            tools: if offered_tools.is_empty() {
                None
            } else {
                Some(&offered_tools)
            },
            tool_choice: None,
            max_tokens: config.max_response_tokens,
            emit_deltas: true,
            provisional: false,
        };

        let response = match call_model_with_overflow_retry(
            &config,
            &mut messages,
            &opts,
            &deps,
            can_recall.then_some(&mut archive),
            cancel.clone(),
        )
        .await
        {
            Ok(r) => r,
            Err(e) => return Err(failed(e)),
        };

        if let Some(u) = response.usage.clone() {
            add_spend(&mut spent_usd, &mut spent_tokens, &u);
            last_usage = Some(u);
        }

        // The user talked over the answer: what is written is the turn's answer.
        // Their words stay in the queue, as those that come too late do.
        if response.finish_reason == INTERRUPTED {
            let text = response.content.clone().unwrap_or_default();
            answer_parts.push(if answer_parts.is_empty() {
                text
            } else {
                next_part(text)
            });
            break;
        }

        match resolve_tool_calls(&response, Some(&offered_tools)) {
            ToolCallResolution::Calls(calls) => {
                nudges.consume_narrate_recovery();
                nudges.malformed_tool_call_retries = 0;
                // Those words led to a call: not the answer after all.
                answer_parts.clear();
                archive.start_round(recall_room(
                    &config,
                    &messages,
                    &offered_tools,
                    &response,
                    calibration(),
                ));

                let mut batch_state = ToolBatchState {
                    messages: &mut messages,
                    nudges: &mut nudges,
                    stuckness: &mut stuckness,
                    archive: &mut archive,
                    loaded_families: &mut loaded_families,
                    skill_gate: &mut skill_gate,
                    tool_steps: &mut tool_steps,
                };
                let count = execute_tool_batch(
                    &config,
                    response.content.clone(),
                    &calls,
                    runtime.registry,
                    &exec_ctx,
                    &mut batch_state,
                )
                .await;
                tool_calls_executed += count;
                // So a caller watching the turn has each batch as it ends.
                record(&messages);

                if force_final_tool_already_called(&config, &messages) {
                    break;
                }
                if let Some(end) = &config.end_turn_when {
                    if end.ends_after(&calls).await {
                        ended_by_caller = true;
                        break;
                    }
                }

                if let Some(stuck) = stuckness.stuck_event().cloned() {
                    let reason_str = match stuck.reason {
                        crate::agent::stuckness::StuckReason::RepeatedTool => "repeated_tool",
                        crate::agent::stuckness::StuckReason::PingPong => "ping_pong",
                        crate::agent::stuckness::StuckReason::ErrorStreak => "error_streak",
                    };
                    let decision = exec_ctx
                        .interaction
                        .request_checkpoint(
                            CheckpointRequest {
                                session_id: config.session_id.clone(),
                                turn_id: config.turn_id.clone(),
                                kind: "stuck".into(),
                                steps_taken: iterations,
                                step_budget: max_iters,
                                step_increment: Some(initial_budget),
                                reason: Some(reason_str.into()),
                                detail: Some(stuck.detail.clone()),
                            },
                            cancel.clone(),
                        )
                        .await
                        .unwrap_or(CheckpointDecision::WrapUp);
                    match decision {
                        CheckpointDecision::WrapUp => {
                            stop_reason = Some(format!("stuck: {}", stuck.detail));
                            break;
                        }
                        CheckpointDecision::Unlimited { steering, images } => {
                            stuckness.reset_after_continue();
                            max_iters = None;
                            if let Some(words) = pause_words(steering, &images) {
                                push_user_words(&config, &mut messages, words);
                            } else {
                                messages.push(ChatMessage::user(STUCK_CONTINUE_NUDGE));
                            }
                            continue;
                        }
                        CheckpointDecision::Continue {
                            extra_steps,
                            steering,
                            images,
                        } => {
                            stuckness.reset_after_continue();
                            if let Some(cur) = max_iters {
                                if extra_steps.is_some() || iterations >= cur {
                                    max_iters =
                                        Some(cur + extra_steps.unwrap_or(initial_budget).max(1));
                                }
                            }
                            if let Some(words) = pause_words(steering, &images) {
                                push_user_words(&config, &mut messages, words);
                            } else {
                                messages.push(ChatMessage::user(STUCK_CONTINUE_NUDGE));
                            }
                            continue;
                        }
                    }
                }
                if let Some(limit) = max_iters {
                    if iterations >= limit {
                        let decision = exec_ctx
                            .interaction
                            .request_checkpoint(
                                CheckpointRequest {
                                    session_id: config.session_id.clone(),
                                    turn_id: config.turn_id.clone(),
                                    kind: "step_limit".into(),
                                    steps_taken: iterations,
                                    step_budget: Some(limit),
                                    step_increment: Some(initial_budget),
                                    reason: None,
                                    detail: None,
                                },
                                cancel.clone(),
                            )
                            .await
                            .unwrap_or(CheckpointDecision::WrapUp);
                        match decision {
                            CheckpointDecision::WrapUp => {}
                            CheckpointDecision::Unlimited { steering, images } => {
                                max_iters = None;
                                if let Some(words) = pause_words(steering, &images) {
                                    push_user_words(&config, &mut messages, words);
                                }
                            }
                            CheckpointDecision::Continue {
                                extra_steps,
                                steering,
                                images,
                            } => {
                                max_iters =
                                    Some(limit + extra_steps.unwrap_or(initial_budget).max(1));
                                if let Some(words) = pause_words(steering, &images) {
                                    push_user_words(&config, &mut messages, words);
                                }
                            }
                        }
                    }
                }
                continue;
            }
            ToolCallResolution::Rejected(reason) => {
                answer_parts.clear();
                if try_recover_rejected_tool_call(
                    &reason,
                    &mut messages,
                    &mut nudges,
                    runtime.bus,
                    &config.session_id,
                    &config.turn_id,
                ) {
                    continue;
                }
                stop_reason = Some(format!("tool_call_rejected: {reason}"));
                break;
            }
            ToolCallResolution::None => {
                if try_narrate_recovery(
                    &mut messages,
                    &mut nudges,
                    runtime.bus,
                    &config.session_id,
                    &config.turn_id,
                ) {
                    continue;
                }

                let mut text = response.content.clone().unwrap_or_default();
                let cut = response.finish_reason == "length";
                if has_non_thinking_content(Some(&text)) {
                    if !answer_parts.is_empty() {
                        text = next_part(text);
                    }
                    if cut
                        && config.force_final_tool.is_none()
                        && nudges.mid_answer_length_continues < MAX_MID_ANSWER_LENGTH_CONTINUES
                        && max_iters.is_none_or(|limit| iterations < limit)
                    {
                        nudges.mid_answer_length_continues += 1;
                        continues_answer = true;
                        messages.push(ChatMessage::assistant(text.clone()));
                        messages.push(ChatMessage::user(CUT_ANSWER_PROMPT));
                        answer_parts.push(text);
                        runtime.bus.publish(CoreEvent::Nudge {
                            session_id: config.session_id.clone(),
                            turn_id: config.turn_id.clone(),
                            reason: "answer_cut_off".into(),
                        });
                        continue;
                    }
                    let whole = format!("{}{text}", answer_parts.concat());
                    if maybe_nudge_before_final_answer(
                        &config,
                        &whole,
                        &mut messages,
                        &mut nudges,
                        runtime.bus,
                    ) {
                        answer_parts.clear();
                        continue;
                    }
                    answer_parts.push(text);
                    if cut && config.force_final_tool.is_none() {
                        stop_reason = Some(CUT_OFF_STOP.into());
                    }
                    break;
                }
                // Asked to go on with a cut answer, it had no more to say.
                if !answer_parts.is_empty() {
                    if cut {
                        stop_reason = Some(CUT_OFF_STOP.into());
                    }
                    answer_parts.push(String::new());
                    break;
                }

                // Cut off at the output limit with nothing written: the model was
                // still thinking, whether or not it showed any of it (Claude
                // sends a thinking block's summary only when the block ends, so
                // one cut off arrives blank). Synthesis has no tools, so it would only think
                // again until the limit; ask it to act instead.
                if response.finish_reason == "length" {
                    thinking_cut_off = true;
                    if nudges.thinking_cutoff_retries < MAX_THINKING_CUTOFF_RETRIES {
                        nudges.thinking_cutoff_retries += 1;
                        log::warn!(
                            "[agent] reply ran out of room while thinking in round {iterations} ({} completion tokens); asking it to act",
                            response.usage.as_ref().map_or(0, |u| u.completion_tokens)
                        );
                        messages.push(ChatMessage::user(THINKING_CUTOFF_NUDGE));
                        runtime.bus.publish(CoreEvent::Nudge {
                            session_id: config.session_id.clone(),
                            turn_id: config.turn_id.clone(),
                            reason: "thinking_cutoff".into(),
                        });
                        continue;
                    }
                }

                // Only reasoning, in a Code turn. Its work is what its tools do,
                // and a model that planned and then stopped has done none of it,
                // so ask it to go on while the turn has a round left for it.
                let only_reasoned = response.finish_reason != "length"
                    && (!is_blank(response.reasoning.as_deref()) || !is_blank(Some(&text)));
                let round_left = max_iters.is_none_or(|limit| iterations < limit)
                    && config
                        .max_cost_usd
                        .is_none_or(|max| spent_usd.unwrap_or(0.0) < max);
                if only_reasoned
                    && config.profile == ToolModeProfile::Code
                    && !offered_tools.is_empty()
                {
                    if round_left && nudges.reasoning_only_retries < MAX_REASONING_ONLY_RETRIES {
                        nudges.reasoning_only_retries += 1;
                        log::warn!(
                            "[agent] only reasoning in round {iterations} (finish_reason {}, {} completion tokens); asking it to go on",
                            response.finish_reason,
                            response.usage.as_ref().map_or(0, |u| u.completion_tokens)
                        );
                        messages.push(ChatMessage::user(REASONING_ONLY_NUDGE));
                        runtime.bus.publish(CoreEvent::Nudge {
                            session_id: config.session_id.clone(),
                            turn_id: config.turn_id.clone(),
                            reason: "reasoning_only".into(),
                        });
                        continue;
                    }
                    break;
                }

                // Nothing at all: no words, no reasoning, no call. A model that
                // fumbles a step (a large batch of pictures, say) does this; it
                // is not an answer, so ask once more before giving up.
                if response.finish_reason != "length"
                    && is_blank(response.reasoning.as_deref())
                    && nudges.empty_reply_retries < MAX_EMPTY_REPLY_RETRIES
                {
                    nudges.empty_reply_retries += 1;
                    log::warn!(
                        "[agent] empty reply in round {iterations} (finish_reason {}, {} completion tokens); asking again",
                        response.finish_reason,
                        response.usage.as_ref().map_or(0, |u| u.completion_tokens)
                    );
                    messages.push(ChatMessage::user(EMPTY_REPLY_NUDGE));
                    runtime.bus.publish(CoreEvent::Nudge {
                        session_id: config.session_id.clone(),
                        turn_id: config.turn_id.clone(),
                        reason: "empty_reply".into(),
                    });
                    continue;
                }

                // Reasoning only, with nothing to show (in a Code turn, after it
                // was asked to go on): fall through to synthesis, which writes the
                // answer. That is how a turn ends, not a stop: the window would
                // show "stopped early" under a finished answer.
                break;
            }
        }
    }

    if !answer_parts.is_empty() {
        final_answer = answer_text(&runtime.redactor.redact(&answer_parts.concat()));
        join_answer(&config, &mut messages, &answer_parts);
    }

    // If `force_final_tool` is configured and wasn't called yet, force it now (preserving `tools`).
    if ended_by_caller {
        // The caller decided the turn is done; its words are in `messages`.
    } else if let Some(target_tool) = config.force_final_tool.as_deref() {
        if !force_final_tool_already_called(&config, &messages) {
            let offered_tools = build_offered_tools(
                &config,
                runtime.registry,
                &loaded_families,
                external.as_ref(),
                lean,
            );
            if let Ok(Some((call, _wire))) = request_forced_final_tool(
                &config,
                target_tool,
                &offered_tools,
                &mut messages,
                &deps,
                offers_recall(&offered_tools).then_some(&mut archive),
                cancel.clone(),
            )
            .await
            {
                let mut batch_state = ToolBatchState {
                    messages: &mut messages,
                    nudges: &mut nudges,
                    stuckness: &mut stuckness,
                    archive: &mut archive,
                    loaded_families: &mut loaded_families,
                    skill_gate: &mut skill_gate,
                    tool_steps: &mut tool_steps,
                };
                tool_calls_executed += execute_tool_batch(
                    &config,
                    None,
                    &[call],
                    runtime.registry,
                    &exec_ctx,
                    &mut batch_state,
                )
                .await;
            }
        }
    } else if final_answer.is_empty() {
        // Reached max iterations or stuckness without a final answer: run tool-less synthesis.
        if stop_reason.is_none() && max_iters.is_some_and(|limit| iterations >= limit) {
            stop_reason = Some("max_iterations".into());
        }
        let synthesis = stream_final_synthesis(
            &config,
            &mut messages,
            &deps,
            (!lean).then_some(&mut archive),
            cancel,
            stop_reason.as_deref(),
        )
        .await;
        // A view waits for the turn's end; a failed synthesis is that end.
        let (synthesized, usage, cut) = match synthesis {
            Ok(done) => done,
            Err(e) => return Err(failed(e)),
        };
        if let Some(u) = &usage {
            add_spend(&mut spent_usd, &mut spent_tokens, u);
        }
        if usage.is_some() {
            last_usage = usage;
        }
        if !has_non_thinking_content(Some(&synthesized)) {
            // An empty answer is not an ending the window can show: it would
            // read as a turn that finished with nothing to say.
            log::warn!(
                "[agent] final synthesis came back empty after {iterations} rounds ({} completion tokens)",
                last_usage.as_ref().map_or(0, |u| u.completion_tokens)
            );
            let message = if thinking_cut_off {
                THINKING_CUTOFF_ERROR
            } else {
                EMPTY_ANSWER_ERROR
            };
            return Err(failed(InferenceError::InvalidResponse {
                message: message.into(),
            }));
        }
        if cut && stop_reason.is_none() {
            stop_reason = Some(CUT_OFF_STOP.into());
        }
        final_answer = answer_text(&runtime.redactor.redact(&synthesized));
        messages.push(ChatMessage::assistant(final_answer.clone()));
    }

    record(&messages);
    runtime.bus.publish(CoreEvent::TurnComplete {
        session_id: config.session_id.clone(),
        turn_id: config.turn_id.clone(),
        stop_reason: stop_reason.clone(),
    });

    Ok(AgentTurnResult {
        final_answer,
        messages,
        iterations,
        tool_calls_executed,
        stop_reason,
        last_usage,
        tool_steps,
        spent_usd,
        spent_tokens,
    })
}

/// Count one call's tokens, and its cost where the server reported one.
fn add_spend(usd: &mut Option<f64>, tokens: &mut u64, usage: &crate::inference::StreamUsage) {
    *tokens += u64::from(usage.total_tokens);
    if let Some(cost) = usage.cost.filter(|c| c.is_finite() && *c >= 0.0) {
        *usd = Some(usd.unwrap_or(0.0) + cost);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inference::{BackendDescriptor, BackendKind, ModelCapabilityTier, ReasoningMode};
    use crate::tools::mcp::{McpRound, McpToolBridge, McpToolInfo};
    use serde_json::{json, Map, Value};

    /// One connected server, "Notion" (id `n`), with two tools. With rules
    /// for them, core runs them all.
    #[derive(Default)]
    struct Notion {
        rules: bool,
    }

    #[async_trait::async_trait]
    impl McpToolBridge for Notion {
        fn list_tools_sync(&self) -> Vec<ToolDefinition> {
            ["mcp__n__search", "mcp__n__fetch"]
                .map(|n| ToolDefinition::function(n, "the bridge's", json!({})))
                .to_vec()
        }
        fn tool_info(&self, name: &str) -> Option<McpToolInfo> {
            Some(McpToolInfo {
                server_id: "n".into(),
                server_label: "Notion".into(),
                tool_name: name.rsplit("__").next()?.into(),
                title: None,
                description: None,
                read_only: true,
                input_schema: json!({}),
                policy: Default::default(),
            })
        }
        fn runs_in_core(&self, _: &str) -> bool {
            self.rules
        }
        async fn call_round(
            &self,
            _: &str,
            _: &str,
            _: Value,
            _: Option<Map<String, Value>>,
            _: Option<String>,
            _: bool,
        ) -> Result<McpRound, String> {
            Err("called here".into())
        }
    }

    /// A window that hosts Notion's search, with its own schema.
    struct Window;

    #[async_trait::async_trait]
    impl ExternalToolDelegate for Window {
        fn supports(&self, name: &str) -> bool {
            self.hosts(name)
        }
        fn hosted_definitions(&self) -> Vec<ToolDefinition> {
            vec![ToolDefinition::function(
                "mcp__n__search",
                "the window's",
                json!({}),
            )]
        }
        async fn execute(
            &self,
            _: &str,
            _: &str,
            _: Value,
            _: CancellationToken,
        ) -> Result<crate::tools::ToolOutput, String> {
            Err("not called".into())
        }
    }

    fn config(defer: bool) -> AgentTurnConfig {
        let mut cfg = AgentTurnConfig::new(
            "s",
            "t",
            BackendDescriptor {
                kind: BackendKind::Remote,
                capability_tier: ModelCapabilityTier::Medium,
                base_url: "http://x".into(),
                api_key: None,
                api_key_error: None,
                model_id: "m".into(),
                calibration_key: None,
                context_size: 32_768,
                vision: false,
                qwen_tuning: false,
                sampling_family: None,
                discovered_sampling: None,
                reasoning_mode: ReasoningMode::None,
                reasoning_supported: false,
                reasoning_effort: None,
                allow_parallel: false,
                parallel_slots: None,
                model_reasoning: Default::default(),
                lane_model: None,
            },
        );
        cfg.defer_tools = Some(defer);
        cfg
    }

    fn mcp_offered(cfg: &AgentTurnConfig, loaded: &[&str]) -> Vec<(String, String)> {
        let registry = ToolRegistry::new();
        registry.set_mcp_bridge(Arc::new(Notion::default()));
        let window: Arc<dyn ExternalToolDelegate> = Arc::new(Window);
        let loaded = loaded.iter().map(|f| f.to_string()).collect();
        let mut out: Vec<(String, String)> =
            build_offered_tools(cfg, &registry, &loaded, Some(&window), false)
                .into_iter()
                .filter(|d| d.function.name.starts_with("mcp__"))
                .map(|d| (d.function.name, d.function.description))
                .collect();
        out.sort();
        out
    }

    #[test]
    fn a_deferring_turn_sends_a_servers_tools_only_once_its_family_is_loaded() {
        let held = config(true);
        assert!(mcp_offered(&held, &[]).is_empty());
        let loaded = mcp_offered(&held, &["mcp-notion"]);
        assert_eq!(
            loaded,
            [
                ("mcp__n__fetch".into(), "the bridge's".into()),
                ("mcp__n__search".into(), "the window's".into())
            ]
        );
        // A turn that doesn't defer sends them, the window's own included.
        assert_eq!(mcp_offered(&config(false), &[]), loaded);
        // Nor does a turn held to an allowlist, which couldn't load them.
        let mut guest = config(true);
        guest.tool_allowlist = Some(["mcp__n__fetch".to_string()].into());
        assert_eq!(
            mcp_offered(&guest, &[]),
            [("mcp__n__fetch".into(), "the bridge's".into())]
        );
    }

    #[test]
    fn loading_an_mcp_family_gives_the_turns_tools_with_the_windows_schema() {
        let registry = ToolRegistry::new();
        registry.set_mcp_bridge(Arc::new(Notion::default()));
        let window: Arc<dyn ExternalToolDelegate> = Arc::new(Window);
        let mut cfg = config(true);
        cfg.mcp_allowlist = Some(["mcp__n__search".to_string()].into());
        let fams = crate::agent::deferred::mcp_family_definitions(&cfg, &registry, Some(&window));
        let notion: Vec<(&str, &str)> = fams["mcp-notion"]
            .iter()
            .map(|d| (d.function.name.as_str(), d.function.description.as_str()))
            .collect();
        assert_eq!(notion, [("mcp__n__search", "the window's")]);
        assert_eq!(fams.len(), 1);
    }

    #[test]
    fn a_server_with_rules_is_never_the_windows_to_run() {
        let registry = ToolRegistry::new();
        registry.set_mcp_bridge(Arc::new(Notion { rules: true }));
        let window: Arc<dyn ExternalToolDelegate> = Arc::new(Window);
        let offered = build_offered_tools(
            &config(false),
            &registry,
            &HashSet::new(),
            Some(&window),
            false,
        );
        let mine: Vec<&str> = offered
            .iter()
            .filter(|d| d.function.name.starts_with("mcp__"))
            .map(|d| d.function.description.as_str())
            .collect();
        assert_eq!(mine, ["the bridge's", "the bridge's"]);
        let fams =
            crate::agent::deferred::mcp_family_definitions(&config(true), &registry, Some(&window));
        assert!(fams["mcp-notion"]
            .iter()
            .all(|d| d.function.description == "the bridge's"));
    }

    #[test]
    fn an_answer_is_kept_without_the_blank_lines_around_it() {
        assert_eq!(super::answer_text("\n\nREADY\n"), "READY");
        // Indentation that starts the answer is the answer's own.
        assert_eq!(super::answer_text("\r\n    code\n"), "    code");
        assert_eq!(super::answer_text(""), "");
    }
}
