//! Code subtasks: `delegate` hands a self-contained task to a sub-agent that
//! starts with an empty context in the session's folder and hands back a
//! short report, so the parent's context grows by the report rather than by
//! everything the sub-agent read.
//!
//! A read subtask reads, searches and runs commands that only read; any
//! other command is refused without asking. It takes Settings → Code →
//! Subtask steps rounds, is told once to finish when it ends with no report,
//! and its report is cut at [`SUBTASK_REPORT_CHARS`], the whole kept for the
//! parent's `recall_result`. A turn starts at most [`SUBTASKS_PER_TURN`] and
//! runs [`SUBTASKS_AT_ONCE`] at a time. Mirrors the window's `delegate`
//! (`agent/tools/delegate.ts`, `code/runSubtask.ts`) before #1607 removed it.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use async_trait::async_trait;
use serde_json::Value;
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

use crate::agent::loop_driver::CUT_OFF_STOP;
use crate::agent::{AgentTurnConfig, ChatMessage};
use crate::code::subtask_write::{
    apply_text, bring_back, git_folder, host_folder, leaves_files, worktree_refusal, ApplyTarget,
    SubtaskWorktree, SubtaskWorktreeHost, WritingSubtask, NO_CHANGE_NUDGE,
};
use crate::code_writes::read_only_command::is_read_only_command;
use crate::core::HaruspexCore;
use crate::events::{CoreEvent, SubtaskCard};
use crate::inference::BackendDescriptor;
use crate::settings::{get_section_value, section_for_app_key};
use crate::sync_util::LockExt;
use crate::tools::delegates::RECALL_ID_SLOT;
use crate::tools::native::skill_copy::COPY_SKILL_FILES_TOOL;
use crate::tools::native::todo::TODO_WRITE;
use crate::tools::{
    ApprovalDecision, ApprovalRequest, HeadlessInteractionDelegate, InteractionDelegate,
    ToolExecContext, ToolModeProfile, ToolOutput, UserQuestionRequest,
};

/// The most a subtask's report may run to before the parent's copy is cut.
pub const SUBTASK_REPORT_CHARS: usize = 4000;
/// The most subtasks one parent turn may start.
pub const SUBTASKS_PER_TURN: u32 = 8;
/// The most subtasks of one session that run at the same time.
pub const SUBTASKS_AT_ONCE: usize = 4;
/// Settings → Code → Subtask steps when it is unset.
pub const SUBTASK_MAX_ROUNDS: u32 = 25;
const MIN_SUBTASK_ROUNDS: u32 = 5;
const MAX_SUBTASK_ROUNDS: u32 = 200;
/// The rounds a subtask gets after being told it stopped short.
pub const SUBTASK_NUDGE_ROUNDS: u32 = 15;
/// A final answer shorter than this is no report.
const MIN_REPORT_CHARS: usize = 20;

/// What a subtask that ended with no report is told, once.
pub const NO_REPORT_NUDGE: &str = "Your last reply had no report. Give it now: what you found or changed, with file paths and line numbers, and anything you could not settle.";

/// Settings → Code → Subtask steps, clamped to 5–200; 25 when unset.
pub fn subtask_max_rounds(db: &crate::db::InstanceDb) -> u32 {
    code_setting(db, "codeSubtaskMaxRounds")
        .and_then(|v| v.as_f64())
        .filter(|n| n.is_finite())
        .map(|n| (n.round() as i64).clamp(MIN_SUBTASK_ROUNDS as i64, MAX_SUBTASK_ROUNDS as i64))
        .map_or(SUBTASK_MAX_ROUNDS, |n| n as u32)
}

fn code_setting(db: &crate::db::InstanceDb, key: &str) -> Option<Value> {
    get_section_value(db, section_for_app_key(key))
        .ok()
        .flatten()
        .and_then(|section| section.get(key).cloned())
}

/// The label shown for a call: the model's, else the start of the task.
pub fn subtask_label(args: &Value) -> String {
    let label = args
        .get("label")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if !label.is_empty() {
        return label.to_string();
    }
    let task = args
        .get("task")
        .and_then(Value::as_str)
        .unwrap_or("")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if task.chars().count() > 60 {
        format!("{}…", task.chars().take(59).collect::<String>())
    } else {
        task
    }
}

/// What to tell a subtask that ended with no report, or None when it gave one.
pub fn stopped_short(final_text: &str) -> Option<&'static str> {
    (final_text.trim().chars().count() < MIN_REPORT_CHARS).then_some(NO_REPORT_NUDGE)
}

/// What the parent is told of a report the output limit cut off.
fn cut_note(stop_reason: Option<&str>) -> &'static str {
    if stop_reason == Some(CUT_OFF_STOP) {
        "\n\n[The report stopped at the model's response limit, so it is not complete. Split the task into smaller subtasks to get the rest.]"
    } else {
        ""
    }
}

/// `report` within the cap, and the whole text when it had to be cut. A cut
/// report ends with a note naming [`RECALL_ID_SLOT`], which the loop fills in
/// once it has kept the whole (`ToolOutput::keep_whole`).
pub fn cap_report(report: &str) -> (String, Option<String>) {
    let text = report.trim();
    let len = text.chars().count();
    if len <= SUBTASK_REPORT_CHARS {
        return (text.to_string(), None);
    }
    let cut: String = text.chars().take(SUBTASK_REPORT_CHARS).collect();
    let note = format!(
        "\n\n[Report cut at {} of {} characters. recall_result with id \"{RECALL_ID_SLOT}\" reads the whole report.]",
        thousands(SUBTASK_REPORT_CHARS),
        thousands(len)
    );
    (format!("{}{note}", cut.trim_end()), Some(text.to_string()))
}

/// A report from [`cap_report`] for a place that keeps no whole, such as a
/// background report's notice turn: its cut note without the pointer to
/// `recall_result`, which would have no id to name.
pub fn without_recall(text: &str) -> String {
    text.replace(
        &format!(" recall_result with id \"{RECALL_ID_SLOT}\" reads the whole report."),
        "",
    )
}

