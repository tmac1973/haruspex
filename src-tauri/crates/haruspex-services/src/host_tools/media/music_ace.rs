//! Songs on acestep.cpp's ace-server, reached directly, with no window
//! (`src/lib/music/ace/`).
//!
//! A song is two jobs on it: `POST /lm` composes (it settles BPM, key and
//! the audio codes), `POST /synth` renders the composed request, and
//! `GET /job?id=` is polled once a second for each. A job's song that redoes
//! or lengthens a cached one skips composing: the song goes as the `audio`
//! part of a `/synth` upload. The finished song comes back from
//! `/job?id=&result=1` as `multipart/mixed` beside its latent; the audio
//! cache keeps the audio part. Stopping the turn cancels the job in flight.
//!
//! The bodies, checks and sentences are the window's (`adapter.ts`,
//! `backend.ts`), and the tests are its tests.

use std::time::Duration;

use haruspex_core::db::InstanceDb;
use haruspex_core::inference::CancellationToken;
use haruspex_core::job_media::SongRequest;
use serde_json::{json, Map, Value};

use super::music::{Format, MusicArgs, Song, INSTRUMENTAL};
use crate::comfy::{ComfyCall, ComfyError, FilePart, FormShape};

/// Settings → Music generation's name for an ace-server.
pub const ACE_SERVER: &str = "ace-server";

const SECTION: &str = "Settings → Music generation";
const CALL_TIMEOUT_MS: u64 = 30_000;
/// An upload of a song takes longer to send (`BACKEND_UPLOAD_TIMEOUT_MS`).
const UPLOAD_TIMEOUT_MS: u64 = 300_000;
/// Polls that may fail in a row before the song is given up on.
const MAX_FAILED_POLLS: u32 = 20;

const PROPS: &str = "/props";
const LM: &str = "/lm";
const SYNTH: &str = "/synth";

fn job_route(id: &str) -> String {
    format!("/job?id={}", urlencoding::encode(id))
}

fn result_route(id: &str) -> String {
    format!("{}&result=1", job_route(id))
}

fn cancel_route(id: &str) -> String {
    format!("{}&cancel=1", job_route(id))
}

/// The ace-server a song is made on.
#[derive(Clone, Debug)]
pub struct AceServer {
    pub base_url: String,
    /// The synthesis model asked for; empty for the server's own.
    pub model: String,
    /// Settings → Video editing's tools: ffmpeg makes a WAV of a song
    /// ace-server can't read.
    pub tools: crate::video::binaries::BinaryOverrides,
}

impl AceServer {
    /// Settings → Music generation's ace-server.
    pub fn from_settings(db: &InstanceDb) -> Self {
        Self {
            base_url: super::text_setting(db, "musicAceBaseUrl")
                .trim()
                .trim_end_matches('/')
                .to_string(),
            model: super::text_setting(db, "musicAceModel").trim().to_string(),
            tools: super::job_media::video_overrides(db),
        }
    }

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

    fn request(&self, method: &str, path: &str, body: Option<Value>) -> ComfyCall {
        ComfyCall {
            base_url: self.base_url.clone(),
            api_key: String::new(),
            method: method.to_string(),
            path: path.to_string(),
            body,
            timeout_ms: CALL_TIMEOUT_MS,
            id: None,
        }
    }
}

/// "ace-server at compute2:8087", or just the name when the host says it
/// (`servedByOf`).
pub fn served_by(server: &AceServer) -> String {
    let host = server.host();
    if server.base_url.is_empty() || host.to_lowercase().contains(ACE_SERVER) {
        ACE_SERVER.to_string()
    } else {
        format!("{ACE_SERVER} at {host}")
    }
}

/// Why a call failed, as the window words it.
#[derive(Clone, Debug, PartialEq, Eq)]
enum CallError {
    Cancelled,
    Refused { status: u16, message: String },
    Other(String),
}

impl CallError {
    fn message(self) -> String {
        match self {
            Self::Cancelled => "Cancelled.".into(),
            Self::Refused { message, .. } | Self::Other(message) => message,
        }
    }
}

/// The bare `{"error": "..."}` of a refusal (`errorText`).
fn error_text(body: &str) -> Option<String> {
    serde_json::from_str::<Value>(body)
        .ok()?
        .get("error")?
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn call_error(e: ComfyError, path: &str) -> CallError {
    let path = path.split('?').next().unwrap_or(path);
    match e {
        ComfyError::Cancelled => CallError::Cancelled,
        ComfyError::Rejected { status, body } => CallError::Refused {
            status,
            message: format!(
                "ace-server refused {path}: {}",
                error_text(&body).unwrap_or_else(|| format!("status {status}"))
            ),
        },
        other => CallError::Other(other.to_string()),
    }
}

async fn call(
    server: &AceServer,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> Result<Value, CallError> {
    crate::ace::ace_json(server.request(method, path, body))
        .await
        .map_err(|e| call_error(e, path))
}

/// What `/props` says about the server.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AceProps {
    /// The DiT (synthesis) models it loaded; a request may name one.
    pub synth_models: Vec<String>,
    /// The composing LM it loaded; none means it can't compose.
    pub lm_models: Vec<String>,
}

pub fn read_props(v: &Value) -> Option<AceProps> {
    let models = v.get("models").filter(|m| m.is_object())?;
    let names = |key: &str| -> Vec<String> {
        models
            .get(key)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|n| !n.is_empty())
            .map(str::to_string)
            .collect()
    };
    Some(AceProps {
        synth_models: names("dit"),
        lm_models: names("lm"),
    })
}

