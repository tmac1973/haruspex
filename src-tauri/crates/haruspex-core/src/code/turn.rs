//! Code tab turn orchestrator on [`HaruspexCore`]: the system prompt with a
//! trusted repository's `AGENTS.md` (16 KB cap), the thread's history, the
//! turn's write guard, steering, and what the turn leaves for its session
//! ([`CodeTurnOutcome`]).

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use crate::agent::response_room::turn_response_cap_for;
use crate::agent::stored::stored_content;
use crate::agent::{
    AgentTurnConfig, ChatMessage, HostTurnOptions, MessageContent, TurnTranscript, WireToolCall,
};
use crate::chat::ActiveChatTurns;
use crate::code::live::TurnKeeper;
use crate::code::subtasks::SubtaskManager;
use crate::code::turn_writes::{CodeFileChange, TurnWriteGuard, TurnWriteGuardOptions};
use crate::core::HaruspexCore;
use crate::inference::BackendDescriptor;
use crate::prompts::{
    build_code_system_prompt, push_spoken_hint, spoken_hint, CodePromptContext, DeployNote, PushBy,
};
use crate::settings::get_section_value;
use crate::settings::step_limit::{clamp_step_limit, step_limit_for, CODE_STEP_LIMIT};
use crate::sync_util::LockExt;
use crate::tools::deploy::DeployCaller;
use crate::tools::mcp::access::{code_session_servers, turn_mcp_tools, McpTurnScope};
use crate::tools::native::draw_texture::{DRAW_TEXTURE_PROMPT, DRAW_TEXTURE_TOOL};
use crate::tools::native::make_asset::{MAKE_ASSET_PROMPT, MAKE_ASSET_TOOL};
use crate::tools::native::model_3d_gen::{GENERATE_3D_MODEL, RIG_3D_MODEL};
use crate::tools::native::skill_copy::COPY_SKILL_FILES_TOOL;
use crate::tools::native::todo::{TODO_WRITE, TODO_WRITE_PROMPT};
use crate::tools::turn_skills::{TurnSkills, TurnSkillsFor};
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
pub(crate) fn history_from_stored_thread(items: Vec<serde_json::Value>) -> Vec<TurnHistoryMessage> {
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
    /// The session's title, as another session in the folder is told who
    /// has it.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub title: Option<String>,
    /// The index of the turn's opening message in the session's thread. The
    /// files the turn changes are saved under it, for Rewind. Without it the
    /// turn keeps none.
    #[serde(default)]
    #[ts(optional = nullable, type = "number")]
    pub checkpoint_at: Option<i64>,
    /// What to name a session that has no name yet, once this turn ends:
    /// the first message, or the skill it ran
    /// (`code::session_title`). Core names it, so a page that closed
    /// mid-turn still gets one.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub name_from: Option<String>,
    /// The reply is read aloud: the turn is told to write it to be heard
    /// (`prompts::spoken`). Absent: it isn't.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub spoken: Option<bool>,
    /// The message as the session's thread shows it, when `content` says
    /// more (what the session has to tell the model first).
    #[serde(default)]
    #[ts(optional = nullable)]
    pub shown: Option<String>,
    /// The server user the turn is for, set from the caller by the HTTP API
    /// and never read from a request: the turn's events are stamped with it.
    #[serde(skip)]
    #[ts(skip)]
    pub user_id: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct CodeTurnAck {
    pub session_id: String,
    pub turn_id: String,
}

/// What a Code turn has left for its session so far. The session keeps its
/// own thread, so it reads this while the turn runs (to save each step) and
/// when it ends, whichever way it ends.
#[derive(Clone, Debug, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct CodeTurnOutcome {
    pub turn_id: String,
    /// The messages the turn has added after its opening one, as it wrote
    /// them: each call with its arguments, each result, steering the model
    /// was given, and last its answer.
    pub added: Vec<TurnHistoryMessage>,
    /// Which of `added` are the user's own words (steering), by index. The
    /// loop's own prompts to the model are `user` messages too.
    #[ts(type = "Array<number>")]
    pub from_user: Vec<usize>,
    /// The files its tools have changed, in the order they changed them.
    pub file_changes: Vec<CodeFileChange>,
    /// The turn is over.
    pub finished: bool,
    /// Why a finished turn stopped short of an answer of its own accord
    /// (`max_iterations`, `stuck: …`). `None` for one that simply ended.
    #[ts(optional = nullable)]
    pub stop_reason: Option<String>,
    /// Why a finished turn failed, or that it was stopped.
    #[ts(optional = nullable)]
    pub error: Option<String>,
    /// Steering sent too late for the model to see it, as stored content, for
    /// the session to hand back to the user.
    pub undelivered_steering: Vec<String>,
    /// It was stopped by another turn starting in the session.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub replaced: bool,
}

