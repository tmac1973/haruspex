//! `autonomous_coding`: preflight, decompose, the coding loop, the report
//! and the README. A port of `src/lib/agent/jobs/types/autonomous-coding/`.
//!
//! The plan folder on disk is the loop's state: `TODO-coding.md` is the
//! checklist a re-run resumes from, `PROGRESS-coding.md` the log,
//! `DECISIONS-coding.md` what preflight settled, `REPORT-coding.md` the
//! report. The runner owns the bookkeeping, the verification and the git
//! commits; a model turn builds, then reports through a forced result tool.
//!
//! After preflight nothing waits on a person: a command that reaches outside
//! the project or looks destructive is refused (`tools::native::job_scope`).
//!
//! Every stage is here and tested (`tests/autonomous_coding_integration.rs`),
//! but the desktop window still runs this type (#1541). What the window does
//! and this does not: the notification when a run ends, and the loop step's
//! live checklist (this publishes one line of progress). `delegate` and
//! `fs_read_pdf` are offered only where the host has them.

pub mod config;
mod git;
pub mod loop_state;
pub mod plan_parse;
pub mod prompts;
pub mod tools;

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use regex::Regex;
use serde_json::Value;

use crate::agent::AgentTurnResult;
use crate::db::StepStats;
use crate::jobs::pipelines::{
    add_step_stats, step_stats_from_turn, PipelineContext, PipelineOutcome,
};
use crate::settings::{get_section_value, section_for_app_key};
use crate::sync_util::LockExt;
use crate::time_util::now_ms;
use crate::tools::native::job_scope::{JobTurnScope, RefusalLog, StartedLog};
use crate::tools::{CommandHost, CommandOutcome, CommandSandbox, ToolModeProfile, ToolPolicy};

use config::{normalize_plan_dir, parse_config, CodingConfig, SigningFallback, DEFAULT_MAX_TURNS};
use git::{GitPolicy, StepBefore, StepCommit};
use loop_state::{
    begin_repair_cycle, clip_note, ensure_phased, mark_done, mark_phase_items_done,
    next_actionable, normalize_task_list_plan, parse_todo_plan, phase_needing_verify,
    record_failure, record_phase_build, record_phase_build_failure, render_overview,
    render_todo_plan, set_phase_verify, summarize, LoopPlan, LoopSummary, PhaseVerify, TaskItem,
    TaskStatus, MAX_PHASE_BUILD_ATTEMPTS, MAX_PHASE_REPAIR_CYCLES, NOTE_CHARS,
};
use plan_parse::{
    extract_decision_command, is_phase_file, parse_guided_plan, PlanFile,
    VERIFICATION_COMMAND_HEADING,
};
use prompts::{
    background_rules, decompose_prompt, finalize_prompt, iteration_prompt, phase_turn_prompt,
    preflight_prompt, readme_prompt, BoundaryRefusal, PreflightBrief,
};
use tools::{
    confined_allowlist, decompose_tools, finalize_tools, loop_tools, preflight_tools, result_tool,
    BACKGROUND_TOOLS, SUBMIT_ITERATION_RESULT, SUBMIT_PHASE_RESULT, SUBMIT_PREFLIGHT,
    SUBMIT_TASK_LIST,
};

pub const PREFLIGHT: i64 = 0;
pub const DECOMPOSE: i64 = 1;
pub const LOOP: i64 = 2;
pub const FINALIZE: i64 = 3;
pub const DOCUMENT: i64 = 4;

/// The run's steps, in order: its stages.
pub fn plan_step_prompts() -> Vec<String> {
    [
        "Preflight",
        "Decompose",
        "Coding loop",
        "Finalize",
        "Document",
    ]
    .iter()
    .map(|s| (*s).to_string())
    .collect()
}

/// An interview over a whole plan can take many questions.
const PREFLIGHT_MAX_ITERATIONS: u32 = 80;
const DECOMPOSE_MAX_ITERATIONS: u32 = 60;
/// A phase build turn's limit, as a multiple of one coding turn's.
const PHASE_TURN_CEILING_MULT: u32 = 2;
const FINALIZE_MAX_ITERATIONS: u32 = 30;
const DOCUMENT_MAX_ITERATIONS: u32 = 60;
/// Turns asked for a file that was only described, or a list never submitted.
const MAX_WRITE_ATTEMPTS: u32 = 3;
/// Failures before an item worked on its own is blocked. A repair gets one.
const ITEM_MAX_ATTEMPTS: u32 = 3;

/// The loop step's live checklist, as the window shows it: each item's
/// status, `running` for `running_id`, and its attempts against its cap (a
/// repair gets one).
pub fn checklist(
    items: &[TaskItem],
    running_id: Option<&str>,
) -> Vec<crate::events::ChecklistEntry> {
    items
        .iter()
        .map(|i| {
            let running = running_id == Some(i.id.as_str());
            let cap = if i.repair { 1 } else { ITEM_MAX_ATTEMPTS };
            let status = match (running, i.status) {
                (true, _) => "running",
                (_, TaskStatus::Todo) => "todo",
                (_, TaskStatus::Done) => "done",
                (_, TaskStatus::Blocked) => "blocked",
            };
            let detail = if i.status == TaskStatus::Blocked {
                Some(format!("blocked after {} attempt(s)", i.attempts))
            } else if running {
                Some(format!("attempt {}/{cap}", i.attempts + 1))
            } else if i.attempts > 0 {
                Some(format!("attempt {}/{cap}", i.attempts))
            } else {
                None
            };
            crate::events::ChecklistEntry {
                label: format!("{}. {}", i.id, i.title),
                status: status.into(),
                detail,
            }
        })
        .collect()
}
/// How many recent progress entries go into an iteration's prompt.
const PROGRESS_TAIL_ENTRIES: usize = 12;
const GIT_TIMEOUT_SECS: u64 = 120;
/// A phase verification may run a real test suite.
const VERIFY_TIMEOUT_SECS: u64 = 600;
const STEP_OUTPUT_MAX_CHARS: usize = 30_000;

/// A step's stored output, cut from the end so the summary line stays.
pub fn cap_output(text: &str) -> String {
    if text.chars().count() <= STEP_OUTPUT_MAX_CHARS {
        return text.to_string();
    }
    format!(
        "{}\n\n[… output truncated — the full log lives in PROGRESS-coding.md]",
        text.chars().take(STEP_OUTPUT_MAX_CHARS).collect::<String>()
    )
}

/// A phase build turn's tool rounds: 40 and 20 an item still to do, up to
/// twice one coding turn's.
pub fn phase_turn_budget(max_turns: u32, todo_items: usize) -> u32 {
    (PHASE_TURN_CEILING_MULT * max_turns).min(40 + todo_items as u32 * 20)
}

