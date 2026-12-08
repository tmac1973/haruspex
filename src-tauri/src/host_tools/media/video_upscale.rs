//! `upscale_video` with no window: a clip made larger and sharper by a video
//! upscaler in Settings → Video generation → Upscalers (a RelayVSR or SeedVR2
//! instance on a llama-toolchest server, `meta.kind: "vupscale"`).
//!
//! The rules, the refusals and the answer are the window tool's
//! (`src/lib/agent/tools/video-upscale.ts`, `src/lib/videogen/upscale.ts`):
//! the clip is converted to MJPEG AVI (`upscale_input_in`), since toolchest
//! reads no MP4, and checked against the upscaler's measured size, so a clip
//! it would refuse is refused here. The clip's sound is put back under the
//! result.
//!
//! What differs, because nobody is there: the call waits for the clip and
//! answers with it. There is no background task and no notice turn.

use haruspex_core::job_video::{VideoError, VideoErrorKind, VideoResult, VideoUpdate};
use haruspex_core::tools::{ToolExecContext, ToolModeProfile, ToolOutput};
use serde_json::{json, Value};

use super::image_upscale::{upscalers_on, Upscaler};
use super::music::Server;
use super::video::{
    answer_with, app_env, host_of, parse_seed, random_seed, with_speech, Env, Owner, Run,
};
use super::video_toolchest::{json_call, upscale, UpscaleRequest, TOOLCHEST};
use super::{failed, owner_of, prepare_save, save_cached_audio, setting, trimmed, HeadlessMedia};
use crate::db::Database;
use crate::video::commands::UpscaleInput;

/// Where the list is, as the answers name it.
pub const UPSCALERS: &str = "Settings → Video generation → Upscalers";
/// The route a build lists for a video upscaler it can drive.
const API: &str = "video.upscale.jobs";
/// stable-diffusion.cpp's limit on a clip's decoded frames, when a build
/// doesn't say.
const MAX_DECODED_BYTES: u64 = 256 * 1024 * 1024;

pub const NO_VIDEO_UPSCALER: &str = "No video upscaler is set in Settings → Video generation → Upscalers. A llama-toolchest server has one when it runs a RelayVSR or SeedVR2 instance.";

/// What a video upscaler takes (`VupscaleLimits`). A clip larger than the
/// one it was measured with is refused, each of width, height and frames on
/// its own; so is one past stable-diffusion.cpp's decoded-frame limit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Limits {
    pub scale: u32,
    /// `relayvsr` or `seedvr2`.
    pub script: String,
    /// 3 × width × height × frames may be no more than this.
    pub max_decoded_bytes: u64,
    /// The measured clip, before scaling; `None` before a measurement.
    pub measured_width: Option<u32>,
    pub measured_height: Option<u32>,
    pub measured_frames: Option<u32>,
}

impl Limits {
    /// As Settings keeps them on the entry (`UpscalerCaps.limits`).
    fn as_json(&self) -> Value {
        json!({
            "scale": self.scale,
            "script": self.script,
            "maxDecodedBytes": self.max_decoded_bytes,
            "measuredWidth": self.measured_width,
            "measuredHeight": self.measured_height,
            "measuredFrames": self.measured_frames,
        })
    }
}

/// A video upscaler instance, as the server lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Instance {
    pub id: String,
    pub state: String,
    pub limits: Limits,
}

/// A positive whole number, or `None`.
fn count(v: Option<&Value>) -> Option<u64> {
    v.and_then(Value::as_f64)
        .filter(|n| n.is_finite() && *n > 0.0)
        .map(|n| n as u64)
}

/// `meta.vupscale`, with the instance's own `meta.scale` behind it
/// (`vupscaleLimits`).
fn limits_of(v: Option<&Value>, scale: Option<u64>) -> Limits {
    let size = trimmed(v.and_then(|v| v.get("measured_size")));
    let mut parts = size
        .split('x')
        .map(|n| n.trim().parse::<u32>().ok().filter(|n| *n > 0));
    let (w, h) = (parts.next().flatten(), parts.next().flatten());
    let small = |n: u64| u32::try_from(n).ok();
    Limits {
        scale: count(v.and_then(|v| v.get("scale")))
            .or(scale)
            .and_then(small)
            .unwrap_or(2),
        script: trimmed(v.and_then(|v| v.get("script"))).to_string(),
        max_decoded_bytes: count(v.and_then(|v| v.get("max_decoded_bytes")))
            .unwrap_or(MAX_DECODED_BYTES),
        measured_width: w,
        measured_height: h,
        measured_frames: count(v.and_then(|v| v.get("measured_frames"))).and_then(small),
    }
}