/// One message the loop appended, as a session's thread stores it.
pub(crate) fn history_message(message: &ChatMessage) -> TurnHistoryMessage {
    TurnHistoryMessage {
        role: message.role.clone(),
        content: stored_content(&message.content),
        tool_calls: message.tool_calls.clone().filter(|calls| !calls.is_empty()),
        tool_call_id: message.tool_call_id.clone(),
    }
}

/// How a turn ended.
#[derive(Clone, Default)]
pub(crate) struct TurnEnd {
    stop_reason: Option<String>,
    pub(crate) error: Option<String>,
    undelivered_steering: Vec<String>,
}

/// A session's latest turn, for [`CodeTurnService::turn_outcome`].
#[derive(Clone)]
pub(crate) struct TurnRecord {
    pub(crate) turn_id: String,
    /// The server user whose turn it is.
    user: Option<String>,
    /// The message it opened with, as stored content, and where that is in
    /// the session's thread.
    pub(crate) opening: String,
    pub(crate) at: Option<i64>,
    /// No page started it (`code::notice`).
    pub(crate) notice: bool,
    transcript: TurnTranscript,
    guard: Arc<TurnWriteGuard>,
    /// Set when the turn is over.
    pub(crate) end: Arc<Mutex<Option<TurnEnd>>>,
    /// Turns true when the turn is over, for [`CodeTurnService::wait_for_turn`].
    done: tokio::sync::watch::Receiver<bool>,
    /// The turn that stopped this one by starting.
    replaced: Arc<AtomicBool>,
}

/// Whether a turn's `error` says it was stopped, rather than that it failed.
pub(crate) fn was_stopped(error: &str) -> bool {
    error.to_lowercase().contains("cancel")
}

impl TurnRecord {
    pub(crate) fn outcome(&self) -> CodeTurnOutcome {
        let end = self.end.lock_or_recover().clone();
        CodeTurnOutcome {
            turn_id: self.turn_id.clone(),
            added: self
                .transcript
                .appended()
                .iter()
                .map(history_message)
                .collect(),
            from_user: self.transcript.from_user(),
            file_changes: self.guard.changes(),
            finished: end.is_some(),
            stop_reason: end.as_ref().and_then(|e| e.stop_reason.clone()),
            error: end.as_ref().and_then(|e| e.error.clone()),
            undelivered_steering: end.map(|e| e.undelivered_steering).unwrap_or_default(),
            replaced: self.replaced.load(Ordering::Acquire),
        }
    }
}

