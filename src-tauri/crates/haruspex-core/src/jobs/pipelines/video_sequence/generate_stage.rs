//! The Generate stage in a run: `run_generate` with the video host, the
//! image cache and the episode's files behind it, the step's output showing
//! where it is, and, in Attended runs, a stop after each section's first
//! clip.
//!
//! Ports `src/lib/agent/jobs/types/video-sequence/generateStage.ts`.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use async_trait::async_trait;

use super::check::{clip_checker, ClipChecker};
use super::config::VideoSequenceConfig;
use super::files::{read_progress, write_progress, RunFiles};
use super::generate::{
    run_generate, Answer, CheckAgainst, FrameAt, GenerateDeps, GenerateOutcome, GenerateRun,
};
use super::io::{RunIo, StillAt};
use super::keyframes::Still;
use super::pick::PickedModel;
use super::plan::{plan_clips, ClipPlan, GenerateItem};
use super::progress::{item_keys, merge_progress, ClipCheck, ClipProgress, SequenceProgress};
use super::speaking::Speaking;
use super::spec::{Section, SequenceSpec, GENERATED_DIR};
use super::speech::speech_map;
use super::stage_ask::{media_url, Question, QuestionOption, StageAsk, UserAnswer};
use super::stage_error::StageError;
use super::stages::GENERATE;
use super::step_marks::StepMarks;
use crate::job_video::{
    fit_clip, meets_need, need_of, CachedFile, VideoError, VideoErrorKind, VideoJobHandle,
    VideoNeed, VideoRequest, VideoResult, VideoUpdate,
};
use crate::jobs::pipelines::asset_generation::gate::retry_seed;
use crate::sync_util::LockExt;

/// How many times the first-clip stop lets the user send a note before it
/// stops offering (`MAX_NOTES`).
const MAX_NOTES: usize = 5;

const CONTINUE: &str = "Continue";
const REDO_IT: &str = "Redo it";
const STOP: &str = "Stop";

/// Said when a speaking window has no model to go to.
pub const NO_SPEAKER: &str = "Speaking sections need a speaking model.";

/// The video models a run uses (`RunModels`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunModels {
    pub video: PickedModel,
    pub speaking: Option<PickedModel>,
    /// The job leaves the video model to Automatic, so a clip it can't make
    /// goes to another.
    pub automatic: bool,
}

/// Writes the spec back, when a note changed a section's prompt
/// (`writeSpec`).
#[async_trait]
pub trait SpecWriter: Send + Sync {
    async fn write_spec(&self, spec: &SequenceSpec) -> Result<(), String>;
}

/// What the stage works on (`GenerateStageRun`).
#[derive(Clone)]
pub struct GenerateStageRun<'a> {
    pub spec: SequenceSpec,
    pub plan: ClipPlan,
    /// Generated sections open on keyframes, for a plan made again.
    pub keyframes: bool,
    pub stills: Vec<Still>,
    pub attended: bool,
    pub models: RunModels,
    pub write_spec: &'a dyn SpecWriter,
}

/// What the clips were made from, and how the stage ended.
#[derive(Clone, Debug, PartialEq)]
pub struct GenerateStageResult {
    pub spec: SequenceSpec,
    pub plan: ClipPlan,
    pub outcome: GenerateOutcome,
}

/// The first model of the host's that can do `need`, asked in order, for
/// Automatic (`routeVideo`). `None` when none can; the host's router then
/// says why.
async fn route(io: &RunIo, need: &VideoNeed) -> Result<Option<PickedModel>, VideoError> {
    for model in io.video.models() {
        if model.caps.as_ref().is_some_and(|c| !meets_need(c, need)) {
            continue;
        }
        match io.video.capabilities(&model.id).await {
            Ok(caps) if meets_need(&caps, need) => return Ok(Some(PickedModel { model, caps })),
            Ok(_) => {}
            Err(e) if e.kind == VideoErrorKind::Cancelled || !e.pass_over() => return Err(e),
            Err(_) => {}
        }
    }
    Ok(None)
}

/// Make one clip (`generateOn`): a speaking window on the speaking model,
/// the rest on the run's video model. On Automatic, a clip that model can't
/// make goes to the first that can, sized for that one.
async fn generate_on(
    models: &RunModels,
    io: &RunIo,
    req: &VideoRequest,
    on: &(dyn Fn(VideoUpdate) + Send + Sync),
) -> Result<VideoResult, VideoError> {
    let host = io.video.as_ref();
    if req.audio.is_some() {
        let Some(speaking) = &models.speaking else {
            return Err(VideoError::new(VideoErrorKind::Rejected, NO_SPEAKER));
        };
        let made = host
            .generate(Some(&speaking.model.id), req, on, &io.cancel)
            .await?;
        return Ok(made.0);
    }
    let need = need_of(req, false);
    if !models.automatic || meets_need(&models.video.caps, &need) {
        let made = host
            .generate(Some(&models.video.model.id), req, on, &io.cancel)
            .await?;
        return Ok(made.0);
    }
    let Some(other) = route(io, &need).await? else {
        return Ok(host.generate(None, req, on, &io.cancel).await?.0);
    };
    let fit = fit_clip(
        &other.caps.limits,
        &other.model.name,
        Some(f64::from(req.frames) / f64::from(req.fps.max(1))),
        req.height > req.width,
        other.caps.frame_step,
    );
    let sized = VideoRequest {
        width: fit.width,
        height: fit.height,
        frames: fit.frames,
        fps: fit.fps,
        ..req.clone()
    };
    Ok(host
        .generate(Some(&other.model.id), &sized, on, &io.cancel)
        .await?
        .0)
}

