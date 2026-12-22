//! Clips for jobs: the video models of Settings → Video generation, as a job
//! that makes clips (the video sequence job) reaches them.
//!
//! The video backends live in the host (the app's `host_tools/media`), so the
//! core asks through [`JobVideoHost`]. It is the Rust side of what the
//! window's job calls in `src/lib/videogen/`: the models in order with what
//! they last said they can do, a model's capabilities now, one clip on a
//! named model or on the first that can make it (`routeVideo`), and letting
//! go of a kept clip. A core with no host makes no clips.
//!
//! The vocabulary is `src/lib/videogen/types.ts`'s, cut to what jobs use. The
//! pure parts of `route.ts` (what a request needs, and what a model can't do
//! of it) and `fit.ts` (a clip's size and length within a model's limits) are
//! here too, so the job and the host share one copy.

use std::collections::BTreeMap;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

/// What the router says when Settings → Video generation has no model on.
pub const NOT_SET_UP: &str =
    "Video generation is not set up. The user can add a video model in Settings → Video generation.";

/// How a video instance continues a kept clip (`VideoContinue`): the new clip
/// holds the last `overlap_frames` of the old one, `1 + overlap_step × k`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VideoContinue {
    pub overlap_frames: u32,
    pub overlap_step: u32,
}

/// What a video model makes by default, and the most it can (`VideoLimits`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct VideoLimits {
    pub default_fps: u32,
    pub default_frames: u32,
    /// `WxH`.
    pub default_size: String,
    /// `None` when the model names no limit.
    pub max_frames: Option<u32>,
    pub max_size: Option<String>,
    /// Frames × width × height the instance was measured for; `None` from a
    /// server that doesn't say.
    pub max_pixel_frames: Option<u64>,
    /// The one frame rate the model makes, when it makes no other.
    pub fixed_fps: Option<u32>,
    /// How the instance continues a clip; `None` when it can't.
    #[serde(rename = "continue", skip_serializing_if = "Option::is_none")]
    pub continues: Option<VideoContinue>,
}

/// toolchest's defaults (`videoLimits` in `src/lib/toolchest/models.ts`).
impl Default for VideoLimits {
    fn default() -> Self {
        Self {
            default_fps: 24,
            default_frames: 33,
            default_size: "832x480".to_string(),
            max_frames: None,
            max_size: None,
            max_pixel_frames: None,
            fixed_fps: None,
            continues: None,
        }
    }
}

/// What one video model can do and make (`VideoCaps`), as Settings keeps it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct VideoCaps {
    /// A clip from the prompt alone.
    pub text: bool,
    pub start_image: bool,
    pub end_image: bool,
    /// A person in the start image says the given speech.
    pub speech: bool,
    /// It makes nothing without speech.
    pub needs_speech: bool,
    /// The clip has its own sound track.
    pub sound: bool,
    /// It keeps the look of reference pictures.
    pub references: bool,
    pub limits: VideoLimits,
    /// It continues a kept clip; `None` when it can't.
    #[serde(rename = "continue", skip_serializing_if = "Option::is_none")]
    pub continues: Option<VideoContinue>,
    /// Frame counts are `frame_step × n + 1`: 4 for Wan, 8 for LTX.
    pub frame_step: u32,
    /// Empty when the backend doesn't say.
    pub licence: String,
    /// `None` when the licence isn't one Haruspex knows.
    pub commercial_use: Option<bool>,
}

impl Default for VideoCaps {
    fn default() -> Self {
        Self {
            text: false,
            start_image: false,
            end_image: false,
            speech: false,
            needs_speech: false,
            sound: false,
            references: false,
            limits: VideoLimits::default(),
            continues: None,
            frame_step: 4,
            licence: String::new(),
            commercial_use: None,
        }
    }
}

/// A file a request sends, by its hash in the image or audio cache.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CachedFile {
    pub name: String,
    pub hash: String,
}

/// The kept clip a request continues, and how many of its last frames the new
/// clip holds.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContinueFrom {
    pub job_id: String,
    pub overlap_frames: u32,
}

