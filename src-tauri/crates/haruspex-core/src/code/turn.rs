//! Code tab turn orchestrator on [`HaruspexCore`] with `AGENTS.md` (16 KB cap),
//! `CodeWriteGuard` folder serialization, steering, and subtask cancellation.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use crate::agent::{AgentTurnConfig, ChatMessage, HostTurnOptions, MessageContent, WireToolCall};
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
    /// `user`, `assistant`, `tool`, or `system` for the summary that stands
    /// in for turns the session has compacted away.
    pub role: String,
    /// The message's text, or `\x00MM\x00[...]` for one with pictures (the
    /// form `chat::turn::decode_stored_message_content` reads).
    pub content: String,
    /// The calls an assistant message made.
    #[serde(default)]
    #[ts(
        optional = nullable,
        type = "Array<{ id: string; type: string; function: { name: string; arguments: string } }>"
    )]
    pub tool_calls: Option<Vec<WireToolCall>>,
    /// The call a tool message answers.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub tool_call_id: Option<String>,
}

/// What a thread's earlier messages are sent to the model as.
#[derive(Debug, Default, PartialEq)]
pub struct ThreadHistory {
    /// Text for the system prompt: the summary of compacted turns.
    pub system: Vec<String>,
    pub messages: Vec<ChatMessage>,
}

/// Said in place of a tool result the thread never recorded.
const NO_RESULT_RECORDED: &str = "(No result was recorded for this call.)";

/// Turn a thread's stored messages into what the model is sent, keeping its
/// tool calls and their results. An API rejects a call with no result and a
/// result with no call, so a thread cut short is mended: a result nothing
/// asked for is dropped, and a call left unanswered gets a placeholder.
pub fn thread_history(history: Vec<TurnHistoryMessage>) -> ThreadHistory {
    let mut out = ThreadHistory::default();
    // The ids the latest assistant message called and no tool message has answered.
    let mut unanswered: Vec<String> = Vec::new();
    let close_calls = |messages: &mut Vec<ChatMessage>, unanswered: &mut Vec<String>| {
        for id in unanswered.drain(..) {
            messages.push(ChatMessage::tool(id, NO_RESULT_RECORDED));
        }
    };
    for h in history {
        let content = crate::chat::turn::decode_stored_message_content(&h.content);
        match h.role.as_str() {
            "tool" => {
                let Some(id) = h.tool_call_id else { continue };
                let Some(at) = unanswered.iter().position(|open| *open == id) else {
                    continue;
                };
                unanswered.remove(at);
                out.messages.push(ChatMessage::tool(id, content.text()));
            }
            "system" => {
                let text = content.text();
                if !text.trim().is_empty() {
                    out.system.push(text);
                }
            }
            "user" | "assistant" => {
                close_calls(&mut out.messages, &mut unanswered);
                let calls = h.tool_calls.filter(|c| !c.is_empty());
                if let Some(calls) = &calls {
                    unanswered = calls.iter().map(|c| c.id.clone()).collect();
                }
                out.messages.push(ChatMessage {
                    role: h.role,
                    content,
                    tool_calls: calls,
                    tool_call_id: None,
                    reasoning_details: None,
                    served_by: None,
                });
            }
            _ => {}
        }
    }
    close_calls(&mut out.messages, &mut unanswered);
    out
}

