//! Shell tab turn orchestrator on [`HaruspexCore`].
//!
//! Enforces Read-only vs Full-access tool filtering, refuses local file writes
//! inside nested `ssh`/container sessions, injects live `ShellTerminalState` on
//! the newest user message, and gates shell command execution behind
//! `InteractionDelegate::request_approval`.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use crate::agent::response_room::turn_response_cap_for;
use crate::agent::{AgentTurnConfig, ChatMessage, HostTurnOptions, MessageContent, TurnTranscript};
use crate::chat::ActiveChatTurns;
use crate::code::turn::{history_message, TurnHistoryMessage};
use crate::core::HaruspexCore;
use crate::inference::BackendDescriptor;
use crate::prompts::{
    build_shell_system_prompt, push_spoken_hint, spoken_hint, ShellPromptContext,
};
use crate::settings::step_limit::{step_limit, SHELL_STEP_LIMIT};
use crate::shell::terminal_note::{
    build_shell_terminal_note, detect_nested_session, shell_syntax_hint, ShellTerminalState,
};
use crate::sync_util::LockExt;
use crate::tools::mcp::access::{turn_mcp_tools, McpTurnScope};
use crate::tools::native::skill_copy::COPY_SKILL_FILES_TOOL;
use crate::tools::turn_skills::{TurnSkills, TurnSkillsFor};
use crate::tools::{
    ExternalToolDelegate, HeadlessInteractionDelegate, InteractionDelegate, ToolDefinition,
    ToolModeProfile,
};

#[derive(Clone, Debug, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct ShellSendTurnRequest {
    pub session_id: String,
    pub content: String,
    pub cwd: String,
    #[serde(default = "default_os")]
    pub os_name: String,
    #[serde(default = "default_shell")]
    pub shell_kind: String,
    #[serde(default)]
    pub full_access: bool,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub terminal_state: Option<ShellTerminalState>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub history: Option<Vec<TurnHistoryMessage>>,
    /// Pictures attached to `content`, as data URLs.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub images: Option<Vec<String>>,
    /// The sidebar's Think toggle. Absent: thinking is on.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub thinking_enabled: Option<bool>,
    /// The trusted repo's own instructions (its AGENTS.md files) as a prompt
    /// section, which the window reads and shows as the sidebar's badge. It
    /// asks the user to trust the repo first, so this is absent outside a
    /// trusted one.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub project_instructions: Option<String>,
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
    /// Tools the caller may not have the turn use, and where its commands
    /// run (`rpc_shell::command_policy`): set by the HTTP API, never read
    /// from a request.
    #[serde(skip)]
    #[ts(skip)]
    pub denied_tools: std::collections::HashSet<String>,
    #[serde(skip)]
    #[ts(skip)]
    pub command_reach: crate::agent::CommandReach,
}

fn default_os() -> String {
    std::env::consts::OS.to_string()
}

