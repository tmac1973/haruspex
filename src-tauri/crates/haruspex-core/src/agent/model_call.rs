//! Model invocation helper: builds OpenAI-compatible chat request bodies,
//! acquires/releases `InferenceQueue` slots, streams chunks via `InferenceClient`,
//! and publishes redacted `CoreEvent`s onto `EventBus`.

use std::collections::HashMap;

use serde_json::{json, Map, Value};
use tokio_util::sync::CancellationToken;

use crate::agent::context_budget::{fit_turn_to_budget, RecallArchive, TokenCalibrationMap};
use crate::agent::heuristics::is_code_context;
use crate::agent::parser::{has_function_style_tool_calls, has_tool_calls, strip_think_blocks};
use crate::agent::response_room::ResponseRoom;
use crate::agent::token_estimate::estimate_messages_tokens;
use crate::agent::types::{
    AgentTurnConfig, ChatMessage, ModelResponse, WireToolCall, WireToolCallFunction,
};
use crate::events::{CoreEvent, EventBus};
use crate::inference::{
    resolve_sampling_params, BackendKind, ChatRequest, InferenceClient, InferenceError,
    ReasoningMode, SamplingOptions, SamplingParams, SamplingSource, StreamChunk,
};
use crate::inference_queue::{Admission, InferenceQueue};
use crate::secrets::SecretRedactor;
use crate::tools::ToolDefinition;

/// The finish reason of an answer that ended because the user talked over it.
pub(crate) const INTERRUPTED: &str = "interrupted";

/// How many characters a call has written before its text counts as an answer:
/// less can be the line that a model writes ahead of a tool call.
const ANSWER_CHARS: usize = 400;

/// Options for a single streaming completion call.
pub struct ModelCallOptions<'a> {
    pub tools: Option<&'a [ToolDefinition]>,
    pub tool_choice: Option<Value>,
    pub max_tokens: u32,
    pub emit_deltas: bool,
    pub provisional: bool,
}

/// Dependencies shared across model calls in a turn.
pub struct ModelCallDeps<'a> {
    pub client: &'a InferenceClient,
    pub queue: &'a InferenceQueue,
    pub bus: &'a EventBus,
    pub redactor: &'a SecretRedactor,
    pub calibrations: &'a TokenCalibrationMap,
    /// The user message the turn answers, which the context fit keeps.
    pub asked: Option<String>,
}

fn build_headers(config: &AgentTurnConfig) -> HashMap<String, String> {
    let mut headers = HashMap::new();
    headers.insert("Content-Type".into(), "application/json".into());
    if let Some(key) = config.descriptor.api_key.as_deref() {
        if !key.is_empty() {
            headers.insert("Authorization".into(), format!("Bearer {key}"));
        }
    }
    headers
}

