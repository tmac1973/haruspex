//! `generate_music` with no window, on a llama-toolchest server, or on an
//! ace-server reached directly (`music_ace.rs`).
//!
//! A song is a job on toolchest's queue (`/v1/music/jobs`): made, polled once
//! a second until it ends, downloaded into the audio cache (toolchest forgets
//! it after a day), then deleted from the server. Stopping the turn deletes
//! the job, which ace-server honours mid-song.
//!
//! The rules, limits and answers are the window tool's
//! (`src/lib/agent/tools/music-gen.ts`, `src/lib/music/toolchest/`). A
//! `style_reference` song (`music_source.rs`) goes with the job as its
//! `ref_audio` part, the window's upload.

use std::time::Duration;

use haruspex_core::inference::CancellationToken;
use haruspex_core::tools::{ToolExecContext, ToolOutput};
use serde_json::{json, Map, Value};

use super::MediaHost;
use super::{
    cache_url, failed, owner_of, prepare_save, save_cached_audio, setting, trimmed, SaveTarget,
    TurnMedia,
};
use crate::comfy::{ComfyCall, ComfyError};
use haruspex_core::db::{AudioCredit, InstanceDb, UserDb};
use haruspex_core::job_media::SongRequest;

/// Settings → Music generation's name for a llama-toolchest server.
pub use super::toolchest_job::TOOLCHEST;
use super::toolchest_job::{Polled, GONE, MODELS_ROUTE};

const MIN_SECONDS: i64 = 5;
/// The longest any model makes; each model's own limit is applied once it
/// is chosen ([`super::music_models::Picked::fit_length`]).
const MAX_SECONDS: i64 = 600;
/// `musicDefaultDurationSec` when Settings has never saved one.
const DEFAULT_SECONDS: i64 = 30;
/// The largest seed every engine takes (acestep.cpp's noise is the tightest).
const MAX_SEED: u64 = u32::MAX as u64;
/// What ACE-Step reads as "no vocals".
pub const INSTRUMENTAL: &str = "[Instrumental]";
/// A song this much shorter than asked for is said to be short.
const SHORT_BY_SECONDS: f64 = 2.0;

/// A song under this share of the length asked for ended early: ACE Music
/// now and then writes a short score, and another seed usually gives the
/// whole length (`MUCH_SHORT_SHARE`).
const MUCH_SHORT_SHARE: f64 = 0.6;
/// How long one call to the server may take.
const CALL_TIMEOUT_MS: u64 = 30_000;
/// How often a job is asked how it is doing.
pub const POLL: Duration = Duration::from_secs(1);

const SECTION: &str = "Settings → Music generation";
const JOBS_ROUTE: &str = "/v1/music/jobs";

fn job_route(id: &str) -> String {
    super::toolchest_job::job_route(JOBS_ROUTE, id)
}

/// The file a song is written as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Mp3,
    Wav,
}

impl Format {
    fn name(self) -> &'static str {
        match self {
            Self::Mp3 => "mp3",
            Self::Wav => "wav",
        }
    }

    /// The file's type, for the cache when the server doesn't say.
    pub fn mime(self) -> &'static str {
        match self {
            Self::Mp3 => "audio/mpeg",
            Self::Wav => "audio/wav",
        }
    }
}

/// What a call asked for, cleaned, with what was changed on the way.
#[derive(Clone, Debug, PartialEq)]
pub struct MusicArgs {
    pub title: String,
    pub caption: String,
    /// `None` for an instrumental.
    pub lyrics: Option<String>,
    pub duration_sec: i64,
    pub bpm: Option<i64>,
    pub key: Option<String>,
    pub language: Option<String>,
    /// The beats in a bar: "2", "3", "4" or "6".
    pub time_signature: Option<String>,
    pub format: Format,
    /// The seed asked for; a random one is drawn when none was.
    pub seed: Option<u64>,
    pub path: String,
    pub overwrite: bool,
    /// The music model the call named; empty for the first that can.
    pub model: String,
    /// The ABC score a cover follows (`score`); `parse_args` leaves it out:
    /// `run` reads it.
    pub score: Option<String>,
    pub notes: Vec<String>,
    /// The song whose sound to borrow (`style_reference`), sent as the
    /// `ref_audio` part. `parse_args` leaves it out: `run` reads it.
    pub reference: Option<super::music_source::Song>,
}

/// A title from the caption: its first five words, each capitalised.
pub fn title_from(text: &str) -> String {
    text.replace(['[', ']', '(', ')'], "")
        .split(|c: char| c.is_whitespace() || c == ',' || c == '.')
        .filter(|word| !word.is_empty())
        .take(5)
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().chain(chars).collect::<String>(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The format a path's extension asks for: `Ok(None)` for no extension,
/// `Err` for one that is neither.
fn format_of_path(path: &str) -> Result<Option<Format>, ()> {
    let lower = path.to_lowercase();
    let Some((_, ext)) = lower.rsplit_once('.') else {
        return Ok(None);
    };
    if ext.is_empty() || !ext.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Ok(None);
    }
    match ext {
        "mp3" => Ok(Some(Format::Mp3)),
        "wav" => Ok(Some(Format::Wav)),
        _ => Err(()),
    }
}

/// The `seed` argument: none, the seed, or what is wrong with it.
fn parse_seed(raw: Option<&Value>) -> Result<Option<u64>, String> {
    let wrong = || format!("seed must be a whole number from 0 to {MAX_SEED}.");
    let seed = match raw {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::String(text)) if text.is_empty() => return Ok(None),
        Some(Value::String(text)) => text.trim().parse::<u64>().map_err(|_| wrong())?,
        Some(Value::Number(n)) => n.as_u64().ok_or_else(wrong)?,
        Some(_) => return Err(wrong()),
    };
    if seed > MAX_SEED {
        return Err(wrong());
    }
    Ok(Some(seed))
}

/// The beats in a bar ACE takes, from "3" or "3/4".
fn meter_of(raw: Option<&Value>) -> Result<Option<String>, String> {
    let text = match raw {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::String(s)) if s.is_empty() => return Ok(None),
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    };
    let beats = text.trim().split('/').next().unwrap_or("");
    if ["2", "3", "4", "6"].contains(&beats) {
        Ok(Some(beats.to_string()))
    } else {
        Err("time_signature must be 2/4, 3/4, 4/4 or 6/8.".into())
    }
}

/// Parse and clamp the arguments, or say what is wrong.
pub fn parse_args(args: &Value, default_sec: i64) -> Result<MusicArgs, String> {
    let caption = trimmed(args.get("caption"));
    if caption.is_empty() {
        return Err("generate_music needs a \"caption\".".into());
    }
    let mut notes = Vec::new();
    let lyrics = trimmed(args.get("lyrics"));
    let instrumental =
        args.get("instrumental").and_then(Value::as_bool) == Some(true) || lyrics.is_empty();

    let asked = args
        .get("duration_seconds")
        .and_then(Value::as_f64)
        .filter(|n| n.is_finite())
        .map_or(default_sec, |n| n.round() as i64);
    let duration_sec = asked.clamp(MIN_SECONDS, MAX_SECONDS);
    if duration_sec != asked {
        notes.push(format!(
            "Length set to {duration_sec} s ({MIN_SECONDS}–{MAX_SECONDS})."
        ));
    }

    let path = trimmed(args.get("path"));
    let asked_format = if args.get("format").and_then(Value::as_str) == Some("wav") {
        Format::Wav
    } else {
        Format::Mp3
    };
    let from_path = if path.is_empty() {
        None
    } else {
        format_of_path(path).map_err(|()| "path must end in .mp3 or .wav.".to_string())?
    };
    let format = match from_path {
        Some(from_path) if from_path != asked_format => {
            notes.push(format!("Saved as {}, as the path says.", from_path.name()));
            from_path
        }
        _ => asked_format,
    };

    let bpm = args
        .get("bpm")
        .and_then(Value::as_f64)
        .map(|n| n.round() as i64)
        .filter(|bpm| (40..=220).contains(bpm));
    let seed = parse_seed(args.get("seed"))?;
    let time_signature = meter_of(args.get("time_signature"))?;
    let optional = |key: &str| Some(trimmed(args.get(key)).to_string()).filter(|s| !s.is_empty());
    let title = trimmed(args.get("title"));
    Ok(MusicArgs {
        title: if title.is_empty() {
            title_from(caption)
        } else {
            title.to_string()
        },
        caption: caption.to_string(),
        lyrics: (!instrumental).then(|| lyrics.to_string()),
        duration_sec,
        bpm,
        key: optional("key"),
        language: optional("language"),
        time_signature,
        format,
        seed,
        path: path.to_string(),
        overwrite: args.get("overwrite").and_then(Value::as_bool) == Some(true),
        model: trimmed(args.get("model")).to_string(),
        score: None,
        notes,
        reference: None,
    })
}

/// The job request. Zero and empty values are left out, so ACE picks its own.
pub fn job_body(args: &MusicArgs, seed: u64, model: &str) -> Value {
    let mut body = Map::new();
    body.insert("model".into(), json!(model));
    body.insert("caption".into(), json!(args.caption));
    body.insert("seed".into(), json!(seed));
    body.insert("output_format".into(), json!(args.format.name()));
    // ACE's model may rewrite the caption first; off, as toolchest has it,
    // because it turned a male vocal into a female one in testing.
    body.insert("rewrite_caption".into(), json!(false));
    body.insert("duration".into(), json!(args.duration_sec));
    if let Some(score) = &args.score {
        body.insert("task_type".into(), json!("cover"));
        body.insert("score".into(), json!(score));
    }
    let lyrics = args.lyrics.as_deref().unwrap_or(INSTRUMENTAL);
    body.insert("lyrics".into(), json!(lyrics));
    if let Some(bpm) = args.bpm {
        body.insert("bpm".into(), json!(bpm));
    }
    if let Some(key) = &args.key {
        body.insert("keyscale".into(), json!(key));
    }
    if let Some(meter) = &args.time_signature {
        body.insert("timesignature".into(), json!(meter));
    }
    if let Some(language) = &args.language {
        body.insert("vocal_language".into(), json!(language));
    }
    Value::Object(body)
}

