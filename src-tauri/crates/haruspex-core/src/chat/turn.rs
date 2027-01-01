//! Chat & Notebook turn orchestrator on [`HaruspexCore`].

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::agent::compaction::{chat_model_view, is_summary_message, COMPACTION_THRESHOLD};
use crate::agent::loop_driver::tools_at_start;
use crate::agent::response_room::turn_response_cap_for;
use crate::agent::stored::stored_content;
pub use crate::agent::stored::{
    decode_stored_message_content, encode_stored_message_content, encode_stored_message_parts,
    forced_tool_args,
};
use crate::agent::token_estimate::estimate_messages_tokens;
use crate::agent::{
    AgentTurnConfig, ChatMessage, HostTurnOptions, MessageContent, MessageContentPart, OnUserWords,
};
use crate::chat::notebook::{
    notebook_chat_settings, notebook_context, notebook_work_dir, NotebookFolder,
};
use crate::chat::steering::ActiveChatTurns;
use crate::chat::summarize::{model_message, summarise_older, OlderMessages};
use crate::core::HaruspexCore;
use crate::db::{DbMessage, UserDb};
use crate::events::CoreEvent;
use crate::inference::BackendDescriptor;
use crate::memory_pipeline::extraction::typed_text;
use crate::memory_pipeline::recall::{build_recall_query, MEMORY_RECALL_STEP};
use crate::memory_pipeline::{recall_for_turn, render_memory_section, MemoryExtractionScheduler};
use crate::prompts::{
    build_chat_system_prompt, build_limited_chat_system_prompt, push_spoken_hint, spoken_hint,
    ChatPromptContext,
};
use crate::settings::step_limit::{clamp_step_limit, step_limit_for, CHAT_STEP_LIMIT};
use crate::settings::SettingsSection;
use crate::sync_util::LockExt;
use crate::tools::lean::LeanMode;
use crate::tools::mcp::access::{turn_mcp_tools, McpTurnScope};
use crate::tools::turn_skills::{TurnSkills, TurnSkillsFor, LOAD_SKILL};
use crate::tools::{
    ExternalToolDelegate, HeadlessInteractionDelegate, InteractionDelegate, ToolModeProfile,
};

/// The fewest steps a deep research turn gets when Chat has a limit
/// (`DEEP_RESEARCH_MIN_ITERATIONS` in the window).
const DEEP_RESEARCH_MIN_STEPS: u32 = 25;

/// What a Deep Research turn is told, added to the latest user message.
const DEEP_RESEARCH_HINT: &str =
    "Research this thoroughly. Perform multiple searches from different angles. \
Read at least 4-6 sources before answering. Include diverse viewpoints. \
For every source you read, use research_url (not fetch_url) and pass a \
specific focus describing what you are looking for on that page — for \
example \"pricing tiers and free plan limits\", \"criticisms or downsides\", \
or \"verbatim claims about deployment latency\". Each call processes one URL; \
put the calls for several sources in one response.";

/// Settings → Chat → Custom instructions, `user`'s own, when there are some.
fn custom_system_prompt(db: &crate::db::InstanceDb, user: &crate::db::UserDb) -> Option<String> {
    crate::settings::personal::value_for(db, user, "customSystemPrompt")
        .and_then(|v| v.as_str().map(String::from))
        .filter(|s| !s.trim().is_empty())
}

/// Request payload for starting a Chat turn in `haruspex-core`.
#[derive(Clone, Debug, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct ChatSendTurnRequest {
    pub conversation_id: String,
    pub content: String,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub workdir: Option<String>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub thinking_enabled: Option<bool>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub reasoning_effort: Option<String>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub custom_instructions: Option<String>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub images: Option<Vec<String>>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub max_iterations: Option<u32>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub deep_research: Option<bool>,
    /// The reply is read aloud: the turn is told to write it to be heard
    /// (`prompts::spoken`). Absent: it isn't.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub spoken: Option<bool>,
    /// The server user the turn is for, set from the caller by the HTTP API
    /// and never read from a request: the turn's events are stamped with it.
    #[serde(skip)]
    #[ts(skip)]
    pub user_id: Option<String>,
    /// Tools the caller may not have the turn use, set by the HTTP API (the
    /// command tools, for a server user who isn't an admin) and never read
    /// from a request.
    #[serde(skip)]
    #[ts(skip)]
    pub denied_tools: std::collections::HashSet<String>,
    /// Where the turn's commands run (see `rpc_shell::command_policy`), set
    /// by the HTTP API and never read from a request.
    #[serde(skip)]
    #[ts(skip)]
    pub command_reach: crate::agent::CommandReach,
}

/// How a turn ended: its final answer, or the error that stopped it.
pub type TurnOutcome = Result<String, String>;

/// Immediate acknowledgement returned by `chat_send_turn` / `notebook_chat_send`.
#[derive(Clone, Debug, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct ChatTurnAck {
    pub conversation_id: String,
    pub turn_id: String,
}

