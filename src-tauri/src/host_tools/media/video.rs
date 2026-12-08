//! `generate_video` with no window, and the router the video sequence job's
//! clips go through in the core ([`super::job_video`]).
//!
//! The rules, the request and the answer are the window tool's
//! (`src/lib/agent/tools/video-gen.ts`, `src/lib/videogen/route.ts`): the
//! video models of Settings → Video generation are tried in the user's order,
//! a model that can't do what the call needs is never asked, and the clip is
//! kept in the audio cache under a `haruspex-video:` URL. Each backend has a
//! module of its own; [`capabilities_on`], [`generate_on`], [`resume_on`] and
//! [`release_on`] pick it by the entry's backend kind. A kind with no module
//! here is passed over as needing the window.
//!
//! What differs, because nobody is there:
//!
//! - the task a Chat or Code turn's clip runs as is followed here, not by
//!   the window's runner ([`super::video_task`]), and a turn with no chat or
//!   session to tell (a job's) waits for its clip;
//! - the tool's schema is the fixed one, without the window's list of the
//!   models and what each can do.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use haruspex_core::events::EventBus;
use haruspex_core::inference::CancellationToken;
use haruspex_core::job_video::{
    cant_do, clip_seconds, fit_clip, max_clip_frames, meets_need, need_of, CachedFile, VideoCaps,
    VideoError, VideoErrorKind, VideoJobHandle, VideoModel, VideoNeed, VideoRequest, VideoResult,
    VideoUpdate, NOT_SET_UP,
};
use haruspex_core::tools::{ToolExecContext, ToolModeProfile, ToolOutput};
use serde_json::{json, Value};

use super::video_comfy;
use super::video_openrouter;
use super::video_toolchest;
use super::{
    api_key, cache_url, failed, owner_of, prepare_save, save_cached_audio, setting, text_setting,
    trimmed, HeadlessMedia, SaveTarget,
};
use crate::db::Database;
use crate::video::binaries::BinaryOverrides;

pub(super) const SECTION: &str = "Settings → Video generation";
const NEEDS_WINDOW: &str = "it needs the Haruspex window open on this computer";
/// How often a job is asked how it is doing.
pub(super) const POLL: Duration = Duration::from_secs(1);
/// The most reference pictures one clip takes.
const MAX_REFERENCES: usize = 3;
/// The largest seed every engine takes.
const MAX_SEED: u64 = u32::MAX as u64;
const NOT_SAVED_LINE: &str = "It is only in the chat: no file was saved.";

/// Whether a video model on `backend` can be run from here.
pub fn runs_here(backend: &str) -> bool {
    [
        video_toolchest::TOOLCHEST,
        video_openrouter::KIND,
        video_comfy::KIND,
    ]
    .contains(&backend)
}

/// One video model of Settings → Video generation (`VideoModelEntry`).
#[derive(Clone, Default, PartialEq)]
pub struct Entry {
    pub id: String,
    pub name: String,
    pub backend: String,
    pub url: String,
    pub key_id: String,
    /// The key's value, read just before a call: never printed.
    pub api_key: String,
    pub model: String,
    /// What one backend needs besides, such as ComfyUI's workflow.
    pub options: BTreeMap<String, String>,
    pub disabled: bool,
    /// What its last probe said it can do; `None` before one answered.
    pub caps: Option<VideoCaps>,
}

/// By hand, so a `{:?}` in a log or an error never prints the API key.
impl std::fmt::Debug for Entry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Entry")
            .field("name", &self.name)
            .field("backend", &self.backend)
            .field("model", &self.model)
            .field("disabled", &self.disabled)
            .finish_non_exhaustive()
    }
}

impl Entry {
    /// The entry as a job sees it.
    pub fn as_model(&self) -> VideoModel {
        VideoModel {
            id: self.id.clone(),
            name: self.name.clone(),
            backend: self.backend.clone(),
            url: self.url.clone(),
            caps: self.caps.clone(),
        }
    }

    /// The entry and its server, for a sentence that lists several (`place`).
    fn place(&self) -> String {
        match host_of(&self.url) {
            Some(host) => format!("{} ({host})", self.name),
            None => self.name.clone(),
        }
    }
}

/// A URL's host and port, or `None` when it names none.
pub(super) fn host_of(url: &str) -> Option<String> {
    let parsed = url::Url::parse(url.trim()).ok()?;
    let host = parsed.host_str()?;
    Some(match parsed.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_string(),
    })
}

/// Which backend made a clip, for the answer (`videoServedBy`): "ComfyUI at
/// asmodean:8188", or the label alone when the host says it.
pub fn served_by(entry: &Entry) -> String {
    let label = match entry.backend.as_str() {
        "comfyui" => "ComfyUI",
        "openrouter" => "OpenRouter",
        other => other,
    };
    match host_of(&entry.url) {
        Some(host) if !host.to_lowercase().contains(&label.to_lowercase()) => {
            format!("{label} at {host}")
        }
        _ => label.to_string(),
    }
}

/// Every video model in Settings, in the user's order, turned off or not.
pub fn read_entries(saved: Option<&Value>) -> Vec<Entry> {
    let text = |entry: &Value, key: &str| trimmed(entry.get(key)).to_string();
    saved
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|entry| Entry {
            id: text(entry, "id"),
            name: text(entry, "name"),
            backend: text(entry, "backend"),
            url: text(entry, "url"),
            key_id: text(entry, "keyId"),
            api_key: String::new(),
            model: text(entry, "model"),
            options: entry
                .get("options")
                .and_then(Value::as_object)
                .into_iter()
                .flatten()
                .filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_string())))
                .collect(),
            disabled: entry.get("disabled").and_then(Value::as_bool) == Some(true),
            caps: entry
                .get("caps")
                .filter(|caps| caps.is_object())
                .and_then(|caps| serde_json::from_value(caps.clone()).ok()),
        })
        .collect()
}

/// The backends of the video models that are on.
pub fn backends_on(db: &Database) -> Vec<String> {
    read_entries(setting(db, "videoModels").as_ref())
        .into_iter()
        .filter(|entry| !entry.disabled)
        .map(|entry| entry.backend)
        .collect()
}

/// The video models that are on, in order, each that runs here with its API
/// key read.
pub(super) async fn entries_on(db: &Database) -> Vec<Entry> {
    let mut on: Vec<Entry> = read_entries(setting(db, "videoModels").as_ref())
        .into_iter()
        .filter(|e| !e.disabled)
        .collect();
    for entry in on.iter_mut().filter(|e| runs_here(&e.backend)) {
        entry.api_key = api_key(db, &entry.key_id).await.unwrap_or_default();
    }
    on
}

/// Where clips are kept and what making them waits on.
#[derive(Clone)]
pub struct Env {
    /// How often a job is asked how it is doing.
    pub poll: Duration,
    pub db: Database,
    /// The audio cache, which keeps clips and speech.
    pub audio_dir: PathBuf,
    /// The image cache, which keeps the pictures a clip starts or ends on.
    pub image_dir: PathBuf,
    /// Settings → Video editing's ffmpeg and ffprobe.
    pub overrides: BinaryOverrides,
    /// OpenRouter's API (`image_openrouter::OPENROUTER_BASE`, or a test's).
    pub openrouter_base: String,
    /// Where a window hears that Settings changed; `None` in a test.
    pub events: Option<EventBus>,
}