/// A music job, as toolchest has it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Job {
    pub id: String,
    /// `queued`, `running`, `succeeded`, `failed` or `cancelled`.
    pub status: String,
    /// What a job in flight is doing: `queued`, `starting` (a stopped
    /// instance starting, a minute or more), `composing`, `synthesizing`,
    /// `saving`; empty from a build before phases.
    pub phase: String,
    /// While queued, the jobs ahead of this one.
    pub ahead: u64,
    /// Path of the finished file, relative to the server.
    pub audio_url: Option<String>,
    /// Path of the ABC score its model wrote (ACE Music), relative to the server.
    pub score_url: Option<String>,
    pub bpm: Option<f64>,
    pub duration: Option<f64>,
    pub keyscale: Option<String>,
    pub seed: Option<f64>,
    pub error: Option<String>,
    /// The model's credit (`Ready::credit`), set once the song is made.
    pub credit: Option<AudioCredit>,
    /// The instance that made it, when it retakes songs (ACE Music): the job
    /// then stays on the server for the day toolchest keeps it, and the song
    /// keeps its id (`audio_job`), so the window's retake can start from it.
    pub retake_model: Option<String>,
}

impl Job {
    fn ended(&self) -> bool {
        self.status != "queued" && self.status != "running"
    }
}

/// A job from the server's JSON, or `None` when it has no id.
pub fn read_job(v: &Value) -> Option<Job> {
    let text = |v: Option<&Value>| {
        v.and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    let number = |v: Option<&Value>| v.and_then(Value::as_f64).filter(|n| n.is_finite());
    let id = text(v.get("id"))?;
    let status = text(v.get("status"))
        .filter(|s| ["queued", "running", "succeeded", "failed", "cancelled"].contains(&s.as_str()))
        .unwrap_or_else(|| "queued".to_string());
    let result = v.get("result");
    let field = |key: &str| result.and_then(|r| r.get(key));
    Some(Job {
        id,
        status,
        phase: text(v.get("phase")).unwrap_or_default(),
        ahead: v.get("queue_position").and_then(Value::as_u64).unwrap_or(0),
        audio_url: text(v.get("audio_url")).filter(|path| path.starts_with('/')),
        score_url: text(v.get("score_url")).filter(|path| path.starts_with('/')),
        bpm: number(field("bpm")),
        duration: number(field("duration")),
        keyscale: text(field("keyscale")),
        seed: number(field("seed")),
        error: text(v.get("error")),
        credit: None,
        retake_model: None,
    })
}

/// What a job in flight is doing, for its step's progress line
/// (`describeMusicProgress`).
fn phase_line(job: &Job) -> String {
    if job.status == "queued" || job.phase == "queued" {
        return if job.ahead > 0 {
            format!("Queued ({} ahead)", job.ahead)
        } else {
            "Queued".into()
        };
    }
    match job.phase.as_str() {
        "starting" => "Starting the model",
        "composing" => "Composing",
        "synthesizing" => "Synthesizing",
        "saving" => "Saving",
        _ => "Generating",
    }
    .into()
}

/// The server a song is made on.
#[derive(Clone)]
pub struct Server {
    pub base_url: String,
    pub api_key: String,
}

/// Says whether the API key is set, never what it is.
impl std::fmt::Debug for Server {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Server")
            .field("base_url", &self.base_url)
            .field("api_key", &crate::text_util::redacted(&self.api_key))
            .finish()
    }
}

impl Server {
    /// The server's host, for a sentence.
    pub fn host(&self) -> String {
        url::Url::parse(&self.base_url)
            .ok()
            .and_then(|u| {
                u.host_str().map(|h| match u.port() {
                    Some(port) => format!("{h}:{port}"),
                    None => h.to_string(),
                })
            })
            .unwrap_or_else(|| self.base_url.clone())
    }
}

/// Why a call failed, in the words the window uses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CallError {
    Cancelled,
    /// The server answered no, with this status.
    Refused {
        status: u16,
        message: String,
    },
    Other(String),
}

impl CallError {
    pub fn message(self) -> String {
        match self {
            Self::Cancelled => "Cancelled.".to_string(),
            Self::Refused { message, .. } | Self::Other(message) => message,
        }
    }
}

/// The `error` of a refusal's body: `{"error": {"message", "code"}}`.
pub fn error_body(body: &str) -> (Option<String>, Option<String>) {
    let parsed: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let text = |v: Option<&Value>| {
        v.and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    let error = parsed.get("error");
    (
        text(error.and_then(|e| e.get("message"))),
        text(error.and_then(|e| e.get("code"))),
    )
}

/// A refusal as a sentence the model can pass on.
fn refusal(status: u16, body: &str, path: &str) -> String {
    let (message, code) = error_body(body);
    if status == 401 {
        return "llama-toolchest refused the API key.".into();
    }
    let said = message.unwrap_or_else(|| format!("status {status}"));
    match code.as_deref() {
        Some("queue_full") => "llama-toolchest's queue is full; try again in a minute.".into(),
        Some("backend_unavailable") => format!(
            "llama-toolchest can't run this model yet: {said}. Set it up on the toolchest's Server page, or pick another model."
        ),
        _ => format!("llama-toolchest refused {path}: {said}"),
    }
}

async fn call(
    server: &Server,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> Result<Value, CallError> {
    let sent = crate::toolchest::toolchest_json(server.request(method, path, body)).await;
    sent.map_err(|e| call_error(e, path))
}

impl Server {
    /// One call to this server, with the usual time to answer in.
    pub fn request(&self, method: &str, path: &str, body: Option<Value>) -> ComfyCall {
        ComfyCall {
            base_url: self.base_url.clone(),
            api_key: self.api_key.clone(),
            method: method.to_string(),
            path: path.to_string(),
            body,
            timeout_ms: CALL_TIMEOUT_MS,
            id: None,
        }
    }
}

/// A failed call to `path`, as a [`CallError`].
pub fn call_error(e: ComfyError, path: &str) -> CallError {
    match e {
        ComfyError::Cancelled => CallError::Cancelled,
        ComfyError::Rejected { status, body } => CallError::Refused {
            status,
            message: refusal(status, &body, path),
        },
        other => CallError::Other(other.to_string()),
    }
}

/// The music instance Settings chose, as the server lists it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ready {
    pub id: String,
    /// The tasks it takes, in our order (`known_tasks`).
    pub tasks: Vec<String>,
    /// Whether a song may go with a request (`takesSongs`).
    pub takes_songs: bool,
    /// The longest new song it makes, when it says (`meta.max_duration`).
    pub max_seconds: Option<i64>,
    /// Its covers take an ABC score (`writesScores`).
    pub writes_scores: bool,
    /// The most a request's caption, lyrics and score may come to.
    pub max_request_bytes: Option<u64>,
    /// The credit its licence asks to show where its songs play.
    pub credit: Option<AudioCredit>,
}

/// Why a song can't go with a request to this model (`NO_SONGS`).
pub const NO_SONGS: &str = "The music model in Settings → Music generation only makes new \
songs from a description; it can't take a song to work from.";

/// The instance's id, when its jobs are kept for a retake.
fn retakes(ready: &Ready) -> Option<String> {
    ready
        .tasks
        .iter()
        .any(|t| t == "retake")
        .then(|| ready.id.clone())
}

/// The music instance an entry names, checked against the server.
pub async fn ready_instance(server: &Server, chosen: &str) -> Result<Ready, String> {
    ready(server, chosen).await
}

/// Whether a model takes a song sent with a request (`takesSongs`): what
/// toolchest says (`meta.uploads`), else the guess for a build that doesn't
/// say: ACE Music, the one that lists `retake`, refuses every upload.
fn takes_songs(listed: &[String], said: Option<bool>) -> bool {
    said.unwrap_or_else(|| !listed.iter().any(|t| t == "retake"))
}

/// Whether a model's covers take a score (`writesScores`): what toolchest
/// says (`meta.score`), else the same guess: ACE Music lists `retake`.
fn writes_scores(listed: &[String], said: Option<bool>) -> bool {
    said.unwrap_or_else(|| listed.iter().any(|t| t == "retake"))
}

/// Refuse a score cover `ready` can't take, or one too large for it, before
/// it queues (`checkScore`).
fn check_score(ready: &Ready, body: &Value) -> Result<(), String> {
    if !ready.writes_scores {
        return Err(format!("{} can't follow a score.", ready.id));
    }
    let size: usize = ["caption", "lyrics", "score"]
        .iter()
        .filter_map(|k| body.get(*k).and_then(Value::as_str))
        .map(str::len)
        .sum();
    match ready.max_request_bytes {
        Some(most) if size as u64 > most => Err(format!(
            "The score, lyrics and caption come to {size} bytes; {} takes at most {most}. \
             Shorten the score or the lyrics.",
            ready.id
        )),
        _ => Ok(()),
    }
}

/// A model's `meta.attribution`, kept only with an `https` link.
pub(super) fn credit_of(meta: Option<&Value>) -> Option<AudioCredit> {
    let a = meta?.get("attribution")?;
    let text = a.get("text")?.as_str()?.trim();
    let url = a.get("url")?.as_str()?.trim();
    (!text.is_empty() && url.starts_with("https://")).then(|| AudioCredit {
        text: text.to_string(),
        url: url.to_string(),
    })
}

/// The tasks ACE-Step takes, in this order (`MUSIC_TASKS`).
const MUSIC_TASKS: [&str; 7] = [
    "text2music",
    "cover",
    "repaint",
    "lego",
    "extract",
    "complete",
    "retake",
];

/// The tasks a server listed, in our order; `text2music` alone when it
/// listed none (`knownTasks`).
fn known_tasks(listed: &[String]) -> Vec<String> {
    let tasks: Vec<String> = MUSIC_TASKS
        .iter()
        .filter(|t| listed.iter().any(|l| l == *t))
        .map(|t| t.to_string())
        .collect();
    if tasks.is_empty() {
        vec!["text2music".to_string()]
    } else {
        tasks
    }
}

/// [`ready_instance`]'s id, with the tasks the instance takes.
pub async fn ready_instance_tasks(
    server: &Server,
    chosen: &str,
) -> Result<(String, Vec<String>), String> {
    ready(server, chosen).await.map(|r| (r.id, r.tasks))
}

async fn ready(server: &Server, chosen: &str) -> Result<Ready, String> {
    if server.base_url.is_empty() {
        return Err(format!("No llama-toolchest server is set — {SECTION}."));
    }
    if chosen.is_empty() {
        return Err(format!("No music model is chosen — {SECTION}."));
    }
    let listed = call(server, "GET", MODELS_ROUTE, None)
        .await
        .map_err(CallError::message)?;
    let state = listed
        .get("data")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|m| {
            m.get("owned_by").and_then(Value::as_str) == Some("llama-toolchest")
                && m.pointer("/meta/kind").and_then(Value::as_str) == Some("music")
        })
        .find(|m| m.get("id").and_then(Value::as_str) == Some(chosen))
        .map(|m| {
            let state = m
                .pointer("/meta/state")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or("unknown")
                .to_string();
            (state, ready_of(chosen, m))
        });
    match state {
        None => Err(format!(
            "{chosen} is not on {} any more — {SECTION}.",
            server.host()
        )),
        Some((state, _)) if ["failed", "error", "disabled"].contains(&state.as_str()) => Err(
            format!("{chosen} is {state} — check it in llama-toolchest."),
        ),
        Some((_, ready)) => Ok(ready),
    }
}