/// Request for a one-shot non-persisted core LLM turn (draft replies, memory
/// dedupe/tidy, Code session title generation).
#[derive(Clone, Debug, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct CoreEphemeralTurnRequest {
    pub system_prompt: String,
    pub user_message: String,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub max_tokens: Option<u32>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub thinking_enabled: Option<bool>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub max_iterations: Option<u32>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub force_final_tool: Option<String>,
    #[serde(default)]
    #[ts(optional = nullable, type = "Array<Record<string, unknown>> | null")]
    pub override_tools: Option<Vec<serde_json::Value>>,
    /// A name the caller picks, so `cancel_ephemeral` can stop this turn.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub request_id: Option<String>,
}

/// Result of a one-shot core ephemeral turn.
#[derive(Clone, Debug, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct CoreEphemeralTurnResponse {
    pub final_text: String,
    #[ts(optional = nullable, type = "Record<string, unknown> | null")]
    pub forced_tool_args: Option<serde_json::Value>,
}

/// What only some callers give `start_turn`.
#[derive(Default)]
pub(crate) struct TurnExtras {
    /// Told how the turn ended, once its answer is saved.
    pub(crate) done: Option<tokio::sync::oneshot::Sender<TurnOutcome>>,
    /// The turn's step limit, in place of the request's and Settings →
    /// Chat's: `Some(None)` for none.
    pub(crate) step_limit: Option<Option<u32>>,
}

/// Orchestrates Chat and Notebook turns backed by [`HaruspexCore`].
pub struct ChatTurnService {
    core: Arc<HaruspexCore>,
    active: ActiveChatTurns,
    memory_scheduler: MemoryExtractionScheduler,
    /// One-shot turns that named a `request_id`, by that id.
    ephemeral: Arc<Mutex<HashMap<String, CancellationToken>>>,
    test_descriptor_override: Arc<Mutex<Option<BackendDescriptor>>>,
}

/// Drops an ephemeral turn's cancel entry when its run ends, however it ends.
struct EphemeralEntry {
    map: Arc<Mutex<HashMap<String, CancellationToken>>>,
    id: Option<String>,
}

impl Drop for EphemeralEntry {
    fn drop(&mut self) {
        if let Some(id) = &self.id {
            self.map.lock_or_recover().remove(id);
        }
    }
}

/// What a notebook's chat is sent.
#[derive(Clone, Debug, Default)]
pub struct NotebookMessage {
    pub content: String,
    /// The reply is read aloud ([`ChatSendTurnRequest::spoken`]).
    pub spoken: bool,
}

/// Who started a turn: the window, or a browser and the server user in it.
#[derive(Clone, Debug, Default)]
pub struct TurnCaller {
    /// From a browser, not the window.
    pub remote: bool,
    /// The server user, if any.
    pub user_id: Option<String>,
    /// Tools the turn may not use, and where its commands run, as the HTTP
    /// API decided for the caller (`rpc_shell::command_policy`).
    pub denied_tools: std::collections::HashSet<String>,
    pub command_reach: crate::agent::CommandReach,
}

impl TurnCaller {
    /// The desktop's window.
    pub fn window() -> Self {
        Self::default()
    }

    /// A browser, for `user_id` (none on a server with no users).
    pub fn browser(user_id: Option<&str>) -> Self {
        Self {
            remote: true,
            user_id: user_id.map(str::to_string),
            ..Default::default()
        }
    }
}

impl ChatTurnService {
    pub fn new(core: Arc<HaruspexCore>) -> Self {
        let test_descriptor_override: Arc<Mutex<Option<BackendDescriptor>>> =
            Arc::new(Mutex::new(None));
        // A pass runs on the model Chat would use when it runs, not the one
        // the turn that scheduled it used.
        let descriptor = {
            let core = core.clone();
            let test_override = test_descriptor_override.clone();
            Arc::new(move || {
                test_override.lock_or_recover().clone().unwrap_or_else(|| {
                    HostTurnOptions::default().descriptor(&core.db, core.secrets.as_ref())
                })
            })
        };
        Self {
            memory_scheduler: MemoryExtractionScheduler::new(core.clone(), descriptor),
            core,
            active: ActiveChatTurns::new(),
            ephemeral: Arc::new(Mutex::new(HashMap::new())),
            test_descriptor_override,
        }
    }

    /// When the memory extraction pass runs for Chat conversations.
    pub fn memory_scheduler(&self) -> &MemoryExtractionScheduler {
        &self.memory_scheduler
    }

    /// How many Chat turns run now, every user's, one-shot turns included.
    pub fn running_turns(&self) -> usize {
        self.active.len() + self.ephemeral.lock_or_recover().len()
    }

    pub fn set_test_descriptor(&self, descriptor: Option<BackendDescriptor>) {
        *self.test_descriptor_override.lock_or_recover() = descriptor;
    }

    pub fn steer_turn(&self, conversation_id: &str, message: String) -> bool {
        self.steer_turn_with_images(conversation_id, message, &[], false)
    }

    /// Steer the running turn with a message and the pictures attached to it.
    /// An answer that is being written ends there when the message `interrupts`:
    /// it was said over the reply. The turn then leaves it for the next one.
    pub fn steer_turn_with_images(
        &self,
        conversation_id: &str,
        message: String,
        images: &[String],
        interrupts: bool,
    ) -> bool {
        self.active.steer(
            conversation_id,
            MessageContent::from_user_input(message, images),
            interrupts,
        )
    }

