//! `video_sequence`: from a brief to one rendered video. Ports
//! `src/lib/agent/jobs/types/video-sequence/pipeline.ts`
//! (`runVideoSequencePipeline`); the stages are the modules below.
//!
//! Ten stages, whose indices never move ([`stages`]): Interview, Spec,
//! Speech, Keyframes, Generate, Check, Sound, Assemble, Render, Report.
//!
//! 1. Preflight: a working folder, Settings → Video editing's tools on and
//!    found, a video model, and the episode folder (made when missing).
//! 2. Interview: in an Attended run with no spec yet, one turn asks what
//!    the brief leaves open, one question at a time.
//! 3. Spec: read `<episode>/sequence.json`, or write it through the forced
//!    `submit_sequence_spec` tool, retried with the problems quoted. An
//!    Attended run stops to show it: approve, change it in words, edit the
//!    file by hand, or stop.
//! 4. The stages that make the video, each in its own module.
//!
//! An Attended run is one a person started by hand with Attended set; a
//! scheduled or chained run asks nobody. The run stores no result, as in
//! the window: the video, the project and the report are the files.

pub mod assemble;
pub mod check;
pub mod check_stage;
pub mod config;
pub mod context;
pub mod continue_clip;
pub mod continue_prompt;
pub mod estimate;
pub mod files;
pub mod finish_stages;
pub mod generate;
pub mod generate_stage;
pub mod io;
pub mod keyframes;
pub mod keyframes_stage;
pub mod parse;
pub mod pick;
pub mod plan;
pub mod progress;
pub mod prompts;
pub mod render;
pub mod report;
pub mod sound;
pub mod speaking;
pub mod spec;
pub mod speech;
pub mod speech_stage;
pub mod stage_ask;
pub mod stage_error;
pub mod stages;
pub mod step_marks;
#[cfg(test)]
mod test_specs;
pub mod tools;
pub mod validate;

use std::collections::BTreeMap;

use async_trait::async_trait;
use serde_json::Value;

use crate::agent::AgentTurnResult;
use crate::jobs::chain_coding::run_trigger;
use crate::jobs::pipelines::{PipelineContext, PipelineOutcome, TurnSpec, TurnTools};
use crate::settings::{get_section_value, section_for_app_key};
use crate::tools::ReviewEditorRequest;

use assemble::ExistingClip;
use check_stage::check_stage;
use config::{parse_config, SequenceRunMode, VideoSequenceConfig};
use context::{build_spec_context, SpecContext};
use finish_stages::{finish_stages, video_prefs, FinishRun};
use generate_stage::{generate_stage, GenerateStageRun, RunModels, SpecWriter};
use io::RunIo;
use keyframes_stage::{keyframes_stage, KeyframesStageRun};
use parse::parse_sequence_spec;
use plan::plan_clips;
use prompts::{
    interview_prompt, revise_user_message, spec_prompt, spec_retry_prompt, spec_summary,
};
use spec::{SequenceSpec, SPEC_FILE};
use speech_stage::{speech_stage, SpeechRun};
use stage_ask::{Question, QuestionOption, RunAsk, StageAsk, UserAnswer};
use stage_error::StageError;
use stages::{INTERVIEW, SPEC};
use step_marks::StepMarks;
use tools::{submit_sequence_spec_tool, submitted, SUBMIT_SEQUENCE_SPEC_TOOL};
use validate::{validate_sequence_spec, Validated};

/// One try and two retries with the problems quoted, then the stage fails.
pub const MAX_DERIVE_ATTEMPTS: usize = 3;

/// How many changes the checkpoint takes before it stops offering more.
const MAX_REVISIONS: usize = 5;

const ASK: &str = "ask_user_question";

pub const NO_WORKDIR: &str = "No working folder: the job needs the folder the video goes in.";
pub const VIDEO_TOOLS_OFF: &str =
    "The video tools are off: turn them on in Settings → Video editing.";
pub const NO_VIDEO: &str = "No video generation is set up: Settings → Video generation.";
pub const NO_HOSTS: &str =
    "The video sequence job needs the Haruspex app: this core has no video or media host.";
pub const NOBODY_TO_ASK: &str = "This run is Attended, and nobody can answer it. \
                                 Start it from the Haruspex window, or set it to Unattended.";
const NOT_SUBMITTED: &str = "No spec was submitted — call the tool.";

