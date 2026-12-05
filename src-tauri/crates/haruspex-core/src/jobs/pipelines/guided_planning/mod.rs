//! `guided_planning`: an interview, a project overview, a phased plan and its
//! review, ported from `src/lib/agent/jobs/types/guided-planning/pipeline.ts`.
//!
//! NOT at parity yet (#1541), so the desktop window still runs this job type.
//! What is here matches the TypeScript stage for stage:
//! 1. Overview: the model interviews the user through `ask_user_question`, one
//!    question a call, and writes `overview.md`. The runner checks the file is
//!    on disk, has a verification command that names no file that is missing,
//!    and asks the user to approve it or say what to change.
//! 2. Outline: a turn that must end in `submit_plan_outline`. The runner
//!    numbers the phases, checks a new test suite is not built late, and asks
//!    for approval.
//! 3. Planning: one turn a phase file, each checked for a lost start or end.
//! 4. Verification: `full`, `lite` or `skip` (see [`verify`]).
//! 5. Approval, when a person is there, and the hand-off line.
//!
//! A planning skill's questions go into the interview, and its plan
//! requirements into the outline and the review ([`skill`]). Run mode
//! "Unattended plan + code" ends by starting a coding job on the finished
//! plan, with the review's open findings for its preflight.
//!
//! What is not here fails the run before it starts, with the reason: the 3D
//! model list, and the asset spec a chain with art would write. The "Edit
//! here" answer is not offered, since only the window has the editor.
//! `fs_read_pdf` and `recall_result` are not offered, since core has neither.

pub mod checks;
pub mod config;
pub mod prompts;
pub mod skill;
pub mod verify;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::Instant;

use async_trait::async_trait;
use regex::Regex;
use serde_json::Value;

use crate::agent::AgentTurnResult;
use crate::db::{JobInput, JobWithSteps, StepStats};
use crate::jobs::chain_model::stage_model;
use crate::jobs::pipelines::{
    add_step_stats, step_stats_from_turn, PipelineContext, PipelineOutcome, TurnSpec, TurnTools,
    CANCELLED,
};
use crate::tools::UserQuestionRequest;

use checks::{
    extract_decision_command, normalize_outline, phase_file_problem, render_outline,
    render_outline_for_review, source_paths_in, test_suite_ordering_problem, verification_summary,
    Phase, MAX_COMMAND_REPAIR_ATTEMPTS, MAX_WRITE_ATTEMPTS, VERIFICATION_COMMAND_HEADING,
};
use config::{Config, RunMode, Verification};
use prompts::SUBMIT_PLAN_OUTLINE_TOOL;

/// The stages, in order. A run's step rows are these.
const STAGE_TITLES: [&str; 8] = [
    "Overview",
    "Outline",
    "Planning",
    "Verification",
    "Assets",
    "3D models",
    "Approval",
    "Handoff",
];
const OVERVIEW: i64 = 0;
const OUTLINE: i64 = 1;
const PLANNING: i64 = 2;
const VERIFY: i64 = 3;
const ASSETS: i64 = 4;
const MODELS: i64 = 5;
const APPROVAL: i64 = 6;
const HANDOFF: i64 = 7;

const APPROVE: &str = "Approve";
const REREAD: &str = "I edited it myself — re-read";
const RECHECK: &str = "I edited it myself — re-check";

/// The error of a run that nobody can answer.
pub const NOBODY_TO_ASK: &str = "Guided planning asks questions as it goes, and nobody can \
                                 answer this run. Start it from the Haruspex window.";
const NO_WORKDIR: &str = "Guided planning needs a working folder to write the plan into.";

const READ_TOOLS: [&str; 4] = ["fs_read_text", "fs_list_dir", "code_grep", "code_glob"];
const WEB_TOOLS: [&str; 2] = ["web_search", "research_url"];
const ASK_TOOL: &str = "ask_user_question";

/// Which tools a turn is offered.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Toolset {
    /// Read the project and write the plan; ask the user when `may_ask`.
    Planning { may_ask: bool },
    /// Read and ask; the outline is submitted, not written.
    Outline,
    /// Read only. The reviewer is never given the web, or a way to write.
    Verifier,
}

fn toolset(kind: Toolset, web_research: bool) -> Vec<&'static str> {
    let mut tools = READ_TOOLS.to_vec();
    let may_ask = match kind {
        Toolset::Verifier => return tools,
        Toolset::Outline => true,
        Toolset::Planning { may_ask } => {
            tools.extend(["fs_write_text", "fs_edit_text"]);
            may_ask
        }
    };
    if may_ask {
        tools.push(ASK_TOOL);
    }
    if web_research {
        tools.extend(WEB_TOOLS);
    }
    tools
}