/// A stored thread's messages (`[{ role, content, tool_calls?, tool_call_id? }]`,
/// `content` a string or an array of parts) as history entries.
fn history_from_stored_thread(items: Vec<serde_json::Value>) -> Vec<TurnHistoryMessage> {
    items
        .into_iter()
        .filter_map(|item| {
            let role = item.get("role")?.as_str()?.to_string();
            let content = match item.get("content") {
                Some(serde_json::Value::String(text)) => text.clone(),
                Some(parts @ serde_json::Value::Array(_)) => {
                    crate::chat::turn::encode_stored_message_parts(parts)
                }
                _ => String::new(),
            };
            let tool_calls = item
                .get("tool_calls")
                .and_then(|calls| serde_json::from_value(calls.clone()).ok());
            let tool_call_id = item
                .get("tool_call_id")
                .and_then(|id| id.as_str())
                .map(String::from);
            Some(TurnHistoryMessage {
                role,
                content,
                tool_calls,
                tool_call_id,
            })
        })
        .collect()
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
    /// Pictures attached to `content`, as data URLs.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub images: Option<Vec<String>>,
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
        self.steer_turn_with_images(session_id, message, &[])
    }

    /// Steer the running turn with a message and the pictures attached to it.
    pub fn steer_turn_with_images(
        &self,
        session_id: &str,
        message: String,
        images: &[String],
    ) -> bool {
        self.active.steer(
            session_id,
            crate::agent::MessageContent::from_user_input(message, images),
        )
    }

    pub fn cancel_turn(&self, session_id: &str) -> bool {
        self.active.cancel(session_id)
    }

    pub fn cancel_subtask(&self, subtask_id: &str) -> bool {
        self.subtasks.cancel_subtask(subtask_id)
    }

    fn descriptor_for(&self, host: &HostTurnOptions) -> BackendDescriptor {
        if let Some(d) = self.test_descriptor_override.lock_or_recover().clone() {
            return d;
        }
        host.descriptor(&self.core.db, self.core.secrets.as_ref())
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
        self.start_turn(
            req,
            interaction,
            external,
            denied_tools,
            HostTurnOptions::default(),
        )
    }

    /// Start a Code turn for the Desktop window, with what only it decides.
    pub fn send_turn_as_host(
        &self,
        req: CodeSendTurnRequest,
        interaction: Option<Arc<dyn InteractionDelegate>>,
        external: Option<Arc<dyn ExternalToolDelegate>>,
        host: HostTurnOptions,
    ) -> Result<CodeTurnAck, String> {
        self.start_turn(
            req,
            interaction,
            external,
            std::collections::HashSet::new(),
            host,
        )
    }

    fn start_turn(
        &self,
        req: CodeSendTurnRequest,
        interaction: Option<Arc<dyn InteractionDelegate>>,
        external: Option<Arc<dyn ExternalToolDelegate>>,
        denied_tools: std::collections::HashSet<String>,
        host: HostTurnOptions,
    ) -> Result<CodeTurnAck, String> {
        let turn_id = format!("code-turn-{}", uuid::Uuid::new_v4());
        let (cancel, steering) = self.active.register(&req.session_id, turn_id.clone());

        let mut denied_tools = denied_tools;
        if req.read_only {
            for t in ["fs_write_text", "fs_edit_text", "fs_delete", "run_command"] {
                denied_tools.insert(t.to_string());
            }
        }

        let descriptor = self.descriptor_for(&host);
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
        cfg.mcp_allowlist = host.mcp_tools;
        cfg.steering = steering;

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
                .map(history_from_stored_thread)
                .unwrap_or_default(),
        };
        let history = thread_history(prior);
        for summary in &history.system {
            system_prompt.push_str("\n\n");
            system_prompt.push_str(summary);
        }
        let mut messages = vec![ChatMessage::system(system_prompt)];
        messages.extend(history.messages);
        // Avoid duplicating the current user turn if caller included it in `history`.
        let already_last = messages
            .last()
            .is_some_and(|m| m.role == "user" && m.text() == req.content);
        if !already_last {
            let images = req.images.unwrap_or_default();
            messages.push(ChatMessage::user(MessageContent::from_user_input(
                req.content,
                &images,
            )));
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::WireToolCallFunction;

    fn message(role: &str, content: &str) -> TurnHistoryMessage {
        TurnHistoryMessage {
            role: role.into(),
            content: content.into(),
            tool_calls: None,
            tool_call_id: None,
        }
    }

    fn calling(ids: &[&str]) -> TurnHistoryMessage {
        TurnHistoryMessage {
            tool_calls: Some(
                ids.iter()
                    .map(|id| WireToolCall {
                        id: (*id).into(),
                        kind: "function".into(),
                        function: WireToolCallFunction {
                            name: "fs_read_text".into(),
                            arguments: "{}".into(),
                        },
                    })
                    .collect(),
            ),
            ..message("assistant", "")
        }
    }

    fn result(id: &str, content: &str) -> TurnHistoryMessage {
        TurnHistoryMessage {
            tool_call_id: Some(id.into()),
            ..message("tool", content)
        }
    }

    /// `(role, text, call ids or the id answered)` for each message.
    fn shape(history: &ThreadHistory) -> Vec<(String, String, Vec<String>)> {
        history
            .messages
            .iter()
            .map(|m| {
                let ids = match (&m.tool_calls, &m.tool_call_id) {
                    (Some(calls), _) => calls.iter().map(|c| c.id.clone()).collect(),
                    (None, Some(id)) => vec![id.clone()],
                    (None, None) => Vec::new(),
                };
                (m.role.clone(), m.text(), ids)
            })
            .collect()
    }

    fn row(role: &str, text: &str, ids: &[&str]) -> (String, String, Vec<String>) {
        (
            role.into(),
            text.into(),
            ids.iter().map(|id| (*id).to_string()).collect(),
        )
    }

    #[test]
    fn tool_calls_and_their_results_stay_in_the_thread() {
        let history = thread_history(vec![
            message("user", "read it"),
            calling(&["a"]),
            result("a", "file text"),
            message("assistant", "It says hello."),
        ]);
        assert_eq!(
            shape(&history),
            [
                row("user", "read it", &[]),
                row("assistant", "", &["a"]),
                row("tool", "file text", &["a"]),
                row("assistant", "It says hello.", &[]),
            ]
        );
        assert!(history.system.is_empty());
    }

    #[test]
    fn a_result_nothing_called_for_is_dropped() {
        let history = thread_history(vec![
            message("user", "hi"),
            result("gone", "left over from a compacted turn"),
            message("assistant", "hello"),
        ]);
        assert_eq!(
            shape(&history),
            [row("user", "hi", &[]), row("assistant", "hello", &[])]
        );
    }

    #[test]
    fn a_call_left_unanswered_gets_a_placeholder_before_the_next_message() {
        let history = thread_history(vec![
            calling(&["a", "b"]),
            result("b", "second"),
            message("user", "never mind"),
            calling(&["c"]),
        ]);
        assert_eq!(
            shape(&history),
            [
                row("assistant", "", &["a", "b"]),
                row("tool", "second", &["b"]),
                row("tool", NO_RESULT_RECORDED, &["a"]),
                row("user", "never mind", &[]),
                row("assistant", "", &["c"]),
                row("tool", NO_RESULT_RECORDED, &["c"]),
            ]
        );
    }

    #[test]
    fn a_summary_goes_to_the_system_prompt_and_pictures_stay_pictures() {
        let with_picture = crate::chat::turn::encode_stored_message_content(
            "what is this?",
            &["data:image/png;base64,AAAA".to_string()],
        );
        let history = thread_history(vec![
            message("system", "Earlier: the user set up the repo."),
            message("user", &with_picture),
        ]);
        assert_eq!(history.system, ["Earlier: the user set up the repo."]);
        assert_eq!(history.messages.len(), 1);
        assert_eq!(history.messages[0].content.image_count(), 1);
        assert_eq!(history.messages[0].text(), "what is this?");
    }

    #[test]
    fn a_stored_thread_keeps_its_calls_results_and_pictures() {
        let stored = serde_json::json!([
            { "role": "user", "content": [
                { "type": "text", "text": "look" },
                { "type": "image_url", "image_url": { "url": "data:image/png;base64,AAAA" } }
            ] },
            { "role": "assistant", "content": "", "tool_calls": [
                { "id": "a", "type": "function", "function": { "name": "fs_list_dir", "arguments": "{}" } }
            ] },
            { "role": "tool", "tool_call_id": "a", "content": "src/" }
        ]);
        let history = thread_history(history_from_stored_thread(
            stored.as_array().cloned().unwrap(),
        ));
        assert_eq!(history.messages[0].content.image_count(), 1);
        assert_eq!(
            shape(&history)[1..],
            [row("assistant", "", &["a"]), row("tool", "src/", &["a"])]
        );
    }
}
