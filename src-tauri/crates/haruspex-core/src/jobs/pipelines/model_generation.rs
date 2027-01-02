//! `model_generation`: the 3D models a project needs, built in code and
//! judged in code. The core runs this job type, with or without the window.
//!
//! Five stages, whose indices never move ([`stages::SPEC`] and on):
//! 1. Spec: read the spec someone wrote, or derive one from the description
//!    in a turn that may read the project but not change it.
//! 2. Create: build every model, one at a time, on the creation model. The
//!    model writes `<id>.js` and checks it with `check_3d`; the host's
//!    [`ModelJudge`] decides in code whether it is done. When someone is
//!    there, they review each model and may have it rebuilt with a note.
//! 3. Animate: clips for every built model that has them, on the animation
//!    model, judged the same way.
//! 4. Report: `REPORT-models.md` beside the spec.
//! 5. Hand off: start the coding run this run was chained ahead of.
//!
//! The run stores no result: the models and the report are the files.

pub mod animate;
pub mod attempts;
pub mod config;
pub mod create;
pub mod derive;
pub mod io;
pub mod picture;
pub mod prompts;
pub mod report;
pub mod review;
pub mod route;
pub mod spec;
pub mod stages;
pub mod state;
pub mod tools;
pub mod validate;
pub mod write;

use std::io::Cursor;
use std::path::Path;
use std::sync::{Arc, Mutex};

use crate::agent::deferred::recall_result_definition;
use crate::agent::{AgentTurnResult, EndTurnWhen};
use crate::db::StepStats;
use crate::job_images::JobImageHost;
use crate::job_model3d::{JobModel3dHost, Model3dKind};
use crate::jobs::chain_coding::{handoff_to_coding, run_trigger, CodingHandoff};
use crate::jobs::chain_model::{stage_model, ModelColumns};
use crate::jobs::pipelines::asset_generation::deps::{tool_call_args, ContextTurns};
use crate::jobs::pipelines::{
    add_step_stats, step_stats_from_turn, PipelineContext, PipelineOutcome, TurnSpec, TurnTools,
    CANCELLED, PROJECT_READ_TOOLS,
};
use crate::sync_util::LockExt;
use crate::time_util::now_ms;
use crate::tools::delegates::{QuestionImage, QuestionOptionDetail, UserQuestionRequest};
use crate::tools::native::fs::resolve_path;

use animate::{
    animate_stage_description, animate_tool_allowlist, clips_checklist, clips_summary,
    finish_clips, leave_unanimated, record_animate_attempt, start_clips, wants_clips, BuildGuard,
    ANIMATE_TURN_KIND,
};
use attempts::{Attempt, Attempts, AttemptsInput, ModelJudge, ModelStage};
use config::ModelGenerationConfig;
use create::{
    colour_options, create_stage_description, create_tool_allowlist, end_when_passing,
    entry_checklist, entry_summary, finish_build, record_create_attempt, start_build,
    CREATE_TURN_KIND,
};
use io::{data_url_bytes, write_model_bytes};
use picture::{
    any_from_picture, any_to_rig, servers_ready, FromPicture, PictureDeps, NO_IMAGE_MODEL,
    NO_MODEL3D_HOST,
};
use prompts::{
    animate_entry_prompt, animate_repair_prompt, animate_system_prompt, create_entry_prompt,
    create_repair_prompt, create_system_prompt, model_spec_prompt, model_spec_retry_prompt,
    model_spec_user_message,
};
use report::{models_report_path, render_model_report, ModelReportInput};
use review::{
    apply_verdicts, is_attended, review_indices, review_question, verdict_of, ReviewAnswer,
    ReviewQuestion,
};
use route::ModelsFrom;
use spec::{MadeFrom, ModelSpec};
use stages::{
    derive_failed, derived_spec_line, existing_spec, handoff_description, handoff_extra_config,
    handoff_missing_note, no_model_built, report_output, stage_model_label, write_root_note,
    ANIMATE, CREATE, DERIVE_TURNS, DERIVE_TURN_KIND, HANDOFF, MAX_DERIVE_ATTEMPTS,
    NOBODY_TO_REVIEW, NOT_SUBMITTED, NO_JUDGE, NO_SPEC_NO_DESCRIPTION, NO_WORKDIR, REPORT, SPEC,
    STAGE_TITLES,
};
use state::{initial_entry_states, EntryState};
use tools::{spec_from_submission, submit_model_spec_tool, SUBMIT_MODEL_SPEC_TOOL};
use validate::validate_model_spec;

