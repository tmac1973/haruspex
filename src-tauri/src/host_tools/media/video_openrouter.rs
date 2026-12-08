//! OpenRouter's video models, as `src/lib/videogen/openrouter/` drives them
//! (`backend.ts`, `adapter.ts`): one per video model in Settings → Video
//! generation, paid for from the key its entry names.
//!
//! A clip is a job: `POST /v1/videos`, polled until it ends
//! (`GET /v1/videos/{id}`), then downloaded (`/v1/videos/{id}/content`) into
//! the audio cache with its title, as MP4 or WebM as it came. The job's handle is reported as
//! soon as OpenRouter has it, so a job can follow it again after a restart
//! ([`resume`]).
//!
//! OpenRouter can't cancel a job. A stop ends the wait, but the clip is still
//! made and paid for, so before anything is sent its cost is estimated and a
//! clip over the entry's limit (`options.maxClipUsd`, dollars; 0 for none) is
//! refused, which passes it to the next model.
//!
//! Start and end pictures go as data URLs. A model takes whole seconds from a
//! list, a resolution tier and an aspect ratio, not frames and pixels; its
//! caps describe one tier at a fixed 24 fps, so the router's arithmetic works
//! as for any model. The clip that comes back is probed for what it really is.
//! Calls go through Settings → Network's proxy.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use base64::Engine;
use haruspex_core::generation_spend::{self, SpendKind};
use haruspex_core::inference::CancellationToken;
use haruspex_core::job_video::{
    CachedFile, VideoCaps, VideoError, VideoErrorKind, VideoJobHandle, VideoLimits, VideoPhase,
    VideoProgress, VideoRequest, VideoResult, VideoUpdate,
};
use serde_json::{json, Map, Value};

use super::image_openrouter::{format_usd, nearest_aspect_ratio, ratio_of, request, said};
use super::setting;
use super::video::{cache_url_of, what_was_made, Entry, Env, Run, SECTION};

/// The video backend this module speaks to.
pub const KIND: &str = "openrouter";

/// The frame rate a model's caps are described at; the real clip's is probed.
const CAPS_FPS: u32 = 24;
/// The length a clip gets when none is asked for.
const DEFAULT_SECONDS: u32 = 5;
/// The per-clip limit an entry has when it names none, in US dollars.
const DEFAULT_MAX_CLIP_USD: f64 = 2.0;
/// The most reference pictures sent with one clip.
const MAX_REFERENCES: usize = 3;
/// Some providers take a seed only below 2³¹.
const SEED_LIMIT: u64 = 1 << 31;
/// The model list and a poll.
const CALL_TIMEOUT: Duration = Duration::from_secs(30);
/// Sending the job: its pictures go with it.
const SUBMIT_TIMEOUT: Duration = Duration::from_secs(120);
/// Downloading the finished clip.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(600);
/// How long a clip may take, queue included.
const CLIP_DEADLINE: Duration = Duration::from_secs(60 * 60);
/// How long a model list is kept before it is asked for again.
const LIST_TTL: Duration = Duration::from_secs(60 * 60);
/// A job is polled this many times less often than a toolchest job
/// (`Env::poll`): every 10 s in the app.
const POLL_FACTOR: u32 = 10;
const WEBM: &str = "video/webm";
const MP4: &str = "video/mp4";

/// Said when a stop ends the wait: the job itself goes on (`NOT_CANCELLED`).
pub const NOT_CANCELLED: &str =
    "Stopped waiting. OpenRouter can't cancel a clip, so it may still be made and charged.";
const CANCELLED: &str = "Generation cancelled.";

/// Model families OpenRouter's docs name as taking `input_references`
/// (`REFERENCE_FAMILIES`). The list has no field for it.
const REFERENCE_FAMILIES: [&str; 3] = ["alibaba/wan-3", "bytedance/seedance-2", "runway/"];

/// One model from `GET /v1/videos/models`: only the fields read here.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VideoModel {
    pub id: String,
    pub name: String,
    /// Whole seconds it makes, ascending; empty for one that makes no clip
    /// from a prompt.
    pub durations: Vec<u32>,
    /// Tiers such as `720p` or `4K`, as listed.
    pub resolutions: Vec<String>,
    /// `16:9` and the like; empty when it doesn't say.
    pub ratios: Vec<String>,
    pub first_frame: bool,
    pub last_frame: bool,
    /// It makes a sound track.
    pub audio: bool,
    pub seed: bool,
    /// `pricing_skus`, as numbers.
    pub skus: BTreeMap<String, f64>,
}

impl VideoModel {
    /// It keeps the look of reference pictures, as far as anyone has said
    /// (`takesReferences`).
    fn takes_references(&self) -> bool {
        REFERENCE_FAMILIES.iter().any(|f| self.id.starts_with(f))
    }

    /// It makes a clip from a prompt: it lists lengths and sizes (`makesClips`).
    fn makes_clips(&self) -> bool {
        !self.durations.is_empty() && self.resolutions.iter().any(|r| short_side(r).is_some())
    }

    /// Its tiers this understands, smallest first (`tiers`).
    fn tiers(&self) -> Vec<String> {
        let mut list: Vec<String> = self
            .resolutions
            .iter()
            .filter(|r| short_side(r).is_some())
            .cloned()
            .collect();
        list.sort_by_key(|t| short_side(t));
        list
    }
}

fn strings(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect()
}

/// `pricing_skus` as numbers; a price that isn't one is left out (`skusOf`).
fn skus_of(raw: Option<&Value>) -> BTreeMap<String, f64> {
    raw.and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter_map(|(k, v)| {
            let n = match v {
                Value::Number(n) => n.as_f64(),
                Value::String(s) => s.trim().parse::<f64>().ok(),
                _ => None,
            }?;
            n.is_finite().then(|| (k.clone(), n))
        })
        .collect()
}

/// Whole positive seconds, ascending, once each (`durationsOf`).
fn durations_of(raw: Option<&Value>) -> Vec<u32> {
    let set: BTreeSet<u32> = raw
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_f64)
        .filter(|d| *d > 0.0 && d.fract() == 0.0 && *d <= f64::from(u32::MAX))
        .map(|d| d as u32)
        .collect();
    set.into_iter().collect()
}

/// The list's models; anything malformed is left out (`parseVideoModels`).
pub fn parse_models(payload: &Value) -> Vec<VideoModel> {
    payload
        .get("data")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|r| {
            let id = r.get("id")?.as_str().filter(|s| !s.is_empty())?;
            let frames = strings(r.get("supported_frame_images"));
            Some(VideoModel {
                id: id.to_string(),
                name: r
                    .get("name")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(id)
                    .to_string(),
                durations: durations_of(r.get("supported_durations")),
                resolutions: strings(r.get("supported_resolutions")),
                ratios: strings(r.get("supported_aspect_ratios")),
                first_frame: frames.iter().any(|f| f == "first_frame"),
                last_frame: frames.iter().any(|f| f == "last_frame"),
                audio: r.get("generate_audio").and_then(Value::as_bool) == Some(true),
                seed: r.get("seed").and_then(Value::as_bool) == Some(true),
                skus: skus_of(r.get("pricing_skus")),
            })
        })
        .collect()
}

/// A tier's short side in pixels (`shortSide`): `720p` is 720, `2K` 1440,
/// `4K` 2160; `None` for anything else.
fn short_side(tier: &str) -> Option<u32> {
    let lower = tier.to_ascii_lowercase();
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if let Some(n) = lower.strip_suffix('p').filter(|n| digits(n)) {
        return n.parse().ok();
    }
    match lower.strip_suffix('k').filter(|n| digits(n))? {
        "2" => Some(1440),
        "4" => Some(2160),
        _ => None,
    }
}

/// The tier a clip is made at (`tierOf`): `wanted` when listed, else 720p,
/// else the smallest.
fn tier_of(m: &VideoModel, wanted: Option<&str>) -> String {
    let list = m.tiers();
    if let Some(w) = wanted.filter(|w| list.iter().any(|t| t == w)) {
        return w.to_string();
    }
    list.iter()
        .find(|t| t.eq_ignore_ascii_case("720p"))
        .or(list.first())
        .cloned()
        .unwrap_or_else(|| "720p".to_string())
}