/// One clip, settled: its size and frame count already fit the model
/// (`VideoRequest`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct VideoRequest {
    /// What the player and a saved file are called.
    pub title: String,
    pub prompt: String,
    /// Empty for none.
    pub negative_prompt: String,
    pub width: u32,
    pub height: u32,
    pub frames: u32,
    pub fps: u32,
    pub seed: u64,
    /// A picture in the image cache the clip starts from.
    pub start_image: Option<CachedFile>,
    /// A picture in the image cache the clip ends on.
    pub end_image: Option<CachedFile>,
    /// Pictures in the image cache whose look the clip keeps.
    pub references: Vec<CachedFile>,
    /// Speech in the audio cache the clip's person says.
    pub audio: Option<CachedFile>,
    /// Send no length: the server makes the clip as long as `audio`.
    pub follow_audio: bool,
    /// Keep the clip's latent on the server, so a later clip can continue it.
    pub keep: bool,
    /// Continue a kept clip; it takes no start or end picture, and the result
    /// is the new part alone.
    pub continue_from: Option<ContinueFrom>,
}

/// The speech in a kept clip's last second, which a continuation holds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum HeldSpeech {
    Silent,
    /// Exactly what is said there.
    Words {
        text: String,
    },
    Unknown,
}

/// A finished clip, in the audio cache (`VideoResult`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct VideoResult {
    pub hash: String,
    /// Its `haruspex-video:` URL.
    pub url: String,
    pub mime: String,
    pub width: u32,
    pub height: u32,
    pub frames: u32,
    pub fps: f64,
    pub seed: u64,
    /// The video model that made it.
    pub model: String,
    pub has_audio: bool,
    /// What it cost in US dollars, from a backend that charges and said so.
    pub cost_usd: Option<f64>,
    /// The server kept the clip's latent, so a later clip can continue it.
    pub kept: bool,
    /// A continuation: the clip is its new part alone.
    pub continued: bool,
    /// What its last second says, from a server that reports it.
    pub held: Option<HeldSpeech>,
}

/// A job a server holds (`VideoJobHandle`): enough to follow it to its end,
/// or let go of its kept clip, on the server it went to, whatever the
/// settings say now. Plain JSON, so a job can save it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct VideoJobHandle {
    /// The backend kind (`llama-toolchest`, …).
    pub backend: String,
    pub base_url: String,
    pub id: String,
    pub model: String,
    /// The API key's id in Settings → API keys; empty for none.
    pub key_id: String,
    /// The video model it was sent for.
    pub entry_id: String,
    /// What one backend needs to follow it, such as ComfyUI's client id.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, String>,
}

/// Where a clip is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VideoPhase {
    Queued,
    Starting,
    Generating,
    Saving,
}

/// How a clip is doing (`VideoProgress`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VideoProgress {
    pub phase: VideoPhase,
    /// While queued, the jobs ahead of this one.
    pub ahead: Option<u32>,
    pub step: Option<u32>,
    pub total_steps: Option<u32>,
}

impl VideoProgress {
    pub fn phase(phase: VideoPhase) -> Self {
        Self {
            phase,
            ahead: None,
            step: None,
            total_steps: None,
        }
    }
}

/// What a backend says while it makes a clip: how it is doing
/// (`onProgress`), and the job a server took, once it has (`onHandle`). A
/// job saves the handle, to follow the clip again after a restart.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VideoUpdate {
    Progress(VideoProgress),
    Handed(VideoJobHandle),
}

/// Why a clip failed (`VideoBackendErrorKind`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoErrorKind {
    Unconfigured,
    Unreachable,
    Timeout,
    Rejected,
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VideoError {
    pub kind: VideoErrorKind,
    pub message: String,
    /// The server's status, when it refused.
    pub status: Option<u16>,
    /// The server's own error code, when it gave one.
    pub code: Option<String>,
}

impl VideoError {
    pub fn new(kind: VideoErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            status: None,
            code: None,
        }
    }

    pub fn cancelled() -> Self {
        Self::new(VideoErrorKind::Cancelled, "Cancelled.")
    }

    /// The model isn't set up to make anything: `message` says what's missing.
    pub fn unconfigured(message: impl Into<String>) -> Self {
        Self::new(VideoErrorKind::Unconfigured, message)
    }

    /// Whether the next model may be tried (`passOver`): the server is away,
    /// the model isn't there, or the server couldn't start it.
    pub fn pass_over(&self) -> bool {
        match self.kind {
            VideoErrorKind::Unreachable | VideoErrorKind::Unconfigured => true,
            VideoErrorKind::Rejected => could_not_start(&self.message),
            _ => false,
        }
    }
}