    /// Whether the turn running in the conversation is `user`'s: what a
    /// caller who isn't the host must be to watch, steer or stop it.
    pub fn turn_belongs_to(&self, user: Option<&str>, conversation_id: &str) -> bool {
        self.active.belongs_to(user, conversation_id)
    }

    pub fn cancel_turn(&self, conversation_id: &str) -> bool {
        self.active.cancel(conversation_id)
    }

    /// Whether a turn is running in the conversation now.
    pub fn conversation_busy(&self, conversation_id: &str) -> bool {
        self.active.has_turn(conversation_id)
    }

    /// Whether `turn_id` is still running in the conversation. False once its
    /// answer is saved, so a window that missed the turn's end on the event
    /// bus can read the answer back.
    pub fn turn_running(&self, conversation_id: &str, turn_id: &str) -> bool {
        self.active.is_running(conversation_id, turn_id)
    }

    pub fn resolve_descriptor(&self) -> BackendDescriptor {
        self.descriptor_for(&HostTurnOptions::default())
    }

    fn descriptor_for(&self, host: &HostTurnOptions) -> BackendDescriptor {
        if let Some(d) = self.test_descriptor_override.lock_or_recover().clone() {
            return d;
        }
        host.descriptor(&self.core.db, self.core.secrets.as_ref())
    }

    /// Start an asynchronous Chat turn on `req.conversation_id`, returning `ChatTurnAck`
    /// immediately while streaming `CoreEvent`s onto `core.events` and committing to SQLite.
    pub fn send_turn(
        &self,
        req: ChatSendTurnRequest,
        interaction: Option<Arc<dyn InteractionDelegate>>,
        external: Option<Arc<dyn ExternalToolDelegate>>,
    ) -> Result<ChatTurnAck, String> {
        self.send_turn_with_allowlist(req, interaction, external, None)
    }

    /// Start an asynchronous Chat turn with an optional strict tool allowlist
    /// (used for `Role::Guest { allowed_tools }` sessions).
    pub fn send_turn_with_allowlist(
        &self,
        req: ChatSendTurnRequest,
        interaction: Option<Arc<dyn InteractionDelegate>>,
        external: Option<Arc<dyn ExternalToolDelegate>>,
        tool_allowlist: Option<Vec<String>>,
    ) -> Result<ChatTurnAck, String> {
        self.start_turn(
            req,
            interaction,
            external,
            tool_allowlist,
            HostTurnOptions::default(),
            TurnExtras::default(),
        )
    }

    /// Start a Chat turn held to `tool_allowlist`, and also return a receiver
    /// that gets how it ended once the answer is saved: the final answer, or
    /// the error that stopped it. For a caller that serves the turn to someone
    /// who is not on the event bus (the guest chat page).
    pub fn send_turn_reporting(
        &self,
        req: ChatSendTurnRequest,
        interaction: Arc<dyn InteractionDelegate>,
        tool_allowlist: Vec<String>,
    ) -> Result<(ChatTurnAck, tokio::sync::oneshot::Receiver<TurnOutcome>), String> {
        let (done, outcome) = tokio::sync::oneshot::channel();
        let ack = self.start_turn(
            req,
            Some(interaction),
            None,
            Some(tool_allowlist),
            HostTurnOptions::default(),
            TurnExtras {
                done: Some(done),
                step_limit: None,
            },
        )?;
        Ok((ack, outcome))
    }

    /// Start a Chat turn for the Desktop window, with what only it decides.
    pub fn send_turn_as_host(
        &self,
        req: ChatSendTurnRequest,
        interaction: Option<Arc<dyn InteractionDelegate>>,
        external: Option<Arc<dyn ExternalToolDelegate>>,
        host: HostTurnOptions,
    ) -> Result<ChatTurnAck, String> {
        self.start_turn(
            req,
            interaction,
            external,
            None,
            host,
            TurnExtras::default(),
        )
    }

    pub(crate) fn core(&self) -> &Arc<HaruspexCore> {
        &self.core
    }

    pub(crate) fn active_turns(&self) -> &ActiveChatTurns {
        &self.active
    }

    /// Start a turn with no page to ask or to run tools for it.
    pub(crate) fn start_turn_with(
        &self,
        req: ChatSendTurnRequest,
        tool_allowlist: Option<Vec<String>>,
        host: HostTurnOptions,
        extras: TurnExtras,
    ) -> Result<ChatTurnAck, String> {
        self.start_turn(req, None, None, tool_allowlist, host, extras)
    }