/// A spec the run can use, with what the checks changed (`Checked`).
#[derive(Clone, Debug, PartialEq)]
struct Checked {
    validated: Validated,
    summary: String,
}

/// The problems a spec's JSON has, or the checked spec (`check`).
fn check(json: Option<&Value>, sc: &SpecContext, keyframes: bool) -> Result<Checked, Vec<String>> {
    let Some(json) = json else {
        return Err(vec![NOT_SUBMITTED.into()]);
    };
    let parsed = parse_sequence_spec(json);
    let Some(spec) = parsed.spec else {
        return Err(parsed.problems);
    };
    let validated = validate_sequence_spec(&spec, &sc.validate);
    let problems: Vec<String> = parsed
        .problems
        .into_iter()
        .chain(validated.errors.iter().cloned())
        .collect();
    if !problems.is_empty() {
        return Err(problems);
    }
    let speaking = sc.speaking.as_ref().map(|s| speaking::Speaking {
        limits: s.caps.limits.clone(),
        speech: None,
    });
    let plan = plan_clips(
        &validated.spec,
        &sc.video.caps,
        keyframes,
        speaking.as_ref(),
    );
    let estimate = estimate::estimate_run(&plan, None, Some(&validated.spec.sound));
    let summary = spec_summary(&validated.spec, &plan, &estimate, &validated.notes);
    Ok(Checked { validated, summary })
}

/// Whether a generated section can open on a keyframe in this run
/// (`usesKeyframes`).
fn uses_keyframes(sc: &SpecContext) -> bool {
    sc.validate.keyframes && sc.validate.capabilities.iter().any(|c| c == "start_image")
}

/// The spec file as the window writes it: two-space JSON and a newline.
fn spec_text(spec: &SequenceSpec) -> String {
    format!(
        "{}\n",
        serde_json::to_string_pretty(spec).unwrap_or_default()
    )
}

/// A setting by its app key, as the window's `getSettings()` reads it.
fn setting(ctx: &PipelineContext, key: &str) -> Option<Value> {
    get_section_value(&ctx.core.db, section_for_app_key(key))
        .ok()
        .flatten()
        .and_then(|section| section.get(key).cloned())
}

/// Whether a person started this run by hand with Attended set: a
/// scheduled or chained run has nobody to ask, whatever the config says.
fn is_attended(trigger: &str, mode: SequenceRunMode) -> bool {
    trigger == "manual" && mode == SequenceRunMode::Attended
}

/// The run's model turns and questions, over its context.
struct Run<'a> {
    ctx: &'a PipelineContext,
    asks: RunAsk<'a>,
    io: RunIo,
}