fn thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Why this call can't start a subtask, or None when it can.
pub fn refusal(args: &Value, ctx: &ToolExecContext) -> Option<String> {
    if let Some(db) = ctx.db.as_deref() {
        if crate::code::turn::subtasks_off(db) {
            return Some("Subtasks are off (Settings → Code → Subtasks).".into());
        }
    }
    if ctx.workdir.is_none() {
        return Some("No project folder set.".into());
    }
    let task = args.get("task").and_then(Value::as_str).unwrap_or("");
    if task.trim().is_empty() {
        return Some("delegate requires a task.".into());
    }
    match args.get("mode").and_then(Value::as_str) {
        None | Some("read") => {}
        Some("write") => {
            if let Some(why) = write_refusal(ctx) {
                return Some(why.into());
            }
        }
        Some(_) => return Some("mode must be \"read\" or \"write\".".into()),
    }
    if args.get("background").and_then(Value::as_bool) == Some(true)
        && (ctx.profile != ToolModeProfile::Code || is_job_turn(&ctx.session_id))
    {
        return Some("Background subtasks are not available here; leave background off.".into());
    }
    None
}

/// A job's turns run as `job-<id>-run-<run>`.
pub(crate) fn is_job_turn(session_id: &str) -> bool {
    session_id.starts_with("job-") && session_id.contains("-run-")
}

/// Why mode write isn't on offer to this turn, or None when it is.
fn write_refusal(ctx: &ToolExecContext) -> Option<&'static str> {
    if is_job_turn(&ctx.session_id) {
        return Some(
            "A job's subtasks only read: use mode \"read\", and make the change yourself.",
        );
    }
    if ctx.read_only {
        return Some("This session is read-only: use mode \"read\".");
    }
    let write = ctx
        .db
        .as_deref()
        .and_then(|db| code_setting(db, "codeSubtasks"))
        .is_some_and(|v| v.as_str() == Some("write"));
    (!write).then_some(
        "Write subtasks are off (Settings → Code → Subtasks): use mode \"read\", or make the change yourself.",
    )
}

/// Whether this turn's `delegate` offers mode write (Settings → Code →
/// Subtasks → Read and write, in a session that may write).
pub fn offers_write(db: &crate::db::InstanceDb, read_only: bool) -> bool {
    !read_only && code_setting(db, "codeSubtasks").is_some_and(|v| v.as_str() == Some("write"))
}

/// Counts the subtasks each turn started, for [`SUBTASKS_PER_TURN`]. Keeps
/// the most recent turns only: a turn's count matters only while it runs.
#[derive(Default)]
struct TurnCounts {
    order: VecDeque<String>,
    counts: HashMap<String, u32>,
}

const COUNTED_TURNS: usize = 64;

impl TurnCounts {
    /// Count one more for `turn_id`; false when it has started its share.
    fn take(&mut self, turn_id: &str) -> bool {
        if !self.counts.contains_key(turn_id) {
            if self.order.len() >= COUNTED_TURNS {
                if let Some(old) = self.order.pop_front() {
                    self.counts.remove(&old);
                }
            }
            self.order.push_back(turn_id.to_string());
        }
        let n = self.counts.entry(turn_id.to_string()).or_insert(0);
        if *n >= SUBTASKS_PER_TURN {
            return false;
        }
        *n += 1;
        true
    }
}

/// Count one more subtask for `turn_id` (`delegate` and `delegate_3d`
/// share the limit); false when it has started its share.
pub(crate) fn take_turn_subtask(turn_id: &str) -> bool {
    turn_counts().lock_or_recover().take(turn_id)
}

fn turn_counts() -> &'static Mutex<TurnCounts> {
    static COUNTS: OnceLock<Mutex<TurnCounts>> = OnceLock::new();
    COUNTS.get_or_init(Default::default)
}

/// Per session, the slots its running subtasks take.
fn session_slots(session_id: &str) -> Arc<Semaphore> {
    static SLOTS: OnceLock<Mutex<HashMap<String, Arc<Semaphore>>>> = OnceLock::new();
    let mut map = SLOTS.get_or_init(Default::default).lock_or_recover();
    // Forget the sessions with nothing running, so the map stays small.
    map.retain(|_, s| s.available_permits() < SUBTASKS_AT_ONCE);
    map.entry(session_id.to_string())
        .or_insert_with(|| Arc::new(Semaphore::new(SUBTASKS_AT_ONCE)))
        .clone()
}

/// What a read subtask's commands answer to: one that only reads runs,
/// anything else is refused without asking anyone. Questions get no answer.
pub struct ReadOnlySubtask;

/// What a read subtask is told about a command that may write.
pub const READ_ONLY_REFUSAL: &str = "a read-only subtask runs only commands that read (ls, cat, grep, sed -n, git log, git diff, Get-Content, Select-String…). Name the command in your report instead";

#[async_trait]
impl InteractionDelegate for ReadOnlySubtask {
    fn can_ask(&self) -> bool {
        false
    }

    async fn ask_user(
        &self,
        req: UserQuestionRequest,
        cancel: CancellationToken,
    ) -> Result<String, String> {
        HeadlessInteractionDelegate.ask_user(req, cancel).await
    }

    async fn request_approval(
        &self,
        req: ApprovalRequest,
        _cancel: CancellationToken,
    ) -> Result<ApprovalDecision, String> {
        let command = req
            .payload
            .get("command")
            .and_then(Value::as_str)
            .unwrap_or("");
        // The turn only reads, so it is asked about every command; a reason
        // beyond that one (the app's own folders, a destructive look) refuses.
        let reasons = req
            .payload
            .get("reasons")
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        let command_kind = req.kind == "command" || req.kind == "shell_command";
        if command_kind && reasons <= 1 && is_read_only_command(command) {
            return Ok(ApprovalDecision::Approved);
        }
        Ok(ApprovalDecision::Denied {
            reason: Some(READ_ONLY_REFUSAL.into()),
        })
    }
}

/// A read subtask's system prompt: the parent's task, its rules, a report at
/// the end.
pub fn read_subtask_prompt(root: &str, task: &str, timeout_secs: u64) -> String {
    subtask_prompt(root, task, timeout_secs, None)
}