fn start(ctx: &PipelineContext, stage: usize) {
    ctx.start_step(stage as i64, STAGE_TITLES[stage]);
    ctx.emit_progress(STAGE_TITLES[stage]);
}

fn finish(ctx: &PipelineContext, stage: usize, output: &str, stats: Option<&StepStats>) {
    ctx.finish_step(stage as i64, output, stats);
}

/// `rel` in the working folder as text, or `None` when it cannot be read.
async fn read_text(workdir: &Path, rel: &str) -> Option<String> {
    let path = resolve_path(rel, Some(workdir)).ok()?;
    tokio::fs::read_to_string(path).await.ok()
}

/// The attempts one stage turn's end-of-batch test judged, each with the
/// count after it, for the run to note on the entry once the turn is over.
type Judged = Arc<Mutex<Vec<(Option<Attempt>, u32)>>>;

/// One entry's attempts, shared with its turn's end-of-batch test.
type SharedAttempts = Arc<tokio::sync::Mutex<Attempts>>;

/// Judge the files as they stand, and the count after it.
async fn judge_now(attempts: &SharedAttempts) -> Result<(Option<Attempt>, u32), String> {
    let mut a = attempts.lock().await;
    let judged = a.judge().await?;
    Ok((judged, a.count))
}

/// The build module creation left, which an animation turn must not change.
struct Untouched {
    guard: Arc<BuildGuard>,
    workdir: std::path::PathBuf,
    entry: spec::ModelEntry,
}

/// A stage turn's `endTurnWhen` (`endWhenPassing`): after a batch that ran
/// `check_3d`, judge the entry as the stage will once the turn ends, and end
/// the turn when it passes. For animation, only with the build module as
/// creation left it: a changed one is put back after the turn.
fn end_when_judged_done(
    attempts: SharedAttempts,
    judged: Judged,
    untouched: Option<Arc<Untouched>>,
) -> EndTurnWhen {
    EndTurnWhen::new(move |calls| {
        let attempts = attempts.clone();
        let judged = judged.clone();
        let untouched = untouched.clone();
        async move {
            end_when_passing(calls.iter().map(|c| c.name.as_str()), || async {
                if let Some(u) = &untouched {
                    if !u.guard.untouched(&u.workdir, &u.entry).await {
                        return Ok(false);
                    }
                }
                let (attempt, count) = judge_now(&attempts).await?;
                let done = attempt.as_ref().is_some_and(|a| a.done);
                judged.lock_or_recover().push((attempt, count));
                Ok(done)
            })
            .await
        }
    })
}

/// What models made from pictures need, for the whole run.
struct Pictures<'a> {
    images: Arc<dyn JobImageHost>,
    models: Arc<dyn JobModel3dHost>,
    /// The creation model, which writes the prompts and looks.
    turns: ContextTurns<'a>,
}

impl<'a> Pictures<'a> {
    /// The hosts, once their servers answer. Asked before any work, so that a
    /// server that is off ends the run with the Settings page to open.
    async fn ready(ctx: &'a PipelineContext, cfg: &ModelGenerationConfig) -> Result<Self, String> {
        let images = ctx.job_images().ok_or(NO_IMAGE_MODEL)?;
        let models = ctx.job_model3d().ok_or(NO_MODEL3D_HOST)?;
        servers_ready(images.as_ref(), models.as_ref()).await?;
        Ok(Self {
            images,
            models,
            turns: ContextTurns::on_model(ctx, cfg.create_model.as_ref()),
        })
    }
}

/// The run as its stage turns see it.
struct Run<'a> {
    ctx: &'a PipelineContext,
    cfg: &'a ModelGenerationConfig,
    workdir: &'a Path,
    judge: Arc<dyn ModelJudge>,
    /// Set once the spec has an entry made from a picture.
    pictures: Option<Pictures<'a>>,
    /// What the current stage's turns spent.
    stats: Mutex<Option<StepStats>>,
}