/// The video upscalers in a `/v1/models` answer (`upscalersIn('video', …)`).
pub fn instances_in(listed: &Value) -> Vec<Instance> {
    listed
        .get("data")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|m| {
            m.get("owned_by").and_then(Value::as_str) == Some(TOOLCHEST)
                && m.pointer("/meta/kind").and_then(Value::as_str) == Some("vupscale")
                && m.pointer("/meta/api")
                    .and_then(Value::as_array)
                    .is_some_and(|api| api.iter().any(|a| a.as_str() == Some(API)))
        })
        .map(|m| Instance {
            id: trimmed(m.get("id")).to_string(),
            state: Some(trimmed(m.pointer("/meta/state")))
                .filter(|s| !s.is_empty())
                .unwrap_or("unknown")
                .to_string(),
            limits: limits_of(m.pointer("/meta/vupscale"), count(m.pointer("/meta/scale"))),
        })
        .filter(|i| !i.id.is_empty())
        .collect()
}

/// A state a toolchest instance can make nothing in (`usable`).
fn unusable(state: &str) -> bool {
    ["failed", "error", "disabled"].contains(&state)
}

/// A video upscaler in the list, read from its server just now (`ListedUpscaler`).
#[derive(Clone, Debug)]
pub struct Listed {
    pub entry: Upscaler,
    /// Its instance on the server.
    pub id: String,
    pub limits: Limits,
}

fn server_of(entry: &Upscaler) -> Server {
    Server {
        base_url: entry.url.trim().to_string(),
        api_key: entry.api_key.clone(),
    }
}

fn unconfigured(message: String) -> VideoError {
    VideoError::new(VideoErrorKind::Unconfigured, message)
}

/// `entry`'s upscaler, read fresh from its server and usable; or why not
/// (`readyUpscaler`). What it learns is kept on the entry, as a probe keeps it.
async fn ready(
    entry: &Upscaler,
    env: &Env,
    cancel: &haruspex_core::inference::CancellationToken,
) -> Result<Instance, VideoError> {
    let server = server_of(entry);
    if server.base_url.is_empty() {
        return Err(unconfigured(format!(
            "{} has no server — {UPSCALERS}.",
            entry.name
        )));
    }
    let id = entry.model.trim();
    if id.is_empty() {
        return Err(unconfigured(format!(
            "{} has no upscaler picked — {UPSCALERS}.",
            entry.name
        )));
    }
    let listed = json_call(server.request("GET", "/v1/models", None), cancel).await?;
    let Some(instance) = instances_in(&listed).into_iter().find(|i| i.id == id) else {
        return Err(unconfigured(format!(
            "{id} is not on {} any more.",
            server.host()
        )));
    };
    if unusable(&instance.state) {
        return Err(unconfigured(format!(
            "{id} is {} — check it in llama-toolchest.",
            instance.state
        )));
    }
    let caps = json!({ "scale": instance.limits.scale, "limits": instance.limits.as_json() });
    super::save_caps(
        &env.db,
        env.events.as_ref(),
        ("videoUpscalers", &entry.id),
        caps.clone(),
        |kept| *kept == caps,
    );
    Ok(instance)
}

/// The list's upscalers whose servers answer, in order; or why none does
/// (`routeUpscale`).
pub async fn route(
    on: &[Upscaler],
    env: &Env,
    cancel: &haruspex_core::inference::CancellationToken,
) -> Result<Vec<Listed>, VideoError> {
    if on.is_empty() {
        return Err(unconfigured(NO_VIDEO_UPSCALER.to_string()));
    }
    let mut listed = Vec::new();
    let mut reasons = Vec::new();
    for entry in on {
        match ready(entry, env, cancel).await {
            Ok(instance) => listed.push(Listed {
                entry: entry.clone(),
                id: instance.id,
                limits: instance.limits,
            }),
            Err(e) if e.kind == VideoErrorKind::Cancelled || cancel.is_cancelled() => {
                return Err(VideoError::cancelled())
            }
            Err(e) => {
                let host = host_of(&entry.url).unwrap_or_default();
                reasons.push(format!(
                    "{} ({host}): {}",
                    entry.name,
                    e.message.trim_end_matches('.')
                ));
            }
        }
    }
    if !listed.is_empty() {
        return Ok(listed);
    }
    Err(VideoError::new(
        VideoErrorKind::Unreachable,
        format!(
            "No video upscaler could be reached: {}.",
            reasons.join("; ")
        ),
    ))
}

/// What the call names an upscaler by: its name in the list.
fn name_of(up: &Listed) -> &str {
    &up.entry.name
}