/// A subtask's system prompt. `write`: it writes in its own copy of the
/// project, sharing these dependency folders with the original.
pub fn subtask_prompt(
    root: &str,
    task: &str,
    timeout_secs: u64,
    write: Option<&[String]>,
) -> String {
    let rules = match write {
        None => "You may read, not write: no file writes or edits. run_command runs only commands that read (ls, cat, grep, sed -n, git log, git diff, Get-Content, Select-String…); anything else is refused, tests, builds and installs included. Name the ones worth running in the report instead.".to_string(),
        Some(linked) => crate::code::subtask_write::write_rules(linked),
    };
    let verify = if write.is_some() {
        "\n- After changing files, run the project's own build or tests for what you changed and fix what breaks. Nothing may keep running after you finish, so no background commands."
    } else {
        ""
    };
    format!(
        "You are a subtask of Haruspex's coding agent, working in a project folder. Another agent handed you one task; do that task and nothing else. Nobody will answer questions: decide for yourself, and say in the report what you assumed.

YOUR TASK:
{task}

SESSION:
Project folder: {root}
{rules} Commands run one at a time in the project folder without a terminal, time out after {timeout_secs}s, and a `cd` does not carry over between calls. Paths for file tools are relative to the project folder.

HOW TO WORK:
- Search first (code_grep, code_glob), then read only the slices you need (fs_read_text).{verify}
- Stop once the task is done; don't go beyond it.

REPORT:
Your final answer is the report the other agent receives, and the only thing it sees of your work. Keep it under {SUBTASK_REPORT_CHARS} characters: what you found, with file paths and line numbers, and anything you could not settle. Quote code only where a line or two is the answer."
    )
}

/// The Code prompt's section on `delegate`, for a turn that has it.
pub const SUBTASKS_PROMPT_SECTION: &str = "SUBTASKS:
- delegate — hand a self-contained part of the request to a helper agent. It starts with an empty context in this folder and returns a short report (paths and line numbers, not file contents). It cannot see this conversation or ask the user anything.
- mode read: it reads, searches and runs read-only commands. Use it for independent parts that need many files read: \"find every caller of X and how they handle errors\", \"work out how the tests mock Y\". Not for one file you could read yourself, or for work that depends on another part's answer.
- When a request has several independent parts, delegate them in your FIRST response, before reading files yourself: the subtasks run at the same time and keep your own context small. Do the parts that depend on their answers after they report.
- Write each task in full: what to find out or change, where to start, and what the report must contain.
- Several delegate calls in one response run at the same time where the server allows it; at most 8 per turn.
- background: true returns at once and the subtask runs on after your answer; its report arrives in a notification turn. Use it for work you don't need before answering; don't wait or poll for it.";

/// The section's line on mode write, for a turn that offers it.
pub const SUBTASKS_WRITE_LINE: &str = "- mode write: it makes a change in its own copy of the project, made from this folder as it is now, and can build and test there. When it finishes, its changes are applied to this folder for you; the result lists the files, or the conflict and the patch if they clash with changes made meanwhile. Give writers changes that touch different files from each other and from what you are editing, and check the applied files afterwards.";

/// The Code prompt's section on `delegate`, with mode write when offered.
pub fn subtasks_prompt_section(write: bool) -> String {
    if !write {
        return SUBTASKS_PROMPT_SECTION.to_string();
    }
    // After the line on mode read.
    let mut lines: Vec<&str> = SUBTASKS_PROMPT_SECTION.lines().collect();
    let at = lines
        .iter()
        .position(|l| l.starts_with("- mode read"))
        .map_or(lines.len(), |i| i + 1);
    lines.insert(at, SUBTASKS_WRITE_LINE);
    lines.join("\n")
}

/// The fewest numbered asks in one message that earn a hint to delegate.
pub const DELEGATION_HINT_MIN_ASKS: usize = 3;

/// A note for a turn whose message lists several numbered asks ("1." or
/// "2)" at the start of a line), pointing at `delegate`: models that ignore
/// the SUBTASKS section follow a note about the message itself.
pub fn delegation_hint(text: &str, write: bool) -> Option<String> {
    let asks = text
        .lines()
        .filter(|line| {
            let t = line.trim_start();
            let digits = t.chars().take_while(char::is_ascii_digit).count();
            if digits == 0 {
                return false;
            }
            let mut rest = t[digits..].chars();
            matches!(rest.next(), Some('.' | ')'))
                && rest.next().is_some_and(char::is_whitespace)
                && rest.any(|c| !c.is_whitespace())
        })
        .count();
    let write = if write {
        " Changes that touch different files can go to writing subtasks (mode write)."
    } else {
        ""
    };
    (asks >= DELEGATION_HINT_MIN_ASKS).then(|| {
        format!(
            "This message lists {asks} separate asks. Where they are independent of each other, hand each to a subtask with delegate in one response, so they run at the same time, instead of working through them yourself one after another.{write}"
        )
    })
}

/// How a subtask ended.
#[derive(Debug)]
pub struct SubtaskRun {
    /// The report, within the cap.
    pub report: String,
    /// The whole report, when `report` was cut.
    pub whole: Option<String>,
    pub stopped: bool,
}

/// The session a subtask's turn runs as: its own, named after its parent's.
/// Under the parent's own id its events were the parent turn's: its text
/// ran into the parent's, its steps listed as the parent's, and its end
/// ended the parent's turn in the window.
pub fn subtask_session_id(parent: &str) -> String {
    let id = uuid::Uuid::new_v4().simple().to_string();
    format!("{parent}{SUBTASK_SESSION_MARK}{}", &id[..12])
}

pub use crate::tools::settings_gates::{subtask_parent, SUBTASK_SESSION_MARK};

/// Run one read subtask to its report.
pub async fn run_read_subtask(
    core: &HaruspexCore,
    session_id: &str,
    descriptor: BackendDescriptor,
    workdir: PathBuf,
    task: &str,
    cancel: CancellationToken,
) -> Result<SubtaskRun, String> {
    let owner = SubtaskOwner {
        session_id,
        user_id: None,
        denied: None,
        reach: &crate::agent::types::CommandReach::Own,
    };
    run_subtask_child(core, owner, descriptor, workdir, task, cancel, None).await
}