/// Why the server can't make a song with the chosen model, if it can't.
pub fn unusable(p: &AceProps, model: &str, host: &str) -> Option<String> {
    if p.lm_models.is_empty() {
        return Some(format!("{host} has no composing model loaded."));
    }
    if p.synth_models.is_empty() {
        return Some(format!("{host} has no synthesis model loaded."));
    }
    if !model.is_empty() && !p.synth_models.iter().any(|m| m == model) {
        return Some(format!("{model} is not on {host} any more — {SECTION}."));
    }
    None
}

/// The server checked, and the model its songs name.
async fn ready(server: &AceServer) -> Result<String, String> {
    if server.base_url.is_empty() {
        return Err(format!("No ace-server is set — {SECTION}."));
    }
    let host = server.host();
    let props = call(server, "GET", PROPS, None)
        .await
        .map_err(CallError::message)?;
    let props = read_props(&props).ok_or_else(|| format!("{host} is not an ace-server."))?;
    if let Some(why) = unusable(&props, &server.model, &host) {
        return Err(why);
    }
    Ok(if server.model.is_empty() {
        props.synth_models[0].clone()
    } else {
        server.model.clone()
    })
}

/// The tasks a synthesis model runs: every one on a base model, all but the
/// instrument tasks on turbo or SFT (`tasksFor`). acestep.cpp only warns
/// about turbo, but XL SFT hands back the source mix for them.
pub fn tasks_for(model: &str) -> Vec<String> {
    let all = [
        "text2music",
        "cover",
        "repaint",
        "lego",
        "extract",
        "complete",
    ];
    let base = model.to_lowercase().contains("base");
    all.iter()
        .filter(|t| base || !["lego", "extract", "complete"].contains(t))
        .map(|t| t.to_string())
        .collect()
}

/// The tasks the chosen model takes, for a job's plan.
pub async fn ready_tasks(server: &AceServer) -> Result<Vec<String>, String> {
    ready(server).await.map(|model| tasks_for(&model))
}

/// The compose request (`buildLmBody`). Zero and empty values are left out,
/// so ACE picks its own. The caption is not rewritten: `use_cot_caption`
/// turned a male vocal into a female one when toolchest tried it.
pub fn lm_body(args: &MusicArgs, seed: u64) -> Value {
    let mut body = Map::new();
    body.insert("caption".into(), json!(args.caption.trim()));
    body.insert("duration".into(), json!(args.duration_sec));
    body.insert("seed".into(), json!(seed));
    body.insert("lm_seed".into(), json!(seed));
    body.insert("use_cot_caption".into(), json!(false));
    body.insert(
        "lyrics".into(),
        json!(args.lyrics.as_deref().unwrap_or(INSTRUMENTAL)),
    );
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

/// What composing settled on: the request `/synth` takes, audio codes and
/// all (`readComposed`).
pub fn read_composed(v: &Value) -> Option<Map<String, Value>> {
    let first = match v {
        Value::Array(items) => items.first()?,
        other => other,
    };
    let composed = first.as_object()?;
    composed
        .get("caption")
        .is_some_and(Value::is_string)
        .then(|| composed.clone())
}

fn output_format(format: &str) -> &'static str {
    if format == "wav" {
        "wav16"
    } else {
        "mp3"
    }
}

/// The synth request: the composed one, in the format asked, on the model
/// chosen (`buildSynthBody`).
pub fn synth_body(composed: Map<String, Value>, format: &str, model: &str) -> Value {
    let mut body = composed;
    body.insert("output_format".into(), json!(output_format(format)));
    if !model.is_empty() {
        body.insert("synth_model".into(), json!(model));
    }
    Value::Object(body)
}

/// A job's song that redoes part of a cached one, or lengthens it
/// (`buildEditSynthBody` with `taskFields`). Composing is skipped: the song
/// stands in for the arrangement `/lm` would write, and its length comes
/// from the song and the window.
pub fn repaint_body(req: &SongRequest, start: f64, end: f64, model: &str) -> Value {
    let mut body = Map::new();
    body.insert("caption".into(), json!(req.caption.trim()));
    body.insert("seed".into(), json!(req.seed));
    body.insert("output_format".into(), json!(output_format(&req.format)));
    body.insert("task_type".into(), json!("repaint"));
    body.insert("repainting_start".into(), json!(start));
    body.insert("repainting_end".into(), json!(end));
    let lyrics = req
        .lyrics
        .as_deref()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .unwrap_or(INSTRUMENTAL);
    body.insert("lyrics".into(), json!(lyrics));
    if !model.is_empty() {
        body.insert("synth_model".into(), json!(model));
    }
    Value::Object(body)
}