    fn start_turn(
        &self,
        req: ChatSendTurnRequest,
        interaction: Option<Arc<dyn InteractionDelegate>>,
        external: Option<Arc<dyn ExternalToolDelegate>>,
        tool_allowlist: Option<Vec<String>>,
        host: HostTurnOptions,
        extras: TurnExtras,
    ) -> Result<ChatTurnAck, String> {
        let TurnExtras { done, step_limit } = extras;
        let scope = self.core.scopes.get(req.user_id.as_deref())?;
        let conv_id = req.conversation_id.clone();
        let images = req.images.clone().unwrap_or_default();
        let stored_user_content = encode_stored_message_content(&req.content, &images);
        // Ensure conversation exists before saving the user message, avoiding
        // duplicate user rows when the caller already persisted the turn.
        let already_saved = match scope.db.get_conversation(&conv_id) {
            Ok(existing) => existing
                .messages
                .last()
                .map(|m| {
                    m.role == "user"
                        && (m.content == stored_user_content || m.content == req.content)
                })
                .unwrap_or(false),
            Err(_) => {
                let title: String = req.content.chars().take(60).collect();
                scope.db.create_conversation(&conv_id, &title)?;
                false
            }
        };
        if !already_saved {
            scope
                .db
                .save_message(&conv_id, "user", &stored_user_content, None, None, None)?;
        }

        let turn_id = format!("turn-{}", uuid::Uuid::new_v4());
        let (cancel, steering) =
            self.active
                .register_for(req.user_id.as_deref(), &conv_id, turn_id.clone())?;

        let descriptor = self.descriptor_for(&host);
        // Memory is the owner's: a guest's turn (one held to a tool
        // allowlist) is neither given the owner's memories nor read for new
        // ones, since what a guest says is not a fact about the owner. A
        // notebook's chat is created incognito, so it is skipped here too.
        let conv_mem_enabled = scope
            .db
            .get_memory_cursor(&conv_id)
            .map(|c| c.memory_enabled)
            .unwrap_or(false);
        let mem_embedder = (tool_allowlist.is_none() && conv_mem_enabled)
            .then(|| self.core.active_memory_embedder_for(&scope.db))
            .flatten();
        let mem_enabled = mem_embedder.is_some();

        let custom_instructions = req
            .custom_instructions
            .clone()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| custom_system_prompt(&self.core.db, &scope.db));

        let workdir_path = req.workdir.as_deref().map(PathBuf::from);
        // A turn that cannot load a skill is not told which ones there are:
        // a guest has no use for the owner's list.
        let may_load_skills = tool_allowlist
            .as_ref()
            .is_none_or(|allow| allow.iter().any(|tool| tool == LOAD_SKILL));
        let skills = may_load_skills.then(|| {
            Arc::new(TurnSkills::new(&TurnSkillsFor {
                user_skills: &scope.paths.skills(),
                workdir: workdir_path.as_deref(),
                in_project: false,
                saves_in_project: false,
                db: &self.core.db,
                user: &scope.db,
                tier: descriptor.capability_tier,
            }))
        });
        let skills_section = skills.as_ref().and_then(|skills| skills.prompt_section());

        let deep_research = req.deep_research.unwrap_or(false);
        let spoken = spoken_hint(&self.core.db, &scope.db, req.spoken.unwrap_or(false));
        // A guest's turn is held to its allowlist instead.
        let lean = LeanMode::of(&self.core.db).filter(|_| tool_allowlist.is_none());
        let lean_section =
            lean.map(|lean| lean.prompt_section(&self.core.db, &scope.db, req.workdir.is_some()));
        // Settings → General → Load tools when needed. A turn with a list of
        // its own, a guest's or lean mode's, gets the whole of it.
        let defer_tools = tool_allowlist.is_none()
            && lean.is_none()
            && crate::agent::deferred::turn_defers_tools(&self.core.db, &descriptor);
        // Settings → MCP servers: as the window decided, or as it would have.
        let mcp_tools = host.mcp_tools.clone().unwrap_or_else(|| {
            turn_mcp_tools(
                &self.core.db,
                self.core.tools.mcp_bridge().as_deref(),
                &McpTurnScope::Chat,
                req.user_id.as_deref(),
                &scope.db,
            )
        });
        let mut deferred_families = crate::agent::deferred::held_back_families(
            &self.core.db,
            Some(&scope.db),
            &self.core.tools,
            descriptor.capability_tier,
            Some(defer_tools),
        );
        if defer_tools {
            // Each MCP server is a family of its own on a turn that defers.
            deferred_families.extend(crate::agent::deferred::held_back_mcp_families(
                &self.core.tools,
                &mcp_tools,
            ));
        }
        let prompt_context = ChatPromptContext {
            tier: descriptor.capability_tier,
            workdir: req.workdir.clone(),
            deferred_families,
            lean_section,
            skills_section,
            custom_instructions,
            defer: Some(defer_tools),
        };
        let mut system_prompt = match &tool_allowlist {
            Some(tools) => build_limited_chat_system_prompt(&prompt_context, tools),
            None => build_chat_system_prompt(&prompt_context),
        };
        if deep_research {
            system_prompt.push_str("\n\n");
            system_prompt.push_str(DEEP_RESEARCH_HINT);
        }

        let conv = scope.db.get_conversation(&conv_id)?;
        let recall_query = {
            let mut user_texts: Vec<String> = conv
                .messages
                .iter()
                .filter(|m| m.role == "user")
                .map(|m| typed_text(&decode_stored_message_content(&m.content).text()).to_string())
                .collect();
            let latest = user_texts.pop().unwrap_or_default();
            build_recall_query(&latest, &user_texts)
        };
        let history: Vec<ChatMessage> = conv.messages.iter().map(model_message).collect();
        let unanswered = follows_unanswered(&conv.messages);
        // The message this turn answers is never summarised.
        let earlier = &conv.messages[..conv.messages.len().saturating_sub(1)];
        let older = OlderMessages::of(earlier, descriptor.context_size as usize).map(|older| {
            let kept = older.first_kept(earlier);
            (older, kept)
        });