/// What a writing subtask's child needs beyond a reader's.
pub struct WriteChild<'a> {
    /// The dependency folders its copy shares with the original.
    pub linked: Vec<String>,
    /// Its commands' approvals: the parent's user's (`WritingSubtask`).
    pub interaction: Arc<dyn InteractionDelegate>,
    /// Its copy, to see whether it changed anything.
    pub host: &'a dyn SubtaskWorktreeHost,
    pub worktree: &'a SubtaskWorktree,
    pub wsl: Option<&'a str>,
}

impl WriteChild<'_> {
    /// Whether it has changed a file yet; yes when that can't be told.
    async fn changed(&self) -> bool {
        self.host
            .diff(&self.worktree.path, &self.worktree.base, self.wsl)
            .await
            .map_or(true, |p| !p.patch.trim().is_empty())
    }
}

/// Whose a subtask is: its session, and the server user of the turn that
/// started it (none on the desktop), whose its events are.
#[derive(Clone, Copy)]
pub struct SubtaskOwner<'a> {
    pub session_id: &'a str,
    pub user_id: Option<&'a str>,
    /// The tools the parent turn may not use: the subtask may not either.
    pub denied: Option<&'a HashSet<String>>,
    /// Where the parent turn's commands run: the subtask's run there too.
    pub reach: &'a crate::agent::types::CommandReach,
}

/// Run one subtask in `workdir` to its report: a reader, or with `write` a
/// writer in its own copy.
pub async fn run_subtask_child(
    core: &HaruspexCore,
    owner: SubtaskOwner<'_>,
    descriptor: BackendDescriptor,
    workdir: PathBuf,
    task: &str,
    cancel: CancellationToken,
    write: Option<WriteChild<'_>>,
) -> Result<SubtaskRun, String> {
    let SubtaskOwner {
        session_id,
        user_id,
        denied: parent_denied,
        reach,
    } = owner;
    let turn_id = format!("subtask-{}", uuid::Uuid::new_v4());
    let rounds = subtask_max_rounds(&core.db);
    let timeout = code_setting(&core.db, "codeRunCommandTimeoutSecs")
        .and_then(|v| v.as_u64())
        .unwrap_or(30);
    let context_size = descriptor.context_size;
    let mut cfg = AgentTurnConfig::new(session_id, turn_id, descriptor);
    cfg.profile = ToolModeProfile::Code;
    // The parent turn's user: its subtasks' events are theirs too.
    cfg.scope = Some(core.scopes.get(user_id)?);
    cfg.read_only = write.is_none();
    cfg.command_reach = reach.clone();
    cfg.workdir = Some(workdir.clone());
    cfg.max_iterations = Some(rounds);
    // Its report comes after many files are read, often with reasoning
    // first: the global response cap (8K by default) cut it off. A writer
    // also writes whole modules in one call.
    let inference = get_section_value(&core.db, crate::settings::SettingsSection::Inference)
        .ok()
        .flatten();
    cfg.max_response_tokens =
        crate::agent::response_room::scaled_response_cap(inference.as_ref(), context_size);
    let denied: &[&str] = if write.is_some() {
        &[
            "delegate",
            "delegate_3d",
            "draw_texture",
            "make_asset",
            "generate_3d_model",
            "rig_3d_model",
            TODO_WRITE,
        ]
    } else {
        &[
            "fs_write_text",
            "fs_edit_text",
            "fs_delete",
            COPY_SKILL_FILES_TOOL,
            "delegate",
            "delegate_3d",
            "draw_texture",
            "make_asset",
            "generate_3d_model",
            "rig_3d_model",
            TODO_WRITE,
        ]
    };
    for tool in denied {
        cfg.denied_tools.insert((*tool).into());
    }
    if let Some(parent) = parent_denied {
        cfg.denied_tools.extend(parent.iter().cloned());
    }
    // Like the window's: subtasks don't get the video tools.
    cfg.denied_tools
        .extend(core.tools.names_in_families(&["video"]));
    // Nobody is at a sub-agent to approve a call: no MCP tools.
    cfg.mcp_allowlist = Some(Default::default());

    let system = subtask_prompt(
        &workdir.to_string_lossy(),
        task,
        timeout,
        write.as_ref().map(|w| w.linked.as_slice()),
    );
    let messages = vec![
        ChatMessage::system(system),
        ChatMessage::user(task.to_string()),
    ];
    let interaction: Arc<dyn InteractionDelegate> = match &write {
        Some(w) => w.interaction.clone(),
        None => Arc::new(ReadOnlySubtask),
    };
    let first = core
        .run_agent_turn(
            cfg.clone(),
            messages,
            interaction.clone(),
            None,
            cancel.clone(),
        )
        .await;
    if cancel.is_cancelled() {
        return Ok(stopped(first.ok().map(|r| r.final_answer)));
    }
    let first = first.map_err(|e| e.to_string())?;
    // One more go for a subtask that ended before finishing: a writer that
    // changed nothing (unless its task said to), or any with no report.
    let unchanged = match &write {
        Some(w) if !leaves_files(task) => !w.changed().await,
        _ => false,
    };
    let nudge = if unchanged {
        Some(NO_CHANGE_NUDGE)
    } else {
        stopped_short(&first.final_answer)
    };
    let done = match nudge {
        None => first,
        Some(nudge) => {
            let mut messages = first.messages;
            if !matches!(messages.last(), Some(m) if m.role == "assistant") {
                messages.push(ChatMessage::assistant(first.final_answer.clone()));
            }
            messages.push(ChatMessage::user(nudge.to_string()));
            let mut again = cfg;
            again.turn_id = format!("{}-nudge", again.turn_id);
            again.max_iterations = Some(SUBTASK_NUDGE_ROUNDS);
            let second = core
                .run_agent_turn(again, messages, interaction, None, cancel.clone())
                .await;
            if cancel.is_cancelled() {
                return Ok(stopped(second.ok().map(|r| r.final_answer)));
            }
            second.map_err(|e| e.to_string())?
        }
    };
    let (mut report, whole) = cap_report(&done.final_answer);
    report.push_str(cut_note(done.stop_reason.as_deref()));
    Ok(SubtaskRun {
        report,
        whole,
        stopped: false,
    })
}

fn stopped(said: Option<String>) -> SubtaskRun {
    let (report, whole) = cap_report(said.as_deref().unwrap_or(""));
    SubtaskRun {
        report,
        whole,
        stopped: true,
    }
}