fn build_request_body(
    config: &AgentTurnConfig,
    messages: &[ChatMessage],
    opts: &ModelCallOptions<'_>,
    max_tokens: u32,
) -> Value {
    let coding = is_code_context(messages);
    let mut sampling = match &config.sampling {
        // Nothing is sent, so what the server is set up with stands.
        SamplingSource::Server => SamplingParams::default(),
        SamplingSource::Custom(params) => params.clone(),
        SamplingSource::Profile => resolve_sampling_params(
            &config.descriptor,
            SamplingOptions {
                thinking_enabled: config.thinking_enabled,
                code_context: coding,
            },
        ),
    };

    // OpenRouter speaks OpenAI's parameters; its upstream providers may refuse
    // llama.cpp's top_k and min_p, whichever source chose them.
    if config.descriptor.kind == BackendKind::Openrouter {
        sampling.top_k = None;
        sampling.min_p = None;
    }

    let mut body = Map::new();
    body.insert("model".into(), json!(config.descriptor.model_id));
    body.insert("messages".into(), json!(messages));
    body.insert("stream".into(), json!(true));
    body.insert("stream_options".into(), json!({ "include_usage": true }));
    // OpenRouter reports what each call cost when asked: a spend cap
    // (`max_cost_usd`) and the cards' totals read it.
    if config.descriptor.kind == BackendKind::Openrouter {
        body.insert("usage".into(), json!({ "include": true }));
    }
    body.insert("max_tokens".into(), json!(max_tokens));
    // An absent value is left out, never sent as null: the server's own
    // default then applies.
    if let Some(temperature) = sampling.temperature {
        body.insert("temperature".into(), json!(temperature));
    }
    if let Some(top_p) = sampling.top_p {
        body.insert("top_p".into(), json!(top_p));
    }
    if let Some(top_k) = sampling.top_k {
        body.insert("top_k".into(), json!(top_k));
    }
    if let Some(min_p) = sampling.min_p {
        body.insert("min_p".into(), json!(min_p));
    }
    if let Some(pp) = sampling.presence_penalty {
        body.insert("presence_penalty".into(), json!(pp));
    }
    if let Some(tools) = opts.tools {
        if !tools.is_empty() {
            body.insert("tools".into(), json!(tools));
        }
    }
    if let Some(tc) = &opts.tool_choice {
        body.insert("tool_choice".into(), tc.clone());
    }
    match &config.descriptor.reasoning_mode {
        ReasoningMode::TemplateKwarg { kwarg } => {
            let mut kwargs = Map::new();
            kwargs.insert(kwarg.clone(), json!(config.thinking_enabled));
            if let Some((k, effort)) = template_effort(config) {
                kwargs.insert(k.to_string(), json!(effort));
            }
            body.insert("chat_template_kwargs".into(), Value::Object(kwargs));
        }
        // No switch, but maybe effort levels (gpt-oss).
        ReasoningMode::None if config.descriptor.reasoning_supported => {
            if let Some((k, effort)) = template_effort(config) {
                body.insert("chat_template_kwargs".into(), json!({ k: effort }));
            }
        }
        ReasoningMode::None => {}
        ReasoningMode::OpenrouterEffort { effort, .. } => {
            let caps = config.descriptor.reasoning_effort.as_ref();
            let listed = |level| caps.and_then(|c| listed_effort(c, level));
            let sent = if config.thinking_enabled {
                Some(listed(&config.reasoning_effort).unwrap_or(effort))
            } else if config.descriptor.kind == BackendKind::Anthropic {
                // Claude can't stop thinking; `none` asks the adapter for the least.
                Some("none")
            } else {
                // Only where it is listed: a model that must reason refuses it.
                listed("none")
            };
            if let Some(sent) = sent {
                body.insert("reasoning".into(), json!({ "effort": sent }));
            }
        }
    }
    Value::Object(body)
}

/// The template kwarg that carries the effort level, and the level to send.
/// Mirrors `getChatTemplateKwargs` in settings/inference.ts.
///
/// With thinking on, the chosen level, when the model lists it. With it off,
/// `none` when the model lists that, since some templates stop at nothing else
/// (Hy4.1). Else a template with no switch gets its lowest level (servers list
/// the lowest first), and one with a switch gets none: its levels live inside
/// the thinking branch that the switch turns off.
fn template_effort(config: &AgentTurnConfig) -> Option<(&str, &str)> {
    let caps = config.descriptor.reasoning_effort.as_ref()?;
    let kwarg = caps.kwarg.as_deref().filter(|k| !k.is_empty())?;
    if caps.transport != "template-kwarg" {
        return None;
    }
    let level = if config.thinking_enabled {
        listed_effort(caps, &config.reasoning_effort)
    } else {
        listed_effort(caps, "none").or_else(|| {
            let no_switch = config.descriptor.reasoning_mode == ReasoningMode::None;
            caps.levels
                .first()
                .filter(|_| no_switch)
                .map(String::as_str)
        })
    };
    Some((kwarg, level?))
}

/// `effort` when the model lists it, else `None`: a level from another
/// model's vocabulary (or none at all) falls back to the model's own, as
/// `resolveEffort` does in settings/inference.ts.
fn listed_effort<'a>(caps: &crate::inference::EffortCaps, effort: &'a str) -> Option<&'a str> {
    let effort = effort.trim();
    (!effort.is_empty() && caps.levels.iter().any(|l| l == effort)).then_some(effort)
}