impl std::fmt::Display for VideoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// A server that could not start the model, not a request it refused
/// (`couldNotStart`): another model may fit, or the same one later.
pub fn could_not_start(message: &str) -> bool {
    let lower = message.to_lowercase();
    [
        "starting the backend",
        "not enough vram",
        "failed to load the model",
    ]
    .iter()
    .any(|phrase| lower.contains(phrase))
}

/// One video model of Settings → Video generation, as a job sees it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VideoModel {
    /// Stable across edits.
    pub id: String,
    /// What Settings shows, and what the chat model names.
    pub name: String,
    /// The backend kind (`llama-toolchest`, `comfyui`, `openrouter`).
    pub backend: String,
    /// The server's address; empty for none.
    pub url: String,
    /// What its last probe said it can do; `None` before one answered.
    pub caps: Option<VideoCaps>,
}

/// What a request asks of a video model (`VideoNeed`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VideoNeed {
    /// No start image: the clip comes from the prompt alone.
    pub text: bool,
    pub start_image: bool,
    pub end_image: bool,
    pub speech: bool,
    pub sound: bool,
    pub references: bool,
}

/// What `request` needs (`needOf`); `sound` comes from the call, since a
/// request doesn't say.
pub fn need_of(request: &VideoRequest, sound: bool) -> VideoNeed {
    VideoNeed {
        text: request.start_image.is_none(),
        start_image: request.start_image.is_some(),
        end_image: request.end_image.is_some(),
        speech: request.audio.is_some(),
        sound,
        references: !request.references.is_empty(),
    }
}

/// What `caps` can't do of `need`, as phrases (`cantDo`); none when it can
/// do it all.
pub fn cant_do(caps: &VideoCaps, need: &VideoNeed) -> Vec<String> {
    let parts = [
        (need.text, caps.text, "make a clip from the prompt alone"),
        (need.start_image, caps.start_image, "start from a picture"),
        (need.end_image, caps.end_image, "end on a picture"),
        (need.speech, caps.speech, "make someone speak"),
        (need.sound, caps.sound, "make a clip with sound"),
        (
            need.references,
            caps.references,
            "keep the look of reference pictures",
        ),
    ];
    let mut missing: Vec<String> = parts
        .iter()
        .filter(|(asked, can, _)| *asked && !*can)
        .map(|(_, _, say)| say.to_string())
        .collect();
    // A speaking model makes a person in a picture say something, so it needs both.
    if need.speech && caps.speech && !caps.start_image {
        missing.push("start from a picture".to_string());
    }
    if caps.needs_speech && !need.speech {
        missing.push("make a clip without speech".to_string());
    }
    missing
}

pub fn meets_need(caps: &VideoCaps, need: &VideoNeed) -> bool {
    cant_do(caps, need).is_empty()
}

/// A clip's length in seconds, for a sentence (`clipSeconds`): one decimal
/// at most, `?` with no frame rate.
pub fn clip_seconds(frames: u32, fps: f64) -> String {
    if fps <= 0.0 {
        return "?".to_string();
    }
    let secs = (f64::from(frames) / fps * 10.0).round() / 10.0;
    if secs.fract() == 0.0 {
        format!("{}", secs as i64)
    } else {
        format!("{secs}")
    }
}

/// `WxH` as a size; 832×480 when it isn't one (`sizeOf`).
pub fn size_of(spec: &str) -> (u32, u32) {
    let mut parts = spec.split('x').map(|n| n.trim().parse::<u32>().ok());
    match (parts.next().flatten(), parts.next().flatten()) {
        (Some(w), Some(h)) if w > 0 && h > 0 => (w, h),
        _ => (832, 480),
    }
}