/// A tier and ratio in pixels (`pixelSize`): the tier's short side, the long
/// side to the nearest even pixel.
fn pixel_size(tier: &str, ratio: &str) -> (u32, u32) {
    let short = short_side(tier).unwrap_or(720);
    let r = ratio_of(ratio).unwrap_or(16.0 / 9.0);
    let long = ((f64::from(short) * r.max(1.0 / r)) / 2.0).round() as u32 * 2;
    if r >= 1.0 {
        (long, short)
    } else {
        (short, long)
    }
}

/// The ratio a landscape clip is described at (`landscapeRatio`): 16:9 when
/// listed, else the widest landscape one, else the first.
fn landscape_ratio(m: &VideoModel) -> String {
    if m.ratios.is_empty() || m.ratios.iter().any(|r| r == "16:9") {
        return "16:9".to_string();
    }
    m.ratios
        .iter()
        .filter(|r| ratio_of(r).unwrap_or(0.0) >= 1.0)
        .max_by(|a, b| {
            ratio_of(a)
                .partial_cmp(&ratio_of(b))
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .unwrap_or(&m.ratios[0])
        .clone()
}

/// The listed length nearest `seconds`, the first on a tie (`nearestDuration`).
fn nearest_duration(m: &VideoModel, seconds: u32) -> u32 {
    let mut best: Option<u32> = None;
    for &d in &m.durations {
        if best.is_none_or(|b| d.abs_diff(seconds) < b.abs_diff(seconds)) {
            best = Some(d);
        }
    }
    best.unwrap_or(DEFAULT_SECONDS)
}

/// What `m` can do and make at `tier`, as every video backend reports it
/// (`capsOf`).
pub fn caps_of(m: &VideoModel, tier: &str) -> VideoCaps {
    let landscape = landscape_ratio(m);
    let (w, h) = pixel_size(tier, &landscape);
    let tiers = m.tiers();
    let largest = tiers.last().map_or(tier, String::as_str);
    let (most_w, most_h) = pixel_size(largest, &landscape);
    let longest = m.durations.last().copied().unwrap_or(DEFAULT_SECONDS);
    VideoCaps {
        text: true,
        start_image: m.first_frame,
        end_image: m.last_frame,
        speech: false,
        needs_speech: false,
        sound: m.audio,
        references: m.takes_references(),
        limits: VideoLimits {
            default_fps: CAPS_FPS,
            default_frames: nearest_duration(m, DEFAULT_SECONDS) * CAPS_FPS + 1,
            default_size: format!("{w}x{h}"),
            max_frames: Some(longest * CAPS_FPS + 1),
            max_size: Some(format!("{most_w}x{most_h}")),
            max_pixel_frames: None,
            fixed_fps: Some(CAPS_FPS),
            continues: None,
        },
        continues: None,
        frame_step: 1,
        licence: String::new(),
        commercial_use: None,
    }
}

/// The length to ask for (`durationFor`): the shortest listed that covers
/// `frames` at `fps`, else the longest.
fn duration_for(m: &VideoModel, frames: u32, fps: u32) -> u32 {
    let seconds = if fps > 0 {
        f64::from(frames.saturating_sub(1)) / f64::from(fps)
    } else {
        f64::from(DEFAULT_SECONDS)
    };
    m.durations
        .iter()
        .copied()
        .find(|d| f64::from(*d) >= seconds - 0.05)
        .or(m.durations.last().copied())
        .unwrap_or(DEFAULT_SECONDS)
}

/// The listed tier whose short side is nearest the request's (`resolutionFor`).
fn resolution_for(m: &VideoModel, width: u32, height: u32) -> String {
    let want = width.min(height);
    let mut best: Option<(String, u32)> = None;
    for t in m.tiers() {
        let gap = short_side(&t).unwrap_or(0).abs_diff(want);
        if best.as_ref().is_none_or(|(_, g)| gap < *g) {
            best = Some((t, gap));
        }
    }
    best.map_or_else(|| "720p".to_string(), |(t, _)| t)
}

/// What one clip is sent with (`ClipRequest`).
#[derive(Clone, Debug, Default)]
pub struct ClipRequest {
    pub prompt: String,
    pub width: u32,
    pub height: u32,
    pub frames: u32,
    pub fps: u32,
    pub seed: u64,
    /// Data URLs of the pictures to start and end on.
    pub start_url: Option<String>,
    pub end_url: Option<String>,
    /// Data URLs of pictures whose look to keep.
    pub reference_urls: Vec<String>,
}

/// The body of `POST /v1/videos` for `req` on `m`: only what `m` lists is
/// sent (`buildClipBody`).
pub fn clip_body(m: &VideoModel, req: &ClipRequest) -> Value {
    let mut body = Map::new();
    body.insert("model".into(), json!(m.id));
    body.insert("prompt".into(), json!(req.prompt.trim()));
    body.insert(
        "duration".into(),
        json!(duration_for(m, req.frames, req.fps)),
    );
    body.insert(
        "resolution".into(),
        json!(resolution_for(m, req.width, req.height)),
    );
    if let Some(ratio) = nearest_aspect_ratio(&m.ratios, req.width, req.height) {
        body.insert("aspect_ratio".into(), json!(ratio));
    }
    if m.audio {
        body.insert("generate_audio".into(), json!(true));
    }
    if m.seed {
        body.insert("seed".into(), json!(req.seed));
    }
    let frame = |url: &str, kind: &str| json!({ "type": "image_url", "image_url": { "url": url }, "frame_type": kind });
    let mut frames = Vec::new();
    if let Some(url) = req.start_url.as_deref().filter(|_| m.first_frame) {
        frames.push(frame(url, "first_frame"));
    }
    if let Some(url) = req.end_url.as_deref().filter(|_| m.last_frame) {
        frames.push(frame(url, "last_frame"));
    }
    if !frames.is_empty() {
        body.insert("frame_images".into(), Value::Array(frames));
    }
    if m.takes_references() && !req.reference_urls.is_empty() {
        let refs = req
            .reference_urls
            .iter()
            .take(MAX_REFERENCES)
            .map(|url| json!({ "type": "image_url", "image_url": { "url": url } }))
            .collect();
        body.insert("input_references".into(), Value::Array(refs));
    }
    Value::Object(body)
}

/// A job, as a poll describes it (`ClipJob`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ClipJob {
    pub id: String,
    /// `pending`, `in_progress`, `completed`, `failed`, `cancelled` or `expired`.
    pub status: String,
    /// `queued_at_provider`, `generating`, `finalizing`, …; empty when it
    /// doesn't say.
    pub detail: String,
    /// Percent done, from a provider that says.
    pub progress: Option<f64>,
    pub error: Option<String>,
    /// What it cost, in US dollars, once it says.
    pub cost: Option<f64>,
}

impl ClipJob {
    /// The job has ended, one way or another (`ended`).
    fn ended(&self) -> bool {
        self.status != "pending" && self.status != "in_progress"
    }
}

const STATUSES: [&str; 6] = [
    "pending",
    "in_progress",
    "completed",
    "failed",
    "cancelled",
    "expired",
];

/// A job from OpenRouter's JSON, or `None` when it has no id (`readClipJob`).
pub fn read_job(j: &Value) -> Option<ClipJob> {
    let id = j.get("id")?.as_str().filter(|s| !s.is_empty())?;
    let status = j
        .get("status")
        .and_then(Value::as_str)
        .filter(|s| STATUSES.contains(s))
        .unwrap_or("pending");
    let error = match j.get("error") {
        Some(Value::String(s)) => Some(s.clone()),
        Some(e) => e.get("message").and_then(Value::as_str).map(String::from),
        None => None,
    }
    .filter(|e| !e.is_empty());
    let number = |v: Option<&Value>| v.and_then(Value::as_f64).filter(|n| n.is_finite());
    Some(ClipJob {
        id: id.to_string(),
        status: status.to_string(),
        detail: j
            .get("status_detail")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        progress: number(j.get("progress")),
        error,
        cost: number(j.pointer("/usage/cost")),
    })
}

/// How a job is doing, as the window shows it (`clipProgressOf`).
pub fn progress_of(j: &ClipJob) -> VideoProgress {
    if j.status == "pending" {
        return VideoProgress::phase(if j.detail == "submitting" {
            VideoPhase::Starting
        } else {
            VideoPhase::Queued
        });
    }
    if j.detail == "finalizing" {
        return VideoProgress::phase(VideoPhase::Saving);
    }
    VideoProgress {
        step: j.progress.map(|p| p.round().clamp(0.0, 100.0) as u32),
        total_steps: j.progress.map(|_| 100),
        ..VideoProgress::phase(VideoPhase::Generating)
    }
}

/// A price key's tier, whether it is with sound, and whether it is in cents.
struct Rate {
    tier: Option<String>,
    audio: Option<bool>,
    usd: f64,
}

/// A per-second price key's parts (`rateKey`); `None` for any other key, or
/// one for something a clip here doesn't send (`_video_input`).
fn rate_key(key: &str) -> Option<(Option<String>, Option<bool>, bool)> {
    let key = key.to_ascii_lowercase();
    let (prefix, rest) = [
        "duration_seconds",
        "cents_per_video_output_second",
        "cents_per_second_output",
    ]
    .iter()
    .find_map(|p| key.strip_prefix(p).map(|rest| (*p, rest.to_string())))?;
    let segments_ok = rest.is_empty()
        || (rest.starts_with('_')
            && rest[1..].split('_').all(|s| {
                !s.is_empty()
                    && s.bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            }));
    if !segments_ok {
        return None;
    }
    let audio = if rest.contains("_with_audio") {
        Some(true)
    } else if rest.contains("_without_audio") {
        Some(false)
    } else {
        None
    };
    let last = rest.rsplit('_').next().unwrap_or("");
    let tier = short_side(last).map(|_| last.to_string());
    let mut left = rest.clone();
    if let Some(at) = ["_with_audio", "_without_audio"]
        .iter()
        .filter_map(|s| left.find(s).map(|i| (i, s.len())))
        .min()
    {
        left.replace_range(at.0..at.0 + at.1, "");
    }
    if let Some(t) = &tier {
        if let Some(stripped) = left.strip_suffix(&format!("_{t}")) {
            left = stripped.to_string();
        }
    }
    if !left.is_empty() {
        return None;
    }
    Some((tier, audio, prefix.starts_with("cents")))
}

/// The price that applies of `found` (`pick`): the tier's own, else the one
/// with no tier (OpenRouter's rule); with sound or without as asked, else either.
fn pick(found: &[Rate], tier: &str, audio: bool) -> Option<f64> {
    let want = tier.to_ascii_lowercase();
    let at_tier: Vec<&Rate> = found
        .iter()
        .filter(|f| f.tier.as_deref() == Some(want.as_str()))
        .collect();
    let pool = if at_tier.is_empty() {
        found.iter().filter(|f| f.tier.is_none()).collect()
    } else {
        at_tier
    };
    let same: Vec<&&Rate> = pool.iter().filter(|f| f.audio == Some(audio)).collect();
    let any: Vec<&&Rate> = if same.is_empty() {
        pool.iter().filter(|f| f.audio.is_none()).collect()
    } else {
        same
    };
    let chosen: Vec<f64> = if any.is_empty() {
        pool.iter().map(|f| f.usd).collect()
    } else {
        any.iter().map(|f| f.usd).collect()
    };
    chosen.into_iter().reduce(f64::max)
}

/// US dollars a second at `tier`, from a per-second price (`perSecondUsd`).
pub fn per_second_usd(m: &VideoModel, tier: &str, audio: bool) -> Option<f64> {
    let found: Vec<Rate> = m
        .skus
        .iter()
        .filter_map(|(k, v)| {
            let (tier, audio, cents) = rate_key(k)?;
            Some(Rate {
                tier,
                audio,
                usd: if cents { v / 100.0 } else { *v },
            })
        })
        .collect();
    pick(&found, tier, audio)
}

/// `video_tokens[_<tier>][_without_audio]`'s tier and sound.
fn token_key(key: &str) -> Option<(Option<String>, Option<bool>)> {
    let key = key.to_ascii_lowercase();
    let mut rest = key.strip_prefix("video_tokens")?;
    let audio = match rest.strip_suffix("_without_audio") {
        Some(r) => {
            rest = r;
            Some(false)
        }
        None => None,
    };
    if rest.is_empty() {
        return Some((None, audio));
    }
    let tier = rest.strip_prefix('_')?;
    let b = tier.as_bytes();
    let fits = match b.last()? {
        b'p' => b.len() > 1 && b[..b.len() - 1].iter().all(u8::is_ascii_digit),
        b'k' => b.len() == 2 && b[0].is_ascii_digit(),
        _ => false,
    };
    fits.then(|| (Some(tier.to_string()), audio))
}

/// US dollars a video token at `tier`, for a model priced by token
/// (`perTokenUsd`, Seedance).
fn per_token_usd(m: &VideoModel, tier: &str, audio: bool) -> Option<f64> {
    let found: Vec<Rate> = m
        .skus
        .iter()
        .filter_map(|(k, v)| {
            let (tier, audio) = token_key(k)?;
            Some(Rate {
                tier,
                audio,
                usd: *v,
            })
        })
        .collect();
    pick(&found, tier, audio)
}

/// About what a clip of `seconds` at `width` × `height` costs, in US dollars
/// (`estimateUsd`); `None` when the model is priced some way this can't
/// tell. A model priced by token is counted as ByteDance counts them,
/// width × height × fps × seconds ÷ 1024, at 24 fps.
pub fn estimate_usd(m: &VideoModel, seconds: u32, width: u32, height: u32) -> Option<f64> {
    let tier = resolution_for(m, width, height);
    if let Some(rate) = per_second_usd(m, &tier, m.audio) {
        return Some(rate * f64::from(seconds));
    }
    let per_token = per_token_usd(m, &tier, m.audio)?;
    let tokens =
        f64::from(width) * f64::from(height) * f64::from(CAPS_FPS) * f64::from(seconds) / 1024.0;
    Some(tokens * per_token)
}

/// The per-clip limit in US dollars; 0 is none (`maxClipUsd`).
fn max_clip_usd(entry: &Entry) -> f64 {
    match entry.options.get("maxClipUsd").map(|s| s.trim()) {
        None | Some("") => DEFAULT_MAX_CLIP_USD,
        Some(raw) => raw
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite() && *n >= 0.0)
            .unwrap_or(DEFAULT_MAX_CLIP_USD),
    }
}