/// The step rows a run starts with: every stage, or the first alone for an
/// overview-only job.
pub fn plan_step_prompts(job: &JobWithSteps) -> Vec<String> {
    let raw = job
        .type_config
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or(Value::Null);
    let count = if Config::parse(&raw).overview_only {
        1
    } else {
        STAGE_TITLES.len()
    };
    STAGE_TITLES[..count]
        .iter()
        .map(|t| t.to_string())
        .collect()
}

/// Why this runner cannot run a job with these settings, or `None`.
fn unsupported(cfg: &Config) -> Option<String> {
    const WINDOW: &str = "Run the job from the Haruspex window.";
    if cfg.overview_only {
        return None;
    }
    if cfg.run_mode == RunMode::UnattendedChain && cfg.generate_assets {
        return Some(format!(
            "This runner cannot yet write the asset spec that run mode \"{}\" generates art from. {WINDOW}",
            cfg.run_mode.label()
        ));
    }
    if cfg.generate_models {
        return Some(format!(
            "This runner cannot yet list the 3D models a plan needs. {WINDOW}"
        ));
    }
    None
}

fn is_phase_file(path: &str) -> bool {
    static PHASE_FILE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(^|/)phase-\d+[^/]*\.md$").expect("a valid pattern"));
    PHASE_FILE.is_match(path.trim())
}

/// The arguments of every call of `tool` in a turn, in order.
fn calls_of(res: &AgentTurnResult, tool: &str) -> Vec<Value> {
    res.messages
        .iter()
        .filter_map(|m| m.tool_calls.as_ref())
        .flatten()
        .filter(|tc| tc.function.name == tool)
        .filter_map(|tc| serde_json::from_str(&tc.function.arguments).ok())
        .collect()
}

/// The phase files a turn wrote or edited, as the model named them.
fn phase_files_written(res: &AgentTurnResult) -> Vec<String> {
    let mut written: Vec<String> = Vec::new();
    for message in &res.messages {
        for call in message.tool_calls.iter().flatten() {
            if !matches!(
                call.function.name.as_str(),
                "fs_write_text" | "fs_edit_text"
            ) {
                continue;
            }
            let args: Value = serde_json::from_str(&call.function.arguments).unwrap_or_default();
            let Some(path) = args.get("path").and_then(Value::as_str).map(str::trim) else {
                continue;
            };
            if is_phase_file(path) && !written.iter().any(|w| w == path) {
                written.push(path.to_string());
            }
        }
    }
    written
}

/// How the user answered a checkpoint.
enum Answer {
    Approve,
    /// They changed the files themselves; read them again and ask again.
    Reread,
    /// What they want changed.
    Change(String),
}

/// One run: its settings, where it writes, and what each stage has said.
struct Planner<'a> {
    ctx: &'a PipelineContext,
    cfg: Config,
    workdir: PathBuf,
    out_dir: String,
    overview_path: String,
    /// Each stage's turn answers, for its step's output.
    notes: Mutex<HashMap<i64, Vec<String>>>,
    stats: Mutex<HashMap<i64, StepStats>>,
    turns: AtomicU32,
    /// The planning skill the user picked, read once when the run starts.
    skill: Option<skill::PlanningSkill>,
    /// What the review found, for the hand-off: `None` when no review ran,
    /// which is a different thing from one that came back clean.
    review: Mutex<Option<Vec<String>>>,
}

pub async fn run(ctx: &PipelineContext) -> Result<PipelineOutcome, String> {
    let cfg = Config::parse(&ctx.type_config());
    let workdir = ctx.workdir.clone().ok_or(NO_WORKDIR)?;
    if let Some(reason) = unsupported(&cfg) {
        return Err(reason);
    }
    // The interview and two approvals need a person, whatever the run mode.
    if !ctx.interaction.can_ask() {
        return Err(NOBODY_TO_ASK.into());
    }
    // Read once, so editing the skill mid-run changes nothing a later stage sees.
    let skill = match &cfg.planning_skill {
        Some(name) => Some(skill::load(
            &ctx.core.data_dir,
            &workdir,
            &ctx.core.db,
            name,
        )?),
        None => None,
    };
    let out_dir = cfg.output_dir(&ctx.job.name);
    let planner = Planner {
        ctx,
        overview_path: format!("{out_dir}overview.md"),
        out_dir,
        cfg,
        workdir,
        notes: Mutex::default(),
        stats: Mutex::default(),
        turns: AtomicU32::new(0),
        skill,
        review: Mutex::default(),
    };
    planner.run().await?;
    // The plan is the files; the run stores no result, as in the window.
    Ok(PipelineOutcome::none())
}

