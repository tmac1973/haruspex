//! The Generate stage: the clip plan, one clip at a time, on the video
//! instance.
//!
//! A continuation carries on from the last second of the clip before it,
//! picture and sound, on a model that can (llama-toolchest's `continue`);
//! otherwise, or when the server refuses, it starts from that clip's true
//! last frame (a still taken from its file). A re-anchor ends on its
//! section's re-anchor still, and a transition runs from one section's last
//! frame to the picture the next one starts from. Each clip is saved into
//! the episode folder as soon as it is made, and the progress file says so,
//! with the server's job handle while one is in flight: a run that stopped
//! carries on from the next clip not made, and follows a job Haruspex closed
//! on.
//!
//! Ports `src/lib/agent/jobs/types/video-sequence/generate.ts`. The stage
//! reaches outside itself through [`GenerateDeps`].

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Mutex;

use async_trait::async_trait;

use super::continue_clip::{degrade, release, source_of, JoinMode, RunState, Source};
use super::continue_prompt::{continuation_negative, continuation_prompt};
use super::estimate::estimate_run;
use super::plan::{fallback_frames, ClipPlan, EndRef, GenerateItem, PlanItem, StartRef};
use super::progress::{first_frame_id, reanchor_id, ClipCheck, ClipProgress, StepStatus};
use super::spec::GENERATED_DIR;
use super::stage_error::StageError;
use crate::inference::CancellationToken;
use crate::job_video::{
    could_not_start, CachedFile, ContinueFrom, HeldSpeech, VideoError, VideoErrorKind,
    VideoJobHandle, VideoPhase, VideoProgress, VideoRequest, VideoResult, VideoUpdate,
};
use crate::sync_util::LockExt;

/// Where the stage keeps the frames it takes from clips.
pub const STILLS_DIR: &str = ".haruspex/stills";

/// How many times a clip waits for a model the server could not start.
pub const START_WAITS: u32 = 3;
const START_WAIT_MS: u64 = 60_000;

/// Which frame of a clip to take as a still.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FrameAt {
    First,
    Last,
    /// The frame at this many seconds.
    Secs(f64),
}

/// What the user said after a section's first clip (attended runs).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    /// Go on.
    Continue,
    /// Stop the run.
    Stop,
    /// Make it again, with a note for the prompt (empty for none), which the
    /// caller writes into the spec.
    Redo(String),
}

/// What a clip is checked against: the picture it started from, and its
/// section's keyframe when that is another picture.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CheckAgainst {
    pub start: Option<String>,
    pub keyframe: Option<String>,
}

/// What the Generate stage reaches outside itself for (`GenerateDeps`).
/// Paths are relative to the episode folder.
#[async_trait]
pub trait GenerateDeps: Send + Sync {
    /// Make one clip. `on` hears how it is doing and the job the server took.
    async fn generate(
        &self,
        req: &VideoRequest,
        on: &(dyn Fn(VideoUpdate) + Send + Sync),
    ) -> Result<VideoResult, VideoError>;

    /// Follow a job an earlier run sent; fails when the server no longer has it.
    async fn resume(
        &self,
        handle: &VideoJobHandle,
        req: &VideoRequest,
        on: &(dyn Fn(VideoUpdate) + Send + Sync),
    ) -> Result<VideoResult, VideoError>;

    /// A picture in the episode folder, put in the image cache for a request.
    async fn cache_image(&self, rel: &str) -> Result<CachedFile, String>;

    /// A sound in the episode folder, put in the audio cache for a speaking
    /// window.
    async fn cache_audio(&self, rel: &str) -> Result<CachedFile, String>;

    /// A frame of the clip `clip` as a PNG at `out`.
    async fn still(&self, clip: &str, out: &str, at: FrameAt) -> Result<(), String>;

    /// A finished clip, from the cache into the episode folder.
    async fn save_clip(&self, hash: &str, rel: &str) -> Result<(), String>;

    async fn exists(&self, rel: &str) -> bool;

    /// Write the progress file with these clips.
    async fn save_progress(&self, clips: &BTreeMap<String, ClipProgress>) -> Result<(), String>;

    /// Write the progress file with these clips without waiting for it, as
    /// the TS does when a server hands back a job (`void saveProgress()`). A
    /// failure is only logged.
    fn save_progress_soon(&self, clips: BTreeMap<String, ClipProgress>);

    /// Let go of a kept clip on the server once nothing will continue it.
    async fn release(&self, _handle: &VideoJobHandle) {}

    /// Say where the stage is, for the step's output while it runs.
    fn status(&self, text: &str);

    /// Attended: a section's first clip is made; go on, stop, or make it
    /// again. `None` when the run is not attended.
    async fn ask(&self, _item: &GenerateItem, _made: &VideoResult) -> Option<Answer> {
        None
    }

    /// With a vision model: does the clip continue the picture it started
    /// from, and keep its section's look? `None` with no check, or when it
    /// could not tell.
    async fn check(
        &self,
        _item: &GenerateItem,
        _clip: &str,
        _against: &CheckAgainst,
    ) -> Option<ClipCheck> {
        None
    }

    fn seed(&self) -> u64;

    /// The time now, in milliseconds.
    fn now_ms(&self) -> u64;

    /// Wait, as when the server could not start the model; `Cancelled` when
    /// the run is stopped.
    async fn pause(&self, ms: u64) -> Result<(), StageError>;
}

/// What the Generate stage works on (`GenerateRun`).
#[derive(Clone, Debug, PartialEq)]
pub struct GenerateRun {
    pub plan: ClipPlan,
    /// Each item's key, from `item_keys`.
    pub keys: BTreeMap<String, String>,
    /// The progress file's clips, updated as the stage goes.
    pub clips: BTreeMap<String, ClipProgress>,
    /// Each still's file, by its progress id (`snow`, `snow-r6`, `phone-first`).
    pub stills: BTreeMap<String, String>,
}

/// How the stage ended (`GenerateOutcome`).
#[derive(Clone, Debug, PartialEq)]
pub enum GenerateOutcome {
    Done {
        made: usize,
        kept: usize,
        secs_per_clip: Option<f64>,
    },
    /// Attended: the user asked for a section's first clip again, with a note.
    Redo { section: String, note: String },
}

/// Where a generated clip goes in the episode folder (`clipPath`).
pub fn clip_path(id: &str, mime: &str) -> String {
    let ext = if mime == "video/mp4" { "mp4" } else { "webm" };
    format!("{GENERATED_DIR}/{id}.{ext}")
}

const WEBM: &str = "video/webm";

/// The order clips are made in (`makeOrder`): the plan's, except a
/// transition that ends on a generated clip's first frame waits until that
/// clip is made.
pub fn make_order(plan: &ClipPlan) -> Vec<GenerateItem> {
    let mut out: Vec<GenerateItem> = Vec::new();
    let mut waiting: HashMap<String, Vec<GenerateItem>> = HashMap::new();
    for item in plan.generated() {
        if let Some(EndRef::FirstFrameOf { id }) = &item.end {
            let target = plan.items.iter().find(|i| i.id() == id);
            if let Some(PlanItem::Generate(target)) = target {
                if !out.iter().any(|o| o.id == target.id) {
                    waiting
                        .entry(target.id.clone())
                        .or_default()
                        .push(item.clone());
                    continue;
                }
            }
        }
        out.push(item.clone());
        if let Some(after) = waiting.remove(&item.id) {
            out.extend(after);
        }
    }
    out
}