impl Run<'_> {
    /// Run one turn and add what it spent to the stage's.
    async fn turn(&self, turn: TurnSpec<'_>) -> Result<AgentTurnResult, String> {
        let started = now_ms();
        let res = self.ctx.run(turn).await;
        self.ctx.check_cancelled()?;
        let res = res?;
        self.spend(step_stats_from_turn(&res, now_ms() - started));
        Ok(res)
    }

    fn spend(&self, spent: StepStats) {
        let mut stats = self.stats.lock_or_recover();
        *stats = Some(match stats.take() {
            Some(so_far) => add_step_stats(&so_far, &spent),
            None => spent,
        });
    }

    fn take_stats(&self) -> Option<StepStats> {
        self.stats.lock_or_recover().take()
    }

    fn attempts(&self, entry: &spec::ModelEntry, stage: ModelStage, start: u32) -> SharedAttempts {
        Arc::new(tokio::sync::Mutex::new(Attempts::new(AttemptsInput {
            workdir: self.workdir.to_path_buf(),
            entry: entry.clone(),
            stage,
            start,
            cancel: self.ctx.cancel.clone(),
            judge: self.judge.clone(),
        })))
    }

    /// A spec from the description, in turns that may read the project but
    /// not change it; one retry with the problems quoted (`deriveModelSpec`).
    async fn derive(&self, description: &str, spec_path: &str) -> Result<ModelSpec, String> {
        let system = model_spec_prompt(
            description,
            spec_path,
            self.cfg.allow_textures,
            self.cfg.models_from,
        );
        let mut problems: Vec<String> = Vec::new();
        for attempt in 0..MAX_DERIVE_ATTEMPTS {
            self.ctx.check_cancelled()?;
            let tag = format!("{DERIVE_TURN_KIND}-{attempt}");
            let user = if attempt == 0 {
                model_spec_user_message()
            } else {
                model_spec_retry_prompt(&problems)
            };
            let mut turn = TurnSpec::new(&tag, system.clone(), user);
            turn.max_iterations = DERIVE_TURNS;
            turn.tools = TurnTools::Only(PROJECT_READ_TOOLS);
            turn.extra_tools = vec![
                recall_result_definition(),
                submit_model_spec_tool(self.cfg.models_from),
            ];
            turn.force_final_tool = Some(SUBMIT_MODEL_SPEC_TOOL.into());
            let res = self.turn(turn).await?;
            // The last call wins.
            let calls = tool_call_args(&res, SUBMIT_MODEL_SPEC_TOOL);
            let Some(args) = calls.last() else {
                problems = vec![NOT_SUBMITTED.into()];
                continue;
            };
            let candidate = spec_from_submission(args, self.cfg.models_from);
            problems = validate_model_spec(&candidate);
            if problems.is_empty() {
                return Ok(candidate);
            }
        }
        Err(derive_failed(&problems))
    }

    fn publish_create(&self, spec: &ModelSpec, states: &[EntryState], running: Option<&str>) {
        self.ctx
            .emit_checklist(entry_checklist(spec, states, self.cfg.rounds, running));
    }

    /// The stage's own line, until an entry says something more exact.
    fn say_create(&self) {
        let model = stage_model(&self.ctx.job, self.cfg.create_model.as_ref());
        self.ctx
            .emit_progress(create_stage_description(&stage_model_label(&model)));
    }

    /// Build entry `i` the way its spec says, with the user's note when the
    /// review left one.
    async fn build_entry(
        &self,
        spec: &ModelSpec,
        states: &mut [EntryState],
        i: usize,
    ) -> Result<(), String> {
        match spec.entries[i].made_from {
            MadeFrom::Picture => self.make_entry(spec, states, i).await,
            _ => self.code_entry(spec, states, i).await,
        }
    }

    /// Make entry `i` from a picture: up to `rounds` passes, each judged.
    async fn make_entry(
        &self,
        spec: &ModelSpec,
        states: &mut [EntryState],
        i: usize,
    ) -> Result<(), String> {
        let entry = &spec.entries[i];
        let pictures = self.pictures.as_ref().ok_or(NO_MODEL3D_HOST)?;
        let on = |phase: &str| self.ctx.emit_progress(phase);
        let deps = PictureDeps {
            turns: &pictures.turns,
            images: pictures.images.as_ref(),
            models: pictures.models.as_ref(),
            judge: self.judge.as_ref(),
            workdir: self.workdir,
            cancel: &self.ctx.cancel,
            on: &on,
        };
        start_build(&mut states[i]);
        let note = states[i].note.clone();
        let start = states[i].attempts;
        let mut route = FromPicture::new(&deps, entry, &spec.style, note.as_deref(), start);
        while states[i].rounds < self.cfg.rounds {
            self.ctx.check_cancelled()?;
            let attempt = route.pass().await?;
            record_create_attempt(&mut states[i], Some(&attempt), route.count);
            states[i].rounds += 1;
            if let Some(spent) = pictures.turns.take_stats() {
                self.spend(spent);
            }
            self.publish_create(spec, states, Some(&entry.id));
            if attempt.done {
                break;
            }
        }
        finish_build(&mut states[i], route.best().as_ref(), Vec::new());
        self.say_create();
        Ok(())
    }

    /// Build entry `i` in code (`buildEntry`): up to `rounds` turns, each judged in
    /// code. Its rounds count afresh, so a rebuild after review gets them
    /// all; its attempts go on counting. Every judged build that passed the
    /// check has its GLB and sheet written, so out of rounds the best one is
    /// what stays on disk.
    async fn code_entry(
        &self,
        spec: &ModelSpec,
        states: &mut [EntryState],
        i: usize,
    ) -> Result<(), String> {
        let entry = &spec.entries[i];
        let first_message = create_entry_prompt(entry, states[i].note.as_deref());
        let system = format!(
            "{}{}",
            create_system_prompt(spec, colour_options(self.cfg)),
            write_root_note(&entry.dir)
        );
        let tools = create_tool_allowlist(self.cfg.allow_textures);
        let tool_names: Vec<&str> = tools.iter().map(String::as_str).collect();

        start_build(&mut states[i]);
        // A rebuild after review starts a new best: the user turned the old
        // one down.
        let attempts = self.attempts(entry, ModelStage::Create, states[i].attempts);
        let judged: Judged = Arc::default();
        let mut problems: Vec<String> = Vec::new();
        while states[i].rounds < self.cfg.rounds {
            self.ctx.check_cancelled()?;
            let user = if states[i].rounds == 0 {
                first_message.clone()
            } else {
                create_repair_prompt(entry, &problems)
            };
            let tag = format!("{CREATE_TURN_KIND}-{}-{}", entry.id, states[i].attempts);
            let mut turn = TurnSpec::new(&tag, system.clone(), user);
            turn.max_iterations = self.cfg.create_turns;
            turn.tools = TurnTools::Only(&tool_names);
            // Writes outside the model's own folder are refused.
            turn.write_root = Some(entry.dir.clone());
            turn.model = self.cfg.create_model.clone();
            turn.end_turn_when = Some(end_when_judged_done(attempts.clone(), judged.clone(), None));
            self.turn(turn).await?;
            for (a, count) in std::mem::take(&mut *judged.lock_or_recover()) {
                record_create_attempt(&mut states[i], a.as_ref(), count);
            }
            states[i].rounds += 1;

            // The repair message gets what this turn left; the entry keeps
            // its best.
            let (last, count) = judge_now(&attempts).await?;
            record_create_attempt(&mut states[i], last.as_ref(), count);
            problems = create::round_problems(entry, last.as_ref());
            self.publish_create(spec, states, Some(&entry.id));
            if last.is_some_and(|a| a.done) {
                break;
            }
        }
        let best = attempts.lock().await.finish().await?;
        finish_build(&mut states[i], best.as_ref(), problems);
        Ok(())
    }

    /// Build every entry, in spec order, one at a time (`createStage`).
    async fn create_stage(
        &self,
        spec: &ModelSpec,
        states: &mut [EntryState],
    ) -> Result<(), String> {
        self.say_create();
        self.publish_create(spec, states, None);
        for (i, entry) in spec.entries.iter().enumerate() {
            self.ctx.check_cancelled()?;
            self.publish_create(spec, states, Some(&entry.id));
            self.build_entry(spec, states, i).await?;
            self.publish_create(spec, states, Some(&entry.id));
        }
        Ok(())
    }

    /// The sheet as a picture in the host's image cache, for the question.
    async fn sheet_image(&self, data_url: &str) -> Option<QuestionImage> {
        let png = data_url_bytes(data_url)?;
        let (width, height) = image::ImageReader::new(Cursor::new(&png))
            .with_guessed_format()
            .ok()?
            .into_dimensions()
            .ok()?;
        let hash = self
            .ctx
            .job_images()?
            .store_image(&png, width, height)
            .await?;
        Some(QuestionImage {
            hash,
            mime: "image/png".into(),
            width,
            height,
        })
    }

    /// Ask one review question. `None` when the person dismissed it.
    async fn ask(&self, q: &ReviewQuestion) -> Result<Option<String>, String> {
        self.ctx.check_cancelled()?;
        let image = match &q.image_url {
            Some(url) => self.sheet_image(url).await,
            None => None,
        };
        let asked = self
            .ctx
            .interaction
            .ask_user(
                UserQuestionRequest {
                    session_id: format!("job-{}-run-{}", self.ctx.job.id, self.ctx.run_id),
                    question: q.question.clone(),
                    options: q.options.iter().map(|o| o.label.to_string()).collect(),
                    multi_select: false,
                    option_details: q
                        .options
                        .iter()
                        .map(|o| QuestionOptionDetail {
                            label: o.label.to_string(),
                            description: o.description.map(String::from),
                            recommended: o.recommended,
                        })
                        .collect(),
                    image,
                    body: q.body.clone(),
                    ..Default::default()
                },
                self.ctx.cancel.clone(),
            )
            .await;
        self.ctx.check_cancelled()?;
        match asked {
            Ok(answer) => Ok(Some(answer)),
            Err(e) => {
                let lower = e.to_ascii_lowercase();
                if lower.contains("abort") || lower.contains("cancel") {
                    Ok(None)
                } else {
                    Err(format!(
                        "The run stopped because a question could not be asked: {e}"
                    ))
                }
            }
        }
    }

    /// Stop the run: Stop, a dismissed question, or an answer not offered.
    fn stop(&self) -> String {
        self.ctx.cancel.cancel();
        CANCELLED.into()
    }

    /// Review every built model, rebuilding the noted ones with their note,
    /// until nothing is left to rebuild (`reviewStage`). Every answer of a
    /// round is collected first, so nobody waits on a build between
    /// questions; only the models rebuilt are asked about again.
    async fn review_stage(
        &self,
        spec: &ModelSpec,
        states: &mut [EntryState],
    ) -> Result<(), String> {
        let mut indices = review_indices(states);
        while !indices.is_empty() {
            let mut verdicts = Vec::new();
            for &i in &indices {
                let q = review_question(&spec.entries[i], &states[i]);
                let Some(reply) = self.ask(&q).await? else {
                    return Err(self.stop());
                };
                // An answer we did not offer ends the run rather than guess.
                let Some(verdict) = verdict_of(&ReviewAnswer::from_reply(&reply)) else {
                    return Err(self.stop());
                };
                verdicts.push((i, verdict));
            }
            let rebuild = apply_verdicts(states, &verdicts);
            self.publish_create(spec, states, None);
            for &i in &rebuild {
                let entry = &spec.entries[i];
                self.publish_create(spec, states, Some(&entry.id));
                self.build_entry(spec, states, i).await?;
                self.publish_create(spec, states, None);
            }
            indices = rebuild;
        }
        Ok(())
    }

    fn publish_clips(&self, spec: &ModelSpec, states: &[EntryState], running: Option<&str>) {
        self.ctx
            .emit_checklist(clips_checklist(spec, states, self.cfg.rounds, running));
    }

    /// Animate entry `i` (`animateEntry`): up to `rounds` turns, each judged
    /// in code. The build module is creation's: a turn that changes it has
    /// it put back and is told so.
    async fn animate_entry(
        &self,
        spec: &ModelSpec,
        states: &mut [EntryState],
        i: usize,
    ) -> Result<(), String> {
        let entry = &spec.entries[i];
        let guard = Arc::new(BuildGuard::read(self.workdir, entry).await?);
        start_clips(&mut states[i]);
        let first_message = animate_entry_prompt(entry, &guard.source());
        let system = format!("{}{}", animate_system_prompt(), write_root_note(&entry.dir));
        let tools = animate_tool_allowlist();
        let tool_names: Vec<&str> = tools.iter().map(String::as_str).collect();
        let attempts = self.attempts(entry, ModelStage::Animate, 0);
        let judged: Judged = Arc::default();
        let untouched = Arc::new(Untouched {
            guard: guard.clone(),
            workdir: self.workdir.to_path_buf(),
            entry: entry.clone(),
        });

        loop {
            let clips = states[i].clips.as_ref().expect("started above");
            if clips.rounds >= self.cfg.rounds {
                break;
            }
            self.ctx.check_cancelled()?;
            let user = if clips.rounds == 0 {
                first_message.clone()
            } else {
                animate_repair_prompt(entry, &clips.problems)
            };
            let tag = format!("{ANIMATE_TURN_KIND}-{}-{}", entry.id, clips.rounds);
            let mut turn = TurnSpec::new(&tag, system.clone(), user);
            turn.max_iterations = self.cfg.animate_turns;
            turn.tools = TurnTools::Only(&tool_names);
            turn.write_root = Some(entry.dir.clone());
            turn.model = self.cfg.animate_model.clone();
            // Only an untouched build module counts: a changed one is put
            // back after the turn, and the model told why.
            turn.end_turn_when = Some(end_when_judged_done(
                attempts.clone(),
                judged.clone(),
                Some(untouched.clone()),
            ));
            self.turn(turn).await?;
            for (a, count) in std::mem::take(&mut *judged.lock_or_recover()) {
                record_animate_attempt(&mut states[i], a.as_ref(), count);
            }

            let changed = !guard.untouched(self.workdir, entry).await;
            if changed {
                guard.restore(self.workdir, entry).await?;
            }
            // Judged with the build module put back, so a pass is a pass.
            let (last, count) = judge_now(&attempts).await?;
            record_animate_attempt(&mut states[i], last.as_ref(), count);
            let clips = states[i].clips.as_mut().expect("started above");
            clips.rounds += 1;
            clips.problems = animate::round_problems(entry, changed, last.as_ref());
            self.publish_clips(spec, states, Some(&entry.id));
            if last.is_some_and(|a| a.done) {
                break;
            }
        }
        let best = attempts.lock().await.finish().await?;
        finish_clips(&mut states[i], best.as_ref());
        Ok(())
    }

    /// Animate every entry that wants clips, in spec order, one at a time
    /// (`animateStage`). The rest pass through untouched.
    async fn animate_stage(
        &self,
        spec: &ModelSpec,
        states: &mut [EntryState],
    ) -> Result<(), String> {
        let model = stage_model(&self.ctx.job, self.cfg.animate_model.as_ref());
        self.ctx
            .emit_progress(animate_stage_description(&stage_model_label(&model)));
        self.publish_clips(spec, states, None);
        for (i, entry) in spec.entries.iter().enumerate() {
            if !wants_clips(entry, &states[i]) {
                continue;
            }
            if entry.made_from == MadeFrom::Picture {
                leave_unanimated(&mut states[i]);
                continue;
            }
            self.ctx.check_cancelled()?;
            self.publish_clips(spec, states, Some(&entry.id));
            self.animate_entry(spec, states, i).await?;
            self.publish_clips(spec, states, None);
        }
        Ok(())
    }
}

