//! `generate_sound`: short sound effects (a door, footsteps, a laser) from a
//! description, on a llama-toolchest server's sound instances, such as
//! MOSS-SoundEffect or Stable Audio 3.
//!
//! Only Rust runs it, with a window or without one. One call is one job on
//! toolchest's queue (`/v1/sound/jobs`) that makes one or more takes of the
//! same description, each with the next seed. The job is polled once a
//! second until it ends; each take's WAV is downloaded into the audio cache
//! (toolchest forgets it after a day), then the job is deleted from the
//! server. Stopping the turn deletes the job.
//!
//! The models are the ones Settings → Sound effects keeps (`soundModels`),
//! entries of the same shape as the music models': the one a call names, or
//! else the first, in the user's order, whose server answers.

use std::path::Path;
use std::time::Duration;

use haruspex_core::db::{AudioCredit, InstanceDb, UserDb};
use haruspex_core::inference::CancellationToken;
use haruspex_core::tools::{ToolExecContext, ToolOutput};
use serde_json::{json, Map, Value};

use super::music::{call_error, credit_of, keep_credit, served_by, title_from, CallError, Server};
use super::toolchest_job::{Polled, GONE, MODELS_ROUTE, TOOLCHEST};
use super::{
    api_key, cache_url, failed, owner_of, prepare_save, save_cached_audio, setting, trimmed,
    MediaHost, SaveTarget, TurnMedia,
};

/// Where the models are set.
pub const SECTION: &str = "Settings → Sound effects";
/// The setting that lists them.
pub const SETTING: &str = "soundModels";
const JOBS_ROUTE: &str = "/v1/sound/jobs";

/// The shortest and longest sound toolchest takes, when its model doesn't say.
const MIN_SECONDS: f64 = 0.1;
const MAX_SECONDS: f64 = 30.0;
/// The length when a call gives none.
pub const DEFAULT_SECONDS: f64 = 3.0;
/// The most takes one job makes, when its model doesn't say.
pub const MAX_TAKES: u32 = 8;
/// The longest description toolchest takes, in characters.
const MAX_PROMPT_CHARS: usize = 2000;
/// The largest seed toolchest takes.
const MAX_SEED: u64 = u32::MAX as u64;
/// How often a job is asked how it is doing.
pub const POLL: Duration = Duration::from_secs(1);

fn job_route(id: &str) -> String {
    super::toolchest_job::job_route(JOBS_ROUTE, id)
}

/// What a call asked for, cleaned, with what was changed on the way.
#[derive(Clone, Debug, PartialEq)]
pub struct SoundArgs {
    pub prompt: String,
    pub negative_prompt: Option<String>,
    /// Seconds, to a tenth.
    pub seconds: f64,
    pub takes: u32,
    /// The first take's seed; a random one is drawn by the server when none.
    pub seed: Option<u64>,
    pub title: String,
    /// Where to save, always ending `.wav`; empty to only show it.
    pub path: String,
    pub overwrite: bool,
    /// The sound model the call named; empty for the first that answers.
    pub model: String,
    pub notes: Vec<String>,
}

/// A length to a tenth of a second.
fn tenths(seconds: f64) -> f64 {
    (seconds * 10.0).round() / 10.0
}

/// A number as a sentence prints it: `3`, not `3.0`.
fn plain(n: f64) -> String {
    if n.fract() == 0.0 {
        format!("{n:.0}")
    } else {
        format!("{n:.1}")
    }
}

/// The `seed` argument: none, the seed, or what is wrong with it.
fn parse_seed(raw: Option<&Value>) -> Result<Option<u64>, String> {
    let wrong = || format!("seed must be a whole number from 0 to {MAX_SEED}.");
    let seed = match raw {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::String(text)) if text.trim().is_empty() => return Ok(None),
        Some(Value::String(text)) => text.trim().parse::<u64>().map_err(|_| wrong())?,
        Some(Value::Number(n)) => n.as_u64().ok_or_else(wrong)?,
        Some(_) => return Err(wrong()),
    };
    if seed > MAX_SEED {
        return Err(wrong());
    }
    Ok(Some(seed))
}

/// A save path as a WAV: `.wav` added when it has no extension; any other
/// extension is refused.
fn wav_path(path: &str) -> Result<String, String> {
    if path.is_empty() {
        return Ok(String::new());
    }
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    match name.rsplit_once('.') {
        None => Ok(format!("{path}.wav")),
        Some((_, ext)) if ext.eq_ignore_ascii_case("wav") => Ok(path.to_string()),
        Some(_) => Err("path must end in .wav: the sounds are WAV files.".into()),
    }
}