/// How the verification command changed, or `None` when it did not.
pub fn format_command_change(prev: Option<&str>, next: Option<&str>) -> Option<String> {
    (prev != next).then(|| {
        format!(
            "- phase verification: `{}` → `{}`",
            prev.unwrap_or("(none)"),
            next.unwrap_or("(none)")
        )
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IterationOutcome {
    pub done: bool,
    pub note: String,
}

impl IterationOutcome {
    fn status(&self) -> &'static str {
        if self.done {
            "done"
        } else {
            "failed"
        }
    }
}

/// An iteration's verdict, held to the item it was given: a result for any
/// other item is a failed attempt.
pub fn check_assigned_item(
    item_id: &str,
    outcome: IterationOutcome,
    target_id: &str,
) -> IterationOutcome {
    if item_id == target_id {
        return outcome;
    }
    IterationOutcome {
        done: false,
        note: format!(
            "Reported a result for \"{item_id}\" instead of the assigned \
             item {target_id} — counted as a failed attempt. Original note: {}",
            outcome.note
        ),
    }
}

/// A "done" verdict once its work is committed: a step that changed nothing
/// failed, and a commit made unsigned or skipped is said in the note.
pub fn apply_step_commit(note: &str, commit: StepCommit) -> IterationOutcome {
    if !commit.changed {
        return IterationOutcome {
            done: false,
            note: format!(
                "Claimed done but changed nothing (no diff, no new commit). Original note: {note}"
            ),
        };
    }
    let note = if commit.unsigned {
        format!("{note}\n\nNOTE: commit made UNSIGNED — the signing authorization (e.g. 1Password) was unavailable. If the branch needs signed commits, re-sign it before pushing (e.g. git rebase --exec 'git commit --amend --no-edit -S').")
    } else if commit.commit_skipped {
        format!("{note}\n\nNOTE: commit SKIPPED — the signing authorization was unavailable and this job never commits unsigned. The work remains uncommitted in the working tree.")
    } else {
        note.to_string()
    };
    IterationOutcome { done: true, note }
}

/// Why a phase build turn does not count as having built the phase, or
/// `None` when it does. `dirty` is `None` with git off: then the turn's own
/// writes outside the plan folder are the only evidence.
pub fn phase_build_shortfall(
    note: &str,
    writes_outside_plan_dir: usize,
    dirty: Option<bool>,
    plan_dir: &str,
) -> Option<String> {
    static SELF_REPORTED_FAILURE: OnceLock<Regex> = OnceLock::new();
    if writes_outside_plan_dir == 0 && dirty != Some(true) {
        return Some(format!("the turn changed nothing outside {plan_dir}"));
    }
    // Anchored to the start, so the words inside a summary of real work do
    // not count.
    let said_so = SELF_REPORTED_FAILURE
        .get_or_init(|| {
            Regex::new(
                r"(?i)^\W*(not implemented|stuck\b|nothing (was )?(implemented|written|built)|no code (was )?written|blocked\b)",
            )
            .unwrap()
        })
        .is_match(note);
    said_so.then(|| "the turn reported that it did not implement the phase".to_string())
}

/// One model turn of the run.
struct Turn {
    kind: &'static str,
    system: String,
    user: String,
    max_iterations: u32,
    tools: Vec<String>,
    force: Option<&'static str>,
    /// The only folder the turn may write. `None`: the whole working folder.
    write_root: Option<String>,
    /// A person is there to answer a question or approve a command.
    interactive: bool,
    expects_file_output: bool,
}

impl Turn {
    fn new(kind: &'static str, system: String, user: String, tools: Vec<String>) -> Self {
        Self {
            kind,
            system,
            user,
            max_iterations: 10,
            tools,
            force: None,
            write_root: None,
            interactive: false,
            expects_file_output: false,
        }
    }
}

/// The arguments of every call to `name` in a turn, in order.
fn calls_of(res: &AgentTurnResult, name: &str) -> Vec<Value> {
    res.messages
        .iter()
        .filter_map(|m| m.tool_calls.as_ref())
        .flatten()
        .filter(|tc| tc.function.name == name)
        .filter_map(|tc| serde_json::from_str::<Value>(&tc.function.arguments).ok())
        .collect()
}

struct PreflightOutcome {
    ready: bool,
    blockers: Vec<String>,
    decisions_resolved: Option<f64>,
    /// The model's closing words, kept in the step's output.
    summary: String,
}

/// What every stage of one run shares.
struct Run<'a> {
    ctx: &'a PipelineContext,
    repo: PathBuf,
    cfg: CodingConfig,
    confined: bool,
    host: Option<Arc<dyn CommandHost>>,
    refusals: RefusalLog,
    plan_dir: String,
    decisions_path: String,
    todo_path: String,
    progress_path: String,
    report_path: String,
    turn_seq: AtomicU32,
    /// What the step in flight has spent so far.
    stage_stats: Mutex<Option<StepStats>>,
}

impl Run<'_> {
    fn sandbox(&self) -> Option<CommandSandbox> {
        self.confined.then_some(CommandSandbox::NoNetwork)
    }

    fn path(&self, rel: &str) -> Option<PathBuf> {
        crate::tools::native::fs::resolve_path(rel, Some(&self.repo)).ok()
    }

    fn exists(&self, rel: &str) -> bool {
        self.path(rel).is_some_and(|p| p.exists())
    }

    fn read_text(&self, rel: &str) -> Option<String> {
        std::fs::read_to_string(self.path(rel)?).ok()
    }

    fn write_text(&self, rel: &str, content: &str) -> Result<(), String> {
        let path = self
            .path(rel)
            .ok_or_else(|| format!("{rel} is outside the working folder"))?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("Could not write {rel}: {e}"))?;
        }
        crate::tools::created_files::track_run_write_now(&path, || std::fs::write(&path, content))
            .map_err(|e| format!("Could not write {rel}: {e}"))
    }

    /// Run one of the runner's own commands in the working folder: git, or
    /// the verification command. A confined run's go through the sandbox.
    async fn exec(&self, command: &str, timeout_secs: u64) -> Result<CommandOutcome, String> {
        match &self.host {
            Some(host) => {
                host.run_sandboxed(
                    command,
                    &self.repo,
                    timeout_secs,
                    self.sandbox(),
                    self.ctx.cancel.clone(),
                )
                .await
            }
            None if self.confined => Err("this host has no command sandbox".into()),
            None => {
                crate::tools::native::interaction::run_without_host(
                    command,
                    &self.ctx.tool_exec_ctx("runner"),
                )
                .await
            }
        }
    }

    fn start(&self, step: i64, label: &str) {
        *self.stage_stats.lock_or_recover() = None;
        self.ctx.start_step(step, label);
    }

    fn finish(&self, step: i64, output: &str) {
        let stats = self.stage_stats.lock_or_recover().take();
        self.ctx.finish_step(step, output, stats.as_ref());
    }

    /// Whether a loop turn may hand reading to subtasks: Settings → Code →
    /// Subtasks, and a `delegate` tool to hand it to. Read when the turn
    /// starts, so its tools and its prompt agree.
    fn loop_subtasks(&self) -> bool {
        if self.confined {
            return false;
        }
        let off = get_section_value(&self.ctx.core.db, section_for_app_key("codeSubtasks"))
            .ok()
            .flatten()
            .and_then(|section| section.get("codeSubtasks").cloned())
            .is_some_and(|v| v.as_str() == Some("off"));
        !off && !self.offered(&["delegate".to_string()]).is_empty()
    }

    fn offered(&self, names: &[String]) -> Vec<crate::tools::ToolDefinition> {
        let policy = ToolPolicy {
            tier: self.ctx.descriptor.capability_tier,
            // A coding run works in a project: it has the project's tools.
            profile: ToolModeProfile::Code,
            allowlist: Some(names.iter().cloned().collect::<HashSet<String>>()),
            loaded_families: HashSet::new(),
            external_available: self.ctx.core.external_delegate().is_some(),
            defer: None,
        };
        let mut defs = self.ctx.core.tools.offered_definitions(&policy);
        defs.retain(|def| names.contains(&def.function.name));
        defs
    }

    /// Run one model turn with exactly `turn.tools`, held to the run's rules
    /// for writes and commands.
    async fn turn(&self, turn: Turn) -> Result<AgentTurnResult, String> {
        let seq = self.turn_seq.fetch_add(1, Ordering::SeqCst);
        let mut cfg = self.ctx.turn_config(&format!("{}-{seq}", turn.kind));
        cfg.profile = ToolModeProfile::Code;
        cfg.max_iterations = Some(turn.max_iterations);
        cfg.force_final_tool = turn.force.map(String::from);
        cfg.expects_file_output = turn.expects_file_output;
        let names = if self.confined {
            confined_allowlist(&turn.tools)
        } else {
            turn.tools
        };
        let mut defs = self.offered(&names);
        defs.extend(names.iter().filter_map(|name| result_tool(name)));
        // Only a turn that can read and stop a background command starts one.
        let started = BACKGROUND_TOOLS
            .iter()
            .all(|tool| defs.iter().any(|def| def.function.name == *tool))
            .then(StartedLog::default);
        let mut system = turn.system;
        if started.is_some() {
            system.push_str(&background_rules());
        }
        cfg.override_tools = Some(defs);
        cfg.job_scope = Some(Arc::new(JobTurnScope {
            write_root: turn.write_root.filter(|root| !root.trim().is_empty()),
            attended: turn.interactive,
            sandbox: self.sandbox(),
            refusals: self.refusals.clone(),
            background: started.clone(),
        }));

        let began = now_ms();
        let res = self
            .ctx
            .core
            .run_ephemeral(
                cfg,
                system,
                turn.user,
                self.ctx.interaction.clone(),
                None,
                self.ctx.cancel.clone(),
            )
            .await;
        // However the turn ended: the next one knows nothing of what this one
        // started, and a server left up holds its port against the checks.
        if let (Some(host), Some(started)) = (&self.host, started) {
            let ids = std::mem::take(&mut *started.lock_or_recover());
            if !ids.is_empty() {
                host.stop_background(&ids).await;
            }
        }
        let res = res.map_err(|e| e.to_string())?;
        let spent = step_stats_from_turn(&res, now_ms() - began);
        {
            let mut stats = self.stage_stats.lock_or_recover();
            *stats = Some(match stats.as_ref() {
                Some(so_far) => add_step_stats(so_far, &spent),
                None => spent,
            });
        }
        self.ctx.check_cancelled()?;
        Ok(res)
    }

    fn preflight_system(&self, web_research: bool, interactive: bool) -> String {
        preflight_prompt(
            &self.plan_dir,
            &self.decisions_path,
            &PreflightBrief {
                web_research,
                interactive,
                open_findings: &self.cfg.open_findings,
                asset_spec_path: self.cfg.asset_spec_path.as_deref(),
                missing_assets: &self.cfg.missing_assets,
                models_spec_path: self.cfg.models_spec_path.as_deref(),
                missing_models: &self.cfg.missing_models,
            },
        )
    }

    /// The preflight turn. Its verdict is the `submit_preflight` call.
    async fn run_preflight_turn(
        &self,
        web_research: bool,
        interactive: bool,
    ) -> Result<PreflightOutcome, String> {
        let plan_dir = &self.plan_dir;
        let user = if interactive {
            format!(
                "Run the preflight for the plan in {plan_dir}. Interview me about anything \
                 unresolved — after this I will not be available."
            )
        } else {
            format!(
                "Run the preflight for the plan in {plan_dir}. Nobody is available to \
                 answer questions: settle every open decision yourself from the plan and \
                 the working directory, and record what you chose."
            )
        };
        let mut turn = Turn::new(
            "preflight",
            self.preflight_system(web_research, interactive),
            user,
            preflight_tools(interactive, web_research),
        );
        turn.max_iterations = PREFLIGHT_MAX_ITERATIONS;
        turn.interactive = interactive;
        turn.write_root = Some(plan_dir.clone());
        turn.force = Some(SUBMIT_PREFLIGHT);
        let res = self.turn(turn).await?;
        // The turn ends on its result call, so its closing words are the
        // text it sent with a call when it gave no answer after one.
        let summary = std::iter::once(res.final_answer.clone())
            .chain(
                res.messages
                    .iter()
                    .rev()
                    .filter(|m| m.role == "assistant")
                    .map(|m| m.content.text()),
            )
            .map(|text| text.trim().to_string())
            .find(|text| !text.is_empty())
            .unwrap_or_default();
        let verdict = calls_of(&res, SUBMIT_PREFLIGHT)
            .into_iter()
            .rev()
            .find(|args| args.get("ready").is_some_and(Value::is_boolean));
        // Never start an unattended run on a missing verdict.
        let Some(verdict) = verdict else {
            return Ok(PreflightOutcome {
                ready: false,
                blockers: vec!["The model never reported a preflight verdict.".into()],
                decisions_resolved: None,
                summary,
            });
        };
        Ok(PreflightOutcome {
            ready: verdict["ready"].as_bool().unwrap_or(false),
            blockers: verdict
                .get("blockers")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(String::from)
                .collect(),
            decisions_resolved: verdict.get("decisions_resolved").and_then(Value::as_f64),
            summary,
        })
    }

    /// A model may describe a write without making it. Check that the file
    /// is on disk, asking again up to three times before failing.
    #[allow(clippy::too_many_arguments)]
    async fn ensure_file_written(
        &self,
        rel_path: &str,
        write_root: &str,
        system: &str,
        tools: Vec<String>,
        what: &str,
        may_ask_user: bool,
        kind: &'static str,
    ) -> Result<(), String> {
        for _ in 0..MAX_WRITE_ATTEMPTS {
            self.ctx.check_cancelled()?;
            if self.exists(rel_path) {
                return Ok(());
            }
            let ask = if may_ask_user {
                format!(
                    "If a decision is still unresolved, ask the user now (ask_user_question), \
                     then write the {what} to {rel_path} with fs_write_text and stop."
                )
            } else {
                format!(
                    "Do NOT do anything else; write the {what} to {rel_path} now \
                     with fs_write_text, then stop."
                )
            };
            let mut turn = Turn::new(
                kind,
                system.to_string(),
                format!(
                    "I don't see {rel_path} on disk yet — you may have described writing it \
                     without actually calling fs_write_text. {ask}"
                ),
                tools.clone(),
            );
            turn.max_iterations = if may_ask_user { 30 } else { 10 };
            turn.interactive = may_ask_user;
            turn.write_root = Some(write_root.to_string());
            turn.expects_file_output = true;
            self.turn(turn).await?;
        }
        self.ctx.check_cancelled()?;
        if self.exists(rel_path) {
            return Ok(());
        }
        Err(format!(
            "The {what} was never written to {rel_path} after \
             {MAX_WRITE_ATTEMPTS} attempts. The selected model may be too small to follow \
             the write step reliably — try a larger model."
        ))
    }

    /// The plan folder read straight into a checklist, when it follows the
    /// guided-planning template. `None`: the model decomposes.
    fn try_parse_plan_dir(&self) -> Option<LoopPlan> {
        let dir = self.path(&self.plan_dir)?;
        let mut files: Vec<PlanFile> = Vec::new();
        for entry in std::fs::read_dir(dir).ok()?.flatten() {
            if entry.file_type().map(|t| t.is_dir()).unwrap_or(true) {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if !is_phase_file(&name) {
                continue;
            }
            let content = self.read_text(&format!("{}{name}", self.plan_dir))?;
            files.push(PlanFile { name, content });
        }
        parse_guided_plan(&files, &self.plan_dir)
    }

    /// The decompose turn, run again when the model submits no list.
    async fn obtain_task_list(&self) -> Result<LoopPlan, String> {
        let mut user = format!(
            "The plan in {} is fully decided (see {}). \
             Decompose it into the atomic coding checklist.",
            self.plan_dir, self.decisions_path
        );
        for _ in 0..MAX_WRITE_ATTEMPTS {
            self.ctx.check_cancelled()?;
            let mut turn = Turn::new(
                "decompose",
                decompose_prompt(&self.plan_dir, &self.decisions_path),
                user,
                decompose_tools(),
            );
            turn.max_iterations = DECOMPOSE_MAX_ITERATIONS;
            turn.force = Some(SUBMIT_TASK_LIST);
            let res = self.turn(turn).await?;
            let items = calls_of(&res, SUBMIT_TASK_LIST)
                .into_iter()
                .rev()
                .find_map(|args| args.get("items").filter(|i| i.is_array()).cloned());
            let plan = normalize_task_list_plan(&items.unwrap_or(Value::Null));
            if !plan.items.is_empty() {
                return Ok(plan);
            }
            user = "You did not call submit_task_list, so no checklist was recorded. Call it now \
                    with the COMPLETE dependency-ordered step list for the whole plan."
                .into();
        }
        Err(format!(
            "The model never produced a task list (no submit_task_list call) after \
             {MAX_WRITE_ATTEMPTS} attempts. The selected model may be too small for \
             autonomous coding — try a larger model."
        ))
    }

    /// The phase verification command, read fresh each time: a repair may
    /// fix a broken one. The decisions file first, then the plan's overview.
    fn resolve_verify_command(&self) -> Option<String> {
        let decisions = self.read_text(&self.decisions_path).unwrap_or_default();
        extract_decision_command(&decisions, VERIFICATION_COMMAND_HEADING).or_else(|| {
            let overview = self
                .read_text(&format!("{}overview.md", self.plan_dir))
                .unwrap_or_default();
            extract_decision_command(&overview, VERIFICATION_COMMAND_HEADING)
        })
    }

    /// Run the verification command. Whether it passed, and its output.
    async fn run_check_command(&self, command: &str) -> (bool, String) {
        match self.exec(command, VERIFY_TIMEOUT_SECS).await {
            Ok(r) => {
                let oom = r.out_of_memory.then(|| {
                    "Killed: this command went over its memory limit, so the system stopped it. \
                     Something it runs allocates without bound: a loop that never ends while it \
                     appends, runaway recursion, or loading far more data than intended. It will \
                     fail the same way again, so do not re-run it unchanged. Find the cause first, \
                     for example by running the failing tests one at a time with a short timeout."
                        .to_string()
                });
                let output = oom
                    .into_iter()
                    .chain([r.stdout.clone(), r.stderr.clone()])
                    .filter(|part| !part.is_empty())
                    .collect::<Vec<_>>()
                    .join("\n");
                let output = output.trim();
                let passed = r.exit_code == Some(0);
                if output.is_empty() {
                    let code = r.exit_code.map_or("null".to_string(), |c| c.to_string());
                    (passed, format!("(no output, exit {code})"))
                } else {
                    (passed, output.to_string())
                }
            }
            Err(e) => (false, format!("Check command failed to run: {e}")),
        }
    }

    fn boundary_refusals(&self) -> Vec<BoundaryRefusal> {
        self.refusals
            .lock_or_recover()
            .iter()
            .map(|r| BoundaryRefusal {
                command: r.command.clone(),
                reasons: r.reasons.clone(),
            })
            .collect()
    }
}