        let mut cfg = AgentTurnConfig::new(conv_id.clone(), turn_id.clone(), descriptor.clone());
        cfg.profile = ToolModeProfile::Chat;
        cfg.scope = Some(scope.clone());
        cfg.defer_tools = Some(defer_tools);
        cfg.lean = lean;
        cfg.skills = skills;
        cfg.workdir = req.workdir.as_deref().map(PathBuf::from);
        if let Some(on) = req.thinking_enabled {
            cfg.thinking_enabled = on;
        }
        if let Some(eff) = req.reasoning_effort {
            cfg.reasoning_effort = eff;
        }
        // A chat with a working folder may write a file in it.
        cfg.max_response_tokens = turn_response_cap_for(
            &self.core.db,
            cfg.descriptor.context_size,
            cfg.workdir.is_some(),
        );
        // A request that names no limit takes Settings → Chat's, as the
        // window's own turns do (`chatTurnMaxIterations`): none when it is
        // off, and at least `DEEP_RESEARCH_MIN_STEPS` for deep research.
        cfg.max_iterations = match (step_limit, req.max_iterations) {
            (Some(limit), _) => limit.map(clamp_step_limit),
            (None, Some(max_it)) => Some(clamp_step_limit(max_it)),
            (None, None) => step_limit_for(&self.core.db, &scope.db, CHAT_STEP_LIMIT).map(|n| {
                if deep_research {
                    n.max(DEEP_RESEARCH_MIN_STEPS)
                } else {
                    n
                }
            }),
        };
        if let Some(allow) = tool_allowlist {
            cfg.tool_allowlist = Some(allow.into_iter().collect());
        }
        cfg.mcp_allowlist = Some(mcp_tools);
        cfg.deep_research = deep_research;
        if deep_research {
            // Every source goes through `research_url`, which reads the page
            // with a focus; `fetch_url` would put whole pages in the context.
            cfg.denied_tools.insert("fetch_url".into());
        }
        cfg.denied_tools.extend(req.denied_tools.iter().cloned());
        cfg.command_reach = req.command_reach.clone();
        cfg.steering = steering;
        cfg.on_user_words = Some(save_as_taken(&scope.db, &conv_id));

        let delegate = interaction
            .or_else(|| self.core.desktop_interaction_delegate())
            .unwrap_or_else(|| Arc::new(HeadlessInteractionDelegate));
        let core = self.core.clone();
        let active = self.active.clone();
        let turn_id_clone = turn_id.clone();
        let conv_id_clone = conv_id.clone();
        let context_size = descriptor.context_size;
        let mem_scheduler = self.memory_scheduler.clone();
        scope.events.tape_start(&conv_id, &turn_id);

        tokio::spawn(async move {
            let external = external.or_else(|| core.external_delegate());
            let mut messages =
                turn_messages(&system_prompt, None, chat_model_view(&history), spoken);
            let older = older.filter(|(older, _)| {
                older.worth_summarising(context_size as usize)
                    && nearly_fills_window(&core, &cfg, &messages, external.as_ref())
            });
            if let Some((older, kept)) = older {
                scope.events.publish(CoreEvent::ContextManaged {
                    session_id: conv_id_clone.clone(),
                    kind: "summary".into(),
                    detail: "Summarising earlier messages…".into(),
                });
                match summarise_older(
                    &core,
                    &scope,
                    &cfg.descriptor,
                    &conv_id_clone,
                    older,
                    cancel.clone(),
                )
                .await
                {
                    Ok(summary) => {
                        messages =
                            turn_messages(&system_prompt, Some(&summary), &history[kept..], spoken);
                    }
                    // The turn goes on: the context fit makes room.
                    Err(e) => log::warn!("[chat] no summary of {conv_id_clone}: {e}"),
                }
            }
            // Recall runs here, off the caller: it embeds the query.
            let recalled = match mem_embedder {
                Some(embedder) => {
                    recall_for_turn(&scope.db, embedder, recall_query, context_size).await
                }
                None => Vec::new(),
            };
            append_to_latest_user_message(&mut messages, &render_memory_section(&recalled));
            if unanswered {
                note_before_last_message(&mut messages, UNANSWERED_NOTICE);
            }
            if !recalled.is_empty() {
                // Shown while the answer streams; the saved answer carries
                // the same step.
                scope
                    .events
                    .publish(recall_step_event(&conv_id_clone, &turn_id_clone, &recalled));
            }
            let result = core
                .run_agent_turn(cfg, messages, delegate, external, cancel)
                .await;

            let outcome: TurnOutcome = match &result {
                Ok(turn_res) => Ok(turn_res.final_answer.clone()),
                Err(e) => Err(e.to_string()),
            };
            if let Ok(turn_res) = result {
                if !turn_res.final_answer.is_empty() {
                    let mut steps = turn_res.tool_steps;
                    if !recalled.is_empty() {
                        steps.insert(0, recall_step(&turn_id_clone, &recalled));
                    }
                    let steps_json = if steps.is_empty() {
                        None
                    } else {
                        serde_json::to_string(&steps).ok()
                    };
                    let _ = scope.db.save_message(
                        &conv_id_clone,
                        "assistant",
                        &turn_res.final_answer,
                        None,
                        None,
                        steps_json.as_deref(),
                    );
                    if mem_enabled {
                        mem_scheduler.note_turn_finished(scope.user_id(), &conv_id_clone);
                    }
                }
            }
            // After the save, so whoever is told, or asks `turn_running`, can
            // read the answer back.
            active.finish(&conv_id_clone, &turn_id_clone);
            scope.events.tape_end(&conv_id_clone, &turn_id_clone);
            if let Some(done) = done {
                let _ = done.send(outcome);
            }
        });