/// Why `up` won't take `clip`, or `None` when it will (`clipRefusal`).
pub fn clip_refusal(clip: &UpscaleInput, up: &Listed) -> Option<String> {
    let (w, h, f) = (clip.width, clip.height, clip.frames);
    let l = &up.limits;
    let pixels = 3 * u64::from(w) * u64::from(h);
    let most = l.max_decoded_bytes.checked_div(pixels).unwrap_or(u64::MAX);
    if u64::from(f) > most {
        return Some(format!(
            "The clip is {w}×{h} with {f} frames; at that size a video upscaler takes at most {most}. Cut it into parts with the video tools and upscale each."
        ));
    }
    if let (Some(mw), Some(mh)) = (l.measured_width, l.measured_height) {
        if w > mw || h > mh {
            let turned = w <= mh && h <= mw;
            let then = if turned {
                " A portrait clip needs the instance measured for portrait in llama-toolchest."
            } else {
                " Make it smaller first, or measure the instance for a larger clip in llama-toolchest."
            };
            return Some(format!(
                "{} takes clips up to {mw}×{mh}; this one is {w}×{h}.{then}",
                name_of(up)
            ));
        }
    }
    if let Some(mf) = l.measured_frames.filter(|mf| f > *mf) {
        return Some(format!(
            "{} takes up to {mf} frames; this clip has {f}. Cut it into parts with the video tools, or measure the instance for longer clips in llama-toolchest.",
            name_of(up)
        ));
    }
    None
}

/// "relayvsr-x2 (×2), seedvr2-3b (×2)": the upscalers, for a sentence.
pub fn upscaler_list(ups: &[Listed]) -> String {
    ups.iter()
        .map(|u| format!("{} (×{})", name_of(u), u.limits.scale))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The upscaler for `clip`: the one `named`, or the first at `scale` (else
/// the smallest scale there is) that takes it. Or why none will
/// (`pickUpscaler`).
pub fn pick<'a>(
    ups: &'a [Listed],
    clip: &UpscaleInput,
    named: Option<&str>,
    scale: Option<u32>,
) -> Result<&'a Listed, String> {
    if let Some(named) = named {
        let want = named.trim().to_lowercase();
        let up = ups
            .iter()
            .find(|u| name_of(u).to_lowercase() == want)
            .or_else(|| ups.iter().find(|u| u.id == named));
        let Some(up) = up else {
            return Err(format!(
                "There is no video upscaler called {named}. There are: {}.",
                upscaler_list(ups)
            ));
        };
        return clip_refusal(clip, up).map_or(Ok(up), Err);
    }
    let scale = scale
        .or_else(|| ups.iter().map(|u| u.limits.scale).min())
        .unwrap_or(2);
    let at: Vec<&Listed> = ups.iter().filter(|u| u.limits.scale == scale).collect();
    let Some(first) = at.first() else {
        return Err(format!(
            "No video upscaler makes clips {scale} times larger. There are: {}.",
            upscaler_list(ups)
        ));
    };
    at.iter()
        .find(|u| clip_refusal(clip, u).is_none())
        .copied()
        .ok_or_else(|| clip_refusal(clip, first).unwrap_or_default())
}

/// `upscale_video` can run here: a video upscaler is on.
pub fn can_upscale(db: &Database) -> bool {
    super::image_upscale::read_upscalers(setting(db, "videoUpscalers").as_ref())
        .iter()
        .any(|u| !u.disabled)
}

/// The call's arguments, checked.
#[derive(Clone, Debug, PartialEq)]
pub struct Args {
    pub video: String,
    pub scale: Option<u32>,
    pub model: String,
    pub seed: u64,
    pub title: String,
    pub path: String,
    pub overwrite: bool,
}

/// What is wrong with the call before anything is asked of the server
/// (`argsRefusal`), or the call.
pub fn parse_args(args: &Value, profile: ToolModeProfile) -> Result<Args, String> {
    let video = trimmed(args.get("video"));
    if video.is_empty() {
        return Err("upscale_video needs \"video\", the clip.".into());
    }
    if matches!(profile, ToolModeProfile::Shell | ToolModeProfile::Job) {
        return Err("upscale_video needs a chat or a Code session.".into());
    }
    let path = trimmed(args.get("path"));
    if !path.is_empty() && !path.to_lowercase().ends_with(".webm") {
        return Err("path must end in .webm.".into());
    }
    let scale = match args.get("scale") {
        None | Some(Value::Null) => None,
        Some(v) => match v.as_f64() {
            Some(n) if n == 2.0 || n == 4.0 => Some(n as u32),
            _ => return Err("scale is 2 or 4.".into()),
        },
    };
    let seed = parse_seed(args.get("seed"))?.unwrap_or_else(random_seed);
    let text = |key: &str| trimmed(args.get(key)).to_string();
    Ok(Args {
        video: video.to_string(),
        scale,
        model: text("model"),
        seed,
        title: text("title"),
        path: path.to_string(),
        overwrite: args.get("overwrite").and_then(Value::as_bool) == Some(true),
    })
}

