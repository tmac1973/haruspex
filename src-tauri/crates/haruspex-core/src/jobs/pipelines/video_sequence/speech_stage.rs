//! The Speech stage's run: the speech engine, the video tools and the
//! episode's files behind `speech.rs`. It returns the clip plan every later
//! stage uses, built from the lines as spoken.
//!
//! Ports `src/lib/agent/jobs/types/video-sequence/speechStage.ts`.

use async_trait::async_trait;

use super::files::{read_progress, write_progress};
use super::io::{AudioSlice, RunIo};
use super::pick::PickedModel;
use super::plan::{plan_clips, ClipPlan};
use super::progress::{empty_progress, merge_progress, SequenceProgress};
use super::speaking::{Silence, Speaking};
use super::spec::SequenceSpec;
use super::speech::{
    join_windows, speak_lines, speaking_sections, speech_map, JoinPart, SpeechDeps, Spoken,
};
use super::stage_error::StageError;
use super::stages::SPEECH;
use super::step_marks::StepMarks;

/// What the Speech stage works from (`SpeechRun`).
pub struct SpeechRun<'a> {
    pub spec: &'a SequenceSpec,
    pub video: &'a PickedModel,
    /// The run makes keyframes (`draws`).
    pub draws: bool,
    /// The speaking model; `None` when the job has none.
    pub speaking: Option<&'a PickedModel>,
}

/// Said when a section speaks and the job has no speaking model.
pub const NO_SPEAKER: &str = "Speaking sections need the job’s speaking model.";

/// The shortest pause a line's silences keep, in seconds.
const MIN_SILENCE_SECS: f64 = 0.25;

/// [`SpeechDeps`] over the sound host and the app's commands (`speechDeps`).
pub struct IoSpeech<'a> {
    pub io: &'a RunIo,
    pub marks: &'a dyn StepMarks,
}

#[async_trait]
impl SpeechDeps for IoSpeech<'_> {
    async fn speak(&self, text: &str, voice: Option<&str>) -> Result<Spoken, String> {
        let host = self.io.sound_host()?;
        let made = host.speak(text, voice, &self.io.cancel).await?;
        Ok(Spoken {
            hash: made.hash,
            secs: made.secs,
        })
    }

    async fn save(&self, hash: &str, rel: &str) -> Result<(), String> {
        self.io.save_cached(hash, rel).await
    }

    async fn exists(&self, rel: &str) -> bool {
        self.io.files.exists(rel).await
    }

    async fn silences(&self, rel: &str) -> Result<Vec<Silence>, String> {
        let found = self.io.silences(rel, MIN_SILENCE_SECS).await?;
        Ok(found
            .into_iter()
            .map(|(start, end)| Silence { start, end })
            .collect())
    }

    async fn join(&self, parts: &[JoinPart], out: &str) -> Result<(), String> {
        let parts: Vec<AudioSlice> = parts
            .iter()
            .map(|p| AudioSlice {
                path: p.path.clone(),
                from_secs: p.from_secs,
                to_secs: p.to_secs,
            })
            .collect();
        self.io.join(&parts, out).await.map(|_| ())
    }

    async fn save_progress(&self, progress: &SequenceProgress) -> Result<(), String> {
        write_progress(&self.io.files, progress).await
    }

    fn status(&self, text: &str) {
        self.marks.status(SPEECH, text);
    }
}

fn plural(n: usize, word: &str) -> String {
    format!("{n} {word}{}", if n == 1 { "" } else { "s" })
}

