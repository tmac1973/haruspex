//! A llama-toolchest server's video instances (Wan 2.2, LTX-2.3 and the
//! like), as `src/lib/videogen/toolchest/backend.ts` drives them.
//!
//! A clip is a job on toolchest's queue (`/v1/videos/jobs`): polled once a
//! second for its phase and step, then downloaded into the audio cache and
//! deleted from the server. Stopping sends `DELETE`. The job's handle is
//! reported as soon as it is queued, so a job can follow it again after a
//! restart ([`resume`]).
//!
//! A start or end picture goes as a form part from the image cache, and
//! speech as one from the audio cache. A kept clip and a continuation come
//! only as AVI, which is converted to WebM in the cache. A finished clip is
//! probed for its real size, length and sound.

use std::collections::BTreeMap;
use std::time::Duration;

use haruspex_core::inference::CancellationToken;
use haruspex_core::job_video::{
    CachedFile, VideoCaps, VideoContinue, VideoError, VideoErrorKind, VideoJobHandle, VideoLimits,
    VideoPhase, VideoProgress, VideoRequest, VideoResult, VideoUpdate,
};
use serde_json::{json, Map, Value};

use super::music::{error_body, Server};
use super::video::{cache_url_of, what_was_made, Entry, Listen, Run, SECTION};
use crate::comfy::{ComfyCall, ComfyError, FormShape, UploadCache, UploadFile};

/// The video backend this module speaks to.
pub const TOOLCHEST: &str = "llama-toolchest";

const MODELS_ROUTE: &str = "/v1/models";
const JOBS_ROUTE: &str = "/v1/videos/jobs";
/// What a clip is downloaded as when the server doesn't say.
const WEBM: &str = "video/webm";
const AVI: &str = "video/x-msvideo";
/// Polls that may fail in a row before the job is given up on.
const MAX_FAILED_POLLS: u32 = 20;
/// An upload's time to answer (`BACKEND_UPLOAD_TIMEOUT_MS`).
const UPLOAD_TIMEOUT_MS: u64 = 120_000;
/// States an instance can make nothing in.
const UNUSABLE: [&str; 3] = ["failed", "error", "disabled"];

fn job_route(id: &str) -> String {
    format!("{JOBS_ROUTE}/{}", urlencoding::encode(id))
}

/// Where a video upscaler's jobs are sent.
const UPSCALE_JOBS_ROUTE: &str = "/v1/videos/upscale/jobs";
/// A clip may be up to 512 MiB; its upload has ten minutes.
const UPSCALE_UPLOAD_TIMEOUT_MS: u64 = 600_000;

fn upscale_job_route(id: &str) -> String {
    format!("{UPSCALE_JOBS_ROUTE}/{}", urlencoding::encode(id))
}

/// A clip's job or an upscale's: where it is asked after, and how it reads.
#[derive(Clone, Copy)]
struct JobKind {
    route: fn(&str) -> String,
    read: fn(&Value) -> Option<Job>,
}

const CLIP_JOB: JobKind = JobKind {
    route: job_route,
    read: read_job,
};

const UPSCALE_JOB: JobKind = JobKind {
    route: upscale_job_route,
    read: read_upscale_job,
};

/// Toolchest's refusals of a speaking clip, said plainly (`SPEAKING_CODES`).
fn speaking_refusal(code: &str) -> Option<&'static str> {
    Some(match code {
        "audio_required" => {
            "This video model makes someone speak, so it needs the speech: give audio."
        }
        "start_image_required" => {
            "This video model makes someone speak, so it needs a picture of them: give start_image."
        }
        "bad_audio" => {
            "llama-toolchest couldn't read the speech; give a WAV, MP3, FLAC or OGG file."
        }
        "over_limit" => {
            "The clip would be longer than this video model makes; split the speech at a pause and make one clip per part."
        }
        _ => return None,
    })
}

/// A refusal in a sentence, of the kind the window's client gives it
/// (`fromRefusal`).
fn refusal(status: u16, body: &str, path: &str) -> VideoError {
    let (message, code) = error_body(body);
    let (kind, text) = if status == 401 {
        (
            VideoErrorKind::Rejected,
            "llama-toolchest refused the API key.".to_string(),
        )
    } else if let Some(said) = code.as_deref().and_then(speaking_refusal) {
        let why = message
            .as_deref()
            .map(|m| format!(" ({m})"))
            .unwrap_or_default();
        (VideoErrorKind::Rejected, format!("{said}{why}"))
    } else if code.as_deref() == Some("queue_full") {
        (
            VideoErrorKind::Rejected,
            "llama-toolchest's queue is full; try again in a minute.".to_string(),
        )
    } else if code.as_deref() == Some("backend_unavailable") {
        // The server is up but can't run the model now: not set up, so the
        // router moves on to the next model.
        let said = message.unwrap_or_else(|| format!("status {status}"));
        (
            VideoErrorKind::Unconfigured,
            format!("llama-toolchest can't run this model yet: {said}. Set it up on the toolchest's Server page, or pick another model."),
        )
    } else {
        let said = message.unwrap_or_else(|| format!("status {status}"));
        (
            VideoErrorKind::Rejected,
            format!("llama-toolchest refused {path}: {said}"),
        )
    };
    VideoError {
        kind,
        message: text,
        status: Some(status),
        code,
    }
}

/// A failed call to `path` as a video error (`fromBackendError`).
pub fn video_error(e: ComfyError, path: &str) -> VideoError {
    match e {
        ComfyError::Cancelled => VideoError::cancelled(),
        ComfyError::Unreachable { message } => {
            VideoError::new(VideoErrorKind::Unreachable, message)
        }
        ComfyError::Timeout { message } => VideoError::new(VideoErrorKind::Timeout, message),
        ComfyError::Invalid { message } => VideoError::new(VideoErrorKind::Rejected, message),
        ComfyError::Rejected { status, body } => refusal(status, &body, path),
    }
}

/// One call that a stop drops, through the client's cancel table.
async fn stoppable<T, F>(
    mut call: ComfyCall,
    cancel: &CancellationToken,
    send: impl FnOnce(ComfyCall) -> F,
) -> Result<T, VideoError>
where
    F: std::future::Future<Output = Result<T, ComfyError>>,
{
    let id = uuid::Uuid::new_v4().to_string();
    let path = call.path.clone();
    call.id = Some(id.clone());
    tokio::select! {
        _ = cancel.cancelled() => {
            crate::comfy::comfy_cancel(id);
            Err(VideoError::cancelled())
        }
        out = send(call) => out.map_err(|e| video_error(e, &path)),
    }
}

pub async fn json_call(call: ComfyCall, cancel: &CancellationToken) -> Result<Value, VideoError> {
    stoppable(call, cancel, crate::toolchest::toolchest_json).await
}

/// A video instance, as the server lists it.
#[derive(Clone, Debug, PartialEq)]
pub struct Instance {
    pub id: String,
    pub model_set: String,
    pub recipe: String,
    pub capabilities: Vec<String>,
    pub state: String,
    /// `None` when the server gave no `meta.video`.
    pub limits: Option<VideoLimits>,
}

impl Instance {
    fn has(&self, capability: &str) -> bool {
        self.capabilities.iter().any(|c| c == capability)
    }
}

/// A positive number, as the window reads one (`num`).
fn positive(v: Option<&Value>) -> Option<f64> {
    v.and_then(Value::as_f64)
        .filter(|n| n.is_finite() && *n > 0.0)
}

fn whole(v: Option<&Value>) -> Option<u32> {
    positive(v).map(|n| n.min(f64::from(u32::MAX)) as u32)
}

fn text(v: Option<&Value>) -> String {
    v.and_then(Value::as_str).unwrap_or("").to_string()
}

fn strings(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|s| s.as_str().map(str::to_string))
        .collect()
}

