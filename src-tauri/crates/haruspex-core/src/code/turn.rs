//! Code tab turn orchestrator on [`HaruspexCore`] with `AGENTS.md` (16 KB cap),
//! `CodeWriteGuard` folder serialization, steering, and subtask cancellation.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use crate::agent::{AgentTurnConfig, ChatMessage};
use crate::chat::ActiveChatTurns;
use crate::code::subtasks::SubtaskManager;
use crate::code::write_guard::CodeWriteGuard;
use crate::core::HaruspexCore;
use crate::inference::BackendDescriptor;
use crate::prompts::{build_code_system_prompt, CodePromptContext};
use crate::settings::{get_section_value, SettingsSection};
use crate::sync_util::LockExt;
use crate::tools::{
    ExternalToolDelegate, HeadlessInteractionDelegate, InteractionDelegate, ToolModeProfile,
};

pub const AGENTS_MD_MAX_BYTES: usize = 16 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct TurnHistoryMessage {
    pub role: String,
    pub content: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct CodeSendTurnRequest {
    pub session_id: String,
    pub repo_root: String,
    pub content: String,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub thinking_enabled: Option<bool>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub reasoning_effort: Option<String>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub history: Option<Vec<TurnHistoryMessage>>,
    #[serde(default)]
    pub read_only: bool,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub custom_instructions: Option<String>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub max_iterations: Option<u32>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct CodeTurnAck {
    pub session_id: String,
    pub turn_id: String,
}

/// Read `AGENTS.md` from `repo_root` if present, capped at `AGENTS_MD_MAX_BYTES` (16 KB)
/// on a valid UTF-8 boundary.
pub fn load_agents_md(repo_root: &Path) -> Option<String> {
    let path = repo_root.join("AGENTS.md");
    let raw = std::fs::read_to_string(&path).ok()?;
    if raw.len() <= AGENTS_MD_MAX_BYTES {
        return Some(raw);
    }
    let mut end = AGENTS_MD_MAX_BYTES;
    while end > 0 && !raw.is_char_boundary(end) {
        end -= 1;
    }
    Some(format!("{}\n\n[AGENTS.md truncated at 16 KB]", &raw[..end]))
}

/// Orchestrates Code tab turns and subtasks backed by [`HaruspexCore`].
pub struct CodeTurnService {
    core: Arc<HaruspexCore>,
    active: ActiveChatTurns,
    write_guard: CodeWriteGuard,
    subtasks: SubtaskManager,
    test_descriptor_override: Arc<Mutex<Option<BackendDescriptor>>>,
}

impl CodeTurnService {
    pub fn new(core: Arc<HaruspexCore>) -> Self {
        Self {
            core,
            active: ActiveChatTurns::new(),
            write_guard: CodeWriteGuard::new(),
            subtasks: SubtaskManager::new(),
            test_descriptor_override: Arc::new(Mutex::new(None)),
        }
    }

    pub fn set_test_descriptor(&self, descriptor: Option<BackendDescriptor>) {
        *self.test_descriptor_override.lock_or_recover() = descriptor;
    }

    pub fn subtasks(&self) -> &SubtaskManager {
        &self.subtasks
    }

    pub fn write_guard(&self) -> &CodeWriteGuard {
        &self.write_guard
    }

    pub fn steer_turn(&self, session_id: &str, message: String) -> bool {
        self.active.steer(session_id, message)
    }

    pub fn cancel_turn(&self, session_id: &str) -> bool {
        self.active.cancel(session_id)
    }

    pub fn cancel_subtask(&self, subtask_id: &str) -> bool {
        self.subtasks.cancel_subtask(subtask_id)
    }

    fn resolve_descriptor(&self) -> BackendDescriptor {
        if let Some(d) = self.test_descriptor_override.lock_or_recover().clone() {
            return d;
        }
        crate::inference::resolve_descriptor_from_db(&self.core.db, self.core.secrets.as_ref())
    }

    pub fn send_turn(
        &self,
        req: CodeSendTurnRequest,
        interaction: Option<Arc<dyn InteractionDelegate>>,
        external: Option<Arc<dyn ExternalToolDelegate>>,
    ) -> Result<CodeTurnAck, String> {
        self.send_turn_with_denied_tools(
            req,
            interaction,
            external,
            std::collections::HashSet::new(),
        )
    }

    pub fn send_turn_with_denied_tools(
        &self,
        req: CodeSendTurnRequest,
        interaction: Option<Arc<dyn InteractionDelegate>>,
        external: Option<Arc<dyn ExternalToolDelegate>>,
        denied_tools: std::collections::HashSet<String>,
    ) -> Result<CodeTurnAck, String> {
        let turn_id = format!("code-turn-{}", uuid::Uuid::new_v4());
        let (cancel, steering) = self.active.register(&req.session_id, turn_id.clone());

        let mut denied_tools = denied_tools;
        if req.read_only {
            for t in ["fs_write_text", "fs_edit_text", "fs_delete", "run_command"] {
                denied_tools.insert(t.to_string());
            }
        }

        let descriptor = self.resolve_descriptor();
        let repo_path = PathBuf::from(&req.repo_root);
        // The repository's own instructions reach the turn only once the user
        // has said yes to them.
        let agents_md =
            crate::tools::native::skills::trusted_project_root(Some(&self.core.db), &repo_path)
                .and_then(|_| load_agents_md(&repo_path));
        let mut system_prompt = build_code_system_prompt(&CodePromptContext {
            tier: descriptor.capability_tier,
            repo_root: req.repo_root.clone(),
            agents_md,
        });
        let skills_entries = crate::tools::native::skills::list_skill_catalog(
            &self.core.data_dir,
            Some(&repo_path),
            Some(&self.core.db),
        );
        if let Some(skills_sec) =
            crate::tools::native::skills::render_skills_prompt_section(&skills_entries)
        {
            system_prompt.push_str("\n\n");
            system_prompt.push_str(&skills_sec);
        }
        let extra_instructions = req
            .custom_instructions
            .clone()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                get_section_value(&self.core.db, SettingsSection::Code)
                    .ok()
                    .flatten()
                    .and_then(|v| {
                        v.get("codeCustomSystemPrompt")
                            .and_then(|s| s.as_str())
                            .map(String::from)
                    })
                    .filter(|s| !s.trim().is_empty())
            });
        if let Some(extra) = extra_instructions {
            system_prompt.push_str("\n\n");
            system_prompt.push_str(&extra);
        }
        if req.read_only {
            system_prompt.push_str(
                "\n\nMode: Read-only inspection. Do not modify files or execute commands.",
            );
        }

        let mut cfg = AgentTurnConfig::new(req.session_id.clone(), turn_id.clone(), descriptor);
        cfg.profile = ToolModeProfile::Code;
        cfg.workdir = Some(repo_path.clone());
        cfg.thinking_enabled = req.thinking_enabled.unwrap_or(true);
        if let Some(eff) = req.reasoning_effort {
            cfg.reasoning_effort = eff;
        }
        if let Some(max_it) = req.max_iterations {
            cfg.max_iterations = max_it.clamp(1, 200);
        }
        cfg.denied_tools = denied_tools;
        cfg.steering = steering;

        let mut messages = vec![ChatMessage::system(system_prompt)];
        let prior: Vec<TurnHistoryMessage> = match req.history {
            Some(h) if !h.is_empty() => h,
            _ => self
                .core
                .db
                .load_code_session(&req.session_id)
                .ok()
                .and_then(|row| serde_json::from_str::<serde_json::Value>(&row.thread).ok())
                .and_then(|v| {
                    v.get("messages")
                        .and_then(|m| m.as_array())
                        .or_else(|| v.as_array())
                        .cloned()
                })
                .map(|arr| {
                    arr.into_iter()
                        .filter_map(|item| {
                            let role = item.get("role")?.as_str()?.to_string();
                            if role != "user" && role != "assistant" {
                                return None;
                            }
                            let content = item
                                .get("content")
                                .and_then(|c| c.as_str())
                                .unwrap_or("")
                                .to_string();
                            if content.is_empty() {
                                return None;
                            }
                            Some(TurnHistoryMessage { role, content })
                        })
                        .collect()
                })
                .unwrap_or_default(),
        };
        for h in prior {
            if h.role == "user" || h.role == "assistant" {
                messages.push(ChatMessage {
                    role: h.role,
                    content: crate::chat::turn::decode_stored_message_content(&h.content),
                    tool_calls: None,
                    tool_call_id: None,
                    reasoning_details: None,
                    served_by: None,
                });
            }
        }
        // Avoid duplicating the current user turn if caller included it in `history`.
        let already_last = messages
            .last()
            .is_some_and(|m| m.role == "user" && m.text() == req.content);
        if !already_last {
            messages.push(ChatMessage::user(req.content));
        }

        let delegate = interaction
            .or_else(|| self.core.desktop_interaction_delegate())
            .unwrap_or_else(|| Arc::new(HeadlessInteractionDelegate));
        let core = self.core.clone();
        let active = self.active.clone();
        let write_guard = self.write_guard.clone();
        let sid = req.session_id.clone();
        let tid = turn_id.clone();

        tokio::spawn(async move {
            let _folder_lock = write_guard.acquire(&repo_path).await;
            let _ = core
                .run_agent_turn(cfg, messages, delegate, external, cancel)
                .await;
            active.finish(&sid, &tid);
        });

        Ok(CodeTurnAck {
            session_id: req.session_id,
            turn_id,
        })
    }
}