/// Speak the lines, plan the clips from them, and join each window's speech
/// (`speechStage`). The clip plan.
pub async fn speech_stage(
    marks: &dyn StepMarks,
    io: &RunIo,
    run: &SpeechRun<'_>,
) -> Result<ClipPlan, StageError> {
    marks.start(SPEECH);
    marks.abort_if_cancelled()?;
    let sections = speaking_sections(run.spec);
    if sections.is_empty() {
        marks.succeed(SPEECH, "No speaking sections.");
        return Ok(plan_clips(run.spec, &run.video.caps, run.draws, None));
    }
    let speaking = run
        .speaking
        .ok_or_else(|| StageError::Failed(NO_SPEAKER.into()))?;
    let mut progress = read_progress(&io.files)
        .await
        .unwrap_or_else(|| empty_progress(""));
    let deps = IoSpeech { io, marks };
    let spoken = speak_lines(run.spec, &mut progress, &deps)
        .await
        .map_err(|e| io.failed(e))?;
    let with = Speaking {
        limits: speaking.caps.limits.clone(),
        speech: Some(speech_map(&progress)),
    };
    let plan = plan_clips(run.spec, &run.video.caps, run.draws, Some(&with));
    let mut progress = merge_progress(Some(progress), run.spec, &plan);
    write_progress(&io.files, &progress)
        .await
        .map_err(|e| io.failed(e))?;
    let joined = join_windows(&plan, &mut progress, &deps)
        .await
        .map_err(|e| io.failed(e))?;
    let lines: usize = sections.iter().map(|s| s.lines.len()).sum();
    let windows = plan.generated().filter(|g| g.audio.is_some()).count();
    marks.succeed(
        SPEECH,
        &format!(
            "{} ({spoken} spoken now) in {} ({joined} joined now).",
            plural(lines, "line"),
            plural(windows, "speaking clip")
        ),
    );
    Ok(plan)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;

    use super::super::io::fake::{run_io_in, FakeMedia, FakeSound};
    use super::super::step_marks::fake::FakeSteps;
    use super::super::test_specs::{fox_spec, ltx_model, presenter_spec, s2v_10s};
    use super::*;
    use crate::job_video::VideoModel;

    fn picked(caps: crate::job_video::VideoCaps) -> PickedModel {
        PickedModel {
            model: VideoModel::default(),
            caps,
        }
    }

    fn speaker() -> PickedModel {
        let mut caps = ltx_model();
        caps.limits = s2v_10s();
        picked(caps)
    }

    /// A run in a temporary working folder whose media commands answer from
    /// `media`, with `sound` as its sound host.
    fn io_in(dir: &tempfile::TempDir, media: Arc<FakeMedia>, sound: Arc<FakeSound>) -> RunIo {
        run_io_in(dir.path(), media, Some(sound))
    }

    #[tokio::test]
    async fn plans_the_clips_without_speech_when_no_section_speaks() {
        let dir = tempfile::tempdir().unwrap();
        let media = Arc::new(FakeMedia::default());
        let io = io_in(&dir, media.clone(), Arc::new(FakeSound::default()));
        let steps = FakeSteps::default();
        let spec = fox_spec();
        let video = picked(ltx_model());
        let run = SpeechRun {
            spec: &spec,
            video: &video,
            draws: true,
            speaking: None,
        };
        let plan = speech_stage(&steps, &io, &run).await.unwrap();
        assert_eq!(plan, plan_clips(&spec, &video.caps, true, None));
        assert_eq!(steps.step(SPEECH).output, "No speaking sections.");
        assert!(media.calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn needs_the_speaking_model_when_a_section_speaks() {
        let dir = tempfile::tempdir().unwrap();
        let io = io_in(
            &dir,
            Arc::new(FakeMedia::default()),
            Arc::new(FakeSound::default()),
        );
        let spec = presenter_spec();
        let video = picked(ltx_model());
        let run = SpeechRun {
            spec: &spec,
            video: &video,
            draws: true,
            speaking: None,
        };
        let got = speech_stage(&FakeSteps::default(), &io, &run).await;
        assert_eq!(got, Err(StageError::Failed(NO_SPEAKER.into())));
    }

    #[tokio::test]
    async fn speaks_plans_with_the_speaking_model_s_limits_then_joins() {
        let dir = tempfile::tempdir().unwrap();
        let media = Arc::new(FakeMedia::default());
        let sound = Arc::new(FakeSound::default());
        let io = io_in(&dir, media.clone(), sound.clone());
        let steps = FakeSteps::default();
        let spec = presenter_spec();
        let (video, speaking) = (picked(ltx_model()), speaker());
        let run = SpeechRun {
            spec: &spec,
            video: &video,
            draws: true,
            speaking: Some(&speaking),
        };
        let plan = speech_stage(&steps, &io, &run).await.unwrap();

        // Each line spoken in its voice, saved into the episode folder.
        let said = sound.said.lock().unwrap().clone();
        assert_eq!(said.len(), 3);
        assert_eq!(
            said[1],
            (
                "They hear a mouse under a metre of snow.".into(),
                Some("Tim".into())
            )
        );
        let saved = media.called("audio_save_in_folder");
        assert_eq!(saved.len(), 3);
        assert_eq!(saved[0]["workdir"], json!(io.working_dir));
        assert!(saved[0]["relPath"].as_str().unwrap().starts_with("ep1/"));
        assert_eq!(media.called("audio_silences")[0]["minSecs"], json!(0.25));

        // The plan is the speaking model's, from the lines as spoken.
        let progress = read_progress(&io.files).await.unwrap();
        let with = Speaking {
            limits: s2v_10s(),
            speech: Some(speech_map(&progress)),
        };
        assert_eq!(plan, plan_clips(&spec, &video.caps, true, Some(&with)));
        let windows = plan.generated().filter(|g| g.audio.is_some()).count();
        assert!(windows > 0);
        assert_eq!(media.called("audio_join").len(), windows);
        assert_eq!(progress.windows.as_ref().map(|w| w.len()), Some(windows));
        assert_eq!(
            steps.step(SPEECH).output,
            format!(
                "3 lines (3 spoken now) in {} (",
                plural(windows, "speaking clip")
            ) + &format!("{windows} joined now).")
        );
        assert_eq!(steps.step(SPEECH).status, "succeeded");
    }

    #[tokio::test]
    async fn fails_without_a_sound_host_and_stops_when_the_run_is_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let mut io = io_in(
            &dir,
            Arc::new(FakeMedia::default()),
            Arc::new(FakeSound::default()),
        );
        io.sound = None;
        let spec = presenter_spec();
        let (video, speaking) = (picked(ltx_model()), speaker());
        let run = SpeechRun {
            spec: &spec,
            video: &video,
            draws: true,
            speaking: Some(&speaking),
        };
        let got = speech_stage(&FakeSteps::default(), &io, &run).await;
        assert_eq!(
            got,
            Err(StageError::Failed(super::super::io::NO_SOUND.into()))
        );

        let steps = FakeSteps::default();
        steps.stop();
        let got = speech_stage(&steps, &io, &run).await;
        assert_eq!(got, Err(StageError::Cancelled));
        assert_eq!(steps.step(SPEECH).status, "running");
    }
}