#[derive(Default)]
struct StreamAssembler {
    content: String,
    reasoning: String,
    tool_calls: HashMap<u32, (String, String, String)>,
    finish_reason: Option<String>,
    usage: Option<crate::inference::StreamUsage>,
    reasoning_details: Vec<Value>,
    served_by: Option<crate::inference::ServedBy>,
}

impl StreamAssembler {
    fn push(
        &mut self,
        chunk: StreamChunk,
        config: &AgentTurnConfig,
        deps: &ModelCallDeps<'_>,
        opts: &ModelCallOptions<'_>,
    ) {
        if let Some(r) = chunk.delta.reasoning_content.or(chunk.delta.reasoning) {
            if !r.is_empty() {
                let scrubbed = deps.redactor.redact(&r);
                self.reasoning.push_str(&scrubbed);
                if opts.emit_deltas {
                    deps.bus.publish(CoreEvent::ReasoningDelta {
                        session_id: config.session_id.clone(),
                        turn_id: config.turn_id.clone(),
                        delta: scrubbed,
                    });
                }
            }
        }
        if let Some(c) = chunk.delta.content {
            if !c.is_empty() {
                let scrubbed = deps.redactor.redact(&c);
                self.content.push_str(&scrubbed);
                if opts.emit_deltas {
                    deps.bus.publish(CoreEvent::TokenDelta {
                        session_id: config.session_id.clone(),
                        turn_id: config.turn_id.clone(),
                        delta: scrubbed,
                        provisional: opts.provisional,
                    });
                }
            }
        }
        if let Some(details) = chunk.delta.reasoning_details {
            self.reasoning_details.extend(details);
        }
        if let Some(tcs) = chunk.delta.tool_calls {
            for tc in tcs {
                let entry = self
                    .tool_calls
                    .entry(tc.index.unwrap_or(0))
                    .or_insert_with(|| (String::new(), String::new(), String::new()));
                if let Some(id) = tc.id {
                    entry.0 = id;
                }
                if let Some(f) = tc.function {
                    if let Some(name) = f.name {
                        entry.1.push_str(&name);
                    }
                    if let Some(args) = f.arguments {
                        entry.2.push_str(&args);
                    }
                }
            }
        }
        if let Some(fr) = chunk.finish_reason {
            self.finish_reason = Some(fr);
        }
        if let Some(u) = chunk.usage {
            deps.bus.publish(CoreEvent::UsageUpdate {
                session_id: config.session_id.clone(),
                prompt_tokens: u.prompt_tokens,
                completion_tokens: u.completion_tokens,
                total_tokens: u.total_tokens,
                cost: u.cost.filter(|c| c.is_finite()),
            });
            self.usage = Some(u);
        }
        if let Some(sb) = chunk.served_by {
            self.served_by = Some(sb);
        }
    }

    /// The call writes an answer, as far as can be told: a good length of text,
    /// and no tool call.
    fn writes_answer(&self) -> bool {
        self.tool_calls.is_empty()
            && self.content.len() >= ANSWER_CHARS
            && !has_tool_calls(&self.content)
            && !has_function_style_tool_calls(&self.content)
            && strip_think_blocks(&self.content).trim().chars().count() >= ANSWER_CHARS
    }

    fn finish(self) -> ModelResponse {
        let mut indices: Vec<u32> = self.tool_calls.keys().copied().collect();
        indices.sort();
        let tool_calls = indices
            .into_iter()
            .enumerate()
            .filter_map(|(pos, idx)| {
                let (id, name, arguments) = self.tool_calls.get(&idx)?;
                if name.is_empty() {
                    return None;
                }
                let call_id = if id.is_empty() {
                    format!("call_stream_{pos}")
                } else {
                    id.clone()
                };
                Some(WireToolCall {
                    id: call_id,
                    kind: "function".into(),
                    function: WireToolCallFunction {
                        name: name.clone(),
                        arguments: arguments.clone(),
                    },
                })
            })
            .collect();

        ModelResponse {
            content: if self.content.is_empty() {
                None
            } else {
                Some(self.content)
            },
            reasoning: if self.reasoning.is_empty() {
                None
            } else {
                Some(self.reasoning)
            },
            tool_calls,
            finish_reason: self.finish_reason.unwrap_or_else(|| "stop".into()),
            usage: self.usage,
            reasoning_details: if self.reasoning_details.is_empty() {
                None
            } else {
                Some(self.reasoning_details)
            },
            served_by: self.served_by,
        }
    }
}