fn unconfigured(message: String) -> VideoError {
    VideoError::new(VideoErrorKind::Unconfigured, message)
}

fn rejected(message: impl Into<String>) -> VideoError {
    VideoError::new(VideoErrorKind::Rejected, message)
}

/// A refusal as a video error (`refusal` in `openrouterCalls.ts`): a bad key,
/// or no provider left for the model, passes over; so does a busy or broken
/// server; no credit, or a request it won't do, stops.
fn refusal(status: u16, body: &str) -> VideoError {
    let said = said(status, body);
    let (kind, message) = match status {
        401 => (
            VideoErrorKind::Unconfigured,
            format!("OpenRouter refused the key: {said} — Settings → API keys."),
        ),
        402 => (
            VideoErrorKind::Rejected,
            format!("OpenRouter: {said} (the key is out of credit)."),
        ),
        404 => (
            VideoErrorKind::Unconfigured,
            format!(
                "OpenRouter can't make the clip with this model: {said}. The privacy settings on \
                 openrouter.ai (data policy, zero data retention, allowed providers) can rule out \
                 all of its providers."
            ),
        ),
        429 | 500..=599 => (
            VideoErrorKind::Unreachable,
            format!("OpenRouter refused the clip: {said}"),
        ),
        _ => (
            VideoErrorKind::Rejected,
            format!("OpenRouter refused the clip: {said}"),
        ),
    };
    VideoError {
        status: Some(status),
        ..VideoError::new(kind, message)
    }
}