/// Read `AGENTS.md` from `repo_root` if present, capped at `AGENTS_MD_MAX_BYTES` (16 KB)
/// on a valid UTF-8 boundary.
pub fn load_agents_md(repo_root: &Path) -> Option<String> {
    // On a WSL share an `AGENTS.md` that links to `CLAUDE.md` is followed in
    // the distro: Windows can't read through a Linux symlink.
    let path = crate::wsl_path::follow_share_link(&repo_root.join("AGENTS.md"));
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

/// A session's saved model (`code_sessions.backend`), as the window reads it;
/// None for the Settings model, or for one that no longer parses.
fn session_backend(raw: Option<&str>) -> Option<crate::inference::BackendOverride> {
    let backend: crate::inference::BackendOverride = serde_json::from_str(raw?).ok()?;
    (!backend.base_url.trim().is_empty()).then_some(backend)
}

/// Settings → Code → Subtasks is Off.
pub(crate) fn subtasks_off(db: &crate::db::InstanceDb) -> bool {
    get_section_value(db, crate::settings::section_for_app_key("codeSubtasks"))
        .ok()
        .flatten()
        .and_then(|section| section.get("codeSubtasks").cloned())
        .is_some_and(|v| v.as_str() == Some("off"))
}

/// Whether the helper that owns `tool` is on for a session: its own choice,
/// else Settings → Code → Helpers.
fn helper_offered(
    db: &crate::db::InstanceDb,
    user: &crate::db::UserDb,
    session_id: &str,
    tool: &str,
) -> bool {
    use crate::tools::settings_gates::{code_helpers_switched_off, session_helpers};
    let chosen = session_helpers(user, session_id);
    !code_helpers_switched_off(db, Some(user), chosen.as_deref(), |_| false).contains(&tool)
}

/// Settings → Code → Files outside the folder: whether a session that hasn't
/// chosen for itself lets its file tools reach outside its folder.
pub(crate) fn outside_folder_default(db: &crate::db::InstanceDb) -> bool {
    get_section_value(
        db,
        crate::settings::section_for_app_key("codeOutsideFolder"),
    )
    .ok()
    .flatten()
    .and_then(|section| section.get("codeOutsideFolder").cloned())
    .is_some_and(|v| v.as_bool() == Some(true))
}

/// Whether a session's file tools may reach outside its folder: its own
/// choice, else Settings → Code.
pub(crate) fn outside_folder_for(
    db: &crate::db::InstanceDb,
    row: Option<&crate::db::CodeSessionRow>,
) -> bool {
    row.and_then(|row| row.outside_folder)
        .unwrap_or_else(|| outside_folder_default(db))
}

/// What a turn let out of its folder is told.
pub(crate) const OUTSIDE_FOLDER_LINE: &str = "Your file tools are not limited to this folder: the user lets you read and write files anywhere on this computer by absolute path. Work in the project unless the task needs a file elsewhere.";

/// What a worktree fork's turn is told about its folder; None for a session
/// with no worktree of its own.
fn worktree_note(
    db: &crate::db::UserDb,
    row: &crate::db::CodeSessionRow,
    repo_root: &str,
) -> Option<crate::prompts::code::WorktreeNote> {
    let top = row.worktree.as_deref()?;
    let folder = crate::wsl_path::session_folder(top, row.wsl_distro.as_deref()).ok()?;
    let source = row
        .forked_from
        .as_deref()
        .and_then(|id| db.load_code_session(id).ok())
        .map(|source| source.root)
        .filter(|root| root != repo_root);
    Some(crate::prompts::code::WorktreeNote {
        branch: checked_out_branch(&folder),
        source,
    })
}

/// The branch checked out in the git folder `dir`, from its `HEAD`; None
/// when it is detached or no repository. A worktree's `.git` is a file that
/// names its git directory (a Linux path in a WSL distro, reached through
/// the distro's share).
fn checked_out_branch(dir: &Path) -> Option<String> {
    let dot_git = dir.join(".git");
    let git_dir = if dot_git.is_file() {
        let text = std::fs::read_to_string(&dot_git).ok()?;
        let target = text.trim().strip_prefix("gitdir:")?.trim().to_string();
        match crate::wsl_path::parse_wsl_unc(&dir.to_string_lossy()) {
            Some((distro, _)) if target.starts_with('/') => {
                crate::wsl_path::share_path(&distro, &target)
            }
            _ => dir.join(target),
        }
    } else {
        dot_git
    };
    let head = std::fs::read_to_string(git_dir.join("HEAD")).ok()?;
    head.trim()
        .strip_prefix("ref: refs/heads/")
        .map(str::to_string)
}

/// Turns by their session.
pub(crate) type TurnRecords = Arc<Mutex<std::collections::HashMap<String, TurnRecord>>>;

/// Orchestrates Code tab turns and subtasks backed by [`HaruspexCore`].
pub struct CodeTurnService {
    core: Arc<HaruspexCore>,
    active: ActiveChatTurns,
    /// Each session's latest turn, kept until its next one starts.
    turns: TurnRecords,
    /// Each session's last turn that another one stopped by starting, for
    /// the page that sent it to read what it did.
    replaced: TurnRecords,
    subtasks: SubtaskManager,
    test_descriptor_override: Arc<Mutex<Option<BackendDescriptor>>>,
    /// Where notice turns' prompts go (`code::notice_prompts`).
    notice_prompts: crate::code::notice_prompts::NoticePrompts,
    /// Notice turns core saved that no page has read yet (`code::notice`).
    unseen: crate::code::notice::UnseenTurns,
    /// Background subtasks' notices a page has taken (`code::live`).
    notices_taken: Mutex<std::collections::HashSet<(String, String)>>,
    /// How long a page has to save the turn it sent (`code::live`).
    save_wait: Mutex<std::time::Duration>,
}

impl CodeTurnService {
    pub fn new(core: Arc<HaruspexCore>) -> Self {
        Self {
            core,
            active: ActiveChatTurns::new(),
            turns: Default::default(),
            replaced: Default::default(),
            subtasks: SubtaskManager::new(),
            test_descriptor_override: Arc::new(Mutex::new(None)),
            notice_prompts: Default::default(),
            unseen: Default::default(),
            notices_taken: Default::default(),
            save_wait: Mutex::new(crate::code::live::SAVE_WAIT),
        }
    }

    pub(crate) fn notice_prompts(&self) -> &crate::code::notice_prompts::NoticePrompts {
        &self.notice_prompts
    }

    pub(crate) fn unseen_turns(&self) -> &crate::code::notice::UnseenTurns {
        &self.unseen
    }

    pub(crate) fn notices_taken(&self) -> &Mutex<std::collections::HashSet<(String, String)>> {
        &self.notices_taken
    }

    /// `session_id`'s latest turn, running or over.
    pub(crate) fn latest_turn(&self, session_id: &str) -> Option<TurnRecord> {
        self.turns.lock_or_recover().get(session_id).cloned()
    }

    pub(crate) fn core(&self) -> &Arc<HaruspexCore> {
        &self.core
    }

    /// How many Code turns run now, every user's.
    pub fn running_turns(&self) -> usize {
        self.active.len()
    }

    pub fn set_test_descriptor(&self, descriptor: Option<BackendDescriptor>) {
        *self.test_descriptor_override.lock_or_recover() = descriptor;
    }

    pub fn set_test_save_wait(&self, wait: std::time::Duration) {
        *self.save_wait.lock_or_recover() = wait;
    }

    pub fn subtasks(&self) -> &SubtaskManager {
        &self.subtasks
    }

    /// What `session_id`'s latest turn has left so far. `None` before its
    /// first turn in this run of the app.
    pub fn turn_outcome(&self, session_id: &str) -> Option<CodeTurnOutcome> {
        Some(self.latest_turn(session_id)?.outcome())
    }

    /// What turn `turn_id` of `session_id` has left so far: its latest, or
    /// the one that turn stopped by starting. None for any other.
    pub fn outcome_of(&self, session_id: &str, turn_id: &str) -> Option<CodeTurnOutcome> {
        let of = |turns: &TurnRecords| {
            let turns = turns.lock_or_recover();
            let record = turns.get(session_id).filter(|r| r.turn_id == turn_id)?;
            Some(record.clone())
        };
        Some(of(&self.turns).or_else(|| of(&self.replaced))?.outcome())
    }

    /// Whether `session_id`'s latest turn, running or over, is `user`'s: what
    /// a caller who isn't the host must be to read, steer or stop it.
    pub fn turn_belongs_to(&self, user: Option<&str>, session_id: &str) -> bool {
        self.turns
            .lock_or_recover()
            .get(session_id)
            .is_some_and(|r| r.user.as_deref() == user)
    }

    /// What turn `turn_id` of `session_id` left, once it is over. None when
    /// the session's latest turn is another one.
    pub async fn wait_for_turn(&self, session_id: &str, turn_id: &str) -> Option<CodeTurnOutcome> {
        let record = self
            .turns
            .lock_or_recover()
            .get(session_id)
            .filter(|r| r.turn_id == turn_id)
            .cloned()?;
        let mut done = record.done.clone();
        // An error here is the sender gone, which only happens once it said so.
        let _ = done.wait_for(|over| *over).await;
        Some(record.outcome())
    }

    /// Whether `turn_id` is still the latest turn `session_id` has had.
    pub fn is_latest_turn(&self, session_id: &str, turn_id: &str) -> bool {
        self.turns
            .lock_or_recover()
            .get(session_id)
            .is_some_and(|r| r.turn_id == turn_id)
    }

    /// Whether the latest turn `session_id` has had is over because someone
    /// stopped it.
    pub fn last_turn_stopped(&self, session_id: &str) -> bool {
        self.turns
            .lock_or_recover()
            .get(session_id)
            .and_then(|r| r.end.lock_or_recover().as_ref()?.error.clone())
            .is_some_and(|e| was_stopped(&e))
    }

    pub fn steer_turn(&self, session_id: &str, message: String) -> bool {
        self.steer_turn_with_images(session_id, message, &[], false)
    }

    /// Steer the running turn with a message and the pictures attached to it.
    /// An answer that is being written ends there when the message `interrupts`:
    /// it was said over the reply. The turn then leaves it for the next one.
    pub fn steer_turn_with_images(
        &self,
        session_id: &str,
        message: String,
        images: &[String],
        interrupts: bool,
    ) -> bool {
        self.active.steer(
            session_id,
            crate::agent::MessageContent::from_user_input(message, images),
            interrupts,
        )
    }

    pub fn cancel_turn(&self, session_id: &str) -> bool {
        self.active.cancel(session_id)
    }

    /// Whether a turn is running in the session now.
    pub fn session_busy(&self, session_id: &str) -> bool {
        self.active.has_turn(session_id)
    }

    pub fn cancel_subtask(&self, subtask_id: &str) -> bool {
        self.subtasks.cancel_subtask(subtask_id)
    }

    /// Which of `ids` are running subtasks of a session whose turn is
    /// `user`'s.
    pub fn live_subtasks_of(&self, user: Option<&str>, ids: &[String]) -> Vec<String> {
        self.live_subtasks(ids)
            .into_iter()
            .filter(|id| {
                crate::code::subtasks::subtask_session(id)
                    .is_some_and(|session| self.turn_belongs_to(user, &session))
            })
            .collect()
    }

    /// Stop a subtask of one of `user`'s sessions. False when they have none
    /// running under this id.
    pub fn cancel_subtask_of(&self, user: Option<&str>, subtask_id: &str) -> bool {
        !self
            .live_subtasks_of(user, &[subtask_id.to_string()])
            .is_empty()
            && self.cancel_subtask(subtask_id)
    }

    /// Which of `ids` are subtasks that still run.
    pub fn live_subtasks(&self, ids: &[String]) -> Vec<String> {
        self.subtasks.live_subtasks(ids)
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
            Default::default(),
        )
    }

    pub fn send_turn_with_denied_tools(
        &self,
        req: CodeSendTurnRequest,
        interaction: Option<Arc<dyn InteractionDelegate>>,
        external: Option<Arc<dyn ExternalToolDelegate>>,
        denied_tools: std::collections::HashSet<String>,
        command_reach: crate::agent::CommandReach,
    ) -> Result<CodeTurnAck, String> {
        self.start_turn(
            req,
            interaction,
            external,
            (denied_tools, command_reach),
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
        self.start_turn(req, interaction, external, Default::default(), host)
    }

    pub(crate) fn start_turn(
        &self,
        req: CodeSendTurnRequest,
        interaction: Option<Arc<dyn InteractionDelegate>>,
        external: Option<Arc<dyn ExternalToolDelegate>>,
        (denied_tools, command_reach): (
            std::collections::HashSet<String>,
            crate::agent::CommandReach,
        ),
        host: HostTurnOptions,
    ) -> Result<CodeTurnAck, String> {
        let scope = self.core.scopes.get(req.user_id.as_deref())?;
        let turn_id = format!("code-turn-{}", uuid::Uuid::new_v4());
        let user = req.user_id.as_deref();
        let others = |r: &TurnRecord| r.user.as_deref() != user;
        if self
            .turns
            .lock_or_recover()
            .get(&req.session_id)
            .is_some_and(others)
        {
            return Err(crate::chat::steering::NOT_YOURS.to_string());
        }
        // Before it is stopped: its page asks why as soon as it is.
        if let Some(running) = self
            .latest_turn(&req.session_id)
            .filter(|r| r.end.lock_or_recover().is_none())
        {
            running.replaced.store(true, Ordering::Release);
            self.replaced
                .lock_or_recover()
                .insert(req.session_id.clone(), running);
        }
        let (cancel, steering) =
            self.active
                .register_for(user, &req.session_id, turn_id.clone())?;

        let mut denied_tools = denied_tools;
        // A session that only reads has no tool that writes a file. It keeps
        // `run_command`, and is asked about each command (`approve_command`).
        if req.read_only {
            for t in [
                "fs_write_text",
                "fs_edit_text",
                "fs_delete",
                DRAW_TEXTURE_TOOL,
                MAKE_ASSET_TOOL,
                GENERATE_3D_MODEL,
                RIG_3D_MODEL,
                COPY_SKILL_FILES_TOOL,
                "create_skill",
                "update_skill",
                "write_agents_md",
            ] {
                denied_tools.insert(t.to_string());
            }
        }
        // Settings → Code → Subtasks → Off: no sub-agents.
        if subtasks_off(&self.core.db) {
            denied_tools.insert("delegate".to_string());
        }
        // `delegate_3d`: only with a 3D delegate model set, and it writes.
        let delegate_3d = crate::code::delegate_3d::offered_backend(
            &self.core.db,
            &scope.db,
            &req.session_id,
            req.read_only,
        );
        if delegate_3d.is_none() {
            denied_tools.insert(crate::code::delegate_3d::DELEGATE_3D.to_string());
        }

        let row = scope.db.load_code_session(&req.session_id).ok();
        // The session's own model, when the host gave none: a turn core
        // starts itself (a task's notice, a browser's) runs on it too.
        let mut host = host;
        if host.backend.is_none() {
            host.backend = row
                .as_ref()
                .and_then(|r| session_backend(r.backend.as_deref()));
        }
        let descriptor = self.descriptor_for(&host);
        // A WSL session's folder is a Linux path in its distro (the stored
        // row says which); its tools reach it through the distro's share.
        let wsl_distro = row.as_ref().and_then(|row| row.wsl_distro.clone());
        let repo_path = match crate::wsl_path::session_folder(&req.repo_root, wsl_distro.as_deref())
        {
            Ok(path) => path,
            Err(e) => {
                self.active.finish(&req.session_id, &turn_id);
                return Err(e);
            }
        };
        // The repository's own instructions reach the turn only once the user
        // has said yes to them.
        let agents_md = crate::tools::turn_skills::trusted_project_root(
            Some(&self.core.db),
            Some(&scope.db),
            &repo_path,
        )
        .and_then(|_| load_agents_md(&repo_path));
        let mut system_prompt = build_code_system_prompt(&CodePromptContext {
            tier: descriptor.capability_tier,
            repo_root: req.repo_root.clone(),
            agents_md,
            wsl_distro: wsl_distro.clone(),
            worktree: row
                .as_ref()
                .and_then(|row| worktree_note(&scope.db, row, &req.repo_root)),
            powershell: self
                .core
                .tools
                .command_host()
                .and_then(|host| host.powershell(&repo_path)),
        });
        let skills = Arc::new(TurnSkills::new(&TurnSkillsFor {
            user_skills: &scope.paths.skills(),
            workdir: Some(&repo_path),
            in_project: true,
            saves_in_project: !req.read_only,
            db: &self.core.db,
            user: &scope.db,
            tier: descriptor.capability_tier,
        }));
        if let Some(skills_sec) = skills.prompt_section() {
            system_prompt.push_str("\n\n");
            system_prompt.push_str(&skills_sec);
        }
        let extra_instructions = req
            .custom_instructions
            .clone()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                crate::settings::personal::value_for(
                    &self.core.db,
                    &scope.db,
                    "codeCustomSystemPrompt",
                )
                .and_then(|v| v.as_str().map(String::from))
                .filter(|s| !s.trim().is_empty())
            });
        if let Some(extra) = extra_instructions {
            system_prompt.push_str("\n\n");
            system_prompt.push_str(&extra);
        }
        // Settings → Code → Subtasks: what `delegate` is for, and a nudge
        // toward it for a message of several numbered asks.
        if !denied_tools.contains("delegate") && self.core.tools.has_tool("delegate") {
            system_prompt.push_str("\n\n");
            let write = crate::code::subtasks::offers_write(&self.core.db, req.read_only);
            system_prompt.push_str(&crate::code::subtasks::subtasks_prompt_section(write));
            if let Some(hint) = crate::code::subtasks::delegation_hint(&req.content, write) {
                system_prompt.push_str("\n\n");
                system_prompt.push_str(&hint);
            }
        }
        // The 3D helper's line for `delegate_3d`, naming its model.
        if let Some(backend) = delegate_3d.as_ref().filter(|_| {
            self.core
                .tools
                .has_tool(crate::code::delegate_3d::DELEGATE_3D)
        }) {
            system_prompt.push_str("\n\n3D DELEGATE:\n");
            system_prompt.push_str(&crate::code::delegate_3d::delegate_3d_prompt_line(backend));
        }
        let offers = |tool: &str| helper_offered(&self.core.db, &scope.db, &req.session_id, tool);
        if offers(TODO_WRITE) {
            system_prompt.push_str("\n\nTO-DO LIST:\n");
            system_prompt.push_str(TODO_WRITE_PROMPT);
        }
        // These two write files, which a session that only reads may not.
        let offers = |tool: &str| !req.read_only && offers(tool);
        if offers(DRAW_TEXTURE_TOOL) {
            system_prompt.push_str("\n\nTEXTURES:\n");
            system_prompt.push_str(DRAW_TEXTURE_PROMPT);
        }
        // The host has it only while an image model is set up.
        if self.core.tools.has_tool(MAKE_ASSET_TOOL) && offers(MAKE_ASSET_TOOL) {
            system_prompt.push_str("\n\nSPRITES AND ICONS:\n");
            system_prompt.push_str(MAKE_ASSET_PROMPT);
        }
        if req.read_only {
            system_prompt.push_str(
                "\n\nThis session is READ-ONLY: it shares its folder with another session, so you cannot write or edit files. Read, search and research; when a change is wanted, describe it (or show the diff) instead of making it. Every run_command needs the user's approval.",
            );
        }

        // Settings → General → Load tools when needed: the families it holds
        // back are named here, for `load_tools`.
        // Settings → MCP servers: as the window decided, or as it would have.
        let mcp_tools = host.mcp_tools.clone().unwrap_or_else(|| {
            let mcp_scope = McpTurnScope::Code {
                servers: code_session_servers(row.as_ref().and_then(|r| r.mcp_servers.as_deref())),
                read_only: req.read_only,
            };
            turn_mcp_tools(
                &self.core.db,
                self.core.tools.mcp_bridge().as_deref(),
                &mcp_scope,
                req.user_id.as_deref(),
                &scope.db,
            )
        });
        let defer_tools = crate::agent::deferred::turn_defers_tools(&self.core.db, &descriptor);
        if defer_tools {
            let mut families = crate::agent::deferred::held_back_families(
                &self.core.db,
                Some(&scope.db),
                &self.core.tools,
                descriptor.capability_tier,
                Some(true),
            );
            // Each MCP server is a family of its own on a turn that defers.
            families.extend(crate::agent::deferred::held_back_mcp_families(
                &self.core.tools,
                &mcp_tools,
            ));
            if let Some(line) = crate::prompts::deferred_families_line(&families) {
                system_prompt.push_str("\n\n");
                system_prompt.push_str(&line);
            }
        }

        let mut cfg = AgentTurnConfig::new(req.session_id.clone(), turn_id.clone(), descriptor);
        cfg.profile = ToolModeProfile::Code;
        cfg.skills = Some(skills);
        cfg.scope = Some(scope.clone());
        let turn_user = req.user_id.clone();
        cfg.defer_tools = Some(defer_tools);
        cfg.read_only = req.read_only;
        cfg.workdir = Some(repo_path.clone());
        if let Some(on) = req.thinking_enabled {
            cfg.thinking_enabled = on;
        }
        if let Some(eff) = req.reasoning_effort {
            cfg.reasoning_effort = eff;
        }
        // It writes whole files, and a reasoning model thinks in the same room.
        cfg.max_response_tokens =
            turn_response_cap_for(&self.core.db, cfg.descriptor.context_size, true);
        // A request that names no limit takes Settings → Code's: none when it
        // is off (the default), as the window's own turns do.
        cfg.max_iterations = match req.max_iterations {
            Some(max_it) => Some(clamp_step_limit(max_it)),
            None => step_limit_for(&self.core.db, &scope.db, CODE_STEP_LIMIT),
        };
        if let Some(line) = crate::prompts::step_limit_line(cfg.max_iterations) {
            system_prompt.push_str("\n\n");
            system_prompt.push_str(line);
        }
        cfg.denied_tools = denied_tools;
        cfg.command_reach = command_reach;
        // Settings → Code → Files outside the folder, or the session's own
        // switch. Never for a server user held to their folders.
        cfg.outside_folder = outside_folder_for(&self.core.db, row.as_ref());
        if cfg.reaches_outside_folder() {
            system_prompt.push_str("\n\n");
            system_prompt.push_str(OUTSIDE_FOLDER_LINE);
        }
        cfg.mcp_allowlist = Some(mcp_tools);
        cfg.steering = steering.clone();

        let transcript = TurnTranscript::new();
        let guard = Arc::new(TurnWriteGuard::new(
            self.core.code_write_host(),
            TurnWriteGuardOptions {
                session_id: req.session_id.clone(),
                title: req.title.clone().unwrap_or_default(),
                // A turn no window started is the core's own, for as long as it runs.
                owner: host.window.clone().unwrap_or_else(|| "core".into()),
                folder: repo_path.clone(),
                turn_at: req.checkpoint_at,
                user: Some(scope.db.clone()),
            },
        ));
        let end: Arc<Mutex<Option<TurnEnd>>> = Arc::new(Mutex::new(None));
        let (done_tx, done) = tokio::sync::watch::channel(false);
        cfg.transcript = Some(transcript.clone());
        cfg.write_guard = Some(guard.clone());
        let record = TurnRecord {
            turn_id: turn_id.clone(),
            user: req.user_id.clone(),
            opening: stored_content(&MessageContent::from_user_input(
                req.shown.clone().unwrap_or_else(|| req.content.clone()),
                req.images.as_deref().unwrap_or_default(),
            )),
            at: req.checkpoint_at,
            notice: host.notice,
            transcript,
            guard: guard.clone(),
            end: end.clone(),
            done,
            replaced: Default::default(),
        };
        self.turns
            .lock_or_recover()
            .insert(req.session_id.clone(), record.clone());

        let prior: Vec<TurnHistoryMessage> = match req.history {
            Some(h) if !h.is_empty() => h,
            _ => scope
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
        let spoken = req.spoken.unwrap_or(false);
        push_spoken_hint(
            &mut system_prompt,
            spoken_hint(&self.core.db, &scope.db, spoken),
        );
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

        let naming = req
            .name_from
            .clone()
            .filter(|t| !t.trim().is_empty())
            .map(|from| (cfg.descriptor.clone(), from));
        let delegate = interaction
            .or_else(|| self.core.desktop_interaction_delegate())
            .unwrap_or_else(|| Arc::new(HeadlessInteractionDelegate));
        let core = self.core.clone();
        let active = self.active.clone();
        let sid = req.session_id.clone();
        let tid = turn_id.clone();
        scope.events.tape_start(&sid, &tid);
        let keeper = TurnKeeper {
            scope: scope.clone(),
            turns: self.turns.clone(),
            unseen: self.unseen.clone(),
            session_id: sid.clone(),
            record,
            wait: *self.save_wait.lock_or_recover(),
        };
        keeper.started();

        let caller = DeployCaller::new(&sid, req.user_id.as_deref(), Some(&repo_path));
        let deploy = core.tools.deploy_host();
        let user_db = scope.db.clone();
        tokio::spawn(async move {
            if let Some(deploy) = deploy {
                if let Some(note) = deploy.note(&caller).await {
                    tell_deploy(&core, &user_db, &note, &caller, &mut cfg, &mut messages);
                }
            }
            // What the turn had added when it ended is in its transcript,
            // however it ended.
            let result = core
                .run_agent_turn(cfg, messages, delegate, external, cancel)
                .await;
            guard.finish().await;
            let (stop_reason, error) = match result {
                Ok(done) => (done.stop_reason, None),
                Err(e) => (None, Some(e.to_string())),
            };
            // However the turn ended: a turn that failed still had a first
            // message, and the call falls back to it.
            if let Some((descriptor, from)) = naming {
                tokio::spawn(crate::code::session_title::name_session(
                    core.clone(),
                    descriptor,
                    sid.clone(),
                    from,
                    turn_user,
                ));
            }
            *end.lock_or_recover() = Some(TurnEnd {
                stop_reason,
                error,
                undelivered_steering: steering.drain_all().iter().map(stored_content).collect(),
            });
            active.finish(&sid, &tid);
            keeper.scope.events.tape_end(&sid, &tid);
            let _ = done_tx.send(true);
            keeper.settle().await;
        });

        Ok(CodeTurnAck {
            session_id: req.session_id,
            turn_id,
        })
    }
}