/// How a clip is doing, for the status line (`percent`).
fn percent(p: &VideoProgress) -> String {
    match p.phase {
        VideoPhase::Queued => match p.ahead {
            Some(ahead) if ahead > 0 => format!("queued, {ahead} ahead"),
            _ => "queued".to_string(),
        },
        VideoPhase::Starting => "starting the model".to_string(),
        VideoPhase::Saving => "saving".to_string(),
        VideoPhase::Generating => match p.total_steps {
            Some(total) if total > 0 => {
                let step = f64::from(p.step.unwrap_or(0));
                format!("{}%", (step / f64::from(total) * 100.0 + 0.5).floor())
            }
            _ => "generating".to_string(),
        },
    }
}

/// The first or last frame of a clip, as `frameOf` in `pictures` takes it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Which {
    First,
    Last,
}

impl Which {
    fn name(self) -> &'static str {
        match self {
            Which::First => "first",
            Which::Last => "last",
        }
    }
}

/// A still of clip `id`'s first or last frame, in [`STILLS_DIR`]
/// (`frameOf`). An existing clip's first frame is the one the Keyframes
/// stage took, when it took one.
async fn frame_of(
    run: &GenerateRun,
    deps: &dyn GenerateDeps,
    id: &str,
    which: Which,
) -> Result<String, StageError> {
    let out = format!("{STILLS_DIR}/{id}-{}.png", which.name());
    match run.plan.items.iter().find(|i| i.id() == id) {
        Some(PlanItem::Existing(item)) => {
            if which == Which::First {
                if let Some(taken) = run.stills.get(&first_frame_id(&item.section)) {
                    return Ok(taken.clone());
                }
            }
            let at = match which {
                Which::First => FrameAt::Secs(item.in_secs.unwrap_or(0.0)),
                Which::Last => item.out_secs.map_or(FrameAt::Last, |o| {
                    FrameAt::Secs((o - 1.0 / f64::from(run.plan.fps)).max(0.0))
                }),
            };
            deps.still(&item.path, &out, at).await?;
        }
        _ => {
            let clip = run
                .clips
                .get(id)
                .and_then(|c| c.file.clone())
                .unwrap_or_else(|| clip_path(id, WEBM));
            let at = match which {
                Which::First => FrameAt::First,
                Which::Last => FrameAt::Last,
            };
            deps.still(&clip, &out, at).await?;
        }
    }
    Ok(out)
}

/// The picture a clip starts from, as a PNG in the episode folder; `None`
/// for none (`pictureOf` in `pictures`).
async fn start_picture(
    run: &GenerateRun,
    deps: &dyn GenerateDeps,
    start: &StartRef,
) -> Result<Option<String>, StageError> {
    Ok(match start {
        StartRef::Text => None,
        StartRef::Keyframe { section } | StartRef::Portrait { section } => {
            run.stills.get(section).cloned()
        }
        StartRef::UserImage { path } => Some(path.clone()),
        StartRef::LastFrameOf { id } => Some(frame_of(run, deps, id, Which::Last).await?),
    })
}

/// The picture a clip ends on, as a PNG in the episode folder; `None` for
/// none (`pictureOf` in `pictures`).
async fn end_picture(
    run: &GenerateRun,
    deps: &dyn GenerateDeps,
    end: Option<&EndRef>,
) -> Result<Option<String>, StageError> {
    Ok(match end {
        None => None,
        Some(EndRef::Reanchor { section, n }) => run
            .stills
            .get(&reanchor_id(section, *n))
            .or_else(|| run.stills.get(section))
            .cloned(),
        Some(EndRef::StartOf { start }) => start_picture(run, deps, start).await?,
        Some(EndRef::FirstFrameOf { id }) => Some(frame_of(run, deps, id, Which::First).await?),
    })
}

/// One clip to make: where it stands, and what to ask the server for (`Job`).
struct Job {
    item: GenerateItem,
    key: String,
    /// Where the stage is, for the status line.
    place: String,
    /// The seed to start with.
    seed: u64,
    /// A job an earlier run left in flight on the server.
    resume: Option<VideoJobHandle>,
    /// Changed to `LastFrame` when the server refuses to continue.
    mode: JoinMode,
    /// The picture it starts from, for the check.
    start: Option<String>,
    start_image: Option<CachedFile>,
    end_image: Option<CachedFile>,
    /// A speaking window's speech.
    audio: Option<CachedFile>,
    width: u32,
    height: u32,
    /// The kept clip a continuation goes on from.
    source: Option<Source>,
}

impl Job {
    /// The server is asked to keep the clip.
    fn keep_asked(&self, state: &RunState) -> bool {
        self.item.keep && !state.keep_refused
    }

    /// The request for the clip on `seed` (`request` in `prepare`).
    fn request(&self, seed: u64, plan_fps: u32, state: &RunState) -> VideoRequest {
        let item = &self.item;
        let mut req = VideoRequest {
            title: item.id.clone(),
            negative_prompt: item.negative_prompt.clone().unwrap_or_default(),
            width: self.width,
            height: self.height,
            fps: item.fps.unwrap_or(plan_fps),
            seed,
            keep: self.keep_asked(state),
            ..VideoRequest::default()
        };
        if let (JoinMode::Continue, Some(continues)) = (self.mode, &item.continues) {
            let negative = continuation_negative(&item.prompt, item.negative_prompt.as_deref());
            if let Some(negative) = negative.filter(|n| !n.is_empty()) {
                req.negative_prompt = negative;
            }
            let held = self
                .source
                .as_ref()
                .map_or(HeldSpeech::Unknown, |s| s.held.clone());
            req.prompt = continuation_prompt(&item.prompt, &held);
            req.frames = item.frames;
            req.continue_from = Some(ContinueFrom {
                job_id: self
                    .source
                    .as_ref()
                    .map(|s| s.job_id.clone())
                    .unwrap_or_default(),
                overlap_frames: continues.overlap_frames,
            });
            return req;
        }
        req.prompt = item.prompt.clone();
        req.frames = fallback_frames(item);
        req.start_image = self.start_image.clone();
        req.end_image = self.end_image.clone();
        req.follow_audio = self.audio.is_some();
        req.audio = self.audio.clone();
        req
    }
}

/// A made clip (`Made`).
struct Made {
    result: VideoResult,
    /// The server job that made it, which a kept clip is continued from.
    handle: Option<VideoJobHandle>,
}

/// What `on` heard while one request ran: the server's job, and the
/// progress entry that says so.
#[derive(Default)]
struct Watch {
    sent: Mutex<Option<VideoJobHandle>>,
    handed: Mutex<Option<ClipProgress>>,
}

impl Watch {
    /// Put the running entry `on` made into the run's clips.
    fn apply(&self, run: &mut GenerateRun, id: &str) {
        if let Some(entry) = self.handed.lock_or_recover().take() {
            run.clips.insert(id.to_string(), entry);
        }
    }