/// The progress file, written one write at a time with what is newest when
/// each write starts. A write started in the background can't then put an
/// older state over a newer one.
#[derive(Clone)]
struct ProgressFile {
    files: RunFiles,
    latest: Arc<Mutex<SequenceProgress>>,
    writing: Arc<tokio::sync::Mutex<()>>,
}

impl ProgressFile {
    async fn write(&self) -> Result<(), String> {
        let _turn = self.writing.lock().await;
        let now = self.latest.lock_or_recover().clone();
        write_progress(&self.files, &now).await
    }

    fn set_clips(&self, clips: BTreeMap<String, ClipProgress>) {
        self.latest.lock_or_recover().clips = clips;
    }
}

/// The last part of `rel`, or `fallback` (`basename`).
fn basename<'a>(rel: &'a str, fallback: &'a str) -> &'a str {
    rel.rsplit('/')
        .next()
        .filter(|b| !b.is_empty())
        .unwrap_or(fallback)
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// [`GenerateDeps`] over the run (`depsFor`).
struct Deps<'a> {
    io: &'a RunIo,
    marks: &'a dyn StepMarks,
    asks: &'a dyn StageAsk,
    models: &'a RunModels,
    /// Ask after each section's first clip.
    attended: bool,
    checker: Option<ClipChecker<'a>>,
    progress: ProgressFile,
    /// Writes started in the background, settled before the stage goes on.
    pending: Mutex<Vec<tokio::task::JoinHandle<()>>>,
    /// A question that could not be asked: the run fails with it.
    ask_failed: Mutex<Option<String>>,
}

impl Deps<'_> {
    /// Wait for the writes started in the background.
    async fn settle(&self) {
        let pending: Vec<_> = self.pending.lock_or_recover().drain(..).collect();
        for task in pending {
            let _ = task.await;
        }
    }

    /// Attended: the first clip of `section` is made (`askFirstClip`).
    async fn ask_first_clip(&self, section: &str, made: &VideoResult) -> Answer {
        let body =
            media_url("haruspex-video", &made.hash).map(|url| format!("![{section}]({url})"));
        let asked = self
            .asks
            .ask(Question {
                question: format!("The first clip of {section}. Go on with the section?"),
                body,
                options: vec![
                    QuestionOption::new(CONTINUE, "Make the rest from it.").recommended(),
                    QuestionOption::new(
                        REDO_IT,
                        "Make it again. Say what to change in the box, or leave it for a new seed.",
                    ),
                    QuestionOption::new(STOP, "End the run; the clips made so far are kept."),
                ],
                image: None,
            })
            .await;
        match asked {
            Ok(UserAnswer::FreeText(text)) => Answer::Redo(text),
            Ok(UserAnswer::Selected { label, note }) => match label.as_str() {
                CONTINUE => Answer::Continue,
                REDO_IT => Answer::Redo(note.unwrap_or_default()),
                _ => Answer::Stop,
            },
            Err(StageError::Cancelled) => Answer::Stop,
            Err(StageError::Failed(why)) => {
                *self.ask_failed.lock_or_recover() = Some(why);
                Answer::Stop
            }
        }
    }
}