/// `meta.video.continue`, when it makes AVI (`continueOf`).
fn continue_of(v: Option<&Value>) -> Option<VideoContinue> {
    let o = v.and_then(Value::as_object).filter(|o| !o.is_empty())?;
    let formats = match o.get("formats") {
        Some(f) if f.is_array() => strings(Some(f)),
        _ => vec!["avi".to_string()],
    };
    if !formats.iter().any(|f| f == "avi") {
        return None;
    }
    let overlap_frames = whole(o.get("overlap_frames")).unwrap_or(25);
    let overlap_step = whole(o.get("overlap_step")).unwrap_or(8);
    let fits = overlap_frames >= 1
        && overlap_step >= 1
        && (overlap_frames - 1).is_multiple_of(overlap_step);
    fits.then_some(VideoContinue {
        overlap_frames,
        overlap_step,
    })
}

/// `meta.video` (`videoLimits`); `None` when absent or empty.
fn limits_of(v: Option<&Value>) -> Option<VideoLimits> {
    let o = v.and_then(Value::as_object).filter(|o| !o.is_empty())?;
    let defaults = VideoLimits::default();
    let size = |key: &str| Some(text(o.get(key))).filter(|s| !s.is_empty());
    Some(VideoLimits {
        default_fps: whole(o.get("default_fps")).unwrap_or(defaults.default_fps),
        default_frames: whole(o.get("default_frames")).unwrap_or(defaults.default_frames),
        default_size: size("default_size").unwrap_or(defaults.default_size),
        max_frames: whole(o.get("max_frames")),
        max_size: size("max_size"),
        max_pixel_frames: positive(o.get("measured_pixel_frames")).map(|n| n as u64),
        fixed_fps: whole(o.get("fixed_fps")),
        continues: continue_of(o.get("continue")),
    })
}

/// The server's video instances (`parseGenerationModels` for `video`).
pub fn read_instances(listed: &Value) -> Vec<Instance> {
    listed
        .get("data")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|m| {
            m.get("owned_by").and_then(Value::as_str) == Some(TOOLCHEST)
                && m.pointer("/meta/kind").and_then(Value::as_str) == Some("video")
        })
        .map(|m| {
            let meta = m.get("meta");
            let field = |key: &str| meta.and_then(|meta| meta.get(key));
            let state = text(field("state"));
            Instance {
                id: text(m.get("id")),
                model_set: text(field("model_set")),
                recipe: text(field("recipe")),
                capabilities: strings(field("capabilities")),
                state: if state.is_empty() {
                    "unknown".to_string()
                } else {
                    state
                },
                limits: limits_of(field("video")),
            }
        })
        .filter(|i| !i.id.is_empty())
        .collect()
}

/// What an instance can do (`capsFromInstance`); `None` when it is not a
/// video instance. LTX makes its own sound and counts frames in eights;
/// toolchest's meta says neither.
pub fn caps_from_instance(i: &Instance) -> Option<VideoCaps> {
    let limits = i.limits.clone()?;
    let ltx = [&i.recipe, &i.model_set, &i.id]
        .iter()
        .any(|s| s.to_lowercase().contains("ltx"));
    let continues = if i.has("continue") {
        limits.continues.clone()
    } else {
        None
    };
    Some(VideoCaps {
        text: i.has("text"),
        start_image: i.has("start_image"),
        end_image: i.has("end_image"),
        speech: i.has("audio"),
        // Toolchest's speaking instances are Wan2.2 S2V, which makes nothing without speech.
        needs_speech: i.has("audio"),
        sound: ltx,
        references: false,
        limits,
        continues,
        frame_step: if ltx { 8 } else { 4 },
        // Haruspex knows no video recipe's licence.
        licence: "unknown".to_string(),
        commercial_use: None,
    })
}

fn server_of(entry: &Entry) -> Server {
    Server {
        base_url: entry.url.clone(),
        api_key: entry.api_key.clone(),
    }
}

fn unconfigured(message: String) -> VideoError {
    VideoError::new(VideoErrorKind::Unconfigured, message)
}

/// The instance `entry` names, running or startable, or why it can't make
/// anything now (`readyInstance`).
async fn ready_instance(entry: &Entry, cancel: &CancellationToken) -> Result<Instance, VideoError> {
    let server = server_of(entry);
    if server.base_url.is_empty() {
        return Err(unconfigured(format!(
            "No llama-toolchest server is set — {SECTION}."
        )));
    }
    let chosen = entry.model.trim();
    if chosen.is_empty() {
        return Err(unconfigured(format!(
            "No video model is chosen — {SECTION}."
        )));
    }
    let listed = json_call(server.request("GET", MODELS_ROUTE, None), cancel).await?;
    let Some(instance) = read_instances(&listed).into_iter().find(|i| i.id == chosen) else {
        return Err(unconfigured(format!(
            "{chosen} is not on {} any more — {SECTION}.",
            server.host()
        )));
    };
    if UNUSABLE.contains(&instance.state.as_str()) {
        return Err(unconfigured(format!(
            "{chosen} is {} — check it in llama-toolchest.",
            instance.state
        )));
    }
    if instance.limits.is_none() {
        return Err(unconfigured(format!("{chosen} is not a video model.")));
    }
    Ok(instance)
}

/// What `entry`'s instance can do now (`capabilities()`).
pub async fn capabilities(
    entry: &Entry,
    cancel: &CancellationToken,
) -> Result<VideoCaps, VideoError> {
    let instance = ready_instance(entry, cancel).await?;
    caps_from_instance(&instance)
        .ok_or_else(|| unconfigured(format!("{} is not a video model.", instance.id)))
}

/// A video job, as Haruspex reads it (`VideoJob`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Job {
    pub id: String,
    pub status: String,
    pub phase: String,
    pub ahead: u32,
    pub step: u32,
    pub total_steps: u32,
    /// The finished file, on the server.
    pub video_url: Option<String>,
    pub mime: String,
    pub width: u32,
    pub height: u32,
    pub frames: u32,
    pub fps: u32,
    /// A continuation's new part alone.
    pub segment_url: Option<String>,
    pub segment_frames: u32,
    /// The server kept the latent, so the job can be continued.
    pub kept: bool,
    pub error: Option<String>,
}

impl Job {
    fn ended(&self) -> bool {
        self.status != "queued" && self.status != "running"
    }
}