/// The hash in one of our clip URLs, or `None` for anything else
/// (`videoHashFromUrl`).
pub fn hash_of(video: &str) -> Option<&str> {
    [
        "haruspex-video://localhost/",
        "http://haruspex-video.localhost/",
    ]
    .iter()
    .find_map(|p| video.trim().strip_prefix(p))
    .filter(|h| h.len() == 64 && h.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')))
}

/// "Sunset" from "clips/sunset.mp4"; "Clip" for a cached clip (`titleOf`).
pub fn title_of(video: &str) -> String {
    if hash_of(video).is_some() {
        return "Clip".into();
    }
    let name = video.rsplit(['/', '\\']).next().unwrap_or("");
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    let mut chars = stem.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => "Clip".into(),
    }
}

/// The clip as the upscaler takes it, converted and kept in the cache; or
/// why not (`clipOf`).
async fn clip_of(
    video: &str,
    ctx: &ToolExecContext,
    env: &Env,
    owner: &Owner,
) -> Result<UpscaleInput, String> {
    let hash = hash_of(video);
    if hash.is_none() && video.to_lowercase().starts_with("haruspex-video:") {
        return Err("video must be a haruspex-video:// URL from this conversation, or a file in the working folder.".into());
    }
    if hash.is_none() && ctx.workdir.is_none() {
        return Err("video must be a clip made in this conversation (its haruspex-video:// URL) here, as there is no working folder.".into());
    }
    crate::video::commands::upscale_input_in(
        &env.db,
        &env.audio_dir,
        ctx.workdir.as_deref(),
        (hash.is_none().then_some(video), hash),
        (
            owner.conversation_id.as_deref(),
            owner.code_session_id.as_deref(),
        ),
        &env.overrides,
    )
    .await
    .map_err(|e| format!("Could not read the clip: {e}"))
}

/// `upscale_video`.
pub async fn run(media: &HeadlessMedia, args: &Value, ctx: &ToolExecContext) -> ToolOutput {
    let parsed = match parse_args(args, ctx.profile) {
        Ok(parsed) => parsed,
        Err(e) => return failed(e),
    };
    let env = match app_env(&media.app, &media.db) {
        Ok(env) => env,
        Err(e) => return failed(format!("Could not upscale it: {e}")),
    };
    let on = upscalers_on(&media.db, "videoUpscalers").await;
    let listed = match route(&on, &env, &ctx.cancel).await {
        Ok(listed) => listed,
        Err(e) => return failed(format!("Could not upscale it: {e}")),
    };
    let (conversation_id, code_session_id) = owner_of(ctx);
    let owner = Owner {
        conversation_id,
        code_session_id,
    };
    let clip = match clip_of(&parsed.video, ctx, &env, &owner).await {
        Ok(clip) => clip,
        Err(e) => return failed(e),
    };
    let named = Some(parsed.model.as_str()).filter(|m| !m.is_empty());
    let up = match pick(&listed, &clip, named, parsed.scale) {
        Ok(up) => up,
        Err(e) => return failed(e),
    };
    let target = if parsed.path.is_empty() {
        None
    } else {
        match prepare_save(ctx, &parsed.path, parsed.overwrite) {
            Ok(target) => Some(target),
            Err(e) => return failed(e),
        }
    };
    let title = if parsed.title.is_empty() {
        format!("{} ×{}", title_of(&parsed.video), up.limits.scale)
    } else {
        parsed.title.clone()
    };
    let request = UpscaleRequest {
        title: title.clone(),
        input: clip.clone(),
        upscaler: up.id.clone(),
        scale: up.limits.scale,
        seed: parsed.seed,
    };
    let served = served_by(&up.entry);
    let server = server_of(&up.entry);
    let name = up.entry.name.clone();
    let background =
        super::video_task::owner_key(&owner).zip(super::video_task::registry(&media.app));
    let Some((key, tasks)) = background else {
        // Nobody to tell how a background upscale ended: wait for it.
        let quiet = |_: VideoUpdate| {};
        let run = Run {
            owner: &owner,
            on: &quiet,
            cancel: &ctx.cancel,
            env: &env,
        };
        return match make(media, &server, &name, &request, target.as_ref(), run).await {
            Ok((made, notes, saved)) => ToolOutput::ok(answer_with(
                &made,
                &served,
                &title,
                (saved.as_deref(), &notes),
                Some((clip.width, clip.height)),
            )),
            Err(e) => failed(format!("Could not upscale it: {}", e.message)),
        };
    };
    let spec = json!({
        "op": "upscale",
        "request": {
            "title": request.title,
            "input": request.input,
            "upscaler": request.upscaler,
            "scale": request.scale,
            "seed": request.seed,
        },
        "notes": [],
        "conversationId": owner.conversation_id,
        "codeSessionId": owner.code_session_id,
        "entryId": up.entry.id,
    });
    let (size, scale, upscaler) = (
        (clip.width, clip.height),
        request.scale,
        request.upscaler.clone(),
    );
    let media = media.clone();
    let label = format!("Upscaling {title}");
    let task = super::video_task::start(&tasks, &key, &label, spec, move |task| async move {
        let listen = |update: VideoUpdate| task.listen(update);
        let run = Run {
            owner: &owner,
            on: &listen,
            cancel: &task.cancel,
            env: &env,
        };
        let (made, notes, saved) =
            make(&media, &server, &name, &request, target.as_ref(), run).await?;
        Ok(super::video_task::ClipResult {
            made: &made,
            title: &request.title,
            served_by: &served,
            notes: &notes,
            saved: saved.as_deref(),
            upscaled_from: Some((request.input.width, request.input.height)),
        }
        .to_json())
    });
    let text = super::video_task::upscale_started_text(&task.id, size, scale, &upscaler);
    super::video_task::started_output(&task, text)
}

