//! `guided_planning`: an interview, a project overview, a phased plan and its
//! review, ported from `src/lib/agent/jobs/types/guided-planning/pipeline.ts`.
//!
//! The core runs this job type, with or without the window. It matches the
//! TypeScript stage for stage:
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
//! A chain with art writes the asset spec, and a job that asks for 3D models
//! writes their list ([`crate::jobs::specs`]); the hand-off then chains the
//! asset run, the 3D run and the coding run, as the window does, starting
//! what it can and falling through to the next when a run won't start. The
//! "Edit here" answer is offered when the run's delegate has an editor (the
//! desktop window), and opens the files there.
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
use crate::jobs::chain_model::{stage_model, ModelColumns};
use crate::jobs::pipelines::{
    add_step_stats, step_stats_from_turn, PipelineContext, PipelineOutcome, TurnSpec, TurnTools,
    CANCELLED,
};
use crate::jobs::specs::assets as assets_spec;
use crate::jobs::specs::models as models_spec;
use crate::tools::{QuestionOptionDetail, ReviewEditorRequest, UserQuestionRequest};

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
/// The checkpoint answer that opens the files in the window's editor.
const EDIT_HERE: &str = "Edit here";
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
    /// Read only, and the list is submitted: the asset or 3D model stage.
    Spec(Spec),
}

/// Which list a spec stage writes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Spec {
    Assets,
    Models,
}

fn toolset(kind: Toolset, web_research: bool) -> Vec<&'static str> {
    let mut tools = READ_TOOLS.to_vec();
    let may_ask = match kind {
        Toolset::Verifier | Toolset::Spec(_) => return tools,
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
    /// Open the files under review in the editor, then ask again.
    EditHere,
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
    /// This run chains an asset run: a chain, art asked for, and an image
    /// model in Settings to make it.
    wants_assets: bool,
    /// This run writes models.json: asked for, in any mode.
    wants_models: bool,
    /// What the asset and 3D model stages settled on, for the hand-off.
    specs: Mutex<SpecsMade>,
}

/// What the spec stages wrote, and why one that was asked for didn't.
#[derive(Default)]
struct SpecsMade {
    asset_ids: Vec<String>,
    /// The size the plan draws its art at, forwarded to the asset job: a
    /// job's size wins over its spec's, and the job's default is 64.
    asset_target_size: Option<u32>,
    no_art_reason: Option<String>,
    model_ids: Vec<String>,
    no_models_reason: Option<String>,
}