#[async_trait]
impl GenerateDeps for Deps<'_> {
    async fn generate(
        &self,
        req: &VideoRequest,
        on: &(dyn Fn(VideoUpdate) + Send + Sync),
    ) -> Result<VideoResult, VideoError> {
        generate_on(self.models, self.io, req, on).await
    }

    async fn resume(
        &self,
        handle: &VideoJobHandle,
        req: &VideoRequest,
        on: &(dyn Fn(VideoUpdate) + Send + Sync),
    ) -> Result<VideoResult, VideoError> {
        self.io.video.resume(handle, req, on, &self.io.cancel).await
    }

    async fn cache_image(&self, rel: &str) -> Result<CachedFile, String> {
        let path = self.io.files.path(rel);
        let Some(bytes) = self.io.files.read_bytes(rel).await else {
            return Err(format!("{path} is missing."));
        };
        let Some(images) = &self.io.images else {
            return Err(format!("No image cache to send {path} from."));
        };
        let hash = images
            .store_image(&bytes, 0, 0)
            .await
            .ok_or_else(|| format!("{path} could not be put in the image cache."))?;
        Ok(CachedFile {
            name: basename(rel, "frame.png").to_string(),
            hash,
        })
    }

    async fn cache_audio(&self, rel: &str) -> Result<CachedFile, String> {
        let hash = self.io.import_audio(rel).await?;
        Ok(CachedFile {
            name: basename(rel, "speech.wav").to_string(),
            hash,
        })
    }

    async fn still(&self, clip: &str, out: &str, at: FrameAt) -> Result<(), String> {
        let at = match at {
            FrameAt::First => StillAt::First,
            FrameAt::Last => StillAt::Last,
            FrameAt::Secs(s) => StillAt::Secs(s),
        };
        self.io.still(clip, out, at).await
    }

    async fn save_clip(&self, hash: &str, rel: &str) -> Result<(), String> {
        self.io.save_cached(hash, rel).await
    }

    async fn exists(&self, rel: &str) -> bool {
        self.io.files.exists(rel).await
    }

    async fn save_progress(&self, clips: &BTreeMap<String, ClipProgress>) -> Result<(), String> {
        self.progress.set_clips(clips.clone());
        self.progress.write().await
    }

    fn save_progress_soon(&self, clips: BTreeMap<String, ClipProgress>) {
        self.progress.set_clips(clips);
        let file = self.progress.clone();
        let task = tokio::spawn(async move {
            if let Err(e) = file.write().await {
                log::warn!("video sequence: the progress file was not saved: {e}");
            }
        });
        self.pending.lock_or_recover().push(task);
    }

    async fn release(&self, handle: &VideoJobHandle) {
        self.io.video.release(handle).await;
    }

    fn status(&self, text: &str) {
        self.marks.status(GENERATE, text);
    }

    async fn ask(&self, item: &GenerateItem, made: &VideoResult) -> Option<Answer> {
        if !self.attended {
            return None;
        }
        Some(self.ask_first_clip(&item.section, made).await)
    }

    async fn check(
        &self,
        item: &GenerateItem,
        clip: &str,
        against: &CheckAgainst,
    ) -> Option<ClipCheck> {
        let checker = self.checker.as_ref()?;
        match checker.check(item, clip, against).await {
            Ok(verdict) => verdict,
            Err(StageError::Cancelled) => None,
            Err(StageError::Failed(why)) => {
                log::warn!("video sequence: clip {} not checked: {why}", item.id);
                None
            }
        }
    }

    fn seed(&self) -> u64 {
        retry_seed()
    }

    fn now_ms(&self) -> u64 {
        now_ms()
    }

    async fn pause(&self, ms: u64) -> Result<(), StageError> {
        tokio::select! {
            _ = self.io.cancel.cancelled() => Err(StageError::Cancelled),
            _ = tokio::time::sleep(std::time::Duration::from_millis(ms)) => Ok(()),
        }
    }
}

/// The section's prompt with a note, keeping the keyframe it was approved
/// with (`withNote`).
pub fn with_note(spec: &SequenceSpec, section: &str, note: &str) -> SequenceSpec {
    let mut next = spec.clone();
    let found = next.sections.iter_mut().find(|s| s.id() == section);
    if let Some(Section::Generated(s)) = found {
        if s.keyframe_prompt.is_none() {
            s.keyframe_prompt = Some(s.prompt.clone());
        }
        let base = s
            .prompt
            .trim_end_matches(|c: char| c == '.' || c.is_whitespace());
        s.prompt = format!("{base}. {note}");
    }
    next
}