fn default_shell() -> String {
    if cfg!(windows) {
        "powershell".into()
    } else {
        "bash".into()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct ShellTurnAck {
    pub session_id: String,
    pub turn_id: String,
}

/// What a Shell turn has left for its tab so far. The tab keeps its own
/// thread, so it reads this when the turn ends, whichever way it ends, and
/// later turns are sent what this one read and ran.
#[derive(Clone, Debug, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct ShellTurnOutcome {
    pub turn_id: String,
    /// The messages the turn has added after its opening one, as it wrote
    /// them: each call with its arguments, each result, what the user said
    /// at a checkpoint, and last its answer.
    pub added: Vec<TurnHistoryMessage>,
    /// Which of `added` are the user's own words, by index. The loop's own
    /// prompts to the model are `user` messages too.
    #[ts(type = "Array<number>")]
    pub from_user: Vec<usize>,
    /// The turn is over.
    pub finished: bool,
}

/// A tab's latest turn, for [`ShellTurnService::turn_outcome`].
#[derive(Clone)]
struct TurnRecord {
    turn_id: String,
    transcript: TurnTranscript,
    finished: Arc<AtomicBool>,
}

/// Compute the allowed tool names for a Shell turn given `full_access` and whether
/// the PTY is inside a nested `ssh`/container session.
pub fn shell_allowed_tools(full_access: bool, nested_session: bool) -> HashSet<String> {
    let mut allow = HashSet::from([
        "fs_read_text".to_string(),
        "fs_list_dir".to_string(),
        "code_grep".to_string(),
        "code_glob".to_string(),
        "search_code".to_string(),
        // Looking things up changes nothing here, so Read-only has it too.
        "web_search".to_string(),
        "fetch_url".to_string(),
        "research_url".to_string(),
        "haruspex_docs".to_string(),
        "ask_user_question".to_string(),
        "load_skill".to_string(),
        "read_skill_file".to_string(),
        // The user's own skills folder, after the user has read the text: no
        // file of the project, and nothing in the terminal.
        "create_skill".to_string(),
        "update_skill".to_string(),
        "shell_read".to_string(),
        "shell_snapshot".to_string(),
        "command_output".to_string(),
        "notebook_list".to_string(),
        "notebook_read".to_string(),
        "notebook_search".to_string(),
        "notebook_create".to_string(),
        "notebook_add_card".to_string(),
        "notebook_edit_card".to_string(),
        "notebook_delete_card".to_string(),
    ]);
    if full_access {
        allow.insert("run_command".into());
        allow.insert("shell_input".into());
        allow.insert("shell_interrupt".into());
        allow.insert("command_stop".into());
        if !nested_session {
            allow.insert("fs_write_text".into());
            allow.insert("fs_edit_text".into());
            allow.insert("fs_delete".into());
            allow.insert("fs_move".into());
            allow.insert("write_agents_md".into());
            allow.insert("draw_texture".into());
            allow.insert("make_asset".into());
            allow.insert(COPY_SKILL_FILES_TOOL.into());
        }
    }
    allow
}

/// Orchestrates Shell tab turns backed by [`HaruspexCore`].
pub struct ShellTurnService {
    core: Arc<HaruspexCore>,
    active: ActiveChatTurns,
    /// Each tab's latest turn, by its [`Self::active_key`], kept until its
    /// next one starts.
    turns: Arc<Mutex<HashMap<String, TurnRecord>>>,
    test_descriptor_override: Arc<Mutex<Option<BackendDescriptor>>>,
}

impl ShellTurnService {
    pub fn new(core: Arc<HaruspexCore>) -> Self {
        Self {
            core,
            active: ActiveChatTurns::new(),
            turns: Arc::new(Mutex::new(HashMap::new())),
            test_descriptor_override: Arc::new(Mutex::new(None)),
        }
    }

    /// How many Shell turns run now, every user's.
    pub fn running_turns(&self) -> usize {
        self.active.len()
    }

    pub fn set_test_descriptor(&self, descriptor: Option<BackendDescriptor>) {
        *self.test_descriptor_override.lock_or_recover() = descriptor;
    }

    /// The key a running turn is kept under. A Shell tab with no terminal
    /// names its session after the tab (`shell-Shell 1`), so two users' tabs
    /// can share an id: each user's turns are their own.
    fn active_key(user: Option<&str>, session_id: &str) -> String {
        format!("{}\u{1f}{session_id}", user.unwrap_or(""))
    }

    pub fn cancel_turn(&self, user: Option<&str>, session_id: &str) -> bool {
        self.active.cancel(&Self::active_key(user, session_id))
    }

    /// Steer the running turn. An answer that is being written ends there when
    /// the message `interrupts`: it was said over the reply. The turn then
    /// leaves it for the next one.
    pub fn steer_turn(
        &self,
        user: Option<&str>,
        session_id: &str,
        message: String,
        interrupts: bool,
    ) -> bool {
        self.active
            .steer(&Self::active_key(user, session_id), message, interrupts)
    }

    /// Whether `turn_id` is still the session's running turn.
    pub fn turn_running(&self, user: Option<&str>, session_id: &str, turn_id: &str) -> bool {
        self.active
            .is_running(&Self::active_key(user, session_id), turn_id)
    }

    /// What the latest turn of `user`'s tab `session_id` has left so far.
    /// `None` before its first turn in this run of the app.
    pub fn turn_outcome(&self, user: Option<&str>, session_id: &str) -> Option<ShellTurnOutcome> {
        let key = Self::active_key(user, session_id);
        let record = self.turns.lock_or_recover().get(&key).cloned()?;
        // Read first: a turn that is over has added all it will.
        let finished = record.finished.load(Ordering::Acquire);
        Some(ShellTurnOutcome {
            turn_id: record.turn_id,
            added: record
                .transcript
                .appended()
                .iter()
                .map(history_message)
                .collect(),
            from_user: record.transcript.from_user(),
            finished,
        })
    }

    /// Whether any turn of `user`'s is running.
    pub fn user_busy(&self, user: &str) -> bool {
        let prefix = Self::active_key(Some(user), "");
        self.active.any_where(|key| key.starts_with(&prefix))
    }

    /// Cancel every turn of `user`'s, in a terminal or not. Returns how many.
    pub fn cancel_user(&self, user: &str) -> usize {
        let prefix = Self::active_key(Some(user), "");
        self.turns
            .lock_or_recover()
            .retain(|key, _| !key.starts_with(&prefix));
        self.active.cancel_where(|key| key.starts_with(&prefix))
    }

    fn descriptor_for(&self, host: &HostTurnOptions) -> BackendDescriptor {
        if let Some(d) = self.test_descriptor_override.lock_or_recover().clone() {
            return d;
        }
        host.descriptor(&self.core.db, self.core.secrets.as_ref())
    }

    pub fn send_turn(
        &self,
        req: ShellSendTurnRequest,
        interaction: Option<Arc<dyn InteractionDelegate>>,
    ) -> Result<ShellTurnAck, String> {
        self.send_turn_as_host(req, interaction, None, HostTurnOptions::default())
    }

    /// Start a Shell turn for the Desktop window: with its own external
    /// delegate (the window, and the tools it hosts) and what only it decides.
    pub fn send_turn_as_host(
        &self,
        req: ShellSendTurnRequest,
        interaction: Option<Arc<dyn InteractionDelegate>>,
        external: Option<Arc<dyn ExternalToolDelegate>>,
        host: HostTurnOptions,
    ) -> Result<ShellTurnAck, String> {
        let turn_id = format!("shell-turn-{}", uuid::Uuid::new_v4());
        let key = Self::active_key(req.user_id.as_deref(), &req.session_id);
        let (cancel, steering) = self.active.register(&key, turn_id.clone());

        let descriptor = self.descriptor_for(&host);
        let nested = req
            .terminal_state
            .as_ref()
            .and_then(detect_nested_session)
            .is_some();
        let mut allowed = shell_allowed_tools(req.full_access, nested);
        // The MCP tools Settings → MCP servers allows this tab: as the window
        // decided, or as it would have.
        let scope = self.core.scopes.get(req.user_id.as_deref())?;
        let mcp_tools = host.mcp_tools.clone().unwrap_or_else(|| {
            turn_mcp_tools(
                &self.core.db,
                self.core.tools.mcp_bridge().as_deref(),
                &McpTurnScope::Shell {
                    full_access: req.full_access,
                },
                req.user_id.as_deref(),
                &scope.db,
            )
        });
        allowed.extend(mcp_tools.iter().cloned());

        let mut system_prompt = build_shell_system_prompt(&ShellPromptContext {
            tier: descriptor.capability_tier,
            cwd: req.cwd.clone(),
            os_name: req.os_name.clone(),
        });
        let cwd_path = (!req.cwd.trim().is_empty()).then(|| PathBuf::from(&req.cwd));
        let skills = Arc::new(TurnSkills::new(&TurnSkillsFor {
            user_skills: &scope.paths.skills(),
            workdir: cwd_path.as_deref(),
            in_project: req.full_access,
            saves_in_project: req.full_access && !nested,
            db: &self.core.db,
            user: &scope.db,
            tier: descriptor.capability_tier,
        }));
        if let Some(skills_sec) = skills.prompt_section() {
            system_prompt.push_str("\n\n");
            system_prompt.push_str(&skills_sec);
        }
        if let Some(instructions) = req
            .project_instructions
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            system_prompt.push_str("\n\n");
            system_prompt.push_str(instructions);
        }
        system_prompt.push_str("\n\n");
        system_prompt.push_str(&shell_syntax_hint(&req.shell_kind));
        if !req.full_access {
            system_prompt.push_str(
                "\n\nMode: Read-only troubleshooting. Do not mutate files or run commands. Saving \
                 a skill the user asks for is fine: they review it first.",
            );
        } else if nested {
            system_prompt.push_str(
                "\n\nNested remote/container session detected: local file write tools are disabled.",
            );
        }

        let user_content = match req
            .terminal_state
            .as_ref()
            .and_then(build_shell_terminal_note)
        {
            Some(note) => format!("{note}\n\n{}", req.content),
            None => req.content.clone(),
        };

        let offered: Vec<ToolDefinition> =
            self.core
                .tools
                .offered_definitions(&crate::tools::ToolPolicy {
                    tier: descriptor.capability_tier,
                    profile: ToolModeProfile::Shell,
                    allowlist: Some(allowed),
                    ..Default::default()
                });

        let mut cfg = AgentTurnConfig::new(req.session_id.clone(), turn_id.clone(), descriptor);
        cfg.profile = ToolModeProfile::Shell;
        cfg.skills = Some(skills);
        cfg.scope = Some(self.core.scopes.get(req.user_id.as_deref())?);
        if let Some(on) = req.thinking_enabled {
            cfg.thinking_enabled = on;
        }
        cfg.max_response_tokens =
            turn_response_cap_for(&self.core.db, cfg.descriptor.context_size, req.full_access);
        // Settings → Shell → Max steps; none when it is off (the default).
        cfg.max_iterations = step_limit(&self.core.db, SHELL_STEP_LIMIT);
        // A Shell tab names its session after its terminal's id. A session that
        // has no terminal yet (`shell-<name>`) drives none.
        cfg.pty_session = req.session_id.parse().ok();
        cfg.workdir = (!req.cwd.trim().is_empty()).then(|| PathBuf::from(&req.cwd));
        cfg.override_tools = Some(offered);
        cfg.mcp_allowlist = Some(mcp_tools);
        cfg.denied_tools.extend(req.denied_tools.iter().cloned());
        cfg.command_reach = req.command_reach.clone();
        cfg.steering = steering;
        let transcript = TurnTranscript::new();
        let finished = Arc::new(AtomicBool::new(false));
        cfg.transcript = Some(transcript.clone());
        self.turns.lock_or_recover().insert(
            key.clone(),
            TurnRecord {
                turn_id: turn_id.clone(),
                transcript,
                finished: finished.clone(),
            },
        );

        let history = crate::code::turn::thread_history(req.history.unwrap_or_default());
        for summary in &history.system {
            system_prompt.push_str("\n\n");
            system_prompt.push_str(summary);
        }
        let spoken = req.spoken.unwrap_or(false);
        push_spoken_hint(
            &mut system_prompt,
            spoken_hint(&self.core.db, &scope.db, spoken),
        );
        let mut messages = vec![ChatMessage::system(system_prompt)];
        messages.extend(history.messages);
        let images = req.images.unwrap_or_default();
        messages.push(ChatMessage::user(MessageContent::from_user_input(
            user_content,
            &images,
        )));

        let delegate = interaction
            .or_else(|| self.core.desktop_interaction_delegate())
            .unwrap_or_else(|| Arc::new(HeadlessInteractionDelegate));
        let external = external.or_else(|| self.core.external_delegate());
        let core = self.core.clone();
        let active = self.active.clone();
        let tid = turn_id.clone();

        tokio::spawn(async move {
            let _ = core
                .run_agent_turn(cfg, messages, delegate, external, cancel)
                .await;
            finished.store(true, Ordering::Release);
            active.finish(&key, &tid);
        });

        Ok(ShellTurnAck {
            session_id: req.session_id,
            turn_id,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_only_and_nested_sessions_restrict_write_tools() {
        let ro = shell_allowed_tools(false, false);
        assert!(!ro.contains("run_command"));
        assert!(!ro.contains("fs_write_text"));
        assert!(!ro.contains(COPY_SKILL_FILES_TOOL));
        assert!(!ro.contains("write_agents_md"));

        let full = shell_allowed_tools(true, false);
        assert!(full.contains("run_command"));
        assert!(full.contains("fs_write_text"));
        assert!(full.contains(COPY_SKILL_FILES_TOOL));

        let nested = shell_allowed_tools(true, true);
        assert!(nested.contains("run_command"));
        assert!(!nested.contains("fs_write_text"));
        assert!(!nested.contains("fs_edit_text"));
        assert!(!nested.contains(COPY_SKILL_FILES_TOOL));

        // A skill goes in the user's own folder, so every Shell can save one,
        // and every Shell can look things up on the web.
        for allowed in [ro, full, nested] {
            for tool in ["web_search", "fetch_url", "research_url"] {
                assert!(allowed.contains(tool), "{tool}");
            }
            assert!(allowed.contains("create_skill") && allowed.contains("update_skill"));
        }
    }
}