/// The app's caches and Settings → Video editing's tools.
pub(super) fn app_env(app: &tauri::AppHandle, db: &Database) -> Result<Env, String> {
    use tauri::Manager;
    let overrides = serde_json::json!({
        "ffmpeg": text_setting(db, "videoFfmpegPath"),
        "ffprobe": text_setting(db, "videoFfprobePath"),
        "melt": text_setting(db, "videoMeltPath"),
        "ffmpegChoice": setting(db, "videoFfmpegChoice").unwrap_or(Value::Null),
        "meltChoice": setting(db, "videoMeltChoice").unwrap_or(Value::Null),
    });
    Ok(Env {
        poll: POLL,
        db: db.clone(),
        audio_dir: crate::audio_cache::cache_dir(app)?,
        image_dir: crate::image_cache::cache_dir(app)?,
        overrides: serde_json::from_value(overrides).unwrap_or_default(),
        openrouter_base: super::image_openrouter::OPENROUTER_BASE.to_string(),
        events: app.try_state::<EventBus>().map(|bus| bus.inner().clone()),
    })
}

/// The chat or Code session a clip is kept for; neither for a job's.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Owner {
    pub conversation_id: Option<String>,
    pub code_session_id: Option<String>,
}

/// Who hears how a clip is doing, and the job a server took.
pub type Listen<'a> = &'a (dyn Fn(VideoUpdate) + Send + Sync);

/// One clip's surroundings: who it is kept for, who hears how it goes, what
/// stops it, and where it is kept.
#[derive(Clone, Copy)]
pub struct Run<'a> {
    pub owner: &'a Owner,
    pub on: Listen<'a>,
    pub cancel: &'a CancellationToken,
    pub env: &'a Env,
}

/// A clip's URL, in the form this computer's pages use (`videoSrc`).
pub(super) fn cache_url_of(hash: &str) -> String {
    cache_url("haruspex-video", hash)
}

/// A clip's real size, length and sound, as ffprobe reads it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape {
    pub width: u32,
    pub height: u32,
    pub frames: u32,
    pub fps: f64,
    pub has_audio: bool,
}

/// What a cached clip really is (`whatWasMade`): a model makes its own
/// lengths and sizes. `(width, height, frames, fps)` when it can't be probed.
pub(super) async fn what_was_made(env: &Env, hash: &str, fallback: (u32, u32, u32, f64)) -> Shape {
    let (width, height, frames, fps) = fallback;
    let info =
        crate::video::commands::probe_cached_in(&env.db, &env.audio_dir, hash, &env.overrides)
            .await
            .map_err(|e| log::warn!("could not probe a generated clip: {e}"))
            .ok();
    let has_audio = info.as_ref().is_some_and(|i| !i.audio.is_empty());
    let Some((info, v)) = info.as_ref().and_then(|i| i.video.as_ref().map(|v| (i, v))) else {
        return Shape {
            width,
            height,
            frames,
            fps,
            has_audio,
        };
    };
    let real_fps = if v.fps_den > 0 {
        f64::from(v.fps_num) / f64::from(v.fps_den)
    } else {
        fps
    };
    Shape {
        width: if v.width > 0 { v.width } else { width },
        height: if v.height > 0 { v.height } else { height },
        frames: if info.duration_secs > 0.0 {
            (info.duration_secs * real_fps).round() as u32
        } else {
            frames
        },
        fps: (real_fps * 100.0).round() / 100.0,
        has_audio,
    }
}

fn needs_window(backend: &str) -> VideoError {
    VideoError::new(
        VideoErrorKind::Unconfigured,
        format!("{NEEDS_WINDOW} (its backend is {backend})."),
    )
}

/// What `entry`'s model can do now, asking its server. A new backend adds
/// its arm here and in the three below.
pub(super) async fn capabilities_on(
    entry: &Entry,
    env: &Env,
    cancel: &CancellationToken,
) -> Result<VideoCaps, VideoError> {
    match entry.backend.as_str() {
        video_toolchest::TOOLCHEST => video_toolchest::capabilities(entry, cancel).await,
        video_openrouter::KIND => video_openrouter::capabilities(entry, env, cancel).await,
        video_comfy::KIND => video_comfy::capabilities(entry, env, cancel).await,
        other => Err(needs_window(other)),
    }
}

/// [`capabilities_on`], and what it said kept on `entry` in Settings
/// (`readyEntry`'s `saveVideoCaps`), so the next call knows without asking.
pub(super) async fn ready_caps(
    entry: &Entry,
    env: &Env,
    cancel: &CancellationToken,
) -> Result<VideoCaps, VideoError> {
    let caps = capabilities_on(entry, env, cancel).await?;
    keep_caps(env, &entry.id, &caps);
    Ok(caps)
}

/// Keep `caps` on the video model `id`, unless they are what it has.
pub(super) fn keep_caps(env: &Env, id: &str, caps: &VideoCaps) {
    let Ok(value) = serde_json::to_value(caps) else {
        return;
    };
    let same = |kept: &Value| {
        serde_json::from_value::<VideoCaps>(kept.clone())
            .ok()
            .as_ref()
            == Some(caps)
    };
    super::save_caps(
        &env.db,
        env.events.as_ref(),
        ("videoModels", id),
        value,
        same,
    );
}

/// Make one clip on `entry`.
pub(super) async fn generate_on(
    entry: &Entry,
    request: &VideoRequest,
    run: Run<'_>,
) -> Result<(VideoResult, Option<VideoJobHandle>), VideoError> {
    match entry.backend.as_str() {
        video_toolchest::TOOLCHEST => video_toolchest::generate(entry, request, run).await,
        video_openrouter::KIND => video_openrouter::generate(entry, request, run).await,
        video_comfy::KIND => video_comfy::generate(entry, request, run).await,
        other => Err(needs_window(other)),
    }
}

/// Follow `handle`'s job to its end. `entry` is the model it was sent for,
/// when Settings still has it.
pub(super) async fn resume_on(
    entry: Option<&Entry>,
    handle: &VideoJobHandle,
    request: &VideoRequest,
    run: Run<'_>,
) -> Result<VideoResult, VideoError> {
    // The key the handle names, whatever the settings say now.
    let key = api_key(&run.env.db, &handle.key_id)
        .await
        .unwrap_or_default();
    match handle.backend.as_str() {
        video_toolchest::TOOLCHEST => {
            video_toolchest::resume(entry, handle, &key, request, run).await
        }
        video_openrouter::KIND => video_openrouter::resume(entry, handle, &key, request, run).await,
        video_comfy::KIND => video_comfy::resume(entry, handle, &key, request, run).await,
        other => Err(needs_window(other)),
    }
}

/// Let go of `handle`'s kept clip. Never fails.
pub(super) async fn release_on(handle: &VideoJobHandle, env: &Env) {
    let key = api_key(&env.db, &handle.key_id).await.unwrap_or_default();
    match handle.backend.as_str() {
        video_toolchest::TOOLCHEST => video_toolchest::release(handle, &key).await,
        video_openrouter::KIND => video_openrouter::release(handle, &key).await,
        video_comfy::KIND => video_comfy::release(handle, &key).await,
        other => log::warn!("kept clip not released: {}", needs_window(other)),
    }
}

/// The model a clip goes to, and what it can do.
#[derive(Clone, Debug)]
pub struct Routed {
    pub entry: Entry,
    pub caps: VideoCaps,
}

/// "can't X or Y".
fn cant(missing: &[String]) -> String {
    format!("can't {}", missing.join(" or "))
}