impl Planner<'_> {
    fn start(&self, stage: i64) {
        self.ctx.start_step(stage, STAGE_TITLES[stage as usize]);
        self.ctx.emit_progress(STAGE_TITLES[stage as usize]);
    }

    /// Close `stage` with `summary`, and under it what its turns answered.
    fn finish(&self, stage: i64, summary: &str) {
        let notes = self.notes.lock().ok().and_then(|mut n| n.remove(&stage));
        let output = match notes {
            Some(notes) if !notes.is_empty() => {
                format!("{summary}\n\n---\n\n{}", notes.join("\n\n---\n\n"))
            }
            _ => summary.to_string(),
        };
        let stats = self.stats.lock().ok().and_then(|mut s| s.remove(&stage));
        self.ctx.finish_step(stage, &output, stats.as_ref());
    }

    fn record(&self, stage: i64, res: &AgentTurnResult, elapsed_ms: i64) {
        let note = res.final_answer.trim();
        if !note.is_empty() {
            if let Ok(mut notes) = self.notes.lock() {
                notes.entry(stage).or_default().push(note.to_string());
            }
        }
        let spent = step_stats_from_turn(res, elapsed_ms);
        if let Ok(mut stats) = self.stats.lock() {
            let total = match stats.get(&stage) {
                Some(so_far) => add_step_stats(so_far, &spent),
                None => spent,
            };
            stats.insert(stage, total);
        }
    }

    fn path(&self, rel: &str) -> Option<PathBuf> {
        crate::tools::native::fs::resolve_path(rel.trim(), Some(&self.workdir)).ok()
    }

    fn exists(&self, rel: &str) -> bool {
        self.path(rel).is_some_and(|p| p.exists())
    }

    fn read(&self, rel: &str) -> Option<String> {
        std::fs::read_to_string(self.path(rel)?).ok()
    }

    fn interview_iterations(&self) -> u32 {
        if self.cfg.web_research {
            60
        } else {
            40
        }
    }

    /// One model turn of `stage`, offered `tools`.
    async fn turn_with(
        &self,
        stage: i64,
        kind: &str,
        user: String,
        system: String,
        max_iterations: u32,
        tools: Toolset,
    ) -> Result<AgentTurnResult, String> {
        self.ctx.check_cancelled()?;
        let names = toolset(tools, self.cfg.web_research);
        let tag = format!("{kind}-{}", self.turns.fetch_add(1, Ordering::SeqCst));
        let mut spec = TurnSpec::new(&tag, system, user);
        spec.max_iterations = max_iterations;
        spec.tools = TurnTools::Only(&names);
        if tools == Toolset::Outline {
            spec.extra_tools = vec![prompts::submit_plan_outline_tool()];
            spec.force_final_tool = Some(SUBMIT_PLAN_OUTLINE_TOOL.into());
        }
        let started = Instant::now();
        let res = self.ctx.run(spec).await;
        // A turn the user stopped is a cancelled run, whatever the turn said.
        self.ctx.check_cancelled()?;
        let res = res?;
        self.record(stage, &res, started.elapsed().as_millis() as i64);
        Ok(res)
    }

    /// A turn with the planning tools. `may_ask` is whether it can ask the user.
    async fn turn(
        &self,
        stage: i64,
        kind: &str,
        user: String,
        system: String,
        max_iterations: u32,
        may_ask: bool,
    ) -> Result<AgentTurnResult, String> {
        self.turn_with(
            stage,
            kind,
            user,
            system,
            max_iterations,
            Toolset::Planning { may_ask },
        )
        .await
    }

    /// Ask the user to approve something or say what to change.
    async fn checkpoint(
        &self,
        question: String,
        body: Option<String>,
        options: &[&str],
    ) -> Result<Answer, String> {
        self.ctx.check_cancelled()?;
        // The request has no field for what is under review, so it rides in
        // the question.
        let question = match body.as_deref().map(str::trim) {
            Some(body) if !body.is_empty() => format!("{question}\n\n{body}"),
            _ => question,
        };
        let asked = self
            .ctx
            .interaction
            .ask_user(
                UserQuestionRequest {
                    session_id: format!("job-{}-run-{}", self.ctx.job.id, self.ctx.run_id),
                    question,
                    options: options.iter().map(|o| o.to_string()).collect(),
                    multi_select: false,
                },
                self.ctx.cancel.clone(),
            )
            .await;
        self.ctx.check_cancelled()?;
        let answer = asked.map_err(|e| {
            let lower = e.to_ascii_lowercase();
            if lower.contains("abort") || lower.contains("cancel") {
                // Dismissing the question stops the run, as it stops a turn.
                self.ctx.cancel.cancel();
                CANCELLED.to_string()
            } else {
                format!("The run stopped because a question could not be asked: {e}")
            }
        })?;
        Ok(match answer.trim() {
            APPROVE => Answer::Approve,
            REREAD | RECHECK | "" => Answer::Reread,
            change => Answer::Change(change.to_string()),
        })
    }

    /// Hold the model to a file it was told to write: while `check` reports a
    /// problem, run a turn that says so, up to the attempt limit.
    async fn ensure_written(
        &self,
        check: impl Fn() -> Option<String>,
        stage: i64,
        kind: &str,
        retry_message: impl Fn(&str) -> String,
        retry_prompt: &str,
        failure: impl Fn(&str) -> String,
    ) -> Result<(), String> {
        self.ctx.check_cancelled()?;
        let mut problem = check();
        for _ in 0..MAX_WRITE_ATTEMPTS {
            let Some(found) = &problem else { break };
            self.turn(
                stage,
                kind,
                retry_message(found),
                retry_prompt.to_string(),
                15,
                true,
            )
            .await?;
            problem = check();
        }
        match problem {
            Some(found) => Err(failure(&found)),
            None => Ok(()),
        }
    }

    fn missing(&self, rel: &str) -> Option<String> {
        (!self.exists(rel)).then(|| format!("{rel} is not on disk"))
    }

    fn phase_file_check(&self, rel: &str) -> Option<String> {
        if !self.exists(rel) {
            return self.missing(rel);
        }
        phase_file_problem(rel, &self.read(rel)?)
    }

    fn verification_command(&self) -> Option<String> {
        extract_decision_command(
            &self.read(&self.overview_path)?,
            VERIFICATION_COMMAND_HEADING,
        )
    }

    /// The overview's command names a file that is not on disk. The layout is
    /// not decided until the outline, so the coding run would execute a guess.
    fn verification_command_problem(&self) -> Option<String> {
        let command = self.verification_command()?;
        let rel = source_paths_in(&command)
            .into_iter()
            .find(|rel| !self.exists(rel))?;
        Some(format!(
            "the \"## {VERIFICATION_COMMAND_HEADING}\" section runs `{}`, which names `{rel}` — \
             a file that does not exist. The file layout is not decided until the next stage, \
             so that path is a guess",
            command.trim()
        ))
    }

    /// Have the model replace such a command. Running out of tries is not a
    /// failure: the coding run's own preflight checks the command again.
    async fn repair_verification_command(&self) -> Result<(), String> {
        for _ in 0..MAX_COMMAND_REPAIR_ATTEMPTS {
            self.ctx.check_cancelled()?;
            let Some(problem) = self.verification_command_problem() else {
                return Ok(());
            };
            self.turn(
                OVERVIEW,
                "repair.command",
                format!(
                    "The overview needs one fix: {problem}. Do NOT ask any questions and do NOT \
                     change anything else. Replace ONLY the command in that section with a \
                     whole-project one that names no specific file — for example \
                     `python3 -m compileall -q .`, `python3 -m pytest -q`, `npm test`, or \
                     `cargo check` — keeping it read-only, fast and phase-agnostic, and keeping \
                     the section's single fenced code block. Then write the overview back."
                ),
                prompts::overview_revise(&self.out_dir, &self.overview_path, self.cfg.web_research),
                15,
                self.cfg.run_mode == RunMode::Attended,
            )
            .await?;
        }
        Ok(())
    }

    async fn overview(&self) -> Result<(), String> {
        let cfg = &self.cfg;
        let path = &self.overview_path;
        let prompt = prompts::overview_stage(
            &self.out_dir,
            path,
            cfg.web_research,
            cfg.overview_only,
            self.skill.as_ref(),
        );
        let brief = cfg
            .initial_description
            .as_deref()
            .map(str::trim)
            .filter(|d| !d.is_empty())
            .unwrap_or("Plan this project.");
        self.turn(
            OVERVIEW,
            "overview.interview",
            brief.to_string(),
            prompt.clone(),
            self.interview_iterations(),
            true,
        )
        .await?;
        self.ensure_written(
            || self.missing(path),
            OVERVIEW,
            "overview.retry",
            |_| {
                format!(
                    "I don't see {path} on disk yet — you may have described writing the \
                     overview without actually calling the fs_write_text tool. Do NOT ask any \
                     more questions; call fs_write_text now to write the overview to {path}, \
                     then stop."
                )
            },
            &prompt,
            |_| {
                format!(
                    "The overview was never written to {path} after {MAX_WRITE_ATTEMPTS} \
                     attempts. The selected model may be too small to follow the write step \
                     reliably — try a larger model."
                )
            },
        )
        .await?;
        self.repair_verification_command().await?;

        loop {
            let next = if cfg.overview_only {
                "finish"
            } else {
                "continue"
            };
            let answer = self
                .checkpoint(
                    format!(
                        "I wrote the project overview to {path}. Review it, then approve to \
                         {next} — or type what you'd like changed and I'll revise it."
                    ),
                    self.read(path),
                    &[APPROVE, REREAD],
                )
                .await?;
            match answer {
                Answer::Approve => break,
                Answer::Reread => {}
                Answer::Change(text) => {
                    self.turn(
                        OVERVIEW,
                        "overview.revise",
                        format!("Please revise the overview. The user asked for: {text}"),
                        prompts::overview_revise(&self.out_dir, path, cfg.web_research),
                        20,
                        true,
                    )
                    .await?;
                }
            }
        }
        let skill = self
            .skill
            .as_ref()
            .map(|s| format!(" · planning skill: {}", s.name))
            .unwrap_or_default();
        self.finish(OVERVIEW, &format!("Overview approved → {path}{skill}"));
        Ok(())
    }

    /// Run outline turns until one submits phases.
    async fn obtain_outline(&self, user: String, system: String) -> Result<Vec<Phase>, String> {
        let mut user = user;
        let mut system = system;
        for _ in 0..MAX_WRITE_ATTEMPTS {
            let res = self
                .turn_with(
                    OUTLINE,
                    "outline.interview",
                    user,
                    system,
                    self.interview_iterations(),
                    Toolset::Outline,
                )
                .await?;
            let submitted = calls_of(&res, SUBMIT_PLAN_OUTLINE_TOOL)
                .into_iter()
                .rev()
                .find_map(|args| args.get("phases").and_then(Value::as_array).cloned())
                .unwrap_or_default();
            let phases = normalize_outline(&submitted, &self.out_dir);
            if !phases.is_empty() {
                return Ok(phases);
            }
            user = "You did not call submit_plan_outline, so no phases were recorded. Call it \
                    now with the COMPLETE dependency-ordered phase list for the whole project."
                .into();
            system = prompts::outline_revise(
                &self.overview_path,
                self.cfg.web_research,
                self.skill.as_ref(),
            );
        }
        Err(format!(
            "The model never produced a plan outline (no submit_plan_outline call) after \
             {MAX_WRITE_ATTEMPTS} attempts. The selected model may be too small for guided \
             planning — try a larger model."
        ))
    }

    /// The outline builds the test suite its own verification command runs
    /// in a late phase. A project that already has tests is left alone.
    fn outline_ordering_problem(&self, phases: &[Phase]) -> Option<String> {
        let command = self.verification_command();
        let problem = test_suite_ordering_problem(command.as_deref(), phases)?;
        let has_tests = ["tests", "test", "spec", "__tests__"]
            .iter()
            .any(|dir| self.exists(dir));
        (!has_tests).then_some(problem)
    }

    async fn repair_outline_ordering(&self, phases: Vec<Phase>) -> Result<Vec<Phase>, String> {
        let mut current = phases;
        for _ in 0..MAX_COMMAND_REPAIR_ATTEMPTS {
            self.ctx.check_cancelled()?;
            let Some(problem) = self.outline_ordering_problem(&current) else {
                break;
            };
            current = self
                .obtain_outline(
                    format!(
                        "The outline needs one fix: {problem}. Resubmit the COMPLETE phase list \
                         with the first tests created in phase 01, alongside the first product \
                         code, and extended by the phases that follow — not gathered into one \
                         testing phase at the end. Keep strict dependency order and full \
                         end-to-end coverage."
                    ),
                    prompts::outline_revise(
                        &self.overview_path,
                        self.cfg.web_research,
                        self.skill.as_ref(),
                    ),
                )
                .await?;
        }
        Ok(current)
    }

    async fn outline(&self) -> Result<Vec<Phase>, String> {
        let web = self.cfg.web_research;
        let first = self
            .obtain_outline(
                format!(
                    "The overview at {} is approved. Now design the phased plan OUTLINE.",
                    self.overview_path
                ),
                prompts::outline_stage(
                    &self.out_dir,
                    &self.overview_path,
                    web,
                    self.skill.as_ref(),
                ),
            )
            .await?;
        let mut outline = self.repair_outline_ordering(first).await?;
        loop {
            let answer = self
                .checkpoint(
                    format!(
                        "Here's the plan outline — {} phase(s), in dependency order. Approve \
                         it, or type what you'd like changed.",
                        outline.len()
                    ),
                    Some(render_outline_for_review(&outline)),
                    &[APPROVE],
                )
                .await?;
            match answer {
                Answer::Approve => break,
                Answer::Reread => {}
                Answer::Change(text) => {
                    outline = self
                        .obtain_outline(
                            format!("Please revise the outline. The user asked for: {text}"),
                            prompts::outline_revise(&self.overview_path, web, self.skill.as_ref()),
                        )
                        .await?;
                }
            }
        }
        self.finish(
            OUTLINE,
            &format!("Outline approved — {} phase(s)", outline.len()),
        );
        Ok(outline)
    }

    fn phase_write_prompt(&self) -> Result<String, String> {
        let overview = self
            .read(&self.overview_path)
            .ok_or_else(|| format!("{} could not be read.", self.overview_path))?;
        Ok(prompts::phase_write(
            &self.out_dir,
            &self.overview_path,
            self.cfg.web_research,
            &overview,
            self.cfg.use_git,
        ))
    }

    async fn planning(&self, outline: &[Phase]) -> Result<(), String> {
        let outline_text = render_outline(outline);
        let prompt = self.phase_write_prompt()?;
        for phase in outline {
            let (nn, rel) = (&phase.nn, &phase.rel_path);
            self.ctx
                .emit_progress(format!("Writing phase {nn} — {}", phase.title));
            let mut message = format!(
                "Full plan outline (for context — you are writing only ONE of these):\n\
                 {outline_text}\n\n\
                 Now write ONLY Phase {nn} — {} to `{rel}`. ",
                phase.title
            );
            if !phase.depends_on.is_empty() {
                message.push_str(&format!(
                    "It depends on phase {}. ",
                    phase.depends_on.join(", ")
                ));
            }
            if !phase.summary.is_empty() {
                message.push_str(&format!("Scope: {}", phase.summary));
            }
            self.turn(
                PLANNING,
                "planning.write",
                message,
                prompt.clone(),
                30,
                self.cfg.run_mode == RunMode::Attended,
            )
            .await?;
            self.ensure_written(
                || self.phase_file_check(rel),
                PLANNING,
                "planning.retry",
                |problem| {
                    format!(
                        "Phase {nn} is not correctly written: {problem}. Do NOT ask questions. \
                         Write the COMPLETE file to {rel} now with fs_write_text — the whole \
                         document from its \"# Phase {nn} — <title>\" heading through every \
                         required section, not a fragment or a continuation. Then stop."
                    )
                },
                &prompt,
                |problem| {
                    format!(
                        "Phase {nn} ({rel}) was still not written correctly after \
                         {MAX_WRITE_ATTEMPTS} attempts — {problem}. The selected model may be \
                         too small to follow the write step reliably — try a larger model."
                    )
                },
            )
            .await?;
        }
        self.finish(
            PLANNING,
            &format!("Wrote {} phase file(s) to {}", outline.len(), self.out_dir),
        );
        Ok(())
    }

    /// One independent review of the plan; its verdict.
    async fn verify_turn(&self, stage: i64) -> Result<String, String> {
        let overview = self.read(&self.overview_path).unwrap_or_default();
        let res = self
            .turn_with(
                stage,
                "verify.review",
                format!(
                    "Review the phase files in {} against {}.",
                    self.out_dir, self.overview_path
                ),
                prompts::verifier(
                    &self.out_dir,
                    &self.overview_path,
                    &overview,
                    self.skill
                        .as_ref()
                        .and_then(|s| skill::plan_requirements(&s.body))
                        .as_deref(),
                ),
                25,
                Toolset::Verifier,
            )
            .await?;
        Ok(res.final_answer)
    }

    /// One revision for a verdict; the phase files it touched, each held to
    /// the same gate a fresh phase file passes.
    async fn revise_turn(&self, stage: i64, verdict: &str) -> Result<Vec<String>, String> {
        let res = self
            .turn(
                stage,
                "verify.revise",
                format!(
                    "A reviewer found problems with the phase files. Fix every one, keeping \
                     strict dependency order:\n\n{verdict}"
                ),
                prompts::plan_revise(&self.out_dir, self.cfg.web_research),
                35,
                true,
            )
            .await?;
        let revised = phase_files_written(&res);
        if revised.is_empty() {
            return Ok(revised);
        }
        let prompt = self.phase_write_prompt()?;
        for rel in &revised {
            self.ensure_written(
                || self.phase_file_check(rel),
                stage,
                "verify.retry",
                |problem| {
                    format!(
                        "{rel} is not correctly written after your revision: {problem}. Do NOT \
                         ask questions. Write the COMPLETE file to {rel} now with fs_write_text \
                         — the whole document from its \"# Phase NN — <title>\" heading through \
                         every required section, not a fragment. Then stop."
                    )
                },
                &prompt,
                |problem| {
                    format!(
                        "{rel} was left malformed by a verification revision and could not be \
                         repaired after {MAX_WRITE_ATTEMPTS} attempts — {problem}."
                    )
                },
            )
            .await?;
        }
        Ok(revised)
    }

    /// `Err` only for a cancelled run: a review that broke fails its own step
    /// and the run goes on with an unverified plan.
    async fn verification(&self) -> Result<(), String> {
        if self.cfg.verification == Verification::Skip {
            self.finish(VERIFY, "Skipped — verification is off for this job");
            return Ok(());
        }
        let lite = self.cfg.verification == Verification::Lite;
        let mut review = Review {
            planner: self,
            stage: VERIFY,
        };
        match verify::verify_plan(lite, &mut review).await {
            Ok(outcome) => {
                let summary = verification_summary(lite, &outcome);
                if let Ok(mut review) = self.review.lock() {
                    *review = Some(summary.findings);
                }
                self.finish(VERIFY, &summary.message);
                Ok(())
            }
            Err(e) => {
                self.ctx.check_cancelled()?;
                self.ctx.close_step(VERIFY, "failed", None, Some(&e), None);
                Ok(())
            }
        }
    }

    fn phase_files(&self) -> Vec<String> {
        let Some(dir) = self.path(&self.out_dir) else {
            return Vec::new();
        };
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|name| is_phase_file(name))
            .collect();
        names.sort();
        names
    }

    async fn approval(&self) -> Result<(), String> {
        if self.cfg.run_mode != RunMode::Attended {
            self.finish(
                APPROVAL,
                &format!(
                    "Approved automatically — run mode is \"{}\"",
                    self.cfg.run_mode.label()
                ),
            );
            return Ok(());
        }
        loop {
            let files = self.phase_files();
            let listing = files
                .iter()
                .map(|name| format!("- `{name}`"))
                .collect::<Vec<_>>()
                .join("\n");
            let answer = self
                .checkpoint(
                    format!(
                        "I wrote the phased implementation plan to {} (phase-NN-*.md), ordered \
                         by dependency and checked for unresolved decisions. Review it, then \
                         approve — or type what you'd like changed.",
                        self.out_dir
                    ),
                    Some(listing),
                    &[APPROVE, RECHECK],
                )
                .await?;
            match answer {
                Answer::Approve => break,
                Answer::Reread => {}
                Answer::Change(text) => {
                    self.turn(
                        APPROVAL,
                        "approval.revise",
                        format!("Please revise the phased plan. The user asked for: {text}"),
                        prompts::plan_revise(&self.out_dir, self.cfg.web_research),
                        30,
                        true,
                    )
                    .await?;
                    // A change the user asked for is reviewed once more.
                    let verdict = self.verify_turn(APPROVAL).await?;
                    if !checks::is_plan_clean(&verdict) {
                        self.revise_turn(APPROVAL, &verdict).await?;
                    }
                }
            }
        }
        self.finish(APPROVAL, &format!("Plan approved → {}", self.out_dir));
        Ok(())
    }

    async fn run(&self) -> Result<(), String> {
        self.start(OVERVIEW);
        self.overview().await?;
        if self.cfg.overview_only {
            return Ok(());
        }

        self.start(OUTLINE);
        let outline = self.outline().await?;

        self.start(PLANNING);
        self.planning(&outline).await?;

        self.start(VERIFY);
        self.verification().await?;

        // Only a chain runs an asset job, and this runner refuses a chain.
        self.start(ASSETS);
        self.finish(
            ASSETS,
            &if self.cfg.generate_assets {
                format!(
                    "Skipped — run mode is \"{}\", so nothing would run it",
                    self.cfg.run_mode.label()
                )
            } else {
                "Skipped — asset generation is off for this job".to_string()
            },
        );

        self.start(MODELS);
        self.finish(MODELS, "Skipped — 3D models are off for this job");

        self.start(APPROVAL);
        self.approval().await?;

        self.start(HANDOFF);
        let line = self.handoff();
        self.finish(HANDOFF, &line);
        Ok(())
    }

    /// Create and start the coding run, or say why not: the line the hand-off
    /// step finishes with. Never fails: a run that has made a good plan is
    /// not recorded as failed over a hand-off it could not complete.
    fn handoff(&self) -> String {
        if self.cfg.run_mode != RunMode::UnattendedChain {
            return format!("Skipped — run mode is \"{}\"", self.cfg.run_mode.label());
        }
        // "Reviewed and imperfect" and "nothing has looked at this" are
        // different states, and only the second is unsafe.
        let Some(open_findings) = self.review.lock().ok().and_then(|r| r.clone()) else {
            return "Not started — verification did not run, so nothing has checked this plan"
                .into();
        };
        let job = &self.ctx.job;
        let model = stage_model(job, self.cfg.chain_coding.as_ref());
        // Handed over rather than gated on: verification cannot certify a
        // plan clean, so the coding run is told what the review found and
        // settles each in its preflight.
        let mut config = serde_json::json!({
            "plan_dir": self.out_dir,
            "use_git": self.cfg.use_git,
            "web_research": self.cfg.web_research,
            "open_findings": open_findings,
        });
        if let Some(turns) = self.cfg.coding_max_turns {
            config["max_turns"] = serde_json::json!(turns);
        }
        let mut input = JobInput {
            name: format!("{} — coding", job.name),
            description: Some(format!(
                "Started automatically by guided-planning run {} from the plan in {}.",
                self.ctx.run_id, self.out_dir
            )),
            working_dir: job.working_dir.clone(),
            auto_approve_tools: true,
            job_type: "autonomous_coding".into(),
            schedule_kind: "manual".into(),
            schedule_config: None,
            next_due_at: None,
            type_config: Some(config.to_string()),
            model_remote_base_url: None,
            model_remote_api_key: None,
            model_remote_api_key_id: None,
            model_remote_model_id: None,
            model_remote_context_size: None,
            model_remote_vision_supported: None,
            model_advanced: None,
            parent_job_id: Some(job.id),
            parent_run_id: Some(self.ctx.run_id),
        };
        model.apply(&mut input);
        let job_id = match self.ctx.core.db.create_job(&input) {
            Ok(id) => id,
            Err(e) => {
                log::warn!("guided_planning: the coding job wasn't created: {e}");
                return "Could not create the coding job — nothing was started".into();
            }
        };
        let carried = if open_findings.is_empty() {
            " The last review found nothing outstanding.".to_string()
        } else {
            format!(
                " Carried {} unresolved finding(s) over for its preflight to settle.",
                open_findings.len()
            )
        };
        match self.ctx.start_chained_run(job_id) {
            Ok(run_id) => format!(
                "Started coding job {job_id} (run {run_id}) on the plan in {}, on {}.{carried}",
                self.out_dir,
                model.describe()
            ),
            Err(e) => {
                log::warn!("guided_planning: the coding run didn't start: {e}");
                format!(
                    "Created coding job {job_id} on {}, but it could not be started — \
                     autonomous coding may be unavailable on this platform.{carried}",
                    model.describe()
                )
            }
        }
    }
}