/// The tempo, key, length and seed a composed request holds
/// (`composedFacts`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Facts {
    pub bpm: Option<f64>,
    pub duration: Option<f64>,
    pub keyscale: Option<String>,
    pub seed: Option<f64>,
}

pub fn composed_facts(composed: &Map<String, Value>) -> Facts {
    let number = |key: &str| {
        composed
            .get(key)
            .and_then(Value::as_f64)
            .filter(|n| n.is_finite())
    };
    Facts {
        bpm: number("bpm"),
        duration: number("duration"),
        keyscale: composed
            .get("keyscale")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        seed: number("seed"),
    }
}

pub fn read_job_id(v: &Value) -> Option<String> {
    v.get("id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// A job's status; anything not yet ended reads as running (`readStatus`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Running,
    Done,
    Failed,
    Cancelled,
}

pub fn read_status(v: &Value) -> Status {
    match v.get("status").and_then(Value::as_str) {
        Some("done") => Status::Done,
        Some("failed") => Status::Failed,
        Some("cancelled") => Status::Cancelled,
        _ => Status::Running,
    }
}

/// Which of the two jobs is being followed, for its failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Composing,
    Synthesizing,
}

/// Send one job, with `files` as an upload; its id.
async fn submit(
    server: &AceServer,
    path: &str,
    body: Value,
    files: Vec<FilePart>,
    cancel: &CancellationToken,
) -> Result<String, String> {
    let mut request = server.request("POST", path, Some(body));
    let id = uuid::Uuid::new_v4().to_string();
    request.id = Some(id.clone());
    let sent = async {
        if files.is_empty() {
            crate::ace::ace_json(request).await
        } else {
            request.timeout_ms = UPLOAD_TIMEOUT_MS;
            let files = crate::ace::ace_readable(files, &server.tools).await?;
            crate::comfy::upload_json(
                request,
                crate::ace::ACE_SERVER,
                files,
                FormShape::RequestPart,
            )
            .await
        }
    };
    let answer = tokio::select! {
        _ = cancel.cancelled() => {
            crate::comfy::comfy_cancel(id);
            return Err("Cancelled.".into());
        }
        sent = sent => sent.map_err(|e| call_error(e, path).message())?,
    };
    read_job_id(&answer).ok_or_else(|| format!("ace-server made no {} job.", &path[1..]))
}

/// Ask the server to cancel a job, without waiting on the answer.
fn cancel_job(server: &AceServer, id: &str) {
    let server = server.clone();
    let path = cancel_route(id);
    tokio::spawn(async move {
        let _ = call(&server, "POST", &path, None).await;
    });
}

/// Follow job `id` to its end, asking every `every`. A stopped turn
/// cancels it on the server.
async fn follow(
    server: &AceServer,
    id: &str,
    phase: Phase,
    cancel: &CancellationToken,
    every: Duration,
) -> Result<(), String> {
    let mut failed_polls = 0;
    loop {
        tokio::select! {
            _ = cancel.cancelled() => {
                cancel_job(server, id);
                return Err("Cancelled.".into());
            }
            _ = tokio::time::sleep(every) => {}
        }
        match call(server, "GET", &job_route(id), None).await {
            Ok(v) => {
                failed_polls = 0;
                match read_status(&v) {
                    Status::Running => {}
                    Status::Done => return Ok(()),
                    Status::Cancelled => return Err("Cancelled.".into()),
                    Status::Failed => {
                        let step = match phase {
                            Phase::Composing => "composing",
                            Phase::Synthesizing => "synthesis",
                        };
                        return Err(format!("ace-server: {step} failed."));
                    }
                }
            }
            Err(CallError::Cancelled) => return Err("Cancelled.".into()),
            // A job the server doesn't know is gone, not a server that is down.
            Err(e @ CallError::Refused { status: 404, .. }) => return Err(e.message()),
            Err(e) => {
                failed_polls += 1;
                if failed_polls >= MAX_FAILED_POLLS {
                    return Err(e.message());
                }
            }
        }
    }
}

/// A finished `synth` job: its id, and what composing settled on.
pub struct Rendered {
    pub id: String,
    pub facts: Facts,
    /// The model its result names.
    pub model: String,
}

