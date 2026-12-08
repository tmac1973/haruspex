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

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use async_trait::async_trait;
use serde_json::Value;
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

use crate::agent::{AgentTurnConfig, ChatMessage};
use crate::code_writes::read_only_command::is_read_only_command;
use crate::core::HaruspexCore;
use crate::events::{CoreEvent, SubtaskCard};
use crate::inference::BackendDescriptor;
use crate::settings::{get_section_value, section_for_app_key};
use crate::sync_util::LockExt;
use crate::tools::delegates::RECALL_ID_SLOT;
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
pub fn subtask_max_rounds(db: &crate::db::Database) -> u32 {
    code_setting(db, "codeSubtaskMaxRounds")
        .and_then(|v| v.as_f64())
        .filter(|n| n.is_finite())
        .map(|n| (n.round() as i64).clamp(MIN_SUBTASK_ROUNDS as i64, MAX_SUBTASK_ROUNDS as i64))
        .map_or(SUBTASK_MAX_ROUNDS, |n| n as u32)
}

fn code_setting(db: &crate::db::Database, key: &str) -> Option<Value> {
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
            return Some(
                "Writing subtasks are not available yet: use mode \"read\", or make the change yourself."
                    .into(),
            )
        }
        Some(_) => return Some("mode must be \"read\" or \"write\".".into()),
    }
    if args.get("background").and_then(Value::as_bool) == Some(true) {
        return Some("Background subtasks are not available here; leave background off.".into());
    }
    None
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
pub const READ_ONLY_REFUSAL: &str = "a read-only subtask runs only commands that read (ls, cat, grep, sed -n, git log, git diff…). Name the command in your report instead";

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
    format!(
        "You are a subtask of Haruspex's coding agent, working in a project folder. Another agent handed you one task; do that task and nothing else. Nobody will answer questions: decide for yourself, and say in the report what you assumed.

YOUR TASK:
{task}

SESSION:
Project folder: {root}
You may read, not write: no file writes or edits. run_command runs only commands that read (ls, cat, grep, sed -n, git log, git diff…); anything else is refused, tests, builds and installs included. Name the ones worth running in the report instead. Commands run one at a time in the project folder without a terminal, time out after {timeout_secs}s, and a `cd` does not carry over between calls. Paths for file tools are relative to the project folder.

HOW TO WORK:
- Search first (code_grep, code_glob), then read only the slices you need (fs_read_text).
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
- Write each task in full: what to find out, where to start, and what the report must contain.
- Several delegate calls in one response run at the same time where the server allows it; at most 8 per turn.";

/// The fewest numbered asks in one message that earn a hint to delegate.
pub const DELEGATION_HINT_MIN_ASKS: usize = 3;

/// A note for a turn whose message lists several numbered asks ("1." or
/// "2)" at the start of a line), pointing at `delegate`: models that ignore
/// the SUBTASKS section follow a note about the message itself.
pub fn delegation_hint(text: &str) -> Option<String> {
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
    (asks >= DELEGATION_HINT_MIN_ASKS).then(|| {
        format!(
            "This message lists {asks} separate asks. Where they are independent of each other, hand each to a subtask with delegate in one response, so they run at the same time, instead of working through them yourself one after another."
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
    let turn_id = format!("subtask-{}", uuid::Uuid::new_v4());
    let rounds = subtask_max_rounds(&core.db);
    let timeout = code_setting(&core.db, "codeRunCommandTimeoutSecs")
        .and_then(|v| v.as_u64())
        .unwrap_or(30);
    let context_size = descriptor.context_size;
    let mut cfg = AgentTurnConfig::new(session_id, turn_id, descriptor);
    cfg.profile = ToolModeProfile::Code;
    cfg.read_only = true;
    cfg.workdir = Some(workdir.clone());
    cfg.max_iterations = Some(rounds);
    // Its report comes after many files are read, often with reasoning
    // first: the global response cap (8K by default) cut it off.
    let inference = get_section_value(&core.db, crate::settings::SettingsSection::Inference)
        .ok()
        .flatten();
    cfg.max_response_tokens =
        crate::agent::response_room::scaled_response_cap(inference.as_ref(), context_size);
    for tool in [
        "fs_write_text",
        "fs_edit_text",
        "fs_delete",
        "delegate",
        "delegate_3d",
    ] {
        cfg.denied_tools.insert(tool.into());
    }
    // Nobody is at a sub-agent to approve a call: no MCP tools.
    cfg.mcp_allowlist = Some(Default::default());

    let system = read_subtask_prompt(&workdir.to_string_lossy(), task, timeout);
    let messages = vec![
        ChatMessage::system(system),
        ChatMessage::user(task.to_string()),
    ];
    let interaction: Arc<dyn InteractionDelegate> = Arc::new(ReadOnlySubtask);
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
    // One more go for a subtask that ended with no report.
    let done = match stopped_short(&first.final_answer) {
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
    let (report, whole) = cap_report(&done.final_answer);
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

/// The `delegate` tool: a read subtask on the turn's own model, as the tool
/// result its parent reads.
pub async fn execute_delegate(
    core: &HaruspexCore,
    args: &Value,
    ctx: &ToolExecContext,
) -> ToolOutput {
    if let Some(why) = refusal(args, ctx) {
        return ToolOutput::err(format!("Error: {why}"));
    }
    if !turn_counts().lock_or_recover().take(&ctx.turn_id) {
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
    let Some(workdir) = ctx.workdir.clone() else {
        return ToolOutput::err("Error: No project folder set.");
    };
    let session = subtask_session_id(&ctx.session_id);
    let id = crate::agent::iteration::current_tool_call_id().unwrap_or_else(|| session.clone());
    let mut card = SubtaskCard {
        id: id.clone(),
        session: session.clone(),
        label: label.clone(),
        task: task.clone(),
        mode: "read".into(),
        status: "queued".into(),
        report: None,
        error: None,
        started_at: None,
        ended_at: None,
    };
    let publish = |card: &SubtaskCard| {
        ctx.bus.publish(CoreEvent::SubtaskUpdate {
            session_id: ctx.session_id.clone(),
            turn_id: ctx.turn_id.clone(),
            step_id: id.clone(),
            subtask: card.clone(),
        });
    };
    publish(&card);
    // Its own stop, which the turn's Stop also pulls (`cancel_subtask`).
    let stop = ctx.cancel.child_token();
    let _running = Running::register(&id, stop.clone());
    let slots = session_slots(&ctx.session_id);
    let _slot = tokio::select! {
        permit = slots.acquire_owned() => match permit {
            Ok(p) => p,
            Err(_) => return ToolOutput::err("Error: the subtask could not start."),
        },
        () = stop.cancelled() => {
            card.status = "stopped".into();
            card.ended_at = Some(crate::time_util::now_ms());
            publish(&card);
            return ToolOutput::err(format!("Subtask \"{label}\" was stopped before it started."));
        }
    };
    card.status = "running".into();
    card.started_at = Some(crate::time_util::now_ms());
    publish(&card);
    let run = run_read_subtask(core, &session, descriptor, workdir, &task, stop).await;
    card.ended_at = Some(crate::time_util::now_ms());
    let out = match run {
        Ok(run) => {
            card.status = if run.stopped { "stopped" } else { "done" }.into();
            card.report = (!run.report.is_empty()).then(|| run.report.clone());
            let mut out = if run.stopped {
                let said = if run.report.is_empty() {
                    String::new()
                } else {
                    format!(" What it had written:\n\n{}", run.report)
                };
                ToolOutput::err(format!("Subtask \"{label}\" was stopped.{said}"))
            } else {
                ToolOutput::ok(run.report)
            };
            if let Some(whole) = run.whole {
                out.keep_whole = Some(Box::new((format!("delegate({label})"), whole)));
            }
            out
        }
        Err(e) => {
            card.status = "failed".into();
            card.error = Some(e.clone());
            ToolOutput::err(format!("Error in subtask \"{label}\": {e}"))
        }
    };
    publish(&card);
    out
}

/// The stop handles of running subtasks, by their call id.
fn running() -> &'static Mutex<HashMap<String, CancellationToken>> {
    static RUNNING: OnceLock<Mutex<HashMap<String, CancellationToken>>> = OnceLock::new();
    RUNNING.get_or_init(Default::default)
}

/// A running subtask's stop handle, given back when it ends however it ends.
struct Running(String);

impl Running {
    fn register(id: &str, stop: CancellationToken) -> Self {
        running().lock_or_recover().insert(id.to_string(), stop);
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
        Some(stop) => {
            stop.cancel();
            true
        }
        None => false,
    }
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
    }

    #[test]
    fn the_steps_setting_is_clamped() {
        let db = crate::db::Database::open_in_memory();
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
    fn three_numbered_asks_earn_a_hint() {
        let three = "Please:\n1. fix the parser\n2) add a test\n3. update the docs";
        let hint = delegation_hint(three).unwrap();
        assert!(hint.starts_with("This message lists 3 separate asks."));
        assert!(delegation_hint("1. one\n2. two").is_none());
        assert!(delegation_hint("Version 1.2 and 3.4 and 5.6").is_none());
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
