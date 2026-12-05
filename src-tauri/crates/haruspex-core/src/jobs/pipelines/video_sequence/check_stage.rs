//! The Check stage: the clips whose check failed twice. Attended runs may
//! make them once more each, with the clips that continue from them.
//!
//! Ports `src/lib/agent/jobs/types/video-sequence/checkStage.ts`.

use std::collections::BTreeMap;

use super::check::{flagged_clips, flagged_summary, with_followers};
use super::config::VideoSequenceConfig;
use super::files::{read_progress, write_progress};
use super::generate_stage::{generate_stage, GenerateStageRun};
use super::io::RunIo;
use super::progress::{merge_progress, ClipProgress};
use super::stage_ask::{Question, QuestionOption, StageAsk};
use super::stage_error::StageError;
use super::stages::CHECK;
use super::step_marks::StepMarks;

const KEEP_GOING: &str = "Keep going";
const REDO_FLAGGED: &str = "Redo flagged";
const STOP: &str = "Stop";

async fn clips_of(io: &RunIo) -> BTreeMap<String, ClipProgress> {
    read_progress(&io.files)
        .await
        .map(|p| p.clips)
        .unwrap_or_default()
}

/// The Check stage (`checkStage`): list the flagged clips; attended, ask
/// whether to keep them, remake them, or stop.
pub async fn check_stage(
    marks: &dyn StepMarks,
    asks: &dyn StageAsk,
    io: &RunIo,
    cfg: &VideoSequenceConfig,
    run: &GenerateStageRun<'_>,
) -> Result<(), StageError> {
    marks.start(CHECK);
    if !cfg.vision_checks || !asks.vision() {
        let why = if cfg.vision_checks {
            "the job's model can't see pictures"
        } else {
            "checks are off"
        };
        marks.succeed(CHECK, &format!("Skipped: {why}."));
        return Ok(());
    }
    let mut flagged = flagged_clips(&run.plan, &clips_of(io).await);
    if run.attended && !flagged.is_empty() {
        let answer = asks
            .ask(Question {
                question: "Some clips failed their check twice. Go on with them?".into(),
                body: Some(flagged_summary(&flagged)),
                options: vec![
                    QuestionOption::new(KEEP_GOING, "Use them as they are.").recommended(),
                    QuestionOption::new(
                        REDO_FLAGGED,
                        "One more try each, with the clips that continue from them.",
                    ),
                    QuestionOption::new(STOP, "End the run; every clip made is kept."),
                ],
                image: None,
            })
            .await?;
        let choice = answer.label().unwrap_or(KEEP_GOING);
        if choice == STOP {
            return Err(StageError::Cancelled);
        }
        if choice == REDO_FLAGGED {
            let mut progress = merge_progress(read_progress(&io.files).await, &run.spec, &run.plan);
            let ids: Vec<String> = flagged.iter().map(|f| f.id.clone()).collect();
            for id in with_followers(&run.plan, &ids) {
                progress.clips.remove(&id);
            }
            write_progress(&io.files, &progress)
                .await
                .map_err(|e| io.failed(e))?;
            // Made again without asking: the user just chose to.
            let again = GenerateStageRun {
                attended: false,
                ..run.clone()
            };
            generate_stage(marks, asks, io, cfg, &again).await?;
            marks.start(CHECK);
            flagged = flagged_clips(&run.plan, &clips_of(io).await);
        }
    }
    marks.succeed(CHECK, &flagged_summary(&flagged));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::config::config_defaults;
    use super::super::generate_stage::tests::{harness, ltx_video, snow_spec, Harness, Opts};
    use super::super::progress::{ClipCheck, StepStatus};
    use super::super::stage_ask::fake::{selected, typed, FakeAsk};
    use super::super::stage_ask::UserAnswer;
    use super::*;
    use crate::sync_util::LockExt;

    fn cfg(checks: bool) -> VideoSequenceConfig {
        VideoSequenceConfig {
            episode_dir: "ep1".into(),
            vision_checks: checks,
            ..config_defaults()
        }
    }

    /// A finished run of two snow clips, the first flagged, that can see.
    async fn flagged_run(answers: Vec<UserAnswer>) -> Harness {
        let mut h = harness(ltx_video(), vec![]);
        let spec = snow_spec(8.0);
        let run = h.stage_run(&spec, h.models(None, false), Opts::default());
        generate_stage(&h.steps, &h.ask, &h.io, &cfg(false), &run)
            .await
            .unwrap();
        let mut p = h.progress().await;
        p.clips.get_mut("snow-01").unwrap().check = Some(ClipCheck {
            ok: false,
            problem: Some("a jump".into()),
        });
        write_progress(&h.io.files, &p).await.unwrap();
        h.ask = FakeAsk {
            vision: true,
            ..FakeAsk::answering(answers)
        };
        h
    }

    async fn check(h: &Harness, checks: bool, attended: bool) -> Result<(), StageError> {
        let spec = snow_spec(8.0);
        let o = Opts {
            attended,
            ..Opts::default()
        };
        let run = h.stage_run(&spec, h.models(None, false), o);
        check_stage(&h.steps, &h.ask, &h.io, &cfg(checks), &run).await
    }

    const ONE: &str = "1 clip failed the check twice and was kept:\n- snow-01: a jump";

    #[tokio::test]
    async fn skips_when_checks_are_off_or_the_model_can_t_see() {
        let mut h = flagged_run(vec![]).await;
        check(&h, false, true).await.unwrap();
        assert_eq!(h.steps.step(CHECK).output, "Skipped: checks are off.");
        h.ask.vision = false;
        check(&h, true, true).await.unwrap();
        assert_eq!(
            h.steps.step(CHECK).output,
            "Skipped: the job's model can't see pictures."
        );
    }

    #[tokio::test]
    async fn reports_the_flagged_clips_without_asking_in_an_unattended_run() {
        let h = flagged_run(vec![]).await;
        check(&h, true, false).await.unwrap();
        assert!(h.ask.asked().is_empty());
        assert_eq!(h.steps.step(CHECK).output, ONE);
    }

    #[tokio::test]
    async fn keeps_the_clips_as_they_are_on_keep_going_or_a_typed_answer() {
        let h = flagged_run(vec![selected(KEEP_GOING), typed("not sure")]).await;
        check(&h, true, true).await.unwrap();
        check(&h, true, true).await.unwrap();
        assert_eq!(h.ask.asked().len(), 2);
        assert_eq!(h.ask.asked()[0].body.as_deref(), Some(ONE));
        assert_eq!(h.titles().len(), 2);
        assert_eq!(h.steps.step(CHECK).output, ONE);
    }

    #[tokio::test]
    async fn ends_the_run_on_stop() {
        let h = flagged_run(vec![selected(STOP)]).await;
        assert_eq!(check(&h, true, true).await, Err(StageError::Cancelled));
        assert_eq!(h.titles().len(), 2);
    }

    #[tokio::test]
    async fn remakes_the_flagged_clips_and_their_followers_then_checks_again() {
        let h = flagged_run(vec![selected(REDO_FLAGGED)]).await;
        check(&h, true, true).await.unwrap();
        // snow-01 and snow-02, which starts from its last frame, made again,
        // without asking.
        assert_eq!(h.titles(), ["snow-01", "snow-02", "snow-01", "snow-02"]);
        assert_eq!(h.ask.asked().len(), 1);
        let p = h.progress().await;
        assert_eq!(p.clips["snow-01"].status, StepStatus::Done);
        // The sheet couldn't be made here, so the new clip has no verdict.
        assert_eq!(p.clips["snow-01"].check, None);
        assert_eq!(h.steps.step(CHECK).status, "succeeded");
        assert_eq!(h.steps.step(CHECK).output, "Every clip passed its check.");
        assert!(h.ask.turns.lock_or_recover().is_empty());
    }
}