/// A subtask's card, published to its parent's session as it changes.
pub(crate) struct CardPublisher {
    pub(crate) bus: crate::events::EventBus,
    pub(crate) session_id: String,
    pub(crate) turn_id: String,
    pub(crate) card: Mutex<SubtaskCard>,
}

impl CardPublisher {
    pub(crate) fn update(&self, change: impl FnOnce(&mut SubtaskCard)) {
        let card = {
            let mut card = self.card.lock_or_recover();
            change(&mut card);
            card.clone()
        };
        self.bus.publish(CoreEvent::SubtaskUpdate {
            session_id: self.session_id.clone(),
            turn_id: self.turn_id.clone(),
            step_id: card.id.clone(),
            subtask: Box::new(card),
        });
    }
}

/// A writer's copy of the folder, made before it starts.
struct WriterCopy {
    host: Arc<dyn SubtaskWorktreeHost>,
    worktree: SubtaskWorktree,
    wsl: Option<String>,
    /// The session's folder, as git names it.
    folder: String,
}

/// A copy of the session's folder for a writer, or what to tell the parent.
async fn writer_copy(
    core: &Arc<HaruspexCore>,
    ctx: &ToolExecContext,
    workdir: &std::path::Path,
) -> Result<WriterCopy, String> {
    let Some(host) = core.subtask_worktree_host() else {
        return Err("Write subtasks are not available here: use mode \"read\", or make the change yourself.".into());
    };
    let (wsl, folder) = git_folder(workdir);
    let worktree = host
        .create(&folder, &ctx.session_id, wsl.as_deref())
        .await
        .map_err(|e| worktree_refusal(&e))?;
    Ok(WriterCopy {
        host,
        worktree,
        wsl,
        folder,
    })
}

/// The most background subtasks one session runs at once.
pub const BACKGROUND_SUBTASKS_RUNNING: usize = 4;

/// One session's background subtasks' slots: apart from its turns' own.
pub(crate) fn background_slots(session_id: &str) -> Arc<Semaphore> {
    static SLOTS: OnceLock<Mutex<HashMap<String, Arc<Semaphore>>>> = OnceLock::new();
    let mut map = SLOTS.get_or_init(Default::default).lock_or_recover();
    map.retain(|_, s| Arc::strong_count(s) > 1);
    map.entry(session_id.to_string())
        .or_insert_with(|| Arc::new(Semaphore::new(BACKGROUND_SUBTASKS_RUNNING)))
        .clone()
}

/// A subtask `delegate` accepted, with all it needs to run on its own.
struct SubtaskJob {
    core: Arc<HaruspexCore>,
    /// The parent's session.
    session_id: String,
    /// The subtask's own session.
    session: String,
    label: String,
    task: String,
    descriptor: BackendDescriptor,
    workdir: PathBuf,
    interaction: Arc<dyn InteractionDelegate>,
    copy: Option<WriterCopy>,
    card: Arc<CardPublisher>,
    stop: CancellationToken,
    /// The parent turn's write guard; none in the background, which takes
    /// the folder for its apply alone.
    guard: Option<Arc<crate::code_writes::TurnWriteGuard>>,
    slots: Arc<Semaphore>,
    background: bool,
    /// The tools the parent turn may not use.
    parent_denied: HashSet<String>,
    /// Where the parent turn's commands run.
    parent_reach: crate::agent::types::CommandReach,
}

/// What a finished subtask hands its parent.
struct SubtaskEnd {
    text: String,
    failed: bool,
    whole: Option<String>,
}

/// The `delegate` tool: a subtask on the turn's own model, reading the
/// session's folder or writing in its own copy, as the tool result its
/// parent reads. With `background` it runs on after the call returns, and its
/// result reaches the session as the card's `notice` when it ends.
pub async fn execute_delegate(
    core: &Arc<HaruspexCore>,
    args: &Value,
    ctx: &ToolExecContext,
) -> ToolOutput {
    if let Some(why) = refusal(args, ctx) {
        return ToolOutput::err(format!("Error: {why}"));
    }
    let Some(workdir) = ctx.workdir.clone() else {
        return ToolOutput::err("Error: No project folder set.");
    };
    let write = args.get("mode").and_then(Value::as_str) == Some("write");
    let background = args.get("background").and_then(Value::as_bool) == Some(true);
    let copy = if write {
        match writer_copy(core, ctx, &workdir).await {
            Ok(copy) => Some(copy),
            Err(why) => return ToolOutput::err(format!("Error: {why}")),
        }
    } else {
        None
    };
    if !turn_counts().lock_or_recover().take(&ctx.turn_id) {
        if let Some(copy) = &copy {
            let _ = copy
                .host
                .discard(&copy.worktree.path, copy.wsl.as_deref())
                .await;
        }
        return ToolOutput::err(format!(
            "Error: This turn has already started {SUBTASKS_PER_TURN} subtasks, the most it may. Do the rest yourself."
        ));
    }
    let label = subtask_label(args);
    let task = args
        .get("task")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let descriptor = ctx.descriptor.clone().unwrap_or_else(|| {
        crate::inference::resolve_descriptor_from_db(&core.db, core.secrets.as_ref())
    });
    let session = subtask_session_id(&ctx.session_id);
    let id = crate::agent::iteration::current_tool_call_id().unwrap_or_else(|| session.clone());
    let card = Arc::new(CardPublisher {
        bus: ctx.bus.clone(),
        session_id: ctx.session_id.clone(),
        turn_id: ctx.turn_id.clone(),
        card: Mutex::new(SubtaskCard {
            id: id.clone(),
            session: session.clone(),
            label: label.clone(),
            task: task.clone(),
            mode: if write { "write" } else { "read" }.into(),
            status: "queued".into(),
            report: None,
            error: None,
            started_at: None,
            ended_at: None,
            apply: None,
            background,
            notice: None,
            own_model: false,
            sheet: None,
        }),
    });
    card.update(|_| {});
    // Its own stop. The turn's Stop pulls a blocking one too; a background
    // one runs on after the turn, so only its card's Stop (or closing the
    // session) ends it.
    let stop = if background {
        CancellationToken::new()
    } else {
        ctx.cancel.child_token()
    };
    let job = SubtaskJob {
        core: core.clone(),
        session_id: ctx.session_id.clone(),
        session,
        label: label.clone(),
        task,
        descriptor,
        workdir,
        interaction: ctx.interaction.clone(),
        copy,
        card: card.clone(),
        stop,
        guard: if background {
            None
        } else {
            crate::agent::iteration::current_write_guard()
        },
        slots: if background {
            background_slots(&ctx.session_id)
        } else {
            session_slots(&ctx.session_id)
        },
        background,
        parent_denied: crate::agent::iteration::current_denied_tools(),
        parent_reach: crate::agent::iteration::current_command_reach(),
    };
    if background {
        tokio::spawn(async move {
            let end = run_job(job).await;
            card.update(|c| c.notice = Some(end.text));
        });
        return ToolOutput::ok(format!(
            "Started subtask \"{label}\" in the background (id {id}). You'll get a notification turn with its report when it finishes — do NOT wait or poll for it; carry on, or finish your answer."
        ));
    }
    let end = run_job(job).await;
    if !end.failed {
        crate::tools::file_conflict::checked(ctx);
    }
    let mut out = if end.failed {
        ToolOutput::err(end.text)
    } else {
        ToolOutput::ok(end.text)
    };
    if let Some(whole) = end.whole {
        out.keep_whole = Some(Box::new((format!("delegate({label})"), whole)));
    }
    out
}