/// Compose and render a new song; the finished `synth` job.
async fn compose_and_render(
    server: &AceServer,
    lm: Value,
    (format, parts): (&str, Vec<FilePart>),
    cancel: &CancellationToken,
    every: Duration,
) -> Result<Rendered, String> {
    let model = ready(server).await?;
    let lm_id = submit(server, LM, lm, Vec::new(), cancel).await?;
    follow(server, &lm_id, Phase::Composing, cancel, every).await?;
    let composed = call(server, "GET", &result_route(&lm_id), None)
        .await
        .map_err(CallError::message)?;
    let composed =
        read_composed(&composed).ok_or_else(|| "ace-server composed nothing.".to_string())?;
    let facts = composed_facts(&composed);
    let body = synth_body(composed, format, &server.model);
    let synth = submit(server, SYNTH, body, parts, cancel).await?;
    follow(server, &synth, Phase::Synthesizing, cancel, every).await?;
    Ok(Rendered {
        id: synth,
        facts,
        model,
    })
}

/// Make the song `generate_music` asked for; the finished `synth` job.
pub async fn make_song(
    server: &AceServer,
    args: &MusicArgs,
    seed: u64,
    cancel: &CancellationToken,
    every: Duration,
) -> Result<Rendered, String> {
    let format = if args.format == Format::Wav {
        "wav"
    } else {
        "mp3"
    };
    // The reference goes with synthesis, as the window's `uploadsOf` says
    // both servers read it; composing only writes the request.
    let parts = args
        .reference
        .iter()
        .map(|song| song.part("ref_audio"))
        .collect();
    compose_and_render(server, lm_body(args, seed), (format, parts), cancel, every).await
}

/// Keep a finished song in the audio cache at `dir`, for the chat or Code
/// session `owner`.
pub async fn keep(
    db: &crate::db::UserDb,
    dir: &std::path::Path,
    server: &AceServer,
    synth: &str,
    (mime, title): (&str, &str),
    (conversation_id, code_session_id): (Option<&str>, Option<&str>),
) -> Result<crate::audio_cache::store::StoredAudio, String> {
    crate::audio_cache::store::store_url_in(
        db,
        dir,
        &format!("{}{}", server.base_url, result_route(synth)),
        "",
        Some(mime),
        Some(title.to_string()),
        conversation_id,
        code_session_id,
    )
    .await
}

/// What a finished song's answer says, from what composing settled on.
pub fn song_of(rendered: &Rendered, server: &AceServer, asked: (i64, u64), url: String) -> Song {
    Song {
        seconds: rendered.facts.duration.unwrap_or(asked.0 as f64),
        bpm: rendered.facts.bpm,
        key: rendered.facts.keyscale.clone(),
        seed: rendered.facts.seed.map_or(asked.1, |s| s as u64),
        served_by: served_by(server),
        url,
    }
}