pub async fn run(ctx: &PipelineContext) -> Result<PipelineOutcome, String> {
    let cfg = Config::parse(&ctx.type_config());
    let workdir = ctx.workdir.clone().ok_or(NO_WORKDIR)?;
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
    let wants_assets = cfg.generate_assets
        && cfg.run_mode == RunMode::UnattendedChain
        && !crate::tools::settings_gates::tools_without_a_backend(&ctx.core.db)
            .contains(&"generate_image");
    let wants_models = cfg.generate_models && !cfg.overview_only;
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
        wants_assets,
        wants_models,
        specs: Mutex::default(),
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
        // Every planning turn is told the art and the models are coming, and
        // where they will be, except the spec stages, which are about nothing else.
        let system = match (tools, self.notes_for_turns()) {
            (Toolset::Spec(_), _) | (_, None) => system,
            (_, Some(notes)) => format!("{system}\n\n{notes}"),
        };
        let mut spec = TurnSpec::new(&tag, system, user);
        spec.max_iterations = max_iterations;
        spec.tools = TurnTools::Only(&names);
        let submit = match tools {
            Toolset::Outline => Some((
                prompts::submit_plan_outline_tool(),
                SUBMIT_PLAN_OUTLINE_TOOL,
            )),
            Toolset::Spec(Spec::Assets) => Some((
                assets_spec::submit_plan_asset_spec_tool(),
                assets_spec::SUBMIT_PLAN_ASSET_SPEC_TOOL,
            )),
            Toolset::Spec(Spec::Models) => Some((
                models_spec::submit_plan_model_spec_tool(),
                models_spec::SUBMIT_PLAN_MODEL_SPEC_TOOL,
            )),
            _ => None,
        };
        if let Some((tool, name)) = submit {
            spec.extra_tools = vec![tool];
            spec.force_final_tool = Some(name.into());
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

    /// Ask the user to approve something or say what to change. `options`
    /// are each a label and its description, the first the suggested one;
    /// [`EDIT_HERE`] is left out when nobody has an editor to open.
    async fn checkpoint(
        &self,
        question: String,
        body: Option<String>,
        options: &[(&str, &str)],
    ) -> Result<Answer, String> {
        self.ctx.check_cancelled()?;
        let can_edit = self.ctx.interaction.can_edit_files();
        let offered: Vec<(&str, &str)> = options
            .iter()
            .copied()
            .filter(|(label, _)| *label != EDIT_HERE || can_edit)
            .collect();
        let asked = self
            .ctx
            .interaction
            .ask_user(
                UserQuestionRequest {
                    session_id: format!("job-{}-run-{}", self.ctx.job.id, self.ctx.run_id),
                    question,
                    options: offered.iter().map(|(label, _)| label.to_string()).collect(),
                    multi_select: false,
                    option_details: offered
                        .iter()
                        .enumerate()
                        .map(|(i, (label, description))| QuestionOptionDetail {
                            label: label.to_string(),
                            description: Some(description.to_string()),
                            recommended: i == 0,
                        })
                        .collect(),
                    body: body.map(|b| b.trim().to_string()).filter(|b| !b.is_empty()),
                    ..Default::default()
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
            EDIT_HERE if can_edit => Answer::EditHere,
            REREAD | RECHECK | "" => Answer::Reread,
            change => Answer::Change(change.to_string()),
        })
    }

    /// Open `files` (working-folder paths) in the window's editor and wait
    /// until the user closes it (`editPlanFiles`).
    async fn edit_files(&self, files: &[String], title: &str) -> Result<(), String> {
        if files.is_empty() {
            return Ok(());
        }
        let opened = self
            .ctx
            .interaction
            .open_review_editor(
                ReviewEditorRequest {
                    session_id: format!("job-{}-run-{}", self.ctx.job.id, self.ctx.run_id),
                    kind: "workdir_files".into(),
                    payload: serde_json::json!({
                        "workdir": self.workdir.to_string_lossy(),
                        "files": files,
                        "title": title,
                    }),
                },
                self.ctx.cancel.clone(),
            )
            .await;
        self.ctx.check_cancelled()?;
        if let Err(e) = opened {
            log::warn!("guided planning: the editor did not open: {e}");
        }
        Ok(())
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
                    &[
                        (APPROVE, "The overview looks good."),
                        (EDIT_HERE, "Open the overview in the editor."),
                        (
                            REREAD,
                            "I changed the file on disk; re-read it before asking again.",
                        ),
                    ],
                )
                .await?;
            match answer {
                Answer::Approve => break,
                Answer::EditHere => {
                    self.edit_files(std::slice::from_ref(path), "Project overview")
                        .await?
                }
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
                    &[(APPROVE, "The phase breakdown looks good — write the files.")],
                )
                .await?;
            match answer {
                Answer::Approve => break,
                Answer::Reread | Answer::EditHere => {}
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
                    (!files.is_empty()).then_some(listing),
                    &[
                        (APPROVE, "The plan looks good — finish."),
                        (EDIT_HERE, "Open the phase files in the editor."),
                        (
                            RECHECK,
                            "I changed files on disk; re-read them before asking again.",
                        ),
                    ],
                )
                .await?;
            match answer {
                Answer::Approve => break,
                Answer::EditHere => {
                    let paths: Vec<String> = files
                        .iter()
                        .map(|name| format!("{}/{name}", self.out_dir.trim_end_matches('/')))
                        .collect();
                    self.edit_files(&paths, "Implementation plan").await?;
                }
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

        // The spec stages start and finish in every mode; only their work is
        // conditional. They run before the approval, so the ids are on disk
        // and in overview.md by the time anyone reviews the plan.
        self.start(ASSETS);
        let line = if self.wants_assets {
            self.write_asset_spec().await?
        } else if self.cfg.generate_assets {
            format!(
                "Skipped — run mode is \"{}\", so nothing would run it",
                self.cfg.run_mode.label()
            )
        } else {
            "Skipped — asset generation is off for this job".to_string()
        };
        self.finish(ASSETS, &line);

        self.start(MODELS);
        let line = if self.wants_models {
            self.write_model_spec().await?
        } else {
            "Skipped — 3D models are off for this job".to_string()
        };
        self.finish(MODELS, &line);

        self.start(APPROVAL);
        self.approval().await?;

        self.start(HANDOFF);
        let line = self.handoff();
        self.finish(HANDOFF, &line);
        Ok(())
    }

    /// The notes every planning turn gets when art or 3D models are coming.
    fn notes_for_turns(&self) -> Option<String> {
        let mut notes = Vec::new();
        if self.wants_assets {
            notes.push(prompts::generated_art_note());
        }
        if self.wants_models {
            notes.push(prompts::models_note());
        }
        (!notes.is_empty()).then(|| notes.join("\n\n"))
    }

    fn specs(&self) -> std::sync::MutexGuard<'_, SpecsMade> {
        self.specs.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Write `text` at `rel` in the working folder, making its folder.
    fn write_rel(&self, rel: &str, text: &str) -> Result<(), String> {
        let path = self
            .path(rel)
            .ok_or_else(|| format!("{rel} is outside the working folder"))?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("couldn't write {rel}: {e}"))?;
        }
        std::fs::write(&path, text).map_err(|e| format!("couldn't write {rel}: {e}"))
    }

    /// The arguments the spec turn submitted, or `None` when it never did.
    async fn spec_turn(
        &self,
        stage: i64,
        kind: &str,
        user: String,
        system: String,
        which: Spec,
        tool: &str,
    ) -> Result<Result<Option<Value>, String>, String> {
        match self
            .turn_with(stage, kind, user, system, 30, Toolset::Spec(which))
            .await
        {
            Ok(res) => Ok(Ok(calls_of(&res, tool).pop())),
            Err(e) => {
                self.ctx.check_cancelled()?;
                Ok(Err(e))
            }
        }
    }

    /// Derive the asset spec from the finished plan and write it. Never fails
    /// the run: a stage that can't make a spec leaves no art, and the
    /// hand-off starts the coding run without it.
    async fn write_asset_spec(&self) -> Result<String, String> {
        let spec_path = format!("{}assets.json", self.out_dir);
        let submitted = self
            .spec_turn(
                ASSETS,
                "assets.derive",
                format!(
                    "Read the plan in {} and list the images it needs.",
                    self.out_dir
                ),
                prompts::asset_spec(&self.out_dir, &spec_path),
                Spec::Assets,
                assets_spec::SUBMIT_PLAN_ASSET_SPEC_TOOL,
            )
            .await?;
        let no_art = |reason: String, line: String| {
            self.specs().no_art_reason = Some(reason);
            Ok(line)
        };
        let payload =
            match submitted {
                Err(e) => {
                    return no_art(
                        format!("the asset stage failed ({e})"),
                        format!("No spec written — the asset stage failed: {e}"),
                    )
                }
                Ok(None) => return no_art(
                    "the asset stage never submitted a list".into(),
                    "No spec written — the model never submitted one. The coding run will start \
                     without art."
                        .into(),
                ),
                Ok(Some(p)) => p,
            };
        let derived = assets_spec::derive_plan_asset_spec(&payload);
        if derived.entries.is_empty() {
            if derived.rejected.is_empty() {
                return Ok("No spec written — the plan needs no images.".into());
            }
            return no_art(
                "every asset the stage listed was rejected".into(),
                format!(
                    "No spec written — every entry was rejected: {}.",
                    derived.rejected.join(", ")
                ),
            );
        }
        if !derived.problems.is_empty() {
            return no_art(
                format!(
                    "the asset list failed its checks ({})",
                    derived.problems.join("; ")
                ),
                format!(
                    "No spec written — the derived spec has problems:\n{}",
                    derived.problems.join("\n")
                ),
            );
        }
        if let Err(e) = self.write_rel(&spec_path, &derived.rendered) {
            return no_art(
                format!("the asset spec couldn't be written ({e})"),
                format!("No spec written — {e}"),
            );
        }
        let ids: Vec<String> = derived.entries.iter().map(|(id, _)| id.clone()).collect();
        {
            let mut specs = self.specs();
            specs.asset_ids = ids.clone();
            specs.asset_target_size = derived.target_size;
        }
        self.append_assets_to_overview(&derived.entries);
        let rejected = if derived.rejected.is_empty() {
            String::new()
        } else {
            format!(
                "\n\n{} entry(ies) were rejected for an unusable id and will NOT be generated: {}.",
                derived.rejected.len(),
                derived.rejected.join(", ")
            )
        };
        let style = if derived.style_fallback {
            format!(
                "\n\nNo style line was submitted; using \"{}\".",
                derived.style_prompt
            )
        } else {
            String::new()
        };
        Ok(format!(
            "Wrote {spec_path} — {} asset(s): {}.{rejected}{style}",
            ids.len(),
            ids.join(", ")
        ))
    }

    /// Put the art's ids in the overview, which the coding run reads first.
    /// Again on a re-run, not stacked.
    fn append_assets_to_overview(&self, entries: &[(String, String)]) {
        let Some(existing) = self.read(&self.overview_path) else {
            return;
        };
        let base = existing
            .split("\n## Assets\n")
            .next()
            .unwrap_or("")
            .trim_end();
        let mut lines = vec![
            base.to_string(),
            String::new(),
            "## Assets".into(),
            String::new(),
            "These images are generated before any code is written. Load them by the".into(),
            "id below, from the path below. Do not rename an id.".into(),
            String::new(),
            "| Id | File |".into(),
            "| --- | --- |".into(),
        ];
        lines.extend(
            entries
                .iter()
                .map(|(id, out)| format!("| `{id}` | `{out}` |")),
        );
        lines.push(String::new());
        if let Err(e) = self.write_rel(&self.overview_path, &lines.join("\n")) {
            log::warn!("guided_planning: the overview's Assets section wasn't written: {e}");
        }
    }

    fn models_spec_path(&self) -> String {
        format!("{}models.json", self.out_dir)
    }

    /// Derive models.json from the finished plan and write it. Never fails
    /// the run, as [`Self::write_asset_spec`] does not.
    async fn write_model_spec(&self) -> Result<String, String> {
        let spec_path = self.models_spec_path();
        let submitted = self
            .spec_turn(
                MODELS,
                "models.derive",
                format!(
                    "Read the plan in {} and list the 3D models it needs.",
                    self.out_dir
                ),
                prompts::plan_model_spec(&self.out_dir, &spec_path),
                Spec::Models,
                models_spec::SUBMIT_PLAN_MODEL_SPEC_TOOL,
            )
            .await?;
        let no_models = |reason: String, line: String| {
            self.specs().no_models_reason = Some(reason);
            Ok(line)
        };
        let payload = match submitted {
            Err(e) => {
                return no_models(
                    format!("the 3D models stage failed ({e})"),
                    format!("No models.json written — the stage failed: {e}"),
                )
            }
            Ok(None) => {
                return no_models(
                    "the 3D models stage never submitted a list".into(),
                    "No models.json written — the model never submitted one.".into(),
                )
            }
            Ok(Some(p)) => p,
        };
        let derived = models_spec::derive_plan_model_spec(&payload);
        if derived.entries.is_empty() {
            if derived.rejected.is_empty() {
                return Ok("No models.json written — the plan needs no 3D models.".into());
            }
            return no_models(
                "every model the stage listed was rejected".into(),
                format!(
                    "No models.json written — every entry was rejected: {}.",
                    derived.rejected.join(", ")
                ),
            );
        }
        if !derived.problems.is_empty() {
            return no_models(
                format!(
                    "the models list failed its checks ({})",
                    derived.problems.join("; ")
                ),
                format!(
                    "No models.json written — the derived spec has problems:\n{}",
                    derived.problems.join("\n")
                ),
            );
        }
        if let Err(e) = self.write_rel(&spec_path, &derived.rendered) {
            return no_models(
                format!("models.json couldn't be written ({e})"),
                format!("No models.json written — {e}"),
            );
        }
        let ids: Vec<String> = derived.entries.iter().map(|e| e.id.clone()).collect();
        self.specs().model_ids = ids.clone();
        self.append_models_to_overview(&derived.entries);
        let rejected = if derived.rejected.is_empty() {
            String::new()
        } else {
            format!(
                "\n\n{} entry(ies) were rejected for an unusable id and will NOT be built: {}.",
                derived.rejected.len(),
                derived.rejected.join(", ")
            )
        };
        Ok(format!(
            "Wrote {spec_path} — {} model(s): {}.{rejected}",
            ids.len(),
            ids.join(", ")
        ))
    }

    /// The models' ids in the overview, as for art. Again on a re-run, not
    /// stacked, and an Assets section after it is kept.
    fn append_models_to_overview(&self, entries: &[models_spec::ModelSummary]) {
        let Some(existing) = self.read(&self.overview_path) else {
            return;
        };
        let (base, rest) = existing
            .split_once("\n## 3D models\n")
            .unwrap_or((existing.as_str(), ""));
        let after = rest.find("\n## ").map_or("", |i| &rest[i..]);
        let mut lines = vec![
            base.trim_end().to_string(),
            String::new(),
            "## 3D models".into(),
            String::new(),
            "These models are built before any code is written. Load each from".into(),
            "`assets/generated/model/<id>/<id>.glb`. Do not rename an id or a clip.".into(),
            String::new(),
            "| Id | Height | Clips |".into(),
            "| --- | --- | --- |".into(),
        ];
        lines.extend(entries.iter().map(|e| {
            let clips = if e.clips.is_empty() {
                "—".to_string()
            } else {
                e.clips.join(", ")
            };
            format!("| `{}` | {} m | {clips} |", e.id, e.height_m)
        }));
        lines.push(String::new());
        let text = format!("{}{after}", lines.join("\n"));
        if let Err(e) = self.write_rel(&self.overview_path, &text) {
            log::warn!("guided_planning: the overview's 3D models section wasn't written: {e}");
        }
    }

    /// A job this run creates, unstarted: on `model`, in the planning job's folder.
    fn create_job(
        &self,
        name: String,
        description: String,
        job_type: &str,
        model: &ModelColumns,
        config: Value,
    ) -> Option<i64> {
        let job = &self.ctx.job;
        let mut input = JobInput {
            name,
            description: Some(description),
            working_dir: job.working_dir.clone(),
            auto_approve_tools: true,
            job_type: job_type.into(),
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
        match self.ctx.core.db.create_job(&input) {
            Ok(id) => Some(id),
            Err(e) => {
                log::warn!("guided_planning: the {job_type} job wasn't created: {e}");
                None
            }
        }
    }

    /// The 3D models job, made from models.json and unstarted. `chain` is
    /// what an unattended chain hands on.
    fn create_models_job(
        &self,
        run_mode: &str,
        chain: serde_json::Map<String, Value>,
    ) -> Option<i64> {
        let job = &self.ctx.job;
        let model_ids = self.specs().model_ids.clone();
        let mut config = serde_json::json!({
            "spec_path": self.models_spec_path(),
            "run_mode": run_mode,
            "create_model": stage_model(job, self.cfg.chain_models_create.as_ref()).to_json(),
            "animate_model": stage_model(job, self.cfg.chain_models_animate.as_ref()).to_json(),
            // The 3D job's defaults; the user turns them on in that job.
            "allow_textures": false,
            "noise_colour": false,
        });
        if let Value::Object(map) = &mut config {
            map.extend(chain);
        }
        self.create_job(
            format!("{} — 3D models", job.name),
            format!(
                "Created by guided-planning run {} from the plan in {}. {} model(s) to build.",
                self.ctx.run_id,
                self.out_dir,
                model_ids.len()
            ),
            "model_generation",
            // The job's own model only writes a spec, and the spec exists.
            &ModelColumns::of(job),
            config,
        )
    }

    /// Create and start the chained runs, or say why not: the line the
    /// hand-off step finishes with. Never fails: a run that has made a good
    /// plan is not recorded as failed over a hand-off it could not complete.
    ///
    /// Assets first when there are any, so the coding run builds against art
    /// that exists; the asset run starts the 3D run (or the coding run) when
    /// it finishes, and the 3D run starts the coding run. A run that can't be
    /// started falls through to the next, so the code is still built.
    fn handoff(&self) -> String {
        let model_ids = self.specs().model_ids.clone();
        if self.cfg.run_mode != RunMode::UnattendedChain {
            let skipped = format!("Skipped — run mode is \"{}\"", self.cfg.run_mode.label());
            if model_ids.is_empty() {
                return skipped;
            }
            // Nothing is chained in this mode, but the models were asked for:
            // the job is made for the user to start, attended.
            return match self.create_models_job("attended", serde_json::Map::new()) {
                None => format!("{skipped}. Could not create the 3D models job."),
                Some(id) => format!(
                    "Created 3D models job {id} from {}; start it from the Jobs tab.",
                    self.models_spec_path()
                ),
            };
        }
        // "Reviewed and imperfect" and "nothing has looked at this" are
        // different states, and only the second is unsafe.
        let Some(open_findings) = self.review.lock().ok().and_then(|r| r.clone()) else {
            return "Not started — verification did not run, so nothing has checked this plan"
                .into();
        };
        let job = &self.ctx.job;
        let SpecsMade {
            asset_ids,
            asset_target_size,
            no_art_reason,
            no_models_reason,
            ..
        } = std::mem::take(&mut *self.specs());
        let assets_model = stage_model(job, self.cfg.chain_assets.as_ref());
        let coding_model = stage_model(job, self.cfg.chain_coding.as_ref());
        let create_model = stage_model(job, self.cfg.chain_models_create.as_ref());
        let animate_model = stage_model(job, self.cfg.chain_models_animate.as_ref());
        // The coding job's configuration, whoever ends up starting it. Handed
        // over rather than gated on: verification cannot certify a plan
        // clean, so the coding run is told what the review found and settles
        // each in its preflight.
        let mut coding_config = serde_json::json!({
            "plan_dir": self.out_dir,
            "use_git": self.cfg.use_git,
            "web_research": self.cfg.web_research,
            "open_findings": open_findings,
        });
        if let Some(turns) = self.cfg.coding_max_turns {
            coding_config["max_turns"] = serde_json::json!(turns);
        }
        let spec_path = format!("{}assets.json", self.out_dir);
        let models_spec_path = self.models_spec_path();

        // The 3D job is made first when there are models, so the asset job
        // can name it as the job to start next.
        let mut models_chain_failed = false;
        let models_job_id = if model_ids.is_empty() {
            None
        } else {
            let mut coding_run = coding_config.clone();
            if !asset_ids.is_empty() {
                coding_run["asset_spec_path"] = serde_json::json!(spec_path);
            }
            let chain = serde_json::json!({
                "chain_base_name": job.name,
                "chain_coding_model": coding_model.to_json(),
                "coding_run": coding_run,
            });
            let id = self
                .create_models_job("unattended", chain.as_object().cloned().unwrap_or_default());
            models_chain_failed = id.is_none();
            id
        };
        let models_line = |run: Option<i64>| {
            format!(
                "3D models job {}{}, which builds {} model(s) from {models_spec_path}, creating on \
                 {} and animating on {}.",
                models_job_id.unwrap_or_default(),
                run.map(|r| format!(" (run {r})")).unwrap_or_default(),
                model_ids.len(),
                create_model.describe(),
                animate_model.describe()
            )
        };

        let mut asset_chain_failed = false;
        if !asset_ids.is_empty() {
            let mut config = serde_json::json!({
                "spec_path": spec_path,
                "run_mode": "unattended",
                // A chain draws its textures in code: nobody is there to
                // review a tile the image model drew as a picture.
                "code_textures": true,
                "chain_base_name": job.name,
                "chain_coding_model": coding_model.to_json(),
                // Forwarded, not applied: the asset run creates the coding
                // job when it finishes, and knows which assets are missing.
                "coding_run": coding_config,
            });
            if let Some(size) = asset_target_size {
                config["target_size"] = serde_json::json!(size);
            }
            if let Some(id) = models_job_id {
                config["chain_next_job_id"] = serde_json::json!(id);
            }
            let asset_job = self.create_job(
                format!("{} — assets", job.name),
                format!(
                    "Started automatically by guided-planning run {} from the plan in {}. {} \
                     asset(s) to generate.",
                    self.ctx.run_id,
                    self.out_dir,
                    asset_ids.len()
                ),
                "asset_generation",
                &assets_model,
                config,
            );
            if let Some(asset_job) = asset_job {
                match self.ctx.start_chained_run(asset_job) {
                    Ok(run) => {
                        let next = if models_job_id.is_some() {
                            format!(
                                "It starts {} That run starts the coding run, on {}, when it \
                                 finishes.",
                                models_line(None),
                                coding_model.describe()
                            )
                        } else {
                            format!(
                                "It starts the coding run, on {}, when it finishes.",
                                coding_model.describe()
                            )
                        };
                        let no_models = if models_chain_failed {
                            " Could not create the 3D models job, so no models."
                        } else {
                            ""
                        };
                        return format!(
                            "Started asset job {asset_job} (run {run}) on {} asset(s) from \
                             {spec_path}, on {}. {next}{no_models}",
                            asset_ids.len(),
                            assets_model.describe()
                        );
                    }
                    Err(e) => log::warn!("guided_planning: the asset run didn't start: {e}"),
                }
            }
            // On to the 3D run and the code: a night's work isn't lost because
            // the asset run couldn't start, and the hand-off says what happened.
            asset_chain_failed = true;
        }

        if let Some(models_job) = models_job_id {
            match self.ctx.start_chained_run(models_job) {
                Ok(run) => {
                    let no_art = if asset_chain_failed {
                        " The asset run could not be started, so there is no generated art."
                    } else {
                        ""
                    };
                    return format!(
                        "Started {} It starts the coding run, on {}, when it finishes.{no_art}",
                        models_line(Some(run)),
                        coding_model.describe()
                    );
                }
                Err(e) => {
                    log::warn!("guided_planning: the 3D models run didn't start: {e}");
                    models_chain_failed = true;
                }
            }
        }

        let Some(coding_job) = self.create_job(
            format!("{} — coding", job.name),
            format!(
                "Started automatically by guided-planning run {} from the plan in {}.",
                self.ctx.run_id, self.out_dir
            ),
            "autonomous_coding",
            &coding_model,
            coding_config,
        ) else {
            return "Could not create the coding job — nothing was started".into();
        };
        let mut carried = String::new();
        if asset_chain_failed {
            carried.push_str(" The asset run could not be started, so there is no generated art.");
        }
        if self.cfg.generate_assets && !self.wants_assets {
            carried.push_str(
                " Assets were requested but no image backend is configured, so none were generated.",
            );
        }
        if let Some(reason) = no_art_reason {
            carried.push_str(&format!(" It starts WITHOUT art: {reason}."));
        }
        if models_chain_failed {
            carried.push_str(" The 3D models run could not be started, so there are no models.");
        }
        if let Some(reason) = no_models_reason {
            carried.push_str(&format!(" It starts WITHOUT 3D models: {reason}."));
        }
        if open_findings.is_empty() {
            carried.push_str(" The last review found nothing outstanding.");
        } else {
            carried.push_str(&format!(
                " Carried {} unresolved finding(s) over for its preflight to settle.",
                open_findings.len()
            ));
        }
        match self.ctx.start_chained_run(coding_job) {
            Ok(run) => format!(
                "Started coding job {coding_job} (run {run}) on the plan in {}, on {}.{carried}",
                self.out_dir,
                coding_model.describe()
            ),
            Err(e) => {
                log::warn!("guided_planning: the coding run didn't start: {e}");
                format!(
                    "Created coding job {coding_job} on {}, but it could not be started — \
                     autonomous coding may be unavailable on this platform.{carried}",
                    coding_model.describe()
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
    fn phase_files_are_told_from_the_overview_by_name() {
        assert!(is_phase_file("plan/app/phase-01-core.md"));
        assert!(is_phase_file(" phase-12.md "));
        assert!(!is_phase_file("plan/app/overview.md"));
        assert!(!is_phase_file("plan/phase-01-core/notes.md"));
        assert!(!is_phase_file("plan/app/phase-one.md"));
    }
}