/// Run a subtask from its slot to its end, keeping its card current.
async fn run_job(job: SubtaskJob) -> SubtaskEnd {
    let SubtaskJob {
        core,
        session_id,
        session,
        label,
        task,
        descriptor,
        workdir,
        interaction,
        copy,
        card,
        stop,
        guard,
        slots,
        background,
        parent_denied,
        parent_reach,
    } = job;
    let id = card.card.lock_or_recover().id.clone();
    let _running = Running::register(&id, &session_id, stop.clone());
    let _slot = tokio::select! {
        permit = slots.acquire_owned() => match permit {
            Ok(p) => p,
            Err(_) => return SubtaskEnd {
                text: "Error: the subtask could not start.".into(),
                failed: true,
                whole: None,
            },
        },
        () = stop.cancelled() => {
            if let Some(copy) = &copy {
                let _ = copy.host.discard(&copy.worktree.path, copy.wsl.as_deref()).await;
            }
            card.update(|c| {
                c.status = "stopped".into();
                c.ended_at = Some(crate::time_util::now_ms());
            });
            // Only the user stops a subtask: its card's Stop, or the turn's,
            // after which no agent reads this.
            let text = format!(
                "Subtask \"{label}\" was stopped by the user before it started; do not start it again."
            );
            return SubtaskEnd { text, failed: true, whole: None };
        }
    };
    card.update(|c| {
        c.status = "running".into();
        c.started_at = Some(crate::time_util::now_ms());
    });
    let child = copy.as_ref().map(|copy| {
        let waiting_card = card.clone();
        WriteChild {
            linked: copy.worktree.linked.clone(),
            interaction: Arc::new(WritingSubtask {
                parent: interaction.clone(),
                parent_session: session_id.clone(),
                label: label.clone(),
                waiting: Arc::new(move |waiting| {
                    waiting_card.update(|c| {
                        c.status = if waiting { "approval" } else { "running" }.into();
                    });
                }),
            }),
            host: copy.host.as_ref(),
            worktree: &copy.worktree,
            wsl: copy.wsl.as_deref(),
        }
    });
    let child_dir = match &copy {
        Some(copy) => host_folder(&copy.worktree.root, copy.wsl.as_deref()),
        None => workdir,
    };
    let owner = SubtaskOwner {
        session_id: &session,
        user_id: card.bus.user(),
        denied: Some(&parent_denied),
        reach: &parent_reach,
    };
    let run = run_subtask_child(
        &core,
        owner,
        descriptor,
        child_dir,
        &task,
        stop.clone(),
        child,
    )
    .await;
    let finished = matches!(&run, Ok(run) if !run.stopped);
    let changes = match &copy {
        Some(copy) => {
            // In the background the turn that started it may be over: the
            // apply takes the folder under the subtask's own name, and gives
            // it back after.
            let own = guard.is_none().then(|| {
                Arc::new(crate::code_writes::TurnWriteGuard::new(
                    core.code_write_host(),
                    crate::code_writes::TurnWriteGuardOptions {
                        session_id: session.clone(),
                        title: label.clone(),
                        owner: "core".into(),
                        folder: host_folder(&copy.folder, copy.wsl.as_deref()),
                        turn_at: None,
                        // No turn opened it, so there is no checkpoint to save;
                        // the notices go to the session owner's other sessions.
                        user: core.scopes.get(card.bus.user()).ok().map(|s| s.db),
                    },
                ))
            });
            let target = ApplyTarget {
                host: copy.host.as_ref(),
                session_id: &session_id,
                folder: &copy.folder,
                wsl: copy.wsl.as_deref(),
                guard: guard.clone().or_else(|| own.clone()),
                stop: stop.clone(),
            };
            let back = bring_back(&target, &copy.worktree, finished).await;
            if let Some(own) = own {
                own.finish().await;
            }
            let text = apply_text(&back);
            card.update(|c| c.apply = Some(back.card));
            text
        }
        None => String::new(),
    };
    let ended = crate::time_util::now_ms();
    match run {
        Ok(run) => {
            card.update(|c| {
                c.ended_at = Some(ended);
                c.status = if run.stopped { "stopped" } else { "done" }.into();
                // The card is the user's: it shows the whole report.
                let shown = run.whole.as_deref().unwrap_or(&run.report);
                c.report = (!shown.is_empty()).then(|| shown.to_string());
            });
            let text = if run.stopped {
                let said = if run.report.is_empty() {
                    String::new()
                } else {
                    format!(" What it had written:\n\n{}", run.report)
                };
                format!(
                    "Subtask \"{label}\" was stopped by the user; do not start it again.{said}{changes}"
                )
            } else if background {
                format!("Subtask \"{label}\" (done):\n\n{}{changes}", run.report)
            } else {
                format!("{}{changes}", run.report)
            };
            // A background report reaches the parent in a new turn, where
            // nothing keeps the whole: it stays cut.
            if background {
                SubtaskEnd {
                    text: without_recall(&text),
                    failed: run.stopped,
                    whole: None,
                }
            } else {
                SubtaskEnd {
                    text,
                    failed: run.stopped,
                    whole: run.whole,
                }
            }
        }
        Err(e) => {
            card.update(|c| {
                c.ended_at = Some(ended);
                c.status = "failed".into();
                c.error = Some(e.clone());
            });
            SubtaskEnd {
                text: format!("Error in subtask \"{label}\": {e}{changes}"),
                failed: true,
                whole: None,
            }
        }
    }
}