        Ok(ChatTurnAck {
            conversation_id: conv_id,
            turn_id,
        })
    }

    /// Start a turn in a notebook's own chat. It is told which notebook it is
    /// in and what that holds now, works in the folder the user picked for
    /// the notebook's chat or else its scratch folder, and is held to
    /// Settings → Notebooks → Max steps; a turn from a browser always gets a
    /// limit.
    pub fn send_notebook_turn(
        &self,
        notebook_id: &str,
        message: NotebookMessage,
        interaction: Option<Arc<dyn InteractionDelegate>>,
        external: Option<Arc<dyn ExternalToolDelegate>>,
        host: HostTurnOptions,
        from: TurnCaller,
    ) -> Result<ChatTurnAck, String> {
        let TurnCaller {
            remote,
            user_id,
            denied_tools,
            command_reach,
        } = from;
        let scope = self.core.scopes.get(user_id.as_deref())?;
        let user = &scope.db;
        let conversation_id = user.conversation_for_notebook(notebook_id)?;
        let detail = user.notebook_get(notebook_id)?;
        let ui = crate::settings::personal::get_section_value_for(
            &self.core.db,
            user,
            SettingsSection::Ui,
        )
        .ok()
        .flatten();
        let settings = notebook_chat_settings(ui.as_ref(), notebook_id);
        let (workdir, folder) = match settings.picked_folder.clone() {
            // A server user's picked folder is one of theirs, or none.
            Some(dir) if user_id.is_some() => {
                let dir = self.core.folder_for(user_id.as_deref(), &dir)?;
                (
                    Some(dir.to_string_lossy().into_owned()),
                    NotebookFolder::Picked,
                )
            }
            Some(dir) => (Some(dir), NotebookFolder::Picked),
            None => {
                let dir = notebook_work_dir(&scope.paths.notebook_work(), notebook_id)?;
                (
                    Some(dir.to_string_lossy().into_owned()),
                    NotebookFolder::Scratch,
                )
            }
        };
        let instructions = std::iter::once(notebook_context(&detail, folder))
            .chain(custom_system_prompt(&self.core.db, &scope.db))
            .collect::<Vec<_>>()
            .join("\n\n");
        let req = ChatSendTurnRequest {
            user_id,
            denied_tools,
            command_reach,
            conversation_id,
            content: message.content,
            workdir,
            thinking_enabled: None,
            reasoning_effort: None,
            custom_instructions: Some(instructions),
            images: None,
            max_iterations: None,
            deep_research: None,
            spoken: Some(message.spoken),
        };
        self.start_turn(
            req,
            interaction,
            external,
            None,
            host,
            TurnExtras {
                done: None,
                step_limit: Some(settings.limit_for(remote)),
            },
        )
    }

    /// Summarise the older messages of `conversation_id` for the model, and
    /// return the summary: empty when every message is recent. The chat keeps
    /// all of its messages.
    pub async fn compact_conversation(
        &self,
        conversation_id: &str,
        user_id: Option<&str>,
    ) -> Result<String, String> {
        let scope = self.core.scopes.get(user_id)?;
        let conv = scope.db.get_conversation(conversation_id)?;
        let descriptor = self.resolve_descriptor();
        match OlderMessages::of(&conv.messages, descriptor.context_size as usize) {
            Some(older) => {
                summarise_older(
                    &self.core,
                    &scope,
                    &descriptor,
                    conversation_id,
                    older,
                    CancellationToken::new(),
                )
                .await
            }
            None => Ok(String::new()),
        }
    }

    /// Stop the one-shot turn started with `request_id`. False when none is
    /// running under that id.
    pub fn cancel_ephemeral(&self, request_id: &str) -> bool {
        match self.ephemeral.lock_or_recover().remove(request_id) {
            Some(token) => {
                token.cancel();
                true
            }
            None => false,
        }
    }

    /// Run a one-shot turn that nothing saves: Home's draft reply, memory
    /// tidy, Code session titles and the like. A `request_id` lets
    /// [`Self::cancel_ephemeral`] stop it.
    pub async fn run_ephemeral(
        &self,
        req: CoreEphemeralTurnRequest,
    ) -> Result<CoreEphemeralTurnResponse, String> {
        let descriptor = self.resolve_descriptor();
        let turn_id = format!("eph-{}", uuid::Uuid::new_v4());
        let mut cfg = AgentTurnConfig::new("ephemeral", turn_id, descriptor);
        cfg.thinking_enabled = req.thinking_enabled.unwrap_or(false);
        cfg.max_iterations = Some(req.max_iterations.unwrap_or(1).clamp(1, 8));
        if let Some(mt) = req.max_tokens {
            cfg.max_response_tokens = mt;
        }
        cfg.force_final_tool = req.force_final_tool.clone();
        // The caller's tools are schemas for it to read the arguments of. They
        // never run here, even when one is named after a registered tool.
        cfg.override_tools = Some(
            req.override_tools
                .unwrap_or_default()
                .into_iter()
                .map(serde_json::from_value::<crate::tools::ToolDefinition>)
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| format!("Invalid tool definition: {e}"))?,
        );
        cfg.record_only_tools = true;

        let cancel = CancellationToken::new();
        if let Some(id) = &req.request_id {
            self.ephemeral
                .lock_or_recover()
                .insert(id.clone(), cancel.clone());
        }
        let _entry = EphemeralEntry {
            map: self.ephemeral.clone(),
            id: req.request_id.clone(),
        };
        let res = self
            .core
            .run_ephemeral(
                cfg,
                req.system_prompt,
                req.user_message,
                Arc::new(HeadlessInteractionDelegate),
                None,
                cancel.clone(),
            )
            .await
            .map_err(|e| e.to_string())?;
        if cancel.is_cancelled() {
            return Err("Cancelled".into());
        }

        let forced_tool_args = req
            .force_final_tool
            .as_deref()
            .and_then(|target| forced_tool_args(&res.messages, target));

        Ok(CoreEphemeralTurnResponse {
            final_text: res.final_answer,
            forced_tool_args,
        })
    }
}