/// Why every model in `known` can't do `need` (`noneCanSay`): the one thing
/// none can, else that none does it all.
fn none_can_say(need: &VideoNeed, known: &[(&Entry, &VideoCaps)]) -> String {
    let each: Vec<Vec<String>> = known.iter().map(|(_, c)| cant_do(c, need)).collect();
    let mut asked: Vec<&String> = Vec::new();
    for m in each.iter().flatten() {
        if !asked.contains(&m) {
            asked.push(m);
        }
    }
    if let Some(nobody) = asked
        .iter()
        .find(|m| each.iter().all(|list| list.contains(m)))
    {
        return format!("None of the video models in {SECTION} can {nobody}.");
    }
    let lines = known
        .iter()
        .zip(&each)
        .map(|((e, _), missing)| format!("{} {}", e.name, cant(missing)))
        .collect::<Vec<_>>()
        .join("; ");
    format!("None of the video models in {SECTION} can do all of that in one clip: {lines}.")
}

/// The model `name` names, ready and able, or why not (`routeNamed`).
async fn route_named(
    on: &[Entry],
    name: &str,
    need: &VideoNeed,
    env: &Env,
    cancel: &CancellationToken,
) -> Result<Routed, VideoError> {
    let want = name.trim().to_lowercase();
    let Some(entry) = on.iter().find(|e| e.name.to_lowercase() == want) else {
        let names = on
            .iter()
            .map(|e| e.name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        return Err(VideoError::new(
            VideoErrorKind::Rejected,
            format!("There is no video model called {name}. The models are: {names}."),
        ));
    };
    let caps = ready_caps(entry, env, cancel).await?;
    let missing = cant_do(&caps, need);
    if !missing.is_empty() {
        let others = on
            .iter()
            .filter(|e| e.id != entry.id && e.caps.as_ref().is_some_and(|c| meets_need(c, need)))
            .map(|e| e.name.as_str())
            .collect::<Vec<_>>();
        let can = if others.is_empty() {
            String::new()
        } else {
            format!(" {} can.", others.join(", "))
        };
        return Err(VideoError::new(
            VideoErrorKind::Rejected,
            format!("{} {}.{can}", entry.name, cant(&missing)),
        ));
    }
    Ok(Routed {
        entry: entry.clone(),
        caps,
    })
}

/// The model that makes a clip needing `need` (`routeVideo`): `named`, or the
/// first in `on` that can, leaving out those in `skip`. Models known to be
/// able are asked first, then those no probe has answered for; those known
/// to be unable are never asked. Says why when none can.
pub async fn route(
    on: &[Entry],
    need: &VideoNeed,
    named: Option<&str>,
    skip: &[String],
    env: &Env,
    cancel: &CancellationToken,
) -> Result<Routed, VideoError> {
    if on.is_empty() {
        return Err(VideoError::new(VideoErrorKind::Unconfigured, NOT_SET_UP));
    }
    if let Some(name) = named.filter(|n| !n.trim().is_empty()) {
        return route_named(on, name, need, env, cancel).await;
    }
    let list: Vec<&Entry> = on.iter().filter(|e| !skip.contains(&e.id)).collect();
    let able = list
        .iter()
        .filter(|e| e.caps.as_ref().is_some_and(|c| meets_need(c, need)));
    let unknown = list.iter().filter(|e| e.caps.is_none());
    let mut reasons: Vec<(&Entry, String)> = Vec::new();
    let mut unable: Vec<(&Entry, VideoCaps)> = Vec::new();
    for entry in able.chain(unknown).copied() {
        match ready_caps(entry, env, cancel).await {
            Ok(caps) => {
                let missing = cant_do(&caps, need);
                if missing.is_empty() {
                    return Ok(Routed {
                        entry: entry.clone(),
                        caps,
                    });
                }
                reasons.push((entry, cant(&missing)));
                unable.push((entry, caps));
            }
            Err(e) if e.pass_over() => {
                reasons.push((entry, e.message.trim_end_matches('.').to_string()));
            }
            Err(e) => return Err(e),
        }
    }
    // Known unable ones were never asked; they still say why.
    for entry in on {
        if let Some(caps) = entry.caps.as_ref().filter(|c| !meets_need(c, need)) {
            if !reasons.iter().any(|(e, _)| e.id == entry.id) {
                reasons.push((entry, cant(&cant_do(caps, need))));
                unable.push((entry, caps.clone()));
            }
        }
    }
    if unable.len() == on.len() {
        let known: Vec<(&Entry, &VideoCaps)> = unable.iter().map(|(e, c)| (*e, c)).collect();
        return Err(VideoError::new(
            VideoErrorKind::Rejected,
            none_can_say(need, &known),
        ));
    }
    let each = reasons
        .iter()
        .map(|(e, reason)| format!("{}: {reason}", e.place()))
        .collect::<Vec<_>>()
        .join("; ");
    Err(VideoError::new(
        VideoErrorKind::Unreachable,
        format!("No video model could make it: {each}."),
    ))
}

/// `request` as `to` would make it: the same length and shape, at its size
/// and frame rate (`refitFor`).
fn refit_for(request: &VideoRequest, to: &Routed) -> (VideoRequest, Option<String>) {
    let seconds = (request.fps > 0)
        .then(|| f64::from(request.frames.saturating_sub(1)) / f64::from(request.fps));
    let fit = fit_clip(
        &to.caps.limits,
        &to.entry.name,
        seconds,
        request.height > request.width,
        to.caps.frame_step,
    );
    let refit = VideoRequest {
        width: fit.width,
        height: fit.height,
        frames: fit.frames,
        fps: fit.fps,
        ..request.clone()
    };
    (refit, fit.note)
}

/// A failure that says which model it came from (`namedFailure`); a stop is
/// left alone.
fn named_failure(mut e: VideoError, model: &str) -> VideoError {
    if e.kind != VideoErrorKind::Cancelled && !e.message.starts_with(&format!("{model}:")) {
        e.message = format!("{model}: {}", e.message);
    }
    e
}

/// A clip made, the model that made it, and what was passed on and why.
#[derive(Clone, Debug)]
pub struct PassedOn {
    pub made: VideoResult,
    pub handle: Option<VideoJobHandle>,
    pub entry: Entry,
    pub notes: Vec<String>,
}

/// Make `request` on `first`, or on the next model that can when `first`
/// refuses it before its server took it (`generatePassingOn`). Never once the
/// server has the job, and never for a model the call named. A failure is
/// named after the model that failed.
pub async fn generate_passing_on(
    on: &[Entry],
    first: Routed,
    request: &VideoRequest,
    named: bool,
    sound: bool,
    run: Run<'_>,
) -> Result<PassedOn, VideoError> {
    let mut entry = first.entry;
    let mut asked = request.clone();
    let mut notes = Vec::new();
    let mut tried = vec![entry.id.clone()];
    loop {
        let handed = std::sync::atomic::AtomicBool::new(false);
        let listen = |update: VideoUpdate| {
            if matches!(update, VideoUpdate::Handed(_)) {
                handed.store(true, std::sync::atomic::Ordering::SeqCst);
            }
            (run.on)(update);
        };
        let made = generate_on(&entry, &asked, Run { on: &listen, ..run }).await;
        let e = match made {
            Ok((made, handle)) => {
                return Ok(PassedOn {
                    made,
                    handle,
                    entry,
                    notes,
                })
            }
            Err(e) => e,
        };
        let handed_over = handed.load(std::sync::atomic::Ordering::SeqCst);
        let next = if handed_over || named || run.cancel.is_cancelled() || !e.pass_over() {
            None
        } else {
            route(
                on,
                &need_of(&asked, sound),
                None,
                &tried,
                run.env,
                run.cancel,
            )
            .await
            .ok()
        };
        let Some(next) = next else {
            return Err(named_failure(e, &entry.name));
        };
        tried.push(next.entry.id.clone());
        let (refit, note) = refit_for(&asked, &next);
        notes.push(format!(
            "{} couldn't make it ({}), so {} did.",
            entry.name,
            e.message.trim_end_matches('.'),
            next.entry.name
        ));
        notes.extend(note);
        entry = next.entry;
        asked = refit;
    }
}

/// What a call asked for, before any picture or speech is read.
#[derive(Clone, Debug, PartialEq)]
pub struct VideoArgs {
    pub prompt: String,
    pub negative_prompt: String,
    /// The length asked for; `None` for the model's own (or the speech's).
    pub seconds: Option<f64>,
    /// "landscape", "portrait" or empty.
    pub orientation: String,
    pub start_image: String,
    pub end_image: String,
    pub references: Vec<String>,
    pub audio: String,
    pub sound: bool,
    pub model: String,
    pub seed: u64,
    pub title: String,
    pub path: String,
    pub overwrite: bool,
}

/// The `seed` argument (`parseSeed`): none, the seed, or what is wrong.
pub(super) fn parse_seed(raw: Option<&Value>) -> Result<Option<u64>, String> {
    let wrong = || format!("seed must be a whole number from 0 to {MAX_SEED}.");
    let seed = match raw {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::String(t)) if t.is_empty() => return Ok(None),
        Some(Value::String(t)) => t.trim().parse::<u64>().map_err(|_| wrong())?,
        Some(Value::Number(n)) => match n.as_u64() {
            Some(n) => n,
            None => match n.as_f64() {
                Some(f) if f >= 0.0 && f.fract() == 0.0 && f <= MAX_SEED as f64 => f as u64,
                _ => return Err(wrong()),
            },
        },
        Some(_) => return Err(wrong()),
    };
    if seed > MAX_SEED {
        return Err(wrong());
    }
    Ok(Some(seed))
}