/// A client through Settings → Network's proxy.
fn client(env: &Env, timeout: Duration) -> Result<reqwest::Client, VideoError> {
    let proxy: Option<crate::proxy::ProxyConfig> =
        setting(&env.db, "proxy").and_then(|v| serde_json::from_value(v).ok());
    crate::proxy::apply_proxy(reqwest::Client::builder().timeout(timeout), proxy.as_ref())
        .and_then(|b| b.build().map_err(|e| e.to_string()))
        .map_err(|e| unconfigured(format!("Could not reach OpenRouter: {e}")))
}

/// Send `req`; its status, content type and body, or why it got none.
async fn send(
    req: reqwest::RequestBuilder,
    cancel: &CancellationToken,
) -> Result<(u16, String, Vec<u8>), VideoError> {
    let sent = async {
        let res = req.send().await.map_err(|e| {
            if e.is_timeout() {
                VideoError::new(
                    VideoErrorKind::Timeout,
                    "OpenRouter did not answer in time.",
                )
            } else {
                VideoError::new(
                    VideoErrorKind::Unreachable,
                    format!("Could not reach OpenRouter: {e}"),
                )
            }
        })?;
        let status = res.status().as_u16();
        let ctype = res
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        let body = res.bytes().await.map_err(|e| {
            VideoError::new(
                VideoErrorKind::Unreachable,
                format!("Could not reach OpenRouter: {e}"),
            )
        })?;
        Ok((status, ctype, body.to_vec()))
    };
    tokio::select! {
        _ = cancel.cancelled() => Err(VideoError::new(VideoErrorKind::Cancelled, CANCELLED)),
        answer = sent => answer,
    }
}

/// An answer's JSON, or the refusal it was (`jsonOf`).
fn json_of((status, _, body): (u16, String, Vec<u8>)) -> Result<Value, VideoError> {
    let text = String::from_utf8_lossy(&body);
    if !(200..300).contains(&status) {
        return Err(refusal(status, &text));
    }
    serde_json::from_str(&text).map_err(|_| rejected("OpenRouter sent an answer that is not JSON."))
}

/// `GET` `path` under OpenRouter's API, as JSON.
async fn get_json(
    env: &Env,
    path: &str,
    key: Option<&str>,
    cancel: &CancellationToken,
) -> Result<Value, VideoError> {
    let client = client(env, CALL_TIMEOUT)?;
    let url = format!("{}{path}", env.openrouter_base);
    json_of(send(request(&client, reqwest::Method::GET, url, key), cancel).await?)
}

/// Model lists by API base, kept an hour (`hourlyList`).
static MODELS: Mutex<Vec<(String, Instant, Vec<VideoModel>)>> = Mutex::new(Vec::new());

/// OpenRouter's video models, asked for at most once an hour (`videoModels`).
async fn video_models(
    env: &Env,
    cancel: &CancellationToken,
) -> Result<Vec<VideoModel>, VideoError> {
    let base = &env.openrouter_base;
    if let Some((_, _, models)) = MODELS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|(b, at, _)| b == base && at.elapsed() < LIST_TTL)
    {
        return Ok(models.clone());
    }
    let models = parse_models(&get_json(env, "/v1/videos/models", None, cancel).await?);
    let mut kept = MODELS.lock().unwrap_or_else(|e| e.into_inner());
    kept.retain(|(b, _, _)| b != base);
    kept.push((base.clone(), Instant::now(), models.clone()));
    Ok(models)
}

/// `entry`'s model from the list, or why it can't make clips (`chosenModel`).
async fn chosen_model(
    entry: &Entry,
    env: &Env,
    cancel: &CancellationToken,
) -> Result<VideoModel, VideoError> {
    let id = entry.model.trim();
    if id.is_empty() {
        return Err(unconfigured(format!(
            "No OpenRouter video model is chosen — {SECTION}."
        )));
    }
    video_models(env, cancel)
        .await?
        .into_iter()
        .find(|m| m.id == id && m.makes_clips())
        .ok_or_else(|| unconfigured(format!("OpenRouter no longer lists {id} — {SECTION}.")))
}

/// The key, or that none is chosen (`keyOf`).
fn key_of(key: &str) -> Result<&str, VideoError> {
    let key = key.trim();
    if key.is_empty() {
        return Err(unconfigured(format!(
            "No OpenRouter API key is chosen — {SECTION}."
        )));
    }
    Ok(key)
}

/// What `entry`'s model can do at its tier (`capabilities()`).
pub(super) async fn capabilities(
    entry: &Entry,
    env: &Env,
    cancel: &CancellationToken,
) -> Result<VideoCaps, VideoError> {
    let m = chosen_model(entry, env, cancel).await?;
    let tier = tier_of(&m, entry.options.get("resolution").map(String::as_str));
    Ok(caps_of(&m, &tier))
}

/// Refuse what `m` can't do, or what would cost more than the limit, before
/// anything is sent (`check`).
fn check(entry: &Entry, m: &VideoModel, req: &VideoRequest) -> Result<(), VideoError> {
    let name = &m.name;
    if req.audio.is_some() {
        return Err(unconfigured(format!(
            "{name} on OpenRouter can't make someone speak."
        )));
    }
    if req.start_image.is_some() && !m.first_frame {
        return Err(unconfigured(format!(
            "{name} on OpenRouter can't start from a picture."
        )));
    }
    if !req.references.is_empty() && !m.takes_references() {
        return Err(unconfigured(format!(
            "{name} on OpenRouter can't keep the look of reference pictures."
        )));
    }
    if req.end_image.is_some() && !m.last_frame {
        return Err(unconfigured(format!(
            "{name} on OpenRouter can't end on a picture."
        )));
    }
    let limit = max_clip_usd(entry);
    if limit == 0.0 {
        return Ok(());
    }
    let seconds = duration_for(m, req.frames, req.fps);
    let Some(cost) = estimate_usd(m, seconds, req.width, req.height) else {
        return Err(unconfigured(format!(
            "Haruspex can't tell what a clip from {name} costs, so the {} limit per clip in \
             {SECTION} can't be checked. Set it to 0 to allow it.",
            format_usd(limit)
        )));
    };
    if cost > limit {
        return Err(unconfigured(format!(
            "A clip of {seconds} s from {name} would cost about {}, over the {} limit per clip in \
             {SECTION}.",
            format_usd(cost),
            format_usd(limit)
        )));
    }
    Ok(())
}

/// A picture from the image cache as a data URL (`dataUrlOf`).
fn data_url_of(image: &CachedFile, env: &Env) -> Result<String, VideoError> {
    let bytes = crate::image_cache::commands::read_cached(&env.db, &env.image_dir, &image.hash)
        .map_err(|_| rejected(format!("{} is no longer in the image cache.", image.name)))?;
    let mime = image::guess_format(&bytes).map_or("image/png", |f| f.to_mime_type());
    let data = base64::engine::general_purpose::STANDARD.encode(&bytes);
    Ok(format!("data:{mime};base64,{data}"))
}

/// `POST /v1/videos` (`submit`). A 400 with reference pictures says they may
/// be why, and is passed on to the next model: which models take them is a
/// guess.
async fn submit(
    env: &Env,
    key: &str,
    m: &VideoModel,
    body: &Value,
    cancel: &CancellationToken,
) -> Result<Value, VideoError> {
    let client = client(env, SUBMIT_TIMEOUT)?;
    let url = format!("{}/v1/videos", env.openrouter_base);
    let answer = send(
        request(&client, reqwest::Method::POST, url, Some(key)).json(body),
        cancel,
    )
    .await?;
    if answer.0 == 400 && body.get("input_references").is_some() {
        let e = refusal(400, &String::from_utf8_lossy(&answer.2));
        return Err(VideoError {
            status: Some(400),
            ..unconfigured(format!(
                "{} ({} may not take reference pictures.)",
                e.message, m.name
            ))
        });
    }
    json_of(answer)
}