/// Make the clip larger on `server`, put its sound back under it and save
/// it (`runVideoJob` for an upscale): the clip, what was said on the way,
/// and how saving went. A failure is named after the upscaler.
async fn make(
    media: &HeadlessMedia,
    server: &Server,
    name: &str,
    request: &UpscaleRequest,
    target: Option<&super::SaveTarget>,
    run: Run<'_>,
) -> Result<(VideoResult, Vec<String>, Option<String>), VideoError> {
    let made = match upscale(server, request, run).await {
        Ok(made) => made,
        Err(e) if e.kind == VideoErrorKind::Cancelled => return Err(e),
        Err(e) => {
            return Err(VideoError {
                message: format!("{name}: {}", e.message),
                ..e
            })
        }
    };
    let mut notes = Vec::new();
    let made = if request.input.has_audio {
        let (with, note) = with_speech(
            made,
            (&request.input.hash, "The sound"),
            &request.title,
            run.env,
            run.owner,
        )
        .await;
        notes.extend(note);
        with
    } else {
        made
    };
    let saved = match target {
        Some(target) => Some(save_cached_audio(media, target, &made.hash).await),
        None => None,
    };
    Ok((made, notes, saved))
}

/// "llama-toolchest at compute:3000": the upscaler as a video model
/// (`upscalerAsVideoEntry`), as the answer names it (`videoServedBy`).
fn served_by(entry: &Upscaler) -> String {
    super::video::served_by(&super::video::Entry {
        backend: TOOLCHEST.to_string(),
        url: entry.url.clone(),
        ..super::video::Entry::default()
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use haruspex_core::inference::CancellationToken;
    use haruspex_core::job_video::VideoPhase;

    use super::super::video_toolchest::fake::{caches, serve, Fake};
    use super::*;

    /// compute2's four upscalers: relayvsr-x2, relayvsr-x4 (measured at
    /// 512×288), seedvr2-3b, seedvr2-7b-sharp (33 frames); and a video model.
    fn fixture() -> Value {
        serde_json::from_str(include_str!(
            "../../../../src/lib/toolchest/fixtures/models-vupscale.json"
        ))
        .unwrap()
    }

    fn listed() -> Vec<Listed> {
        instances_in(&fixture())
            .into_iter()
            .map(|i| Listed {
                entry: Upscaler {
                    id: i.id.clone(),
                    name: i.id.clone(),
                    ..Upscaler::default()
                },
                id: i.id,
                limits: i.limits,
            })
            .collect()
    }

    fn clip(width: u32, height: u32, frames: u32) -> UpscaleInput {
        UpscaleInput {
            hash: "d".repeat(64),
            width,
            height,
            frames,
            fps: 16.0,
            has_audio: false,
            duration_secs: 5.0,
        }
    }

    #[test]
    fn the_servers_video_upscalers_are_read_with_their_limits() {
        let all = instances_in(&fixture());
        let ids: Vec<&str> = all.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "relayvsr-x2",
                "relayvsr-x4",
                "seedvr2-3b",
                "seedvr2-7b-sharp"
            ]
        );
        assert_eq!(
            all[0].limits,
            Limits {
                scale: 2,
                script: "relayvsr".into(),
                max_decoded_bytes: 268_435_456,
                measured_width: Some(832),
                measured_height: Some(480),
                measured_frames: Some(81),
            }
        );
        assert_eq!(all[1].limits.scale, 4);
        assert_eq!(
            (all[1].limits.measured_width, all[1].limits.measured_height),
            (Some(512), Some(288))
        );
        assert_eq!(all[3].limits.measured_frames, Some(33));
        // A build that says nothing gets stable-diffusion.cpp's limit and ×2.
        let bare = json!({ "data": [{ "id": "v", "owned_by": "llama-toolchest",
            "meta": { "kind": "vupscale", "api": ["video.upscale.jobs"] } }] });
        let bare = &instances_in(&bare)[0];
        assert_eq!(bare.state, "unknown");
        assert_eq!(
            (bare.limits.scale, bare.limits.max_decoded_bytes),
            (2, MAX_DECODED_BYTES)
        );
        assert_eq!(bare.limits.measured_width, None);
    }

    #[test]
    fn the_first_at_the_smallest_scale_is_taken_when_nothing_is_asked() {
        let ups = listed();
        assert_eq!(
            pick(&ups, &clip(832, 480, 81), None, None).unwrap().id,
            "relayvsr-x2"
        );
    }

    #[test]
    fn a_x4_that_fits_is_taken_and_one_too_small_says_why() {
        let ups = listed();
        assert_eq!(
            pick(&ups, &clip(512, 288, 81), None, Some(4)).unwrap().id,
            "relayvsr-x4"
        );
        let e = pick(&ups, &clip(832, 480, 81), None, Some(4)).unwrap_err();
        assert!(
            e.contains("relayvsr-x4 takes clips up to 512×288; this one is 832×480"),
            "{e}"
        );
    }

    #[test]
    fn an_upscaler_measured_for_fewer_frames_is_passed_over() {
        let ups = listed();
        let sharp_first = vec![ups[3].clone(), ups[0].clone()];
        assert_eq!(
            pick(&sharp_first, &clip(832, 480, 81), None, None)
                .unwrap()
                .id,
            "relayvsr-x2"
        );
        let e = pick(&ups, &clip(832, 480, 81), Some("seedvr2-7b-sharp"), None).unwrap_err();
        assert!(e.contains("takes up to 33 frames; this clip has 81"), "{e}");
    }

    #[test]
    fn the_upscalers_there_are_are_named_when_the_one_asked_for_is_not() {
        let e = pick(&listed(), &clip(832, 480, 81), Some("nope"), None).unwrap_err();
        assert!(
            e.starts_with(
                "There is no video upscaler called nope. There are: relayvsr-x2 (×2), relayvsr-x4 (×4)"
            ),
            "{e}"
        );
        let e = pick(&listed(), &clip(832, 480, 81), None, Some(8)).unwrap_err();
        assert!(
            e.starts_with("No video upscaler makes clips 8 times larger."),
            "{e}"
        );
    }

    #[test]
    fn a_clip_past_the_decoded_frame_limit_is_refused_first_and_a_portrait_one_said_so() {
        let ups = listed();
        let e = clip_refusal(&clip(1920, 1080, 60), &ups[0]).unwrap();
        assert!(e.contains("at most 43"), "{e}");
        let e = clip_refusal(&clip(480, 832, 81), &ups[0]).unwrap();
        assert!(e.contains("portrait"), "{e}");
        assert!(clip_refusal(&clip(832, 480, 81), &ups[0]).is_none());
    }

    #[test]
    fn upscalers_are_named_by_their_name_in_the_list() {
        let mut ups = listed();
        ups[0].entry.name = "fast".into();
        ups[2].entry.name = "seed".into();
        let two = vec![ups[0].clone(), ups[2].clone()];
        assert_eq!(
            pick(&two, &clip(832, 480, 33), Some("Seed"), None)
                .unwrap()
                .id,
            "seedvr2-3b"
        );
        let e = pick(&two, &clip(832, 480, 81), Some("nope"), None).unwrap_err();
        assert!(e.contains("There are: fast (×2), seed"), "{e}");
    }

    #[test]
    fn a_call_is_checked_before_anything_is_asked() {
        let chat = ToolModeProfile::Chat;
        let refused = |args: Value, profile| parse_args(&args, profile).unwrap_err();
        assert_eq!(
            refused(json!({}), chat),
            "upscale_video needs \"video\", the clip."
        );
        assert_eq!(
            refused(json!({ "video": "a.mp4" }), ToolModeProfile::Shell),
            "upscale_video needs a chat or a Code session."
        );
        assert_eq!(
            refused(json!({ "video": "a.mp4", "path": "b.mp4" }), chat),
            "path must end in .webm."
        );
        assert_eq!(
            refused(json!({ "video": "a.mp4", "scale": 3 }), chat),
            "scale is 2 or 4."
        );
        let ok = parse_args(
            &json!({ "video": " a.mp4 ", "scale": 4, "seed": 9, "path": "B.WEBM" }),
            chat,
        )
        .unwrap();
        assert_eq!(
            (ok.video.as_str(), ok.scale, ok.seed, ok.path.as_str()),
            ("a.mp4", Some(4), 9, "B.WEBM")
        );
    }

    #[test]
    fn a_clip_is_named_by_its_file_or_as_a_clip() {
        let hash = "a".repeat(64);
        assert_eq!(title_of("clips/sunset.mp4"), "Sunset");
        assert_eq!(title_of(r"clips\dusk"), "Dusk");
        assert_eq!(
            title_of(&format!("haruspex-video://localhost/{hash}")),
            "Clip"
        );
        assert_eq!(
            hash_of(&format!("http://haruspex-video.localhost/{hash}")),
            Some(hash.as_str())
        );
        assert_eq!(hash_of("haruspex-video://localhost/abc"), None);
    }

    fn upscaler(id: &str, url: &str, model: &str) -> Upscaler {
        Upscaler {
            id: id.into(),
            name: id.into(),
            url: url.into(),
            model: model.into(),
            ..Upscaler::default()
        }
    }

    /// The fixture's upscalers, as a fake server lists them.
    fn fake() -> Fake {
        let fake = Fake::default();
        *fake.models.lock().unwrap() = fixture()["data"].as_array().unwrap().clone();
        fake
    }

    #[tokio::test]
    async fn upscalers_come_in_list_order_passing_over_one_that_is_down_and_keep_what_they_said() {
        use haruspex_core::settings::{put_section_value, section_for_app_key};
        let base = serve(fake()).await;
        let c = caches();
        let section = section_for_app_key("videoUpscalers");
        put_section_value(
            &c.env.db,
            section,
            &json!({ "videoUpscalers": [{ "id": "fast", "name": "fast" }] }),
        )
        .unwrap();
        let cancel = CancellationToken::new();
        let on = [
            upscaler("seed", "http://127.0.0.1:9", "seedvr2-3b"),
            upscaler("fast", &base, "relayvsr-x2"),
        ];
        let listed = route(&on, &c.env, &cancel).await.unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(
            (listed[0].entry.id.as_str(), listed[0].id.as_str()),
            ("fast", "relayvsr-x2")
        );
        // What the server said is kept on the entry, as a probe keeps it.
        let kept = setting(&c.env.db, "videoUpscalers").unwrap();
        assert_eq!(kept[0]["caps"]["scale"], 2);
        assert_eq!(kept[0]["caps"]["limits"]["measuredFrames"], 81);
    }

    #[tokio::test]
    async fn with_none_set_or_none_answering_it_says_why() {
        let base = serve(fake()).await;
        let c = caches();
        let cancel = CancellationToken::new();
        let e = route(&[], &c.env, &cancel).await.unwrap_err();
        assert_eq!(e.message, NO_VIDEO_UPSCALER);
        assert_eq!(e.kind, VideoErrorKind::Unconfigured);

        let host = base.trim_start_matches("http://").to_string();
        let on = [
            upscaler("gone", &base, "relayvsr-x9"),
            upscaler("blank", &base, ""),
            upscaler("none", "", "relayvsr-x2"),
        ];
        let e = route(&on, &c.env, &cancel).await.unwrap_err();
        assert_eq!(e.kind, VideoErrorKind::Unreachable);
        assert_eq!(
            e.message,
            format!(
                "No video upscaler could be reached: gone ({host}): relayvsr-x9 is not on {host} any more; \
                 blank ({host}): blank has no upscaler picked — {UPSCALERS}; \
                 none (): none has no server — {UPSCALERS}."
            )
        );
    }

    #[tokio::test]
    async fn a_failed_upscaler_is_not_used() {
        let fake = fake();
        fake.models.lock().unwrap()[1]["meta"]["state"] = json!("failed");
        let base = serve(fake).await;
        let c = caches();
        let on = [upscaler("fast", &base, "relayvsr-x2")];
        let e = route(&on, &c.env, &CancellationToken::new())
            .await
            .unwrap_err();
        assert!(
            e.message
                .ends_with("relayvsr-x2 is failed — check it in llama-toolchest."),
            "{e}"
        );
    }

    fn request(hash: &str) -> UpscaleRequest {
        UpscaleRequest {
            title: "Fox ×2".into(),
            input: UpscaleInput {
                hash: hash.into(),
                ..clip(832, 480, 81)
            },
            upscaler: "relayvsr-x2".into(),
            scale: 2,
            seed: 7,
        }
    }

    #[tokio::test]
    async fn a_clip_goes_up_as_avi_is_followed_to_its_end_kept_and_dropped_from_the_server() {
        let fake = fake();
        *fake.polls.lock().unwrap() = vec![
            json!({ "id": "j1", "status": "running", "phase": "running",
                "progress": { "completed": 1, "total": 4 } }),
            json!({ "id": "j1", "status": "succeeded", "video": {
                "url": "/v1/videos/upscale/jobs/j1/video", "mime_type": "video/webm",
                "width": 1664, "height": 960 } }),
        ];
        let base = serve(fake.clone()).await;
        let c = caches();
        let avi = crate::audio_cache::commands::store_bytes(
            &c.env.db,
            &c.env.audio_dir,
            b"RIFF fake avi",
            "video/x-msvideo",
            None,
            None,
        )
        .unwrap();
        let heard = Mutex::new(Vec::new());
        let on = |u: VideoUpdate| heard.lock().unwrap().push(u);
        let cancel = CancellationToken::new();
        let server = Server {
            base_url: base,
            api_key: "sk-up".into(),
        };
        let run = Run {
            owner: &c.owner,
            on: &on,
            cancel: &cancel,
            env: &c.env,
        };
        let made = upscale(&server, &request(&avi.hash), run).await.unwrap();

        let posted = fake.posted.lock().unwrap().clone();
        assert!(posted[0].0.starts_with("multipart/form-data"), "{posted:?}");
        for part in [
            "relayvsr-x2",
            "output_format",
            "webm",
            "clip.avi",
            "RIFF fake avi",
        ] {
            assert!(posted[0].1.contains(part), "{part} in {}", posted[0].1);
        }
        assert_eq!((made.width, made.height), (1664, 960));
        // What the job didn't say comes from the clip that went up.
        assert_eq!((made.frames, made.fps, made.seed), (81, 16.0, 7));
        assert_eq!(made.model, "relayvsr-x2");
        assert!(!made.has_audio);
        assert!(made.url.starts_with("haruspex-video://"));
        assert_eq!(*fake.fetched.lock().unwrap(), ["video"]);
        assert_eq!(
            super::super::video_toolchest::fake::deleted(&fake).await,
            ["j1"]
        );
        let heard = heard.lock().unwrap();
        assert!(heard.iter().any(|u| matches!(u,
            VideoUpdate::Progress(p) if p.step == Some(1) && p.total_steps == Some(4))));
        assert!(heard.iter().any(|u| matches!(u,
            VideoUpdate::Progress(p) if p.phase == VideoPhase::Saving)));
    }

    #[tokio::test]
    async fn a_failed_upscale_says_what_the_server_said() {
        let fake = fake();
        *fake.polls.lock().unwrap() = vec![
            json!({ "id": "j1", "status": "failed", "error": { "message": "out of memory" } }),
        ];
        let base = serve(fake.clone()).await;
        let c = caches();
        let avi = crate::audio_cache::commands::store_bytes(
            &c.env.db,
            &c.env.audio_dir,
            b"RIFF fake avi",
            "video/x-msvideo",
            None,
            None,
        )
        .unwrap();
        let quiet = |_: VideoUpdate| {};
        let cancel = CancellationToken::new();
        let run = Run {
            owner: &c.owner,
            on: &quiet,
            cancel: &cancel,
            env: &c.env,
        };
        let server = Server {
            base_url: base,
            api_key: String::new(),
        };
        let e = upscale(&server, &request(&avi.hash), run)
            .await
            .unwrap_err();
        assert_eq!(e.message, "llama-toolchest: out of memory");
    }

    #[test]
    fn the_answer_says_the_size_it_was_and_is() {
        let made = haruspex_core::job_video::VideoResult {
            url: "haruspex-video://localhost/abc".into(),
            hash: "abc".into(),
            width: 1664,
            height: 960,
            frames: 81,
            fps: 16.0,
            model: "relayvsr-x2".into(),
            has_audio: true,
            ..Default::default()
        };
        let text = answer_with(
            &made,
            "llama-toolchest at compute2:3000",
            "Fox ×2",
            (None, &[]),
            Some((832, 480)),
        );
        assert!(
            text.starts_with(
                "Upscaled clip ready (832×480 → 1664×960, 5.1 s, relayvsr-x2, with sound, backend: llama-toolchest at compute2:3000). Put ![Fox ×2](haruspex-video://localhost/abc) in your answer."
            ),
            "{text}"
        );
    }
}