/// The frame counts a model takes, `step × n + 1`, at most `n` (`stepFrames`).
pub fn step_frames(n: u32, step: u32) -> u32 {
    let step = i64::from(step.max(1));
    let n = i64::from(n);
    let frames = (n - 1).div_euclid(step) * step + 1;
    u32::try_from(frames.max(1)).unwrap_or(1)
}

/// The most frames `width`×`height` fits in the memory the instance was
/// measured for; `None` with no measurement.
fn frames_by_memory(limits: &VideoLimits, width: u32, height: u32) -> Option<u64> {
    let pixels = u64::from(width) * u64::from(height);
    limits
        .max_pixel_frames
        .filter(|n| *n > 0 && pixels > 0)
        .map(|n| n / pixels)
}

/// The most frames the model makes at `width`×`height` (`maxClipFrames`):
/// its limit, or what its memory was measured for. `None` for no limit.
pub fn max_clip_frames(limits: &VideoLimits, width: u32, height: u32) -> Option<u64> {
    let by_memory = frames_by_memory(limits, width, height);
    let by_limit = limits.max_frames.map(u64::from);
    match (by_limit, by_memory) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

/// A clip's size and length within a model's limits (`fitClip`), with a note
/// when the length had to come down.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FittedClip {
    pub width: u32,
    pub height: u32,
    pub frames: u32,
    pub fps: u32,
    pub note: Option<String>,
}

/// The size and frame count for a clip of `seconds` (the model's default
/// length for `None`), the way round `portrait` asks, on a model whose
/// limits are `limits`; `instance` names it in the note.
pub fn fit_clip(
    limits: &VideoLimits,
    instance: &str,
    seconds: Option<f64>,
    portrait: bool,
    frame_step: u32,
) -> FittedClip {
    let (base_w, base_h) = size_of(&limits.default_size);
    let landscape = base_w >= base_h;
    let turn = portrait == landscape;
    let (width, height) = if turn {
        (base_h, base_w)
    } else {
        (base_w, base_h)
    };
    let fps = limits.fixed_fps.unwrap_or(limits.default_fps);
    let asked = match seconds {
        Some(s) => {
            let n = (s * f64::from(fps)).round() + 1.0;
            if n >= f64::from(u32::MAX) {
                u32::MAX
            } else {
                n.max(0.0) as u32
            }
        }
        None => limits.default_frames,
    };
    let want = step_frames(asked, frame_step);
    let by_memory = frames_by_memory(limits, width, height);
    let cap = max_clip_frames(limits, width, height);
    if cap.is_none_or(|cap| u64::from(want) <= cap) {
        return FittedClip {
            width,
            height,
            frames: want,
            fps,
            note: None,
        };
    }
    let cap = cap.unwrap_or_default();
    let frames = step_frames(u32::try_from(cap).unwrap_or(u32::MAX), frame_step);
    let by_limit = limits.max_frames.map(u64::from);
    let memory_bound = match (by_memory, by_limit) {
        (Some(m), Some(l)) => m <= l,
        (Some(_), None) => true,
        (None, _) => false,
    };
    let why = if memory_bound {
        format!(
            "{instance} is measured for no more at {width}×{height}; measuring it larger on llama-toolchest's Server page allows longer clips."
        )
    } else {
        format!(
            "{instance} makes at most {} frames.",
            limits.max_frames.unwrap_or_default()
        )
    };
    FittedClip {
        width,
        height,
        frames,
        fps,
        note: Some(format!(
            "Shortened to {} s ({frames} frames): {why}",
            clip_seconds(frames, f64::from(fps))
        )),
    }
}

/// The longest landscape clip `caps` makes (`longestClip`).
pub fn longest_clip(caps: &VideoCaps) -> FittedClip {
    fit_clip(&caps.limits, "", Some(1e6), false, caps.frame_step)
}

/// The host's video models, as a job makes clips with them.
#[async_trait]
pub trait JobVideoHost: Send + Sync {
    /// The video models that are on, in the user's order, with what each
    /// last said it can do.
    fn models(&self) -> Vec<VideoModel>;

    /// What the model `model_id` can do now, asking its server
    /// (`readyEntry`); why not, when it can't make clips at all.
    async fn capabilities(&self, model_id: &str) -> Result<VideoCaps, VideoError>;