impl Run<'_> {
    /// What a run needs before it starts, or why it can't (`preflight`).
    /// The note for the first step when the episode folder had to be made.
    async fn preflight(&self, cfg: &VideoSequenceConfig) -> Result<String, StageError> {
        let enabled = setting(self.ctx, "videoEditingEnabled").and_then(|v| v.as_bool());
        let found = self
            .io
            .video_tools_found()
            .await
            .map_err(|e| self.io.failed(e))?;
        if enabled != Some(true) || !found {
            return Err(StageError::Failed(VIDEO_TOOLS_OFF.into()));
        }
        if self.io.video.models().is_empty() {
            return Err(StageError::Failed(NO_VIDEO.into()));
        }
        // The job writes a new episode, so a missing folder is made, not refused.
        let made = if cfg.episode_dir.is_empty() {
            false
        } else {
            self.io
                .ensure_episode()
                .await
                .map_err(|e| self.io.failed(e))?
        };
        Ok(if made {
            format!("Made the episode folder {}. ", cfg.episode_dir)
        } else {
            String::new()
        })
    }

    async fn turn(&self, spec: TurnSpec<'_>) -> Result<AgentTurnResult, StageError> {
        self.ctx.run(spec).await.map_err(|e| {
            if self.ctx.cancel.is_cancelled() {
                StageError::Cancelled
            } else {
                StageError::Failed(e)
            }
        })
    }

    /// One interview turn; what was asked and answered, as text for the
    /// spec turn (`interview`).
    async fn interview(
        &self,
        cfg: &VideoSequenceConfig,
        sc: &SpecContext,
    ) -> Result<String, StageError> {
        let mut turn = TurnSpec::new(
            "sequence.interview",
            interview_prompt(&cfg.brief, &sc.text),
            "Ask what the brief leaves open, one question at a time.",
        );
        turn.max_iterations = 20;
        turn.tools = TurnTools::Only(&[ASK]);
        let res = self.turn(turn).await?;
        let mut qa: Vec<String> = res
            .tool_steps
            .iter()
            .filter(|step| step.tool_name == ASK)
            .map(|step| {
                let q = step
                    .args
                    .as_ref()
                    .and_then(|a| a.get("question"))
                    .and_then(Value::as_str)
                    .unwrap_or("(a question)");
                format!("Q: {q}\nA: {}", step.result.as_deref().unwrap_or(""))
            })
            .collect();
        let decided = res.final_answer.trim();
        if !decided.is_empty() {
            qa.push(decided.to_string());
        }
        Ok(qa.join("\n\n"))
    }

    /// One spec turn: the last submission's arguments, or `None` (`specTurn`).
    async fn spec_turn(&self, system: String, user: String) -> Result<Option<Value>, StageError> {
        let mut turn = TurnSpec::new("sequence.spec", system, user);
        turn.max_iterations = 6;
        turn.tools = TurnTools::Only(&[]);
        turn.extra_tools = vec![submit_sequence_spec_tool()];
        turn.force_final_tool = Some(SUBMIT_SEQUENCE_SPEC_TOOL.into());
        let res = self.turn(turn).await?;
        // The last call wins, as the window's capture keeps the last.
        Ok(
            crate::jobs::pipelines::asset_generation::deps::tool_call_args(
                &res,
                SUBMIT_SEQUENCE_SPEC_TOOL,
            )
            .pop(),
        )
    }

    /// Write a spec from the brief, retrying with the problems quoted
    /// (`derive`).
    async fn derive(
        &self,
        cfg: &VideoSequenceConfig,
        sc: &SpecContext,
        keyframes: bool,
        answers: &str,
    ) -> Result<Checked, StageError> {
        let system = spec_prompt(&cfg.brief, answers, &sc.text);
        let mut problems: Vec<String> = Vec::new();
        let mut previous: Option<Value> = None;
        for attempt in 0..MAX_DERIVE_ATTEMPTS {
            if self.ctx.cancel.is_cancelled() {
                return Err(StageError::Cancelled);
            }
            let message = if attempt == 0 {
                format!("Write the spec, then call {SUBMIT_SEQUENCE_SPEC_TOOL}.")
            } else {
                spec_retry_prompt(&problems, previous.as_ref())
            };
            let args = self.spec_turn(system.clone(), message).await?;
            let json = args.as_ref().and_then(submitted);
            match check(json.as_ref(), sc, keyframes) {
                Ok(got) => return Ok(with_default_reanchor(got, args.as_ref(), cfg)),
                Err(found) => problems = found,
            }
            if args.is_some() {
                previous = args;
            }
        }
        Err(StageError::Failed(format!(
            "Could not write a usable spec after {MAX_DERIVE_ATTEMPTS} attempts:\n{}",
            problems.join("\n")
        )))
    }

    /// The spec changed as the user asked, or what went wrong (`revise`).
    async fn revise(
        &self,
        sc: &SpecContext,
        keyframes: bool,
        checked: &Checked,
        note: &str,
    ) -> Result<Result<Checked, String>, StageError> {
        let args = self
            .spec_turn(
                spec_prompt("", "", &sc.text),
                revise_user_message(&checked.validated.spec, note),
            )
            .await?;
        let json = args.as_ref().and_then(submitted);
        Ok(check(json.as_ref(), sc, keyframes).map_err(|problems| {
            problems
                .iter()
                .map(|p| format!("- {p}"))
                .collect::<Vec<_>>()
                .join("\n")
        }))
    }

    /// The Attended stop: the spec and its estimate, to approve, change,
    /// edit by hand or stop (`checkpoint`). The spec to go on with.
    async fn checkpoint(
        &self,
        spec_path: &str,
        sc: &SpecContext,
        keyframes: bool,
        start: Checked,
    ) -> Result<Checked, StageError> {
        let mut checked = start;
        let mut problem = String::new();
        for round in 0.. {
            let more = round < MAX_REVISIONS;
            let mut options =
                vec![QuestionOption::new("Approve", "Go on with this spec.").recommended()];
            if more {
                options.push(QuestionOption::new(
                    "Change it",
                    "Say what to change in the box below.",
                ));
            }
            options.push(QuestionOption::new(
                "Edit the file",
                &format!("Open {spec_path} to change it by hand."),
            ));
            options.push(QuestionOption::new("Stop", "End the run."));
            let question = if problem.is_empty() {
                "Approve this spec?"
            } else {
                "That change did not work. Approve this spec?"
            };
            let body = if problem.is_empty() {
                checked.summary.clone()
            } else {
                format!("{problem}\n\n{}", checked.summary)
            };
            let answer = self
                .asks
                .ask(Question {
                    question: question.into(),
                    body: Some(body),
                    options,
                    image: None,
                })
                .await?;
            problem.clear();
            let (choice, note) = match &answer {
                UserAnswer::Selected { label, note } => {
                    (label.as_str(), note.clone().unwrap_or_default())
                }
                UserAnswer::FreeText(text) => ("Change it", text.trim().to_string()),
            };
            match choice {
                "Approve" => return Ok(checked),
                "Edit the file" => {
                    checked = self
                        .edit_by_hand(spec_path, sc, keyframes, &checked)
                        .await?;
                }
                "Change it" if more => {
                    if note.is_empty() {
                        problem = "Say what to change in the box under the options.".into();
                    } else {
                        match self.revise(sc, keyframes, &checked, &note).await? {
                            Ok(revised) => checked = revised,
                            Err(why) => problem = why,
                        }
                    }
                }
                _ => return Err(StageError::Cancelled),
            }
        }
        unreachable!("the checkpoint loop only ends by returning")
    }

    /// Write the spec out, open it, and read it back once the user is done
    /// (`editByHand`). The window's editor waits until it is closed; with
    /// none, the user is asked to say when the file is saved.
    async fn edit_by_hand(
        &self,
        spec_path: &str,
        sc: &SpecContext,
        keyframes: bool,
        checked: &Checked,
    ) -> Result<Checked, StageError> {
        self.write_spec(&checked.validated.spec)
            .await
            .map_err(StageError::Failed)?;
        loop {
            if !self.open_editor(spec_path).await? {
                let answer = self
                    .asks
                    .ask(Question {
                        question: format!("Edit {spec_path}, save it, then say when you're done."),
                        options: vec![
                            QuestionOption::new("Done", "Read the file again.").recommended(),
                            QuestionOption::new("Stop", "End the run."),
                        ],
                        ..Question::default()
                    })
                    .await?;
                if answer.label() != Some("Done") {
                    return Err(StageError::Cancelled);
                }
            }
            let text = self.io.files.read_text(SPEC_FILE).await;
            let json = text.as_deref().map(|t| {
                serde_json::from_str::<Value>(t).unwrap_or_else(|_| Value::String(t.to_string()))
            });
            match check(json.as_ref(), sc, keyframes) {
                Ok(got) => return Ok(got),
                Err(problems) => {
                    self.asks
                        .ask(Question {
                            question: format!("{spec_path} has problems. Fix them and save again."),
                            body: Some(
                                problems
                                    .iter()
                                    .map(|p| format!("- {p}"))
                                    .collect::<Vec<_>>()
                                    .join("\n"),
                            ),
                            options: vec![QuestionOption::new("OK", "Edit it again.")],
                            ..Question::default()
                        })
                        .await?;
                }
            }
        }
    }

    /// Open the spec in the window's editor and wait until it is closed;
    /// false when there is no editor to open it in.
    async fn open_editor(&self, spec_path: &str) -> Result<bool, StageError> {
        if !self.ctx.interaction.can_edit_files() {
            return Ok(false);
        }
        let opened = self
            .ctx
            .interaction
            .open_review_editor(
                ReviewEditorRequest {
                    session_id: format!("job-{}-run-{}", self.ctx.job.id, self.ctx.run_id),
                    kind: "workdir_files".into(),
                    payload: serde_json::json!({
                        "workdir": self.io.working_dir,
                        "files": [spec_path],
                        "title": spec_path,
                    }),
                },
                self.ctx.cancel.clone(),
            )
            .await;
        if self.ctx.cancel.is_cancelled() {
            return Err(StageError::Cancelled);
        }
        if let Err(e) = &opened {
            log::warn!("video sequence: the editor did not open: {e}");
        }
        Ok(opened.is_ok())
    }

    async fn write_spec(&self, spec: &SequenceSpec) -> Result<(), String> {
        self.io.files.write_text(SPEC_FILE, &spec_text(spec)).await
    }

    /// The Interview stage: what the user decided, empty when nothing was
    /// asked (`interviewStage`).
    async fn interview_stage(
        &self,
        cfg: &VideoSequenceConfig,
        sc: &SpecContext,
        attended: bool,
        existing: bool,
        spec_path: &str,
        made: &str,
    ) -> Result<String, StageError> {
        let marks: &dyn StepMarks = self.ctx;
        marks.start(INTERVIEW);
        marks.abort_if_cancelled()?;
        if existing {
            marks.succeed(
                INTERVIEW,
                &format!("{made}Skipped: {spec_path} is already written."),
            );
            return Ok(String::new());
        }
        if !attended {
            marks.succeed(
                INTERVIEW,
                &format!(
                    "{made}Skipped: the run is unattended, so the spec comes from the brief alone."
                ),
            );
            return Ok(String::new());
        }
        let answers = self.interview(cfg, sc).await?;
        let shown = if answers.is_empty() {
            "Nothing was asked: the brief settles it."
        } else {
            &answers
        };
        marks.succeed(INTERVIEW, &format!("{made}{shown}"));
        Ok(answers)
    }

    /// The Spec stage: read or write `sequence.json`, and stop to show it
    /// when attended (`specStage`).
    async fn spec_stage(
        &self,
        cfg: &VideoSequenceConfig,
        sc: &SpecContext,
        attended: bool,
        existing: Option<&str>,
        spec_path: &str,
        answers: &str,
    ) -> Result<Checked, StageError> {
        let marks: &dyn StepMarks = self.ctx;
        marks.start(SPEC);
        marks.abort_if_cancelled()?;
        let keyframes = uses_keyframes(sc);
        let mut wrote = existing.is_none();
        let mut checked = match existing {
            Some(text) => {
                let json = serde_json::from_str::<Value>(text)
                    .unwrap_or_else(|_| Value::String(text.to_string()));
                check(Some(&json), sc, keyframes).map_err(|problems| {
                    StageError::Failed(format!(
                        "The spec at {spec_path} has problems:\n{}",
                        problems.join("\n")
                    ))
                })?
            }
            None => self.derive(cfg, sc, keyframes, answers).await?,
        };
        if attended {
            let after = self
                .checkpoint(spec_path, sc, keyframes, checked.clone())
                .await?;
            wrote |= after != checked;
            checked = after;
        }
        if wrote {
            self.write_spec(&checked.validated.spec)
                .await
                .map_err(StageError::Failed)?;
        }
        let verb = if wrote { "Wrote" } else { "Read" };
        marks.succeed(SPEC, &format!("{verb} {spec_path}.\n\n{}", checked.summary));
        Ok(checked)
    }
}

