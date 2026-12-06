//! Chat & Notebook turn orchestrator on [`HaruspexCore`].

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::agent::compaction::{chat_model_view, select_compactable_turns, SUMMARY_PREFIX};
use crate::agent::{
    AgentTurnConfig, ChatMessage, HostTurnOptions, ImageUrlPart, MessageContent, MessageContentPart,
};
use crate::chat::notebook::{
    notebook_chat_settings, notebook_context, notebook_work_dir, NotebookFolder,
};
use crate::chat::steering::ActiveChatTurns;
use crate::core::HaruspexCore;
use crate::db::MessageInput;
use crate::inference::BackendDescriptor;
use crate::memory_pipeline::extraction::typed_text;
use crate::memory_pipeline::recall::{build_recall_query, MEMORY_RECALL_STEP};
use crate::memory_pipeline::{recall_for_turn, render_memory_section, MemoryExtractionScheduler};
use crate::prompts::{
    build_chat_system_prompt, build_limited_chat_system_prompt, ChatPromptContext,
};
use crate::settings::step_limit::{clamp_step_limit, step_limit as step_limit_of, CHAT_STEP_LIMIT};
use crate::settings::{get_section_value, SettingsSection};
use crate::sync_util::LockExt;
use crate::tools::{
    ExternalToolDelegate, HeadlessInteractionDelegate, InteractionDelegate, ToolModeProfile,
};

/// The fewest steps a deep research turn gets when Chat has a limit
/// (`DEEP_RESEARCH_MIN_ITERATIONS` in the window).
const DEEP_RESEARCH_MIN_STEPS: u32 = 25;
const MULTIMODAL_PREFIX: &str = "\u{0000}MM\u{0000}";

/// What a Deep Research turn is told, as `injectMessageHints` in
/// `src/lib/agent/systemPrompt.ts` tells the TypeScript loop's.
const DEEP_RESEARCH_HINT: &str =
    "Research this thoroughly. Perform multiple searches from different angles. \
Read at least 4-6 sources before answering. Include diverse viewpoints. \
For every source you read, use research_url (not fetch_url) and pass a \
specific focus describing what you are looking for on that page — for \
example \"pricing tiers and free plan limits\", \"criticisms or downsides\", \
or \"verbatim claims about deployment latency\". Each call processes one URL; \
put the calls for several sources in one response.";

/// Decode a message content string persisted in SQLite (`\x00MM\x00{json}` for
/// multimodal image+text messages, or plain UTF-8 text).
pub fn decode_stored_message_content(raw: &str) -> MessageContent {
    let Some(json_str) = raw.strip_prefix(MULTIMODAL_PREFIX) else {
        return MessageContent::Text(raw.to_string());
    };
    let Ok(val) = serde_json::from_str::<serde_json::Value>(json_str) else {
        return MessageContent::Text(raw.to_string());
    };
    if let Some(arr) = val.as_array() {
        let mut parts = Vec::with_capacity(arr.len());
        for item in arr {
            match item.get("type").and_then(|v| v.as_str()) {
                Some("text") => {
                    if let Some(t) = item.get("text").and_then(|v| v.as_str()) {
                        parts.push(MessageContentPart::Text {
                            text: t.to_string(),
                        });
                    }
                }
                Some("image_url") => {
                    if let Some(url) = item
                        .get("image_url")
                        .and_then(|o| o.get("url"))
                        .and_then(|v| v.as_str())
                    {
                        parts.push(MessageContentPart::ImageUrl {
                            image_url: ImageUrlPart {
                                url: url.to_string(),
                            },
                        });
                    }
                }
                _ => {}
            }
        }
        if !parts.is_empty() {
            return MessageContent::Parts(parts);
        }
    }
    MessageContent::Text(raw.to_string())
}

/// Encode text + optional image URLs into the SQLite storage representation
/// matching the frontend's `\x00MM\x00[...]` multimodal format.
pub fn encode_stored_message_content(text: &str, images: &[String]) -> String {
    if images.is_empty() {
        return text.to_string();
    }
    let mut parts = Vec::with_capacity(images.len() + 1);
    if !text.is_empty() {
        parts.push(serde_json::json!({ "type": "text", "text": text }));
    }
    for url in images {
        parts.push(serde_json::json!({ "type": "image_url", "image_url": { "url": url } }));
    }
    format!(
        "{MULTIMODAL_PREFIX}{}",
        serde_json::to_string(&parts).unwrap_or_else(|_| "[]".into())
    )
}