/// A seed for a clip that asked for none.
pub(super) fn random_seed() -> u64 {
    u64::from(uuid::Uuid::new_v4().as_u128() as u32 >> 1)
}

/// `reference_images`, as the pictures it names.
fn references_of(args: &Value) -> Vec<String> {
    match args.get("reference_images") {
        Some(Value::Array(list)) => list
            .iter()
            .map(|r| trimmed(Some(r)).to_string())
            .filter(|r| !r.is_empty())
            .collect(),
        Some(Value::String(one)) if !one.trim().is_empty() => vec![one.trim().to_string()],
        _ => Vec::new(),
    }
}

/// Parse the arguments, or say what is wrong (`argsRefusal`).
pub fn parse_args(args: &Value, profile: ToolModeProfile) -> Result<VideoArgs, String> {
    let prompt = trimmed(args.get("prompt"));
    if prompt.is_empty() {
        return Err("generate_video needs a \"prompt\".".into());
    }
    if matches!(profile, ToolModeProfile::Shell | ToolModeProfile::Job) {
        return Err("generate_video needs a chat or a Code session.".into());
    }
    let path = trimmed(args.get("path"));
    if !path.is_empty() && !path.to_lowercase().ends_with(".webm") {
        return Err("path must end in .webm.".into());
    }
    let references = references_of(args);
    if references.len() > MAX_REFERENCES {
        return Err(format!(
            "reference_images takes up to {MAX_REFERENCES} pictures."
        ));
    }
    let seed = parse_seed(args.get("seed"))?.unwrap_or_else(random_seed);
    let text = |key: &str| trimmed(args.get(key)).to_string();
    Ok(VideoArgs {
        prompt: prompt.to_string(),
        negative_prompt: text("negative_prompt"),
        seconds: args
            .get("seconds")
            .and_then(Value::as_f64)
            .filter(|s| s.is_finite() && *s > 0.0),
        orientation: text("orientation"),
        start_image: text("start_image"),
        end_image: text("end_image"),
        references,
        audio: text("audio"),
        sound: args.get("sound").and_then(Value::as_bool) == Some(true),
        model: text("model"),
        seed,
        title: text("title"),
        path: path.to_string(),
        overwrite: args.get("overwrite").and_then(Value::as_bool) == Some(true),
    })
}

/// What the call asks of a video model (`needOfArgs`).
pub fn need_of_args(args: &VideoArgs) -> VideoNeed {
    VideoNeed {
        text: args.start_image.is_empty(),
        start_image: !args.start_image.is_empty(),
        end_image: !args.end_image.is_empty(),
        speech: !args.audio.is_empty(),
        sound: args.sound,
        references: !args.references.is_empty(),
    }
}

/// Why the call can't go to `name`'s model as it is, or `None` (`speechRefusal`).
pub fn speech_refusal(args: &VideoArgs, name: &str, caps: &VideoCaps) -> Option<String> {
    if !args.audio.is_empty() && !caps.speech {
        return Some(format!(
            "{name} can't make someone speak; that needs a video model that can (Wan2.2 S2V)."
        ));
    }
    if caps.needs_speech && (args.audio.is_empty() || args.start_image.is_empty()) {
        return Some(format!(
            "{name} makes a person in a picture speak: give start_image (the person) and audio (the speech)."
        ));
    }
    None
}

/// Why `secs` of speech is too long for one clip, or `None` (`speechTooLong`).
pub fn speech_too_long(
    secs: f64,
    name: &str,
    caps: &VideoCaps,
    (width, height, fps): (u32, u32, u32),
) -> Option<String> {
    let cap = max_clip_frames(&caps.limits, width, height)?;
    let most = cap as f64 / f64::from(fps.max(1));
    if secs <= most + 0.05 {
        return None;
    }
    Some(format!(
        "The speech is {secs:.1} s; {name} makes at most {most:.1} s at {width}×{height}. Split the speech at its pauses and make one clip for each part."
    ))
}

/// The answer for a finished clip (`videoAnswerText`).
pub fn answer(
    made: &VideoResult,
    served_by: &str,
    title: &str,
    saved: Option<&str>,
    notes: &[String],
) -> String {
    answer_with(made, served_by, title, (saved, notes), None)
}

/// [`answer`], or for a clip made larger, from the size it was before.
pub(super) fn answer_with(
    made: &VideoResult,
    served_by: &str,
    title: &str,
    (saved, notes): (Option<&str>, &[String]),
    upscaled_from: Option<(u32, u32)>,
) -> String {
    let sound = if made.has_audio {
        ", with sound"
    } else {
        ", no sound"
    };
    let backend = if served_by.is_empty() {
        String::new()
    } else {
        format!(", backend: {served_by}")
    };
    let cost = made
        .cost_usd
        .map(|c| format!(", cost {}", super::image_openrouter::format_usd(c)))
        .unwrap_or_default();
    let seconds = clip_seconds(made.frames, made.fps);
    let first = match upscaled_from {
        Some((w, h)) => format!(
            "Upscaled clip ready ({w}×{h} → {}×{}, {seconds} s, {}{sound}{backend}{cost}).",
            made.width, made.height, made.model
        ),
        None => format!(
            "Video ready ({}×{}, {seconds} s, {}, seed {}{sound}{backend}{cost}).",
            made.width, made.height, made.model, made.seed
        ),
    };
    let mut lines = vec![
        first,
        format!("Put ![{title}]({}) in your answer.", made.url),
        saved.unwrap_or(NOT_SAVED_LINE).to_string(),
    ];
    lines.extend(notes.iter().cloned());
    lines.join(" ")
}

/// A picture a call names, kept in the image cache, and its way round.
struct Kept {
    file: CachedFile,
    portrait: bool,
}