/// Parse and clamp the arguments, or say what is wrong.
pub fn parse_args(args: &Value) -> Result<SoundArgs, String> {
    let prompt = trimmed(args.get("prompt"));
    if prompt.is_empty() {
        return Err("generate_sound needs a \"prompt\".".into());
    }
    if prompt.chars().count() > MAX_PROMPT_CHARS {
        return Err(format!(
            "prompt is too long: at most {MAX_PROMPT_CHARS} characters."
        ));
    }
    let mut notes = Vec::new();
    let asked = args
        .get("duration_seconds")
        .and_then(Value::as_f64)
        .filter(|n| n.is_finite())
        .unwrap_or(DEFAULT_SECONDS);
    let seconds = tenths(asked.clamp(MIN_SECONDS, MAX_SECONDS));
    if seconds != tenths(asked) {
        notes.push(format!(
            "Length set to {} s ({}–{} s).",
            plain(seconds),
            plain(MIN_SECONDS),
            plain(MAX_SECONDS)
        ));
    }
    let asked_takes = args.get("takes").and_then(Value::as_f64).unwrap_or(1.0);
    let takes = (asked_takes.round().max(1.0) as u32).min(MAX_TAKES);
    if f64::from(takes) != asked_takes.round() {
        notes.push(format!("Takes set to {takes} (1–{MAX_TAKES})."));
    }
    let negative = trimmed(args.get("negative_prompt"));
    if negative.chars().count() > MAX_PROMPT_CHARS {
        return Err(format!(
            "negative_prompt is too long: at most {MAX_PROMPT_CHARS} characters."
        ));
    }
    let title = trimmed(args.get("title"));
    Ok(SoundArgs {
        prompt: prompt.to_string(),
        negative_prompt: Some(negative.to_string()).filter(|s| !s.is_empty()),
        seconds,
        takes,
        seed: parse_seed(args.get("seed"))?,
        title: if title.is_empty() {
            title_from(prompt)
        } else {
            title.to_string()
        },
        path: wav_path(trimmed(args.get("path")))?,
        overwrite: args.get("overwrite").and_then(Value::as_bool) == Some(true),
        model: trimmed(args.get("model")).to_string(),
        notes,
    })
}

/// The paths the takes are saved at: `path` for one, else `name-1.wav`,
/// `name-2.wav`, … beside it.
pub fn take_paths(path: &str, takes: u32) -> Vec<String> {
    if path.is_empty() {
        return Vec::new();
    }
    if takes <= 1 {
        return vec![path.to_string()];
    }
    let stem = &path[..path.len() - ".wav".len()];
    (1..=takes).map(|n| format!("{stem}-{n}.wav")).collect()
}

/// One sound model on one server, as Settings → Sound effects keeps it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Entry {
    pub id: String,
    pub name: String,
    pub backend: String,
    pub url: String,
    pub key_id: String,
    pub model: String,
    pub disabled: bool,
}

/// Every sound model in Settings, in the user's order, turned off or not.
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
            model: text(entry, "model"),
            disabled: entry.get("disabled").and_then(Value::as_bool) == Some(true),
        })
        .collect()
}

/// The sound models that are on and run here, in order.
pub fn entries_on(db: &InstanceDb) -> Vec<Entry> {
    read_entries(setting(db, SETTING).as_ref())
        .into_iter()
        .filter(|e| !e.disabled && e.backend == TOOLCHEST)
        .collect()
}

/// What a sound instance says about itself in `/v1/models`.
#[derive(Clone, Debug, PartialEq)]
pub struct Ready {
    /// The instance a request names.
    pub id: String,
    pub min_seconds: f64,
    pub max_seconds: f64,
    pub max_takes: u32,
    /// The credit its licence asks to show where its sounds play (Stable
    /// Audio's "Powered by Stability AI").
    pub credit: Option<AudioCredit>,
}

impl Ready {
    /// Fit `args` to what this instance makes, noting what moved.
    pub fn fit(&self, args: &mut SoundArgs) {
        let fitted = tenths(args.seconds.clamp(self.min_seconds, self.max_seconds));
        if fitted != args.seconds {
            args.seconds = fitted;
            args.notes.push(format!(
                "Length set to {} s, as {} makes {}–{} s.",
                plain(fitted),
                self.id,
                plain(self.min_seconds),
                plain(self.max_seconds)
            ));
        }
        if args.takes > self.max_takes {
            args.takes = self.max_takes;
            args.notes.push(format!(
                "Takes set to {}, the most {} makes at once.",
                self.max_takes, self.id
            ));
        }
    }
}

/// A listed sound instance's limits.
fn ready_of(m: &Value) -> Ready {
    let meta = m.get("meta");
    let num = |p: &str| meta.and_then(|v| v.pointer(p)).and_then(Value::as_f64);
    let min_seconds = num("/duration/min")
        .filter(|s| *s > 0.0)
        .unwrap_or(MIN_SECONDS);
    Ready {
        id: trimmed(m.get("id")).to_string(),
        min_seconds,
        max_seconds: num("/duration/max")
            .filter(|s| *s >= min_seconds)
            .unwrap_or(MAX_SECONDS),
        max_takes: num("/max_takes")
            .filter(|n| *n >= 1.0)
            .map_or(MAX_TAKES, |n| n as u32),
        credit: credit_of(meta),
    }
}

/// The sound instances a `/v1/models` answer lists.
pub fn sound_instances(listed: &Value) -> Vec<&Value> {
    listed
        .get("data")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|m| {
            m.get("owned_by").and_then(Value::as_str) == Some(TOOLCHEST)
                && m.pointer("/meta/kind").and_then(Value::as_str) == Some("sound")
        })
        .collect()
}

/// The instance `chosen` names among `listed` (by id or model set), or the
/// only one when none is chosen; or why there is none to use.
pub fn choose(listed: &Value, chosen: &str, host: &str) -> Result<Ready, String> {
    let all = sound_instances(listed);
    let found = if chosen.is_empty() {
        match all.as_slice() {
            [only] => Some(*only),
            [] => return Err(format!("llama-toolchest on {host} has no sound models.")),
            _ => {
                return Err(format!(
                    "No sound model is chosen, and {host} has several — {SECTION}."
                ))
            }
        }
    } else {
        all.iter()
            .find(|m| trimmed(m.get("id")) == chosen)
            .or_else(|| {
                all.iter()
                    .find(|m| trimmed(m.pointer("/meta/model_set")) == chosen)
            })
            .copied()
    };
    let Some(m) = found else {
        return Err(format!("{chosen} is not on {host} any more — {SECTION}."));
    };
    let state = trimmed(m.pointer("/meta/state"));
    if ["failed", "error", "disabled"].contains(&state) {
        return Err(format!(
            "{} is {state} — check it in llama-toolchest.",
            trimmed(m.get("id"))
        ));
    }
    Ok(ready_of(m))
}