/// The loop stage's state: the plan, the log, and what the last turns said.
struct LoopState {
    plan: LoopPlan,
    progress: String,
    recent_notes: VecDeque<String>,
    /// Every entry of this run, for the step's stored output.
    run_entries: Vec<String>,
    /// Each phase's latest repair note, given whole to its next repair.
    last_repair_note: HashMap<String, String>,
    known_command: Option<String>,
    saw_command: bool,
    iteration: u32,
}

impl LoopState {
    /// Add an entry to the log, and store the plan unless only the log changed.
    fn record(
        &mut self,
        run: &Run<'_>,
        entry: String,
        clipped: Option<String>,
        log_only: bool,
    ) -> Result<(), String> {
        self.recent_notes
            .push_back(clipped.unwrap_or_else(|| entry.clone()));
        if self.recent_notes.len() > PROGRESS_TAIL_ENTRIES {
            self.recent_notes.pop_front();
        }
        self.progress.push('\n');
        self.progress.push_str(&entry);
        self.run_entries.push(entry);
        run.ctx.emit_checklist(checklist(&self.plan.items, None));
        if !log_only {
            run.write_text(&run.todo_path, &render_todo_plan(&self.plan))?;
        }
        run.write_text(&run.progress_path, &self.progress)
    }

    /// The verification command as it is now. A missing one and a changed
    /// one are both said loudly in the log.
    fn current_command(&mut self, run: &Run<'_>) -> Result<Option<String>, String> {
        let cmd = run.resolve_verify_command();
        if !self.saw_command && cmd.is_none() {
            self.record(
                run,
                format!(
                    "## No verification command available\n\nNo phase verification command \
                     could be resolved from DECISIONS-coding.md or the plan overview — \
                     phases will NOT be verified. If this is unexpected, check the \
                     \"## {VERIFICATION_COMMAND_HEADING}\" section of the decisions file.\n"
                ),
                None,
                true,
            )?;
        }
        let diff = self
            .saw_command
            .then(|| format_command_change(self.known_command.as_deref(), cmd.as_deref()))
            .flatten();
        if let Some(diff) = diff {
            self.record(
                run,
                format!(
                    "## Verification command changed mid-run\n\n{diff}\n\nA repair item may \
                     legitimately fix a broken command; review this change when the run finishes.\n"
                ),
                None,
                true,
            )?;
        }
        self.known_command = cmd.clone();
        self.saw_command = true;
        Ok(cmd)
    }