/// What a listed music model says it can do. A field an older toolchest
/// doesn't send keeps the guess (tmac1973/llama-toolchest#969).
fn ready_of(chosen: &str, m: &Value) -> Ready {
    let tasks: Vec<String> = m
        .pointer("/meta/tasks")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|t| t.as_str().map(str::to_string))
        .collect();
    Ready {
        id: chosen.to_string(),
        tasks: known_tasks(&tasks),
        takes_songs: takes_songs(&tasks, m.pointer("/meta/uploads").and_then(Value::as_bool)),
        max_seconds: m
            .pointer("/meta/max_duration")
            .and_then(Value::as_f64)
            .filter(|s| *s >= 1.0)
            .map(|s| s as i64),
        writes_scores: writes_scores(&tasks, m.pointer("/meta/score").and_then(Value::as_bool)),
        max_request_bytes: m.pointer("/meta/max_request_bytes").and_then(Value::as_u64),
        credit: credit_of(m.get("meta")),
    }
}

/// Ask the server to drop a job, without waiting on the answer.
fn remove_job(server: &Server, id: &str) {
    super::toolchest_job::remove_job(server, &job_route(id));
}

/// Follow `job` until it ends, asking every `every`. A stopped turn deletes it.
async fn follow_job(
    server: &Server,
    job: Job,
    cancel: &CancellationToken,
    every: Duration,
) -> Result<Job, String> {
    super::toolchest_job::follow(
        job,
        cancel,
        every,
        |job| !job.ended(),
        |job| {
            let path = job_route(&job.id);
            async move {
                match call(server, "GET", &path, None).await {
                    Ok(v) => Polled::Answer(v),
                    Err(CallError::Cancelled) => Polled::Stop("Cancelled.".into()),
                    Err(CallError::Refused { status: 404, .. }) => Polled::Stop(GONE.into()),
                    Err(e) => Polled::Failed(e.message()),
                }
            }
        },
        |job, v| {
            if let Some(next) = read_job(&v) {
                *job = next;
                crate::host_tools::progress::set_phase(&phase_line(job));
            }
            Ok(())
        },
        |job| {
            super::toolchest_job::stop_job(server, &job_route(&job.id));
            "Cancelled.".into()
        },
    )
    .await
}

/// Make the song on `server`: check the instance, queue the job, and follow
/// it to its end. The finished job, with the path of its file, and the model.
pub async fn make_song(
    server: &Server,
    chosen_model: &str,
    args: &MusicArgs,
    seed: u64,
    cancel: &CancellationToken,
    every: Duration,
) -> Result<(Job, String), String> {
    let ready = ready_instance(server, chosen_model).await?;
    if args.reference.is_some() && !ready.takes_songs {
        return Err(format!("{NO_SONGS} Leave out style_reference."));
    }
    let model = ready.id.clone();
    let body = job_body(args, seed, &model);
    if args.score.is_some() {
        check_score(&ready, &body)?;
    }
    let created = match &args.reference {
        Some(reference) => {
            upload_job(server, body, vec![reference.part("ref_audio")], cancel).await?
        }
        None => call(server, "POST", JOBS_ROUTE, Some(body))
            .await
            .map_err(CallError::message)?,
    };
    let created = read_job(&created).ok_or_else(|| "llama-toolchest made no job.".to_string())?;
    let job = follow_job(server, created, cancel, every).await?;
    match job.status.as_str() {
        "cancelled" => Err("Cancelled.".into()),
        "failed" => Err(format!(
            "llama-toolchest: {}",
            job.error.as_deref().unwrap_or("the job failed")
        )),
        _ if job.audio_url.is_none() => Err("llama-toolchest gave no audio.".into()),
        _ => Ok((
            Job {
                credit: ready.credit.clone(),
                retake_model: retakes(&ready),
                ..job
            },
            model,
        )),
    }
}

/// A job's song request (`buildJobBody` with `taskFields`): zero and empty
/// values left out, so ACE picks its own. A repaint takes its length from
/// the source song and the window, so none is sent.
pub fn song_body(req: &SongRequest, model: &str) -> Value {
    let mut body = Map::new();
    body.insert("model".into(), json!(model));
    body.insert("caption".into(), json!(req.caption.trim()));
    body.insert("seed".into(), json!(req.seed));
    body.insert("output_format".into(), json!(req.format));
    body.insert("rewrite_caption".into(), json!(false));
    match &req.repaint {
        Some(repaint) => {
            body.insert("task_type".into(), json!("repaint"));
            body.insert("repainting_start".into(), json!(repaint.start));
            body.insert("repainting_end".into(), json!(repaint.end));
        }
        None => {
            body.insert("duration".into(), json!(req.duration_sec));
        }
    }
    let lyrics = req
        .lyrics
        .as_deref()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .unwrap_or(INSTRUMENTAL);
    body.insert("lyrics".into(), json!(lyrics));
    Value::Object(body)
}

/// Make a job's song on `server` and keep it in the audio cache at
/// `audio_dir`: a plain one, or a repaint of a cached song sent as the
/// `audio` part. Its hash, and the length the server said.
pub async fn make_job_song(
    server: &Server,
    chosen_model: &str,
    req: &SongRequest,
    (db, audio_dir): (&crate::db::UserDb, &std::path::Path),
    cancel: &CancellationToken,
    every: Duration,
) -> Result<(String, Option<f64>), String> {
    let ready = ready_instance(server, chosen_model).await?;
    if req.repaint.is_some() && !ready.takes_songs {
        return Err(NO_SONGS.into());
    }
    let body = song_body(req, &ready.id);
    let created = match &req.repaint {
        Some(repaint) => {
            let bytes = crate::audio_cache::store::read_bytes(db, audio_dir, &repaint.source_hash)
                .map_err(|_| "That song is no longer in the audio cache.".to_string())?;
            let parts = vec![crate::comfy::FilePart {
                field: "audio".into(),
                filename: repaint.source_name.clone(),
                bytes,
            }];
            upload_job(server, body, parts, cancel).await?
        }
        None => crate::toolchest::toolchest_json(server.request("POST", JOBS_ROUTE, Some(body)))
            .await
            .map_err(|e| call_error(e, JOBS_ROUTE).message())?,
    };
    let created = read_job(&created).ok_or_else(|| "llama-toolchest made no job.".to_string())?;
    let job = follow_job(server, created, cancel, every).await?;
    match job.status.as_str() {
        "cancelled" => return Err("Cancelled.".into()),
        "failed" => {
            return Err(format!(
                "llama-toolchest: {}",
                job.error.as_deref().unwrap_or("the job failed")
            ))
        }
        _ => {}
    }
    let file = job
        .audio_url
        .as_deref()
        .ok_or_else(|| "llama-toolchest gave no audio.".to_string())?;
    let mime = if req.format == "wav" {
        "audio/wav"
    } else {
        "audio/mpeg"
    };
    let stored = crate::audio_cache::store::store_url_in(
        db,
        audio_dir,
        &format!("{}{file}", server.base_url.trim_end_matches('/')),
        &server.api_key,
        Some(mime),
        Some(req.title.clone()),
        None,
        None,
    )
    .await?;
    keep_credit(db, &stored.hash, ready.credit.as_ref());
    keep_score_of(db, &stored.hash, server, &job).await;
    let job = Job {
        retake_model: retakes(&ready),
        ..job
    };
    keep_or_remove_job(db, &stored.hash, server, &job);
    Ok((stored.hash, job.duration))
}

/// Queue a job whose songs go with it (`toolchestUpload`): the request as
/// the form's `request` part, each song a file part. Stopping the turn
/// stops the upload.
async fn upload_job(
    server: &Server,
    body: Value,
    parts: Vec<crate::comfy::FilePart>,
    cancel: &CancellationToken,
) -> Result<Value, String> {
    let mut call = server.request("POST", JOBS_ROUTE, Some(body));
    let id = uuid::Uuid::new_v4().to_string();
    call.id = Some(id.clone());
    let send = crate::comfy::upload_json(
        call,
        crate::toolchest::TOOLCHEST,
        parts,
        crate::comfy::FormShape::RequestPart,
    );
    tokio::select! {
        _ = cancel.cancelled() => {
            crate::comfy::comfy_cancel(id);
            Err("Cancelled.".into())
        }
        sent = send => sent.map_err(|e| call_error(e, JOBS_ROUTE).message()),
    }
}

/// "llama-toolchest at compute2:3000", or just the name when the host says it.
pub fn served_by(server: &Server) -> String {
    let host = server.host();
    if server.base_url.is_empty() || host.to_lowercase().contains(TOOLCHEST) {
        TOOLCHEST.to_string()
    } else {
        format!("{TOOLCHEST} at {host}")
    }
}

/// What a finished song's answer says about it.
#[derive(Clone, Debug, PartialEq)]
pub struct Song {
    pub seconds: f64,
    pub bpm: Option<f64>,
    pub key: Option<String>,
    pub seed: u64,
    pub served_by: String,
    pub url: String,
}

/// A number as the page prints it: `120`, not `120.0`.
fn plain(n: f64) -> String {
    if n.fract() == 0.0 {
        format!("{n:.0}")
    } else {
        n.to_string()
    }
}

/// The answer for a finished song: what was made, the player line to place,
/// how saving went, and what was changed on the way.
pub fn answer(song: &Song, title: &str, saved: Option<&str>, notes: &[String]) -> String {
    let mut facts = vec![format!("{} s", song.seconds.round())];
    facts.extend(
        song.bpm
            .filter(|bpm| *bpm != 0.0)
            .map(|bpm| format!("{} bpm", plain(bpm))),
    );
    facts.extend(song.key.clone());
    facts.push(format!("seed {}", song.seed));
    if !song.served_by.is_empty() {
        facts.push(format!("backend: {}", song.served_by));
    }
    let mut lines = vec![
        format!("Made \"{title}\" ({}).", facts.join(", ")),
        format!("Put ![{title}]({}) in your answer.", song.url),
        saved
            .unwrap_or("It is only in the chat: no file was saved.")
            .to_string(),
    ];
    lines.extend(notes.iter().cloned());
    lines.join(" ")
}