async fn call(
    server: &Server,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> Result<Value, CallError> {
    crate::toolchest::toolchest_json(server.request(method, path, body))
        .await
        .map_err(|e| call_error(e, path))
}

/// Ask `server` for its sound instance `chosen`, ready to take a job.
pub async fn ready(server: &Server, chosen: &str) -> Result<Ready, String> {
    if server.base_url.is_empty() {
        return Err(format!("No llama-toolchest server is set — {SECTION}."));
    }
    let listed = call(server, "GET", MODELS_ROUTE, None)
        .await
        .map_err(CallError::message)?;
    choose(&listed, chosen, &server.host())
}

/// The job request: what is left out, the model picks.
pub fn job_body(args: &SoundArgs, model: &str) -> Value {
    let mut body = Map::new();
    body.insert("model".into(), json!(model));
    body.insert("prompt".into(), json!(args.prompt));
    body.insert("duration".into(), json!(args.seconds));
    body.insert("takes".into(), json!(args.takes));
    if let Some(negative) = &args.negative_prompt {
        body.insert("negative_prompt".into(), json!(negative));
    }
    if let Some(seed) = args.seed {
        body.insert("seed".into(), json!(seed));
    }
    Value::Object(body)
}

/// One take of a job.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Take {
    pub index: u32,
    pub seed: u64,
    pub status: String,
    /// Its length, once made.
    pub seconds: Option<f64>,
    /// Path of its WAV, relative to the server, once made.
    pub audio_url: Option<String>,
    pub error: Option<String>,
}

/// A sound job, as toolchest has it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Job {
    pub id: String,
    /// `queued`, `running`, `succeeded`, `failed` or `cancelled`.
    pub status: String,
    /// `queued`, `starting` (a stopped instance starting) or `generating`.
    pub phase: String,
    /// While queued, the jobs ahead of this one.
    pub ahead: u64,
    pub seed: Option<u64>,
    pub takes: Vec<Take>,
    pub error: Option<String>,
}

impl Job {
    fn ended(&self) -> bool {
        self.status != "queued" && self.status != "running"
    }
}

fn text(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// A job from the server's JSON, or `None` when it has no id.
pub fn read_job(v: &Value) -> Option<Job> {
    let id = text(v.get("id"))?;
    let status = text(v.get("status"))
        .filter(|s| ["queued", "running", "succeeded", "failed", "cancelled"].contains(&s.as_str()))
        .unwrap_or_else(|| "queued".to_string());
    let takes = v
        .get("takes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|t| Take {
            index: t.get("index").and_then(Value::as_u64).unwrap_or(0) as u32,
            seed: t.get("seed").and_then(Value::as_u64).unwrap_or(0),
            status: text(t.get("status")).unwrap_or_default(),
            seconds: t.get("seconds").and_then(Value::as_f64),
            audio_url: text(t.get("audio_url")).filter(|p| p.starts_with('/')),
            error: text(t.get("error")),
        })
        .collect();
    Some(Job {
        id,
        status,
        phase: text(v.get("phase")).unwrap_or_default(),
        ahead: v.get("queue_position").and_then(Value::as_u64).unwrap_or(0),
        seed: v.get("seed").and_then(Value::as_u64),
        takes,
        error: text(v.get("error")),
    })
}

/// What a job in flight is doing, for its step's progress line.
pub fn phase_line(job: &Job, takes: u32) -> String {
    if job.status == "queued" || job.phase == "queued" {
        return if job.ahead > 0 {
            format!("Queued ({} ahead)", job.ahead)
        } else {
            "Queued".into()
        };
    }
    if job.phase == "starting" {
        return "Starting the model".into();
    }
    if takes > 1 {
        let done = job.takes.iter().filter(|t| t.status == "succeeded").count() as u32;
        return format!("Making take {} of {takes}", (done + 1).min(takes));
    }
    "Making".into()
}

/// Ask the server to drop a job, without waiting on the answer.
fn remove_job(server: &Server, id: &str) {
    super::toolchest_job::remove_job(server, &job_route(id));
}