    fn sent(&self) -> Option<VideoJobHandle> {
        self.sent.lock_or_recover().clone()
    }
}

/// The `onProgress` and `onHandle` of a request (`opts` in `makeClip`): the
/// status line, and the job saved as running so a later run can follow it.
fn watcher<'a>(
    job: &'a Job,
    seed: u64,
    clips: &'a BTreeMap<String, ClipProgress>,
    deps: &'a dyn GenerateDeps,
    watch: &'a Watch,
) -> impl Fn(VideoUpdate) + Send + Sync + 'a {
    move |update| match update {
        VideoUpdate::Progress(p) => deps.status(&format!("{} — {}", job.place, percent(&p))),
        VideoUpdate::Handed(handle) => {
            let entry = ClipProgress {
                handle: Some(handle.clone()),
                seed: Some(seed),
                continued: (job.mode == JoinMode::Continue).then_some(true),
                ..ClipProgress::new(job.key.clone(), StepStatus::Running)
            };
            *watch.sent.lock_or_recover() = Some(handle);
            let mut snapshot = clips.clone();
            snapshot.insert(job.item.id.clone(), entry.clone());
            *watch.handed.lock_or_recover() = Some(entry);
            deps.save_progress_soon(snapshot);
        }
    }
}

/// Make one clip (`makeClip`): follow its job if one is in flight, else
/// make it, once more on a new seed. A continuation the server refuses, or
/// that fails twice, is made from the last frame instead.
async fn make_clip(
    job: &mut Job,
    run: &mut GenerateRun,
    deps: &dyn GenerateDeps,
    state: &mut RunState,
) -> Result<Made, StageError> {
    let id = job.item.id.clone();
    let fps = run.plan.fps;
    if let Some(handle) = job.resume.clone() {
        let watch = Watch::default();
        let res = {
            let req = job.request(job.seed, fps, state);
            let on = watcher(job, job.seed, &run.clips, deps, &watch);
            deps.resume(&handle, &req, &on).await
        };
        watch.apply(run, &id);
        match res {
            Ok(result) => {
                return Ok(Made {
                    result,
                    handle: Some(handle),
                })
            }
            Err(e) if e.kind == VideoErrorKind::Cancelled => return Err(StageError::Cancelled),
            // The server no longer has it: make it again.
            Err(_) => {
                let pending = ClipProgress {
                    seed: Some(job.seed),
                    ..ClipProgress::new(job.key.clone(), StepStatus::Pending)
                };
                run.clips.insert(id.clone(), pending);
            }
        }
    }
    let mut seed = job.seed;
    let mut waits = 0;
    let mut attempt = 0;
    loop {
        let watch = Watch::default();
        let res = {
            let req = job.request(seed, fps, state);
            let on = watcher(job, seed, &run.clips, deps, &watch);
            deps.generate(&req, &on).await
        };
        watch.apply(run, &id);
        let e = match res {
            Ok(result) => {
                return Ok(Made {
                    result,
                    handle: watch.sent(),
                })
            }
            Err(e) if e.kind == VideoErrorKind::Cancelled => return Err(StageError::Cancelled),
            Err(e) => e,
        };
        let why = e.message.clone();
        let keep_asked = job.keep_asked(state);
        if degrade(&mut job.mode, &job.place, keep_asked, &e, state, deps) {
            continue;
        }
        // The model couldn't load (another holds the GPU): a new seed won't
        // help. Wait and send the same request again, a few times.
        if could_not_start(&why) {
            if waits >= START_WAITS {
                let pending = ClipProgress {
                    seed: Some(seed),
                    ..ClipProgress::new(job.key.clone(), StepStatus::Pending)
                };
                run.clips.insert(id.clone(), pending);
                deps.save_progress(&run.clips).await?;
                return Err(StageError::Failed(format!(
                    "The video server could not start the model for clip {id} after {} tries: {why}",
                    START_WAITS + 1
                )));
            }
            waits += 1;
            deps.status(&format!(
                "{} — the server could not start the model; trying again in a minute",
                job.place
            ));
            deps.pause(START_WAIT_MS).await?;
            continue;
        }
        if attempt >= 1 && job.mode == JoinMode::Continue {
            // Twice on the continuation: two more tries from the last frame.
            job.mode = JoinMode::LastFrame;
            deps.status(&format!(
                "{} — continuing failed twice; starting from its last frame",
                job.place
            ));
            attempt = 0;
            seed = deps.seed();
            continue;
        }
        if attempt >= 1 {
            let failed = ClipProgress {
                seed: Some(seed),
                ..ClipProgress::new(job.key.clone(), StepStatus::Failed)
            };
            run.clips.insert(id.clone(), failed);
            deps.save_progress(&run.clips).await?;
            return Err(StageError::Failed(format!("Clip {id} failed twice: {why}")));
        }
        seed = deps.seed();
        attempt += 1;
    }
}

/// A clip made, saved and checked.
struct Checked {
    made: Made,
    file: String,
    check: Option<ClipCheck>,
}

/// Make a clip and keep it (`makeChecked`); with a check, a clip that fails
/// is made once more on a new seed and checked again. A second failure
/// keeps the newer clip, flagged: a long run never stalls on a judgement.
async fn make_checked(
    job: &mut Job,
    run: &mut GenerateRun,
    deps: &dyn GenerateDeps,
    state: &mut RunState,
) -> Result<Checked, StageError> {
    let keyframe = if job.item.join.is_some() {
        None
    } else {
        run.stills.get(&job.item.section).cloned()
    };
    let against = CheckAgainst {
        start: job.start.clone(),
        keyframe: if keyframe == job.start {
            None
        } else {
            keyframe
        },
    };
    let mut made = make_clip(job, run, deps, state).await?;
    let mut file = clip_path(&job.item.id, &made.result.mime);
    deps.save_clip(&made.result.hash, &file).await?;
    let mut check = deps.check(&job.item, &file, &against).await;
    if let Some(failed) = check.as_ref().filter(|c| !c.ok) {
        deps.status(&format!(
            "{} — the check failed ({}); making it again",
            job.place,
            failed.problem.as_deref().unwrap_or_default()
        ));
        // The one it replaces won't be continued.
        if made.result.kept {
            if let Some(handle) = &made.handle {
                deps.release(handle).await;
            }
        }
        // The same job, so a continuation the server refused stays a last-frame start.
        job.seed = deps.seed();
        job.resume = None;
        made = make_clip(job, run, deps, state).await?;
        file = clip_path(&job.item.id, &made.result.mime);
        deps.save_clip(&made.result.hash, &file).await?;
        check = deps.check(&job.item, &file, &against).await;
    }
    Ok(Checked { made, file, check })
}

/// The seed a clip starts with (`seedFor`): a redo's new one, the one it
/// had, the spec's, or a new one.
fn seed_for(
    item: &GenerateItem,
    was: Option<&ClipProgress>,
    fresh: bool,
    redo: bool,
    deps: &dyn GenerateDeps,
) -> u64 {
    // A redo asked for gets a new seed, even where the spec names one.
    if redo {
        return deps.seed();
    }
    if let Some(seed) = was.and_then(|w| w.seed).filter(|_| !fresh) {
        return seed;
    }
    item.seed.unwrap_or_else(|| deps.seed())
}