/// A message's content parts (`[{ type: "text" | "image_url", ... }]`) in
/// the SQLite storage representation, as [`encode_stored_message_content`]
/// writes it.
pub fn encode_stored_message_parts(parts: &serde_json::Value) -> String {
    format!("{MULTIMODAL_PREFIX}{parts}")
}

/// Settings → Chat → Custom instructions, when there are some.
fn custom_system_prompt(db: &crate::db::Database) -> Option<String> {
    get_section_value(db, SettingsSection::Inference)
        .ok()
        .flatten()
        .and_then(|v| {
            v.get("customSystemPrompt")
                .and_then(|s| s.as_str())
                .map(String::from)
        })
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
struct TurnExtras {
    /// Told how the turn ended, once its answer is saved.
    done: Option<tokio::sync::oneshot::Sender<TurnOutcome>>,
    /// The turn's step limit, in place of the request's and Settings →
    /// Chat's: `Some(None)` for none.
    step_limit: Option<Option<u32>>,
}

/// Orchestrates Chat and Notebook turns backed by [`HaruspexCore`].
pub struct ChatTurnService {
    core: Arc<HaruspexCore>,
    active: ActiveChatTurns,
    memory_scheduler: MemoryExtractionScheduler,
    test_descriptor_override: Arc<Mutex<Option<BackendDescriptor>>>,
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
            test_descriptor_override,
        }
    }

    /// When the memory extraction pass runs for Chat conversations.
    pub fn memory_scheduler(&self) -> &MemoryExtractionScheduler {
        &self.memory_scheduler
    }

    pub fn set_test_descriptor(&self, descriptor: Option<BackendDescriptor>) {
        *self.test_descriptor_override.lock_or_recover() = descriptor;
    }

    pub fn steer_turn(&self, conversation_id: &str, message: String) -> bool {
        self.steer_turn_with_images(conversation_id, message, &[])
    }

    /// Steer the running turn with a message and the pictures attached to it.
    pub fn steer_turn_with_images(
        &self,
        conversation_id: &str,
        message: String,
        images: &[String],
    ) -> bool {
        self.active.steer(
            conversation_id,
            MessageContent::from_user_input(message, images),
        )
    }

    pub fn cancel_turn(&self, conversation_id: &str) -> bool {
        self.active.cancel(conversation_id)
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
        let conv_id = req.conversation_id.clone();
        let images = req.images.clone().unwrap_or_default();
        let stored_user_content = encode_stored_message_content(&req.content, &images);
        // Ensure conversation exists before saving the user message, avoiding
        // duplicate user rows when the caller already persisted the turn.
        let already_saved = match self.core.db.get_conversation(&conv_id) {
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
                self.core.db.create_conversation(&conv_id, &title)?;
                false
            }
        };
        if !already_saved {
            self.core
                .db
                .save_message(&conv_id, "user", &stored_user_content, None, None, None)?;
        }

        let turn_id = format!("turn-{}", uuid::Uuid::new_v4());
        let (cancel, steering) = self.active.register(&conv_id, turn_id.clone());

        let descriptor = self.descriptor_for(&host);
        // Memory is the owner's: a guest's turn (one held to a tool
        // allowlist) is neither given the owner's memories nor read for new
        // ones, since what a guest says is not a fact about the owner. A
        // notebook's chat is created incognito, so it is skipped here too.
        let conv_mem_enabled = self
            .core
            .db
            .get_memory_cursor(&conv_id)
            .map(|c| c.memory_enabled)
            .unwrap_or(false);
        let mem_embedder = (tool_allowlist.is_none() && conv_mem_enabled)
            .then(|| self.core.active_memory_embedder())
            .flatten();
        let mem_enabled = mem_embedder.is_some();

        let custom_instructions = req
            .custom_instructions
            .clone()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| custom_system_prompt(&self.core.db));

        let deferred_families: Vec<String> = self
            .core
            .tools
            .deferred_families()
            .keys()
            .cloned()
            .collect();
        let workdir_path = req.workdir.as_deref().map(PathBuf::from);
        // A turn that cannot load a skill is not told which ones there are:
        // a guest has no use for the owner's list.
        let may_load_skills = tool_allowlist
            .as_ref()
            .is_none_or(|allow| allow.iter().any(|tool| tool == "load_skill"));
        let skills_section = may_load_skills
            .then(|| {
                crate::tools::native::skills::list_skill_catalog(
                    &self.core.data_dir,
                    workdir_path.as_deref(),
                    Some(&self.core.db),
                )
            })
            .and_then(|entries| {
                crate::tools::native::skills::render_skills_prompt_section(&entries)
            });

        let deep_research = req.deep_research.unwrap_or(false);
        let prompt_context = ChatPromptContext {
            tier: descriptor.capability_tier,
            workdir: req.workdir.clone(),
            deferred_families,
            skills_section,
            custom_instructions,
        };
        let mut system_prompt = match &tool_allowlist {
            Some(tools) => build_limited_chat_system_prompt(&prompt_context, tools),
            None => build_chat_system_prompt(&prompt_context),
        };
        if deep_research {
            system_prompt.push_str("\n\n");
            system_prompt.push_str(DEEP_RESEARCH_HINT);
        }

        let conv = self.core.db.get_conversation(&conv_id)?;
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
        let history_msgs: Vec<ChatMessage> = conv
            .messages
            .iter()
            .map(|m| ChatMessage {
                role: m.role.clone(),
                content: decode_stored_message_content(&m.content),
                tool_calls: None,
                tool_call_id: m.tool_call_id.clone(),
                reasoning_details: None,
                served_by: None,
            })
            .collect();
        let view = chat_model_view(&history_msgs);
        let mut messages = Vec::with_capacity(view.len() + 1);
        messages.push(ChatMessage::system(system_prompt));
        messages.extend_from_slice(view);

        let mut cfg = AgentTurnConfig::new(conv_id.clone(), turn_id.clone(), descriptor.clone());
        cfg.profile = ToolModeProfile::Chat;
        cfg.workdir = req.workdir.as_deref().map(PathBuf::from);
        cfg.thinking_enabled = req.thinking_enabled.unwrap_or(true);
        if let Some(eff) = req.reasoning_effort {
            cfg.reasoning_effort = eff;
        }
        // A request that names no limit takes Settings → Chat's, as the
        // window's own turns do (`chatTurnMaxIterations`): none when it is
        // off, and at least `DEEP_RESEARCH_MIN_STEPS` for deep research.
        cfg.max_iterations = match (step_limit, req.max_iterations) {
            (Some(limit), _) => limit.map(clamp_step_limit),
            (None, Some(max_it)) => Some(clamp_step_limit(max_it)),
            (None, None) => step_limit_of(&self.core.db, CHAT_STEP_LIMIT).map(|n| {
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
        cfg.mcp_allowlist = host.mcp_tools;
        cfg.deep_research = deep_research;
        if deep_research {
            // Every source goes through `research_url`, which reads the page
            // with a focus; `fetch_url` would put whole pages in the context.
            cfg.denied_tools.insert("fetch_url".into());
        }
        cfg.steering = steering;

        let delegate = interaction
            .or_else(|| self.core.desktop_interaction_delegate())
            .unwrap_or_else(|| Arc::new(HeadlessInteractionDelegate));
        let core = self.core.clone();
        let active = self.active.clone();
        let turn_id_clone = turn_id.clone();
        let conv_id_clone = conv_id.clone();
        let context_size = descriptor.context_size;
        let mem_scheduler = self.memory_scheduler.clone();

        tokio::spawn(async move {
            let mut messages = messages;
            // Recall runs here, off the caller: it embeds the query.
            let recalled = match mem_embedder {
                Some(embedder) => {
                    recall_for_turn(&core.db, embedder, recall_query, context_size).await
                }
                None => Vec::new(),
            };
            append_to_latest_user_message(&mut messages, &render_memory_section(&recalled));
            let result = core
                .run_agent_turn(cfg, messages, delegate, external, cancel)
                .await;
            active.finish(&conv_id_clone, &turn_id_clone);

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
                    let _ = core.db.save_message(
                        &conv_id_clone,
                        "assistant",
                        &turn_res.final_answer,
                        None,
                        None,
                        steps_json.as_deref(),
                    );
                    if mem_enabled {
                        mem_scheduler.note_turn_finished(&conv_id_clone);
                    }
                }
            }
            // After the save, so whoever is told can read the answer back.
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
    /// Settings → Notebooks → Max steps. `remote`: the turn comes from a
    /// browser, which always gets a limit.
    pub fn send_notebook_turn(
        &self,
        notebook_id: &str,
        content: String,
        interaction: Option<Arc<dyn InteractionDelegate>>,
        external: Option<Arc<dyn ExternalToolDelegate>>,
        host: HostTurnOptions,
        remote: bool,
    ) -> Result<ChatTurnAck, String> {
        let conversation_id = self.core.db.conversation_for_notebook(notebook_id)?;
        let detail = self.core.db.notebook_get(notebook_id)?;
        let ui = get_section_value(&self.core.db, SettingsSection::Ui)
            .ok()
            .flatten();
        let settings = notebook_chat_settings(ui.as_ref(), notebook_id);
        let (workdir, folder) = match settings.picked_folder.clone() {
            Some(dir) => (Some(dir), NotebookFolder::Picked),
            None => match self.core.notebook_work_root() {
                Some(root) => {
                    let dir = notebook_work_dir(&root, notebook_id)?;
                    (
                        Some(dir.to_string_lossy().into_owned()),
                        NotebookFolder::Scratch,
                    )
                }
                None => (None, NotebookFolder::None),
            },
        };
        let instructions = std::iter::once(notebook_context(&detail, folder))
            .chain(custom_system_prompt(&self.core.db))
            .collect::<Vec<_>>()
            .join("\n\n");
        let req = ChatSendTurnRequest {
            conversation_id,
            content,
            workdir,
            thinking_enabled: None,
            reasoning_effort: None,
            custom_instructions: Some(instructions),
            images: None,
            max_iterations: None,
            deep_research: None,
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

    /// Compact older turns of `conversation_id` into a leading summary message.
    pub async fn compact_conversation(&self, conversation_id: &str) -> Result<String, String> {
        let conv = self.core.db.get_conversation(conversation_id)?;
        let turns: Vec<ChatMessage> = conv
            .messages
            .iter()
            .filter(|m| m.role == "user" || m.role == "assistant")
            .map(|m| ChatMessage {
                role: m.role.clone(),
                content: m.content.clone().into(),
                tool_calls: None,
                tool_call_id: None,
                reasoning_details: None,
                served_by: None,
            })
            .collect();

        let descriptor = self.resolve_descriptor();
        let (compactable, kept) =
            select_compactable_turns(&turns, descriptor.context_size as usize);
        if compactable.is_empty() {
            return Ok(String::new());
        }

        let transcript = compactable
            .iter()
            .map(|m| format!("{}: {}", m.role, m.text()))
            .collect::<Vec<_>>()
            .join("\n");
        let mut cfg = AgentTurnConfig::new(
            format!("compact-{conversation_id}"),
            format!("compact-{}", uuid::Uuid::new_v4()),
            descriptor,
        );
        cfg.thinking_enabled = false;
        cfg.max_iterations = Some(1);
        cfg.override_tools = Some(Vec::new());

        let summary_res = self
            .core
            .run_ephemeral(
                cfg,
                "Summarize the following conversation concisely, preserving key facts, decisions, and context. Output only the summary.",
                transcript,
                Arc::new(HeadlessInteractionDelegate),
                None,
                CancellationToken::new(),
            )
            .await
            .map_err(|e| e.to_string())?;

        let summary_text = format!("{SUMMARY_PREFIX}{}", summary_res.final_answer.trim());
        let mut new_msgs = Vec::with_capacity(kept.len() + 1);
        new_msgs.push(MessageInput {
            role: "system".into(),
            content: summary_text.clone(),
            tool_calls: None,
            tool_call_id: None,
            steps: None,
        });
        for m in kept {
            new_msgs.push(MessageInput {
                role: m.role.clone(),
                content: m.text(),
                tool_calls: None,
                tool_call_id: None,
                steps: None,
            });
        }
        self.core.db.replace_messages(conversation_id, &new_msgs)?;
        Ok(summary_text)
    }

    /// Execute a one-shot non-persisted turn via `HaruspexCore` (replaces TS
    /// `runEphemeralTurn` for Home draft reply, memory tidy/dedupe, and Code
    /// session title generation).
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

        let res = self
            .core
            .run_ephemeral(
                cfg,
                req.system_prompt,
                req.user_message,
                Arc::new(HeadlessInteractionDelegate),
                None,
                CancellationToken::new(),
            )
            .await
            .map_err(|e| e.to_string())?;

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

/// The arguments of the last call to `target` in a turn's messages: what a
/// turn forced to answer with a tool answered.
pub fn forced_tool_args(messages: &[ChatMessage], target: &str) -> Option<serde_json::Value> {
    messages
        .iter()
        .rev()
        .filter_map(|m| m.tool_calls.as_ref())
        .flatten()
        .rev()
        .find(|tc| tc.function.name == target)
        .and_then(|tc| serde_json::from_str::<serde_json::Value>(&tc.function.arguments).ok())
}

/// Add `text` to the end of the latest user message, as the window's
/// `injectMessageHints` did. Only the copy sent to the model: the stored
/// message stays what the user wrote.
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