/// The picture `reference` names, kept in the image cache (`keptPicture`).
/// Or why not.
fn keep_picture(
    reference: &str,
    what: &str,
    ctx: &ToolExecContext,
    env: &Env,
    owner: &Owner,
) -> Result<Kept, String> {
    let super::NamedPicture {
        name,
        bytes,
        cached,
        width,
        height,
        format,
    } = super::read_picture(reference, what, ctx, &env.db, &env.image_dir)?;
    let hash = match cached {
        Some(hash) => hash,
        None => {
            let mime = format.map_or("image/png", |f| f.to_mime_type()).to_string();
            let hash = crate::image_cache::commands::store_generated(
                &env.db,
                &env.image_dir,
                &bytes,
                mime,
                width,
                height,
                owner.conversation_id.as_deref(),
            )
            .map_err(|_| format!("{what} could not be kept."))?;
            if let Some(id) = &owner.code_session_id {
                let _ = env.db.link_code_session_image(id, &hash);
            }
            hash
        }
    };
    Ok(Kept {
        file: CachedFile { name, hash },
        portrait: height > width,
    })
}

/// The pictures a call names, kept in the image cache.
struct Pictures {
    start: Option<CachedFile>,
    end: Option<CachedFile>,
    references: Vec<CachedFile>,
    portrait: bool,
}

/// The pictures a call names, kept, and whether the clip is portrait: as
/// asked, else the start (or end) picture's way round (`picturesFrom`).
fn pictures_from(
    args: &VideoArgs,
    ctx: &ToolExecContext,
    env: &Env,
    owner: &Owner,
) -> Result<Pictures, String> {
    let pick = |r: &str, what: &str| -> Result<Option<Kept>, String> {
        if r.is_empty() {
            Ok(None)
        } else {
            keep_picture(r, what, ctx, env, owner).map(Some)
        }
    };
    let start = pick(&args.start_image, "start_image")?;
    let end = pick(&args.end_image, "end_image")?;
    let mut references = Vec::new();
    for r in &args.references {
        references.push(keep_picture(r, "reference_images", ctx, env, owner)?.file);
    }
    let shape = start.as_ref().or(end.as_ref()).is_some_and(|k| k.portrait);
    let portrait = if args.orientation.is_empty() {
        shape
    } else {
        args.orientation == "portrait"
    };
    Ok(Pictures {
        start: start.map(|k| k.file),
        end: end.map(|k| k.file),
        references,
        portrait,
    })
}

/// The speech a call names, in the audio cache, with its length (`keptSpeech`).
async fn kept_speech(
    value: &str,
    ctx: &ToolExecContext,
    env: &Env,
    owner: &Owner,
) -> Result<(CachedFile, f64), String> {
    let by_url = [
        "haruspex-audio://localhost/",
        "http://haruspex-audio.localhost/",
    ]
    .iter()
    .find_map(|p| value.strip_prefix(p))
    .filter(|h| crate::blob_cache::is_valid_hash(h));
    let is_hash = value.len() == 64 && value.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f'));
    let read = async {
        let (hash, name) = match by_url.or(is_hash.then_some(value)) {
            Some(hash) => (hash.to_string(), "speech.wav".to_string()),
            None => {
                let Some(workdir) = ctx.workdir.as_ref() else {
                    return Err(
                        "audio must be speech made in this conversation, or a file in the working folder."
                            .to_string(),
                    );
                };
                let stored = crate::media_commands::import_audio_in(
                    &env.db,
                    &env.audio_dir,
                    &workdir.to_string_lossy(),
                    value,
                    (
                        owner.conversation_id.as_deref(),
                        owner.code_session_id.as_deref(),
                    ),
                    &env.overrides,
                )
                .await
                .map_err(|e| format!("Could not read the speech: {e}"))?;
                let name = value
                    .rsplit(['/', '\\'])
                    .next()
                    .filter(|n| !n.is_empty())
                    .unwrap_or("speech.wav")
                    .to_string();
                (stored.hash, name)
            }
        };
        let info =
            crate::video::commands::probe_cached_in(&env.db, &env.audio_dir, &hash, &env.overrides)
                .await
                .map_err(|e| format!("Could not read the speech: {e}"))?;
        if info.audio.is_empty() {
            return Err(format!("{value} has no sound."));
        }
        Ok((CachedFile { name, hash }, info.duration_secs))
    };
    read.await
}

/// A speaking clip with its speech under it, as Opus (`withSpeech`): the
/// server's own file may carry the speech as PCM, or no sound at all. Kept
/// as made, with a note, when that fails.
pub(super) async fn with_speech(
    made: VideoResult,
    (audio, what): (&str, &str),
    title: &str,
    env: &Env,
    owner: &Owner,
) -> (VideoResult, Option<String>) {
    let muxed = crate::video::commands::mux_audio_in(
        &env.db,
        &env.audio_dir,
        &made.hash,
        audio,
        Some(title.to_string()),
        (
            owner.conversation_id.as_deref(),
            owner.code_session_id.as_deref(),
        ),
        &env.overrides,
    )
    .await;
    match muxed {
        Ok(stored) => (
            VideoResult {
                url: cache_url_of(&stored.hash),
                hash: stored.hash,
                mime: stored.mime,
                has_audio: true,
                ..made
            },
            None,
        ),
        Err(e) => (
            made,
            Some(format!("{what} could not be put under the clip: {e}")),
        ),
    }
}

/// A title from the prompt: its first five words, each capitalised.
fn title_of(prompt: &str) -> String {
    let title = super::music::title_from(prompt);
    if title.is_empty() {
        "Clip".to_string()
    } else {
        title
    }
}

/// `generate_video`.
pub async fn run(media: &HeadlessMedia, args: &Value, ctx: &ToolExecContext) -> ToolOutput {
    let parsed = match parse_args(args, ctx.profile) {
        Ok(parsed) => parsed,
        Err(e) => return failed(e),
    };
    let env = match app_env(&media.app, &media.db) {
        Ok(env) => env,
        Err(e) => return failed(format!("Could not make it: {e}")),
    };
    let on = entries_on(&media.db).await;
    let named = Some(parsed.model.as_str()).filter(|m| !m.is_empty());
    let routed = match route(&on, &need_of_args(&parsed), named, &[], &env, &ctx.cancel).await {
        Ok(routed) => routed,
        Err(e) => return failed(format!("Could not make it: {e}")),
    };
    let (conversation_id, code_session_id) = owner_of(ctx);
    let owner = Owner {
        conversation_id,
        code_session_id,
    };
    make(media, &parsed, routed, &on, ctx, &env, &owner).await
}