/// Make the clips (`generateStage`); returns the spec and plan they were
/// made from. A note from the user changes the section's prompt, writes the
/// spec back, plans again and goes on.
pub async fn generate_stage(
    marks: &dyn StepMarks,
    asks: &dyn StageAsk,
    io: &RunIo,
    cfg: &VideoSequenceConfig,
    run: &GenerateStageRun<'_>,
) -> Result<GenerateStageResult, StageError> {
    marks.start(GENERATE);
    marks.abort_if_cancelled()?;
    let mut spec = run.spec.clone();
    let mut plan = run.plan.clone();
    let stills: BTreeMap<String, String> = run
        .stills
        .iter()
        .map(|s| (s.id.clone(), s.file.clone()))
        .collect();
    let mut notes = 0;
    loop {
        let progress = merge_progress(read_progress(&io.files).await, &spec, &plan);
        let mut gen = GenerateRun {
            plan: plan.clone(),
            keys: item_keys(&spec, &plan),
            clips: progress.clips.clone(),
            stills: stills.clone(),
        };
        let speech = speech_map(&progress);
        let deps = Deps {
            io,
            marks,
            asks,
            models: &run.models,
            attended: run.attended && notes < MAX_NOTES,
            checker: clip_checker(asks, cfg, io, plan.fps),
            progress: ProgressFile {
                files: io.files.clone(),
                latest: Arc::new(Mutex::new(progress)),
                writing: Arc::new(tokio::sync::Mutex::new(())),
            },
            pending: Mutex::new(Vec::new()),
            ask_failed: Mutex::new(None),
        };
        let outcome = run_generate(&mut gen, &deps, &io.cancel).await;
        deps.settle().await;
        let outcome = match outcome {
            Err(StageError::Cancelled) => {
                let failed = deps.ask_failed.lock_or_recover().take();
                return Err(failed.map_or(StageError::Cancelled, StageError::Failed));
            }
            other => other.map_err(|e| io.failed(e))?,
        };
        deps.save_progress(&gen.clips)
            .await
            .map_err(|e| io.failed(e))?;
        match outcome {
            GenerateOutcome::Done {
                made,
                kept,
                secs_per_clip,
            } => {
                let pace = match secs_per_clip.filter(|s| *s != 0.0) {
                    Some(secs) => format!(" The first took {} min.", (secs / 60.0 + 0.5).floor()),
                    None => String::new(),
                };
                marks.succeed(
                    GENERATE,
                    &format!(
                        "{made} clips made, {kept} kept from before, in {}.{pace}",
                        io.files.path(GENERATED_DIR)
                    ),
                );
                let outcome = GenerateOutcome::Done {
                    made,
                    kept,
                    secs_per_clip,
                };
                return Ok(GenerateStageResult {
                    spec,
                    plan,
                    outcome,
                });
            }
            GenerateOutcome::Redo { section, note } => {
                spec = with_note(&spec, &section, &note);
                run.write_spec
                    .write_spec(&spec)
                    .await
                    .map_err(StageError::Failed)?;
                let speaking = run.models.speaking.as_ref().map(|s| Speaking {
                    limits: s.caps.limits.clone(),
                    speech: Some(speech),
                });
                plan = plan_clips(
                    &spec,
                    &run.models.video.caps,
                    run.keyframes,
                    speaking.as_ref(),
                );
            }
        }
        notes += 1;
    }
}

#[cfg(test)]
pub(crate) mod fake {
    //! An episode folder on disk behind the media commands the Generate
    //! stage runs.

    use std::path::PathBuf;

    use serde_json::{json, Value};

    use super::*;
    use crate::inference::CancellationToken;
    use crate::job_media::JobMediaHost;

    /// Saves clips and takes stills as files in `dir`; every call recorded.
    pub struct DiskMedia {
        pub dir: PathBuf,
        pub calls: Mutex<Vec<(String, Value)>>,
    }

    impl DiskMedia {
        pub fn new(dir: &std::path::Path) -> Self {
            Self {
                dir: dir.to_path_buf(),
                calls: Mutex::new(Vec::new()),
            }
        }