/// Where a clip stands as the stage reaches it (`at` in `prepare`).
struct At {
    key: String,
    place: String,
    was: Option<ClipProgress>,
    redo: bool,
}

/// A clip's request, with its pictures cached once (`prepare`): a missing
/// one is not the model failing.
async fn prepare(
    item: &GenerateItem,
    at: At,
    run: &GenerateRun,
    deps: &dyn GenerateDeps,
    state: &RunState,
) -> Result<Job, StageError> {
    let start = start_picture(run, deps, &item.start).await?;
    let end = end_picture(run, deps, item.end.as_ref()).await?;
    let start_image = match &start {
        Some(rel) => Some(deps.cache_image(rel).await?),
        None => None,
    };
    let end_image = match &end {
        Some(rel) => Some(deps.cache_image(rel).await?),
        None => None,
    };
    // A speaking window: its speech, and the speaking instance's size and rate.
    let audio = match &item.audio {
        Some(a) => Some(deps.cache_audio(&a.out).await?),
        None => None,
    };
    let (width, height) = match (&audio, run.plan.speaking_size) {
        (Some(_), Some(size)) => (size.width, size.height),
        _ => (run.plan.width, run.plan.height),
    };
    let was = at.was.as_ref();
    let fresh = at.redo || was.map(|w| &w.key) != Some(&at.key);
    let in_flight = was
        .filter(|w| !fresh && w.status == StepStatus::Running)
        .and_then(|w| w.handle.clone());
    let source = source_of(item, run, state);
    // A job in flight is followed as it was sent.
    let continues = if in_flight.is_some() {
        was.and_then(|w| w.continued).unwrap_or(false)
    } else {
        source.is_some()
    };
    Ok(Job {
        item: item.clone(),
        seed: seed_for(item, was, fresh, at.redo, deps),
        key: at.key,
        place: at.place,
        resume: in_flight,
        mode: if continues {
            JoinMode::Continue
        } else {
            JoinMode::LastFrame
        },
        start,
        start_image,
        end_image,
        audio,
        width,
        height,
        source,
    })
}

/// A made clip's progress (`doneEntry`): where it is, how it was made, and
/// whether the server keeps it.
fn done_entry(key: &str, checked: Checked, secs: f64) -> ClipProgress {
    let Checked { made, file, check } = checked;
    let result = made.result;
    ClipProgress {
        file: Some(file),
        // The TS's `result.seed ?? made.seed`: a result always has its seed.
        seed: Some(result.seed),
        has_audio: Some(result.has_audio),
        secs: Some(secs),
        check,
        continued: result.continued.then_some(true),
        kept: made.handle.filter(|_| result.kept),
        held: result.held,
        ..ClipProgress::new(key, StepStatus::Done)
    }
}

/// `k + 1 of N clips made.`, with the time left once it is known
/// (`progressLine`).
fn progress_line(plan: &ClipPlan, order: &[GenerateItem], k: usize, secs: f64) -> String {
    let rest = ClipPlan {
        items: order[k + 1..]
            .iter()
            .cloned()
            .map(PlanItem::Generate)
            .collect(),
        ..plan.clone()
    };
    let left = estimate_run(&rest, Some(secs), None);
    let time = match left.minutes {
        Some(m) if left.clips > 0 => format!(" About {m} min left."),
        _ => String::new(),
    };
    format!("{} of {} clips made.{time}", k + 1, order.len())
}

/// What to do after a section's first clip, when the user was asked.
enum After {
    /// Make it again on a new seed.
    Again,
    /// Hand the redo back to the caller.
    Redo(GenerateOutcome),
}

/// Attended, after a section's first clip (`askAfter`): `None` to go on,
/// `Again` for a new seed, or a redo.
async fn ask_after(
    item: &GenerateItem,
    result: &VideoResult,
    deps: &dyn GenerateDeps,
) -> Result<Option<After>, StageError> {
    if !item.id.ends_with("-01") || item.join.is_some() {
        return Ok(None);
    }
    match deps.ask(item, result).await {
        None | Some(Answer::Continue) => Ok(None),
        Some(Answer::Stop) => Err(StageError::Cancelled),
        Some(Answer::Redo(note)) => {
            let note = note.trim();
            Ok(Some(if note.is_empty() {
                After::Again
            } else {
                After::Redo(GenerateOutcome::Redo {
                    section: item.section.clone(),
                    note: note.to_string(),
                })
            }))
        }
    }
}