/// A submission that left `reanchor_every` out gets the job's value, not
/// the spec's default (`withDefaultReanchor`).
fn with_default_reanchor(
    mut c: Checked,
    args: Option<&Value>,
    cfg: &VideoSequenceConfig,
) -> Checked {
    let given = args
        .and_then(Value::as_object)
        .is_some_and(|o| o.contains_key("reanchor_every"));
    if given || c.validated.spec.reanchor_every == 0 {
        return c;
    }
    c.validated.spec.reanchor_every = cfg.reanchor_every;
    c
}

/// Writes the spec back when a note changed a section's prompt.
struct WriteSpec<'a>(&'a RunIo);

#[async_trait]
impl SpecWriter for WriteSpec<'_> {
    async fn write_spec(&self, spec: &SequenceSpec) -> Result<(), String> {
        self.0.files.write_text(SPEC_FILE, &spec_text(spec)).await
    }
}

/// The run's hosts and files, or why it can't have them.
fn run_io(ctx: &PipelineContext, cfg: &VideoSequenceConfig) -> Result<RunIo, StageError> {
    let workdir = ctx
        .workdir
        .clone()
        .filter(|w| !w.as_os_str().is_empty())
        .ok_or_else(|| StageError::Failed(NO_WORKDIR.into()))?;
    let (Some(video), Some(media)) = (ctx.core.job_video(), ctx.core.job_media()) else {
        return Err(StageError::Failed(NO_HOSTS.into()));
    };
    Ok(RunIo {
        video,
        images: ctx.core.job_images(),
        sound: ctx.core.job_sound(),
        media,
        files: files::RunFiles::new(Some(&workdir), &cfg.episode_dir),
        working_dir: workdir.to_string_lossy().into_owned(),
        episode: cfg.episode_dir.clone(),
        cancel: ctx.cancel.clone(),
    })
}