/// A job from the server's JSON, or `None` when it has no id (`readVideoJob`).
pub fn read_job(v: &Value) -> Option<Job> {
    let id = v
        .get("id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())?;
    let count = |v: Option<&Value>| {
        v.and_then(Value::as_f64)
            .filter(|n| n.is_finite() && *n >= 0.0)
            .map_or(0, |n| n.min(f64::from(u32::MAX)) as u32)
    };
    let status = v
        .get("status")
        .and_then(Value::as_str)
        .filter(|s| ["queued", "running", "succeeded", "failed", "cancelled"].contains(s))
        .unwrap_or("queued");
    let progress = v.get("progress");
    let video = v.get("video");
    let at = |key: &str| video.and_then(|video| video.get(key));
    let path = |key: &str| Some(text(at(key))).filter(|p| p.starts_with('/'));
    let error = v.get("error");
    let said = Some(text(error))
        .filter(|s| !s.is_empty())
        .or_else(|| Some(text(error.and_then(|e| e.get("message")))).filter(|s| !s.is_empty()));
    let mime = text(at("mime_type"));
    Some(Job {
        id: id.to_string(),
        status: status.to_string(),
        phase: text(v.get("phase")),
        ahead: count(v.get("queue_position")),
        step: count(progress.and_then(|p| p.get("step"))),
        total_steps: count(progress.and_then(|p| p.get("total_steps"))),
        video_url: path("url"),
        mime: if mime.is_empty() {
            WEBM.to_string()
        } else {
            mime
        },
        width: count(at("width")),
        height: count(at("height")),
        frames: count(at("frames")),
        fps: count(at("fps")),
        segment_url: path("segment_url"),
        segment_frames: count(at("segment_frames")),
        kept: at("kept").and_then(Value::as_bool) == Some(true),
        error: said,
    })
}

/// Thousandths of the whole job, when the server numbers its passes.
pub const UPSCALE_STEPS: u32 = 1000;

/// A video upscale job, read into the same shape (`readUpscaleJob`). Its
/// progress is over the whole job when the server says which of `passes`
/// windows it is on (`pass`), with the `video_upscale` stage's `completed` of
/// `total` for the part of the pass done: those counts start again at every
/// stage and every pass, so on their own they run to 100% more than once. A
/// server that sends no pass gives its counts as they are.
pub fn read_upscale_job(v: &Value) -> Option<Job> {
    let mut job = read_job(v)?;
    let count = |key: &str| {
        v.pointer(&format!("/progress/{key}"))
            .and_then(Value::as_f64)
            .filter(|n| n.is_finite() && *n >= 0.0)
            .map_or(0, |n| n.min(f64::from(u32::MAX)) as u32)
    };
    let (completed, total) = (count("completed"), count("total"));
    let (pass, passes) = (count("pass"), count("passes"));
    if pass < 1 || passes < 1 {
        job.step = completed;
        job.total_steps = total;
        return Some(job);
    }
    let stage = v
        .pointer("/progress/stage")
        .and_then(Value::as_str)
        .unwrap_or("");
    let part = if stage.to_ascii_lowercase().contains("upscale") && total > 0 {
        (f64::from(completed) / f64::from(total)).min(1.0)
    } else {
        0.0
    };
    let done = (f64::from(pass.min(passes) - 1) + part) / f64::from(passes);
    job.step = (done * f64::from(UPSCALE_STEPS)).round() as u32;
    job.total_steps = UPSCALE_STEPS;
    Some(job)
}

/// A job that ended without a clip, as an error (`settleJob`).
fn settle(job: &Job) -> Result<(), VideoError> {
    match job.status.as_str() {
        "cancelled" => Err(VideoError::cancelled()),
        "failed" => Err(VideoError::new(
            VideoErrorKind::Rejected,
            format!(
                "llama-toolchest: {}",
                job.error.as_deref().unwrap_or("the job failed")
            ),
        )),
        _ => Ok(()),
    }
}

/// How a job is doing, as the window shows it (`videoProgressOf`).
pub fn progress_of(job: &Job) -> VideoProgress {
    if job.status == "queued" || job.phase == "queued" {
        return VideoProgress {
            ahead: (job.ahead > 0).then_some(job.ahead),
            ..VideoProgress::phase(VideoPhase::Queued)
        };
    }
    match job.phase.as_str() {
        "starting" => VideoProgress::phase(VideoPhase::Starting),
        "saving" => VideoProgress::phase(VideoPhase::Saving),
        _ => VideoProgress {
            step: (job.total_steps > 0).then_some(job.step),
            total_steps: (job.total_steps > 0).then_some(job.total_steps),
            ..VideoProgress::phase(VideoPhase::Generating)
        },
    }
}

/// The job request (`buildVideoBody`). A kept clip and a continuation come
/// only as AVI: the server writes sound into nothing else.
pub fn job_body(req: &VideoRequest, model: &str) -> Value {
    let chained = req.keep || req.continue_from.is_some();
    let mut body = Map::new();
    body.insert("model".into(), json!(model));
    body.insert("prompt".into(), json!(req.prompt.trim()));
    body.insert(
        "size".into(),
        json!(format!("{}x{}", req.width, req.height)),
    );
    body.insert("fps".into(), json!(req.fps));
    body.insert("seed".into(), json!(req.seed));
    body.insert(
        "output_format".into(),
        json!(if chained { "avi" } else { "webm" }),
    );
    if let Some(from) = &req.continue_from {
        body.insert("continue_from".into(), json!(from.job_id));
        body.insert("overlap_frames".into(), json!(from.overlap_frames));
    } else if req.keep {
        body.insert("keep_latent".into(), json!(true));
    }
    // With speech and no length asked for, the server follows the speech.
    if !(req.audio.is_some() && req.follow_audio) {
        body.insert("frames".into(), json!(req.frames));
    }
    if !req.negative_prompt.trim().is_empty() {
        body.insert("negative_prompt".into(), json!(req.negative_prompt.trim()));
    }
    Value::Object(body)
}

/// The pictures (image cache) and speech (audio cache) a request sends as
/// form parts (`videoFiles`). A continuation takes no picture.
pub fn job_files(req: &VideoRequest) -> Vec<UploadFile> {
    let part = |field: &str, file: &CachedFile, cache| UploadFile {
        field: field.to_string(),
        filename: file.name.clone(),
        hash: Some(file.hash.clone()),
        cache: Some(cache),
        bytes: None,
    };
    let mut files = Vec::new();
    if req.continue_from.is_none() {
        if let Some(image) = &req.start_image {
            files.push(part("start_image", image, UploadCache::Image));
        }
        if let Some(image) = &req.end_image {
            files.push(part("end_image", image, UploadCache::Image));
        }
    }
    if let Some(audio) = &req.audio {
        files.push(part("audio", audio, UploadCache::Audio));
    }
    files
}

/// Ask the server to drop a job, without waiting on the answer.
fn remove_job(server: &Server, kind: JobKind, id: &str) {
    let call = server.request("DELETE", &(kind.route)(id), None);
    tokio::spawn(async move {
        let _ = crate::toolchest::toolchest_json(call).await;
    });
}

/// Follow `job` until it ends, telling `on` how it is doing. A stop deletes it.
async fn follow_job(
    server: &Server,
    kind: JobKind,
    mut job: Job,
    on: Listen<'_>,
    cancel: &CancellationToken,
    every: Duration,
) -> Result<Job, VideoError> {
    let mut failed_polls = 0;
    while !job.ended() {
        on(VideoUpdate::Progress(progress_of(&job)));
        tokio::select! {
            _ = cancel.cancelled() => {
                remove_job(server, kind, &job.id);
                return Err(VideoError::cancelled());
            }
            _ = tokio::time::sleep(every) => {}
        }
        let path = (kind.route)(&job.id);
        match crate::toolchest::toolchest_json(server.request("GET", &path, None)).await {
            Ok(v) => {
                if let Some(next) = (kind.read)(&v) {
                    job = next;
                }
                failed_polls = 0;
            }
            Err(ComfyError::Cancelled) => return Err(VideoError::cancelled()),
            Err(ComfyError::Rejected { status: 404, .. }) => {
                return Err(VideoError {
                    status: Some(404),
                    ..VideoError::new(
                        VideoErrorKind::Rejected,
                        "llama-toolchest no longer has this job: it was deleted, or ended over a day ago.",
                    )
                });
            }
            Err(e) => {
                failed_polls += 1;
                if failed_polls >= MAX_FAILED_POLLS {
                    return Err(video_error(e, &path));
                }
            }
        }
    }
    Ok(job)
}

/// Follow a job to its end and keep the clip (`finish`); `model` is what the
/// answer names.
async fn finish(
    server: &Server,
    created: Job,
    model: &str,
    req: &VideoRequest,
    run: Run<'_>,
) -> Result<VideoResult, VideoError> {
    let Run {
        owner,
        on,
        cancel,
        env,
    } = run;
    let job = follow_job(server, CLIP_JOB, created, on, cancel, env.poll).await?;
    settle(&job)?;
    // A continuation's `video.url` is the whole video so far; its new part is the segment.
    let path = if req.continue_from.is_some() {
        job.segment_url.clone()
    } else {
        job.video_url.clone()
    };
    let Some(path) = path else {
        return Err(VideoError::new(
            VideoErrorKind::Rejected,
            "llama-toolchest gave no video.",
        ));
    };
    on(VideoUpdate::Progress(VideoProgress::phase(
        VideoPhase::Saving,
    )));
    let kept_as = (
        owner.conversation_id.as_deref(),
        owner.code_session_id.as_deref(),
    );
    let title = Some(req.title.clone()).filter(|t| !t.is_empty());
    let url = format!("{}{path}", server.base_url.trim_end_matches('/'));
    let stored = tokio::select! {
        _ = cancel.cancelled() => return Err(VideoError::cancelled()),
        stored = crate::audio_cache::store::store_url_in(
            &env.user,
            &env.audio_dir,
            &url,
            &server.api_key,
            Some(&job.mime),
            title.clone(),
            kept_as.0,
            kept_as.1,
        ) => stored,
    }
    .map_err(|e| VideoError::new(VideoErrorKind::Rejected, e))?;
    let mut stored = stored;
    if stored.mime == AVI {
        stored = crate::video::ops::cache_webm_in(
            &env.user,
            &env.audio_dir,
            &stored.hash,
            title,
            kept_as,
            &env.overrides,
        )
        .await
        .map_err(|e| VideoError::new(VideoErrorKind::Rejected, e))?;
    }
    // A kept clip stays on the server until the clip that continues it is made.
    if !req.keep {
        remove_job(server, CLIP_JOB, &job.id);
    }
    let pick = |made: u32, asked: u32| if made > 0 { made } else { asked };
    let frames = if req.continue_from.is_some() {
        job.segment_frames
    } else {
        job.frames
    };
    // A clip that follows speech is as long as the speech, not `req.frames`.
    let made = what_was_made(
        env,
        &stored.hash,
        (
            pick(job.width, req.width),
            pick(job.height, req.height),
            pick(frames, req.frames),
            f64::from(pick(job.fps, req.fps)),
        ),
    )
    .await;
    Ok(VideoResult {
        url: cache_url_of(&stored.hash),
        hash: stored.hash,
        mime: stored.mime,
        width: made.width,
        height: made.height,
        frames: made.frames,
        fps: made.fps,
        seed: req.seed,
        model: model.to_string(),
        has_audio: made.has_audio,
        cost_usd: None,
        kept: req.keep && job.kept,
        continued: req.continue_from.is_some(),
        held: None,
    })
}

/// Make one clip on `entry`'s instance (`generate`).
pub async fn generate(
    entry: &Entry,
    req: &VideoRequest,
    run: Run<'_>,
) -> Result<(VideoResult, Option<VideoJobHandle>), VideoError> {
    let (cancel, env) = (run.cancel, run.env);
    let server = server_of(entry);
    let instance = ready_instance(entry, cancel).await?;
    let body = job_body(req, &instance.id);
    let files = job_files(req);
    if req.audio.is_some() && !instance.has("audio") {
        return Err(unconfigured(format!(
            "{} can't make someone speak.",
            instance.id
        )));
    }
    let created = if files.is_empty() {
        json_call(server.request("POST", JOBS_ROUTE, Some(body)), cancel).await?
    } else {
        let parts = crate::comfy::resolve_uploads(&env.user, &env.audio_dir, &env.image_dir, files)
            .map_err(|e| video_error(e, JOBS_ROUTE))?;
        let mut call = server.request("POST", JOBS_ROUTE, Some(body));
        call.timeout_ms = UPLOAD_TIMEOUT_MS;
        stoppable(call, cancel, |call| {
            crate::comfy::upload_json(call, crate::toolchest::TOOLCHEST, parts, FormShape::Fields)
        })
        .await?
    };
    let created = read_job(&created)
        .ok_or_else(|| VideoError::new(VideoErrorKind::Rejected, "llama-toolchest made no job."))?;
    let handle = VideoJobHandle {
        backend: TOOLCHEST.to_string(),
        base_url: server.base_url.clone(),
        id: created.id.clone(),
        model: instance.id.clone(),
        key_id: entry.key_id.clone(),
        entry_id: entry.id.clone(),
        extra: BTreeMap::new(),
    };
    (run.on)(VideoUpdate::Handed(handle.clone()));
    let made = finish(&server, created, &entry.name, req, run).await?;
    Ok((made, Some(handle)))
}

/// A clip to make larger (`VideoUpscaleRequest`).
#[derive(Clone, Debug, PartialEq)]
pub struct UpscaleRequest {
    pub title: String,
    pub input: crate::video::ops::UpscaleInput,
    /// The upscaler instance on the server.
    pub upscaler: String,
    pub scale: u32,
    pub seed: u64,
}

/// The upscale job's text fields (`buildUpscaleBody`).
pub fn upscale_body(req: &UpscaleRequest) -> Value {
    json!({ "model": req.upscaler, "output_format": "webm", "seed": req.seed })
}

/// Send `req` to its upscaler on `server`, follow the job to its end and
/// keep the clip (`upscaleOn`, `finishUpscale`). The clip comes back with no
/// sound: the caller puts the original's back.
pub async fn upscale(
    server: &Server,
    req: &UpscaleRequest,
    run: Run<'_>,
) -> Result<VideoResult, VideoError> {
    let Run {
        owner,
        on,
        cancel,
        env,
    } = run;
    let file = UploadFile {
        field: "video".to_string(),
        filename: "clip.avi".to_string(),
        hash: Some(req.input.hash.clone()),
        cache: Some(UploadCache::Audio),
        bytes: None,
    };
    let parts =
        crate::comfy::resolve_uploads(&env.user, &env.audio_dir, &env.image_dir, vec![file])
            .map_err(|e| video_error(e, UPSCALE_JOBS_ROUTE))?;
    let mut call = server.request("POST", UPSCALE_JOBS_ROUTE, Some(upscale_body(req)));
    call.timeout_ms = UPSCALE_UPLOAD_TIMEOUT_MS;
    let created = stoppable(call, cancel, |call| {
        crate::comfy::upload_json(call, crate::toolchest::TOOLCHEST, parts, FormShape::Fields)
    })
    .await?;
    let created = read_upscale_job(&created)
        .ok_or_else(|| VideoError::new(VideoErrorKind::Rejected, "llama-toolchest made no job."))?;
    let job = follow_job(server, UPSCALE_JOB, created, on, cancel, env.poll).await?;
    settle(&job)?;
    let Some(path) = job.video_url.clone() else {
        return Err(VideoError::new(
            VideoErrorKind::Rejected,
            "llama-toolchest gave no video.",
        ));
    };
    on(VideoUpdate::Progress(VideoProgress::phase(
        VideoPhase::Saving,
    )));
    let url = format!("{}{path}", server.base_url.trim_end_matches('/'));
    let title = Some(req.title.clone()).filter(|t| !t.is_empty());
    let stored = tokio::select! {
        _ = cancel.cancelled() => return Err(VideoError::cancelled()),
        stored = crate::audio_cache::store::store_url_in(
            &env.user,
            &env.audio_dir,
            &url,
            &server.api_key,
            Some(&job.mime),
            title,
            owner.conversation_id.as_deref(),
            owner.code_session_id.as_deref(),
        ) => stored,
    }
    .map_err(|e| VideoError::new(VideoErrorKind::Rejected, e))?;
    remove_job(server, UPSCALE_JOB, &job.id);
    let pick = |made: u32, asked: u32| if made > 0 { made } else { asked };
    Ok(VideoResult {
        url: cache_url_of(&stored.hash),
        hash: stored.hash,
        mime: stored.mime,
        width: pick(job.width, req.input.width * req.scale),
        height: pick(job.height, req.input.height * req.scale),
        frames: pick(job.frames, req.input.frames),
        fps: req.input.fps,
        seed: req.seed,
        model: req.upscaler.clone(),
        has_audio: false,
        cost_usd: None,
        kept: false,
        continued: false,
        held: None,
    })
}

/// Follow a job an earlier run sent, on the server its handle names
/// (`resume`). `entry` is the model it was sent for, when it still is.
pub async fn resume(
    entry: Option<&Entry>,
    handle: &VideoJobHandle,
    api_key: &str,
    req: &VideoRequest,
    run: Run<'_>,
) -> Result<VideoResult, VideoError> {
    let server = Server {
        base_url: handle.base_url.clone(),
        api_key: api_key.to_string(),
    };
    let name = entry
        .filter(|e| e.id == handle.entry_id && e.model == handle.model)
        .map_or(handle.model.as_str(), |e| e.name.as_str());
    let started = Job {
        id: handle.id.clone(),
        status: "queued".to_string(),
        ..Job::default()
    };
    finish(&server, started, name, req, run).await
}

/// Let go of a kept clip on the server its handle names. Never fails.
pub async fn release(handle: &VideoJobHandle, api_key: &str) {
    let server = Server {
        base_url: handle.base_url.clone(),
        api_key: api_key.to_string(),
    };
    let call = server.request("DELETE", &job_route(&handle.id), None);
    if let Err(e) = crate::toolchest::toolchest_json(call).await {
        log::warn!("kept clip not released: {e}");
    }
}

/// A fake llama-toolchest server with video instances, for this module's
/// tests and the router's.
#[cfg(test)]
pub mod fake {
    use std::sync::{Arc, Mutex};

    use axum::body::Bytes;
    use axum::extract::{Path, State};
    use axum::http::{HeaderMap, StatusCode};
    use axum::routing::get;
    use axum::Json;
    use serde_json::{json, Value};

    use super::super::video::{Entry, Env, Owner};
    use haruspex_core::db::InstanceDb;

    /// What the server answers, and what it was sent.
    #[derive(Clone, Default)]
    pub struct Fake {
        /// `/v1/models`'s `data`; three video instances when empty.
        pub models: Arc<Mutex<Vec<Value>>>,
        /// A refusal of the next job, as (status, body).
        pub refuse: Arc<Mutex<Option<(StatusCode, Value)>>>,
        /// Each poll's job, in turn; the last repeats.
        pub polls: Arc<Mutex<Vec<Value>>>,
        pub asked: Arc<Mutex<usize>>,
        /// Each job request: its content type and body as text.
        pub posted: Arc<Mutex<Vec<(String, String)>>>,
        pub deleted: Arc<Mutex<Vec<String>>>,
        pub fetched: Arc<Mutex<Vec<String>>>,
    }

    /// Wan text and pictures to video, Wan2.2 S2V, and LTX, which continues.
    pub fn instances() -> Vec<Value> {
        vec![
            json!({ "id": "sd-xl", "owned_by": "llama-toolchest", "meta": { "kind": "image", "state": "running" } }),
            json!({ "id": "ti2v", "owned_by": "llama-toolchest", "meta": {
                "kind": "video", "state": "running", "recipe": "wan22-ti2v-5b",
                "capabilities": ["text", "start_image", "end_image"],
                "video": { "default_fps": 24, "default_frames": 33, "default_size": "832x480",
                    "max_frames": 121, "measured_pixel_frames": 832 * 480 * 49 } } }),
            json!({ "id": "s2v", "owned_by": "llama-toolchest", "meta": {
                "kind": "video", "state": "stopped", "recipe": "wan22-s2v-14b",
                "capabilities": ["audio", "start_image"],
                "video": { "default_fps": 16, "default_frames": 81, "default_size": "832x480",
                    "fixed_fps": 16 } } }),
            json!({ "id": "ltx-2.5", "owned_by": "llama-toolchest", "meta": {
                "kind": "video", "state": "running", "model_set": "ltx-2.5-dgl",
                "capabilities": ["text", "start_image", "continue"],
                "video": { "default_fps": 24, "default_frames": 49, "default_size": "1280x704",
                    "continue": { "overlap_frames": 25, "overlap_step": 8, "formats": ["avi"] } } } }),
            json!({ "id": "broken", "owned_by": "llama-toolchest", "meta": {
                "kind": "video", "state": "failed", "capabilities": ["text"],
                "video": { "default_fps": 24 } } }),
        ]
    }

    /// A finished job.
    pub fn done(id: &str, extra: Value) -> Value {
        let mut video = json!({
            "url": format!("/v1/videos/jobs/{id}/video"), "mime_type": "video/webm",
            "width": 832, "height": 480, "frames": 33, "fps": 24
        });
        for (k, v) in extra.as_object().unwrap() {
            video[k] = v.clone();
        }
        json!({ "id": id, "status": "succeeded", "phase": "done", "video": video })
    }

    async fn post_job(
        State(fake): State<Fake>,
        headers: HeaderMap,
        body: Bytes,
    ) -> (StatusCode, Json<Value>) {
        let ctype = headers
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        let text = String::from_utf8_lossy(&body).into_owned();
        fake.posted.lock().unwrap().push((ctype, text));
        match fake.refuse.lock().unwrap().take() {
            Some((status, body)) => (status, Json(body)),
            None => (
                StatusCode::OK,
                Json(json!({ "id": "j1", "status": "queued", "queue_position": 1 })),
            ),
        }
    }

    async fn poll_job(State(fake): State<Fake>) -> Json<Value> {
        let polls = fake.polls.lock().unwrap().clone();
        let mut asked = fake.asked.lock().unwrap();
        let job = polls[(*asked).min(polls.len() - 1)].clone();
        *asked += 1;
        Json(job)
    }

    async fn delete_job(State(fake): State<Fake>, Path(id): Path<String>) -> StatusCode {
        fake.deleted.lock().unwrap().push(id);
        StatusCode::NO_CONTENT
    }

    async fn job_file(
        State(fake): State<Fake>,
        Path((_, file)): Path<(String, String)>,
    ) -> ([(axum::http::HeaderName, &'static str); 1], Vec<u8>) {
        fake.fetched.lock().unwrap().push(file.clone());
        (
            [(axum::http::header::CONTENT_TYPE, "video/webm")],
            format!("WEBM {file}").into_bytes(),
        )
    }

    /// Serves clip jobs under `/v1/videos/jobs` and upscale jobs under
    /// `/v1/videos/upscale/jobs`, alike.
    pub async fn serve(fake: Fake) -> String {
        let mut app = axum::Router::new().route(
            "/v1/models",
            get(|State(fake): State<Fake>| async move {
                let listed = fake.models.lock().unwrap().clone();
                let data = if listed.is_empty() {
                    instances()
                } else {
                    listed
                };
                Json(json!({ "data": data }))
            }),
        );
        for jobs in ["/v1/videos/jobs", "/v1/videos/upscale/jobs"] {
            app = app
                .route(jobs, axum::routing::post(post_job))
                .route(&format!("{jobs}/{{id}}"), get(poll_job).delete(delete_job))
                .route(&format!("{jobs}/{{id}}/{{file}}"), get(job_file));
        }
        let app = app.with_state(fake);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        format!("http://{addr}")
    }

    /// A video model on the fake server at `url`.
    pub fn entry(id: &str, url: &str, model: &str) -> Entry {
        Entry {
            id: id.to_string(),
            name: id.to_string(),
            backend: super::TOOLCHEST.to_string(),
            url: url.to_string(),
            key_id: "k".to_string(),
            api_key: "sk-video".to_string(),
            model: model.to_string(),
            ..Entry::default()
        }
    }

    /// Caches in temp folders, and fast polls.
    pub struct Caches {
        pub env: Env,
        pub owner: Owner,
        _audio: crate::test_util::TestDir,
        _image: crate::test_util::TestDir,
    }

    pub fn caches() -> Caches {
        let db = InstanceDb::open_in_memory();
        db.user().create_conversation("chat-1", "Chat").unwrap();
        let audio = crate::test_util::temp_dir("video_audio_cache");
        let image = crate::test_util::temp_dir("video_image_cache");
        Caches {
            env: Env {
                poll: std::time::Duration::from_millis(5),
                user: db.user(),
                db,
                audio_dir: audio.to_path_buf(),
                image_dir: image.to_path_buf(),
                overrides: Default::default(),
                openrouter_base: String::new(),
                events: None,
            },
            owner: Owner {
                conversation_id: Some("chat-1".to_string()),
                code_session_id: None,
            },
            _audio: audio,
            _image: image,
        }
    }

    /// Wait a little for a job the backend drops without waiting.
    pub async fn deleted(fake: &Fake) -> Vec<String> {
        for _ in 0..100 {
            if !fake.deleted.lock().unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        fake.deleted.lock().unwrap().clone()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use axum::http::StatusCode;
    use haruspex_core::job_video::ContinueFrom;

    use super::fake::{caches, deleted, done, entry, serve, Caches, Fake};
    use super::*;
    use crate::host_tools::media::video::Owner;

    #[test]
    fn an_upscale_is_drawn_over_its_passes_so_the_bar_only_goes_up() {
        let at = |progress: Value| {
            read_upscale_job(&json!({ "id": "j1", "status": "running", "progress": progress }))
                .map(|j| (j.step, j.total_steps))
                .unwrap()
        };
        // toolchest#903's field test: four windows, each stage counting again.
        let seen: Vec<u32> = [
            json!({ "pass": 1, "passes": 4, "stage": "loading", "completed": 1133, "total": 1133 }),
            json!({ "pass": 1, "passes": 4, "stage": "video_upscale", "completed": 1, "total": 16 }),
            json!({ "pass": 1, "passes": 4, "stage": "video_upscale", "completed": 13, "total": 16 }),
            json!({ "pass": 2, "passes": 4, "stage": "preparing" }),
            json!({ "pass": 2, "passes": 4, "stage": "video_upscale", "completed": 13, "total": 16 }),
            json!({ "pass": 3, "passes": 4, "stage": "video_upscale", "completed": 8, "total": 16 }),
            json!({ "pass": 4, "passes": 4, "stage": "video_upscale", "completed": 1, "total": 4 }),
            json!({ "pass": 4, "passes": 4, "stage": "video_upscale", "completed": 4, "total": 4 }),
        ]
        .into_iter()
        .map(|p| at(p).0)
        .collect();
        assert_eq!(seen, [0, 16, 203, 250, 453, 625, 813, 1000]);
        assert_eq!(at(json!({ "pass": 1, "passes": 4 })).1, UPSCALE_STEPS);
        // An older server numbers no pass: its counts, as they are.
        assert_eq!(at(json!({ "passes": 3, "stage": "executing dgl" })), (0, 0));
        assert_eq!(at(json!({ "completed": 1, "total": 4 })), (1, 4));
    }

    fn request() -> VideoRequest {
        VideoRequest {
            title: "Fox".into(),
            prompt: " a fox runs ".into(),
            width: 832,
            height: 480,
            frames: 33,
            fps: 24,
            seed: 7,
            ..VideoRequest::default()
        }
    }

    fn run_with<'a>(
        owner: &'a Owner,
        on: Listen<'a>,
        cancel: &'a CancellationToken,
        env: &'a super::super::video::Env,
    ) -> Run<'a> {
        Run {
            owner,
            on,
            cancel,
            env,
        }
    }

    #[test]
    fn an_instance_says_what_it_can_do() {
        let all = read_instances(&json!({ "data": fake::instances() }));
        assert_eq!(
            all.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(),
            ["ti2v", "s2v", "ltx-2.5", "broken"]
        );
        let wan = caps_from_instance(&all[0]).unwrap();
        assert!(wan.text && wan.start_image && wan.end_image && !wan.sound);
        assert_eq!(wan.frame_step, 4);
        assert_eq!(wan.limits.max_frames, Some(121));
        assert_eq!(wan.limits.max_pixel_frames, Some(832 * 480 * 49));
        assert!(wan.continues.is_none());
        let s2v = caps_from_instance(&all[1]).unwrap();
        assert!(s2v.speech && s2v.needs_speech && !s2v.text);
        assert_eq!(s2v.limits.fixed_fps, Some(16));
        let ltx = caps_from_instance(&all[2]).unwrap();
        assert!(ltx.sound);
        assert_eq!(ltx.frame_step, 8);
        assert_eq!(
            ltx.continues,
            Some(VideoContinue {
                overlap_frames: 25,
                overlap_step: 8
            })
        );
        // Defaults where the server says nothing.
        let broken = caps_from_instance(&all[3]).unwrap();
        assert_eq!(broken.limits.default_size, "832x480");
        assert_eq!(broken.limits.default_frames, 33);
    }

    #[test]
    fn a_job_reads_as_the_window_reads_it() {
        let job = read_job(&json!({
            "id": "j1", "status": "running", "phase": "denoising",
            "progress": { "step": 3, "total_steps": 20 }
        }))
        .unwrap();
        assert_eq!(
            progress_of(&job),
            VideoProgress {
                step: Some(3),
                total_steps: Some(20),
                ..VideoProgress::phase(VideoPhase::Generating)
            }
        );
        let queued =
            read_job(&json!({ "id": "j1", "status": "queued", "queue_position": 2 })).unwrap();
        assert_eq!(progress_of(&queued).ahead, Some(2));
        let failed =
            read_job(&json!({ "id": "j", "status": "failed", "error": { "message": "oom" } }));
        assert_eq!(failed.unwrap().error.as_deref(), Some("oom"));
        assert!(read_job(&json!({ "status": "queued" })).is_none());
    }

    #[test]
    fn the_body_is_the_windows() {
        let mut req = request();
        req.negative_prompt = " blur ".into();
        assert_eq!(
            job_body(&req, "ti2v"),
            json!({ "model": "ti2v", "prompt": "a fox runs", "size": "832x480", "fps": 24,
                "seed": 7, "output_format": "webm", "frames": 33, "negative_prompt": "blur" })
        );
        // Speech with no length asked for: the server follows the speech.
        req.audio = Some(CachedFile::default());
        req.follow_audio = true;
        assert!(job_body(&req, "s2v").get("frames").is_none());
        // A kept clip and a continuation are AVI.
        let kept = VideoRequest {
            keep: true,
            ..request()
        };
        assert_eq!(job_body(&kept, "ltx")["keep_latent"], true);
        assert_eq!(job_body(&kept, "ltx")["output_format"], "avi");
        let next = VideoRequest {
            continue_from: Some(ContinueFrom {
                job_id: "j0".into(),
                overlap_frames: 25,
            }),
            keep: true,
            start_image: Some(CachedFile::default()),
            ..request()
        };
        let body = job_body(&next, "ltx");
        assert_eq!(body["continue_from"], "j0");
        assert_eq!(body["overlap_frames"], 25);
        assert!(body.get("keep_latent").is_none());
        // A continuation takes no picture.
        assert!(job_files(&next).is_empty());
    }

    #[test]
    fn refusals_are_of_the_windows_kinds() {
        let e = refusal(
            400,
            r#"{"error":{"message":"prompt is unsafe","code":"content_rejected"}}"#,
            JOBS_ROUTE,
        );
        assert_eq!(e.kind, VideoErrorKind::Rejected);
        assert_eq!(
            e.message,
            "llama-toolchest refused /v1/videos/jobs: prompt is unsafe"
        );
        assert_eq!(e.code.as_deref(), Some("content_rejected"));
        assert!(!e.pass_over());
        let busy = refusal(
            503,
            r#"{"error":{"message":"measuring","code":"backend_unavailable"}}"#,
            JOBS_ROUTE,
        );
        assert_eq!(busy.kind, VideoErrorKind::Unconfigured);
        assert!(busy.pass_over());
        let speech = refusal(400, r#"{"error":{"code":"over_limit"}}"#, JOBS_ROUTE);
        assert!(speech.message.starts_with("The clip would be longer"));
        assert_eq!(
            refusal(401, "", JOBS_ROUTE).message,
            "llama-toolchest refused the API key."
        );
    }

    #[tokio::test]
    async fn caps_come_from_the_instance_and_a_missing_one_passes_over() {
        let base = serve(Fake::default()).await;
        let cancel = CancellationToken::new();
        let caps = capabilities(&entry("a", &base, "ltx-2.5"), &cancel)
            .await
            .unwrap();
        assert!(caps.sound && caps.continues.is_some());
        let gone = capabilities(&entry("b", &base, "nope"), &cancel)
            .await
            .unwrap_err();
        assert_eq!(gone.kind, VideoErrorKind::Unconfigured);
        assert!(
            gone.message.starts_with("nope is not on 127.0.0.1:"),
            "{gone}"
        );
        let broken = capabilities(&entry("c", &base, "broken"), &cancel)
            .await
            .unwrap_err();
        assert_eq!(
            broken.message,
            "broken is failed — check it in llama-toolchest."
        );
        let away = capabilities(&entry("d", "http://127.0.0.1:9", "ti2v"), &cancel)
            .await
            .unwrap_err();
        assert_eq!(away.kind, VideoErrorKind::Unreachable);
        assert!(away.pass_over());
    }

    #[tokio::test]
    async fn a_clip_is_polled_to_its_end_kept_and_dropped_from_the_server() {
        let fake = Fake::default();
        *fake.polls.lock().unwrap() = vec![
            json!({ "id": "j1", "status": "running", "phase": "denoising",
                "progress": { "step": 4, "total_steps": 8 } }),
            done("j1", json!({})),
        ];
        let base = serve(fake.clone()).await;
        let c = caches();
        let heard = Mutex::new(Vec::new());
        let on = |u: VideoUpdate| heard.lock().unwrap().push(u);
        let cancel = CancellationToken::new();
        let (made, handle) = generate(
            &entry("wan", &base, "ti2v"),
            &request(),
            run_with(&c.owner, &on, &cancel, &c.env),
        )
        .await
        .unwrap();
        assert_eq!(made.model, "wan");
        assert_eq!((made.width, made.height, made.frames), (832, 480, 33));
        assert_eq!(made.mime, "video/webm");
        assert!(!made.kept && !made.continued);
        assert!(made.url.ends_with(&made.hash));
        let bytes =
            crate::audio_cache::store::read_bytes(&c.env.db.user(), &c.env.audio_dir, &made.hash)
                .unwrap();
        assert_eq!(bytes, b"WEBM video");
        let handle = handle.unwrap();
        assert_eq!((handle.id.as_str(), handle.model.as_str()), ("j1", "ti2v"));
        assert_eq!(
            (handle.entry_id.as_str(), handle.key_id.as_str()),
            ("wan", "k")
        );
        // JSON, with no pictures.
        let posted = fake.posted.lock().unwrap().clone();
        assert!(posted[0].0.starts_with("application/json"), "{posted:?}");
        let heard = heard.lock().unwrap().clone();
        assert!(matches!(heard[0], VideoUpdate::Handed(_)));
        assert!(heard.contains(&VideoUpdate::Progress(VideoProgress {
            step: Some(4),
            total_steps: Some(8),
            ..VideoProgress::phase(VideoPhase::Generating)
        })));
        assert_eq!(
            heard.last(),
            Some(&VideoUpdate::Progress(VideoProgress::phase(
                VideoPhase::Saving
            )))
        );
        assert_eq!(deleted(&fake).await, ["j1"]);
    }

    /// A small real PNG.
    fn png() -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(4, 2, image::Rgba([255, 0, 0, 255]));
        let mut out = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    #[tokio::test]
    async fn a_start_picture_and_speech_go_as_form_parts_from_the_caches() {
        let fake = Fake::default();
        *fake.polls.lock().unwrap() = vec![done("j1", json!({ "frames": 50, "fps": 16 }))];
        let base = serve(fake.clone()).await;
        let c = caches();
        let picture = crate::image_cache::store_generated(
            &c.env.db.user(),
            &c.env.image_dir,
            &png(),
            "image/png".into(),
            4,
            2,
            None,
        )
        .unwrap();
        let speech = crate::audio_cache::store::store_bytes(
            &c.env.db.user(),
            &c.env.audio_dir,
            b"RIFF fake speech",
            "audio/wav",
            None,
            None,
        )
        .unwrap();
        let req = VideoRequest {
            start_image: Some(CachedFile {
                name: "face.png".into(),
                hash: picture,
            }),
            audio: Some(CachedFile {
                name: "line.wav".into(),
                hash: speech.hash,
            }),
            follow_audio: true,
            fps: 16,
            ..request()
        };
        let cancel = CancellationToken::new();
        let (made, _) = generate(
            &entry("s2v", &base, "s2v"),
            &req,
            run_with(&c.owner, &|_| {}, &cancel, &c.env),
        )
        .await
        .unwrap();
        // The server's own length, since a speaking clip follows its speech.
        assert_eq!((made.frames, made.fps), (50, 16.0));
        let (ctype, body) = fake.posted.lock().unwrap()[0].clone();
        assert!(ctype.starts_with("multipart/form-data"), "{ctype}");
        for want in [
            "name=\"start_image\"; filename=\"face.png\"",
            "name=\"audio\"; filename=\"line.wav\"",
            "RIFF fake speech",
            "name=\"prompt\"\r\n\r\na fox runs\r\n",
            "name=\"fps\"\r\n\r\n16\r\n",
        ] {
            assert!(body.contains(want), "{want:?} missing from {body:?}");
        }
        assert!(!body.contains("name=\"frames\""));

        // A model that can't speak is refused before anything is sent.
        let refused = generate(
            &entry("wan", &base, "ti2v"),
            &req,
            run_with(&c.owner, &|_| {}, &cancel, &c.env),
        )
        .await
        .unwrap_err();
        assert_eq!(refused.message, "ti2v can't make someone speak.");
        assert!(refused.pass_over());
        assert_eq!(fake.posted.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn a_kept_clip_is_continued_then_let_go_of() {
        let fake = Fake::default();
        *fake.polls.lock().unwrap() = vec![done("j1", json!({ "kept": true }))];
        let base = serve(fake.clone()).await;
        let c = caches();
        let cancel = CancellationToken::new();
        let ltx = entry("ltx", &base, "ltx-2.5");
        let kept = VideoRequest {
            keep: true,
            ..request()
        };
        let (first, handle) = generate(&ltx, &kept, run_with(&c.owner, &|_| {}, &cancel, &c.env))
            .await
            .unwrap();
        assert!(first.kept);
        // Kept on the server for the clip that continues it.
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert!(fake.deleted.lock().unwrap().is_empty());
        let handle = handle.unwrap();

        *fake.asked.lock().unwrap() = 0;
        *fake.polls.lock().unwrap() = vec![done(
            "j1",
            json!({ "segment_url": "/v1/videos/jobs/j1/segment", "segment_frames": 24 }),
        )];
        let next = VideoRequest {
            continue_from: Some(ContinueFrom {
                job_id: handle.id.clone(),
                overlap_frames: 25,
            }),
            ..request()
        };
        let (second, _) = generate(&ltx, &next, run_with(&c.owner, &|_| {}, &cancel, &c.env))
            .await
            .unwrap();
        assert!(second.continued && !second.kept);
        // The new part alone.
        assert_eq!(second.frames, 24);
        assert_eq!(
            fake.fetched.lock().unwrap().last().map(String::as_str),
            Some("segment")
        );
        let body: Value = serde_json::from_str(&fake.posted.lock().unwrap()[1].1).unwrap();
        assert_eq!(body["continue_from"], "j1");
        assert_eq!(body["output_format"], "avi");

        fake.deleted.lock().unwrap().clear();
        release(&handle, "sk-video").await;
        assert_eq!(*fake.deleted.lock().unwrap(), ["j1"]);
    }

    #[tokio::test]
    async fn a_refused_prompt_is_rejected_and_a_failed_start_passes_over() {
        let fake = Fake::default();
        *fake.refuse.lock().unwrap() = Some((
            StatusCode::BAD_REQUEST,
            json!({ "error": { "message": "prompt is unsafe", "code": "content_rejected" } }),
        ));
        let base = serve(fake.clone()).await;
        let c = caches();
        let cancel = CancellationToken::new();
        let wan = entry("wan", &base, "ti2v");
        let run = run_with(&c.owner, &|_| {}, &cancel, &c.env);
        let refused = generate(&wan, &request(), run).await.unwrap_err();
        assert_eq!(refused.kind, VideoErrorKind::Rejected);
        assert_eq!(refused.status, Some(400));
        assert!(!refused.pass_over());

        *fake.polls.lock().unwrap() = vec![json!({ "id": "j1", "status": "failed",
            "error": "starting the backend: not enough VRAM" })];
        let failed = generate(&wan, &request(), run).await.unwrap_err();
        assert_eq!(
            failed.message,
            "llama-toolchest: starting the backend: not enough VRAM"
        );
        assert!(failed.pass_over());
    }

    #[tokio::test]
    async fn a_stop_cancels_the_job_on_the_server() {
        let fake = Fake::default();
        *fake.polls.lock().unwrap() = vec![json!({ "id": "j1", "status": "running" })];
        let base = serve(fake.clone()).await;
        let c = caches();
        let cancel = CancellationToken::new();
        let stop = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(60)).await;
            stop.cancel();
        });
        let e = generate(
            &entry("wan", &base, "ti2v"),
            &request(),
            run_with(&c.owner, &|_| {}, &cancel, &c.env),
        )
        .await
        .unwrap_err();
        assert_eq!(e.kind, VideoErrorKind::Cancelled);
        assert_eq!(deleted(&fake).await, ["j1"]);
    }

    #[tokio::test]
    async fn a_job_is_followed_again_from_its_handle() {
        let fake = Fake::default();
        *fake.polls.lock().unwrap() = vec![done("j9", json!({}))];
        let base = serve(fake.clone()).await;
        let c = caches();
        let cancel = CancellationToken::new();
        let handle = VideoJobHandle {
            backend: TOOLCHEST.into(),
            base_url: base.clone(),
            id: "j9".into(),
            model: "ti2v".into(),
            entry_id: "wan".into(),
            ..VideoJobHandle::default()
        };
        let wan = entry("wan", &base, "ti2v");
        let run = run_with(&c.owner, &|_| {}, &cancel, &c.env);
        let made = resume(Some(&wan), &handle, "", &request(), run)
            .await
            .unwrap();
        assert_eq!(made.model, "wan");
        // A model since changed is named by the instance.
        *fake.asked.lock().unwrap() = 0;
        let made = resume(None, &handle, "", &request(), run).await.unwrap();
        assert_eq!(made.model, "ti2v");
    }

    /// The live tests' setup: the server in `HARUSPEX_VIDEO_TOOLCHEST`
    /// (compute2 by default), the instance in `HARUSPEX_VIDEO_TOOLCHEST_MODEL`
    /// (`default` when unset), and caches that poll as the app does.
    async fn live_setup(default: &str) -> (Entry, VideoCaps, Caches) {
        let base = std::env::var("HARUSPEX_VIDEO_TOOLCHEST")
            .unwrap_or_else(|_| "http://compute2:3000".to_string());
        let model =
            std::env::var("HARUSPEX_VIDEO_TOOLCHEST_MODEL").unwrap_or_else(|_| default.to_string());
        let mut live = entry(&model, &base, &model);
        live.api_key = std::env::var("HARUSPEX_VIDEO_TOOLCHEST_KEY").unwrap_or_default();
        let caps = capabilities(&live, &CancellationToken::new())
            .await
            .unwrap();
        let mut c = caches();
        c.env.poll = super::super::video::POLL;
        (live, caps, c)
    }

    /// A one-second request at the instance's default size.
    fn live_request(caps: &VideoCaps, model: &str, prompt: &str) -> VideoRequest {
        let fit = haruspex_core::job_video::fit_clip(
            &caps.limits,
            model,
            Some(1.0),
            false,
            caps.frame_step,
        );
        VideoRequest {
            title: "Live".into(),
            prompt: prompt.into(),
            width: fit.width,
            height: fit.height,
            frames: fit.frames,
            fps: fit.fps,
            seed: 7,
            ..VideoRequest::default()
        }
    }

    /// Prints each change of progress, not every poll.
    fn live_listener() -> impl Fn(VideoUpdate) + Send + Sync {
        let last = Mutex::new(String::new());
        move |u: VideoUpdate| {
            let line = format!("{u:?}");
            let mut last = last.lock().unwrap();
            if *last != line {
                eprintln!("{line}");
                *last = line;
            }
        }
    }

    /// Copies a clip to `HARUSPEX_LIVE_OUT`, when set: the cache is a temp
    /// folder.
    fn keep_live(c: &Caches, made: &VideoResult) {
        let Ok(out) = std::env::var("HARUSPEX_LIVE_OUT") else {
            return;
        };
        std::fs::create_dir_all(&out).unwrap();
        for file in std::fs::read_dir(&c.env.audio_dir).unwrap().flatten() {
            if file.file_name().to_string_lossy().starts_with(&made.hash) {
                let to = std::path::Path::new(&out).join(file.file_name());
                std::fs::copy(file.path(), &to).unwrap();
                eprintln!("kept {}", to.display());
            }
        }
    }

    /// One second of clip on a real server, at the instance's default size:
    /// `HARUSPEX_VIDEO_TOOLCHEST=http://host:3000 cargo test -- --ignored
    /// live_toolchest_clip` (`HARUSPEX_VIDEO_TOOLCHEST_MODEL` names the
    /// instance; `ti2v` by default).
    #[tokio::test]
    #[ignore]
    async fn live_toolchest_clip() {
        let (live, caps, c) = live_setup("ti2v").await;
        let req = live_request(
            &caps,
            &live.model,
            "a red fox trots through fresh snow, side view",
        );
        let (on, cancel) = (live_listener(), CancellationToken::new());
        let started = std::time::Instant::now();
        let (made, _) = generate(&live, &req, run_with(&c.owner, &on, &cancel, &c.env))
            .await
            .unwrap();
        eprintln!("{made:?} in {:?}", started.elapsed());
        assert!(!made.hash.is_empty());
        keep_live(&c, &made);
    }

    /// A kept clip continued on a real server, then let go of:
    /// `live_toolchest_continue`, set up as `live_toolchest_clip` (`ltx25`
    /// by default; the instance must advertise `continue`).
    #[tokio::test]
    #[ignore]
    async fn live_toolchest_continue() {
        let (live, caps, c) = live_setup("ltx25").await;
        let overlap = caps
            .continues
            .clone()
            .expect("the instance can't continue a clip");
        let (on, cancel) = (live_listener(), CancellationToken::new());
        let first = VideoRequest {
            keep: true,
            ..live_request(
                &caps,
                &live.model,
                "a red fox trots through fresh snow, side view",
            )
        };
        let (made, handle) = generate(&live, &first, run_with(&c.owner, &on, &cancel, &c.env))
            .await
            .unwrap();
        eprintln!("{made:?}");
        assert!(made.kept);
        keep_live(&c, &made);
        let handle = handle.unwrap();
        let next = VideoRequest {
            continue_from: Some(ContinueFrom {
                job_id: handle.id.clone(),
                overlap_frames: overlap.overlap_frames,
            }),
            ..live_request(&caps, &live.model, "the fox stops and looks at the camera")
        };
        // A continuation's frames count the overlap it holds, as the
        // sequence planner asks: a second more of clip.
        let next = VideoRequest {
            frames: next.frames + overlap.overlap_frames - 1,
            ..next
        };
        let (more, _) = generate(&live, &next, run_with(&c.owner, &on, &cancel, &c.env))
            .await
            .unwrap();
        eprintln!("{more:?}");
        assert!(more.continued);
        assert!(more.frames < next.frames, "the new part alone");
        keep_live(&c, &more);
        release(&handle, &live.api_key).await;
    }
}