/// Execute a single streaming model call with pre-send budget fitting,
/// `InferenceQueue` slot management, and 1-shot context-overflow recalibration retry.
pub async fn call_model_with_overflow_retry(
    config: &AgentTurnConfig,
    messages: &mut Vec<ChatMessage>,
    opts: &ModelCallOptions<'_>,
    deps: &ModelCallDeps<'_>,
    mut archive: Option<&mut RecallArchive>,
    cancel: CancellationToken,
) -> Result<ModelResponse, InferenceError> {
    let cal_key = config.descriptor.calibration_key.as_deref().unwrap_or("");
    let ctx_size = config.descriptor.context_size as usize;
    let lane = match config.descriptor.kind {
        BackendKind::Local => "local".to_string(),
        _ => match config.descriptor.lane_model.as_deref() {
            Some(m) if !m.is_empty() => format!("remote:{}#{m}", config.descriptor.base_url),
            _ => format!("remote:{}", config.descriptor.base_url),
        },
    };

    // The fit below rewrites `messages`, so what the turn has added goes to
    // its transcript first, and what the fit leaves counts as recorded.
    if let Some(transcript) = &config.transcript {
        transcript.record(messages);
    }
    let mark_seen = |messages: &[ChatMessage]| {
        if let Some(transcript) = &config.transcript {
            transcript.mark_seen(messages);
        }
    };

    let ceiling = opts.max_tokens as usize;
    for attempt in 0..2 {
        let reserve = config.response_room.reserve(ctx_size, ceiling);
        let budget = ctx_size.saturating_sub(reserve);
        if budget > 0 {
            let cal = deps.calibrations.get(cal_key);
            let report = fit_turn_to_budget(
                messages,
                budget,
                cal,
                opts.tools,
                archive.as_deref_mut(),
                deps.asked.as_deref(),
            );
            mark_seen(messages);
            if let Some(detail) = report.notice() {
                deps.bus.publish(CoreEvent::ContextManaged {
                    session_id: config.session_id.clone(),
                    kind: "fit".into(),
                    detail,
                });
            }
        }

        let raw_est = estimate_messages_tokens(messages, opts.tools);
        let prompt = (raw_est as f64 * deps.calibrations.get(cal_key).max(1.0)).ceil() as usize;
        let max_tokens = ResponseRoom::limit(ctx_size, prompt, ceiling, reserve) as u32;
        let url = format!(
            "{}/v1/chat/completions",
            config.descriptor.base_url.trim_end_matches('/')
        );
        let req = ChatRequest {
            url,
            headers: build_headers(config),
            body: build_request_body(config, messages, opts, max_tokens),
            model: Some(config.descriptor.model_id.clone()),
            tls_mode: None,
            max_retries: Some(2),
            wire: config.descriptor.kind.wire(),
        };

        // Acquire an InferenceQueue slot ONLY for the duration of the model HTTP call;
        // it is released immediately afterwards so tool execution never blocks slots.
        let req_id = format!(
            "core-{}-{}-{}",
            config.turn_id,
            uuid::Uuid::new_v4(),
            attempt
        );
        let rx = deps
            .queue
            .enqueue_with(
                req_id.clone(),
                json!({ "sessionId": config.session_id, "turnId": config.turn_id }),
                lane.clone(),
                config.descriptor.parallel_slots,
                "core".into(),
                Admission {
                    user: config
                        .scope
                        .as_ref()
                        .and_then(|s| s.user_id())
                        .map(str::to_string),
                    ..Default::default()
                },
            )
            .map_err(|e| InferenceError::Cancelled { message: e })?;
        // Frees the slot however this call ends, a panic or an aborted
        // task included.
        let slot = deps.queue.hold(req_id.clone());

        tokio::select! {
            _ = cancel.cancelled() => {
                deps.queue.cancel(&req_id);
                return Err(InferenceError::Cancelled { message: "Turn cancelled while queued".into() });
            }
            res = rx => {
                if res.is_err() {
                    return Err(InferenceError::Cancelled { message: "Inference queue slot dropped".into() });
                }
            }
        }

        let mut assembler = StreamAssembler::default();
        let mut interrupted = false;
        let stream = cancel.child_token();
        let stream_res = deps
            .client
            .chat_completion_stream(&req, stream.clone(), |chunk| {
                if interrupted {
                    return;
                }
                assembler.push(chunk, config, deps, opts);
                interrupted = config.steering.interrupts() && assembler.writes_answer();
                if interrupted {
                    stream.cancel();
                }
            })
            .await;

        drop(slot);

        if interrupted && !cancel.is_cancelled() {
            assembler.finish_reason = Some(INTERRUPTED.into());
            return Ok(assembler.finish());
        }

        match stream_res {
            Ok(()) => {
                let response = assembler.finish();
                config.response_room.finished(&response.finish_reason);
                if let Some(u) = &response.usage {
                    deps.calibrations
                        .record(raw_est, u.prompt_tokens as usize, cal_key);
                }
                return Ok(response);
            }
            Err(InferenceError::ContextOverflow {
                actual_tokens,
                limit_tokens,
                message,
            }) if attempt == 0 => {
                let actual = actual_tokens
                    .map(|n| n as usize)
                    .unwrap_or_else(|| (raw_est as f64 * 2.0) as usize);
                let limit = limit_tokens.map(|n| n as usize).unwrap_or(ctx_size);
                deps.calibrations
                    .record(raw_est, actual.max(limit), cal_key);
                let tighter = limit.saturating_sub(reserve).max(512);
                let _ = fit_turn_to_budget(
                    messages,
                    tighter,
                    deps.calibrations.get(cal_key),
                    opts.tools,
                    archive.as_deref_mut(),
                    deps.asked.as_deref(),
                );
                mark_seen(messages);
                deps.bus.publish(CoreEvent::Nudge {
                    session_id: config.session_id.clone(),
                    turn_id: config.turn_id.clone(),
                    reason: format!("context_overflow_retry: {}", deps.redactor.redact(&message)),
                });
                continue;
            }
            Err(e) => return Err(e),
        }
    }

    Err(InferenceError::InvalidResponse {
        message: "Exhausted context-overflow retry".into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inference::{BackendDescriptor, ModelCapabilityTier, SamplingFamily};

    fn config(kind: BackendKind, sampling: SamplingSource) -> AgentTurnConfig {
        let mut cfg = AgentTurnConfig::new(
            "s",
            "t",
            BackendDescriptor {
                kind,
                capability_tier: ModelCapabilityTier::Medium,
                base_url: "http://127.0.0.1:1".into(),
                api_key: None,
                api_key_error: None,
                model_id: "m".into(),
                calibration_key: None,
                context_size: 8192,
                vision: false,
                qwen_tuning: false,
                sampling_family: Some(SamplingFamily::Qwen35),
                discovered_sampling: None,
                reasoning_mode: ReasoningMode::None,
                reasoning_supported: false,
                reasoning_effort: None,
                allow_parallel: true,
                parallel_slots: None,
                model_reasoning: Default::default(),
                lane_model: None,
            },
        );
        cfg.sampling = sampling;
        cfg
    }

    fn body(cfg: &AgentTurnConfig) -> Value {
        let opts = ModelCallOptions {
            tools: None,
            tool_choice: None,
            max_tokens: 64,
            emit_deltas: false,
            provisional: false,
        };
        build_request_body(cfg, &[ChatMessage::user("hi")], &opts, 64)
    }

    #[test]
    fn openrouter_is_sent_no_top_k_or_min_p_from_any_source() {
        let custom = SamplingParams {
            top_k: Some(40),
            min_p: Some(0.05),
            ..SamplingParams::default()
        };
        for sampling in [SamplingSource::Profile, SamplingSource::Custom(custom)] {
            let sent = body(&config(BackendKind::Openrouter, sampling.clone()));
            assert!(sent.get("top_k").is_none(), "{sent}");
            assert!(sent.get("min_p").is_none(), "{sent}");
            let local = body(&config(BackendKind::Remote, sampling));
            assert!(local.get("top_k").is_some(), "{local}");
        }
    }

    /// Claude can't stop thinking: with thinking off it is sent `none`,
    /// which the Messages adapter makes the lowest effort.
    #[test]
    fn anthropic_is_sent_its_effort_and_none_when_thinking_is_off() {
        let mut cfg = config(BackendKind::Anthropic, SamplingSource::Profile);
        cfg.descriptor.reasoning_mode = ReasoningMode::OpenrouterEffort {
            effort: "high".into(),
            mandatory: false,
        };
        cfg.reasoning_effort = "high".into();
        cfg.thinking_enabled = true;
        assert_eq!(body(&cfg)["reasoning"], json!({ "effort": "high" }));
        cfg.thinking_enabled = false;
        assert_eq!(body(&cfg)["reasoning"], json!({ "effort": "none" }));
    }

    /// A turn at effort `high` on a server whose probe or catalog saved
    /// `levels` with the model.
    fn on_saved_levels(kind: &str, toggle: &str, levels: &[&str], mandatory: bool) -> Value {
        let url = match kind {
            "openrouter" => "https://openrouter.ai/api",
            _ => "http://localhost:3000",
        };
        let input = crate::inference::ResolveDescriptorInput {
            mode: "remote".into(),
            remote_base_url: url.into(),
            remote_model_id: "vendor/some-model".into(),
            remote_backend_kind: kind.into(),
            remote_reasoning: Some(crate::inference::RemoteReasoningCaps {
                supported: true,
                toggle: Some(toggle.into()),
                kwarg: None,
                effort_levels: levels.iter().map(|l| l.to_string()).collect(),
                default_effort: Some("medium".into()),
                mandatory,
            }),
            ..Default::default()
        };
        let d = crate::inference::resolve_backend_descriptor(&input, None);
        let mut cfg = AgentTurnConfig::new("s", "t", d);
        cfg.reasoning_effort = "high".into();
        cfg.thinking_enabled = true;
        let on = body(&cfg);
        cfg.thinking_enabled = false;
        json!({ "on": on, "off": body(&cfg) })
    }

    #[test]
    fn openrouter_is_told_to_stop_thinking_where_the_model_can() {
        let levels = ["high", "medium", "low", "none"];
        let sent = on_saved_levels("openrouter", "effort", &levels, false);
        assert_eq!(sent["on"]["reasoning"], json!({ "effort": "high" }));
        assert_eq!(sent["off"]["reasoning"], json!({ "effort": "none" }));

        // One that must reason refuses `none`, and doesn't list it. A job saved
        // before `mandatory` was kept can't say that it must.
        for mandatory in [true, false] {
            let sent = on_saved_levels("openrouter", "effort", &levels[..3], mandatory);
            assert_eq!(sent["on"]["reasoning"], json!({ "effort": "high" }));
            assert!(sent["off"].get("reasoning").is_none(), "{sent}");
        }
    }

    /// gpt-oss: its template has effort levels and no switch.
    #[test]
    fn a_template_with_only_levels_is_sent_the_chosen_one_or_its_lowest() {
        let toolchest = |levels: &[&str]| {
            let sent = on_saved_levels("llama-toolchest", "reasoning_effort", levels, false);
            (
                sent["on"]["chat_template_kwargs"].clone(),
                sent["off"]["chat_template_kwargs"].clone(),
            )
        };
        let (on, off) = toolchest(&["low", "medium", "high"]);
        assert_eq!(on, json!({ "reasoning_effort": "high" }));
        assert_eq!(off, json!({ "reasoning_effort": "low" }));

        let (_, off) = toolchest(&["minimal", "none", "high"]);
        assert_eq!(off, json!({ "reasoning_effort": "none" }));

        // A level it doesn't list is not sent, and neither is a guess.
        let (on, _) = toolchest(&["low", "medium"]);
        assert_eq!(on, Value::Null);
        assert_eq!(toolchest(&[]), (Value::Null, Value::Null));
    }

    #[test]
    fn a_template_effort_is_sent_only_when_chosen_and_listed() {
        let mut cfg = config(BackendKind::Local, SamplingSource::Profile);
        cfg.descriptor.reasoning_mode = ReasoningMode::TemplateKwarg {
            kwarg: "enable_thinking".into(),
        };
        cfg.descriptor.reasoning_effort = Some(crate::inference::EffortCaps {
            transport: "template-kwarg".into(),
            kwarg: Some("reasoning_effort".into()),
            levels: vec!["low".into(), "medium".into(), "xhigh".into()],
            model_default: Some("xhigh".into()),
            mandatory: false,
        });
        cfg.thinking_enabled = true;
        cfg.reasoning_effort = "low".into();
        assert_eq!(
            body(&cfg)["chat_template_kwargs"],
            json!({ "enable_thinking": true, "reasoning_effort": "low" })
        );
        // Claude's `max` is not Qwen's: the model's own default stands.
        cfg.reasoning_effort = "max".into();
        assert_eq!(
            body(&cfg)["chat_template_kwargs"],
            json!({ "enable_thinking": true })
        );
        cfg.reasoning_effort = String::new();
        assert_eq!(
            body(&cfg)["chat_template_kwargs"],
            json!({ "enable_thinking": true })
        );
        cfg.reasoning_effort = "low".into();
        cfg.thinking_enabled = false;
        assert_eq!(
            body(&cfg)["chat_template_kwargs"],
            json!({ "enable_thinking": false })
        );
    }

    /// Hy4.1's template ignores `enable_thinking: false` and stops thinking
    /// only at its own level `none`.
    #[test]
    fn thinking_off_is_also_the_level_none_where_the_model_lists_it() {
        let mut cfg = config(BackendKind::Remote, SamplingSource::Profile);
        cfg.descriptor.reasoning_mode = ReasoningMode::TemplateKwarg {
            kwarg: "enable_thinking".into(),
        };
        cfg.descriptor.reasoning_effort = Some(crate::inference::EffortCaps {
            transport: "template-kwarg".into(),
            kwarg: Some("reasoning_effort".into()),
            levels: vec!["none".into(), "minimal".into(), "high".into()],
            model_default: None,
            mandatory: false,
        });
        cfg.reasoning_effort = "high".into();
        cfg.thinking_enabled = false;
        assert_eq!(
            body(&cfg)["chat_template_kwargs"],
            json!({ "enable_thinking": false, "reasoning_effort": "none" })
        );
        cfg.thinking_enabled = true;
        assert_eq!(
            body(&cfg)["chat_template_kwargs"],
            json!({ "enable_thinking": true, "reasoning_effort": "high" })
        );
    }

    #[test]
    fn an_effort_the_model_does_not_list_falls_back_to_the_descriptors() {
        let mut cfg = config(BackendKind::Anthropic, SamplingSource::Profile);
        cfg.descriptor.reasoning_mode = ReasoningMode::OpenrouterEffort {
            effort: "medium".into(),
            mandatory: false,
        };
        cfg.descriptor.reasoning_effort = Some(crate::inference::EffortCaps {
            transport: "openrouter".into(),
            kwarg: None,
            levels: vec!["low".into(), "medium".into(), "max".into()],
            model_default: Some("high".into()),
            mandatory: false,
        });
        cfg.reasoning_effort = "xhigh".into();
        assert_eq!(body(&cfg)["reasoning"], json!({ "effort": "medium" }));
        cfg.reasoning_effort = "max".into();
        assert_eq!(body(&cfg)["reasoning"], json!({ "effort": "max" }));
    }

    #[test]
    fn a_turn_starts_from_its_models_own_reasoning() {
        let mut d = config(BackendKind::Local, SamplingSource::Profile).descriptor;
        d.model_reasoning = crate::inference::ModelReasoning {
            thinking: Some(false),
            effort: Some("low".into()),
        };
        let cfg = AgentTurnConfig::new("s", "t", d);
        assert!(!cfg.thinking_enabled);
        assert_eq!(cfg.reasoning_effort, "low");
    }

    #[test]
    fn openrouter_is_asked_for_each_calls_cost() {
        let sent = body(&config(BackendKind::Openrouter, SamplingSource::Profile));
        assert_eq!(sent["usage"], json!({ "include": true }));
        let local = body(&config(BackendKind::Remote, SamplingSource::Profile));
        assert!(local.get("usage").is_none(), "{local}");
    }
}