/// The rest of `generate_video`, once a model is chosen.
async fn make(
    media: &HeadlessMedia,
    parsed: &VideoArgs,
    routed: Routed,
    on: &[Entry],
    ctx: &ToolExecContext,
    env: &Env,
    owner: &Owner,
) -> ToolOutput {
    let name = routed.entry.name.clone();
    if let Some(refused) = speech_refusal(parsed, &name, &routed.caps) {
        return failed(refused);
    }
    let Pictures {
        start,
        end,
        references,
        portrait,
    } = match pictures_from(parsed, ctx, env, owner) {
        Ok(pictures) => pictures,
        Err(e) => return failed(e),
    };
    let speech = if parsed.audio.is_empty() {
        None
    } else {
        match kept_speech(&parsed.audio, ctx, env, owner).await {
            Ok(speech) => Some(speech),
            Err(e) => return failed(e),
        }
    };
    let fit = fit_clip(
        &routed.caps.limits,
        &name,
        parsed.seconds.or(speech.as_ref().map(|(_, secs)| *secs)),
        portrait,
        routed.caps.frame_step,
    );
    if let (Some((_, secs)), None) = (&speech, parsed.seconds) {
        let size = (fit.width, fit.height, fit.fps);
        if let Some(too_long) = speech_too_long(*secs, &name, &routed.caps, size) {
            return failed(too_long);
        }
    }
    let target: Option<SaveTarget> = if parsed.path.is_empty() {
        None
    } else {
        match prepare_save(ctx, &parsed.path, parsed.overwrite) {
            Ok(target) => Some(target),
            Err(e) => return failed(e),
        }
    };
    let title = if parsed.title.is_empty() {
        title_of(&parsed.prompt)
    } else {
        parsed.title.clone()
    };
    let request = VideoRequest {
        title: title.clone(),
        prompt: parsed.prompt.clone(),
        negative_prompt: parsed.negative_prompt.clone(),
        width: fit.width,
        height: fit.height,
        frames: fit.frames,
        fps: fit.fps,
        seed: parsed.seed,
        start_image: start,
        end_image: end,
        references,
        audio: speech.as_ref().map(|(file, _)| file.clone()),
        follow_audio: speech.is_some() && parsed.seconds.is_none(),
        keep: false,
        continue_from: None,
    };
    let notes: Vec<String> = fit.note.into_iter().collect();
    let named = !parsed.model.is_empty();
    let clip = Clip {
        request,
        named,
        sound: parsed.sound,
        target,
        notes,
    };
    let background =
        super::video_task::owner_key(owner).zip(super::video_task::registry(&media.app));
    let Some((key, tasks)) = background else {
        // Nobody to tell how a background clip ended: wait for it.
        let quiet = |_: VideoUpdate| {};
        let run = Run {
            owner,
            on: &quiet,
            cancel: &ctx.cancel,
            env,
        };
        return match clip.make(media, on, routed, run).await {
            Ok(done) => ToolOutput::ok(done.answer(&clip.request.title)),
            Err(e) => failed(format!("Could not make it: {e}")),
        };
    };
    let label = format!("Making {title}");
    let spec = json!({
        "request": clip.request,
        "notes": clip.notes,
        "conversationId": owner.conversation_id,
        "codeSessionId": owner.code_session_id,
        "entryId": routed.entry.id,
        "named": named,
        "sound": parsed.sound,
    });
    let text_notes = clip.notes.clone();
    let (media, on, env, owner) = (media.clone(), on.to_vec(), env.clone(), owner.clone());
    let task = super::video_task::start(&tasks, &key, &label, spec, move |task| async move {
        let listen = |update: VideoUpdate| task.listen(update);
        let run = Run {
            owner: &owner,
            on: &listen,
            cancel: &task.cancel,
            env: &env,
        };
        let done = clip.make(&media, &on, routed, run).await?;
        Ok(done.result(&clip.request.title))
    });
    super::video_task::started_output(
        &task,
        super::video_task::started_text(&task.id, &text_notes),
    )
}

/// A clip settled and ready to make: the request, how it may be passed on,
/// where to save it, and what was changed on the way in.
struct Clip {
    request: VideoRequest,
    named: bool,
    sound: bool,
    target: Option<SaveTarget>,
    notes: Vec<String>,
}

/// A clip made, kept and saved.
struct MadeClip {
    made: VideoResult,
    served_by: String,
    notes: Vec<String>,
    saved: Option<String>,
}

impl MadeClip {
    /// The answer, for a turn that waited.
    fn answer(&self, title: &str) -> String {
        answer(
            &self.made,
            &self.served_by,
            title,
            self.saved.as_deref(),
            &self.notes,
        )
    }

    /// The task's result (`VideoTaskResult`), for one that didn't.
    fn result(&self, title: &str) -> Value {
        super::video_task::ClipResult {
            made: &self.made,
            title,
            served_by: &self.served_by,
            notes: &self.notes,
            saved: self.saved.as_deref(),
            upscaled_from: None,
        }
        .to_json()
    }
}

impl Clip {
    /// Make the clip, passing it on as the call allows, put its speech under
    /// it and save it (`runVideoJob`).
    async fn make(
        &self,
        media: &HeadlessMedia,
        on: &[Entry],
        routed: Routed,
        run: Run<'_>,
    ) -> Result<MadeClip, VideoError> {
        let request = &self.request;
        let passed = generate_passing_on(on, routed, request, self.named, self.sound, run).await?;
        let mut notes = self.notes.clone();
        let mut made = passed.made;
        if let Some(audio) = &request.audio {
            let (with, note) = with_speech(
                made,
                (&audio.hash, "The speech"),
                &request.title,
                run.env,
                run.owner,
            )
            .await;
            made = with;
            notes.extend(note);
        }
        notes.extend(passed.notes);
        let saved = match &self.target {
            Some(target) => Some(save_cached_audio(media, target, &made.hash).await),
            None => None,
        };
        Ok(MadeClip {
            made,
            served_by: served_by(&passed.entry),
            notes,
            saved,
        })
    }
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use haruspex_core::events::CoreEvent;
    use haruspex_core::settings::get_section_value;
    use serde_json::json;

    use super::super::video_toolchest::fake::{caches, done, entry, serve, Fake};
    use super::*;

    fn caps(json: Value) -> VideoCaps {
        serde_json::from_value(json).unwrap()
    }

    fn wan() -> VideoCaps {
        caps(json!({ "text": true, "startImage": true, "endImage": true,
            "limits": { "defaultFps": 24, "defaultFrames": 33, "defaultSize": "832x480" } }))
    }

    fn plain() -> VideoNeed {
        VideoNeed {
            text: true,
            ..VideoNeed::default()
        }
    }