/// The verification stage's reviews and revisions, for [`verify::verify_plan`].
struct Review<'a, 'b> {
    planner: &'a Planner<'b>,
    stage: i64,
}

#[async_trait]
impl verify::VerifyIo for Review<'_, '_> {
    async fn verify(&mut self) -> Result<String, String> {
        self.planner.verify_turn(self.stage).await
    }

    async fn revise(&mut self, verdict: &str) -> Result<Vec<String>, String> {
        self.planner.revise_turn(self.stage, verdict).await
    }

    fn check_cancelled(&self) -> Result<(), String> {
        self.planner.ctx.check_cancelled()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn planning_turns_can_write_and_edit_the_plan_and_nothing_else() {
        let tools = toolset(Toolset::Planning { may_ask: true }, false);
        assert!(tools.contains(&"fs_write_text") && tools.contains(&"fs_edit_text"));
        assert!(tools.contains(&ASK_TOOL));
        for tool in &tools {
            assert!(!tool.starts_with("exec") && !tool.starts_with("sandbox"));
            assert!(!tool.starts_with("email") && !tool.starts_with("web"));
        }
        assert!(!toolset(Toolset::Planning { may_ask: false }, false).contains(&ASK_TOOL));
    }

    #[test]
    fn web_tools_reach_the_interview_and_write_turns_and_never_the_reviewer() {
        for kind in [Toolset::Planning { may_ask: true }, Toolset::Outline] {
            let on = toolset(kind, true);
            assert!(on.contains(&"web_search") && on.contains(&"research_url"));
            assert!(!toolset(kind, false).contains(&"web_search"));
        }
        assert_eq!(toolset(Toolset::Verifier, true), READ_TOOLS);
        assert!(!toolset(Toolset::Outline, true).contains(&"fs_write_text"));
    }

    #[test]
    fn options_this_runner_lacks_are_refused_by_name() {
        let refusal = |cfg: Value| unsupported(&Config::parse(&cfg));
        assert_eq!(refusal(Value::Null), None);
        assert_eq!(refusal(json!({ "run_mode": "unattended_plan" })), None);
        // Assets are only generated by a chain, so the flag alone changes nothing.
        assert_eq!(refusal(json!({ "generate_assets": true })), None);
        // A chain into coding, and a planning skill, run here now.
        assert_eq!(refusal(json!({ "run_mode": "unattended_chain" })), None);
        assert_eq!(refusal(json!({ "planning_skill": "game" })), None);
        let art =
            refusal(json!({ "run_mode": "unattended_chain", "generate_assets": true })).unwrap();
        assert!(
            art.contains("asset spec") && art.contains("\"Unattended plan + code\""),
            "{art}"
        );
        let models = refusal(json!({ "generate_models": true })).unwrap();
        assert!(models.contains("3D models"), "{models}");
        // An overview-only run stops before either of the other two matters.
        assert_eq!(
            refusal(json!({
                "overview_only": true, "generate_models": true, "run_mode": "unattended_chain"
            })),
            None
        );
    }

    #[test]
    fn phase_files_are_told_from_the_overview_by_name() {
        assert!(is_phase_file("plan/app/phase-01-core.md"));
        assert!(is_phase_file(" phase-12.md "));
        assert!(!is_phase_file("plan/app/overview.md"));
        assert!(!is_phase_file("plan/phase-01-core/notes.md"));
        assert!(!is_phase_file("plan/app/phase-one.md"));
    }
}