/// The messages a turn starts with. A summary (`summary`, or the one `view`
/// starts with) goes in the system prompt: some models' templates refuse a
/// second system message. A spoken turn's prompt ends with its hint, `spoken`.
fn turn_messages(
    system_prompt: &str,
    summary: Option<&str>,
    view: &[ChatMessage],
    spoken: Option<&str>,
) -> Vec<ChatMessage> {
    let (saved, rest) = match view.split_first() {
        Some((first, rest)) if is_summary_message(first) => (Some(first.text()), rest),
        _ => (None, view),
    };
    let mut system = match summary.or(saved.as_deref()) {
        Some(summary) => format!("{system_prompt}\n\n{summary}"),
        None => system_prompt.to_string(),
    };
    push_spoken_hint(&mut system, spoken);
    let mut messages = Vec::with_capacity(rest.len() + 1);
    messages.push(ChatMessage::system(system));
    messages.extend_from_slice(rest);
    messages
}

/// Whether a turn's first prompt takes most of the model's window, or more
/// than the context fit would leave of it.
fn nearly_fills_window(
    core: &HaruspexCore,
    cfg: &AgentTurnConfig,
    messages: &[ChatMessage],
    external: Option<&Arc<dyn ExternalToolDelegate>>,
) -> bool {
    let context_size = cfg.descriptor.context_size as usize;
    let tools = tools_at_start(cfg, &core.tools, external.cloned(), cfg.lean.is_some());
    let calibration = core
        .calibrations
        .get(cfg.descriptor.calibration_key.as_deref().unwrap_or(""));
    let prompt = estimate_messages_tokens(messages, Some(&tools)) as f64 * calibration.max(1.0);
    let reserve = cfg
        .response_room
        .reserve(context_size, cfg.max_response_tokens as usize);
    let most = (context_size as f64 * COMPACTION_THRESHOLD)
        .min(context_size.saturating_sub(reserve) as f64);
    context_size > 0 && prompt >= most
}

/// Add `text` to the end of the latest user message. Only the copy sent to
/// the model: the stored message stays what the user wrote.
fn append_to_latest_user_message(messages: &mut [ChatMessage], text: &str) {
    if text.is_empty() {
        return;
    }
    let Some(msg) = messages.iter_mut().rev().find(|m| m.role == "user") else {
        return;
    };
    match &mut msg.content {
        MessageContent::Text(s) => s.push_str(text),
        MessageContent::Parts(parts) => {
            let last_text = parts.iter_mut().rev().find_map(|p| match p {
                MessageContentPart::Text { text } => Some(text),
                MessageContentPart::ImageUrl { .. } => None,
            });
            match last_text {
                Some(t) => t.push_str(text),
                None => parts.push(MessageContentPart::Text {
                    text: text.trim_start().to_string(),
                }),
            }
        }
    }
}

/// Said ahead of a message when the turn before it ended without an answer:
/// the model otherwise takes up the request that turn left standing. As Code
/// and the Shell say it (`UNANSWERED_NOTICE` in `src/lib/api.ts`).
const UNANSWERED_NOTICE: &str = "Your previous turn ended before you answered: the user stopped it, or it failed. Do not pick up that request again unless this message asks you to.";

/// Whether a chat's last message, which opens a turn, follows one that got no
/// answer. A finished turn always saves one. A message whose turn took in the
/// next one is still being worked on: Retry, and Edit of what was sent while
/// the turn ran, open a turn right after it.
fn follows_unanswered(saved: &[DbMessage]) -> bool {
    matches!(saved, [.., before, last]
        if last.role == "user" && !before.went_on && matches!(before.role.as_str(), "user" | "tool"))
}

/// Save what the user sends into a turn as the turn takes it in, so the chat
/// has it between the message that opened the turn and the answer. Words that
/// come too late for a model call are never taken, and stay the sender's.
fn save_as_taken(db: &UserDb, conversation_id: &str) -> OnUserWords {
    let (db, id) = (db.clone(), conversation_id.to_string());
    OnUserWords::new(move |words| {
        if let Err(e) = db.save_steering(&id, &stored_content(words)) {
            log::warn!("[chat] a message sent into {id}'s turn was not saved: {e}");
        }
    })
}