/// The job's run (`runVideoSequencePipeline`).
pub async fn run(ctx: &PipelineContext) -> Result<PipelineOutcome, String> {
    let raw = ctx.type_config();
    let raw = if raw.is_null() {
        None
    } else {
        Some(raw.to_string())
    };
    // `VideoModel` has no server name, so an old instance id stays as it is.
    let cfg = parse_config(raw.as_deref(), &|_| None);
    let spec_path = config::spec_path_for(&cfg.episode_dir);
    let attended = is_attended(&run_trigger(ctx), cfg.run_mode);
    let started_ms = crate::time_util::now_ms();
    let io = run_io(ctx, &cfg).map_err(String::from)?;
    if attended && !ctx.interaction.can_ask() {
        return Err(NOBODY_TO_ASK.into());
    }
    let run = Run {
        ctx,
        asks: RunAsk::new(ctx),
        io,
    };
    match run_stages(&run, &cfg, &spec_path, attended, started_ms).await {
        Ok(()) => Ok(PipelineOutcome::none()),
        Err(StageError::Cancelled) => {
            // Stop at a question ends the run as a stopped one, as the
            // window's abort does.
            ctx.cancel.cancel();
            Err(StageError::Cancelled.into())
        }
        Err(e) => Err(e.into()),
    }
}