/// A running subtask: the session that started it, and its stop handle.
struct RunningSubtask {
    session: String,
    stop: CancellationToken,
}

/// The running subtasks, by their call id.
fn running() -> &'static Mutex<HashMap<String, RunningSubtask>> {
    static RUNNING: OnceLock<Mutex<HashMap<String, RunningSubtask>>> = OnceLock::new();
    RUNNING.get_or_init(Default::default)
}

/// A running subtask's stop handle, given back when it ends however it ends.
pub(crate) struct Running(String);

impl Running {
    /// Subtask `id`, which session `session` started.
    pub(crate) fn register(id: &str, session: &str, stop: CancellationToken) -> Self {
        let session = subtask_parent(session).unwrap_or(session).to_string();
        running()
            .lock_or_recover()
            .insert(id.to_string(), RunningSubtask { session, stop });
        Self(id.to_string())
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        running().lock_or_recover().remove(&self.0);
    }
}

/// Stop the running subtask with this call id (its card's Stop). False when
/// none is running under it.
pub fn stop_subtask(id: &str) -> bool {
    match running().lock_or_recover().remove(id) {
        Some(subtask) => {
            subtask.stop.cancel();
            true
        }
        None => false,
    }
}

/// The session that started running subtask `id`.
pub(crate) fn subtask_session(id: &str) -> Option<String> {
    running()
        .lock_or_recover()
        .get(id)
        .map(|subtask| subtask.session.clone())
}

#[derive(Clone, Default)]
pub struct SubtaskManager {
    active: Arc<Mutex<HashMap<String, CancellationToken>>>,
}