/// Make a job's song and keep it in the audio cache at `audio_dir`: a new
/// one, or a repaint of a cached song sent as the `audio` part. Its hash,
/// and the length composing settled on.
pub async fn make_job_song(
    server: &AceServer,
    req: &SongRequest,
    (db, audio_dir): (&crate::db::UserDb, &std::path::Path),
    cancel: &CancellationToken,
    every: Duration,
) -> Result<(String, Option<f64>), String> {
    let rendered = match &req.repaint {
        Some(repaint) => {
            let model = ready(server).await?;
            let bytes = crate::audio_cache::store::read_bytes(db, audio_dir, &repaint.source_hash)
                .map_err(|_| "That song is no longer in the audio cache.".to_string())?;
            let parts = vec![FilePart {
                field: "audio".into(),
                filename: repaint.source_name.clone(),
                bytes,
            }];
            let body = repaint_body(req, repaint.start, repaint.end, &server.model);
            let synth = submit(server, SYNTH, body, parts, cancel).await?;
            follow(server, &synth, Phase::Synthesizing, cancel, every).await?;
            Rendered {
                id: synth,
                facts: Facts::default(),
                model,
            }
        }
        None => {
            let args = MusicArgs {
                reference: None,
                title: req.title.clone(),
                caption: req.caption.clone(),
                lyrics: req.lyrics.clone().filter(|l| !l.trim().is_empty()),
                duration_sec: req.duration_sec.round() as i64,
                bpm: None,
                key: None,
                language: None,
                time_signature: None,
                format: if req.format == "wav" {
                    Format::Wav
                } else {
                    Format::Mp3
                },
                seed: Some(req.seed),
                path: String::new(),
                overwrite: false,
                notes: Vec::new(),
            };
            let mut lm = lm_body(&args, req.seed);
            // A job's length may be a fraction of a second.
            lm["duration"] = json!(req.duration_sec);
            compose_and_render(server, lm, (&req.format, Vec::new()), cancel, every).await?
        }
    };
    let mime = if req.format == "wav" {
        "audio/wav"
    } else {
        "audio/mpeg"
    };
    let stored = keep(
        db,
        audio_dir,
        server,
        &rendered.id,
        (mime, &req.title),
        (None, None),
    )
    .await?;
    Ok((stored.hash, rendered.facts.duration))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::extract::{Query, State};
    use axum::http::StatusCode;
    use axum::routing::{get, post};
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    /// The window's fixtures, from a real server.
    const PROPS_FIXTURE: &str =
        include_str!("../../../../../../src/lib/music/ace/fixtures/props-asmodean.json");
    const LM_FIXTURE: &str =
        include_str!("../../../../../../src/lib/music/ace/fixtures/lm-result.json");
    const FAST: Duration = Duration::from_millis(5);

    fn props_fixture() -> Value {
        serde_json::from_str(PROPS_FIXTURE).unwrap()
    }

    fn composed_fixture() -> Map<String, Value> {
        read_composed(&serde_json::from_str(LM_FIXTURE).unwrap()).unwrap()
    }

    fn args(over: Value) -> MusicArgs {
        let mut call = json!({ "caption": "  lo-fi, piano  ", "duration_seconds": 60 });
        for (k, v) in over.as_object().unwrap() {
            call[k] = v.clone();
        }
        super::super::music::parse_args(&call, 30).unwrap()
    }

    #[test]
    fn props_read_the_models_a_real_server_loaded() {
        let p = read_props(&props_fixture()).unwrap();
        assert_eq!(p.synth_models, ["acestep-v15-xl-sft-Q8_0.gguf"]);
        assert_eq!(p.lm_models, ["acestep-5Hz-lm-4B-Q8_0.gguf"]);
        assert_eq!(read_props(&json!({ "version": "1" })), None);
        assert_eq!(read_props(&Value::Null), None);
        assert_eq!(read_props(&json!([props_fixture()])), None);
        assert_eq!(
            read_props(&json!({ "models": { "dit": ["a.gguf", 3, "", null], "lm": "x" } })),
            Some(AceProps {
                synth_models: vec!["a.gguf".into()],
                lm_models: vec![],
            })
        );
    }

    #[test]
    fn a_status_passes_the_ended_states_and_reads_the_rest_as_running() {
        assert_eq!(read_status(&json!({ "status": "done" })), Status::Done);
        assert_eq!(read_status(&json!({ "status": "failed" })), Status::Failed);
        assert_eq!(
            read_status(&json!({ "status": "cancelled" })),
            Status::Cancelled
        );
        assert_eq!(read_status(&json!({ "status": "queued" })), Status::Running);
        assert_eq!(read_status(&json!({})), Status::Running);
        assert_eq!(read_status(&json!("done")), Status::Running);
    }

    #[test]
    fn the_compose_request_leaves_out_empty_values_and_never_rewrites_the_caption() {
        assert_eq!(
            lm_body(&args(json!({ "key": "  ", "language": "" })), 7),
            json!({
                "caption": "lo-fi, piano",
                "duration": 60,
                "seed": 7,
                "lm_seed": 7,
                "use_cot_caption": false,
                "lyrics": INSTRUMENTAL,
            })
        );
        let full = lm_body(
            &args(json!({
                "lyrics": " [verse] hi ",
                "bpm": 90,
                "key": " C major ",
                "time_signature": "4/4 ",
                "language": "en",
            })),
            7,
        );
        assert_eq!(full["lyrics"], "[verse] hi");
        assert_eq!(full["bpm"], 90);
        assert_eq!(full["keyscale"], "C major");
        // ACE takes the beats in a bar.
        assert_eq!(full["timesignature"], "4");
        assert_eq!(full["vocal_language"], "en");
    }

    #[test]
    fn synthesis_keeps_the_composed_request_and_names_a_chosen_model() {
        let done = composed_fixture();
        let mut want = Value::Object(done.clone());
        want["output_format"] = json!("mp3");
        assert_eq!(synth_body(done.clone(), "mp3", ""), want);
        assert_eq!(
            synth_body(done.clone(), "wav", "")["output_format"],
            "wav16"
        );
        assert_eq!(
            synth_body(done.clone(), "mp3", "xl.gguf")["synth_model"],
            "xl.gguf"
        );
        assert!(synth_body(done.clone(), "mp3", "")
            .get("synth_model")
            .is_none());
        assert_eq!(
            composed_facts(&done),
            Facts {
                bpm: Some(86.0),
                duration: Some(15.0),
                keyscale: Some("C major".into()),
                seed: Some(42.0),
            }
        );
    }

    fn bed(repaint: Option<haruspex_core::job_media::Repaint>) -> SongRequest {
        SongRequest {
            title: "intro".into(),
            caption: " warm strings ".into(),
            lyrics: None,
            duration_sec: 40.5,
            seed: 7,
            format: "wav".into(),
            repaint,
        }
    }

    #[test]
    fn a_repaint_carries_its_window_and_leaves_the_length_to_the_song() {
        let body = repaint_body(&bed(None), 30.0, 40.5, "base.gguf");
        assert_eq!(
            body,
            json!({
                "caption": "warm strings",
                "seed": 7,
                "output_format": "wav16",
                "task_type": "repaint",
                "repainting_start": 30.0,
                "repainting_end": 40.5,
                "lyrics": INSTRUMENTAL,
                "synth_model": "base.gguf",
            })
        );
        assert!(repaint_body(&bed(None), 0.0, 1.0, "")
            .get("synth_model")
            .is_none());
    }

    #[test]
    fn a_base_model_runs_every_task_and_turbo_or_sft_no_instrument_tasks() {
        assert_eq!(
            tasks_for("acestep-v15-Base-Q8_0.gguf"),
            [
                "text2music",
                "cover",
                "repaint",
                "lego",
                "extract",
                "complete"
            ]
        );
        let tasks = tasks_for("acestep-v15-xl-sft-Q8_0.gguf");
        assert_eq!(tasks, ["text2music", "cover", "repaint"]);
        assert_eq!(tasks_for("acestep-v15-turbo.gguf"), tasks);
    }

    #[test]
    fn served_by_names_the_host_unless_it_says_the_backend() {
        let at = |url: &str| AceServer {
            base_url: url.into(),
            model: String::new(),
            tools: Default::default(),
        };
        assert_eq!(
            served_by(&at("http://compute2:8087")),
            "ace-server at compute2:8087"
        );
        assert_eq!(served_by(&at("http://ace-server.lan")), "ace-server");
    }

    /// A fake ace-server: what it was sent, and how its jobs end.
    #[derive(Clone, Default)]
    struct Fake {
        props: Arc<Mutex<Option<Value>>>,
        /// `(path, body)`: JSON, or an upload as the text it was sent as.
        posted: Arc<Mutex<Vec<(String, Value)>>>,
        /// The status each job ends in, by id; `done` when not named.
        ends: Arc<Mutex<HashMap<String, (StatusCode, Value)>>>,
        /// Polls answered `running` before a job ends.
        running_polls: Arc<Mutex<u32>>,
        cancelled: Arc<Mutex<Vec<String>>>,
    }

    fn multipart_song() -> Vec<u8> {
        let mut body = b"--b\r\nContent-Type: audio/mpeg\r\n\r\n".to_vec();
        body.extend(vec![7u8; 2048]);
        body.extend(
            b"\r\n--b\r\nContent-Type: application/octet-stream\r\n\r\nlatent\r\n--b--\r\n",
        );
        body
    }

    async fn serve(fake: Fake) -> String {
        let job = |path: &'static str, id: &'static str| {
            move |State(fake): State<Fake>, body: axum::body::Bytes| async move {
                let body = serde_json::from_slice(&body)
                    .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&body).into_owned()));
                fake.posted.lock().unwrap().push((path.to_string(), body));
                axum::Json(json!({ "id": id }))
            }
        };
        let app = axum::Router::new()
            .route(
                "/props",
                get(|State(fake): State<Fake>| async move {
                    let props = fake.props.lock().unwrap().clone();
                    axum::Json(props.unwrap_or_else(props_fixture))
                }),
            )
            .route("/lm", post(job("/lm", "lm-1")))
            .route("/synth", post(job("/synth", "synth-1")))
            .route(
                "/job",
                get(|State(fake): State<Fake>, Query(q): Query<HashMap<String, String>>| async move {
                    use axum::response::IntoResponse;
                    let id = q.get("id").cloned().unwrap_or_default();
                    if q.contains_key("cancel") {
                        return (StatusCode::BAD_REQUEST, "use POST").into_response();
                    }
                    if q.contains_key("result") {
                        return if id.starts_with("lm") {
                            axum::Json(serde_json::from_str::<Value>(LM_FIXTURE).unwrap())
                                .into_response()
                        } else {
                            (
                                [(axum::http::header::CONTENT_TYPE, "multipart/mixed; boundary=b")],
                                multipart_song(),
                            )
                                .into_response()
                        };
                    }
                    {
                        let mut left = fake.running_polls.lock().unwrap();
                        if *left > 0 {
                            *left -= 1;
                            return axum::Json(json!({ "status": "running" })).into_response();
                        }
                    }
                    let end = fake.ends.lock().unwrap().get(&id).cloned();
                    let (status, body) = end.unwrap_or((StatusCode::OK, json!({ "status": "done" })));
                    (status, axum::Json(body)).into_response()
                })
                .post(|State(fake): State<Fake>, Query(q): Query<HashMap<String, String>>| async move {
                    if q.contains_key("cancel") {
                        fake.cancelled
                            .lock()
                            .unwrap()
                            .push(q.get("id").cloned().unwrap_or_default());
                    }
                    axum::Json(json!({}))
                }),
            )
            .with_state(fake);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        format!("http://{addr}")
    }

    fn server(base: &str, model: &str) -> AceServer {
        AceServer {
            base_url: base.into(),
            model: model.into(),
            tools: Default::default(),
        }
    }

    fn paths(fake: &Fake) -> Vec<String> {
        fake.posted
            .lock()
            .unwrap()
            .iter()
            .map(|(p, _)| p.clone())
            .collect()
    }

    #[tokio::test]
    async fn a_song_is_composed_then_the_composed_request_synthesized_and_kept() {
        let fake = Fake::default();
        *fake.running_polls.lock().unwrap() = 2;
        let ace = server(&serve(fake.clone()).await, "");
        let cancel = CancellationToken::new();
        let made = make_song(&ace, &args(json!({})), 7, &cancel, FAST)
            .await
            .unwrap();
        assert_eq!(paths(&fake), ["/lm", "/synth"]);
        let posted = fake.posted.lock().unwrap().clone();
        assert_eq!(posted[0].1["caption"], "lo-fi, piano");
        // The composed request goes on, audio codes and all, with no model
        // named when Settings names none.
        assert_eq!(
            posted[1].1["audio_codes"],
            composed_fixture()["audio_codes"]
        );
        assert_eq!(posted[1].1["output_format"], "mp3");
        assert!(posted[1].1.get("synth_model").is_none());
        // The song names the server's model, and what composing settled on.
        assert_eq!(made.model, "acestep-v15-xl-sft-Q8_0.gguf");
        let song = song_of(&made, &ace, (60, 7), "haruspex-audio://x".into());
        assert_eq!((song.seconds, song.bpm, song.seed), (15.0, Some(86.0), 42));
        assert_eq!(song.key.as_deref(), Some("C major"));

        // Kept from the multipart answer: the song, not its latent.
        let db = InstanceDb::open_in_memory();
        db.user().create_conversation("chat-1", "Chat").unwrap();
        let cache = crate::test_util::temp_dir("ace_song_cache");
        let stored = keep(
            &db.user(),
            &cache,
            &ace,
            &made.id,
            ("audio/mpeg", "Theme"),
            (Some("chat-1"), None),
        )
        .await
        .unwrap();
        let kept = crate::audio_cache::store::read_bytes(&db.user(), &cache, &stored.hash).unwrap();
        assert_eq!(kept, vec![7u8; 2048]);
    }

    #[tokio::test]
    async fn the_chosen_model_is_named_to_synthesis() {
        let fake = Fake::default();
        let ace = server(&serve(fake.clone()).await, "acestep-v15-xl-sft-Q8_0.gguf");
        let made = make_song(&ace, &args(json!({})), 7, &CancellationToken::new(), FAST)
            .await
            .unwrap();
        assert_eq!(made.model, "acestep-v15-xl-sft-Q8_0.gguf");
        let posted = fake.posted.lock().unwrap().clone();
        assert_eq!(posted[1].1["synth_model"], "acestep-v15-xl-sft-Q8_0.gguf");
    }

    #[tokio::test]
    async fn a_style_reference_goes_to_synthesis_as_its_ref_audio_part() {
        let fake = Fake::default();
        let ace = server(&serve(fake.clone()).await, "");
        let mut with_reference = args(json!({}));
        with_reference.reference = Some(super::super::music_source::Song {
            name: "voice.mp3".into(),
            bytes: b"ID3-the-voice".to_vec(),
            seconds: 20.0,
        });
        make_song(&ace, &with_reference, 7, &CancellationToken::new(), FAST)
            .await
            .unwrap();
        assert_eq!(paths(&fake), ["/lm", "/synth"]);
        let posted = fake.posted.lock().unwrap().clone();
        // Composing is plain JSON; the song goes with synthesis.
        assert_eq!(posted[0].1["caption"], "lo-fi, piano");
        let sent = posted[1].1.as_str().unwrap();
        assert!(
            sent.contains("name=\"ref_audio\"; filename=\"voice.mp3\""),
            "{sent}"
        );
        assert!(sent.contains("ID3-the-voice"), "{sent}");
        assert!(sent.contains("name=\"request\""), "{sent}");
        assert!(sent.contains("\"audio_codes\""), "{sent}");
    }

    #[tokio::test]
    async fn a_stopped_turn_cancels_the_job_in_flight_on_the_server() {
        let fake = Fake::default();
        *fake.running_polls.lock().unwrap() = 10_000;
        let ace = server(&serve(fake.clone()).await, "");
        let cancel = CancellationToken::new();
        let stop = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(50)).await;
            stop.cancel();
        });
        let err = make_song(&ace, &args(json!({})), 7, &cancel, FAST)
            .await
            .err()
            .unwrap();
        assert_eq!(err, "Cancelled.");
        for _ in 0..100 {
            if !fake.cancelled.lock().unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(*fake.cancelled.lock().unwrap(), ["lm-1"]);
    }

    #[tokio::test]
    async fn a_failure_says_which_stage_failed() {
        let fake = Fake::default();
        let failed = (StatusCode::OK, json!({ "status": "failed" }));
        fake.ends
            .lock()
            .unwrap()
            .insert("lm-1".into(), failed.clone());
        let ace = server(&serve(fake.clone()).await, "");
        let err = make_song(&ace, &args(json!({})), 7, &CancellationToken::new(), FAST)
            .await
            .err()
            .unwrap();
        assert_eq!(err, "ace-server: composing failed.");
        fake.ends.lock().unwrap().clear();
        fake.ends.lock().unwrap().insert("synth-1".into(), failed);
        let err = make_song(&ace, &args(json!({})), 7, &CancellationToken::new(), FAST)
            .await
            .err()
            .unwrap();
        assert_eq!(err, "ace-server: synthesis failed.");
    }

    #[tokio::test]
    async fn a_model_the_server_lacks_is_refused_before_any_job() {
        let fake = Fake::default();
        let base = serve(fake.clone()).await;
        let host = base.trim_start_matches("http://").to_string();
        let err = make_song(
            &server(&base, "gone.gguf"),
            &args(json!({})),
            7,
            &CancellationToken::new(),
            FAST,
        )
        .await
        .err()
        .unwrap();
        assert_eq!(
            err,
            format!("gone.gguf is not on {host} any more — Settings → Music generation.")
        );
        *fake.props.lock().unwrap() = Some(json!({ "models": { "dit": ["x.gguf"], "lm": [] } }));
        let err = make_song(
            &server(&base, ""),
            &args(json!({})),
            7,
            &CancellationToken::new(),
            FAST,
        )
        .await
        .err()
        .unwrap();
        assert_eq!(err, format!("{host} has no composing model loaded."));
        *fake.props.lock().unwrap() = Some(json!({ "version": "x" }));
        let err = make_song(
            &server(&base, ""),
            &args(json!({})),
            7,
            &CancellationToken::new(),
            FAST,
        )
        .await
        .err()
        .unwrap();
        assert_eq!(err, format!("{host} is not an ace-server."));
        assert!(fake.posted.lock().unwrap().is_empty());
        let err = make_song(
            &server("", ""),
            &args(json!({})),
            7,
            &CancellationToken::new(),
            FAST,
        )
        .await
        .err()
        .unwrap();
        assert_eq!(err, "No ace-server is set — Settings → Music generation.");
    }

    #[tokio::test]
    async fn a_404_for_a_job_the_server_no_longer_has_is_passed_on_at_once() {
        let fake = Fake::default();
        fake.ends.lock().unwrap().insert(
            "lm-1".into(),
            (StatusCode::NOT_FOUND, json!({ "error": "no such job" })),
        );
        let ace = server(&serve(fake.clone()).await, "");
        let err = make_song(&ace, &args(json!({})), 7, &CancellationToken::new(), FAST)
            .await
            .err()
            .unwrap();
        assert_eq!(err, "ace-server refused /job: no such job");
    }

    #[tokio::test]
    async fn a_jobs_repaint_goes_straight_to_synthesis_with_the_song() {
        let fake = Fake::default();
        let ace = server(&serve(fake.clone()).await, "");
        let db = InstanceDb::open_in_memory();
        let cache = crate::test_util::temp_dir("ace_job_cache");
        let source = crate::audio_cache::store::store_bytes(
            &db.user(),
            &cache,
            b"RIFF\0\0\0\0WAVE-source-song",
            "audio/wav",
            None,
            None,
        )
        .unwrap();
        let repaint = haruspex_core::job_media::Repaint {
            source_hash: source.hash.clone(),
            source_name: "bed.wav".into(),
            start: 30.0,
            end: 40.5,
        };
        let (hash, said) = make_job_song(
            &ace,
            &bed(Some(repaint)),
            (&db.user(), &cache),
            &CancellationToken::new(),
            FAST,
        )
        .await
        .unwrap();
        assert_eq!(said, None);
        assert_eq!(paths(&fake), ["/synth"]);
        let sent = fake.posted.lock().unwrap()[0]
            .1
            .as_str()
            .unwrap()
            .to_string();
        assert!(sent.contains("name=\"request\""), "{sent}");
        assert!(sent.contains("\"task_type\":\"repaint\""), "{sent}");
        assert!(
            sent.contains("name=\"audio\"; filename=\"bed.wav\""),
            "{sent}"
        );
        assert!(sent.contains("WAVE-source-song"), "{sent}");
        let kept = crate::audio_cache::store::read_bytes(&db.user(), &cache, &hash).unwrap();
        assert_eq!(kept, vec![7u8; 2048]);

        // A new bed is composed first, at the job's length.
        fake.posted.lock().unwrap().clear();
        let (_, said) = make_job_song(
            &ace,
            &bed(None),
            (&db.user(), &cache),
            &CancellationToken::new(),
            FAST,
        )
        .await
        .unwrap();
        assert_eq!(said, Some(15.0));
        let posted = fake.posted.lock().unwrap().clone();
        assert_eq!(posted[0].0, "/lm");
        assert_eq!(posted[0].1["duration"], 40.5);
        assert_eq!(posted[1].1["output_format"], "wav16");
    }
}