        fn put(&self, rel: Option<&str>) {
            if let Some(rel) = rel {
                let path = self.dir.join(rel);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, [1]).unwrap();
            }
        }
    }

    #[async_trait]
    impl JobMediaHost for DiskMedia {
        async fn command(
            &self,
            name: &str,
            args: Value,
            _cancel: &CancellationToken,
        ) -> Result<Value, String> {
            self.calls
                .lock_or_recover()
                .push((name.into(), args.clone()));
            match name {
                "audio_save_in_folder" => self.put(args["relPath"].as_str()),
                "video_still_extract" => self.put(args["request"]["out"].as_str()),
                "audio_cache_import" => return Ok(json!({ "hash": "c".repeat(64) })),
                _ => {}
            }
            Ok(Value::Null)
        }
    }

    /// Records each spec written back.
    #[derive(Default)]
    pub struct Written(pub Mutex<Vec<SequenceSpec>>);

    #[async_trait]
    impl SpecWriter for Written {
        async fn write_spec(&self, spec: &SequenceSpec) -> Result<(), String> {
            self.0.lock_or_recover().push(spec.clone());
            Ok(())
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::super::config::config_defaults;
    use super::super::context::fake::FakeVideo;
    use super::super::io::fake::run_io_in;
    use super::super::keyframes::StillHow;
    use super::super::plan::{fallback_frames, PlanItem};
    use super::super::progress::StepStatus;
    use super::super::speaking::WindowAudio;
    use super::super::spec::{GeneratedSection, Sound};
    use super::super::stage_ask::fake::{noted, selected, typed, FakeAsk, FakePictures};
    use super::super::step_marks::fake::FakeSteps;
    use super::super::test_specs::ltx;
    use super::fake::{DiskMedia, Written};
    use super::*;
    use crate::job_images::ImageCapabilities;
    use crate::job_video::VideoCaps;
    use crate::jobs::pipelines::asset_generation::deps::fake_images::FakeImages;

    pub fn ltx_like() -> VideoCaps {
        VideoCaps {
            text: true,
            start_image: true,
            end_image: true,
            limits: ltx(),
            frame_step: 8,
            ..VideoCaps::default()
        }
    }

    /// One generated section of `seconds`: 8 s is two clips on LTX.
    pub fn snow_spec(seconds: f64) -> SequenceSpec {
        SequenceSpec {
            version: 1,
            title: "Snow".into(),
            style: String::new(),
            preset: None,
            sections: vec![Section::Generated(GeneratedSection {
                id: "snow".into(),
                prompt: "a fox walking through deep snow".into(),
                seconds,
                ..Default::default()
            })],
            joins: vec![],
            sound: Sound {
                clip_sound: true,
                music: vec![],
                narration: vec![],
            },
            reanchor_every: 0,
        }
    }

    pub struct Harness {
        _dir: tempfile::TempDir,
        pub io: RunIo,
        pub video: Arc<FakeVideo>,
        pub steps: FakeSteps,
        pub ask: FakeAsk,
        pub written: Written,
    }

    #[derive(Default)]
    pub struct Opts {
        pub attended: bool,
        pub keyframes: bool,
        pub automatic: bool,
        pub stills: Vec<Still>,
        pub plan: Option<ClipPlan>,
    }

    /// A run in a fresh folder over `video`, answering `answers`.
    pub fn harness(video: FakeVideo, answers: Vec<UserAnswer>) -> Harness {
        let dir = tempfile::tempdir().unwrap();
        let video = Arc::new(video);
        let mut io = run_io_in(dir.path(), Arc::new(DiskMedia::new(dir.path())), None);
        io.video = video.clone();
        io.images = Some(Arc::new(FakePictures::new(FakeImages::new(
            ImageCapabilities::default(),
        ))));
        Harness {
            _dir: dir,
            io,
            video,
            steps: FakeSteps::default(),
            ask: FakeAsk::answering(answers),
            written: Written::default(),
        }
    }

    fn picked(video: &FakeVideo, id: &str) -> PickedModel {
        PickedModel {
            model: video.models.iter().find(|m| m.id == id).unwrap().clone(),
            caps: video.caps[id].clone(),
        }
    }

    impl Harness {
        pub fn models(&self, speaking: Option<&str>, automatic: bool) -> RunModels {
            RunModels {
                video: picked(&self.video, "ltx"),
                speaking: speaking.map(|s| picked(&self.video, s)),
                automatic,
            }
        }

        pub fn stage_run(
            &self,
            spec: &SequenceSpec,
            models: RunModels,
            o: Opts,
        ) -> GenerateStageRun<'_> {
            let plan = o
                .plan
                .unwrap_or_else(|| plan_clips(spec, &models.video.caps, o.keyframes, None));
            GenerateStageRun {
                spec: spec.clone(),
                plan,
                keyframes: o.keyframes,
                stills: o.stills,
                attended: o.attended,
                models,
                write_spec: &self.written,
            }
        }

        async fn run_with(
            &self,
            spec: &SequenceSpec,
            models: RunModels,
            o: Opts,
        ) -> Result<GenerateStageResult, StageError> {
            let cfg = VideoSequenceConfig {
                episode_dir: "ep1".into(),
                vision_checks: false,
                ..config_defaults()
            };
            let run = self.stage_run(spec, models, o);
            generate_stage(&self.steps, &self.ask, &self.io, &cfg, &run).await
        }

        async fn run(
            &self,
            spec: &SequenceSpec,
            o: Opts,
        ) -> Result<GenerateStageResult, StageError> {
            let models = self.models(None, o.automatic);
            self.run_with(spec, models, o).await
        }

        pub async fn progress(&self) -> SequenceProgress {
            read_progress(&self.io.files).await.unwrap()
        }

        fn output(&self) -> String {
            self.steps.step(GENERATE).output
        }

        pub fn titles(&self) -> Vec<String> {
            self.video.titles(Some("ltx"))
        }
    }

    pub fn ltx_video() -> FakeVideo {
        FakeVideo::default().with("ltx", ltx_like())
    }

    #[tokio::test]
    async fn makes_every_clip_into_the_episode_folder_and_records_each() {
        let h = harness(ltx_video(), vec![]);
        let spec = snow_spec(8.0);
        let made = h.run(&spec, Opts::default()).await.unwrap();
        assert_eq!(h.titles(), ["snow-01", "snow-02"]);
        // The second clip starts from the true last frame of the first.
        assert_eq!(
            h.video.requests()[1].start_image,
            Some(CachedFile {
                name: "snow-01-last.png".into(),
                hash: "f".repeat(64)
            })
        );
        assert!(h.io.files.exists("generated/snow-01.webm").await);
        assert!(h.io.files.exists("generated/snow-02.webm").await);
        let p = h.progress().await;
        assert_eq!(p.clips["snow-02"].status, StepStatus::Done);
        assert_eq!(
            p.clips["snow-02"].file.as_deref(),
            Some("generated/snow-02.webm")
        );
        assert!(matches!(
            made.outcome,
            GenerateOutcome::Done {
                made: 2,
                kept: 0,
                ..
            }
        ));
        assert_eq!(made.spec, spec);
        assert_eq!(h.steps.step(GENERATE).status, "succeeded");
        assert!(h
            .output()
            .starts_with("2 clips made, 0 kept from before, in ep1/generated."));
        assert!(h.ask.asked().is_empty());
        assert!(h.written.0.lock_or_recover().is_empty());
    }

    #[tokio::test]
    async fn keeps_the_clips_a_run_already_made() {
        let mut h = harness(ltx_video(), vec![]);
        h.run(&snow_spec(8.0), Opts::default()).await.unwrap();
        h.steps = FakeSteps::default();
        let made = h.run(&snow_spec(8.0), Opts::default()).await.unwrap();
        assert_eq!(h.titles().len(), 2);
        assert!(matches!(
            made.outcome,
            GenerateOutcome::Done {
                made: 0,
                kept: 2,
                ..
            }
        ));
        assert_eq!(
            h.output(),
            "0 clips made, 2 kept from before, in ep1/generated."
        );
    }

    /// The progress file with snow-01 sent to the server and not done.
    async fn in_flight(h: &Harness, spec: &SequenceSpec, plan: &ClipPlan) -> VideoJobHandle {
        let mut p = merge_progress(None, spec, plan);
        let handle = VideoJobHandle {
            backend: "llama-toolchest".into(),
            base_url: "http://box:3000".into(),
            id: "job-1".into(),
            model: "ltx".into(),
            ..VideoJobHandle::default()
        };
        p.clips.insert(
            "snow-01".into(),
            ClipProgress {
                handle: Some(handle.clone()),
                seed: Some(5),
                ..ClipProgress::new(
                    item_keys(spec, plan)["snow-01"].clone(),
                    StepStatus::Running,
                )
            },
        );
        write_progress(&h.io.files, &p).await.unwrap();
        handle
    }

    #[tokio::test]
    async fn follows_a_clip_left_in_flight_on_the_server_instead_of_making_it_again() {
        let h = harness(
            FakeVideo {
                resumes: true,
                ..ltx_video()
            },
            vec![],
        );
        let spec = snow_spec(5.0);
        let plan = plan_clips(&spec, &ltx_like(), false, None);
        let handle = in_flight(&h, &spec, &plan).await;
        let o = Opts {
            plan: Some(plan),
            ..Opts::default()
        };
        h.run(&spec, o).await.unwrap();
        assert_eq!(*h.video.resumed.lock_or_recover(), [handle]);
        assert!(h.video.requests().is_empty());
        let done = &h.progress().await.clips["snow-01"];
        assert_eq!(done.status, StepStatus::Done);
        assert_eq!((done.seed, done.has_audio), (Some(5), Some(true)));
    }

    #[tokio::test]
    async fn makes_a_clip_in_flight_again_when_the_server_no_longer_has_it() {
        let h = harness(ltx_video(), vec![]);
        let spec = snow_spec(5.0);
        let plan = plan_clips(&spec, &ltx_like(), false, None);
        in_flight(&h, &spec, &plan).await;
        let o = Opts {
            plan: Some(plan),
            ..Opts::default()
        };
        h.run(&spec, o).await.unwrap();
        assert_eq!(h.titles(), ["snow-01"]);
        assert_eq!(h.video.requests()[0].seed, 5);
        assert_eq!(h.progress().await.clips["snow-01"].status, StepStatus::Done);
    }

    fn snow_still(how: StillHow) -> Vec<Still> {
        vec![Still {
            id: "snow".into(),
            section: "snow".into(),
            file: "keyframes/snow.png".into(),
            how,
            n: None,
        }]
    }

    #[tokio::test]
    async fn starts_a_section_from_its_keyframe_still() {
        let h = harness(ltx_video(), vec![]);
        h.io.files
            .write_bytes("keyframes/snow.png", &[3])
            .await
            .unwrap();
        let o = Opts {
            keyframes: true,
            stills: snow_still(StillHow::Drawn),
            ..Opts::default()
        };
        h.run(&snow_spec(5.0), o).await.unwrap();
        assert_eq!(
            h.video.requests()[0].start_image,
            Some(CachedFile {
                name: "snow.png".into(),
                hash: "f".repeat(64)
            })
        );
    }

    #[tokio::test]
    async fn fails_naming_the_still_when_its_file_is_missing_before_asking_for_a_clip() {
        let h = harness(ltx_video(), vec![]);
        let o = Opts {
            keyframes: true,
            stills: snow_still(StillHow::Kept),
            ..Opts::default()
        };
        assert_eq!(
            h.run(&snow_spec(5.0), o).await,
            Err(StageError::Failed(
                "ep1/keyframes/snow.png is missing.".into()
            ))
        );
        assert!(h.video.requests().is_empty());
        assert_eq!(h.steps.step(GENERATE).status, "running");
    }

    fn failing(fail: impl Fn(usize) -> bool + Send + Sync + 'static) -> FakeVideo {
        FakeVideo {
            fail: Some(Box::new(move |n, _| {
                fail(n).then(|| VideoError::new(VideoErrorKind::Rejected, "CUDA error"))
            })),
            ..ltx_video()
        }
    }

    #[tokio::test]
    async fn tries_a_failed_clip_once_more_on_a_new_seed() {
        let h = harness(failing(|n| n == 1), vec![]);
        h.run(&snow_spec(5.0), Opts::default()).await.unwrap();
        assert_eq!(h.titles(), ["snow-01", "snow-01"]);
        let done = &h.progress().await.clips["snow-01"];
        assert_eq!(done.status, StepStatus::Done);
        assert_eq!(done.seed, Some(h.video.requests()[1].seed));
    }

    #[tokio::test]
    async fn fails_a_clip_that_fails_twice_and_records_it_as_failed() {
        let h = harness(failing(|_| true), vec![]);
        assert_eq!(
            h.run(&snow_spec(8.0), Opts::default()).await,
            Err(StageError::Failed(
                "Clip snow-01 failed twice: CUDA error".into()
            ))
        );
        let p = h.progress().await;
        assert_eq!(p.clips["snow-01"].status, StepStatus::Failed);
        assert!(!p.clips.contains_key("snow-02"));
        assert_eq!(h.steps.step(GENERATE).status, "running");
    }

    #[tokio::test]
    async fn stops_before_any_clip_when_the_run_is_already_cancelled() {
        let h = harness(ltx_video(), vec![]);
        h.steps.stop();
        assert_eq!(
            h.run(&snow_spec(8.0), Opts::default()).await,
            Err(StageError::Cancelled)
        );
        assert!(h.video.requests().is_empty());
        assert_eq!(h.steps.step(GENERATE).status, "running");
    }

    fn speaker() -> VideoCaps {
        VideoCaps {
            speech: true,
            start_image: true,
            ..VideoCaps::default()
        }
    }

    /// The snow plan with its first clip made a speaking window.
    fn window_plan(spec: &SequenceSpec) -> ClipPlan {
        let mut plan = plan_clips(spec, &ltx_like(), false, None);
        if let PlanItem::Generate(item) = &mut plan.items[0] {
            item.audio = Some(WindowAudio {
                parts: vec![],
                out: "speech/host-01.wav".into(),
            });
        }
        plan
    }

    #[tokio::test]
    async fn sends_a_speaking_window_to_the_speaking_model_with_its_speech() {
        let h = harness(ltx_video().with("s2v", speaker()), vec![]);
        let spec = snow_spec(5.0);
        let o = Opts {
            plan: Some(window_plan(&spec)),
            ..Opts::default()
        };
        h.run_with(&spec, h.models(Some("s2v"), false), o)
            .await
            .unwrap();
        assert!(h.titles().is_empty());
        assert_eq!(h.video.titles(Some("s2v")), ["snow-01"]);
        let req = &h.video.requests()[0];
        assert_eq!(
            req.audio,
            Some(CachedFile {
                name: "host-01.wav".into(),
                hash: "c".repeat(64)
            })
        );
        assert!(req.follow_audio);
    }

    #[tokio::test]
    async fn fails_a_speaking_window_without_a_speaking_model() {
        let h = harness(ltx_video(), vec![]);
        let spec = snow_spec(5.0);
        let o = Opts {
            plan: Some(window_plan(&spec)),
            ..Opts::default()
        };
        let e = h.run(&spec, o).await.unwrap_err();
        assert!(e.to_string().contains(NO_SPEAKER), "{e}");
        assert!(h.video.requests().is_empty());
    }

    fn text_only() -> FakeVideo {
        let caps = VideoCaps {
            text: true,
            limits: ltx(),
            frame_step: 8,
            ..VideoCaps::default()
        };
        let wan = VideoCaps {
            text: true,
            start_image: true,
            ..VideoCaps::default()
        };
        FakeVideo::default().with("ltx", caps).with("wan", wan)
    }

    #[tokio::test]
    async fn sends_a_clip_the_model_cannot_make_to_another_on_automatic_sized_for_it() {
        let h = harness(text_only(), vec![]);
        let o = Opts {
            automatic: true,
            ..Opts::default()
        };
        h.run(&snow_spec(8.0), o).await.unwrap();
        // The first clip is from the prompt; the second starts from a picture.
        assert_eq!(h.titles(), ["snow-01"]);
        assert_eq!(h.video.titles(Some("wan")), ["snow-02"]);
        let plan = plan_clips(&snow_spec(8.0), &h.video.caps["ltx"], false, None);
        let second = plan.items[1].as_generate().unwrap();
        let wan = &h.video.caps["wan"];
        let secs = f64::from(fallback_frames(second)) / f64::from(plan.fps);
        let fit = fit_clip(&wan.limits, "wan", Some(secs), false, wan.frame_step);
        let req = &h.video.requests()[1];
        assert_eq!(
            (req.width, req.height, req.frames, req.fps),
            (fit.width, fit.height, fit.frames, fit.fps)
        );
    }

    #[tokio::test]
    async fn stays_on_the_job_s_own_model_when_one_is_named() {
        let h = harness(text_only(), vec![]);
        h.run(&snow_spec(8.0), Opts::default()).await.unwrap();
        assert_eq!(h.titles(), ["snow-01", "snow-02"]);
        assert!(h.video.titles(Some("wan")).is_empty());
    }

    fn attended() -> Opts {
        Opts {
            attended: true,
            ..Opts::default()
        }
    }

    fn snow_prompt(made: &GenerateStageResult) -> (String, Option<String>) {
        match &made.spec.sections[0] {
            Section::Generated(g) => (g.prompt.clone(), g.keyframe_prompt.clone()),
            _ => panic!("not generated"),
        }
    }

    #[tokio::test]
    async fn stops_after_a_section_s_first_clip_and_goes_on_after_continue() {
        let h = harness(ltx_video(), vec![selected(CONTINUE)]);
        let made = h.run(&snow_spec(8.0), attended()).await.unwrap();
        let asked = h.ask.asked();
        assert_eq!(asked.len(), 1);
        assert_eq!(
            asked[0].question,
            "The first clip of snow. Go on with the section?"
        );
        let url = media_url("haruspex-video", &"a".repeat(64)).unwrap();
        assert_eq!(asked[0].body, Some(format!("![snow]({url})")));
        assert_eq!(h.titles(), ["snow-01", "snow-02"]);
        assert!(matches!(
            made.outcome,
            GenerateOutcome::Done { made: 2, .. }
        ));
    }

    #[tokio::test]
    async fn ends_the_run_on_stop_keeping_the_clip_made() {
        let h = harness(ltx_video(), vec![selected(STOP)]);
        assert_eq!(
            h.run(&snow_spec(8.0), attended()).await,
            Err(StageError::Cancelled)
        );
        assert_eq!(h.titles(), ["snow-01"]);
        assert_eq!(h.progress().await.clips["snow-01"].status, StepStatus::Done);
        assert_eq!(h.steps.step(GENERATE).status, "running");
    }

    #[tokio::test]
    async fn writes_a_note_into_the_spec_and_makes_the_section_again_from_it() {
        let h = harness(
            ltx_video(),
            vec![typed("the fox walks slower"), selected(CONTINUE)],
        );
        let made = h.run(&snow_spec(8.0), attended()).await.unwrap();
        assert_eq!(
            snow_prompt(&made),
            (
                "a fox walking through deep snow. the fox walks slower".into(),
                Some("a fox walking through deep snow".into())
            )
        );
        assert_eq!(
            *h.written.0.lock_or_recover(),
            std::slice::from_ref(&made.spec)
        );
        assert_eq!(h.titles(), ["snow-01", "snow-01", "snow-02"]);
        assert!(h.video.requests()[1]
            .prompt
            .contains("the fox walks slower"));
        assert_eq!(h.ask.asked().len(), 2);
        assert!(h.output().starts_with("2 clips made"));
    }

    #[tokio::test]
    async fn makes_the_clip_again_on_a_new_seed_for_redo_it_with_no_note() {
        let h = harness(ltx_video(), vec![selected(REDO_IT), selected(CONTINUE)]);
        let spec = snow_spec(8.0);
        let made = h.run(&spec, attended()).await.unwrap();
        assert!(h.written.0.lock_or_recover().is_empty());
        assert_eq!(made.spec, spec);
        assert_eq!(h.titles(), ["snow-01", "snow-01", "snow-02"]);
        let requests = h.video.requests();
        assert_eq!(requests[1].prompt, requests[0].prompt);
    }

    #[tokio::test]
    async fn takes_the_note_given_with_redo_it() {
        let h = harness(
            ltx_video(),
            vec![noted(REDO_IT, "more snow falling"), selected(CONTINUE)],
        );
        let made = h.run(&snow_spec(8.0), attended()).await.unwrap();
        assert_eq!(
            snow_prompt(&made).0,
            "a fox walking through deep snow. more snow falling"
        );
    }

    #[tokio::test]
    async fn stops_asking_after_five_notes_and_makes_the_rest() {
        let answers = (1..=5).map(|n| typed(&format!("note {n}"))).collect();
        let h = harness(ltx_video(), answers);
        let made = h.run(&snow_spec(8.0), attended()).await.unwrap();
        assert_eq!(h.ask.asked().len(), 5);
        assert_eq!(h.written.0.lock_or_recover().len(), 5);
        assert_eq!(
            snow_prompt(&made).0,
            "a fox walking through deep snow. note 1. note 2. note 3. note 4. note 5"
        );
        let firsts = h.titles().iter().filter(|t| *t == "snow-01").count();
        assert_eq!(firsts, 6);
        assert!(matches!(made.outcome, GenerateOutcome::Done { .. }));
    }

    #[test]
    fn a_note_keeps_the_keyframe_it_was_approved_with() {
        let spec = with_note(&snow_spec(5.0), "snow", "at dusk");
        let again = with_note(&spec, "snow", "slower");
        match &again.sections[0] {
            Section::Generated(g) => {
                assert_eq!(g.prompt, "a fox walking through deep snow. at dusk. slower");
                assert_eq!(
                    g.keyframe_prompt.as_deref(),
                    Some("a fox walking through deep snow")
                );
            }
            _ => panic!("not generated"),
        }
        assert_eq!(with_note(&spec, "nowhere", "x"), spec);
    }
}