    /// Make one clip on `model_id`, or with `None` on the first model that
    /// can do what `request` needs (`routeVideo`). `on` hears how it is
    /// doing and the job the server took. The handle comes back too, for a
    /// kept clip to be let go of later; `None` from a backend with no job.
    async fn generate(
        &self,
        model_id: Option<&str>,
        request: &VideoRequest,
        on: &(dyn Fn(VideoUpdate) + Send + Sync),
        cancel: &crate::inference::CancellationToken,
    ) -> Result<(VideoResult, Option<VideoJobHandle>), VideoError>;

    /// Follow a job an earlier run sent to its end, on the server its handle
    /// names. Fails when the server no longer has it.
    async fn resume(
        &self,
        handle: &VideoJobHandle,
        request: &VideoRequest,
        on: &(dyn Fn(VideoUpdate) + Send + Sync),
        cancel: &crate::inference::CancellationToken,
    ) -> Result<VideoResult, VideoError>;

    /// Let go of a kept clip the server holds for a continuation, once
    /// nothing will continue it. Never fails.
    async fn release(&self, handle: &VideoJobHandle);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limits(json: serde_json::Value) -> VideoLimits {
        serde_json::from_value(json).unwrap()
    }

    #[test]
    fn seconds_read_as_the_page_writes_them() {
        assert_eq!(clip_seconds(81, 16.0), "5.1");
        assert_eq!(clip_seconds(48, 24.0), "2");
        assert_eq!(clip_seconds(33, 0.0), "?");
    }

    #[test]
    fn a_bad_size_is_the_default_one() {
        assert_eq!(size_of("1280x704"), (1280, 704));
        assert_eq!(size_of("wide"), (832, 480));
        assert_eq!(size_of("0x480"), (832, 480));
    }

    #[test]
    fn frame_counts_are_a_step_and_one() {
        assert_eq!(step_frames(33, 4), 33);
        assert_eq!(step_frames(35, 4), 33);
        assert_eq!(step_frames(50, 8), 49);
        assert_eq!(step_frames(0, 4), 1);
        assert_eq!(step_frames(1, 8), 1);
    }

    #[test]
    fn a_default_clip_is_the_models_default() {
        let l = limits(serde_json::json!({
            "defaultFps": 16, "defaultFrames": 81, "defaultSize": "832x480"
        }));
        let fit = fit_clip(&l, "wan", None, false, 4);
        assert_eq!(
            fit,
            FittedClip {
                width: 832,
                height: 480,
                frames: 81,
                fps: 16,
                note: None
            }
        );
        // Portrait turns it.
        let tall = fit_clip(&l, "wan", Some(2.0), true, 4);
        assert_eq!((tall.width, tall.height, tall.frames), (480, 832, 33));
    }

    #[test]
    fn a_fixed_rate_wins_over_the_default() {
        let l = limits(serde_json::json!({ "defaultFps": 24, "fixedFps": 16 }));
        assert_eq!(fit_clip(&l, "s2v", Some(1.0), false, 4).fps, 16);
    }

    #[test]
    fn a_long_clip_is_shortened_to_the_frame_limit() {
        let l = limits(serde_json::json!({
            "defaultFps": 24, "defaultFrames": 49, "defaultSize": "1280x704", "maxFrames": 121
        }));
        let fit = fit_clip(&l, "ltx", Some(10.0), false, 8);
        assert_eq!(fit.frames, 121);
        assert_eq!(
            fit.note.as_deref(),
            Some("Shortened to 5 s (121 frames): ltx makes at most 121 frames.")
        );
    }

    #[test]
    fn a_long_clip_is_shortened_to_the_measured_memory() {
        let l = limits(serde_json::json!({
            "defaultFps": 16, "defaultFrames": 81, "defaultSize": "832x480",
            "maxFrames": 200, "maxPixelFrames": 832 * 480 * 50
        }));
        let fit = fit_clip(&l, "wan", Some(10.0), false, 4);
        assert_eq!(fit.frames, 49);
        assert_eq!(
            fit.note.as_deref(),
            Some("Shortened to 3.1 s (49 frames): wan is measured for no more at 832×480; measuring it larger on llama-toolchest's Server page allows longer clips.")
        );
        assert_eq!(max_clip_frames(&l, 832, 480), Some(50));
        assert_eq!(max_clip_frames(&VideoLimits::default(), 832, 480), None);
    }