/// The label of a stage's model: its override, or the job's own.
fn label_of(ctx: &PipelineContext, stage_override: Option<&ModelColumns>) -> String {
    stage_model_label(&stage_model(&ctx.job, stage_override))
}

pub async fn run(ctx: &PipelineContext) -> Result<PipelineOutcome, String> {
    let cfg = ModelGenerationConfig::parse(&ctx.type_config());
    let spec_path = cfg.resolve_spec_path().to_string();
    let trigger = run_trigger(ctx);
    let workdir = ctx.workdir.clone().ok_or(NO_WORKDIR)?;
    // One judge for the run: the browser it starts on its first call serves
    // the rest, and goes when the run ends.
    let judge = ctx
        .core
        .model_judge(&workdir, ctx.cancel.clone())
        .ok_or(NO_JUDGE)?;
    let attended = is_attended(&trigger, cfg.run_mode);
    if attended && !ctx.interaction.can_ask() {
        return Err(NOBODY_TO_REVIEW.into());
    }
    let mut run = Run {
        ctx,
        cfg: &cfg,
        workdir: &workdir,
        judge,
        pictures: None,
        stats: Mutex::new(None),
    };

    // ── Spec ────────────────────────────────────────────────────────────
    start(ctx, SPEC);
    ctx.check_cancelled()?;
    let spec = match read_text(&workdir, &spec_path).await {
        Some(json) => {
            let (spec, output) = existing_spec(&spec_path, &json)?;
            finish(ctx, SPEC, &output, None);
            spec
        }
        None => {
            let description = cfg.description.as_deref().ok_or(NO_SPEC_NO_DESCRIPTION)?;
            if cfg.models_from != ModelsFrom::Code {
                run.pictures = Some(Pictures::ready(ctx, &cfg).await?);
            }
            let spec = run.derive(description, &spec_path).await?;
            write_model_bytes(
                &workdir,
                &spec_path,
                write::render_model_spec(&spec).as_bytes(),
            )
            .await?;
            finish(
                ctx,
                SPEC,
                &derived_spec_line(&spec_path, &spec),
                run.take_stats().as_ref(),
            );
            spec
        }
    };

    if run.pictures.is_none() && any_from_picture(&spec) {
        run.pictures = Some(Pictures::ready(ctx, &cfg).await?);
    }
    if let Some(pictures) = run.pictures.as_ref().filter(|_| any_to_rig(&spec)) {
        pictures.models.ready(Model3dKind::Rig).await?;
    }

    // ── Create ──────────────────────────────────────────────────────────
    start(ctx, CREATE);
    let mut states = initial_entry_states(&spec);
    run.create_stage(&spec, &mut states).await?;
    // The review belongs to creation: its rebuilds are creation turns, and
    // the step stays live while the user answers.
    if attended {
        run.review_stage(&spec, &mut states).await?;
    }
    finish(
        ctx,
        CREATE,
        &entry_summary(&spec, &states),
        run.take_stats().as_ref(),
    );

    // ── Animate ─────────────────────────────────────────────────────────
    start(ctx, ANIMATE);
    run.animate_stage(&spec, &mut states).await?;
    finish(
        ctx,
        ANIMATE,
        &clips_summary(&spec, &states),
        run.take_stats().as_ref(),
    );

    // ── Report ──────────────────────────────────────────────────────────
    start(ctx, REPORT);
    ctx.check_cancelled()?;
    let report_path = models_report_path(&spec_path);
    let create_label = label_of(ctx, cfg.create_model.as_ref());
    let animate_label = label_of(ctx, cfg.animate_model.as_ref());
    let report = render_model_report(&ModelReportInput {
        spec: &spec,
        states: &states,
        report_path: &report_path,
        create_label: &create_label,
        animate_label: &animate_label,
    });
    write_model_bytes(&workdir, &report_path, report.as_bytes()).await?;
    // Written first: a run where nothing built still leaves the report that
    // says why.
    if !states.iter().any(|s| s.glb) {
        return Err(no_model_built(&report_path));
    }
    // Needs work is not a failure: the report says what is open.
    finish(
        ctx,
        REPORT,
        &report_output(&spec, &states, &report_path),
        None,
    );

    // ── Hand off ────────────────────────────────────────────────────────
    start(ctx, HANDOFF);
    ctx.check_cancelled()?;
    // A model marked needs work has its GLB on disk, so the code loads it;
    // only one with no GLB, or one the review skipped, is missing.
    let line = handoff_to_coding(
        ctx,
        &trigger,
        CodingHandoff {
            coding_run: cfg.coding_run.as_ref(),
            hand_off: cfg.hand_off,
            base_name: cfg.chain_base_name.as_deref(),
            coding_model: cfg.chain_coding_model.as_ref(),
            // After coding_run, so an asset_spec_path a 2D run left there
            // stays and the coding run knows both specs.
            extra_config: handoff_extra_config(&spec_path, &states),
            description: handoff_description(ctx.run_id, &spec_path),
            missing_note: handoff_missing_note(&states),
            spec_path: &spec_path,
        },
    );
    finish(ctx, HANDOFF, &line, None);

    Ok(PipelineOutcome::none())
}