/// A note when the song came out shorter than asked (`shortNote`), with
/// another seed to try when it is far shorter.
fn short_note(seconds: f64, asked: i64) -> Option<String> {
    let asked_f = asked as f64;
    if asked_f - seconds <= SHORT_BY_SECONDS {
        return None;
    }
    let far = seconds < asked_f * MUCH_SHORT_SHARE;
    let seconds = seconds.round();
    Some(if far {
        format!(
            "It came out {seconds} s long, far shorter than the {asked} s asked for: the model \
             ended the song early. Tell the user, and offer to make it again with another seed."
        )
    } else {
        format!(
            "It came out {seconds} s long, shorter than the {asked} s asked for: tell the user."
        )
    })
}

/// A seed for a song that asked for none.
fn random_seed() -> u64 {
    u64::from(uuid::Uuid::new_v4().as_u128() as u32 >> 1)
}

/// Download a finished job's file into the audio cache in `dir`, for the chat
/// or Code session `owner`, then drop the job from the server, unless a
/// retake can start from it (`keep_or_remove_job`).
async fn keep_song(
    db: &crate::db::UserDb,
    dir: &std::path::Path,
    server: &Server,
    job: &Job,
    args: &MusicArgs,
    (conversation_id, code_session_id): (Option<String>, Option<String>),
) -> Result<crate::audio_cache::store::StoredAudio, String> {
    let file = job.audio_url.as_deref().unwrap_or_default();
    let stored = crate::audio_cache::store::store_url_in(
        db,
        dir,
        &format!("{}{file}", server.base_url.trim_end_matches('/')),
        &server.api_key,
        Some(args.format.mime()),
        Some(args.title.clone()),
        conversation_id.as_deref(),
        code_session_id.as_deref(),
    )
    .await?;
    keep_credit(db, &stored.hash, job.credit.as_ref());
    keep_score_of(db, &stored.hash, server, job).await;
    keep_or_remove_job(db, &stored.hash, server, job);
    Ok(stored)
}

/// Leave a job a retake can start from on the server, and keep its id with
/// the song; delete any other, now that the song is in the audio cache.
fn keep_or_remove_job(db: &crate::db::UserDb, hash: &str, server: &Server, job: &Job) {
    match &job.retake_model {
        Some(model) => {
            let base = server.base_url.trim_end_matches('/');
            if let Err(e) = db.set_audio_job(hash, base, model, &job.id) {
                log::warn!("{e}");
            }
        }
        None => remove_job(server, &job.id),
    }
}

/// Keep the score a job's model wrote with its song, for a later cover.
async fn keep_score_of(db: &crate::db::UserDb, hash: &str, server: &Server, job: &Job) {
    if let Some(path) = &job.score_url {
        let url = format!("{}{path}", server.base_url.trim_end_matches('/'));
        crate::audio_cache::store::keep_score(db, hash, &url, &server.api_key).await;
    }
}

/// Keep a song's credit with it. A song kept without one still plays.
pub(super) fn keep_credit(db: &crate::db::UserDb, hash: &str, credit: Option<&AudioCredit>) {
    if let Some(credit) = credit {
        if let Err(e) = db.set_audio_credit(hash, credit) {
            log::warn!("{e}");
        }
    }
}

/// Settings → Music generation's "Make a test clip", for a browser on Remote
/// control: ten seconds on the saved server, kept in the audio cache linked to
/// nothing, so it goes after an hour. Its hash. It is kept in `user`'s cache
/// (whoever pressed Test).
pub async fn test_clip(
    host: &MediaHost,
    (db, user): (&InstanceDb, &UserDb),
) -> Result<String, String> {
    let place = super::music_models::pick(db, super::music_models::Need::new_song(false), None)
        .await?
        .place;
    let args = parse_args(
        &json!({
            "title": "Test clip",
            "caption": "short upbeat chiptune loop",
            "instrumental": true,
            "duration_seconds": 10,
            "format": "mp3"
        }),
        DEFAULT_SECONDS,
    )?;
    let run = super::test_runs::TestRun::start(super::test_runs::MUSIC);
    let cancel = run.token();
    let (server, chosen) = match place {
        super::music_models::Place::Toolchest { server, model } => (server, model),
        super::music_models::Place::Ace(ace) => {
            let made =
                super::music_ace::make_song(&ace, &args, random_seed(), cancel, POLL).await?;
            let dir = host.audio_dir()?;
            let mime = args.format.mime();
            let stored = super::music_ace::keep(
                user,
                &dir,
                &ace,
                &made.id,
                (mime, &args.title),
                (None, None),
            )
            .await?;
            return Ok(stored.hash);
        }
    };
    let (job, _model) = make_song(&server, &chosen, &args, random_seed(), cancel, POLL).await?;
    let dir = host.audio_dir()?;
    let stored = keep_song(user, &dir, &server, &job, &args, (None, None)).await?;
    Ok(stored.hash)
}

/// Make `parsed` a cover of the score `args.score` names, or say why not.
/// A song's score brings its length, unless the call gave one.
async fn with_score(
    media: &TurnMedia,
    parsed: &mut MusicArgs,
    args: &Value,
    ctx: &ToolExecContext,
) -> Result<(), String> {
    if !trimmed(args.get("style_reference")).is_empty() {
        return Err("Give score or style_reference, not both.".into());
    }
    let dir = media.host.audio_dir()?;
    let raw = trimmed(args.get("score"));
    let score = super::music_source::resolve_score(raw, ctx, &media.db, &dir).await?;
    let asked = args
        .get("duration_seconds")
        .and_then(Value::as_f64)
        .is_some();
    if let (Some(seconds), false) = (score.seconds, asked) {
        parsed.duration_sec = (seconds.round() as i64).clamp(MIN_SECONDS, MAX_SECONDS);
    }
    parsed.score = Some(score.text);
    Ok(())
}