/// Follow `job` until it ends, asking every `every`. A stopped turn deletes it.
async fn follow_job(
    server: &Server,
    job: Job,
    takes: u32,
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
                crate::host_tools::progress::set_phase(&phase_line(job, takes));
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

/// Queue the job on `server` and follow it to its end: the job, with every
/// take it made. A job that failed after some takes keeps those, with a note.
pub async fn make_job(
    server: &Server,
    model: &str,
    args: &SoundArgs,
    cancel: &CancellationToken,
    every: Duration,
) -> Result<(Job, Vec<String>), String> {
    let created = call(server, "POST", JOBS_ROUTE, Some(job_body(args, model)))
        .await
        .map_err(CallError::message)?;
    let created = read_job(&created).ok_or_else(|| "llama-toolchest made no job.".to_string())?;
    let job = follow_job(server, created, args.takes, cancel, every).await?;
    let made = job.takes.iter().filter(|t| t.audio_url.is_some()).count();
    let why = || {
        job.error
            .clone()
            .or_else(|| job.takes.iter().find_map(|t| t.error.clone()))
            .unwrap_or_else(|| "the job failed".into())
    };
    let mut notes = Vec::new();
    match job.status.as_str() {
        "cancelled" if made == 0 => return Err("Cancelled.".into()),
        "failed" if made == 0 => {
            remove_job(server, &job.id);
            return Err(format!("llama-toolchest: {}", why()));
        }
        "cancelled" | "failed" => notes.push(format!(
            "Only {made} of {} takes were made: {}.",
            args.takes,
            why()
        )),
        _ if made == 0 => {
            remove_job(server, &job.id);
            return Err("llama-toolchest gave no audio.".into());
        }
        _ => {}
    }
    Ok((job, notes))
}

/// The model chosen for a call, and its server.
#[derive(Clone, Debug)]
pub struct Picked {
    pub entry: Entry,
    pub server: Server,
    pub ready: Ready,
}

async fn server_of(db: &InstanceDb, entry: &Entry) -> Server {
    Server {
        base_url: entry.url.trim_end_matches('/').to_string(),
        api_key: api_key(db, &entry.key_id).await.unwrap_or_default(),
    }
}

/// The model `named` names (by its name in Settings, or its model), or else
/// the first that answers, in the user's order; or why none can be used.
pub async fn pick(db: &InstanceDb, named: Option<&str>) -> Result<Picked, String> {
    let on = entries_on(db);
    if on.is_empty() {
        return Err(format!("No sound model is set up — {SECTION}."));
    }
    let candidates: Vec<Entry> = match named {
        Some(name) => {
            let lower = name.to_lowercase();
            let found: Vec<Entry> = on
                .iter()
                .filter(|e| e.name.to_lowercase() == lower || e.model.to_lowercase() == lower)
                .cloned()
                .collect();
            if found.is_empty() {
                let names: Vec<&str> = on.iter().map(|e| e.name.as_str()).collect();
                return Err(format!(
                    "There is no sound model called {name}. The ones in {SECTION}: {}.",
                    names.join(", ")
                ));
            }
            found
        }
        None => on,
    };
    let mut why = Vec::new();
    for entry in candidates {
        let server = server_of(db, &entry).await;
        match ready(&server, &entry.model).await {
            Ok(ready) => {
                return Ok(Picked {
                    entry,
                    server,
                    ready,
                })
            }
            Err(e) => why.push(format!("{}: {e}", entry.name)),
        }
    }
    Err(format!("No sound model could be used. {}", why.join(" ")))
}

/// The takes made and kept in the audio cache.
#[derive(Clone, Debug, PartialEq)]
pub struct Made {
    pub title: String,
    /// Each take's `haruspex-audio:` URL, cache hash, seed and length.
    pub takes: Vec<MadeTake>,
    pub served_by: String,
    pub notes: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MadeTake {
    pub url: String,
    pub hash: String,
    pub seed: u64,
    pub seconds: f64,
}

/// A take's title: the call's, numbered when there are several.
fn take_title(title: &str, n: usize, of: usize) -> String {
    if of > 1 {
        format!("{title} {n}")
    } else {
        title.to_string()
    }
}

/// The answer for finished takes: what was made, the player lines to place,
/// how saving went, and what was changed on the way.
pub fn answer(made: &Made, saved: &[String]) -> String {
    let count = made.takes.len();
    let seconds = made.takes.first().map_or(0.0, |t| t.seconds);
    let seeds: Vec<String> = made.takes.iter().map(|t| t.seed.to_string()).collect();
    let mut facts = vec![format!("{} s", plain(tenths(seconds)))];
    facts.push(if count > 1 {
        format!("seeds {}", seeds.join(", "))
    } else {
        format!("seed {}", seeds.join(""))
    });
    if !made.served_by.is_empty() {
        facts.push(format!("backend: {}", made.served_by));
    }
    let what = if count > 1 {
        format!("{count} takes of \"{}\"", made.title)
    } else {
        format!("\"{}\"", made.title)
    };
    let players: Vec<String> = made
        .takes
        .iter()
        .enumerate()
        .map(|(i, t)| format!("![{}]({})", take_title(&made.title, i + 1, count), t.url))
        .collect();
    let mut lines = vec![
        format!("Made {what} ({}).", facts.join(", ")),
        format!("Put {} in your answer.", players.join(" ")),
    ];
    if saved.is_empty() {
        lines.push("It is only in the chat: no file was saved.".into());
    } else {
        lines.extend(saved.iter().cloned());
    }
    lines.extend(made.notes.iter().cloned());
    lines.join(" ")
}

/// Make the takes on the first sound model that answers, and keep them in
/// the audio cache for the turn's chat or session.
async fn make(
    media: &TurnMedia,
    args: &mut SoundArgs,
    owner: (Option<String>, Option<String>),
    cancel: &CancellationToken,
) -> Result<Made, String> {
    let named = Some(args.model.as_str()).filter(|m| !m.is_empty());
    let picked = pick(&media.db, named).await?;
    let dir = media.host.audio_dir()?;
    make_on(&dir, &media.user, &picked, args, owner, cancel, POLL).await
}

/// Make the takes on `picked`, keep them in `user`'s audio cache `dir`, and
/// delete the job from the server.
async fn make_on(
    dir: &Path,
    user: &UserDb,
    picked: &Picked,
    args: &mut SoundArgs,
    owner: (Option<String>, Option<String>),
    cancel: &CancellationToken,
    every: Duration,
) -> Result<Made, String> {
    picked.ready.fit(args);
    let (job, mut notes) = make_job(&picked.server, &picked.ready.id, args, cancel, every).await?;

    // Kept here, because toolchest forgets them after a day.
    let base = picked.server.base_url.trim_end_matches('/').to_string();
    let made: Vec<&Take> = job.takes.iter().filter(|t| t.audio_url.is_some()).collect();
    let mut takes = Vec::new();
    for (i, take) in made.iter().enumerate() {
        let file = take.audio_url.as_deref().unwrap_or_default();
        let stored = crate::audio_cache::store::store_url_in(
            user,
            dir,
            &format!("{base}{file}"),
            &picked.server.api_key,
            Some("audio/wav"),
            Some(take_title(&args.title, i + 1, made.len())),
            owner.0.as_deref(),
            owner.1.as_deref(),
        )
        .await;
        let stored = match stored {
            Ok(stored) => stored,
            Err(e) => {
                remove_job(&picked.server, &job.id);
                return Err(e);
            }
        };
        keep_credit(user, &stored.hash, picked.ready.credit.as_ref());
        takes.push(MadeTake {
            url: cache_url("haruspex-audio", &stored.hash),
            hash: stored.hash,
            seed: take.seed,
            seconds: take.seconds.unwrap_or(args.seconds),
        });
    }
    remove_job(&picked.server, &job.id);
    let mut all_notes = args.notes.clone();
    all_notes.append(&mut notes);
    Ok(Made {
        title: args.title.clone(),
        takes,
        served_by: served_by(&picked.server),
        notes: all_notes,
    })
}

/// What Settings' test asks for.
const TEST_PROMPT: &str = "A wooden door creaks open slowly, then closes with a soft thud.";
const TEST_SECONDS: f64 = 3.0;

/// Settings → Sound effects' Make a test sound: one take on the saved entry
/// `id`, on or not, kept in `user`'s audio cache (linked to nothing, so the
/// next sweep lets it go). Its hash. Stopped by
/// `test_runs::stop(&test_runs::sound_key(id))`.
pub async fn test_sound(
    host: &MediaHost,
    (db, user): (&InstanceDb, &UserDb),
    id: &str,
) -> Result<String, String> {
    test_sound_in(&host.audio_dir()?, (db, user), id, POLL).await
}

/// [`test_sound`], keeping the take in `dir`.
async fn test_sound_in(
    dir: &Path,
    (db, user): (&InstanceDb, &UserDb),
    id: &str,
    every: Duration,
) -> Result<String, String> {
    let entry = read_entries(setting(db, SETTING).as_ref())
        .into_iter()
        .find(|e| e.id == id)
        .ok_or_else(|| format!("That sound model isn't saved in {SECTION}."))?;
    if entry.backend != TOOLCHEST {
        return Err(format!("{} isn't on llama-toolchest.", entry.name));
    }
    let server = server_of(db, &entry).await;
    let ready = ready(&server, &entry.model).await?;
    let mut args = parse_args(&json!({
        "prompt": TEST_PROMPT,
        "duration_seconds": TEST_SECONDS,
        "takes": 1,
        "title": "Test sound"
    }))?;
    let run = super::test_runs::TestRun::start(&super::test_runs::sound_key(id));
    let picked = Picked {
        entry,
        server,
        ready,
    };
    let made = make_on(
        dir,
        user,
        &picked,
        &mut args,
        (None, None),
        run.token(),
        every,
    )
    .await?;
    made.takes
        .into_iter()
        .next()
        .map(|t| t.hash)
        .ok_or_else(|| "llama-toolchest gave no audio.".into())
}

/// `generate_sound`.
pub async fn run(media: &TurnMedia, args: &Value, ctx: &ToolExecContext) -> ToolOutput {
    let mut parsed = match parse_args(args) {
        Ok(parsed) => parsed,
        Err(e) => return failed(e),
    };
    // Every path is settled before anything is made, so a bad one costs
    // no minutes of work. A model that makes fewer takes saves fewer.
    let mut targets: Vec<SaveTarget> = Vec::new();
    for path in take_paths(&parsed.path, parsed.takes) {
        match prepare_save(ctx, &path, parsed.overwrite) {
            Ok(target) => targets.push(target),
            Err(e) => return failed(e),
        }
    }
    // With fewer takes than asked, one saves at the path itself.
    let single: Vec<SaveTarget> = if targets.len() > 1 {
        take_paths(&parsed.path, 1)
            .iter()
            .filter_map(|p| prepare_save(ctx, p, parsed.overwrite).ok())
            .collect()
    } else {
        Vec::new()
    };
    let owner = owner_of(ctx);
    if super::background::asked(args) {
        let place = super::background::place(&media.host, (owner.0.as_deref(), owner.1.as_deref()));
        if let Some((key, tasks)) = place {
            return start_task(media, parsed, (targets, single), owner, (key, tasks));
        }
    }
    let making = make(media, &mut parsed, owner, &ctx.cancel);
    let made = match crate::host_tools::progress::ticking("Making", making).await {
        Ok(made) => made,
        Err(e) => return failed(format!("Could not make it: {e}")),
    };
    let saved = save_takes(media, &made, targets, single).await;
    ToolOutput::ok(answer(&made, &saved))
}

/// Save each take at its target: at the path itself when only one was made
/// of several (`single`). How each save went.
async fn save_takes(
    media: &TurnMedia,
    made: &Made,
    targets: Vec<SaveTarget>,
    single: Vec<SaveTarget>,
) -> Vec<String> {
    let targets = if made.takes.len() == 1 && targets.len() > 1 {
        single
    } else {
        targets
    };
    let mut saved = Vec::new();
    for (target, take) in targets.iter().zip(&made.takes) {
        saved.push(save_cached_audio(media, target, &take.hash).await);
    }
    saved
}

/// What a background sound's start answers.
pub fn started_text(task_id: &str) -> String {
    format!(
        "Started in the background (task {task_id}). You'll get a notification turn here when it \
         finishes, with the player lines to place — do NOT poll for it; continue with other work \
         or wrap up."
    )
}

/// A finished background sound's result: the answer the blocking path
/// gives, which its notice carries, and each take, which its card plays.
fn task_result(made: &Made, saved: &[String]) -> Value {
    let count = made.takes.len();
    json!({
        "title": made.title,
        "answer": answer(made, saved),
        "servedBy": made.served_by,
        "takes": made.takes.iter().enumerate().map(|(i, t)| json!({
            "hash": t.hash,
            "title": take_title(&made.title, i + 1, count),
            "seed": t.seed,
            "seconds": t.seconds,
        })).collect::<Vec<_>>(),
    })
}

/// Record a `sound` task and make the takes in the background; the start's
/// answer, with the task's card.
fn start_task(
    media: &TurnMedia,
    mut parsed: SoundArgs,
    (targets, single): (Vec<SaveTarget>, Vec<SaveTarget>),
    owner: (Option<String>, Option<String>),
    (key, tasks): (String, crate::tasks::BackgroundTasks),
) -> ToolOutput {
    let spec = json!({
        "request": {
            "title": parsed.title,
            "prompt": parsed.prompt,
            "durationSec": parsed.seconds,
            "takes": parsed.takes,
            "seed": parsed.seed,
            "model": parsed.model,
        },
        "save": targets.iter().map(|t| t.path.clone()).collect::<Vec<_>>(),
        "conversationId": owner.0,
        "codeSessionId": owner.1,
    });
    let label = format!("Making {}", parsed.title);
    let media = media.clone();
    let task = super::background::start(
        &tasks,
        crate::tasks::TaskKind::Sound,
        &key,
        &label,
        spec,
        move |run| async move {
            let made = make(&media, &mut parsed, owner, &run.cancel).await?;
            let saved = save_takes(&media, &made, targets, single).await;
            Ok::<_, String>(task_result(&made, &saved))
        },
    );
    super::background::started_output(&task, started_text(&task.id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        extract::State,
        routing::{get, post},
        Json, Router,
    };
    use std::sync::{Arc, Mutex};

    #[test]
    fn a_call_is_cleaned_and_clamped() {
        let a = parse_args(&json!({ "prompt": " door creak " })).unwrap();
        assert_eq!(a.prompt, "door creak");
        assert_eq!(a.seconds, DEFAULT_SECONDS);
        assert_eq!(a.takes, 1);
        assert_eq!(a.title, "Door Creak");
        assert!(a.notes.is_empty());

        let a = parse_args(&json!({
            "prompt": "laser", "duration_seconds": 45, "takes": 12, "seed": "7",
            "path": "sfx/laser", "negative_prompt": " music "
        }))
        .unwrap();
        assert_eq!(a.seconds, 30.0);
        assert_eq!(a.takes, MAX_TAKES);
        assert_eq!(a.seed, Some(7));
        assert_eq!(a.path, "sfx/laser.wav");
        assert_eq!(a.negative_prompt.as_deref(), Some("music"));
        assert_eq!(a.notes.len(), 2);

        assert_eq!(
            parse_args(&json!({ "prompt": "x", "duration_seconds": 1.26 }))
                .unwrap()
                .seconds,
            1.3
        );
        assert!(parse_args(&json!({})).is_err());
        assert!(parse_args(&json!({ "prompt": "x", "path": "a.mp3" })).is_err());
        assert!(parse_args(&json!({ "prompt": "x", "seed": -1 })).is_err());
        assert!(parse_args(&json!({ "prompt": "x".repeat(2001) })).is_err());
    }

    #[test]
    fn several_takes_save_side_by_side() {
        assert!(take_paths("", 3).is_empty());
        assert_eq!(take_paths("a/b.wav", 1), ["a/b.wav"]);
        assert_eq!(take_paths("a/b.wav", 2), ["a/b-1.wav", "a/b-2.wav"]);
    }

    fn listed() -> Value {
        json!({ "data": [
            { "id": "default", "owned_by": "llama-toolchest", "meta": { "kind": "text" } },
            { "id": "ace", "owned_by": "llama-toolchest", "meta": { "kind": "music" } },
            { "id": "moss", "owned_by": "llama-toolchest", "meta": {
                "kind": "sound", "model_set": "moss-soundeffect-v2", "state": "running",
                "duration": { "min": 0.1, "max": 30 }, "max_takes": 8 } },
        ]})
    }

    /// compute2's Stable Audio 3 instance, as llama-toolchest lists it.
    fn stable_audio() -> Value {
        json!({ "data": [{ "id": "stable-audio", "owned_by": "llama-toolchest", "meta": {
            "api": ["sound.jobs"], "kind": "sound", "model_set": "stable-audio-3-small-sfx",
            "attribution": { "text": "Powered by Stability AI", "url": "https://stability.ai/" },
            "channels": 2, "sample_rate": 44100, "defaults": { "guidance_scale": 1, "steps": 8 },
            "duration": { "max": 30, "min": 0.1 }, "max_takes": 8, "state": "stopped" } }] })
    }

    #[test]
    fn stable_audio_brings_its_limits_and_its_credit() {
        let r = choose(&stable_audio(), "stable-audio-3-small-sfx", "h").unwrap();
        assert_eq!(r.id, "stable-audio");
        assert_eq!((r.min_seconds, r.max_seconds, r.max_takes), (0.1, 30.0, 8));
        assert_eq!(
            r.credit,
            Some(AudioCredit {
                text: "Powered by Stability AI".into(),
                url: "https://stability.ai/".into()
            })
        );
        // MOSS asks for none.
        assert_eq!(choose(&listed(), "", "h").unwrap().credit, None);
    }

    #[test]
    fn the_only_sound_model_is_chosen_by_id_set_or_alone() {
        let r = choose(&listed(), "", "h").unwrap();
        assert_eq!(r.id, "moss");
        assert_eq!(r.max_takes, 8);
        assert_eq!(
            choose(&listed(), "moss-soundeffect-v2", "h").unwrap().id,
            "moss"
        );
        assert!(choose(&listed(), "ace", "h")
            .unwrap_err()
            .contains("not on h"));
        assert!(choose(&json!({ "data": [] }), "", "h")
            .unwrap_err()
            .contains("no sound models"));
    }

    #[test]
    fn a_call_is_fitted_to_its_model() {
        let ready = Ready {
            id: "sa3".into(),
            min_seconds: 1.0,
            max_seconds: 10.0,
            max_takes: 4,
            credit: None,
        };
        let mut a =
            parse_args(&json!({ "prompt": "x", "duration_seconds": 20, "takes": 6 })).unwrap();
        ready.fit(&mut a);
        assert_eq!((a.seconds, a.takes), (10.0, 4));
        assert_eq!(a.notes.len(), 2);
    }

    #[test]
    fn a_jobs_phase_is_its_progress_line() {
        let job = |status: &str, phase: &str, done: usize| Job {
            status: status.into(),
            phase: phase.into(),
            takes: (0..done)
                .map(|_| Take {
                    status: "succeeded".into(),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        assert_eq!(phase_line(&job("queued", "queued", 0), 1), "Queued");
        assert_eq!(
            phase_line(&job("running", "starting", 0), 1),
            "Starting the model"
        );
        assert_eq!(phase_line(&job("running", "generating", 0), 1), "Making");
        assert_eq!(
            phase_line(&job("running", "generating", 1), 3),
            "Making take 2 of 3"
        );
    }

    #[test]
    fn the_answer_names_every_take() {
        let made = Made {
            title: "Door".into(),
            takes: vec![
                MadeTake {
                    url: "haruspex-audio://localhost/a".into(),
                    hash: "a".into(),
                    seed: 11,
                    seconds: 3.0,
                },
                MadeTake {
                    url: "haruspex-audio://localhost/b".into(),
                    hash: "b".into(),
                    seed: 12,
                    seconds: 3.0,
                },
            ],
            served_by: "llama-toolchest".into(),
            notes: vec![],
        };
        assert_eq!(
            answer(&made, &[]),
            "Made 2 takes of \"Door\" (3 s, seeds 11, 12, backend: llama-toolchest). Put \
             ![Door 1](haruspex-audio://localhost/a) ![Door 2](haruspex-audio://localhost/b) in \
             your answer. It is only in the chat: no file was saved."
        );
        // In the background, the result keeps that answer for the notice and
        // each take for the card.
        let saved = vec!["Wrote door-1.wav.".to_string()];
        let r = task_result(&made, &saved);
        assert_eq!(r["answer"], answer(&made, &saved));
        assert_eq!(r["servedBy"], "llama-toolchest");
        assert_eq!(
            r["takes"],
            json!([
                { "hash": "a", "title": "Door 1", "seed": 11, "seconds": 3.0 },
                { "hash": "b", "title": "Door 2", "seed": 12, "seconds": 3.0 },
            ])
        );
        assert!(started_text("sound-1").starts_with("Started in the background (task sound-1)."));
    }

    #[test]
    fn entries_read_as_settings_keeps_them() {
        let saved = json!([
            { "id": "1", "name": "MOSS", "backend": "llama-toolchest", "url": "http://h:3000",
              "keyId": "k", "model": "moss" },
            { "id": "2", "name": "Off", "backend": "llama-toolchest", "disabled": true }
        ]);
        let entries = read_entries(Some(&saved));
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].key_id, "k");
        assert!(entries[1].disabled);
    }

    /// A toolchest whose sound job runs `polls` times, then ends with two
    /// takes, the second `last`. What it was sent.
    async fn serve(last: &'static str) -> (Arc<Mutex<Vec<Value>>>, String) {
        let sent = Arc::new(Mutex::new(Vec::new()));
        let polls = Arc::new(Mutex::new(0u32));
        type S = (Arc<Mutex<Vec<Value>>>, Arc<Mutex<u32>>, &'static str);
        let app = Router::new()
            .route(
                "/v1/sound/jobs",
                post(
                    |State((sent, _, _)): State<S>, Json(body): Json<Value>| async move {
                        sent.lock().unwrap().push(body);
                        Json(json!({ "id": "j1", "status": "queued", "phase": "queued" }))
                    },
                ),
            )
            .route(
                "/v1/sound/jobs/{id}",
                get(|State((_, polls, last)): State<S>| async move {
                    let mut n = polls.lock().unwrap();
                    *n += 1;
                    let ended = *n > 1;
                    let take = |i: u32, status: &str| {
                        let mut t = json!({ "index": i, "seed": 5 + i, "status": status });
                        if status == "succeeded" {
                            t["seconds"] = json!(2.0);
                            t["audio_url"] = json!(format!("/v1/sound/jobs/j1/takes/{i}/audio"));
                        } else if status == "failed" {
                            t["error"] = json!("out of memory");
                        }
                        t
                    };
                    Json(if ended {
                        let status = if last == "succeeded" {
                            "succeeded"
                        } else {
                            "failed"
                        };
                        json!({ "id": "j1", "status": status,
                                "takes": [take(0, "succeeded"), take(1, last)] })
                    } else {
                        json!({ "id": "j1", "status": "running", "phase": "generating",
                                "takes": [take(0, "running"), take(1, "queued")] })
                    })
                }),
            )
            .with_state((sent.clone(), polls, last));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (sent, format!("http://{addr}"))
    }

    fn server(base: String) -> Server {
        Server {
            base_url: base,
            api_key: String::new(),
        }
    }

    #[tokio::test]
    async fn a_job_is_sent_and_followed_to_its_takes() {
        let (sent, base) = serve("succeeded").await;
        let args = parse_args(&json!({ "prompt": "door", "takes": 2, "seed": 5 })).unwrap();
        let cancel = CancellationToken::new();
        let (job, notes) = make_job(
            &server(base),
            "moss",
            &args,
            &cancel,
            Duration::from_millis(1),
        )
        .await
        .unwrap();
        assert!(notes.is_empty());
        assert_eq!(job.takes.len(), 2);
        assert_eq!(
            job.takes[1].audio_url.as_deref(),
            Some("/v1/sound/jobs/j1/takes/1/audio")
        );
        assert_eq!(
            sent.lock().unwrap()[0],
            json!({ "model": "moss", "prompt": "door", "duration": 3.0, "takes": 2, "seed": 5 })
        );
    }

    #[tokio::test]
    async fn the_takes_made_before_a_failure_are_kept() {
        let (_, base) = serve("failed").await;
        let args = parse_args(&json!({ "prompt": "door", "takes": 2 })).unwrap();
        let cancel = CancellationToken::new();
        let (job, notes) = make_job(
            &server(base),
            "moss",
            &args,
            &cancel,
            Duration::from_millis(1),
        )
        .await
        .unwrap();
        assert_eq!(
            job.takes.iter().filter(|t| t.audio_url.is_some()).count(),
            1
        );
        assert_eq!(notes, ["Only 1 of 2 takes were made: out of memory."]);
    }

    /// A toolchest with one sound instance whose job ends at once with one
    /// take. What it was sent.
    async fn serve_one_take() -> (Arc<Mutex<Vec<Value>>>, String) {
        let sent = Arc::new(Mutex::new(Vec::new()));
        let app = Router::new()
            .route("/v1/models", get(|| async { Json(stable_audio()) }))
            .route(
                "/v1/sound/jobs",
                post(
                    |State(sent): State<Arc<Mutex<Vec<Value>>>>, Json(body): Json<Value>| async move {
                        sent.lock().unwrap().push(body);
                        Json(json!({ "id": "j1", "status": "queued", "phase": "queued" }))
                    },
                ),
            )
            .route(
                "/v1/sound/jobs/{id}",
                get(|| async {
                    Json(json!({ "id": "j1", "status": "succeeded", "takes": [{
                        "index": 0, "seed": 7, "status": "succeeded", "seconds": 3.0,
                        "audio_url": "/v1/sound/jobs/j1/takes/0/audio" }] }))
                }),
            )
            .route(
                "/v1/sound/jobs/{id}/takes/{n}/audio",
                get(|| async { ([("content-type", "audio/wav")], b"RIFF....WAVE".to_vec()) }),
            )
            .with_state(sent.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (sent, format!("http://{addr}"))
    }

    #[tokio::test]
    async fn a_test_sound_is_one_take_on_the_saved_model_even_when_off() {
        use haruspex_core::settings::{put_section_value, SettingsSection};
        let (sent, base) = serve_one_take().await;
        let db = InstanceDb::open_in_memory();
        let entry = json!({ "id": "e1", "name": "MOSS", "backend": "llama-toolchest",
                            "url": base, "model": "stable-audio-3-small-sfx", "disabled": true });
        put_section_value(&db, SettingsSection::Media, &json!({ SETTING: [entry] })).unwrap();
        let user = UserDb::open_in_memory();
        let dir = tempfile::tempdir().unwrap();

        let hash = test_sound_in(dir.path(), (&db, &user), "e1", Duration::from_millis(1))
            .await
            .unwrap();
        // Its player shows Stability's credit.
        assert_eq!(
            user.audio_credit(&hash).unwrap().map(|c| c.text),
            Some("Powered by Stability AI".to_string())
        );
        let body = sent.lock().unwrap()[0].clone();
        assert_eq!(body["model"], "stable-audio");
        assert_eq!(body["takes"], 1);
        assert_eq!(body["duration"], TEST_SECONDS);

        let missing = test_sound_in(dir.path(), (&db, &user), "nope", Duration::from_millis(1))
            .await
            .unwrap_err();
        assert_eq!(
            missing,
            "That sound model isn't saved in Settings → Sound effects."
        );
    }
}