    #[test]
    fn entries_read_as_settings_keeps_them() {
        let saved = json!([
            { "id": "a", "name": " Wan ", "backend": "llama-toolchest", "url": "http://c:3000",
              "keyId": "k1", "model": "ti2v", "options": { "x": "y" },
              "caps": { "text": true, "frameStep": 4, "limits": { "defaultFps": 16 } } },
            { "id": "b", "name": "Comfy", "backend": "comfyui", "url": "", "keyId": null,
              "model": "wan.safetensors", "caps": null, "disabled": true }
        ]);
        let all = read_entries(Some(&saved));
        assert_eq!(all[0].name, "Wan");
        assert_eq!(all[0].options.get("x").map(String::as_str), Some("y"));
        assert_eq!(all[0].caps.as_ref().unwrap().limits.default_fps, 16);
        assert!(all[1].disabled && all[1].caps.is_none());
        assert_eq!(all[1].key_id, "");
        assert!(!format!(
            "{:?}",
            Entry {
                api_key: "sk-secret".into(),
                ..all[0].clone()
            }
        )
        .contains("sk-secret"));
        let models = super::super::job_video::models_of(Some(&saved));
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, "a");
    }

    #[test]
    fn served_by_names_the_host_unless_it_says_the_backend() {
        let at = |backend: &str, url: &str| Entry {
            backend: backend.into(),
            url: url.into(),
            ..Entry::default()
        };
        assert_eq!(
            served_by(&at("llama-toolchest", "http://compute2:3000")),
            "llama-toolchest at compute2:3000"
        );
        assert_eq!(
            served_by(&at("openrouter", "https://openrouter.ai/api/v1")),
            "OpenRouter"
        );
        assert_eq!(served_by(&at("comfyui", "")), "ComfyUI");
    }

    #[test]
    fn the_answer_is_the_windows() {
        let made = VideoResult {
            url: "haruspex-video://localhost/abc".into(),
            width: 832,
            height: 480,
            frames: 33,
            fps: 24.0,
            seed: 7,
            model: "ltx".into(),
            has_audio: true,
            ..VideoResult::default()
        };
        assert_eq!(
            answer(
                &made,
                "ComfyUI at asmodean:8188",
                "Fox",
                Some("Wrote fox.webm."),
                &["Shortened to 1.4 s (33 frames).".to_string()]
            ),
            "Video ready (832×480, 1.4 s, ltx, seed 7, with sound, backend: ComfyUI at asmodean:8188). \
             Put ![Fox](haruspex-video://localhost/abc) in your answer. Wrote fox.webm. \
             Shortened to 1.4 s (33 frames)."
        );
        let paid = VideoResult {
            cost_usd: Some(0.4),
            ..made
        };
        assert!(answer(&paid, "OpenRouter", "Fox", None, &[]).starts_with(
            "Video ready (832×480, 1.4 s, ltx, seed 7, with sound, backend: OpenRouter, cost $0.40)."
        ));
        assert!(answer(&paid, "", "Fox", None, &[])
            .ends_with("in your answer. It is only in the chat: no file was saved."));
    }

    #[test]
    fn a_call_is_refused_as_the_window_refuses_it() {
        let chat = ToolModeProfile::Chat;
        let refused = |args: Value| parse_args(&args, chat).unwrap_err();
        assert_eq!(refused(json!({})), "generate_video needs a \"prompt\".");
        assert_eq!(
            refused(json!({ "prompt": "x", "path": "a.mp4" })),
            "path must end in .webm."
        );
        assert_eq!(
            refused(json!({ "prompt": "x", "reference_images": ["a", "b", "c", "d"] })),
            "reference_images takes up to 3 pictures."
        );
        assert_eq!(
            refused(json!({ "prompt": "x", "seed": -1 })),
            "seed must be a whole number from 0 to 4294967295."
        );
        assert_eq!(
            parse_args(&json!({ "prompt": "x" }), ToolModeProfile::Shell).unwrap_err(),
            "generate_video needs a chat or a Code session."
        );
        let ok = parse_args(
            &json!({ "prompt": " a fox ", "seconds": 2, "seed": "12", "sound": true,
                "reference_images": "hat.png", "start_image": "a.png" }),
            chat,
        )
        .unwrap();
        assert_eq!(
            (ok.prompt.as_str(), ok.seconds, ok.seed),
            ("a fox", Some(2.0), 12)
        );
        assert_eq!(ok.references, ["hat.png"]);
        let need = need_of_args(&ok);
        assert!(need.start_image && !need.text && need.sound && need.references);
        assert_eq!(
            title_of("a red fox, in the snow at dusk"),
            "A Red Fox In The"
        );
        assert_eq!(title_of("..."), "Clip");
    }

    #[test]
    fn speech_needs_a_speaking_model_and_fits_one_clip() {
        let args = |audio: &str, start: &str| VideoArgs {
            audio: audio.into(),
            start_image: start.into(),
            ..parse_args(&json!({ "prompt": "x" }), ToolModeProfile::Chat).unwrap()
        };
        assert_eq!(
            speech_refusal(&args("a.wav", "p.png"), "Wan", &wan()).as_deref(),
            Some("Wan can't make someone speak; that needs a video model that can (Wan2.2 S2V).")
        );
        let s2v = caps(
            json!({ "speech": true, "needsSpeech": true, "startImage": true,
            "limits": { "defaultFps": 16, "fixedFps": 16, "maxFrames": 81 } }),
        );
        assert_eq!(
            speech_refusal(&args("a.wav", ""), "S2V", &s2v).as_deref(),
            Some("S2V makes a person in a picture speak: give start_image (the person) and audio (the speech).")
        );
        assert!(speech_refusal(&args("a.wav", "p.png"), "S2V", &s2v).is_none());
        assert!(speech_too_long(5.0, "S2V", &s2v, (832, 480, 16)).is_none());
        assert_eq!(
            speech_too_long(6.2, "S2V", &s2v, (832, 480, 16)).as_deref(),
            Some("The speech is 6.2 s; S2V makes at most 5.1 s at 832×480. Split the speech at its pauses and make one clip for each part.")
        );
        assert!(speech_too_long(60.0, "Wan", &wan(), (832, 480, 24)).is_none());
    }

    #[tokio::test]
    async fn no_model_on_is_not_set_up() {
        let c = caches();
        let e = route(&[], &plain(), None, &[], &c.env, &CancellationToken::new())
            .await
            .unwrap_err();
        assert_eq!(e.message, NOT_SET_UP);
        assert_eq!(e.kind, VideoErrorKind::Unconfigured);
    }

    #[tokio::test]
    async fn routing_passes_over_a_model_that_is_away_or_needs_the_window() {
        let base = serve(Fake::default()).await;
        let c = caches();
        let cancel = CancellationToken::new();
        let comfy = Entry {
            id: "comfy".into(),
            name: "Comfy".into(),
            backend: "comfyui".into(),
            url: "http://asmodean:8188".into(),
            ..Entry::default()
        };
        let away = entry("away", "http://127.0.0.1:9", "ti2v");
        let on = [comfy, away, entry("wan", &base, "ti2v")];
        let routed = route(&on, &plain(), None, &[], &c.env, &cancel)
            .await
            .unwrap();
        assert_eq!(routed.entry.id, "wan");
        assert!(routed.caps.end_image);

        // With none answering, each one's reason, in order.
        let e = route(&on[..2], &plain(), None, &[], &c.env, &cancel)
            .await
            .unwrap_err();
        assert_eq!(e.kind, VideoErrorKind::Unreachable);
        assert!(
            e.message.starts_with(
                "No video model could make it: Comfy (asmodean:8188): Comfy has no model chosen — Settings → Video generation; away (127.0.0.1:9): "
            ),
            "{e}"
        );
    }

    /// The kept `videoModels` list.
    fn kept(db: &Database) -> Vec<Value> {
        setting(db, "videoModels")
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default()
    }

    #[tokio::test]
    async fn what_a_probe_says_is_kept_in_settings_once() {
        use haruspex_core::settings::{put_section_value, section_for_app_key};
        let base = serve(Fake::default()).await;
        let mut c = caches();
        let bus = EventBus::default();
        let mut heard = bus.subscribe();
        c.env.events = Some(bus);
        let cancel = CancellationToken::new();
        let section = section_for_app_key("videoModels");
        let saved = json!({ "imageModels": [], "videoModels": [
            { "id": "away", "name": "away", "backend": "llama-toolchest", "url": "http://127.0.0.1:9" },
            { "id": "wan", "name": "wan", "backend": "llama-toolchest", "url": base }
        ] });
        put_section_value(&c.env.db, section, &saved).unwrap();
        let on = [
            entry("away", "http://127.0.0.1:9", "ti2v"),
            entry("wan", &base, "ti2v"),
        ];

        let routed = route(&on, &plain(), None, &[], &c.env, &cancel)
            .await
            .unwrap();
        let list = kept(&c.env.db);
        // The model that answered keeps its caps and when; the one away, nothing.
        assert!(list[0].get("caps").is_none());
        let caps: VideoCaps = serde_json::from_value(list[1]["caps"].clone()).unwrap();
        assert_eq!(caps, routed.caps);
        let at = list[1]["capsAt"].as_i64().unwrap();
        assert!(at > 0);
        // The rest of the section is as it was.
        assert_eq!(
            get_section_value(&c.env.db, section).unwrap().unwrap()["imageModels"],
            json!([])
        );
        // An open window hears that the section changed.
        let event = heard.try_recv().unwrap().event;
        assert!(
            matches!(&event, CoreEvent::SettingsChanged { section: s } if s == section.as_str()),
            "{event:?}"
        );

        // The same answer again writes nothing.
        let named = route(&on, &plain(), Some("wan"), &[], &c.env, &cancel)
            .await
            .unwrap();
        assert_eq!(named.entry.id, "wan");
        assert_eq!(kept(&c.env.db)[1]["capsAt"].as_i64(), Some(at));
        assert!(heard.try_recv().is_none());

        // An id that is no longer in Settings is left alone.
        keep_caps(&c.env, "gone", &wan());
        assert_eq!(kept(&c.env.db).len(), 2);
    }

    #[tokio::test]
    async fn a_model_known_to_be_able_is_asked_first_and_one_known_unable_never() {
        let base = serve(Fake::default()).await;
        let c = caches();
        let cancel = CancellationToken::new();
        // Known unable: never asked, though its server is away.
        let unable = Entry {
            caps: Some(caps(json!({ "text": true }))),
            ..entry("unable", "http://127.0.0.1:9", "ti2v")
        };
        let unknown = entry("unknown", "http://127.0.0.1:9", "ti2v");
        let known = Entry {
            caps: Some(wan()),
            ..entry("known", &base, "ti2v")
        };
        let need = VideoNeed {
            start_image: true,
            end_image: true,
            ..VideoNeed::default()
        };
        let on = [unable, unknown, known];
        let routed = route(&on, &need, None, &[], &c.env, &cancel).await.unwrap();
        assert_eq!(routed.entry.id, "known");
        // Skipped, the known one is not tried; the unknown one is.
        let e = route(&on, &need, None, &["known".to_string()], &c.env, &cancel)
            .await
            .unwrap_err();
        assert!(e.message.contains("unknown (127.0.0.1:9): "), "{e}");
        assert!(
            e.message
                .contains("unable (127.0.0.1:9): can't start from a picture or end on a picture"),
            "{e}"
        );
    }

    #[tokio::test]
    async fn when_every_model_answered_and_none_can_it_says_what_none_can_do() {
        let base = serve(Fake::default()).await;
        let c = caches();
        let cancel = CancellationToken::new();
        let on = [entry("wan", &base, "ti2v"), entry("ltx", &base, "ltx-2.5")];
        let speech = VideoNeed {
            start_image: true,
            speech: true,
            ..VideoNeed::default()
        };
        let e = route(&on, &speech, None, &[], &c.env, &cancel)
            .await
            .unwrap_err();
        assert_eq!(
            e.message,
            "None of the video models in Settings → Video generation can make someone speak."
        );
        let both = VideoNeed {
            end_image: true,
            sound: true,
            ..plain()
        };
        let e = route(&on, &both, None, &[], &c.env, &cancel)
            .await
            .unwrap_err();
        assert_eq!(
            e.message,
            "None of the video models in Settings → Video generation can do all of that in one clip: wan can't make a clip with sound; ltx can't end on a picture."
        );
    }

    #[tokio::test]
    async fn a_named_model_alone_is_used() {
        let base = serve(Fake::default()).await;
        let c = caches();
        let cancel = CancellationToken::new();
        let ltx = Entry {
            name: "LTX".into(),
            ..entry("ltx", &base, "ltx-2.5")
        };
        let wan = Entry {
            caps: Some(wan()),
            ..entry("wan", &base, "ti2v")
        };
        let on = [ltx, wan];
        let named = route(&on, &plain(), Some("ltx"), &[], &c.env, &cancel)
            .await
            .unwrap();
        assert_eq!(named.entry.id, "ltx");
        let ends = VideoNeed {
            end_image: true,
            ..plain()
        };
        let e = route(&on, &ends, Some("LTX"), &[], &c.env, &cancel)
            .await
            .unwrap_err();
        assert_eq!(e.message, "LTX can't end on a picture. wan can.");
        let e = route(&on, &plain(), Some("nope"), &[], &c.env, &cancel)
            .await
            .unwrap_err();
        assert_eq!(
            e.message,
            "There is no video model called nope. The models are: LTX, wan."
        );
    }

    #[tokio::test]
    async fn a_clip_refused_before_its_server_took_it_goes_to_the_next_model() {
        // The first server can't run its model yet; the second makes the clip.
        let busy = Fake::default();
        *busy.refuse.lock().unwrap() = Some((
            StatusCode::SERVICE_UNAVAILABLE,
            json!({ "error": { "message": "being measured", "code": "backend_unavailable" } }),
        ));
        let first = serve(busy.clone()).await;
        let fine = Fake::default();
        *fine.polls.lock().unwrap() = vec![done("j1", json!({ "width": 1280, "height": 704 }))];
        let second = serve(fine.clone()).await;
        let c = caches();
        let cancel = CancellationToken::new();
        let on = [
            entry("wan", &first, "ti2v"),
            entry("ltx", &second, "ltx-2.5"),
        ];
        let routed = route(&on, &plain(), None, &[], &c.env, &cancel)
            .await
            .unwrap();
        assert_eq!(routed.entry.id, "wan");
        let request = VideoRequest {
            title: "Fox".into(),
            prompt: "a fox".into(),
            width: 832,
            height: 480,
            frames: 49,
            fps: 24,
            seed: 7,
            ..VideoRequest::default()
        };
        let run = Run {
            owner: &c.owner,
            on: &|_| {},
            cancel: &cancel,
            env: &c.env,
        };
        let passed = generate_passing_on(&on, routed.clone(), &request, false, false, run)
            .await
            .unwrap();
        assert_eq!(passed.entry.id, "ltx");
        assert_eq!(passed.made.model, "ltx");
        assert_eq!(
            passed.notes,
            ["wan couldn't make it (llama-toolchest can't run this model yet: being measured. Set it up on the toolchest's Server page, or pick another model), so ltx did."]
        );
        // Refitted to LTX's size and frame count: 2 s at 24 fps, in eights.
        let body: Value = serde_json::from_str(&fine.posted.lock().unwrap()[0].1).unwrap();
        assert_eq!(body["size"], "1280x704");
        assert_eq!(body["frames"], 49);

        // A model the call named fails as itself.
        *busy.refuse.lock().unwrap() = Some((
            StatusCode::SERVICE_UNAVAILABLE,
            json!({ "error": { "message": "being measured", "code": "backend_unavailable" } }),
        ));
        let e = generate_passing_on(&on, routed, &request, true, false, run)
            .await
            .unwrap_err();
        assert!(
            e.message
                .starts_with("wan: llama-toolchest can't run this model yet"),
            "{e}"
        );
    }

    #[tokio::test]
    async fn a_job_without_a_model_is_routed_and_with_one_goes_there() {
        use super::super::job_video::generate_with;
        let fake = Fake::default();
        *fake.polls.lock().unwrap() = vec![done("j1", json!({}))];
        let base = serve(fake.clone()).await;
        let c = caches();
        let cancel = CancellationToken::new();
        let on = [
            entry("s2v", &base, "s2v"),
            entry("wan", &base, "ti2v"),
            entry("ltx", &base, "ltx-2.5"),
        ];
        let run = Run {
            owner: &c.owner,
            on: &|_| {},
            cancel: &cancel,
            env: &c.env,
        };
        let request = VideoRequest {
            prompt: "a fox".into(),
            width: 832,
            height: 480,
            frames: 33,
            fps: 24,
            ..VideoRequest::default()
        };
        // S2V needs speech, so the first that can is Wan.
        let (made, handle) = generate_with(&on, None, &request, run).await.unwrap();
        assert_eq!(made.model, "wan");
        assert_eq!(handle.unwrap().entry_id, "wan");
        *fake.asked.lock().unwrap() = 0;
        let (made, _) = generate_with(&on, Some("ltx"), &request, run)
            .await
            .unwrap();
        assert_eq!(made.model, "ltx");
        let gone = generate_with(&on, Some("old"), &request, run)
            .await
            .unwrap_err();
        assert!(gone
            .message
            .starts_with("The job's video model is no longer"));
    }
}