impl SubtaskManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel_subtask(&self, subtask_id: &str) -> bool {
        if stop_subtask(subtask_id) {
            return true;
        }
        if let Some(tok) = self.active.lock_or_recover().remove(subtask_id) {
            tok.cancel();
            true
        } else {
            false
        }
    }

    /// Which of `ids` still run here (queued, waiting or running). A card
    /// saved as running whose id is not among them was left by an app that
    /// quit; nothing will move it on.
    pub fn live_subtasks(&self, ids: &[String]) -> Vec<String> {
        let running = running().lock_or_recover();
        let active = self.active.lock_or_recover();
        ids.iter()
            .filter(|id| running.contains_key(*id) || active.contains_key(*id))
            .cloned()
            .collect()
    }

    /// Execute a read subtask in `workdir` with its own cancellation token.
    pub async fn run_subtask(
        &self,
        core: &HaruspexCore,
        subtask_id: String,
        descriptor: BackendDescriptor,
        workdir: Option<PathBuf>,
        prompt: String,
        parent_cancel: CancellationToken,
    ) -> Result<String, String> {
        let token = parent_cancel.child_token();
        self.active
            .lock_or_recover()
            .insert(subtask_id.clone(), token.clone());
        let res = match workdir {
            Some(dir) => run_read_subtask(core, &subtask_id, descriptor, dir, &prompt, token)
                .await
                .map(|run| run.report),
            None => Err("No project folder set.".into()),
        };
        self.active.lock_or_recover().remove(&subtask_id);
        res
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_subtasks_still_registered_count_as_live() {
        let manager = SubtaskManager::new();
        let ids = vec!["live-1790".to_string(), "gone-1790".to_string()];
        assert!(manager.live_subtasks(&ids).is_empty());
        let running = Running::register("live-1790", "s1", CancellationToken::new());
        assert_eq!(manager.live_subtasks(&ids), vec!["live-1790".to_string()]);
        drop(running);
        assert!(manager.live_subtasks(&ids).is_empty());
    }

    #[tokio::test]
    async fn a_subtask_is_stopped_by_its_sessions_user_only() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::InstanceDb::open(&dir.path().join("i.db")).unwrap();
        let cfg = crate::HaruspexCoreConfig::headless(Arc::new(db), dir.path().join("models"));
        let code = crate::code::CodeTurnService::new(Arc::new(crate::HaruspexCore::new(cfg)));
        let req = json!({
            "sessionId": "owned-1790", "content": "hi",
            "repoRoot": dir.path().to_string_lossy()
        });
        code.send_turn(serde_json::from_value(req).unwrap(), None, None)
            .unwrap();
        let stop = CancellationToken::new();
        let _running = Running::register("sub-1790", "owned-1790", stop.clone());
        let ids = ["sub-1790".to_string()];

        assert!(code.live_subtasks_of(Some("bob"), &ids).is_empty());
        assert!(!code.cancel_subtask_of(Some("bob"), "sub-1790"));
        assert!(!stop.is_cancelled());
        assert_eq!(code.live_subtasks_of(None, &ids), ids);
        assert!(code.cancel_subtask_of(None, "sub-1790"));
        assert!(stop.is_cancelled());
    }

    #[test]
    fn the_label_is_the_models_else_the_start_of_the_task() {
        assert_eq!(
            subtask_label(&json!({ "label": " Callers ", "task": "x" })),
            "Callers"
        );
        assert_eq!(
            subtask_label(&json!({ "task": "find   every\ncaller" })),
            "find every caller"
        );
        let long = "a".repeat(80);
        let label = subtask_label(&json!({ "task": long }));
        assert_eq!(label.chars().count(), 60);
        assert!(label.ends_with('…'));
    }

    #[test]
    fn a_subtask_runs_as_a_session_of_its_own_named_after_its_parent() {
        let a = subtask_session_id("code-1");
        let b = subtask_session_id("code-1");
        assert_ne!(a, "code-1");
        assert_ne!(a, b);
        assert!(a.starts_with("code-1#subtask-"));
        assert_eq!(subtask_parent(&a), Some("code-1"));
        assert_eq!(subtask_parent("code-1"), None);
    }

    #[test]
    fn a_short_reply_is_no_report() {
        assert_eq!(stopped_short("Done."), Some(NO_REPORT_NUDGE));
        assert_eq!(stopped_short("   "), Some(NO_REPORT_NUDGE));
        assert_eq!(
            stopped_short("src/db.rs:42 opens the pool; nothing else does."),
            None
        );
    }

    #[test]
    fn a_report_the_model_could_not_finish_tells_the_parent_to_split_the_task() {
        assert_eq!(cut_note(None), "");
        assert_eq!(cut_note(Some("max_iterations")), "");
        assert!(cut_note(Some("length")).contains("Split the task"));
    }

    #[test]
    fn a_long_report_is_cut_with_a_note_and_kept_whole() {
        let (short, whole) = cap_report("  fine  ");
        assert_eq!(short, "fine");
        assert!(whole.is_none());

        let text = "x".repeat(5000);
        let (cut, whole) = cap_report(&text);
        assert_eq!(whole.as_deref(), Some(text.as_str()));
        assert!(cut.starts_with(&"x".repeat(SUBTASK_REPORT_CHARS)));
        assert!(cut.contains("[Report cut at 4,000 of 5,000 characters."));
        assert!(cut.contains(&format!("id \"{RECALL_ID_SLOT}\"")));
        // Where nothing keeps the whole, the note doesn't offer to read it.
        let kept_nowhere = without_recall(&cut);
        assert!(kept_nowhere.ends_with("[Report cut at 4,000 of 5,000 characters.]"));
        assert!(!kept_nowhere.contains("recall_result"));
    }

    #[test]
    fn the_steps_setting_is_clamped() {
        let db = crate::db::InstanceDb::open_in_memory();
        assert_eq!(subtask_max_rounds(&db), 25);
        for (value, want) in [
            (json!(40), 40),
            (json!(2), 5),
            (json!(900), 200),
            (json!("x"), 25),
        ] {
            crate::settings::put_section_value(
                &db,
                section_for_app_key("codeSubtaskMaxRounds"),
                &json!({ "codeSubtaskMaxRounds": value }),
            )
            .unwrap();
            assert_eq!(subtask_max_rounds(&db), want, "{value}");
        }
    }

    #[test]
    fn a_turn_starts_at_most_eight() {
        let mut counts = TurnCounts::default();
        for _ in 0..SUBTASKS_PER_TURN {
            assert!(counts.take("t1"));
        }
        assert!(!counts.take("t1"));
        assert!(counts.take("t2"), "another turn has its own share");
    }

    #[test]
    fn old_turns_are_forgotten() {
        let mut counts = TurnCounts::default();
        for i in 0..(COUNTED_TURNS + 5) {
            counts.take(&format!("t{i}"));
        }
        assert_eq!(counts.counts.len(), COUNTED_TURNS);
        assert!(!counts.counts.contains_key("t0"));
    }

    #[test]
    fn mode_write_is_described_only_when_offered() {
        assert_eq!(subtasks_prompt_section(false), SUBTASKS_PROMPT_SECTION);
        let write = subtasks_prompt_section(true);
        let lines: Vec<&str> = write.lines().collect();
        let read = lines
            .iter()
            .position(|l| l.starts_with("- mode read"))
            .unwrap();
        assert_eq!(lines[read + 1], SUBTASKS_WRITE_LINE);
        let three = "1. a\n2. b\n3. c";
        assert!(delegation_hint(three, true)
            .unwrap()
            .ends_with("can go to writing subtasks (mode write)."));
        assert!(!delegation_hint(three, false)
            .unwrap()
            .contains("mode write"));
    }

    #[test]
    fn a_writer_is_told_it_works_in_its_own_copy() {
        let read = read_subtask_prompt("/p", "t", 30);
        assert!(read.contains("You may read, not write"));
        let write = subtask_prompt("/w", "t", 30, Some(&["node_modules".to_string()]));
        assert!(write.contains("This folder is your own copy of the project"));
        assert!(write.contains("run the project's own build or tests"));
        assert!(!write.contains("You may read, not write"));
    }

    #[test]
    fn three_numbered_asks_earn_a_hint() {
        let three = "Please:\n1. fix the parser\n2) add a test\n3. update the docs";
        let hint = delegation_hint(three, false).unwrap();
        assert!(hint.starts_with("This message lists 3 separate asks."));
        assert!(delegation_hint("1. one\n2. two", false).is_none());
        assert!(delegation_hint("Version 1.2 and 3.4 and 5.6", false).is_none());
    }

    async fn decide(kind: &str, command: &str, reasons: usize) -> ApprovalDecision {
        let reasons: Vec<String> = (0..reasons).map(|i| format!("r{i}")).collect();
        ReadOnlySubtask
            .request_approval(
                ApprovalRequest {
                    session_id: "s".into(),
                    kind: kind.into(),
                    title: "Run shell command".into(),
                    detail: command.into(),
                    payload: json!({ "command": command, "reasons": reasons }),
                },
                CancellationToken::new(),
            )
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn a_read_subtask_runs_reads_and_refuses_the_rest_without_asking() {
        assert_eq!(
            decide("command", "git log -5", 1).await,
            ApprovalDecision::Approved
        );
        assert_eq!(
            decide("command", "grep -rn foo src | head", 1).await,
            ApprovalDecision::Approved
        );
        for (kind, command, reasons) in [
            ("command", "cargo test", 1),
            ("command", "rm -rf target", 2),
            // A read that reaches the app's own folders is refused too.
            ("command", "cat ~/.local/share/haruspex/db.sqlite", 2),
            ("mcp", "ls", 1),
        ] {
            assert!(
                matches!(
                    decide(kind, command, reasons).await,
                    ApprovalDecision::Denied { reason: Some(ref r) } if r == READ_ONLY_REFUSAL
                ),
                "{command}"
            );
        }
    }

    #[test]
    fn the_prompt_names_the_task_the_folder_and_the_report_cap() {
        let p = read_subtask_prompt("/src/proj", "find the callers", 45);
        assert!(p.contains("YOUR TASK:\nfind the callers"));
        assert!(p.contains("Project folder: /src/proj"));
        assert!(p.contains("time out after 45s"));
        assert!(p.contains("under 4000 characters"));
    }
}