/// `generate_music`.
pub async fn run(media: &TurnMedia, args: &Value, ctx: &ToolExecContext) -> ToolOutput {
    let default_sec = setting(&media.db, "musicDefaultDurationSec")
        .as_ref()
        .and_then(Value::as_i64)
        .unwrap_or(DEFAULT_SECONDS);
    let mut parsed = match parse_args(args, default_sec) {
        Ok(parsed) => parsed,
        Err(e) => return failed(e),
    };
    let score = trimmed(args.get("score"));
    if !score.is_empty() {
        if let Err(e) = with_score(media, &mut parsed, args, ctx).await {
            return failed(e);
        }
    }
    let reference = trimmed(args.get("style_reference"));
    if !reference.is_empty() {
        let read = match media.host.audio_dir() {
            Ok(dir) => {
                let what = "style_reference";
                super::music_source::resolve_song(reference, what, ctx, &media.db, &dir).await
            }
            Err(e) => Err(e),
        };
        match read {
            Ok(song) => parsed.reference = Some(song),
            Err(e) => return failed(e),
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

    let owner = owner_of(ctx);
    if super::background::asked(args) {
        let place = super::background::place(&media.host, (owner.0.as_deref(), owner.1.as_deref()));
        if let Some((key, tasks)) = place {
            return start_task(media, parsed, target, owner, (key, tasks));
        }
    }
    let making = make(media, &parsed, owner, &ctx.cancel);
    let made = match crate::host_tools::progress::ticking("Generating", making).await {
        Ok(made) => made,
        Err(e) => return failed(format!("Could not make it: {e}")),
    };
    let saved = match &target {
        Some(target) => Some(save_cached_audio(media, target, &made.hash).await),
        None => None,
    };
    ToolOutput::ok(answer(
        &made.song,
        &parsed.title,
        saved.as_deref(),
        &made.notes,
    ))
}

/// A song made and kept in the audio cache.
struct MadeSong {
    song: Song,
    hash: String,
    mime: String,
    model: String,
    notes: Vec<String>,
}

impl MadeSong {
    /// The window's `MusicTaskResult`, which its notice and card read.
    fn result(&self, title: &str, saved: Option<&str>) -> Value {
        let mut out = json!({
            "hash": self.hash,
            "mime": self.mime,
            "title": title,
            "durationSec": self.song.seconds,
            "seed": self.song.seed,
            "model": self.model,
            "notes": self.notes,
            "saved": saved,
        });
        if !self.song.served_by.is_empty() {
            out["servedBy"] = json!(self.song.served_by);
        }
        if let Some(bpm) = self.song.bpm.filter(|bpm| *bpm != 0.0) {
            out["bpm"] = json!(bpm);
        }
        if let Some(key) = self.song.key.as_ref().filter(|k| !k.is_empty()) {
            out["key"] = json!(key);
        }
        out
    }
}

/// The song on the first music model in Settings → Music generation that
/// can make it (or the one the call named), kept in the audio cache for its
/// chat or session, with its length measured where it can be.
async fn make(
    media: &TurnMedia,
    parsed: &MusicArgs,
    owner: (Option<String>, Option<String>),
    cancel: &CancellationToken,
) -> Result<MadeSong, String> {
    use super::music_models::{pick, Need, Place};
    let mut need = Need::new_song(parsed.reference.is_some()).lasting(parsed.duration_sec);
    if parsed.score.is_some() {
        need = need.following_score();
    }
    let named = Some(parsed.model.as_str()).filter(|m| !m.is_empty());
    let picked = pick(&media.db, need, named).await?;
    // As long as the chosen model makes, with a note when that is shorter.
    let mut fitted = parsed.clone();
    if let Some(note) = picked.fit_length(&mut fitted.duration_sec) {
        fitted.notes.push(note);
    }
    let parsed = &fitted;
    let (server, chosen) = match picked.place {
        Place::Ace(ace) => return make_on_ace(media, &ace, parsed, owner, cancel).await,
        Place::Toolchest { server, model } => (server, model),
    };
    let seed = parsed.seed.unwrap_or_else(random_seed);
    let (job, model) = make_song(&server, &chosen, parsed, seed, cancel, POLL).await?;

    // Kept here, because toolchest forgets a song after a day.
    let dir = media.host.audio_dir()?;
    let stored = keep_song(&media.user, &dir, &server, &job, parsed, owner).await?;

    // The server reports the song's real length (`planned_duration` is what
    // was asked; a build before it reported the plan). A WAV says how long
    // it is.
    let mut notes = parsed.notes.clone();
    let mut seconds = job.duration.unwrap_or(parsed.duration_sec as f64);
    if parsed.format == Format::Wav {
        let measured = crate::audio_cache::store::read_bytes(&media.user, &dir, &stored.hash)
            .ok()
            .map(|wav| crate::speech_server::wav_seconds(&wav))
            .filter(|seconds| *seconds > 0.0);
        if let Some(measured) = measured {
            seconds = measured;
        }
    }
    notes.extend(short_note(seconds, parsed.duration_sec));
    Ok(MadeSong {
        song: Song {
            seconds,
            bpm: job.bpm,
            key: job.keyscale.clone(),
            seed: job.seed.map_or(seed, |s| s as u64),
            served_by: served_by(&server),
            url: cache_url("haruspex-audio", &stored.hash),
        },
        hash: stored.hash,
        mime: stored.mime,
        model,
        notes,
    })
}

/// [`make`] on an ace-server.
async fn make_on_ace(
    media: &TurnMedia,
    server: &super::music_ace::AceServer,
    parsed: &MusicArgs,
    owner: (Option<String>, Option<String>),
    cancel: &CancellationToken,
) -> Result<MadeSong, String> {
    use super::music_ace::{keep, make_song, song_of};
    let seed = parsed.seed.unwrap_or_else(random_seed);
    let rendered = make_song(server, parsed, seed, cancel, POLL).await?;
    let dir = media.host.audio_dir()?;
    let stored = keep(
        &media.user,
        &dir,
        server,
        &rendered.id,
        (parsed.format.mime(), &parsed.title),
        (owner.0.as_deref(), owner.1.as_deref()),
    )
    .await?;
    let mut notes = parsed.notes.clone();
    let mut song = song_of(
        &rendered,
        server,
        (parsed.duration_sec, seed),
        cache_url("haruspex-audio", &stored.hash),
    );
    if parsed.format == Format::Wav {
        let measured = crate::audio_cache::store::read_bytes(&media.user, &dir, &stored.hash)
            .ok()
            .map(|wav| crate::speech_server::wav_seconds(&wav))
            .filter(|seconds| *seconds > 0.0);
        if let Some(measured) = measured {
            song.seconds = measured;
            notes.extend(short_note(measured, parsed.duration_sec));
        }
    }
    Ok(MadeSong {
        song,
        hash: stored.hash,
        mime: stored.mime,
        model: rendered.model,
        notes,
    })
}

/// What a background song's start answers (`startMusicTask`).
pub fn started_text(task_id: &str) -> String {
    format!(
        "Started in the background (task {task_id}). You'll get a notification turn here when it \
         finishes, with the player line to place — do NOT poll for it; continue with other work \
         or wrap up."
    )
}

/// Record a `music` task and make the song in the background
/// (`startMusicTask`); the start's answer, with the task's card.
fn start_task(
    media: &TurnMedia,
    parsed: MusicArgs,
    target: Option<SaveTarget>,
    owner: (Option<String>, Option<String>),
    (key, tasks): (String, crate::tasks::BackgroundTasks),
) -> ToolOutput {
    let spec = json!({
        "request": {
            "title": parsed.title,
            "caption": parsed.caption,
            "lyrics": parsed.lyrics,
            "durationSec": parsed.duration_sec,
            "seed": parsed.seed,
            "task": parsed.score.as_ref().map(|_| "cover"),
            "score": parsed.score,
        },
        "notes": parsed.notes,
        "save": target.as_ref().map(|t| json!({ "path": t.path })),
        "conversationId": owner.0,
        "codeSessionId": owner.1,
    });
    let label = format!("Making {}", parsed.title);
    let media = media.clone();
    let task = super::background::start(
        &tasks,
        crate::tasks::TaskKind::Music,
        &key,
        &label,
        spec,
        move |run| async move {
            let made = make(&media, &parsed, owner, &run.cancel).await?;
            let saved = match &target {
                Some(target) => Some(save_cached_audio(&media, target, &made.hash).await),
                None => None,
            };
            Ok::<_, String>(made.result(&parsed.title, saved.as_deref()))
        },
    );
    super::background::started_output(&task, started_text(&task.id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::extract::{Path, State};
    use axum::http::{HeaderMap, StatusCode};
    use axum::routing::{get, post};
    use axum::Json;
    use std::sync::{Arc, Mutex};

    const FAST: Duration = Duration::from_millis(5);

    #[test]
    fn server_debug_says_whether_the_key_is_set_never_what_it_is() {
        let server = Server {
            base_url: "http://compute2:8080".into(),
            api_key: "tc-music-secret".into(),
        };
        let dbg = format!("{server:?}");
        assert!(!dbg.contains("tc-music-secret"), "{dbg}");
        assert!(dbg.contains("<redacted>"), "{dbg}");
        assert!(dbg.contains("compute2"), "{dbg}");
    }

    fn args(extra: Value) -> MusicArgs {
        let mut call = json!({ "caption": "warm lo-fi, slow tempo" });
        for (k, v) in extra.as_object().unwrap() {
            call[k] = v.clone();
        }
        parse_args(&call, 30).unwrap()
    }

    #[test]
    fn a_score_cover_is_sent_as_a_cover_and_refused_where_it_cannot_go() {
        let mut cover = args(json!({ "lyrics": "[verse]\nhi" }));
        cover.score = Some("X:1\nK:C\nCDEF|".into());
        let body = job_body(&cover, 7, "acemusic");
        assert_eq!(body["task_type"], "cover");
        assert_eq!(body["score"], "X:1\nK:C\nCDEF|");
        assert_eq!(body["duration"], cover.duration_sec);
        assert!(job_body(&args(json!({})), 7, "x")
            .get("task_type")
            .is_none());

        let ace_music = |most| Ready {
            id: "acemusic".into(),
            writes_scores: true,
            max_request_bytes: most,
            ..Ready::default()
        };
        assert_eq!(check_score(&ace_music(Some(64_000)), &body), Ok(()));
        assert!(check_score(&ace_music(Some(10)), &body)
            .unwrap_err()
            .starts_with("The score, lyrics and caption come to"));
        let turbo = Ready {
            id: "turbo".into(),
            ..Ready::default()
        };
        assert_eq!(
            check_score(&turbo, &body).unwrap_err(),
            "turbo can't follow a score."
        );
        let job = read_job(
            &json!({ "id": "j", "status": "succeeded", "score_url": "/v1/music/jobs/j/score" }),
        )
        .unwrap();
        assert_eq!(job.score_url.as_deref(), Some("/v1/music/jobs/j/score"));
    }

    #[test]
    fn what_toolchest_says_a_model_takes_is_read_and_a_build_that_says_nothing_is_guessed() {
        // As compute2 lists ACE Music since llama-toolchest#969.
        let said = json!({ "id": "acemusic", "meta": {
            "tasks": ["text2music", "cover", "retake"], "uploads": false, "score": true,
            "max_duration": 600, "max_request_bytes": 64000
        } });
        let r = ready_of("acemusic", &said);
        assert_eq!(r.tasks, ["text2music", "cover", "retake"]);
        assert!(!r.takes_songs);
        assert!(r.writes_scores);
        assert_eq!(r.max_request_bytes, Some(64_000));
        assert_eq!(r.max_seconds, Some(600));
        let old = json!({ "id": "acestep", "meta": { "tasks": ["text2music", "repaint"] } });
        let r = ready_of("acestep", &old);
        assert!(r.takes_songs);
        assert!(!r.writes_scores);
        assert_eq!(r.max_seconds, None);
    }

    #[test]
    fn ace_music_takes_no_songs_and_asks_for_its_credit() {
        let listed = |tasks: &[&str]| tasks.iter().map(|t| t.to_string()).collect::<Vec<_>>();
        assert!(!takes_songs(
            &listed(&["text2music", "cover", "retake"]),
            None
        ));
        assert!(takes_songs(
            &listed(&["text2music", "cover", "repaint"]),
            None
        ));
        assert!(takes_songs(&[], None));
        // What toolchest says wins over the guess.
        assert!(takes_songs(&listed(&["retake"]), Some(true)));
        assert!(!takes_songs(&listed(&["repaint"]), Some(false)));
        let meta = json!({ "attribution": { "text": "ACE Music", "url": "https://acemusic.ai" } });
        assert_eq!(
            credit_of(Some(&meta)),
            Some(AudioCredit {
                text: "ACE Music".into(),
                url: "https://acemusic.ai".into()
            })
        );
        let bad = json!({ "attribution": { "text": "ACE Music", "url": "http://acemusic.ai" } });
        assert_eq!(credit_of(Some(&bad)), None);
        assert_eq!(credit_of(Some(&json!({}))), None);
    }

    #[test]
    fn a_background_song_answers_and_ends_as_the_windows() {
        assert_eq!(
            started_text("music-1"),
            "Started in the background (task music-1). You'll get a notification turn here when \
             it finishes, with the player line to place — do NOT poll for it; continue with other \
             work or wrap up."
        );
        let made = MadeSong {
            song: Song {
                seconds: 30.0,
                bpm: Some(92.0),
                key: Some("C major".into()),
                seed: 7,
                served_by: "llama-toolchest at compute2".into(),
                url: "haruspex-audio://localhost/h".into(),
            },
            hash: "h".into(),
            mime: "audio/mpeg".into(),
            model: "ace-step-xl".into(),
            notes: vec![],
        };
        assert_eq!(
            made.result("Lo-fi", None),
            json!({
                "hash": "h", "mime": "audio/mpeg", "title": "Lo-fi", "durationSec": 30.0,
                "seed": 7, "model": "ace-step-xl", "notes": [], "saved": null,
                "servedBy": "llama-toolchest at compute2", "bpm": 92.0, "key": "C major"
            })
        );
        // No tempo or key said: neither is in it.
        let plain = MadeSong {
            song: Song {
                bpm: Some(0.0),
                key: None,
                ..made.song.clone()
            },
            ..made
        };
        let r = plain.result("Lo-fi", Some("Wrote lofi.mp3."));
        assert!(r.get("bpm").is_none() && r.get("key").is_none());
        assert_eq!(r["saved"], "Wrote lofi.mp3.");
    }

    #[test]
    fn a_caption_alone_is_a_thirty_second_instrumental_mp3() {
        let parsed = args(json!({}));
        assert_eq!(parsed.title, "Warm Lo-fi Slow Tempo");
        assert_eq!(parsed.lyrics, None);
        assert_eq!(parsed.duration_sec, 30);
        assert_eq!(parsed.format, Format::Mp3);
        assert_eq!(parsed.seed, None);
        assert!(parsed.notes.is_empty());
        assert_eq!(
            parse_args(&json!({}), 30).unwrap_err(),
            "generate_music needs a \"caption\"."
        );
    }

    #[test]
    fn a_length_outside_its_range_is_moved_with_a_note() {
        let long = args(json!({ "duration_seconds": 900 }));
        assert_eq!(long.duration_sec, 600);
        assert_eq!(long.notes, ["Length set to 600 s (5–600)."]);
        let short = args(json!({ "duration_seconds": 1.4 }));
        assert_eq!(short.duration_sec, 5);
        // The default is the one from Settings.
        let call = json!({ "caption": "x" });
        assert_eq!(parse_args(&call, 90).unwrap().duration_sec, 90);
    }

    #[test]
    fn the_paths_extension_decides_the_format() {
        let wav = args(json!({ "path": "songs/Theme.WAV" }));
        assert_eq!(wav.format, Format::Wav);
        assert_eq!(wav.notes, ["Saved as wav, as the path says."]);
        assert_eq!(
            args(json!({ "path": "theme.mp3" })).notes,
            Vec::<String>::new()
        );
        // A path with no extension keeps the format asked for.
        assert_eq!(
            args(json!({ "path": "theme", "format": "wav" })).format,
            Format::Wav
        );
        let call = json!({ "caption": "x", "path": "theme.flac" });
        assert_eq!(
            parse_args(&call, 30).unwrap_err(),
            "path must end in .mp3 or .wav."
        );
    }

    #[test]
    fn lyrics_make_a_song_unless_it_is_asked_to_be_instrumental() {
        assert_eq!(
            args(json!({ "lyrics": " [verse] hello " }))
                .lyrics
                .as_deref(),
            Some("[verse] hello")
        );
        assert_eq!(
            args(json!({ "lyrics": "[verse] hello", "instrumental": true })).lyrics,
            None
        );
    }

    #[test]
    fn tempo_seed_and_meter_are_checked() {
        assert_eq!(args(json!({ "bpm": 119.6 })).bpm, Some(120));
        // Out of range is left for ACE to choose.
        assert_eq!(args(json!({ "bpm": 500 })).bpm, None);
        assert_eq!(args(json!({ "seed": "42" })).seed, Some(42));
        assert_eq!(
            args(json!({ "time_signature": "6/8" }))
                .time_signature
                .as_deref(),
            Some("6")
        );
        let wrong = |extra: Value| {
            let mut call = json!({ "caption": "x" });
            for (k, v) in extra.as_object().unwrap() {
                call[k] = v.clone();
            }
            parse_args(&call, 30).unwrap_err()
        };
        assert_eq!(
            wrong(json!({ "seed": -1 })),
            "seed must be a whole number from 0 to 4294967295."
        );
        assert_eq!(
            wrong(json!({ "seed": 1.5 })),
            "seed must be a whole number from 0 to 4294967295."
        );
        assert_eq!(
            wrong(json!({ "time_signature": "5/4" })),
            "time_signature must be 2/4, 3/4, 4/4 or 6/8."
        );
        // A reference is read by `run`, not here.
        assert_eq!(
            args(json!({ "style_reference": "attached" })).reference,
            None
        );
    }

    #[test]
    fn the_job_body_leaves_out_what_ace_should_choose() {
        let plain = job_body(&args(json!({})), 7, "ace-step");
        assert_eq!(
            plain,
            json!({
                "model": "ace-step",
                "caption": "warm lo-fi, slow tempo",
                "seed": 7,
                "output_format": "mp3",
                "rewrite_caption": false,
                "duration": 30,
                "lyrics": "[Instrumental]"
            })
        );
        let full = job_body(
            &args(json!({
                "lyrics": "[verse] la", "bpm": 90, "key": "C major",
                "time_signature": "3/4", "language": "en", "format": "wav"
            })),
            7,
            "ace-step",
        );
        assert_eq!(full["lyrics"], "[verse] la");
        assert_eq!(full["bpm"], 90);
        assert_eq!(full["keyscale"], "C major");
        assert_eq!(full["timesignature"], "3");
        assert_eq!(full["vocal_language"], "en");
        assert_eq!(full["output_format"], "wav");
    }

    #[test]
    fn a_job_is_read_as_toolchest_writes_it() {
        assert_eq!(read_job(&json!({ "status": "running" })), None);
        let job = read_job(&json!({
            "id": "j1", "status": "succeeded", "audio_url": "/v1/music/jobs/j1/audio",
            "result": { "bpm": 96, "duration": 30.0, "keyscale": "A minor", "seed": 7 }
        }))
        .unwrap();
        assert!(job.ended());
        assert_eq!(job.audio_url.as_deref(), Some("/v1/music/jobs/j1/audio"));
        assert_eq!((job.bpm, job.seed), (Some(96.0), Some(7.0)));
        // A status it does not know is a job still waiting, and a URL that is
        // not a path on the server is no file.
        let odd = read_job(&json!({ "id": "j2", "status": "warming", "audio_url": "http://x/y" }))
            .unwrap();
        assert_eq!(odd.status, "queued");
        assert_eq!(odd.audio_url, None);
    }

    #[test]
    fn the_answer_reads_as_the_windows_does() {
        let song = Song {
            seconds: 29.6,
            bpm: Some(96.0),
            key: Some("A minor".into()),
            seed: 7,
            served_by: "llama-toolchest at compute2:3000".into(),
            url: "haruspex-audio://localhost/x".into(),
        };
        assert_eq!(
            answer(&song, "Theme", None, &["Length set to 240 s (5–240).".to_string()]),
            "Made \"Theme\" (30 s, 96 bpm, A minor, seed 7, backend: llama-toolchest at compute2:3000). \
             Put ![Theme](haruspex-audio://localhost/x) in your answer. \
             It is only in the chat: no file was saved. Length set to 240 s (5–240)."
        );
        let bare = Song {
            bpm: None,
            key: None,
            served_by: String::new(),
            ..song
        };
        assert_eq!(
            answer(&bare, "Theme", Some("Wrote theme.mp3."), &[]),
            "Made \"Theme\" (30 s, seed 7). Put ![Theme](haruspex-audio://localhost/x) in your \
             answer. Wrote theme.mp3."
        );
    }

    #[test]
    fn a_short_song_is_said_to_be_short() {
        assert_eq!(
            short_note(20.2, 30).as_deref(),
            Some("It came out 20 s long, shorter than the 30 s asked for: tell the user.")
        );
        assert_eq!(short_note(28.5, 30), None);
        // ACE Music's 29-second song for 240 s asked: another seed is the fix.
        let far = short_note(29.0, 240).unwrap();
        assert!(
            far.starts_with("It came out 29 s long, far shorter than the 240 s"),
            "{far}"
        );
        assert!(far.contains("another seed"), "{far}");
        assert!(!short_note(150.0, 240).unwrap().contains("seed"));
    }

    #[test]
    fn a_jobs_phase_is_its_progress_line() {
        let job = |v: Value| read_job(&v).unwrap();
        let queued =
            json!({ "id": "j", "status": "queued", "phase": "queued", "queue_position": 2 });
        assert_eq!(phase_line(&job(queued)), "Queued (2 ahead)");
        assert_eq!(
            phase_line(&job(json!({ "id": "j", "status": "queued" }))),
            "Queued"
        );
        // A stopped instance starting is not yet making the song.
        let starting = json!({ "id": "j", "status": "running", "phase": "starting" });
        assert_eq!(phase_line(&job(starting)), "Starting the model");
        let synth = json!({ "id": "j", "status": "running", "phase": "synthesizing" });
        assert_eq!(phase_line(&job(synth)), "Synthesizing");
        // A build from before phases says only running.
        assert_eq!(
            phase_line(&job(json!({ "id": "j", "status": "running" }))),
            "Generating"
        );
    }

    #[test]
    fn a_refusal_is_a_sentence() {
        assert_eq!(
            refusal(401, "", "/v1/music/jobs"),
            "llama-toolchest refused the API key."
        );
        assert_eq!(
            refusal(
                429,
                r#"{"error":{"message":"busy","code":"queue_full"}}"#,
                "/v1/music/jobs"
            ),
            "llama-toolchest's queue is full; try again in a minute."
        );
        assert_eq!(
            refusal(503, r#"{"error":{"message":"no VRAM reserved","code":"backend_unavailable"}}"#, "/x"),
            "llama-toolchest can't run this model yet: no VRAM reserved. Set it up on the toolchest's Server page, or pick another model."
        );
        assert_eq!(
            refusal(
                400,
                r#"{"error":{"message":"caption too long"}}"#,
                "/v1/music/jobs"
            ),
            "llama-toolchest refused /v1/music/jobs: caption too long"
        );
        assert_eq!(
            refusal(500, "<html>", "/v1/music/jobs"),
            "llama-toolchest refused /v1/music/jobs: status 500"
        );
    }

    #[test]
    fn the_backend_is_named_with_its_host() {
        let at = |base_url: &str| {
            served_by(&Server {
                base_url: base_url.into(),
                api_key: String::new(),
            })
        };
        assert_eq!(
            at("http://compute2:3000"),
            "llama-toolchest at compute2:3000"
        );
        assert_eq!(at("https://llama-toolchest.lan"), "llama-toolchest");
    }

    /// A toolchest that lists one music instance and runs one job.
    #[derive(Clone, Default)]
    struct Fake {
        /// The instance's `meta.state`.
        state: Arc<Mutex<String>>,
        /// The body of each job posted.
        posted: Arc<Mutex<Vec<Value>>>,
        /// What each poll answers, in turn; the last one repeats.
        polls: Arc<Mutex<Vec<(StatusCode, Value)>>>,
        asked: Arc<Mutex<usize>>,
        deleted: Arc<Mutex<Vec<String>>>,
        /// What `POST /v1/music/jobs` answers.
        created: Arc<Mutex<Option<(StatusCode, Value)>>>,
        /// The `Authorization` header of each call.
        keys: Arc<Mutex<Vec<String>>>,
        /// The instance's `meta.tasks`.
        tasks: Arc<Mutex<Vec<String>>>,
    }

    fn note_key(fake: &Fake, headers: &HeaderMap) {
        let key = headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        fake.keys.lock().unwrap().push(key);
    }

    async fn serve(fake: Fake) -> Server {
        *fake.state.lock().unwrap() = "running".into();
        let app = axum::Router::new()
            .route(
                "/v1/models",
                get(|State(fake): State<Fake>, headers: HeaderMap| async move {
                    note_key(&fake, &headers);
                    let state = fake.state.lock().unwrap().clone();
                    let tasks = fake.tasks.lock().unwrap().clone();
                    Json(json!({ "data": [
                        { "id": "sd-xl", "owned_by": "llama-toolchest", "meta": { "kind": "image", "state": "running" } },
                        { "id": "ace-step", "owned_by": "llama-toolchest", "meta": { "kind": "music", "state": state, "tasks": tasks } }
                    ] }))
                }),
            )
            .route(
                "/v1/music/jobs",
                post(|State(fake): State<Fake>, headers: HeaderMap, body: axum::body::Bytes| async move {
                    note_key(&fake, &headers);
                    // JSON, or a form as the text it was sent as.
                    let body = serde_json::from_slice(&body).unwrap_or_else(|_| {
                        Value::String(String::from_utf8_lossy(&body).into_owned())
                    });
                    fake.posted.lock().unwrap().push(body);
                    let answer = fake.created.lock().unwrap().clone();
                    let (status, body) = answer
                        .unwrap_or((StatusCode::OK, json!({ "id": "j1", "status": "queued" })));
                    (status, Json(body))
                }),
            )
            .route(
                "/v1/music/jobs/{id}",
                get(|State(fake): State<Fake>, Path(_id): Path<String>| async move {
                    let polls = fake.polls.lock().unwrap().clone();
                    let mut asked = fake.asked.lock().unwrap();
                    let (status, body) = polls[(*asked).min(polls.len() - 1)].clone();
                    *asked += 1;
                    (status, Json(body))
                })
                .delete(|State(fake): State<Fake>, Path(id): Path<String>| async move {
                    fake.deleted.lock().unwrap().push(id);
                    StatusCode::NO_CONTENT
                }),
            )
            .route(
                "/v1/music/jobs/{id}/audio",
                get(|State(fake): State<Fake>, headers: HeaderMap| async move {
                    note_key(&fake, &headers);
                    (
                        [(axum::http::header::CONTENT_TYPE, "audio/mpeg")],
                        vec![7u8; 2048],
                    )
                }),
            )
            .with_state(fake);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Server {
            base_url: format!("http://{addr}"),
            api_key: "sk-toolchest-secret".into(),
        }
    }

    #[tokio::test]
    async fn an_ace_music_job_stays_on_the_server_and_the_song_keeps_its_id() {
        let fake = Fake::default();
        *fake.polls.lock().unwrap() = vec![done()];
        let server = serve(fake.clone()).await;
        let db = InstanceDb::open_in_memory();
        let cache = crate::test_util::temp_dir("media_song_retake");
        let parsed = args(json!({ "title": "Theme" }));
        let (job, _) = make(&server, "ace-step").await.unwrap();
        let job = Job {
            retake_model: Some("acemusic-gpu1".into()),
            ..job
        };
        let stored = keep_song(&db.user(), &cache, &server, &job, &parsed, (None, None))
            .await
            .unwrap();
        let kept = db.user().audio_job(&stored.hash).unwrap().unwrap();
        assert_eq!(
            (kept.server.as_str(), kept.model.as_str(), kept.id.as_str()),
            (server.base_url.as_str(), "acemusic-gpu1", "j1")
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(fake.deleted.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_finished_song_is_kept_in_the_cache_saved_and_dropped_from_the_server() {
        use super::super::{save_audio_in, saved_line};
        let fake = Fake::default();
        *fake.polls.lock().unwrap() = vec![done()];
        let server = serve(fake.clone()).await;
        let db = InstanceDb::open_in_memory();
        db.user().create_conversation("chat-1", "Chat").unwrap();
        let cache = crate::test_util::temp_dir("media_song_cache");
        let folder = crate::test_util::temp_dir("media_song_folder");

        let parsed = args(json!({ "title": "Theme" }));
        let (job, _) = make(&server, "ace-step").await.unwrap();
        let owner = (Some("chat-1".to_string()), None);
        let stored = keep_song(&db.user(), &cache, &server, &job, &parsed, owner)
            .await
            .unwrap();
        // The file is in the cache under its hash, fetched with the key.
        assert_eq!((stored.mime.as_str(), stored.bytes), ("audio/mpeg", 2048));
        let kept = crate::audio_cache::store::read_bytes(&db.user(), &cache, &stored.hash).unwrap();
        assert_eq!(kept, vec![7u8; 2048]);
        assert_eq!(
            fake.keys.lock().unwrap().last().map(String::as_str),
            Some("Bearer sk-toolchest-secret")
        );
        // Toolchest keeps a song a day; it is ours now, so the job goes.
        for _ in 0..50 {
            if !fake.deleted.lock().unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(*fake.deleted.lock().unwrap(), ["j1"]);

        // Saved where the call said, and not over a file unless told to.
        let mut target = SaveTarget {
            workdir: folder.to_string_lossy().into_owned(),
            path: "songs/theme.mp3".into(),
            overwrite: false,
        };
        let written = save_audio_in(&db.user(), &cache, &target, &stored.hash).await;
        assert_eq!(saved_line(&target, written), "Wrote songs/theme.mp3.");
        let file = folder.join("songs").join("theme.mp3");
        assert_eq!(std::fs::read(&file).unwrap(), vec![7u8; 2048]);
        std::fs::write(&file, b"mine").unwrap();
        let again = save_audio_in(&db.user(), &cache, &target, &stored.hash).await;
        let line = saved_line(&target, again);
        assert!(
            line.starts_with("It is in the chat, but Could not write songs/theme.mp3: "),
            "{line}"
        );
        assert_eq!(std::fs::read(&file).unwrap(), b"mine");
        target.overwrite = true;
        let replaced = save_audio_in(&db.user(), &cache, &target, &stored.hash).await;
        assert_eq!(saved_line(&target, replaced), "Wrote songs/theme.mp3.");
        assert_eq!(std::fs::read(&file).unwrap(), vec![7u8; 2048]);

        // A file the server will not hand over is said, without the key.
        let gone = Job {
            audio_url: Some("/v1/music/jobs/j1/missing".into()),
            ..job
        };
        let owner = (Some("chat-1".to_string()), None);
        let failed = keep_song(&db.user(), &cache, &server, &gone, &parsed, owner)
            .await
            .unwrap_err();
        assert!(failed.contains("refused the audio download"), "{failed}");
        assert!(!failed.contains("sk-toolchest-secret"));
    }

    fn done() -> (StatusCode, Value) {
        (
            StatusCode::OK,
            json!({
                "id": "j1", "status": "succeeded", "audio_url": "/v1/music/jobs/j1/audio",
                "result": { "bpm": 96, "duration": 30, "seed": 7 }
            }),
        )
    }

    fn running() -> (StatusCode, Value) {
        (
            StatusCode::OK,
            json!({ "id": "j1", "status": "running", "phase": "synthesizing" }),
        )
    }

    async fn make(server: &Server, model: &str) -> Result<(Job, String), String> {
        make_song(
            server,
            model,
            &args(json!({})),
            7,
            &CancellationToken::new(),
            FAST,
        )
        .await
    }

    fn bed(repaint: Option<haruspex_core::job_media::Repaint>) -> SongRequest {
        SongRequest {
            title: "intro".into(),
            caption: " warm strings ".into(),
            lyrics: None,
            duration_sec: 240.0,
            seed: 7,
            format: "mp3".into(),
            repaint,
        }
    }

    #[test]
    fn a_job_song_is_an_instrumental_and_a_repaint_sends_its_window() {
        assert_eq!(
            song_body(&bed(None), "ace"),
            json!({
                "model": "ace", "caption": "warm strings", "seed": 7, "output_format": "mp3",
                "rewrite_caption": false, "duration": 240.0, "lyrics": "[Instrumental]"
            })
        );
        let (start, end, _) = haruspex_core::job_media::extend_fields(240.0, 240.0, false);
        let longer = song_body(
            &bed(Some(haruspex_core::job_media::Repaint {
                source_hash: "h".into(),
                source_name: "intro.mp3".into(),
                start,
                end,
            })),
            "ace",
        );
        assert_eq!(longer["task_type"], "repaint");
        assert_eq!(
            (
                longer["repainting_start"].clone(),
                longer["repainting_end"].clone()
            ),
            (json!(240.0), json!(480.0))
        );
        // A repaint takes its length from the source and the window.
        assert!(longer.get("duration").is_none());
        assert_eq!(
            known_tasks(&["repaint".into(), "text2music".into(), "odd".into()]),
            ["text2music", "repaint"]
        );
        assert_eq!(known_tasks(&[]), ["text2music"]);
    }

    #[tokio::test]
    async fn a_job_song_is_kept_and_a_repaint_uploads_its_source() {
        let fake = Fake::default();
        *fake.polls.lock().unwrap() = vec![done()];
        *fake.tasks.lock().unwrap() = vec!["text2music".into(), "repaint".into()];
        let server = serve(fake.clone()).await;
        let db = InstanceDb::open_in_memory();
        let cache = crate::test_util::temp_dir("media_job_song_cache");
        let cancel = CancellationToken::new();

        let (_, tasks) = ready_instance_tasks(&server, "ace-step").await.unwrap();
        assert_eq!(tasks, ["text2music", "repaint"]);
        let (hash, said) = make_job_song(
            &server,
            "ace-step",
            &bed(None),
            (&db.user(), &cache),
            &cancel,
            FAST,
        )
        .await
        .unwrap();
        assert_eq!(said, Some(30.0));
        assert_eq!(
            crate::audio_cache::store::read_bytes(&db.user(), &cache, &hash).unwrap(),
            vec![7u8; 2048]
        );
        assert_eq!(fake.posted.lock().unwrap()[0]["duration"], 240.0);

        *fake.asked.lock().unwrap() = 0;
        let longer = bed(Some(haruspex_core::job_media::Repaint {
            source_hash: hash.clone(),
            source_name: "intro.mp3".into(),
            start: 240.0,
            end: 480.0,
        }));
        make_job_song(
            &server,
            "ace-step",
            &longer,
            (&db.user(), &cache),
            &cancel,
            FAST,
        )
        .await
        .unwrap();
        let form = fake.posted.lock().unwrap()[1].as_str().unwrap().to_string();
        assert!(
            form.contains("name=\"audio\"; filename=\"intro.mp3\""),
            "{form}"
        );
        assert!(form.contains("name=\"request\""));
        assert!(form.contains("\"task_type\":\"repaint\""));

        // A source no longer cached is said before anything is sent.
        let gone = bed(Some(haruspex_core::job_media::Repaint {
            source_hash: "0".repeat(64),
            source_name: "x.mp3".into(),
            start: 1.0,
            end: 2.0,
        }));
        assert_eq!(
            make_job_song(
                &server,
                "ace-step",
                &gone,
                (&db.user(), &cache),
                &cancel,
                FAST
            )
            .await
            .unwrap_err(),
            "That song is no longer in the audio cache."
        );
        assert_eq!(fake.posted.lock().unwrap().len(), 2);
    }

    /// A job's song on a real server, then lengthened with a repaint:
    /// `HARUSPEX_MUSIC_TOOLCHEST=http://host:3000 cargo test -- --ignored
    /// live_job_song_extend` (`HARUSPEX_MUSIC_TOOLCHEST_MODEL` names the
    /// instance). `HARUSPEX_LIVE_OUT` keeps both songs.
    #[tokio::test]
    #[ignore]
    async fn live_job_song_extend() {
        let var = |k: &str, or: &str| std::env::var(k).unwrap_or_else(|_| or.to_string());
        let server = Server {
            base_url: var("HARUSPEX_MUSIC_TOOLCHEST", "http://asmodean:3000"),
            api_key: var("HARUSPEX_MUSIC_TOOLCHEST_KEY", ""),
        };
        let model = var("HARUSPEX_MUSIC_TOOLCHEST_MODEL", "ace-xl");
        let db = InstanceDb::open_in_memory();
        let cache = crate::test_util::temp_dir("live_job_song");
        let cancel = CancellationToken::new();
        let (_, tasks) = ready_instance_tasks(&server, &model).await.unwrap();
        eprintln!("tasks {tasks:?}");
        let first = SongRequest {
            duration_sec: 30.0,
            ..bed(None)
        };
        let started = std::time::Instant::now();
        let (hash, said) =
            make_job_song(&server, &model, &first, (&db.user(), &cache), &cancel, POLL)
                .await
                .unwrap();
        eprintln!("song {hash} said {said:?} in {:?}", started.elapsed());
        let (start, end, duration) =
            haruspex_core::job_media::extend_fields(said.unwrap_or(30.0), 20.0, false);
        let longer = SongRequest {
            duration_sec: duration,
            repaint: Some(haruspex_core::job_media::Repaint {
                source_hash: hash.clone(),
                source_name: "intro.mp3".into(),
                start,
                end,
            }),
            ..first.clone()
        };
        let started = std::time::Instant::now();
        let (extended, said) = make_job_song(
            &server,
            &model,
            &longer,
            (&db.user(), &cache),
            &cancel,
            POLL,
        )
        .await
        .unwrap();
        eprintln!(
            "extended {extended} said {said:?} in {:?}",
            started.elapsed()
        );
        let out = var("HARUSPEX_LIVE_OUT", "");
        if !out.is_empty() {
            std::fs::create_dir_all(&out).unwrap();
            for (name, h) in [("song", &hash), ("extended", &extended)] {
                let bytes = crate::audio_cache::store::read_bytes(&db.user(), &cache, h).unwrap();
                let to = std::path::Path::new(&out).join(format!("{name}-{}.mp3", &h[..12]));
                std::fs::write(&to, bytes).unwrap();
                eprintln!("kept {}", to.display());
            }
        }
    }

    #[tokio::test]
    async fn a_song_is_queued_followed_and_handed_back_with_its_file() {
        let fake = Fake::default();
        *fake.polls.lock().unwrap() = vec![running(), running(), done()];
        let server = serve(fake.clone()).await;

        let (job, model) = make(&server, "ace-step").await.unwrap();
        assert_eq!(model, "ace-step");
        assert_eq!(job.audio_url.as_deref(), Some("/v1/music/jobs/j1/audio"));
        assert_eq!(job.bpm, Some(96.0));
        // Asked until it ended, and no more.
        assert_eq!(*fake.asked.lock().unwrap(), 3);
        let posted = fake.posted.lock().unwrap();
        assert_eq!(posted.len(), 1);
        assert_eq!(posted[0]["model"], "ace-step");
        assert_eq!(posted[0]["seed"], 7);
        // Every call carried the key.
        assert!(fake
            .keys
            .lock()
            .unwrap()
            .iter()
            .all(|key| key == "Bearer sk-toolchest-secret"));
    }

    #[tokio::test]
    async fn a_style_reference_goes_with_the_job_as_its_ref_audio_part() {
        let fake = Fake::default();
        *fake.polls.lock().unwrap() = vec![done()];
        let server = serve(fake.clone()).await;
        let mut with_reference = args(json!({ "style_reference": "attached" }));
        with_reference.reference = Some(super::super::music_source::Song {
            name: "voice.wav".into(),
            bytes: b"RIFF-the-voice".to_vec(),
            seconds: 12.0,
        });
        let cancel = CancellationToken::new();
        let (job, _) = make_song(&server, "ace-step", &with_reference, 7, &cancel, FAST)
            .await
            .unwrap();
        assert_eq!(job.audio_url.as_deref(), Some("/v1/music/jobs/j1/audio"));
        let form = fake.posted.lock().unwrap()[0].as_str().unwrap().to_string();
        assert!(
            form.contains("name=\"ref_audio\"; filename=\"voice.wav\""),
            "{form}"
        );
        assert!(form.contains("RIFF-the-voice"));
        assert!(form.contains("name=\"request\""));
        assert!(form.contains("\"caption\":\"warm lo-fi, slow tempo\""));
        // The key went with the upload too.
        assert!(fake
            .keys
            .lock()
            .unwrap()
            .iter()
            .all(|key| key == "Bearer sk-toolchest-secret"));
    }

    #[tokio::test]
    async fn a_model_that_is_gone_or_stopped_is_said_before_anything_is_queued() {
        let fake = Fake::default();
        let server = serve(fake.clone()).await;
        let host = server.host();

        assert_eq!(
            make(&server, "").await.unwrap_err(),
            "No music model is chosen — Settings → Music generation."
        );
        assert_eq!(
            make(&server, "old-ace").await.unwrap_err(),
            format!("old-ace is not on {host} any more — Settings → Music generation.")
        );
        // An image model of the same server is not a music model.
        assert!(make(&server, "sd-xl").await.unwrap_err().contains("not on"));
        *fake.state.lock().unwrap() = "failed".into();
        assert_eq!(
            make(&server, "ace-step").await.unwrap_err(),
            "ace-step is failed — check it in llama-toolchest."
        );
        assert!(fake.posted.lock().unwrap().is_empty());

        let unset = Server {
            base_url: String::new(),
            api_key: String::new(),
        };
        assert_eq!(
            make(&unset, "ace-step").await.unwrap_err(),
            "No llama-toolchest server is set — Settings → Music generation."
        );
    }

    #[tokio::test]
    async fn a_job_that_fails_says_why() {
        let fake = Fake::default();
        *fake.polls.lock().unwrap() = vec![(
            StatusCode::OK,
            json!({ "id": "j1", "status": "failed", "error": "out of VRAM" }),
        )];
        let server = serve(fake.clone()).await;
        assert_eq!(
            make(&server, "ace-step").await.unwrap_err(),
            "llama-toolchest: out of VRAM"
        );

        // Ended well, with no file.
        *fake.asked.lock().unwrap() = 0;
        *fake.polls.lock().unwrap() =
            vec![(StatusCode::OK, json!({ "id": "j1", "status": "succeeded" }))];
        assert_eq!(
            make(&server, "ace-step").await.unwrap_err(),
            "llama-toolchest gave no audio."
        );
    }

    #[tokio::test]
    async fn a_refused_job_and_a_bad_answer_are_sentences_without_the_key() {
        let fake = Fake::default();
        let server = serve(fake.clone()).await;

        *fake.created.lock().unwrap() = Some((
            StatusCode::TOO_MANY_REQUESTS,
            json!({ "error": { "message": "busy", "code": "queue_full" } }),
        ));
        let refused = make(&server, "ace-step").await.unwrap_err();
        assert_eq!(
            refused,
            "llama-toolchest's queue is full; try again in a minute."
        );

        // An answer that is not a job.
        *fake.created.lock().unwrap() = Some((StatusCode::OK, json!({ "ok": true })));
        assert_eq!(
            make(&server, "ace-step").await.unwrap_err(),
            "llama-toolchest made no job."
        );

        // A wrong key.
        *fake.created.lock().unwrap() = Some((StatusCode::UNAUTHORIZED, json!({})));
        let unauthorised = make(&server, "ace-step").await.unwrap_err();
        assert_eq!(unauthorised, "llama-toolchest refused the API key.");
        for message in [refused, unauthorised] {
            assert!(!message.contains("sk-toolchest-secret"));
        }
    }

    #[tokio::test]
    async fn a_server_that_is_down_is_a_sentence_without_the_key() {
        // A port nothing listens on.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        let down = Server {
            base_url: format!("http://{addr}"),
            api_key: "sk-toolchest-secret".into(),
        };
        let message = make(&down, "ace-step").await.unwrap_err();
        assert!(!message.is_empty());
        assert!(!message.contains("sk-toolchest-secret"), "{message}");
    }

    #[tokio::test]
    async fn a_job_the_server_forgot_ends_the_wait() {
        let fake = Fake::default();
        *fake.polls.lock().unwrap() = vec![running(), (StatusCode::NOT_FOUND, json!({}))];
        let server = serve(fake.clone()).await;
        assert_eq!(
            make(&server, "ace-step").await.unwrap_err(),
            "llama-toolchest no longer has this job: it was deleted, or ended over a day ago."
        );
    }

    #[tokio::test]
    async fn a_poll_that_fails_once_is_asked_again() {
        let fake = Fake::default();
        *fake.polls.lock().unwrap() = vec![
            running(),
            (StatusCode::BAD_GATEWAY, json!({})),
            running(),
            done(),
        ];
        let server = serve(fake.clone()).await;
        assert!(make(&server, "ace-step").await.is_ok());
        assert_eq!(*fake.asked.lock().unwrap(), 4);
    }

    #[tokio::test]
    async fn stopping_the_turn_deletes_the_job() {
        let fake = Fake::default();
        *fake.polls.lock().unwrap() = vec![running()];
        let server = serve(fake.clone()).await;
        let cancel = CancellationToken::new();
        let stop = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(40)).await;
            stop.cancel();
        });
        let stopped = make_song(&server, "ace-step", &args(json!({})), 7, &cancel, FAST).await;
        assert_eq!(stopped.unwrap_err(), "Cancelled.");
        // The delete is sent without being waited on.
        for _ in 0..50 {
            if !fake.deleted.lock().unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(*fake.deleted.lock().unwrap(), ["j1"]);
    }
}