    #[test]
    fn the_longest_clip_is_as_long_as_the_limits_allow() {
        let caps = VideoCaps {
            limits: limits(serde_json::json!({
                "defaultFps": 24, "defaultSize": "1280x704", "maxFrames": 121
            })),
            frame_step: 8,
            ..VideoCaps::default()
        };
        let most = longest_clip(&caps);
        assert_eq!((most.width, most.height, most.frames), (1280, 704, 121));
    }

    #[test]
    fn saved_caps_read_as_the_window_writes_them() {
        let caps: VideoCaps = serde_json::from_value(serde_json::json!({
            "text": true, "startImage": true, "endImage": false, "speech": false,
            "needsSpeech": false, "sound": true,
            "limits": { "defaultFps": 24, "defaultFrames": 49, "defaultSize": "1280x704",
                "maxFrames": null, "maxSize": null, "maxPixelFrames": 1000000,
                "fixedFps": null, "continue": { "overlapFrames": 25, "overlapStep": 8 } },
            "continue": { "overlapFrames": 25, "overlapStep": 8 },
            "frameStep": 8, "licence": "", "commercialUse": null
        }))
        .unwrap();
        assert!(caps.text && caps.sound && !caps.references);
        assert_eq!(caps.frame_step, 8);
        assert_eq!(caps.limits.max_pixel_frames, Some(1_000_000));
        assert_eq!(
            caps.continues,
            Some(VideoContinue {
                overlap_frames: 25,
                overlap_step: 8
            })
        );
    }

    #[test]
    fn what_a_model_cant_do_is_said_as_the_window_says_it() {
        let wan = VideoCaps {
            text: true,
            start_image: true,
            ..VideoCaps::default()
        };
        let req = VideoRequest {
            end_image: Some(CachedFile::default()),
            ..VideoRequest::default()
        };
        let need = need_of(&req, true);
        assert_eq!(
            cant_do(&wan, &need),
            ["end on a picture", "make a clip with sound"]
        );
        assert!(meets_need(&wan, &need_of(&VideoRequest::default(), false)));
        // A speaking model needs speech, and a picture to speak.
        let s2v = VideoCaps {
            speech: true,
            needs_speech: true,
            ..VideoCaps::default()
        };
        assert_eq!(
            cant_do(&s2v, &need_of(&VideoRequest::default(), false)),
            [
                "make a clip from the prompt alone",
                "make a clip without speech"
            ]
        );
        let speaking = VideoRequest {
            audio: Some(CachedFile::default()),
            start_image: Some(CachedFile::default()),
            ..VideoRequest::default()
        };
        assert_eq!(
            cant_do(&s2v, &need_of(&speaking, false)),
            ["start from a picture", "start from a picture"]
        );
    }

    #[test]
    fn errors_that_pass_over_are_the_windows() {
        let e = |kind, m: &str| VideoError::new(kind, m);
        assert!(e(VideoErrorKind::Unreachable, "gone").pass_over());
        assert!(e(VideoErrorKind::Unconfigured, "not there").pass_over());
        assert!(e(VideoErrorKind::Rejected, "llama-toolchest: not enough VRAM").pass_over());
        assert!(!e(VideoErrorKind::Rejected, "bad prompt").pass_over());
        assert!(!VideoError::cancelled().pass_over());
        assert!(!e(VideoErrorKind::Timeout, "slow").pass_over());
    }

    #[test]
    fn a_handle_is_the_json_the_window_saves() {
        let h: VideoJobHandle = serde_json::from_value(serde_json::json!({
            "backend": "llama-toolchest", "baseUrl": "http://x:3000", "id": "j1",
            "model": "ltx", "keyId": "k", "entryId": "e"
        }))
        .unwrap();
        assert_eq!(h.base_url, "http://x:3000");
        assert_eq!(h.entry_id, "e");
        let back = serde_json::to_value(&h).unwrap();
        assert!(back.get("extra").is_none());
        assert_eq!(back["keyId"], "k");
    }
}