/// Poll job `id` until it ends (`follow`); the job as it ended. A stop ends
/// the wait, not the job.
async fn follow(env: &Env, key: &str, id: &str, run: Run<'_>) -> Result<ClipJob, VideoError> {
    let deadline = Instant::now() + CLIP_DEADLINE;
    let path = format!("/v1/videos/{}", urlencoding::encode(id));
    let stopped = || VideoError::new(VideoErrorKind::Cancelled, NOT_CANCELLED);
    loop {
        if run.cancel.is_cancelled() {
            return Err(stopped());
        }
        let job = match get_json(env, &path, Some(key), run.cancel).await {
            Ok(v) => read_job(&v),
            Err(e) if e.kind == VideoErrorKind::Cancelled => return Err(stopped()),
            Err(e) => return Err(e),
        };
        let Some(job) = job else {
            return Err(rejected("OpenRouter lost track of the clip."));
        };
        if job.ended() {
            return Ok(job);
        }
        (run.on)(VideoUpdate::Progress(progress_of(&job)));
        if Instant::now() > deadline {
            return Err(VideoError::new(
                VideoErrorKind::Timeout,
                "OpenRouter took over an hour to make the clip.",
            ));
        }
        tokio::select! {
            _ = run.cancel.cancelled() => return Err(stopped()),
            _ = tokio::time::sleep(env.poll * POLL_FACTOR) => {}
        }
    }
}

/// Download the finished clip into the audio cache as it came, MP4 or WebM,
/// as the window keeps it (`keep`).
async fn keep(
    env: &Env,
    key: &str,
    id: &str,
    req: &VideoRequest,
    run: Run<'_>,
) -> Result<crate::audio_cache::commands::StoredAudio, VideoError> {
    let client = client(env, DOWNLOAD_TIMEOUT)?;
    let url = format!(
        "{}/v1/videos/{}/content?index=0",
        env.openrouter_base,
        urlencoding::encode(id)
    );
    let (status, ctype, bytes) = send(
        request(&client, reqwest::Method::GET, url, Some(key)),
        run.cancel,
    )
    .await
    .map_err(|e| match e.kind {
        VideoErrorKind::Cancelled => VideoError::new(VideoErrorKind::Cancelled, NOT_CANCELLED),
        _ => e,
    })?;
    if !(200..300).contains(&status) {
        return Err(refusal(status, &String::from_utf8_lossy(&bytes)));
    }
    let base = ctype.split(';').next().unwrap_or("").trim();
    let mime = if base.eq_ignore_ascii_case(WEBM) {
        WEBM
    } else {
        MP4
    };
    let title = Some(req.title.trim().to_string()).filter(|t| !t.is_empty());
    let kept_as = (
        run.owner.conversation_id.as_deref(),
        run.owner.code_session_id.as_deref(),
    );
    let not_kept = |e: String| rejected(format!("The clip could not be kept: {e}"));
    crate::audio_cache::commands::store_bytes_titled(
        &env.db,
        &env.audio_dir,
        &bytes,
        mime,
        title.clone(),
        kept_as.0,
        kept_as.1,
    )
    .map_err(not_kept)
}

/// Follow job `id` to its end and keep the clip (`finish`); `model` is what
/// the answer names.
async fn finish(
    key: &str,
    id: &str,
    model: &str,
    req: &VideoRequest,
    run: Run<'_>,
) -> Result<VideoResult, VideoError> {
    let env = run.env;
    let job = follow(env, key, id, run).await?;
    if job.status != "completed" {
        let why = job
            .error
            .clone()
            .unwrap_or_else(|| format!("the job was {}", job.status));
        return Err(rejected(format!("OpenRouter made no clip: {why}.")));
    }
    // Paid for now, whether or not the download works.
    generation_spend::record(&env.db, SpendKind::Clip, 1, job.cost);
    if let Some(cost) = job.cost {
        log::debug!("openrouter: {model} cost {}", format_usd(cost));
    }
    (run.on)(VideoUpdate::Progress(VideoProgress::phase(
        VideoPhase::Saving,
    )));
    let stored = keep(env, key, id, req, run).await?;
    let made = what_was_made(
        env,
        &stored.hash,
        (req.width, req.height, req.frames, f64::from(req.fps)),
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
        cost_usd: job.cost,
        kept: false,
        continued: false,
        held: None,
    })
}

/// Send one clip and follow it to its end (`generateWith`).
pub(super) async fn generate(
    entry: &Entry,
    req: &VideoRequest,
    run: Run<'_>,
) -> Result<(VideoResult, Option<VideoJobHandle>), VideoError> {
    let env = run.env;
    let m = chosen_model(entry, env, run.cancel).await?;
    check(entry, &m, req)?;
    let key = key_of(&entry.api_key)?;
    let start_url = req
        .start_image
        .as_ref()
        .map(|i| data_url_of(i, env))
        .transpose()?;
    let end_url = req
        .end_image
        .as_ref()
        .map(|i| data_url_of(i, env))
        .transpose()?;
    let reference_urls = req
        .references
        .iter()
        .take(MAX_REFERENCES)
        .map(|i| data_url_of(i, env))
        .collect::<Result<Vec<_>, _>>()?;
    let body = clip_body(
        &m,
        &ClipRequest {
            prompt: req.prompt.clone(),
            width: req.width,
            height: req.height,
            frames: req.frames,
            fps: req.fps,
            seed: req.seed % SEED_LIMIT,
            start_url,
            end_url,
            reference_urls,
        },
    );
    (run.on)(VideoUpdate::Progress(VideoProgress::phase(
        VideoPhase::Starting,
    )));
    let created = read_job(&submit(env, key, &m, &body, run.cancel).await?)
        .ok_or_else(|| rejected("OpenRouter made no job."))?;
    let handle = VideoJobHandle {
        backend: KIND.to_string(),
        base_url: env.openrouter_base.clone(),
        id: created.id.clone(),
        model: m.id.clone(),
        key_id: entry.key_id.clone(),
        entry_id: entry.id.clone(),
        extra: BTreeMap::new(),
    };
    (run.on)(VideoUpdate::Handed(handle.clone()));
    let made = finish(key, &created.id, &entry.name, req, run).await?;
    Ok((made, Some(handle)))
}

/// Follow a job an earlier run sent (`resume`). `entry` is the model it was
/// sent for, when it still is.
pub(super) async fn resume(
    entry: Option<&Entry>,
    handle: &VideoJobHandle,
    api_key: &str,
    req: &VideoRequest,
    run: Run<'_>,
) -> Result<VideoResult, VideoError> {
    let key = key_of(api_key)?;
    let name = entry
        .filter(|e| e.id == handle.entry_id && e.model == handle.model)
        .map_or(handle.model.as_str(), |e| e.name.as_str());
    finish(key, &handle.id, name, req, run).await
}