/// Tell a turn of the app its project deploys to, and give it that server's
/// tools, also when the session has a server list of its own without it.
fn tell_deploy(
    core: &HaruspexCore,
    user_db: &crate::db::UserDb,
    note: &DeployNote,
    caller: &DeployCaller,
    cfg: &mut AgentTurnConfig,
    messages: &mut [ChatMessage],
) {
    let mut note = note.clone();
    // Its git has a token, but nothing in this turn can run git: an admin in a
    // browser while remote shell access is off.
    if note.push == PushBy::Git && !cfg.is_tool_permitted("run_command") {
        note.push = PushBy::Tool;
    }
    if note.push == PushBy::Tool && cfg.read_only {
        note.push = PushBy::Nobody;
    }
    cfg.deploy_push = note.push == PushBy::Tool;
    let mut say = crate::prompts::code::deploy_note(&note);
    let mine = McpTurnScope::Code {
        servers: Some(vec![note.server_id.clone()]),
        read_only: cfg.read_only,
    };
    let bridge = core.tools.mcp_bridge();
    let tools = turn_mcp_tools(
        &core.db,
        bridge.as_deref(),
        &mine,
        caller.user_id.as_deref(),
        user_db,
    );
    let on = cfg.mcp_allowlist.get_or_insert_with(Default::default);
    let known = tools.iter().any(|t| on.contains(t));
    if !known && cfg.defer_tools == Some(true) {
        let families = crate::agent::deferred::held_back_mcp_families(&core.tools, &tools);
        if let Some(line) = crate::prompts::deferred_families_line(&families) {
            say.push_str("\n\n");
            say.push_str(&line);
        }
    }
    on.extend(tools);
    if let Some(system) = messages.first_mut() {
        // After the opening: what a spoken reply is told stays at the end.
        let text = system.text().to_string();
        let (opening, rest) = text.split_once("\n\n").unwrap_or((&text, ""));
        let whole = [opening, &say, rest].join("\n\n");
        *system = ChatMessage::system(whole.trim_end().to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subtasks_are_off_only_when_settings_say_so() {
        let tmp = tempfile::tempdir().unwrap();
        let db = crate::db::InstanceDb::open(&tmp.path().join("t.db")).unwrap();
        assert!(!subtasks_off(&db), "on by default");
        for (value, off) in [("off", true), ("read", false), ("write", false)] {
            crate::settings::put_section_value(
                &db,
                crate::settings::section_for_app_key("codeSubtasks"),
                &serde_json::json!({ "codeSubtasks": value }),
            )
            .unwrap();
            assert_eq!(subtasks_off(&db), off, "{value}");
        }
    }

    #[test]
    fn a_session_reaches_outside_its_folder_by_its_own_choice_else_settings() {
        let tmp = tempfile::tempdir().unwrap();
        let db = crate::db::InstanceDb::open(&tmp.path().join("t.db")).unwrap();
        let row = db
            .user()
            .create_code_session(tmp.path().to_str().unwrap(), None, None)
            .unwrap();
        assert!(!outside_folder_for(&db, Some(&row)), "off by default");
        crate::settings::put_section_value(
            &db,
            crate::settings::section_for_app_key("codeOutsideFolder"),
            &serde_json::json!({ "codeOutsideFolder": true }),
        )
        .unwrap();
        assert!(outside_folder_for(&db, Some(&row)), "Settings → Code");
        assert!(outside_folder_for(&db, None));
        let own = crate::db::CodeSessionRow {
            outside_folder: Some(false),
            ..row.clone()
        };
        assert!(
            !outside_folder_for(&db, Some(&own)),
            "the session's own wins"
        );
    }

    #[test]
    fn a_sessions_saved_model_is_read_as_the_window_saves_it() {
        let saved = r#"{"baseUrl":"http://compute:3000","modelId":"deepseek-v41","discovered":{"reasoning":null,"sampling":null,"parallel":4}}"#;
        let got = session_backend(Some(saved)).unwrap();
        assert_eq!(got.base_url, "http://compute:3000");
        assert_eq!(got.model_id.as_deref(), Some("deepseek-v41"));

        assert_eq!(session_backend(None), None, "the Settings model");
        assert_eq!(session_backend(Some("not json")), None);
        assert_eq!(
            session_backend(Some(r#"{"baseUrl":" "}"#)),
            None,
            "no server"
        );
    }

    #[test]
    fn the_branch_is_read_from_a_repo_or_a_worktree_head() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        assert_eq!(checked_out_branch(&repo).as_deref(), Some("main"));

        // A worktree's `.git` names its git directory.
        let wt = tmp.path().join("wt");
        let gitdir = repo.join(".git/worktrees/wt");
        std::fs::create_dir_all(&gitdir).unwrap();
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::write(gitdir.join("HEAD"), "ref: refs/heads/fix-build\n").unwrap();
        std::fs::write(wt.join(".git"), format!("gitdir: {}\n", gitdir.display())).unwrap();
        assert_eq!(checked_out_branch(&wt).as_deref(), Some("fix-build"));

        std::fs::write(gitdir.join("HEAD"), "4f1c2d0e\n").unwrap();
        assert_eq!(checked_out_branch(&wt), None, "detached");
        assert_eq!(checked_out_branch(tmp.path()), None, "no repository");
    }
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