async fn run_stages(
    run: &Run<'_>,
    cfg: &VideoSequenceConfig,
    spec_path: &str,
    attended: bool,
    started_ms: i64,
) -> Result<(), StageError> {
    let ctx = run.ctx;
    let marks: &dyn StepMarks = ctx;
    let made_note = run.preflight(cfg).await?;
    let preset = setting(ctx, "videoPreset")
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_else(|| "1080p60".into());
    let sc = build_spec_context(&run.io, cfg, &preset).await?;
    let existing = run.io.files.read_text(SPEC_FILE).await;
    let answers = run
        .interview_stage(
            cfg,
            &sc,
            attended,
            existing.is_some(),
            spec_path,
            &made_note,
        )
        .await?;
    let checked = run
        .spec_stage(cfg, &sc, attended, existing.as_deref(), spec_path, &answers)
        .await?;
    let spec = checked.validated.spec;
    let draws = uses_keyframes(&sc);

    let plan = speech_stage(
        marks,
        &run.io,
        &SpeechRun {
            spec: &spec,
            video: &sc.video,
            draws,
            speaking: sc.speaking.as_ref(),
        },
    )
    .await?;
    let stills = keyframes_stage(
        marks,
        &run.asks,
        &run.io,
        &KeyframesStageRun {
            spec: spec.clone(),
            plan: plan.clone(),
            draws,
            attended,
        },
    )
    .await?;
    let writer = WriteSpec(&run.io);
    let models = RunModels {
        video: sc.video.clone(),
        speaking: sc.speaking.clone(),
        automatic: sc.automatic,
    };
    let gen_run = GenerateStageRun {
        spec,
        plan,
        keyframes: draws,
        stills,
        attended,
        models,
        write_spec: &writer,
    };
    let made = generate_stage(marks, &run.asks, &run.io, cfg, &gen_run).await?;
    let check_run = GenerateStageRun {
        spec: made.spec.clone(),
        plan: made.plan.clone(),
        ..gen_run
    };
    check_stage(marks, &run.asks, &run.io, cfg, &check_run).await?;
    let existing: BTreeMap<String, ExistingClip> = sc
        .clips
        .iter()
        .map(|c| {
            (
                c.path.clone(),
                ExistingClip {
                    secs: c.secs,
                    width: c.width,
                    height: c.height,
                },
            )
        })
        .collect();
    let prefs = video_prefs(&ctx.core.db);
    finish_stages(
        marks,
        &run.io,
        cfg,
        &FinishRun {
            spec: &made.spec,
            plan: &made.plan,
            existing: &existing,
            notes: &checked.validated.notes,
            started_ms,
            run_id: ctx.run_id,
            prefs: &prefs,
        },
    )
    .await?;
    Ok(())
}