/// OpenRouter keeps no clip for a later one to continue, so there is nothing
/// to let go of.
pub(super) async fn release(handle: &VideoJobHandle, _api_key: &str) {
    log::debug!("openrouter keeps no clip to release ({})", handle.id);
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use axum::extract::{Path, State};
    use axum::http::{HeaderMap, StatusCode};
    use axum::routing::{get, post};
    use axum::{Json, Router};

    use super::super::video::{route, Listen, Owner};
    use super::super::video_toolchest::fake::caches;
    use super::*;

    /// What the fake OpenRouter answers, and what it was sent.
    #[derive(Clone, Default)]
    struct Fake {
        /// A refusal of the next job, as (status, body).
        refuse: Arc<Mutex<Option<(u16, Value)>>>,
        /// Each poll's job, in turn; the last repeats.
        polls: Arc<Mutex<Vec<Value>>>,
        asked: Arc<Mutex<usize>>,
        /// Each job request's body.
        posted: Arc<Mutex<Vec<Value>>>,
        /// The `Authorization` header of each job request.
        keys: Arc<Mutex<Vec<String>>>,
        fetched: Arc<Mutex<Vec<String>>>,
        /// The content type of a finished clip.
        clip_type: Arc<Mutex<String>>,
    }

    fn models() -> Value {
        json!({ "data": [
            {
                "id": "google/veo-3.1", "name": "Veo 3.1",
                "supported_durations": [8, 4, 6, -1, 4.5],
                "supported_resolutions": ["720p", "1080p", "4K"],
                "supported_aspect_ratios": ["16:9", "9:16"],
                "supported_frame_images": ["first_frame", "last_frame"],
                "generate_audio": true, "seed": true,
                "pricing_skus": {
                    "duration_seconds_with_audio_720p": "0.2",
                    "duration_seconds_without_audio_720p": 0.1,
                    "duration_seconds_with_audio": 0.4,
                    "duration_seconds_video_input": 9
                }
            },
            {
                "id": "bytedance/seedance-2-pro", "name": "Seedance 2",
                "supported_durations": [5, 10],
                "supported_resolutions": ["480p", "1080p"],
                "supported_aspect_ratios": ["1:1", "4:3", "21:9"],
                "supported_frame_images": ["first_frame"],
                "pricing_skus": { "video_tokens": 0.000001 }
            },
            {
                "id": "acme/avatar", "name": "Avatar",
                "supported_durations": [], "supported_resolutions": []
            },
            { "name": "no id" }
        ]})
    }

    async fn serve(fake: Fake) -> String {
        let app = Router::new()
            .route("/v1/videos/models", get(|| async { Json(models()) }))
            .route(
                "/v1/videos",
                post(
                    |State(fake): State<Fake>, headers: HeaderMap, Json(body): Json<Value>| async move {
                        fake.posted.lock().unwrap().push(body);
                        let auth = headers
                            .get("authorization")
                            .and_then(|v| v.to_str().ok())
                            .unwrap_or("")
                            .to_string();
                        fake.keys.lock().unwrap().push(auth);
                        match fake.refuse.lock().unwrap().take() {
                            Some((status, body)) => {
                                (StatusCode::from_u16(status).unwrap(), Json(body))
                            }
                            None => (
                                StatusCode::ACCEPTED,
                                Json(json!({ "id": "gen-1", "status": "pending" })),
                            ),
                        }
                    },
                ),
            )
            .route(
                "/v1/videos/{id}",
                get(|State(fake): State<Fake>| async move {
                    let polls = fake.polls.lock().unwrap().clone();
                    let mut asked = fake.asked.lock().unwrap();
                    let job = polls[(*asked).min(polls.len() - 1)].clone();
                    *asked += 1;
                    Json(job)
                }),
            )
            .route(
                "/v1/videos/{id}/content",
                get(
                    |State(fake): State<Fake>, Path(id): Path<String>| async move {
                        fake.fetched.lock().unwrap().push(id.clone());
                        let ctype = fake.clip_type.lock().unwrap().clone();
                        let ctype = if ctype.is_empty() {
                            WEBM.to_string()
                        } else {
                            ctype
                        };
                        (
                            [(axum::http::header::CONTENT_TYPE, ctype)],
                            format!("CLIP {id}").into_bytes(),
                        )
                    },
                ),
            )
            .with_state(fake);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        format!("http://{addr}")
    }

    fn done(cost: f64) -> Value {
        json!({ "id": "gen-1", "status": "completed", "usage": { "cost": cost } })
    }

    fn entry(model: &str, key: &str) -> Entry {
        Entry {
            id: "veo".into(),
            name: "Veo".into(),
            backend: KIND.into(),
            url: "https://openrouter.ai/api/v1".into(),
            key_id: "or".into(),
            api_key: key.into(),
            model: model.into(),
            ..Entry::default()
        }
    }

    fn request() -> VideoRequest {
        VideoRequest {
            title: "Fox".into(),
            prompt: " a fox runs ".into(),
            width: 1280,
            height: 720,
            frames: 97,
            fps: 24,
            seed: (1 << 31) + 7,
            ..VideoRequest::default()
        }
    }

    fn run_with<'a>(
        owner: &'a Owner,
        on: Listen<'a>,
        cancel: &'a CancellationToken,
        env: &'a Env,
    ) -> Run<'a> {
        Run {
            owner,
            on,
            cancel,
            env,
        }
    }

    /// Caches, with OpenRouter at `base`.
    fn caches_at(base: &str) -> super::super::video_toolchest::fake::Caches {
        let mut c = caches();
        c.env.openrouter_base = base.to_string();
        c
    }

    fn png() -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(4, 2, image::Rgba([255, 0, 0, 255]));
        let mut out = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    #[test]
    fn a_model_says_what_it_can_do_at_its_tier() {
        let all = parse_models(&models());
        assert_eq!(all.len(), 3, "the row with no id is left out");
        let veo = &all[0];
        assert_eq!(veo.durations, [4, 6, 8]);
        assert!(veo.makes_clips() && !all[2].makes_clips());
        assert_eq!(veo.tiers(), ["720p", "1080p", "4K"]);
        assert_eq!(tier_of(veo, Some("1080p")), "1080p");
        assert_eq!(tier_of(veo, Some("8K")), "720p");
        assert_eq!(tier_of(&all[1], None), "480p");
        let caps = caps_of(veo, "720p");
        assert!(caps.text && caps.start_image && caps.end_image && caps.sound);
        assert!(!caps.speech && !caps.references);
        assert_eq!(caps.limits.default_size, "1280x720");
        assert_eq!(caps.limits.default_frames, 4 * 24 + 1);
        assert_eq!(caps.limits.max_frames, Some(8 * 24 + 1));
        assert_eq!(caps.limits.max_size.as_deref(), Some("3840x2160"));
        assert_eq!(caps.limits.fixed_fps, Some(24));
        assert_eq!(caps.frame_step, 1);
        // No 16:9: the widest landscape ratio.
        let seedance = caps_of(&all[1], "480p");
        assert_eq!(seedance.limits.default_size, "1120x480");
        assert!(seedance.references && !seedance.end_image);
        assert_eq!(pixel_size("720p", "9:16"), (720, 1280));
    }

    #[test]
    fn the_body_sends_only_what_the_model_lists() {
        let all = parse_models(&models());
        let req = ClipRequest {
            prompt: " fox ".into(),
            width: 720,
            height: 1280,
            frames: 121,
            fps: 24,
            seed: 7,
            start_url: Some("data:a".into()),
            end_url: Some("data:b".into()),
            reference_urls: vec!["data:r".into()],
        };
        let body = clip_body(&all[0], &req);
        assert_eq!(body["duration"], 6, "the shortest that covers 5 s");
        assert_eq!(body["resolution"], "720p");
        assert_eq!(body["aspect_ratio"], "9:16");
        assert_eq!(body["generate_audio"], true);
        assert_eq!(body["seed"], 7);
        assert_eq!(body["frame_images"][1]["frame_type"], "last_frame");
        assert!(body.get("input_references").is_none());
        let body = clip_body(&all[1], &req);
        assert_eq!(body["frame_images"].as_array().unwrap().len(), 1);
        assert_eq!(body["input_references"][0]["image_url"]["url"], "data:r");
        assert!(body.get("seed").is_none() && body.get("generate_audio").is_none());
        assert_eq!(body["resolution"], "480p");
    }

    #[test]
    fn a_clip_is_priced_as_the_window_prices_it() {
        let all = parse_models(&models());
        assert_eq!(per_second_usd(&all[0], "720p", true), Some(0.2));
        assert_eq!(per_second_usd(&all[0], "720p", false), Some(0.1));
        // No 1080p price: the one with no tier.
        assert_eq!(per_second_usd(&all[0], "1080p", true), Some(0.4));
        assert_eq!(estimate_usd(&all[0], 8, 1280, 720), Some(1.6));
        let tokens = estimate_usd(&all[1], 5, 1280, 720).unwrap();
        assert!((tokens - 1280.0 * 720.0 * 24.0 * 5.0 / 1024.0 * 0.000001).abs() < 1e-9);
        assert_eq!(
            rate_key("cents_per_second_output_1080p"),
            Some((Some("1080p".into()), None, true))
        );
        assert!(rate_key("duration_seconds_video_input").is_none());
        assert_eq!(
            token_key("video_tokens_720p_without_audio"),
            Some((Some("720p".into()), Some(false)))
        );
        assert!(token_key("video_tokens_x").is_none());
    }

    #[test]
    fn a_job_reads_as_the_window_reads_it() {
        let job =
            read_job(&json!({ "id": "g", "status": "in_progress", "progress": 41.6 })).unwrap();
        assert_eq!(
            progress_of(&job),
            VideoProgress {
                step: Some(42),
                total_steps: Some(100),
                ..VideoProgress::phase(VideoPhase::Generating)
            }
        );
        let odd = read_job(&json!({ "id": "g", "status": "weird", "status_detail": "submitting" }));
        assert_eq!(progress_of(&odd.unwrap()).phase, VideoPhase::Starting);
        let failed =
            read_job(&json!({ "id": "g", "status": "failed", "error": { "message": "nsfw" } }));
        assert_eq!(failed.unwrap().error.as_deref(), Some("nsfw"));
        assert!(read_job(&json!({ "status": "pending" })).is_none());
    }

    #[test]
    fn refusals_are_sorted_as_the_window_sorts_them() {
        let body = r#"{"error":{"message":"Nope"}}"#;
        for (status, kind) in [
            (401, VideoErrorKind::Unconfigured),
            (402, VideoErrorKind::Rejected),
            (404, VideoErrorKind::Unconfigured),
            (429, VideoErrorKind::Unreachable),
            (502, VideoErrorKind::Unreachable),
            (400, VideoErrorKind::Rejected),
        ] {
            let e = refusal(status, body);
            assert_eq!((e.kind, e.status), (kind, Some(status)), "{status}");
            assert!(e.message.contains("Nope"), "{e}");
        }
        assert_eq!(
            refusal(402, body).message,
            "OpenRouter: Nope (the key is out of credit)."
        );
        assert!(!refusal(400, body).pass_over() && refusal(401, body).pass_over());
    }

    #[tokio::test]
    async fn caps_come_from_the_model_list() {
        let base = serve(Fake::default()).await;
        let c = caches_at(&base);
        let cancel = CancellationToken::new();
        let mut veo = entry("google/veo-3.1", "");
        veo.options.insert("resolution".into(), "1080p".into());
        let caps = capabilities(&veo, &c.env, &cancel).await.unwrap();
        assert_eq!(caps.limits.default_size, "1920x1080");
        let gone = capabilities(&entry("acme/avatar", ""), &c.env, &cancel)
            .await
            .unwrap_err();
        assert_eq!(
            gone.message,
            "OpenRouter no longer lists acme/avatar — Settings → Video generation."
        );
        assert!(gone.pass_over());
        let mut away = caches_at("http://127.0.0.1:9");
        away.env.openrouter_base = "http://127.0.0.1:9".into();
        let e = capabilities(&veo, &away.env, &cancel).await.unwrap_err();
        assert_eq!(e.kind, VideoErrorKind::Unreachable);
        assert!(e.pass_over());
    }

    #[tokio::test]
    async fn a_text_clip_is_sent_polled_to_its_end_and_kept_with_its_cost() {
        let fake = Fake::default();
        *fake.polls.lock().unwrap() = vec![
            json!({ "id": "gen-1", "status": "pending", "status_detail": "queued_at_provider" }),
            json!({ "id": "gen-1", "status": "in_progress", "progress": 50 }),
            done(0.8),
        ];
        let base = serve(fake.clone()).await;
        let c = caches_at(&base);
        let heard = Mutex::new(Vec::new());
        let on = |u: VideoUpdate| heard.lock().unwrap().push(u);
        let cancel = CancellationToken::new();
        let (made, handle) = generate(
            &entry("google/veo-3.1", "sk-or-key"),
            &request(),
            run_with(&c.owner, &on, &cancel, &c.env),
        )
        .await
        .unwrap();
        assert_eq!(made.cost_usd, Some(0.8));
        let spent = generation_spend::spend(&c.env.db);
        assert_eq!((spent.clips, spent.usd, spent.unpriced), (1, 0.8, 0));
        assert_eq!(made.model, "Veo");
        assert_eq!(
            made.seed,
            (1 << 31) + 7,
            "the answer keeps the seed asked for"
        );
        assert_eq!(made.mime, WEBM);
        assert_eq!((made.width, made.height), (1280, 720));
        assert!(made.url.ends_with(&made.hash));
        let bytes =
            crate::audio_cache::commands::read_bytes(&c.env.db, &c.env.audio_dir, &made.hash)
                .unwrap();
        assert_eq!(bytes, b"CLIP gen-1");
        let handle = handle.unwrap();
        assert_eq!(
            (
                handle.backend.as_str(),
                handle.id.as_str(),
                handle.model.as_str()
            ),
            (KIND, "gen-1", "google/veo-3.1")
        );
        assert_eq!(
            (handle.key_id.as_str(), handle.entry_id.as_str()),
            ("or", "veo")
        );
        let posted = fake.posted.lock().unwrap().clone();
        assert_eq!(posted[0]["prompt"], "a fox runs");
        assert_eq!(posted[0]["duration"], 4);
        assert_eq!(posted[0]["seed"], 7, "seeds stay under 2^31");
        assert!(posted[0].get("frame_images").is_none());
        assert_eq!(fake.keys.lock().unwrap()[0], "Bearer sk-or-key");
        let heard = heard.lock().unwrap().clone();
        assert_eq!(
            heard[0],
            VideoUpdate::Progress(VideoProgress::phase(VideoPhase::Starting))
        );
        assert!(matches!(heard[1], VideoUpdate::Handed(_)));
        assert!(heard.contains(&VideoUpdate::Progress(VideoProgress::phase(
            VideoPhase::Queued
        ))));
        assert!(heard.contains(&VideoUpdate::Progress(VideoProgress {
            step: Some(50),
            total_steps: Some(100),
            ..VideoProgress::phase(VideoPhase::Generating)
        })));
        assert_eq!(
            heard.last(),
            Some(&VideoUpdate::Progress(VideoProgress::phase(
                VideoPhase::Saving
            )))
        );
        assert_eq!(*fake.fetched.lock().unwrap(), ["gen-1"]);
    }

    #[tokio::test]
    async fn a_start_picture_goes_as_a_data_url() {
        let fake = Fake::default();
        *fake.polls.lock().unwrap() = vec![done(0.4)];
        let base = serve(fake.clone()).await;
        let c = caches_at(&base);
        let picture = crate::image_cache::commands::store_generated(
            &c.env.db,
            &c.env.image_dir,
            &png(),
            "image/png".into(),
            4,
            2,
            None,
        )
        .unwrap();
        let req = VideoRequest {
            start_image: Some(CachedFile {
                name: "fox.png".into(),
                hash: picture,
            }),
            ..request()
        };
        let cancel = CancellationToken::new();
        generate(
            &entry("google/veo-3.1", "k"),
            &req,
            run_with(&c.owner, &|_| {}, &cancel, &c.env),
        )
        .await
        .unwrap();
        let posted = fake.posted.lock().unwrap().clone();
        let frame = &posted[0]["frame_images"][0];
        assert_eq!(frame["frame_type"], "first_frame");
        let url = frame["image_url"]["url"].as_str().unwrap();
        let data = url.strip_prefix("data:image/png;base64,").unwrap();
        assert_eq!(
            base64::engine::general_purpose::STANDARD
                .decode(data)
                .unwrap(),
            png()
        );

        // A picture gone from the cache is refused before anything is sent.
        let gone = VideoRequest {
            start_image: Some(CachedFile {
                name: "gone.png".into(),
                hash: "0".repeat(64),
            }),
            ..request()
        };
        let e = generate(
            &entry("google/veo-3.1", "k"),
            &gone,
            run_with(&c.owner, &|_| {}, &cancel, &c.env),
        )
        .await
        .unwrap_err();
        assert_eq!(e.message, "gone.png is no longer in the image cache.");
        assert_eq!(fake.posted.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn a_refusal_keeps_its_kind_and_what_a_model_cant_do_passes_over() {
        let fake = Fake::default();
        let base = serve(fake.clone()).await;
        let c = caches_at(&base);
        let cancel = CancellationToken::new();
        let run = run_with(&c.owner, &|_| {}, &cancel, &c.env);
        let veo = entry("google/veo-3.1", "k");
        for (status, kind) in [
            (400, VideoErrorKind::Rejected),
            (402, VideoErrorKind::Rejected),
            (401, VideoErrorKind::Unconfigured),
            (503, VideoErrorKind::Unreachable),
        ] {
            *fake.refuse.lock().unwrap() = Some((status, json!({ "error": { "message": "no" } })));
            let e = generate(&veo, &request(), run).await.unwrap_err();
            assert_eq!((e.kind, e.status), (kind, Some(status)), "{e}");
        }
        // Reference pictures refused with a 400 may be why: the next model is tried.
        let picture = crate::image_cache::commands::store_generated(
            &c.env.db,
            &c.env.image_dir,
            &png(),
            "image/png".into(),
            4,
            2,
            None,
        )
        .unwrap();
        let with_refs = VideoRequest {
            references: vec![CachedFile {
                name: "hat.png".into(),
                hash: picture,
            }],
            ..request()
        };
        let mut seedance = entry("bytedance/seedance-2-pro", "k");
        seedance.options.insert("maxClipUsd".into(), "0".into());
        *fake.refuse.lock().unwrap() = Some((400, json!({ "error": { "message": "bad" } })));
        let e = generate(&seedance, &with_refs, run).await.unwrap_err();
        assert_eq!(
            e.message,
            "OpenRouter refused the clip: bad (Seedance 2 may not take reference pictures.)"
        );
        assert!(e.pass_over());

        let sent = fake.posted.lock().unwrap().len();
        // What the model can't do, and a clip over the limit, are never sent.
        let e = generate(&veo, &with_refs, run).await.unwrap_err();
        assert_eq!(
            e.message,
            "Veo 3.1 on OpenRouter can't keep the look of reference pictures."
        );
        let long = VideoRequest {
            frames: 8 * 24 + 1,
            ..request()
        };
        let mut cheap = veo.clone();
        cheap.options.insert("maxClipUsd".into(), "1".into());
        let e = generate(&cheap, &long, run).await.unwrap_err();
        assert_eq!(
            e.message,
            "A clip of 8 s from Veo 3.1 would cost about $1.60, over the $1.00 limit per clip in \
             Settings → Video generation."
        );
        assert!(e.pass_over());
        assert_eq!(fake.posted.lock().unwrap().len(), sent);

        // A job that fails is not passed on.
        *fake.polls.lock().unwrap() =
            vec![json!({ "id": "gen-1", "status": "failed", "error": "content policy" })];
        let e = generate(&veo, &request(), run).await.unwrap_err();
        assert_eq!(e.message, "OpenRouter made no clip: content policy.");
        assert!(!e.pass_over());
    }

    #[tokio::test]
    async fn no_key_is_passed_over_before_anything_is_sent() {
        let fake = Fake::default();
        let base = serve(fake.clone()).await;
        let c = caches_at(&base);
        let cancel = CancellationToken::new();
        let e = generate(
            &entry("google/veo-3.1", " "),
            &request(),
            run_with(&c.owner, &|_| {}, &cancel, &c.env),
        )
        .await
        .unwrap_err();
        assert_eq!(
            e.message,
            "No OpenRouter API key is chosen — Settings → Video generation."
        );
        assert!(e.pass_over());
        assert!(fake.posted.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_stop_ends_the_wait_and_says_the_clip_goes_on() {
        let fake = Fake::default();
        *fake.polls.lock().unwrap() = vec![json!({ "id": "gen-1", "status": "in_progress" })];
        let base = serve(fake.clone()).await;
        let c = caches_at(&base);
        let cancel = CancellationToken::new();
        let stop = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(120)).await;
            stop.cancel();
        });
        let handed = Mutex::new(false);
        let on = |u: VideoUpdate| {
            if matches!(u, VideoUpdate::Handed(_)) {
                *handed.lock().unwrap() = true;
            }
        };
        let e = generate(
            &entry("google/veo-3.1", "k"),
            &request(),
            run_with(&c.owner, &on, &cancel, &c.env),
        )
        .await
        .unwrap_err();
        assert_eq!(e.kind, VideoErrorKind::Cancelled);
        assert_eq!(e.message, NOT_CANCELLED);
        assert!(*handed.lock().unwrap());
        assert!(fake.fetched.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_job_is_followed_again_from_its_handle() {
        let fake = Fake::default();
        *fake.polls.lock().unwrap() = vec![done(0.5)];
        *fake.clip_type.lock().unwrap() = "video/webm; codecs=vp9".into();
        let base = serve(fake.clone()).await;
        let c = caches_at(&base);
        let cancel = CancellationToken::new();
        let handle = VideoJobHandle {
            backend: KIND.into(),
            base_url: base.clone(),
            id: "gen-9".into(),
            model: "google/veo-3.1".into(),
            key_id: "or".into(),
            entry_id: "veo".into(),
            ..VideoJobHandle::default()
        };
        let veo = entry("google/veo-3.1", "");
        let run = run_with(&c.owner, &|_| {}, &cancel, &c.env);
        let made = resume(Some(&veo), &handle, "k", &request(), run)
            .await
            .unwrap();
        assert_eq!((made.model.as_str(), made.cost_usd), ("Veo", Some(0.5)));
        assert_eq!(made.mime, WEBM);
        assert_eq!(*fake.fetched.lock().unwrap(), ["gen-9"]);
        // A model since changed is named by the handle.
        let made = resume(None, &handle, "k", &request(), run).await.unwrap();
        assert_eq!(made.model, "google/veo-3.1");
        let e = resume(None, &handle, "", &request(), run)
            .await
            .unwrap_err();
        assert_eq!(e.kind, VideoErrorKind::Unconfigured);
        release(&handle, "k").await;
    }

    #[tokio::test]
    async fn an_mp4_that_cannot_be_converted_is_kept_as_it_came() {
        let fake = Fake::default();
        *fake.polls.lock().unwrap() = vec![done(0.4)];
        *fake.clip_type.lock().unwrap() = MP4.into();
        let base = serve(fake.clone()).await;
        let c = caches_at(&base);
        let cancel = CancellationToken::new();
        let (made, _) = generate(
            &entry("google/veo-3.1", "k"),
            &request(),
            run_with(&c.owner, &|_| {}, &cancel, &c.env),
        )
        .await
        .unwrap();
        // The fake's bytes are no video, so ffmpeg (if any) can't convert them.
        assert_eq!(made.mime, MP4);
        assert_eq!(made.cost_usd, Some(0.4));
    }

    #[tokio::test]
    async fn the_router_runs_an_openrouter_model_here() {
        assert!(super::super::video::runs_here(KIND));
        let fake = Fake::default();
        *fake.polls.lock().unwrap() = vec![done(0.4)];
        let base = serve(fake.clone()).await;
        let c = caches_at(&base);
        let cancel = CancellationToken::new();
        let need = haruspex_core::job_video::VideoNeed {
            text: true,
            end_image: true,
            sound: true,
            ..Default::default()
        };
        let on = [entry("google/veo-3.1", "k")];
        let routed = route(&on, &need, None, &[], &c.env, &cancel).await.unwrap();
        assert_eq!(routed.entry.id, "veo");
        assert!(routed.caps.sound);
        let run = run_with(&c.owner, &|_| {}, &cancel, &c.env);
        let (made, handle) = super::super::job_video::generate_with(&on, None, &request(), run)
            .await
            .unwrap();
        assert_eq!(made.cost_usd, Some(0.4));
        assert_eq!(handle.unwrap().backend, KIND);
    }
}