    /// One continuous turn builds the whole phase. When it built something,
    /// every item of the phase is marked done and verification takes over.
    /// A turn that built nothing is not believed: the phase is tried again.
    async fn run_phase_context_turn(
        &mut self,
        run: &Run<'_>,
        phase_id: &str,
        verify_cmd: Option<&str>,
        git: GitPolicy,
        max_iterations: u32,
    ) -> Result<(), String> {
        let title = self
            .plan
            .phases
            .iter()
            .find(|p| p.id == phase_id)
            .map(|p| p.title.clone())
            .unwrap_or_default();
        let list = self
            .plan
            .items
            .iter()
            .filter(|i| i.phase.as_deref() == Some(phase_id) && i.status == TaskStatus::Todo)
            .map(|i| {
                format!(
                    "- {}. {}\n  {}",
                    i.id,
                    i.title,
                    i.description.replace('\n', " ")
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        let verify_line = match verify_cmd {
            Some(cmd) => format!("The runner will verify the phase with: `{cmd}`"),
            None => "No verification command is configured for this run.".to_string(),
        };
        let user =
            format!("Implement ALL of Phase {phase_id} — {title}:\n\n{list}\n\n{verify_line}");

        let subtasks = run.loop_subtasks();
        run.ctx
            .emit_progress(format!("Phase {phase_id} — {title} (continuous build)"));
        let mut turn = Turn::new(
            "loop.phase",
            phase_turn_prompt(verify_cmd, &run.plan_dir, subtasks),
            user,
            loop_tools(SUBMIT_PHASE_RESULT, subtasks),
        );
        turn.max_iterations = max_iterations;
        turn.force = Some(SUBMIT_PHASE_RESULT);
        let res = run.turn(turn).await?;

        let note = calls_of(&res, SUBMIT_PHASE_RESULT)
            .into_iter()
            .rev()
            .find_map(|args| args.get("note").and_then(Value::as_str).map(String::from))
            .unwrap_or_default();
        let note = note.trim();
        // A write into the plan folder is not phase work.
        let wrote = ["fs_write_text", "fs_edit_text"]
            .iter()
            .flat_map(|name| calls_of(&res, name))
            .filter(|args| {
                args.get("path")
                    .and_then(Value::as_str)
                    .is_some_and(|path| !path.trim().starts_with(&run.plan_dir))
            })
            .count();
        let dirty = run.changed_outside_plan_dir(git).await?;
        let shown = clip_note(
            if note.is_empty() {
                "(no summary given)"
            } else {
                note
            },
            NOTE_CHARS,
        );

        if let Some(why) = phase_build_shortfall(note, wrote, dirty, &run.plan_dir) {
            let (builds, exhausted) = record_phase_build_failure(&mut self.plan, phase_id);
            let next = if exhausted {
                format!(
                    "Phase BLOCKED: {MAX_PHASE_BUILD_ATTEMPTS} build turns produced nothing. \
                     Its items are marked blocked so the run moves on.\n\n"
                )
            } else {
                "Retrying the phase on a fresh context.\n\n".to_string()
            };
            return self.record(
                run,
                format!(
                    "## Phase {phase_id} — {title}: build turn produced NO WORK \
                     (attempt {builds}/{MAX_PHASE_BUILD_ATTEMPTS}) — {why}\n\n{next}{shown}\n"
                ),
                None,
                false,
            );
        }

        record_phase_build(&mut self.plan, phase_id);
        mark_phase_items_done(&mut self.plan, phase_id);
        self.record(
            run,
            format!("## Phase {phase_id} — {title}: build turn finished\n\n{shown}\n"),
            None,
            false,
        )
    }

    /// One iteration on a fresh context, for one item. The item id it
    /// reported for, and its verdict.
    async fn run_iteration_turn(
        &self,
        run: &Run<'_>,
        verify_cmd: Option<&str>,
        target: &TaskItem,
        max_turns: u32,
    ) -> Result<(String, IterationOutcome), String> {
        let phase = self
            .plan
            .phases
            .iter()
            .find(|p| Some(&p.id) == target.phase.as_ref());
        let recent: Vec<&str> = self.recent_notes.iter().map(String::as_str).collect();
        let user = [
            format!(
                "Work on EXACTLY ONE checklist item: {}. {}",
                target.id, target.title
            ),
            phase.map_or(String::new(), |p| format!("(Phase {} — {})", p.id, p.title)),
            if target.description.is_empty() {
                String::new()
            } else {
                format!("\nWhat \"done\" means: {}", target.description)
            },
            String::new(),
            "Current checklist:".into(),
            "```markdown".into(),
            render_overview(&self.plan.items),
            "```".into(),
            if recent.is_empty() {
                String::new()
            } else {
                format!(
                    "\nRecent progress notes (newest last):\n\n{}",
                    recent.join("\n")
                )
            },
        ]
        .join("\n");

        let subtasks = run.loop_subtasks();
        let mut turn = Turn::new(
            if target.repair {
                "loop.repair"
            } else {
                "loop.step"
            },
            iteration_prompt(verify_cmd, &run.plan_dir, subtasks),
            user,
            loop_tools(SUBMIT_ITERATION_RESULT, subtasks),
        );
        turn.max_iterations = max_turns;
        turn.force = Some(SUBMIT_ITERATION_RESULT);
        let res = run.turn(turn).await?;

        let Some(args) = calls_of(&res, SUBMIT_ITERATION_RESULT).pop() else {
            return Ok((
                target.id.clone(),
                IterationOutcome {
                    done: false,
                    note: "The iteration ended without a structured result (no submit_iteration_result call)."
                        .into(),
                },
            ));
        };
        let text = |key: &str| args.get(key).and_then(Value::as_str).map(str::trim);
        let item_id = text("item_id").filter(|id| !id.is_empty());
        Ok((
            item_id.unwrap_or(&target.id).to_string(),
            IterationOutcome {
                done: text("status") == Some("done"),
                note: text("note")
                    .filter(|n| !n.is_empty())
                    .unwrap_or("(no note given)")
                    .to_string(),
            },
        ))
    }
}

/// Run the whole pipeline. The folder's lease is held from the first stage
/// to the last, so no Code session writes the same files meanwhile.
pub async fn run(ctx: &PipelineContext) -> Result<PipelineOutcome, String> {
    let result = run_job(ctx).await;
    // The morning-after signal: the user started this and walked away.
    match &result {
        Ok((sum, report)) => ctx.core.notify(
            "Autonomous coding finished",
            &format!(
                "{}: {} done, {} blocked — report in {report}",
                ctx.job.name, sum.done, sum.blocked
            ),
        ),
        Err(e) if !ctx.cancel.is_cancelled() => {
            let short: String = e.chars().take(180).collect();
            ctx.core.notify(
                "Autonomous coding failed",
                &format!("{}: {short}", ctx.job.name),
            );
        }
        Err(_) => {}
    }
    result.map(|_| PipelineOutcome::none())
}

/// The run; what the loop left, and where the report is.
async fn run_job(ctx: &PipelineContext) -> Result<(LoopSummary, String), String> {
    let cfg = parse_config(&ctx.type_config());
    let trigger = ctx
        .scope
        .db
        .get_job_run(ctx.run_id)
        .map(|run| run.trigger)
        .unwrap_or_default();
    if trigger == "scheduled" {
        return Err(
            "Autonomous coding runs start with an interactive preflight interview — \
             run this job manually, not on a schedule."
                .into(),
        );
    }
    let Some(plan_dir) = cfg.plan_dir.as_deref().map(normalize_plan_dir) else {
        return Err("No plan directory configured — edit the job and set one.".into());
    };
    let Some(repo) = ctx.workdir.clone().filter(|dir| dir.is_dir()) else {
        return Err("No working folder — edit the job and set one that exists.".into());
    };
    let confined = cfg.confined == Some(true);
    let host = ctx.command_host();
    if confined {
        let reason = match &host {
            Some(host) => {
                let probe = host.sandbox_probe().await;
                (!probe.available).then(|| probe.reason.unwrap_or_else(|| "no reason given".into()))
            }
            None => Some("no reason given".into()),
        };
        if let Some(reason) = reason {
            return Err(format!("Network sandbox unavailable: {reason}"));
        }
    }

    let session = format!("job-{}-run-{}", ctx.job.id, ctx.run_id);
    let leases = ctx.core.code_write_host();
    if let Err(holder) = leases
        .take_folder(&repo, &session, &ctx.job.name, "jobs")
        .await
    {
        return Err(crate::code_writes::turn_writes::lease_refusal(&holder)
            .trim_start_matches("Error: ")
            .to_string());
    }
    let run = Run {
        ctx,
        repo,
        confined,
        host,
        refusals: RefusalLog::default(),
        decisions_path: format!("{plan_dir}DECISIONS-coding.md"),
        todo_path: format!("{plan_dir}TODO-coding.md"),
        progress_path: format!("{plan_dir}PROGRESS-coding.md"),
        report_path: format!("{plan_dir}REPORT-coding.md"),
        plan_dir,
        cfg,
        turn_seq: AtomicU32::new(0),
        stage_stats: Mutex::new(None),
    };
    let result = run_stages(&run, &trigger).await;
    leases.release_folder(&session).await;
    result.map(|sum| (sum, run.report_path.clone()))
}

async fn run_stages(run: &Run<'_>, trigger: &str) -> Result<LoopSummary, String> {
    let ctx = run.ctx;
    let cfg = &run.cfg;
    // A chained run was started by a run that has ended: nobody is there to
    // interview. `mute_preflight` is the same state, chosen. Settled once, so
    // preflight's prompt, its tools and its turn agree.
    let interactive = trigger != "chained" && cfg.mute_preflight != Some(true);
    // A confined run has no web tools, so its prompts must not offer them.
    let web_research = !run.confined && cfg.web_research.unwrap_or(true);

    // Stage 0, preflight: the last moment a person is there.
    run.start(PREFLIGHT, "Preflight");
    let outcome = run.run_preflight_turn(web_research, interactive).await?;
    if !outcome.ready {
        let why = if outcome.blockers.is_empty() {
            "- (no blockers given)".to_string()
        } else {
            outcome
                .blockers
                .iter()
                .map(|b| format!("- {b}"))
                .collect::<Vec<_>>()
                .join("\n")
        };
        return Err(format!(
            "Preflight found blockers — fix the plan and re-run:\n{why}"
        ));
    }
    run.ensure_file_written(
        &run.decisions_path,
        &run.plan_dir,
        &run.preflight_system(web_research, interactive),
        preflight_tools(interactive, web_research),
        "decisions file",
        interactive,
        "write.retry",
    )
    .await?;
    let summary = if outcome.summary.is_empty() {
        String::new()
    } else {
        format!("\n\n---\n\n{}", outcome.summary)
    };
    run.finish(
        PREFLIGHT,
        &format!(
            "Ready to code — {} decision(s) resolved → {}{summary}",
            outcome.decisions_resolved.unwrap_or(0.0),
            run.decisions_path
        ),
    );

    // The git baseline right after preflight: its commit is where a signer
    // asks for authorization, and the user has just answered the interview.
    ctx.check_cancelled()?;
    // The sandbox hides the signing agent's socket, so a confined run's
    // commits are unsigned from the first.
    let fallback = if run.confined {
        SigningFallback::Unsigned
    } else {
        cfg.signing_fallback.unwrap_or(SigningFallback::Unsigned)
    };
    let git = GitPolicy {
        enabled: cfg.use_git != Some(false),
        fallback,
    };
    if git.enabled {
        run.ensure_git_baseline(fallback, cfg.create_branch.unwrap_or(true))
            .await?;
    }

    // Stage 1, decompose or resume: a TODO file that parses is the loop's
    // state, so a run that was stopped goes on where it was.
    run.start(DECOMPOSE, "Decompose");
    ctx.check_cancelled()?;
    let resumed = parse_todo_plan(&run.read_text(&run.todo_path).unwrap_or_default());
    let plan = match resumed {
        Some(resumed) => {
            let plan = ensure_phased(resumed);
            let s = summarize(&plan.items);
            run.finish(
                DECOMPOSE,
                &format!(
                    "Resumed {} — {} step(s): {} done, {} blocked, {} to do",
                    run.todo_path, s.total, s.done, s.blocked, s.todo
                ),
            );
            plan
        }
        None => {
            // A plan that follows the template is parsed, not decomposed:
            // the same list on every run.
            let (plan, output) = match run.try_parse_plan_dir() {
                Some(plan) => {
                    let output = format!(
                        "Parsed the plan's own structure — {} phase(s), \
                         {} step(s), no model decomposition needed → {}\n\n{}",
                        plan.phases.len(),
                        plan.items.len(),
                        run.todo_path,
                        render_overview(&plan.items)
                    );
                    (plan, output)
                }
                None => {
                    let plan = ensure_phased(run.obtain_task_list().await?);
                    let output = format!(
                        "Decomposed the plan into {} phase(s) / {} step(s) → {}\n\n{}",
                        plan.phases.len(),
                        plan.items.len(),
                        run.todo_path,
                        render_overview(&plan.items)
                    );
                    (plan, output)
                }
            };
            run.finish(DECOMPOSE, &output);
            run.write_text(&run.todo_path, &render_todo_plan(&plan))?;
            plan
        }
    };

    // Stage 2, the loop.
    run.start(LOOP, "Coding loop");
    ctx.check_cancelled()?;
    let max_turns = cfg.max_turns.unwrap_or(DEFAULT_MAX_TURNS);
    let mut state = LoopState {
        plan,
        progress: run
            .read_text(&run.progress_path)
            .unwrap_or_else(|| "# Coding progress\n".into()),
        recent_notes: VecDeque::new(),
        run_entries: Vec::new(),
        last_repair_note: HashMap::new(),
        known_command: None,
        saw_command: false,
        iteration: 0,
    };
    ctx.emit_checklist(checklist(&state.plan.items, None));
    let looped = run_loop(run, &mut state, git, max_turns).await;
    if looped.is_err() {
        // What the loop had logged is kept on the step that failed.
        ctx.note_failure_output(cap_output(&state.run_entries.join("\n")));
    }
    looped?;
    let sum = summarize(&state.plan.items);
    let phases = |verify| {
        state
            .plan
            .phases
            .iter()
            .filter(|p| p.verify == verify)
            .count()
    };
    let entries = if state.run_entries.is_empty() {
        String::new()
    } else {
        format!("\n\n---\n\n{}", state.run_entries.join("\n"))
    };
    run.finish(
        LOOP,
        &cap_output(&format!(
            "{} done, {} blocked of {} step(s), in {} iteration(s); \
             phases: {} verified, {} blocked, {} unverified{entries}",
            sum.done,
            sum.blocked,
            sum.total,
            state.iteration,
            phases(PhaseVerify::Passed),
            phases(PhaseVerify::Blocked),
            phases(PhaseVerify::Pending),
        )),
    );

    // Finalize: the report, checked to be on disk, and committed.
    run.start(FINALIZE, "Finalize");
    ctx.check_cancelled()?;
    let refusals = run.boundary_refusals();
    let report_system = finalize_prompt(&run.plan_dir, &run.report_path, &refusals);
    let mut turn = Turn::new(
        "finalize.report",
        report_system.clone(),
        format!("Write the report for this run to {}.", run.report_path),
        finalize_tools(),
    );
    turn.max_iterations = FINALIZE_MAX_ITERATIONS;
    turn.write_root = Some(run.plan_dir.clone());
    turn.expects_file_output = true;
    run.turn(turn).await?;
    run.ensure_file_written(
        &run.report_path,
        &run.plan_dir,
        &report_system,
        finalize_tools(),
        "report",
        false,
        "write.retry",
    )
    .await?;
    run.commit_best_effort("docs: autonomous coding run report", git)
        .await;
    let done = if sum.blocked > 0 {
        format!("Done with blockers ({})", sum.blocked)
    } else {
        "Done".to_string()
    };
    run.finish(FINALIZE, &format!("{done} — {}", run.report_path));

    // Document: the project's own README, last, so it describes what the run
    // left. A failure here does not fail a run that has done its work.
    run.start(DOCUMENT, "Document");
    ctx.check_cancelled()?;
    if cfg.write_readme == Some(false) {
        run.finish(DOCUMENT, "README.md left as it was");
        return Ok(sum);
    }
    let readme_note = match write_readme(run, git).await {
        Ok(()) => "Wrote README.md".to_string(),
        Err(e) if ctx.cancel.is_cancelled() => return Err(e),
        Err(e) => format!("README.md was not written — {e}"),
    };
    run.finish(DOCUMENT, &readme_note);
    Ok(sum)
}

/// The README turn. It writes at the repository root, so it has no write root.
async fn write_readme(run: &Run<'_>, git: GitPolicy) -> Result<(), String> {
    let system = readme_prompt(&run.plan_dir, &run.report_path);
    let mut turn = Turn::new(
        "document.readme",
        system.clone(),
        "Write README.md at the repository root, documenting what this run actually \
         produced. Check the tree and run the commands before you publish them."
            .into(),
        finalize_tools(),
    );
    turn.max_iterations = DOCUMENT_MAX_ITERATIONS;
    turn.expects_file_output = true;
    run.turn(turn).await?;
    run.ensure_file_written(
        "README.md",
        "",
        &system,
        finalize_tools(),
        "README",
        false,
        "document.retry",
    )
    .await?;
    run.commit_best_effort("docs: project README", git).await;
    Ok(())
}

/// The loop: verify a phase whose items are all worked, else build the next
/// phase, else run the next repair, until nothing is left to do.
async fn run_loop(
    run: &Run<'_>,
    state: &mut LoopState,
    git: GitPolicy,
    max_turns: u32,
) -> Result<(), String> {
    let ctx = run.ctx;
    loop {
        ctx.check_cancelled()?;
        let verify_cmd = state.current_command(run)?;

        // Verification comes before the next item: a break is found while
        // the work that caused it is still one phase wide.
        let due = verify_cmd
            .as_deref()
            .and_then(|cmd| phase_needing_verify(&state.plan).map(|p| (cmd, p.clone())));
        if let Some((cmd, phase)) = due {
            ctx.emit_progress(format!(
                "Verifying phase {} — {} (`{cmd}`)",
                phase.id, phase.title
            ));
            let (passed, output) = run.run_check_command(cmd).await;
            ctx.check_cancelled()?;
            let head = format!("## Phase {} — {}", phase.id, phase.title);
            if passed {
                set_phase_verify(&mut state.plan, &phase.id, PhaseVerify::Passed);
                let (committed, note) = run
                    .commit_phase_outcome(&phase.id, &phase.title, true, git)
                    .await?;
                let committed = if committed {
                    " — phase committed"
                } else {
                    ""
                };
                state.record(
                    run,
                    format!("{head}: verification PASSED{committed}{note}\n"),
                    None,
                    false,
                )?;
            } else if phase.repairs >= MAX_PHASE_REPAIR_CYCLES {
                set_phase_verify(&mut state.plan, &phase.id, PhaseVerify::Blocked);
                // The unverified work is committed all the same, and marked.
                let (committed, note) = run
                    .commit_phase_outcome(&phase.id, &phase.title, false, git)
                    .await?;
                let committed = if committed {
                    " (work committed, marked UNVERIFIED)"
                } else {
                    ""
                };
                state.record(
                    run,
                    format!(
                        "{head}: verification still failing after \
                         {MAX_PHASE_REPAIR_CYCLES} repair cycle(s) — phase BLOCKED\
                         {committed}{note}\n\n{}\n",
                        clip_note(&output, 3000)
                    ),
                    None,
                    false,
                )?;
            } else {
                let previous = state.last_repair_note.get(&phase.id).cloned();
                let item =
                    begin_repair_cycle(&mut state.plan, &phase.id, &output, previous.as_deref());
                state.record(
                    run,
                    format!(
                        "{head}: verification FAILED (repair cycle \
                         {}/{MAX_PHASE_REPAIR_CYCLES} → injected {})\n\n{}\n",
                        phase.repairs + 1,
                        item.id,
                        clip_note(&output, NOTE_CHARS)
                    ),
                    None,
                    false,
                )?;
            }
            continue;
        }

        let Some(target) = next_actionable(&state.plan.items).cloned() else {
            return Ok(());
        };
        // Every item is built in its phase's one continuous turn. Only a
        // repair item gets a turn of its own.
        if let Some(phase_id) = target.phase.as_deref().filter(|_| !target.repair) {
            let todo = state
                .plan
                .items
                .iter()
                .filter(|i| i.phase.as_deref() == Some(phase_id) && i.status == TaskStatus::Todo)
                .count();
            state
                .run_phase_context_turn(
                    run,
                    phase_id,
                    verify_cmd.as_deref(),
                    git,
                    phase_turn_budget(max_turns, todo),
                )
                .await?;
            continue;
        }
        // A repair gets one attempt: the repair cycle is the retry.
        let attempt_cap = if target.repair { 1 } else { ITEM_MAX_ATTEMPTS };
        state.iteration += 1;
        let iteration = state.iteration;
        ctx.emit_progress(format!(
            "Iteration {iteration} — {}. {} (attempt {}/{attempt_cap})",
            target.id,
            target.title,
            target.attempts + 1
        ));
        ctx.emit_checklist(checklist(&state.plan.items, Some(&target.id)));

        // The tree as the turn finds it: a failed phase's work is still
        // uncommitted here, so a dirty tree after the turn proves nothing.
        let before = if git.enabled {
            StepBefore {
                head: run.git_head().await?,
                tree: run.staged_tree().await?,
                bookkeeping: vec![run.todo_path.clone(), run.progress_path.clone()],
            }
        } else {
            StepBefore {
                head: None,
                tree: None,
                bookkeeping: Vec::new(),
            }
        };
        let (item_id, reported) = state
            .run_iteration_turn(run, verify_cmd.as_deref(), &target, max_turns)
            .await?;

        let mut outcome = check_assigned_item(&item_id, reported, &target.id);
        if outcome.done {
            let commit = run
                .commit_step_work(&target, state.plan.items.len(), git, &before)
                .await?;
            outcome = apply_step_commit(&outcome.note, commit);
        }
        if outcome.done {
            mark_done(&mut state.plan.items, &target.id);
        } else if record_failure(&mut state.plan.items, &target.id, attempt_cap) {
            outcome.note = format!(
                "BLOCKED after {attempt_cap} failed attempt(s). {}",
                outcome.note
            );
        }
        if let Some(phase_id) = target.phase.as_ref().filter(|_| target.repair) {
            state
                .last_repair_note
                .insert(phase_id.clone(), outcome.note.clone());
        }
        let head = format!(
            "## Iteration {iteration} — {}. {}: {}",
            target.id,
            target.title,
            outcome.status()
        );
        state.record(
            run,
            format!("{head}\n\n{}\n", outcome.note.trim()),
            Some(format!(
                "{head}\n\n{}\n",
                clip_note(&outcome.note, NOTE_CHARS)
            )),
            false,
        )?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outcome(done: bool, note: &str) -> IterationOutcome {
        IterationOutcome {
            done,
            note: note.into(),
        }
    }

    #[test]
    fn a_report_for_the_assigned_item_stands_and_one_for_another_fails() {
        assert_eq!(
            check_assigned_item("03", outcome(true, "ok"), "03"),
            outcome(true, "ok")
        );
        let other = check_assigned_item("05", outcome(true, "did 05"), "03");
        assert!(!other.done);
        assert!(other
            .note
            .contains("\"05\" instead of the assigned item 03"));
        assert!(other.note.contains("Original note: did 05"));
    }

    #[test]
    fn a_done_that_changed_nothing_fails_and_an_odd_commit_is_said() {
        let commit = StepCommit {
            changed: true,
            unsigned: false,
            commit_skipped: false,
        };
        let nothing = apply_step_commit(
            "all good",
            StepCommit {
                changed: false,
                ..commit
            },
        );
        assert!(!nothing.done);
        assert!(nothing.note.starts_with("Claimed done but changed nothing"));
        assert!(nothing.note.ends_with("Original note: all good"));

        assert_eq!(apply_step_commit("n", commit), outcome(true, "n"));
        let unsigned = apply_step_commit(
            "n",
            StepCommit {
                unsigned: true,
                ..commit
            },
        );
        assert!(unsigned.done && unsigned.note.contains("commit made UNSIGNED"));
        let skipped = apply_step_commit(
            "n",
            StepCommit {
                commit_skipped: true,
                ..commit
            },
        );
        assert!(skipped.done && skipped.note.contains("commit SKIPPED"));
    }

    #[test]
    fn a_phase_counts_as_built_by_a_write_or_a_dirty_tree() {
        assert_eq!(
            phase_build_shortfall("Built it.", 1, Some(false), "plan/x/"),
            None
        );
        assert_eq!(
            phase_build_shortfall("Built it.", 0, Some(true), "plan/x/"),
            None
        );
        // Git off: the turn's own writes are the evidence.
        assert_eq!(phase_build_shortfall("Built it.", 2, None, "plan/x/"), None);
        for dirty in [Some(false), None] {
            assert_eq!(
                phase_build_shortfall("Phase complete.", 0, dirty, "plan/x/").as_deref(),
                Some("the turn changed nothing outside plan/x/")
            );
        }
    }

    #[test]
    fn a_turn_that_opens_by_saying_it_did_not_build_is_believed() {
        for note in [
            "NOT IMPLEMENTED — ran out of budget",
            "** Stuck on the linker",
            "Nothing was written this turn",
            "No code written.",
            "Blocked: missing dependency",
        ] {
            assert_eq!(
                phase_build_shortfall(note, 3, Some(true), "plan/x/").as_deref(),
                Some("the turn reported that it did not implement the phase"),
                "{note}"
            );
        }
        // The same words inside a summary of real work do not count.
        assert_eq!(
            phase_build_shortfall(
                "Replaced the `not implemented` macro with code.",
                1,
                Some(true),
                "plan/x/"
            ),
            None
        );
        assert_eq!(
            phase_build_shortfall("Unblocked the parser.", 1, Some(true), "plan/x/"),
            None
        );
    }

    #[test]
    fn a_phase_turns_budget_grows_with_its_items_up_to_twice_one_turns() {
        assert_eq!(phase_turn_budget(200, 1), 60);
        assert_eq!(phase_turn_budget(200, 5), 140);
        assert_eq!(phase_turn_budget(200, 30), 400);
        assert_eq!(phase_turn_budget(50, 10), 100);
    }

    #[test]
    fn a_changed_command_shows_both_sides() {
        assert_eq!(
            format_command_change(Some("npm test"), Some("npm test")),
            None
        );
        assert_eq!(format_command_change(None, None), None);
        assert_eq!(
            format_command_change(Some("npm test"), Some("npm run test")).as_deref(),
            Some("- phase verification: `npm test` → `npm run test`")
        );
        assert_eq!(
            format_command_change(Some("npm test"), None).as_deref(),
            Some("- phase verification: `npm test` → `(none)`")
        );
    }

    #[test]
    fn a_long_output_keeps_its_start_and_says_where_the_rest_is() {
        assert_eq!(cap_output("short"), "short");
        let capped = cap_output(&format!("summary line\n{}", "x".repeat(40_000)));
        assert!(capped.starts_with("summary line\n"));
        assert!(capped.chars().count() < 31_000);
        assert!(capped.contains("the full log lives in PROGRESS-coding.md"));
    }
}