/// Run the plan's clips (`runGenerate`): what was made, or a redo the user
/// asked for.
pub async fn run_generate(
    run: &mut GenerateRun,
    deps: &dyn GenerateDeps,
    cancel: &CancellationToken,
) -> Result<GenerateOutcome, StageError> {
    let order = make_order(&run.plan);
    let (mut made, mut kept) = (0usize, 0usize);
    let mut secs_per_clip: Option<f64> = None;
    let mut reseed: HashSet<String> = HashSet::new();
    let mut state = RunState::default();

    let mut k = 0;
    while k < order.len() {
        let item = &order[k];
        if cancel.is_cancelled() {
            return Err(StageError::Cancelled);
        }
        let key = run.keys.get(&item.id).cloned().unwrap_or_default();
        let was = run.clips.get(&item.id).cloned();
        if let Some(file) = was
            .as_ref()
            .filter(|w| w.status == StepStatus::Done && w.key == key)
            .and_then(|w| w.file.as_deref())
        {
            if deps.exists(file).await {
                kept += 1;
                k += 1;
                continue;
            }
        }
        let what = match item.join {
            Some(j) => format!("join {j}"),
            None => format!("section {}", item.section),
        };
        let place = format!("clip {} of {} — {what}", k + 1, order.len());
        deps.status(&format!("{place} — preparing"));
        let at = At {
            key: key.clone(),
            place,
            was,
            redo: reseed.contains(&item.id),
        };
        let mut job = prepare(item, at, run, deps, &state).await?;
        let began = deps.now_ms();
        let checked = make_checked(&mut job, run, deps, &mut state).await?;
        let secs = deps.now_ms().saturating_sub(began) as f64 / 1000.0;
        let result = checked.made.result.clone();
        run.clips
            .insert(item.id.clone(), done_entry(&key, checked, secs));
        // Its source is followed now: the server need not keep it.
        if let Some(continues) = &item.continues {
            release(run, &continues.id, deps).await;
        }
        deps.save_progress(&run.clips).await?;
        made += 1;
        let per = *secs_per_clip.get_or_insert(secs);
        deps.status(&progress_line(&run.plan, &order, k, per));
        match ask_after(item, &result, deps).await? {
            Some(After::Again) => {
                reseed.insert(item.id.clone());
                run.clips.remove(&item.id);
                made -= 1;
            }
            Some(After::Redo(outcome)) => return Ok(outcome),
            None => k += 1,
        }
    }
    // Nothing more continues from what is still kept.
    let ids: Vec<String> = run.clips.keys().cloned().collect();
    for id in ids {
        release(run, &id, deps).await;
    }
    deps.save_progress(&run.clips).await?;
    Ok(GenerateOutcome::Done {
        made,
        kept,
        secs_per_clip,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeSet, VecDeque};
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::super::plan::plan_clips;
    use super::super::progress::item_keys;
    use super::super::speaking::Speaking;
    use super::super::spec::{GeneratedSection, Section, SequenceSpec};
    use super::super::test_specs::*;
    use super::*;

    /// What the fake saw.
    #[derive(Default)]
    struct Log {
        requests: Vec<VideoRequest>,
        resumed: Vec<String>,
        stills: Vec<(String, String, FrameAt)>,
        saved: Vec<String>,
        disk: BTreeSet<String>,
        paused: Vec<u64>,
        released: Vec<String>,
        asked: Vec<String>,
        checked: Vec<(String, Option<String>, Option<String>)>,
        clock: u64,
        seeds: u64,
    }

    type Refuse = Box<dyn Fn(&VideoRequest) -> Option<VideoError> + Send + Sync>;
    type Verdict = Box<dyn Fn(&GenerateItem) -> ClipCheck + Send + Sync>;

    /// A video server and episode folder that record what they are asked.
    struct Fake {
        log: Mutex<Log>,
        /// Requests that fail with `out of memory` before one is made.
        failures: Mutex<u32>,
        seed: Box<dyn Fn(&Log) -> u64 + Send + Sync>,
        /// A refusal for a request, once its job is handed back.
        refuse: Option<Refuse>,
        resume_fails: bool,
        cache_image_fails: Option<String>,
        /// Attended: the answers, in order.
        answers: Option<Mutex<VecDeque<Answer>>>,
        check: Option<Verdict>,
    }

    impl Default for Fake {
        fn default() -> Self {
            Self {
                log: Mutex::new(Log::default()),
                failures: Mutex::new(0),
                seed: Box::new(|_| 4242),
                refuse: None,
                resume_fails: false,
                cache_image_fails: None,
                answers: None,
                check: None,
            }
        }
    }

    impl Fake {
        fn log(&self) -> std::sync::MutexGuard<'_, Log> {
            self.log.lock_or_recover()
        }

        fn titles(&self) -> Vec<String> {
            self.log()
                .requests
                .iter()
                .map(|r| r.title.clone())
                .collect()
        }

        fn request(&self, title: &str) -> VideoRequest {
            let log = self.log();
            let found = log.requests.iter().find(|r| r.title == title);
            found.cloned().expect("no such request")
        }
    }

    fn handle(id: &str) -> VideoJobHandle {
        VideoJobHandle {
            backend: "llama-toolchest".into(),
            base_url: "b".into(),
            id: id.into(),
            model: "ltx".into(),
            ..VideoJobHandle::default()
        }
    }

    fn result(req: &VideoRequest) -> VideoResult {
        let mut hash = req.title.clone();
        while hash.len() < 64 {
            hash.push('0');
        }
        VideoResult {
            hash,
            mime: WEBM.into(),
            width: req.width,
            height: req.height,
            frames: req.frames,
            fps: f64::from(req.fps),
            seed: req.seed,
            model: "ltx".into(),
            has_audio: true,
            kept: req.keep,
            continued: req.continue_from.is_some(),
            ..VideoResult::default()
        }
    }

    fn rejected(message: &str) -> VideoError {
        VideoError::new(VideoErrorKind::Rejected, message)
    }

    #[async_trait]
    impl GenerateDeps for Fake {
        async fn generate(
            &self,
            req: &VideoRequest,
            on: &(dyn Fn(VideoUpdate) + Send + Sync),
        ) -> Result<VideoResult, VideoError> {
            on(VideoUpdate::Handed(handle(&format!("job-{}", req.title))));
            if let Some(e) = self.refuse.as_ref().and_then(|r| r(req)) {
                return Err(e);
            }
            {
                let mut failures = self.failures.lock_or_recover();
                if *failures > 0 {
                    *failures -= 1;
                    return Err(rejected("out of memory"));
                }
            }
            let mut log = self.log();
            log.requests.push(req.clone());
            log.clock += 240_000;
            Ok(result(req))
        }

        async fn resume(
            &self,
            handle: &VideoJobHandle,
            req: &VideoRequest,
            _on: &(dyn Fn(VideoUpdate) + Send + Sync),
        ) -> Result<VideoResult, VideoError> {
            if self.resume_fails {
                return Err(rejected("not found"));
            }
            self.log().resumed.push(handle.id.clone());
            Ok(result(req))
        }

        async fn cache_image(&self, rel: &str) -> Result<CachedFile, String> {
            if let Some(e) = &self.cache_image_fails {
                return Err(e.clone());
            }
            Ok(CachedFile {
                name: rel.into(),
                hash: format!("hash:{rel}"),
            })
        }

        async fn cache_audio(&self, rel: &str) -> Result<CachedFile, String> {
            Ok(CachedFile {
                name: rel.into(),
                hash: format!("audio:{rel}"),
            })
        }

        async fn still(&self, clip: &str, out: &str, at: FrameAt) -> Result<(), String> {
            self.log().stills.push((clip.into(), out.into(), at));
            Ok(())
        }

        async fn save_clip(&self, _hash: &str, rel: &str) -> Result<(), String> {
            let mut log = self.log();
            log.saved.push(rel.into());
            log.disk.insert(rel.into());
            Ok(())
        }

        async fn exists(&self, rel: &str) -> bool {
            self.log().disk.contains(rel)
        }

        async fn save_progress(&self, _: &BTreeMap<String, ClipProgress>) -> Result<(), String> {
            Ok(())
        }

        fn save_progress_soon(&self, _: BTreeMap<String, ClipProgress>) {}

        async fn release(&self, handle: &VideoJobHandle) {
            self.log().released.push(handle.id.clone());
        }

        fn status(&self, _: &str) {}

        async fn ask(&self, item: &GenerateItem, _: &VideoResult) -> Option<Answer> {
            let answers = self.answers.as_ref()?;
            self.log().asked.push(item.id.clone());
            answers.lock_or_recover().pop_front()
        }

        async fn check(
            &self,
            item: &GenerateItem,
            _clip: &str,
            against: &CheckAgainst,
        ) -> Option<ClipCheck> {
            let verdict = self.check.as_ref()?;
            self.log().checked.push((
                item.id.clone(),
                against.start.clone(),
                against.keyframe.clone(),
            ));
            Some(verdict(item))
        }

        fn seed(&self) -> u64 {
            let mut log = self.log();
            let seed = (self.seed)(&log);
            log.seeds += 1;
            seed
        }

        fn now_ms(&self) -> u64 {
            self.log().clock
        }

        async fn pause(&self, ms: u64) -> Result<(), StageError> {
            self.log().paused.push(ms);
            Ok(())
        }
    }

    fn generated(spec: &mut SequenceSpec, k: usize) -> &mut GeneratedSection {
        match &mut spec.sections[k] {
            Section::Generated(g) => g,
            _ => panic!("not generated"),
        }
    }

    fn stills(ids: &[&str]) -> BTreeMap<String, String> {
        ids.iter()
            .map(|id| (id.to_string(), format!("keyframes/{id}.png")))
            .collect()
    }

    fn run_of(spec: &SequenceSpec, clips: BTreeMap<String, ClipProgress>) -> GenerateRun {
        let plan = plan_clips(spec, &ltx_model(), true, None);
        GenerateRun {
            keys: item_keys(spec, &plan),
            plan,
            clips,
            stills: stills(&[
                "snow",
                "forest",
                "snow-r2",
                "snow-r6",
                "snow-r12",
                "forest-r6",
                "forest-r12",
            ]),
        }
    }

    /// The fox spec, short: two clips of snow, a transition, one of forest.
    fn short_fox() -> SequenceSpec {
        let mut spec = fox_spec();
        generated(&mut spec, 0).seconds = 10.0;
        generated(&mut spec, 1).seconds = 5.0;
        spec.reanchor_every = 2;
        spec
    }

    async fn run(run: &mut GenerateRun, fake: &Fake) -> Result<GenerateOutcome, StageError> {
        run_generate(run, fake, &CancellationToken::new()).await
    }

    fn start_name(req: &VideoRequest) -> Option<&str> {
        req.start_image.as_ref().map(|i| i.name.as_str())
    }

    fn end_name(req: &VideoRequest) -> Option<&str> {
        req.end_image.as_ref().map(|i| i.name.as_str())
    }

    #[tokio::test]
    async fn makes_each_speaking_window_from_the_portrait_with_its_speech_and_no_length() {
        let mut spec = presenter_spec();
        generated(&mut spec, 0).seconds = 5.0;
        generated(&mut spec, 2).seconds = 5.0;
        let speaking = Speaking {
            limits: s2v_10s(),
            speech: None,
        };
        let plan = plan_clips(&spec, &ltx_model(), true, Some(&speaking));
        let mut r = GenerateRun {
            keys: item_keys(&spec, &plan),
            plan,
            clips: BTreeMap::new(),
            stills: stills(&["snow", "host", "forest"]),
        };
        let fake = Fake::default();
        run(&mut r, &fake).await.unwrap();
        let win = fake.request("host-01");
        assert_eq!((win.width, win.height, win.fps), (832, 480, 16));
        assert!(win.follow_audio);
        assert_eq!(
            win.audio,
            Some(CachedFile {
                name: "narration/host-win-01.wav".into(),
                hash: "audio:narration/host-win-01.wav".into()
            })
        );
        assert_eq!(start_name(&win), Some("keyframes/host.png"));
        assert_eq!(win.end_image, None);
        // The forest after it isn't chained from the window: it opens on its keyframe.
        let forest = fake.request("forest-01");
        assert_eq!(start_name(&forest), Some("keyframes/forest.png"));
    }

    #[tokio::test]
    async fn chains_each_clip_from_the_last_frame_of_the_one_before_with_end_pictures() {
        let mut r = run_of(&short_fox(), BTreeMap::new());
        let fake = Fake::default();
        let out = run(&mut r, &fake).await.unwrap();
        assert_eq!(
            out,
            GenerateOutcome::Done {
                made: 4,
                kept: 0,
                secs_per_clip: Some(240.0)
            }
        );
        assert_eq!(fake.titles(), ["snow-01", "snow-02", "join-1", "forest-01"]);
        let log = fake.log();
        let [a, b, join, forest] = &log.requests[..] else {
            panic!("four requests");
        };
        assert_eq!(start_name(a), Some("keyframes/snow.png"));
        assert_eq!(a.end_image, None);
        // The continuation starts from snow-01's true last frame, and re-anchors.
        assert_eq!(
            log.stills[0],
            (
                clip_path("snow-01", WEBM),
                ".haruspex/stills/snow-01-last.png".to_string(),
                FrameAt::Last
            )
        );
        assert_eq!(start_name(b), Some(".haruspex/stills/snow-01-last.png"));
        assert_eq!(end_name(b), Some("keyframes/snow-r2.png"));
        // The transition runs from snow's last frame to the forest keyframe.
        assert_eq!(start_name(join), Some(".haruspex/stills/snow-02-last.png"));
        assert_eq!(end_name(join), Some("keyframes/forest.png"));
        assert_eq!(start_name(forest), Some("keyframes/forest.png"));
        assert_eq!((a.width, a.height, a.fps, a.frames), (1280, 704, 24, 121));
        assert_eq!(
            log.saved,
            [
                "generated/snow-01.webm",
                "generated/snow-02.webm",
                "generated/join-1.webm",
                "generated/forest-01.webm"
            ]
        );
        let snow2 = &r.clips["snow-02"];
        assert_eq!(snow2.status, StepStatus::Done);
        assert_eq!(snow2.has_audio, Some(true));
        assert_eq!(snow2.seed, Some(4242));
        assert_eq!(snow2.secs, Some(240.0));
    }

    #[tokio::test]
    async fn starts_at_the_first_clip_not_made() {
        let mut r = run_of(&fox_spec(), BTreeMap::new());
        let fake = Fake::default();
        run(&mut r, &fake).await.unwrap();
        let made = fake.log().requests.len();
        // Five done and on disk; the rest gone.
        let order: Vec<String> = make_order(&r.plan).into_iter().map(|i| i.id).collect();
        for id in &order[5..] {
            r.clips.remove(id);
        }
        fake.log().requests.clear();
        let out = run(&mut r, &fake).await.unwrap();
        let GenerateOutcome::Done {
            made: now, kept, ..
        } = out
        else {
            panic!("not done");
        };
        assert_eq!((now, kept), (made - 5, 5));
        assert_eq!(fake.log().requests[0].title, order[5]);
    }

    #[tokio::test]
    async fn follows_a_job_that_was_in_flight_instead_of_starting_it_again() {
        let first = run_of(&short_fox(), BTreeMap::new());
        let mut clips = BTreeMap::new();
        clips.insert(
            "snow-01".to_string(),
            ClipProgress {
                file: Some(clip_path("snow-01", WEBM)),
                seed: Some(1),
                ..ClipProgress::new(first.keys["snow-01"].clone(), StepStatus::Done)
            },
        );
        clips.insert(
            "snow-02".to_string(),
            ClipProgress {
                seed: Some(9),
                handle: Some(handle("job-77")),
                ..ClipProgress::new(first.keys["snow-02"].clone(), StepStatus::Running)
            },
        );
        let fake = Fake::default();
        fake.log().disk.insert(clip_path("snow-01", WEBM));
        let mut r = GenerateRun { clips, ..first };
        run(&mut r, &fake).await.unwrap();
        assert_eq!(fake.log().resumed, ["job-77"]);
        assert_eq!(fake.titles(), ["join-1", "forest-01"]);
        assert_eq!(r.clips["snow-02"].status, StepStatus::Done);
        assert_eq!(r.clips["snow-02"].seed, Some(9));
    }

    #[tokio::test]
    async fn makes_a_clip_again_when_the_server_no_longer_has_its_job() {
        let first = run_of(&short_fox(), BTreeMap::new());
        let mut clips = BTreeMap::new();
        clips.insert(
            "snow-01".to_string(),
            ClipProgress {
                seed: Some(9),
                handle: Some(handle("gone")),
                ..ClipProgress::new(first.keys["snow-01"].clone(), StepStatus::Running)
            },
        );
        let fake = Fake {
            resume_fails: true,
            ..Fake::default()
        };
        let mut r = GenerateRun { clips, ..first };
        run(&mut r, &fake).await.unwrap();
        let req = fake.log().requests[0].clone();
        assert_eq!((req.title.as_str(), req.seed), ("snow-01", 9));
    }

    #[tokio::test]
    async fn retries_a_failed_clip_once_on_a_new_seed_then_fails_naming_it() {
        let fake = Fake {
            failures: Mutex::new(1),
            seed: Box::new(|_| 77),
            ..Fake::default()
        };
        let mut r = run_of(&short_fox(), BTreeMap::new());
        run(&mut r, &fake).await.unwrap();
        let req = fake.log().requests[0].clone();
        assert_eq!((req.title.as_str(), req.seed), ("snow-01", 77));

        let fake = Fake {
            failures: Mutex::new(2),
            ..Fake::default()
        };
        let mut again = run_of(&short_fox(), BTreeMap::new());
        let err = run(&mut again, &fake).await.unwrap_err();
        assert_eq!(
            err,
            StageError::Failed("Clip snow-01 failed twice: out of memory".into())
        );
        assert_eq!(again.clips["snow-01"].status, StepStatus::Failed);
    }

    #[tokio::test]
    async fn asks_after_each_sections_first_clip_and_redoes_it_on_a_new_seed() {
        let answers = [
            Answer::Redo(String::new()),
            Answer::Continue,
            Answer::Continue,
        ];
        let fake = Fake {
            seed: Box::new(|log| 100 + log.seeds),
            answers: Some(Mutex::new(answers.into_iter().collect())),
            ..Fake::default()
        };
        let mut r = run_of(&short_fox(), BTreeMap::new());
        run(&mut r, &fake).await.unwrap();
        let log = fake.log();
        assert_eq!(log.asked, ["snow-01", "snow-01", "forest-01"]);
        let made: Vec<(&str, u64)> = log
            .requests
            .iter()
            .map(|r| (r.title.as_str(), r.seed))
            .collect();
        assert_eq!(
            made,
            [
                ("snow-01", 100),
                ("snow-01", 101),
                ("snow-02", 102),
                ("join-1", 103),
                ("forest-01", 104)
            ]
        );
    }

    #[tokio::test]
    async fn hands_a_redo_with_a_note_back_to_the_caller_and_stops_when_asked() {
        let asking = |answer: Answer| Fake {
            answers: Some(Mutex::new(std::iter::repeat_n(answer, 4).collect())),
            ..Fake::default()
        };
        let mut r = run_of(&short_fox(), BTreeMap::new());
        let redo = run(&mut r, &asking(Answer::Redo("slower".into())))
            .await
            .unwrap();
        assert_eq!(
            redo,
            GenerateOutcome::Redo {
                section: "snow".into(),
                note: "slower".into()
            }
        );
        let mut r = run_of(&short_fox(), BTreeMap::new());
        let stopped = run(&mut r, &asking(Answer::Stop)).await;
        assert_eq!(stopped, Err(StageError::Cancelled));
    }

    #[test]
    fn makes_a_transition_that_ends_on_a_clip_made_from_text_after_that_clip() {
        let plan = plan_clips(&short_fox(), &ltx_model(), false, None);
        let ids: Vec<String> = make_order(&plan).into_iter().map(|i| i.id).collect();
        assert_eq!(ids, ["snow-01", "snow-02", "forest-01", "join-1"]);
    }

    #[tokio::test]
    async fn stops_at_once_on_a_missing_picture_without_spending_a_retry_on_the_model() {
        let fake = Fake {
            cache_image_fails: Some("keyframes/snow.png is missing.".into()),
            ..Fake::default()
        };
        let mut r = run_of(&short_fox(), BTreeMap::new());
        let err = run(&mut r, &fake).await.unwrap_err();
        assert_eq!(
            err,
            StageError::Failed("keyframes/snow.png is missing.".into())
        );
        assert!(fake.log().requests.is_empty());
    }

    fn ok() -> ClipCheck {
        ClipCheck {
            ok: true,
            problem: None,
        }
    }

    fn failed(problem: &str) -> ClipCheck {
        ClipCheck {
            ok: false,
            problem: Some(problem.into()),
        }
    }

    #[tokio::test]
    async fn checks_each_clip_making_a_failing_one_again_before_the_next_chains_from_it() {
        let verdicts = Mutex::new(VecDeque::from([failed("a wolf, not a fox"), ok()]));
        let fake = Fake {
            seed: Box::new(|log| 900 + log.requests.len() as u64),
            check: Some(Box::new(move |_| {
                verdicts.lock_or_recover().pop_front().unwrap_or_else(ok)
            })),
            ..Fake::default()
        };
        let mut r = run_of(&short_fox(), BTreeMap::new());
        run(&mut r, &fake).await.unwrap();
        // snow-01 twice (fail, then pass), then the rest once each.
        assert_eq!(
            fake.titles(),
            ["snow-01", "snow-01", "snow-02", "join-1", "forest-01"]
        );
        let log = fake.log();
        assert_eq!(log.requests[1].seed, 901);
        let against = |id: &str, start: &str, keyframe: Option<&str>| {
            (
                id.to_string(),
                Some(start.to_string()),
                keyframe.map(str::to_string),
            )
        };
        assert_eq!(
            log.checked[0],
            against("snow-01", "keyframes/snow.png", None)
        );
        assert_eq!(
            log.checked[2],
            against(
                "snow-02",
                ".haruspex/stills/snow-01-last.png",
                Some("keyframes/snow.png")
            )
        );
        // A transition is checked against where it started, not a section keyframe.
        assert_eq!(
            log.checked[3],
            against("join-1", ".haruspex/stills/snow-02-last.png", None)
        );
        assert_eq!(r.clips["snow-01"].check, Some(ok()));
    }

    #[tokio::test]
    async fn keeps_a_clip_that_fails_twice_flagged_and_goes_on() {
        let fake = Fake {
            check: Some(Box::new(|item| {
                if item.id == "snow-02" {
                    failed("a jump")
                } else {
                    ok()
                }
            })),
            ..Fake::default()
        };
        let mut r = run_of(&short_fox(), BTreeMap::new());
        let out = run(&mut r, &fake).await.unwrap();
        assert!(matches!(out, GenerateOutcome::Done { .. }));
        let twice = fake.titles().iter().filter(|t| *t == "snow-02").count();
        assert_eq!(twice, 2);
        assert_eq!(r.clips["snow-02"].status, StepStatus::Done);
        assert_eq!(r.clips["snow-02"].check, Some(failed("a jump")));
        assert_eq!(r.clips["forest-01"].status, StepStatus::Done);
    }

    #[tokio::test]
    async fn makes_each_clip_once_when_there_is_no_check() {
        let fake = Fake::default();
        let mut r = run_of(&short_fox(), BTreeMap::new());
        run(&mut r, &fake).await.unwrap();
        assert_eq!(fake.log().requests.len(), 4);
        assert_eq!(r.clips["snow-01"].check, None);
    }

    const VRAM: &str = "llama-toolchest: starting the backend: not enough VRAM on GPU 0";

    #[tokio::test]
    async fn waits_for_a_model_the_server_could_not_start_with_the_same_seed_before_failing() {
        let refusals = AtomicU32::new(2);
        let fake = Fake {
            refuse: Some(Box::new(move |_| {
                let left = refusals.load(Ordering::SeqCst);
                (left > 0).then(|| {
                    refusals.store(left - 1, Ordering::SeqCst);
                    rejected(VRAM)
                })
            })),
            ..Fake::default()
        };
        let mut r = run_of(&short_fox(), BTreeMap::new());
        run(&mut r, &fake).await.unwrap();
        let log = fake.log();
        assert_eq!(log.paused, [60_000, 60_000]);
        // The clip was made on the seed it started with: waits are not retries.
        let first = &log.requests[0];
        assert_eq!((first.title.as_str(), first.seed), ("snow-01", 4242));
        assert_eq!(r.clips["snow-01"].status, StepStatus::Done);
    }

    #[tokio::test]
    async fn gives_up_on_a_model_that_never_starts_leaving_the_clip_to_make_next_time() {
        let fake = Fake {
            refuse: Some(Box::new(|_| Some(rejected(VRAM)))),
            ..Fake::default()
        };
        let mut r = run_of(&short_fox(), BTreeMap::new());
        let err = run(&mut r, &fake).await.unwrap_err().to_string();
        assert!(
            err.contains("could not start the model for clip snow-01 after 4 tries"),
            "{err}"
        );
        assert_eq!(fake.log().paused.len(), 3);
        assert_eq!(r.clips["snow-01"].status, StepStatus::Pending);
    }

    /// Ten seconds of snow, no re-anchors: three clips on LTX-2.5.
    fn snow_run(clips: BTreeMap<String, ClipProgress>) -> GenerateRun {
        let mut spec = fox_spec();
        spec.sections.truncate(1);
        generated(&mut spec, 0).seconds = 10.0;
        spec.joins.clear();
        spec.reanchor_every = 0;
        let plan = plan_clips(&spec, &ltx_continue_model(), true, None);
        GenerateRun {
            keys: item_keys(&spec, &plan),
            plan,
            clips,
            stills: stills(&["snow"]),
        }
    }

    /// A server that keeps and continues clips, and refuses with the code
    /// `refuse` gives.
    fn continuing(
        refuse: impl Fn(&VideoRequest) -> Option<&'static str> + Send + Sync + 'static,
    ) -> Fake {
        Fake {
            refuse: Some(Box::new(move |req| {
                refuse(req).map(|code| VideoError {
                    code: Some(code.into()),
                    ..rejected(&format!("refused: {code}"))
                })
            })),
            ..Fake::default()
        }
    }

    fn items(run: &GenerateRun) -> Vec<GenerateItem> {
        run.plan.generated().cloned().collect()
    }

    fn start_hash(req: &VideoRequest) -> Option<&str> {
        req.start_image.as_ref().map(|i| i.hash.as_str())
    }

    fn continued_from(req: &VideoRequest) -> Option<&str> {
        req.continue_from.as_ref().map(|c| c.job_id.as_str())
    }

    #[tokio::test]
    async fn keeps_each_clip_and_continues_the_next_from_it_then_lets_go_of_it() {
        let mut r = snow_run(BTreeMap::new());
        let items = items(&r);
        let ids: Vec<&str> = items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, ["snow-01", "snow-02", "snow-03"]);
        let fake = continuing(|_| None);
        run(&mut r, &fake).await.unwrap();
        let log = fake.log();
        let req = &log.requests;
        assert!(req[0].keep);
        assert_eq!(start_hash(&req[0]), Some("hash:keyframes/snow.png"));
        assert_eq!(req[0].continue_from, None);
        assert!(req[1].keep);
        assert_eq!(req[1].frames, items[1].frames);
        assert_eq!(
            req[1].continue_from,
            Some(ContinueFrom {
                job_id: "job-snow-01".into(),
                overlap_frames: 25
            })
        );
        assert_eq!(req[1].start_image, None);
        assert!(req[1]
            .prompt
            .starts_with("The shot carries on without a cut."));
        assert!(!req[2].keep);
        assert_eq!(continued_from(&req[2]), Some("job-snow-02"));
        assert_eq!(log.released, ["job-snow-01", "job-snow-02"]);
        assert_eq!(r.clips["snow-02"].status, StepStatus::Done);
        assert_eq!(r.clips["snow-02"].continued, Some(true));
        assert_eq!(r.clips["snow-01"].kept, None);
    }

    #[tokio::test]
    async fn starts_from_the_last_frame_when_the_server_will_not_continue() {
        let mut r = snow_run(BTreeMap::new());
        let items = items(&r);
        let fake = continuing(|req| req.continue_from.as_ref().map(|_| "source_not_found"));
        run(&mut r, &fake).await.unwrap();
        let second = fake.request("snow-02");
        assert_eq!(second.continue_from, None);
        assert_eq!(
            start_hash(&second),
            Some("hash:.haruspex/stills/snow-01-last.png")
        );
        assert_eq!(second.frames, fallback_frames(&items[1]));
        assert_eq!(second.prompt, items[1].prompt);
        assert_eq!(r.clips["snow-02"].continued, None);
    }

    #[tokio::test]
    async fn stops_keeping_clips_when_the_build_cannot_and_chains_by_last_frame() {
        let mut r = snow_run(BTreeMap::new());
        let fake = continuing(|req| req.keep.then_some("backend_unavailable"));
        run(&mut r, &fake).await.unwrap();
        assert_eq!(fake.titles(), ["snow-01", "snow-02", "snow-03"]);
        let log = fake.log();
        let kept_or_continued = log
            .requests
            .iter()
            .any(|r| r.keep || r.continue_from.is_some());
        assert!(!kept_or_continued);
        assert_eq!(
            start_hash(&log.requests[1]),
            Some("hash:.haruspex/stills/snow-01-last.png")
        );
    }

    #[tokio::test]
    async fn goes_by_last_frame_from_a_clip_an_earlier_run_made_without_keeping_it() {
        let first = snow_run(BTreeMap::new());
        let mut clips = BTreeMap::new();
        clips.insert(
            "snow-01".to_string(),
            ClipProgress {
                file: Some("generated/snow-01.webm".into()),
                has_audio: Some(true),
                ..ClipProgress::new(first.keys["snow-01"].clone(), StepStatus::Done)
            },
        );
        let mut r = snow_run(clips);
        let fake = continuing(|_| None);
        fake.log().disk.insert("generated/snow-01.webm".into());
        run(&mut r, &fake).await.unwrap();
        let log = fake.log();
        assert_eq!(log.requests[0].title, "snow-02");
        assert_eq!(log.requests[0].continue_from, None);
        // Kept itself, so the clip after it continues.
        assert!(log.requests[0].keep);
        assert_eq!(continued_from(&log.requests[1]), Some("job-snow-02"));
    }
}
