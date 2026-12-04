//! Chat & Notebook turn orchestrator on [`HaruspexCore`].

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::agent::compaction::{chat_model_view, select_compactable_turns, SUMMARY_PREFIX};
use crate::agent::{AgentTurnConfig, ChatMessage};
use crate::chat::steering::ActiveChatTurns;
use crate::core::HaruspexCore;
use crate::db::MessageInput;
use crate::inference::BackendDescriptor;
use crate::memory_pipeline::{recall_memories_for_turn, MemoryExtractionScheduler};
use crate::prompts::{build_chat_system_prompt, ChatPromptContext};
use crate::sync_util::LockExt;
use crate::tools::{
    ExternalToolDelegate, HeadlessInteractionDelegate, InteractionDelegate, ToolModeProfile,
};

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
}

/// Immediate acknowledgement returned by `chat_send_turn` / `notebook_chat_send`.
#[derive(Clone, Debug, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct ChatTurnAck {
    pub conversation_id: String,
    pub turn_id: String,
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
        Self {
            core,
            active: ActiveChatTurns::new(),
            memory_scheduler: MemoryExtractionScheduler::new(),
            test_descriptor_override: Arc::new(Mutex::new(None)),
        }
    }

    pub fn set_test_descriptor(&self, descriptor: Option<BackendDescriptor>) {
        *self.test_descriptor_override.lock_or_recover() = descriptor;
    }

    pub fn steer_turn(&self, conversation_id: &str, message: String) -> bool {
        self.active.steer(conversation_id, message)
    }

    pub fn cancel_turn(&self, conversation_id: &str) -> bool {
        self.active.cancel(conversation_id)
    }

    pub fn resolve_descriptor(&self) -> BackendDescriptor {
        if let Some(d) = self.test_descriptor_override.lock_or_recover().clone() {
            return d;
        }
        crate::inference::resolve_descriptor_from_db(&self.core.db, self.core.secrets.as_ref())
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
        let conv_id = req.conversation_id.clone();
        // Ensure conversation exists before saving the user message, avoiding
        // duplicate user rows when the caller already persisted the turn.
        let already_saved = match self.core.db.get_conversation(&conv_id) {
            Ok(existing) => existing
                .messages
                .last()
                .map(|m| m.role == "user" && m.content == req.content)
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
                .save_message(&conv_id, "user", &req.content, None, None, None)?;
        }

        let turn_id = format!("turn-{}", uuid::Uuid::new_v4());
        let (cancel, steering) = self.active.register(&conv_id, turn_id.clone());

        let descriptor = self.resolve_descriptor();
        let memories =
            recall_memories_for_turn(&self.core.db, &req.content, descriptor.context_size);
        let deferred_families: Vec<String> = self
            .core
            .tools
            .deferred_families()
            .keys()
            .cloned()
            .collect();
        let system_prompt = build_chat_system_prompt(&ChatPromptContext {
            tier: descriptor.capability_tier,
            workdir: req.workdir.clone(),
            deferred_families,
            memories,
            custom_instructions: req.custom_instructions.clone(),
        });

        let conv = self.core.db.get_conversation(&conv_id)?;
        let history_msgs: Vec<ChatMessage> = conv
            .messages
            .iter()
            .map(|m| ChatMessage {
                role: m.role.clone(),
                content: m.content.clone().into(),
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
        if let Some(allow) = tool_allowlist {
            cfg.tool_allowlist = Some(allow.into_iter().collect());
        }
        cfg.steering = steering;

        let delegate = interaction
            .or_else(|| self.core.desktop_interaction_delegate())
            .unwrap_or_else(|| Arc::new(HeadlessInteractionDelegate));
        let core = self.core.clone();
        let active = self.active.clone();
        let mem_sched_core = self.core.clone();
        let turn_id_clone = turn_id.clone();
        let conv_id_clone = conv_id.clone();
        let user_text = req.content.clone();
        let desc_for_mem = descriptor;
        let mem_enabled = self
            .core
            .db
            .get_memory_cursor(&conv_id)
            .map(|c| c.memory_enabled)
            .unwrap_or(true);

        // Clone scheduler state handle for background spawn.
        let mem_scheduler = MemoryExtractionScheduler::new();
        let _ = &self.memory_scheduler;

        tokio::spawn(async move {
            let result = core
                .run_agent_turn(cfg, messages, delegate, external, cancel)
                .await;
            active.finish(&conv_id_clone, &turn_id_clone);

            if let Ok(turn_res) = result {
                if !turn_res.final_answer.is_empty() {
                    let steps_json = if turn_res.tool_steps.is_empty() {
                        None
                    } else {
                        serde_json::to_string(&turn_res.tool_steps).ok()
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
                        let transcript =
                            format!("User: {user_text}\nAssistant: {}", turn_res.final_answer);
                        mem_scheduler.schedule(
                            mem_sched_core,
                            conv_id_clone,
                            transcript,
                            desc_for_mem,
                        );
                    }
                }
            }
        });

        Ok(ChatTurnAck {
            conversation_id: conv_id,
            turn_id,
        })
    }

    /// Start a Notebook chat turn by resolving the notebook's backing conversation.
    pub fn send_notebook_turn(
        &self,
        notebook_id: &str,
        content: String,
        interaction: Option<Arc<dyn InteractionDelegate>>,
        external: Option<Arc<dyn ExternalToolDelegate>>,
    ) -> Result<ChatTurnAck, String> {
        let conv_id = self.core.db.conversation_for_notebook(notebook_id)?;
        let req = ChatSendTurnRequest {
            conversation_id: conv_id,
            content,
            workdir: None,
            thinking_enabled: None,
            reasoning_effort: None,
            custom_instructions: Some(format!(
                "You are assisting the user inside Notebook `{notebook_id}`."
            )),
        };
        self.send_turn(req, interaction, external)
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
        cfg.max_iterations = 1;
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
}