/// Put `notice` ahead of the message that opens the turn, in the copy the
/// model is sent; the chat keeps what was typed (`withNotice`).
fn note_before_last_message(messages: &mut [ChatMessage], notice: &str) {
    let Some(last) = messages.last_mut().filter(|m| m.role == "user") else {
        return;
    };
    let note = format!("[Note from Haruspex] {notice}");
    match &mut last.content {
        MessageContent::Text(text) => *text = format!("{note}\n\n{text}"),
        MessageContent::Parts(parts) => parts.insert(0, MessageContentPart::Text { text: note }),
    }
}

/// The recall step as a live step event, so it shows before the answer is
/// saved. The same id, label and memories as [`recall_step`].
fn recall_step_event(
    session_id: &str,
    turn_id: &str,
    recalled: &[crate::memory_pipeline::RecalledMemory],
) -> crate::events::CoreEvent {
    let step = recall_step(turn_id, recalled);
    crate::events::CoreEvent::ToolStep {
        session_id: session_id.to_string(),
        turn_id: turn_id.to_string(),
        step_id: step.id,
        tool_name: step.tool_name,
        status: step.status,
        label: Some(step.query),
        detail: None,
        images: None,
        args: step.args,
        task: None,
    }
}

/// The step that shows which memories a turn was given
/// (`MemoryRecallStep.svelte`), saved first among the answer's steps.
fn recall_step(
    turn_id: &str,
    recalled: &[crate::memory_pipeline::RecalledMemory],
) -> crate::agent::types::PersistedToolStep {
    let n = recalled.len();
    crate::agent::types::PersistedToolStep {
        id: format!("memory-recall-{turn_id}"),
        tool_name: MEMORY_RECALL_STEP.to_string(),
        query: format!(
            "{n} {} recalled",
            if n == 1 { "memory" } else { "memories" }
        ),
        status: "done".to_string(),
        result: None,
        args: Some(serde_json::json!({ "memories": recalled })),
        artifacts: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::ImageUrlPart;

    const NOTE: &str = "\n\n## Memories\n- likes tea";

    fn image(url: &str) -> MessageContentPart {
        MessageContentPart::ImageUrl {
            image_url: ImageUrlPart { url: url.into() },
        }
    }

    fn text(t: &str) -> MessageContentPart {
        MessageContentPart::Text { text: t.into() }
    }

    #[test]
    fn it_adds_to_the_latest_user_message_only() {
        let mut messages = vec![
            ChatMessage::system("sys"),
            ChatMessage::user("first"),
            ChatMessage::assistant("reply"),
            ChatMessage::user("second"),
            ChatMessage::assistant("partial"),
        ];
        append_to_latest_user_message(&mut messages, NOTE);
        assert_eq!(messages[1].content, MessageContent::Text("first".into()));
        assert_eq!(
            messages[3].content,
            MessageContent::Text(format!("second{NOTE}"))
        );
        assert_eq!(messages[4].content, MessageContent::Text("partial".into()));
    }

    #[test]
    fn with_parts_it_adds_to_the_last_text_part() {
        let mut messages = vec![ChatMessage::user(MessageContent::Parts(vec![
            text("look"),
            image("data:a"),
            text("and this"),
            image("data:b"),
        ]))];
        append_to_latest_user_message(&mut messages, NOTE);
        assert_eq!(
            messages[0].content,
            MessageContent::Parts(vec![
                text("look"),
                image("data:a"),
                text(&format!("and this{NOTE}")),
                image("data:b"),
            ])
        );
    }

    #[test]
    fn with_only_images_it_adds_a_text_part_without_the_leading_gap() {
        let mut messages = vec![ChatMessage::user(MessageContent::from_user_input(
            "",
            &["data:a".to_string()],
        ))];
        append_to_latest_user_message(&mut messages, NOTE);
        assert_eq!(
            messages[0].content,
            MessageContent::Parts(vec![image("data:a"), text(NOTE.trim_start())])
        );
    }

    #[test]
    fn a_note_goes_ahead_of_the_opening_message_and_its_pictures() {
        let mut messages = vec![
            ChatMessage::user("first"),
            ChatMessage::user(MessageContent::Parts(vec![image("data:a"), text("this?")])),
        ];
        note_before_last_message(&mut messages, "Stopped.");
        assert_eq!(messages[0].content, MessageContent::Text("first".into()));
        assert_eq!(
            messages[1].content,
            MessageContent::Parts(vec![
                text("[Note from Haruspex] Stopped."),
                image("data:a"),
                text("this?"),
            ])
        );
    }

    #[test]
    fn it_changes_nothing_without_a_user_message_or_text() {
        let mut messages = vec![ChatMessage::system("sys"), ChatMessage::assistant("hi")];
        let before = messages.clone();
        append_to_latest_user_message(&mut messages, NOTE);
        assert_eq!(messages, before);

        let mut messages = vec![ChatMessage::user(MessageContent::Parts(vec![image("x")]))];
        let before = messages.clone();
        append_to_latest_user_message(&mut messages, "");
        assert_eq!(messages, before);

        let mut none: Vec<ChatMessage> = Vec::new();
        append_to_latest_user_message(&mut none, NOTE);
        assert!(none.is_empty());
    }
}
