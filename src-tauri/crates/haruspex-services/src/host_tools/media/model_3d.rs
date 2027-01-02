//! `generate_3d_model` and `rig_3d_model`: a textured 3D model from one
//! picture (TRELLIS.2), and a skeleton with skin weights for a model
//! (SkinTokens), both on a llama-toolchest server.
//!
//! Only Rust runs them, with a window or without one, and only for the Code
//! tab. One call is one job on toolchest's queue (`/v1/3d/jobs` or
//! `/v1/3d/rig/jobs`). The job is polled once a second until it ends; its
//! `.glb` is written into the project and the job is deleted from the server.
//! Stopping the turn or the task deletes the job.
//!
//! The models are the ones Settings → 3D generation keeps: `model3dModels`
//! and `rigModels` ([`super::toolchest_pick`]).

use std::path::{Path, PathBuf};
use std::time::Duration;

use haruspex_core::db::InstanceDb;
use haruspex_core::inference::CancellationToken;
use haruspex_core::job_model3d::MAX_MODEL3D_SEED as MAX_SEED;
use haruspex_core::tools::native::draw_texture::io::{named_path, readable, writable, write};
use haruspex_core::tools::native::model_3d_gen::{DEFAULT_FACES, DEFAULT_TEXTURE};
use haruspex_core::tools::{ToolExecContext, ToolOutput};
use serde_json::{json, Map, Value};

use super::music::{call_error, served_by, CallError, Server};
use super::sound::parse_seed;
use super::toolchest_job::{job_id, JobStatus, Polled, GONE};
use super::toolchest_pick::{call, Kind, Picked};
use super::{failed, owner_of, read_picture, trimmed, TurnMedia};
use crate::comfy::{FilePart, FormShape};
use crate::tasks::TaskPatch;

/// Where both lists are set.
pub const SECTION: &str = "Settings → 3D generation";

/// The models that make a 3D model from a picture.
pub const MODELS: Kind = Kind {
    setting: "model3dModels",
    section: SECTION,
    noun: "3D",
    listed: "3d",
};

/// The models that rig one.
pub const RIGS: Kind = Kind {
    setting: "rigModels",
    section: SECTION,
    noun: "rigging",
    listed: "rig",
};

pub(super) const MODEL_JOBS: &str = "/v1/3d/jobs";
pub(super) const RIG_JOBS: &str = "/v1/3d/rig/jobs";

/// How often a job is asked how it is doing.
pub(super) const POLL: Duration = Duration::from_secs(1);
/// Long enough to send a model of hundreds of MB, which the server reads
/// through before it answers.
const UPLOAD_TIMEOUT_MS: u64 = 10 * 60 * 1000;
const DOWNLOAD_TIMEOUT_MS: u64 = 10 * 60 * 1000;
const FACES: std::ops::RangeInclusive<u64> = 1_000..=500_000;
const RESOLUTIONS: [u64; 3] = [512, 1024, 1536];
const TEXTURES: [u64; 4] = [512, 1024, 2048, 4096];
const BONE_NAMES: [&str; 3] = ["mixamo", "godot", "none"];
/// The largest model sent to be rigged, when the server doesn't say.
const MAX_GLB_BYTES: u64 = 256 * 1024 * 1024;

/// Whether a 3D model maker is on, and whether a rigging model is.
pub fn on(db: &InstanceDb) -> (bool, bool) {
    (
        !MODELS.entries_on(db).is_empty(),
        !RIGS.entries_on(db).is_empty(),
    )
}

/// What both tools' calls say.
#[derive(Clone, Debug, PartialEq)]
struct Call {
    /// The picture, or the model to rig, as the call names it.
    input: String,
    /// Where the model goes, always ending `.glb`.
    path: String,
    overwrite: bool,
    /// The model to use by name; empty for the first that answers.
    model: String,
    /// The job's own fields, bar `model`.
    fields: Map<String, Value>,
}

/// A path as a GLB: `.glb` added when it has no extension; any other
/// extension is refused.
fn glb_path(path: &str) -> Result<String, String> {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    if name.is_empty() {
        return Err("path must name the .glb file to write.".into());
    }
    match name.rsplit_once('.') {
        None => Ok(format!("{path}.glb")),
        Some((_, ext)) if ext.eq_ignore_ascii_case("glb") => Ok(path.to_string()),
        Some(_) => Err("path must end in .glb.".into()),
    }
}

/// What both tools' arguments share; `input` is the argument that names what
/// the job works on.
fn parse_call(tool: &str, input: &str, args: &Value) -> Result<Call, String> {
    let named = trimmed(args.get(input));
    if named.is_empty() {
        return Err(format!("{tool} needs \"{input}\"."));
    }
    let path = trimmed(args.get("path"));
    if path.is_empty() {
        return Err(format!("{tool} needs a \"path\" to write."));
    }
    let mut fields = Map::new();
    match parse_seed(args.get("seed")) {
        Ok(None) => {}
        Ok(Some(seed)) if seed <= MAX_SEED => {
            fields.insert("seed".into(), json!(seed));
        }
        _ => return Err(format!("seed must be a whole number from 0 to {MAX_SEED}.")),
    }
    Ok(Call {
        input: named.to_string(),
        path: glb_path(path)?,
        overwrite: args.get("overwrite").and_then(Value::as_bool) == Some(true),
        model: trimmed(args.get("model")).to_string(),
        fields,
    })
}

/// The whole number argument `key`; models also send one as text.
fn whole(args: &Value, key: &str) -> Result<Option<u64>, String> {
    let wrong = || format!("{key} must be a whole number.");
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if s.trim().is_empty() => Ok(None),
        Some(Value::String(s)) => s.trim().parse().map(Some).map_err(|_| wrong()),
        Some(v) => v
            .as_f64()
            .filter(|n| *n >= 0.0 && n.fract() == 0.0)
            .map(|n| Some(n as u64))
            .ok_or_else(wrong),
    }
}

fn one_of(key: &str, value: u64, allowed: &[u64]) -> Result<u64, String> {
    if allowed.contains(&value) {
        return Ok(value);
    }
    let names: Vec<String> = allowed.iter().map(u64::to_string).collect();
    Err(format!("{key} must be one of {}.", names.join(", ")))
}

fn parse_generate(args: &Value) -> Result<Call, String> {
    let mut call = parse_call("generate_3d_model", "image", args)?;
    let faces = whole(args, "faces")?.unwrap_or(DEFAULT_FACES);
    if !FACES.contains(&faces) {
        return Err(format!(
            "faces must be from {} to {}.",
            FACES.start(),
            FACES.end()
        ));
    }
    let texture = whole(args, "texture_size")?.unwrap_or(DEFAULT_TEXTURE);
    call.fields.insert("faces".into(), json!(faces));
    call.fields.insert(
        "texture_size".into(),
        json!(one_of("texture_size", texture, &TEXTURES)?),
    );
    let bumps = args.get("normal_map").and_then(Value::as_bool);
    call.fields
        .insert("normal_map".into(), json!(bumps.unwrap_or(true)));
    // Left out, the server takes 1024, or the most its instance can do.
    if let Some(resolution) = whole(args, "resolution")? {
        call.fields.insert(
            "resolution".into(),
            json!(one_of("resolution", resolution, &RESOLUTIONS)?),
        );
    }
    Ok(call)
}

fn parse_rig(args: &Value) -> Result<Call, String> {
    let mut call = parse_call("rig_3d_model", "source", args)?;
    if !call.input.to_ascii_lowercase().ends_with(".glb") {
        return Err("source must be a .glb file.".into());
    }
    let bones = match trimmed(args.get("bone_names")) {
        "" => "mixamo",
        named => named,
    };
    if !BONE_NAMES.contains(&bones) {
        return Err(format!(
            "bone_names must be one of {}.",
            BONE_NAMES.join(", ")
        ));
    }
    call.fields.insert("bone_names".into(), json!(bones));
    Ok(call)
}

/// Lower a resolution past what the chosen instance takes, with a note: it
/// would refuse the job.
fn fit_resolution(fields: &mut Map<String, Value>, instance: &Value) -> Option<String> {
    let most = instance
        .pointer("/meta/max_resolution")
        .and_then(Value::as_u64)?;
    let asked = fields.get("resolution").and_then(Value::as_u64)?;
    if asked <= most {
        return None;
    }
    fields.insert("resolution".into(), json!(most));
    Some(format!(
        "Resolution set to {most}, the most {} takes.",
        trimmed(instance.get("id"))
    ))
}

/// A 3D or rig job, as toolchest has it.
#[derive(Clone, Debug, Default)]
pub(super) struct Job {
    id: String,
    status: JobStatus,
    phase: String,
    /// While queued, the jobs ahead of this one.
    ahead: u64,
    /// The whole answer, for what a finished job says of its model.
    json: Value,
}

fn read_job(v: &Value) -> Option<Job> {
    Some(Job {
        id: job_id(v)?,
        status: JobStatus::of(v),
        phase: trimmed(v.get("phase")).to_string(),
        ahead: v.get("queue_position").and_then(Value::as_u64).unwrap_or(0),
        json: v.clone(),
    })
}

/// What a job in flight is doing.
pub(super) fn phase_line(job: &Job) -> String {
    if job.status == JobStatus::Queued || job.phase == "queued" {
        return if job.ahead > 0 {
            format!("Queued ({} ahead)", job.ahead)
        } else {
            "Queued".into()
        };
    }
    match job.phase.as_str() {
        "starting" => "Starting the model",
        "preparing" => "Cutting out the picture",
        "structure" => "Finding the rough shape",
        "shape" => "Building the shape",
        "texture" => "Painting the texture",
        "rigging" => "Making the skeleton",
        "finishing" => "Finishing the model",
        _ => "Making",
    }
    .into()
}

/// A job's progress on its task's card.
fn progress_patch(job: &Job) -> TaskPatch {
    TaskPatch {
        phase: Some(phase_line(job).to_lowercase()),
        ..TaskPatch::default()
    }
}

/// What a server is asked for.
pub(super) struct Order {
    /// `MODEL_JOBS` or `RIG_JOBS`.
    pub route: &'static str,
    /// The picture, or the model to rig.
    pub upload: FilePart,
    /// The job's own fields, bar `model`.
    pub fields: Map<String, Value>,
}

/// Everything one tool call's work needs, settled before it starts.
struct Work {
    call: Call,
    order: Order,
    /// Where the model goes, resolved.
    file: PathBuf,
    /// The same as the answer names it.
    named: String,
}

/// What was made.
pub(super) struct Made {
    /// The finished job, as the server tells it.
    pub job: Value,
    /// The model, a GLB.
    pub glb: Vec<u8>,
    pub served_by: String,
    notes: Vec<String>,
}

/// Send the job's file and fields; the job. A stopped call drops the upload.
async fn create(
    server: &Server,
    order: &Order,
    fields: Map<String, Value>,
    cancel: &CancellationToken,
) -> Result<Job, String> {
    let mut request = server.request("POST", order.route, Some(Value::Object(fields)));
    request.timeout_ms = UPLOAD_TIMEOUT_MS;
    let id = uuid::Uuid::new_v4().to_string();
    request.id = Some(id.clone());
    let part = FilePart {
        field: order.upload.field.clone(),
        filename: order.upload.filename.clone(),
        bytes: order.upload.bytes.clone(),
    };
    let sent = crate::comfy::upload_json(
        request,
        crate::toolchest::TOOLCHEST,
        vec![part],
        FormShape::Fields,
    );
    let created = tokio::select! {
        _ = cancel.cancelled() => {
            crate::comfy::comfy_cancel(id);
            return Err("Cancelled.".into());
        }
        sent = sent => sent.map_err(|e| call_error(e, order.route).message())?,
    };
    read_job(&created).ok_or_else(|| "llama-toolchest made no job.".into())
}

/// Follow `job` until it ends, telling `on` of each answer. A stopped turn or
/// task deletes it.
async fn follow(
    server: &Server,
    route: &str,
    job: Job,
    cancel: &CancellationToken,
    every: Duration,
    on: &(dyn Fn(&Job) + Send + Sync),
) -> Result<Job, String> {
    use super::toolchest_job::{follow, job_route, stop_job};
    follow(
        job,
        cancel,
        every,
        |job| !job.status.ended(),
        |job| {
            let path = job_route(route, &job.id);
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
                on(job);
            }
            Ok(())
        },
        |job| {
            stop_job(server, &job_route(route, &job.id));
            "Cancelled.".into()
        },
    )
    .await
}

/// The finished job's model file.
async fn download(
    server: &Server,
    route: &str,
    job: &Job,
    cancel: &CancellationToken,
) -> Result<Vec<u8>, String> {
    let path = trimmed(job.json.get("model_url"));
    let path = if path.starts_with('/') {
        path.to_string()
    } else {
        format!("{}/model", super::toolchest_job::job_route(route, &job.id))
    };
    let mut request = server.request("GET", &path, None);
    request.timeout_ms = DOWNLOAD_TIMEOUT_MS;
    let bytes = tokio::select! {
        _ = cancel.cancelled() => return Err("Cancelled.".into()),
        got = crate::toolchest::toolchest_raw(request) => {
            got.map_err(|e| call_error(e, &path).message())?
        }
    };
    if !is_glb(&bytes) {
        return Err("llama-toolchest gave no model.".into());
    }
    Ok(bytes)
}

fn is_glb(bytes: &[u8]) -> bool {
    bytes.starts_with(b"glTF")
}

/// Have `picked` make what `order` asks for, asking how it is doing every
/// `every`. The job is deleted from the server, however it ended.
pub(super) async fn make_on(
    picked: &Picked,
    order: &Order,
    cancel: &CancellationToken,
    every: Duration,
    on: &(dyn Fn(&Job) + Send + Sync),
) -> Result<Made, String> {
    let server = &picked.server;
    let mut fields = order.fields.clone();
    let notes = fit_resolution(&mut fields, &picked.instance);
    fields.insert("model".into(), json!(trimmed(picked.instance.get("id"))));

    let job = create(server, order, fields, cancel).await?;
    on(&job);
    let job = follow(server, order.route, job, cancel, every, on).await?;
    let gone = super::toolchest_job::job_route(order.route, &job.id);
    let glb = match job.status {
        JobStatus::Succeeded => download(server, order.route, &job, cancel).await,
        JobStatus::Cancelled => Err("Cancelled.".into()),
        _ => Err(format!(
            "llama-toolchest: {}",
            match trimmed(job.json.get("error")) {
                "" => "the job failed",
                why => why,
            }
        )),
    };
    super::toolchest_job::remove_job(server, &gone);
    Ok(Made {
        glb: glb?,
        job: job.json,
        served_by: served_by(server),
        notes: notes.into_iter().collect(),
    })
}

/// Write the model, unless something else was written there meanwhile.
async fn save(ctx: &ToolExecContext, work: &Work, bytes: &[u8]) -> Result<(), String> {
    if !work.call.overwrite && work.file.exists() {
        return Err(format!(
            "{} was written by something else while the model was made.",
            work.named
        ));
    }
    write(ctx, &work.file, bytes).await
}

/// `14694` as `14,694`.
fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// "14,694 triangles, 34 bones, 6.2 MB", as the answer and the card say.
fn facts(made: &Made) -> Vec<String> {
    let count = |key: &str| made.job.get(key).and_then(Value::as_u64);
    let mut facts = Vec::new();
    if let Some(n) = count("triangles") {
        facts.push(format!("{} triangles", thousands(n)));
    }
    if let Some(n) = count("joints") {
        facts.push(format!("{n} bones"));
    }
    facts.push(format!("{:.1} MB", made.glb.len() as f64 / 1e6));
    facts
}

/// The answer for a finished model.
fn answer(made: &Made, work: &Work) -> String {
    let mut all = facts(made);
    if let Some(n) = made.job.get("resolution").and_then(Value::as_u64) {
        all.push(format!("resolution {n}"));
    }
    if let Some(n) = made.job.get("seed").and_then(Value::as_u64) {
        all.push(format!("seed {n}"));
    }
    all.push(format!("backend: {}", made.served_by));
    let mut lines = vec![format!("Wrote {} ({}).", work.named, all.join(", "))];
    if work.order.route == RIG_JOBS {
        lines.push(match trimmed(made.job.get("skeleton")) {
            "humanoid" => match trimmed(made.job.get("bone_names")) {
                "none" => {
                    "The skeleton is human-like; its bones are named bone_0, bone_1, …".into()
                }
                names => format!(
                    "The skeleton is human-like, and its main bones have {} names.",
                    if names == "godot" { "Godot" } else { "Mixamo" }
                ),
            },
            _ => "The skeleton isn't human-like: its bones are named bone_0, bone_1, …".into(),
        });
    }
    lines.extend(made.notes.iter().cloned());
    lines.join(" ")
}

/// Run `work` on `picked` and write the model; what was made.
async fn make_and_save(
    picked: &Picked,
    work: &Work,
    ctx: &ToolExecContext,
    cancel: &CancellationToken,
    every: Duration,
    on: &(dyn Fn(&Job) + Send + Sync),
) -> Result<Made, String> {
    let made = make_on(picked, &work.order, cancel, every, on).await?;
    save(ctx, work, &made.glb).await?;
    Ok(made)
}

/// Pick a model of `kind`, run `work` on it and write the model.
async fn make(
    media: &TurnMedia,
    kind: &Kind,
    work: &Work,
    ctx: &ToolExecContext,
    cancel: &CancellationToken,
    on: &(dyn Fn(&Job) + Send + Sync),
) -> Result<Made, String> {
    let named = Some(work.call.model.as_str()).filter(|m| !m.is_empty());
    let picked = kind.pick(&media.db, named).await?;
    make_and_save(&picked, work, ctx, cancel, POLL, on).await
}

/// The model `source` names, read to be rigged.
fn read_glb(source: &str, workdir: Option<&Path>, out: &Path) -> Result<FilePart, String> {
    let file = readable(source, workdir)?;
    let same = match (file.canonicalize(), out.canonicalize()) {
        (Ok(file), Ok(out)) => file == out,
        _ => file == out,
    };
    if same {
        return Err(
            "path is the source itself. Choose another name, so the model without bones stays."
                .into(),
        );
    }
    let read = |e: std::io::Error| format!("Could not read {source}: {e}");
    if std::fs::metadata(&file).map_err(read)?.len() > MAX_GLB_BYTES {
        return Err(format!("{source} is over {} MB.", MAX_GLB_BYTES >> 20));
    }
    let bytes = std::fs::read(&file).map_err(read)?;
    if !is_glb(&bytes) {
        return Err(format!("{source} is not a GLB file."));
    }
    Ok(FilePart {
        field: "file".into(),
        filename: "model.glb".into(),
        bytes,
    })
}

/// Settle the call's files before any minutes of work start.
fn prepare(
    media: &TurnMedia,
    route: &'static str,
    args: &Value,
    ctx: &ToolExecContext,
) -> Result<Work, String> {
    let mut call = if route == RIG_JOBS {
        parse_rig(args)?
    } else {
        parse_generate(args)?
    };
    let workdir = ctx.workdir.as_deref();
    let file = writable(&call.path, workdir, call.overwrite)?;
    let upload = if route == RIG_JOBS {
        read_glb(&call.input, workdir, &file)?
    } else {
        let dir = media.host.image_dir()?;
        let picture = read_picture(&call.input, "image", ctx, &media.user, &dir)?;
        FilePart {
            field: "image".into(),
            filename: picture.name,
            bytes: picture.bytes,
        }
    };
    Ok(Work {
        named: named_path(&call.path, workdir),
        order: Order {
            route,
            upload,
            fields: std::mem::take(&mut call.fields),
        },
        call,
        file,
    })
}

/// `generate_3d_model`.
pub async fn generate(media: &TurnMedia, args: &Value, ctx: &ToolExecContext) -> ToolOutput {
    run(media, (&MODELS, MODEL_JOBS), args, ctx).await
}

/// `rig_3d_model`.
pub async fn rig(media: &TurnMedia, args: &Value, ctx: &ToolExecContext) -> ToolOutput {
    run(media, (&RIGS, RIG_JOBS), args, ctx).await
}

async fn run(
    media: &TurnMedia,
    (kind, route): (&'static Kind, &'static str),
    args: &Value,
    ctx: &ToolExecContext,
) -> ToolOutput {
    let work = match prepare(media, route, args, ctx) {
        Ok(work) => work,
        Err(e) => return failed(e),
    };
    if super::background::asked(args) {
        let owner = owner_of(ctx);
        let place = super::background::place(&media.host, (owner.0.as_deref(), owner.1.as_deref()));
        if let Some(place) = place {
            return start_task(media, kind, work, ctx, place);
        }
    }
    let on = |job: &Job| crate::host_tools::progress::set_phase(&phase_line(job));
    let making = make(media, kind, &work, ctx, &ctx.cancel, &on);
    match crate::host_tools::progress::ticking("Making", making).await {
        Ok(made) => ToolOutput::ok(answer(&made, &work)),
        Err(e) => failed(format!("Could not make it: {e}")),
    }
}

/// Record a `model3d` task and make the model in the background; the start's
/// answer, with the task's card.
fn start_task(
    media: &TurnMedia,
    kind: &'static Kind,
    work: Work,
    ctx: &ToolExecContext,
    (key, tasks): (String, crate::tasks::BackgroundTasks),
) -> ToolOutput {
    let spec = json!({
        "request": work.order.fields,
        "input": work.call.input,
        "model": work.call.model,
        "save": [work.named],
        "codeSessionId": ctx.session_id,
    });
    let file = work.call.path.rsplit(['/', '\\']).next().unwrap_or("");
    let label = if work.order.route == RIG_JOBS {
        format!("Rigging {file}")
    } else {
        format!("Making {file}")
    };
    let (media, ctx) = (media.clone(), ctx.clone());
    let task = super::background::start(
        &tasks,
        crate::tasks::TaskKind::Model3d,
        &key,
        &label,
        spec,
        move |run| async move {
            let on = |job: &Job| run.patch(progress_patch(job));
            let made = make(&media, kind, &work, &ctx, &run.cancel, &on).await?;
            Ok::<_, String>(task_result(&made, &work))
        },
    );
    super::background::started_output(&task, started_text(&task.id))
}

/// What a background start answers.
fn started_text(task_id: &str) -> String {
    format!(
        "Started in the background (task {task_id}). You'll get a notification turn here when \
         the file is written — do NOT poll for it; continue with other work or wrap up."
    )
}

/// A finished task's result: the answer its notice carries, and what its
/// card shows.
fn task_result(made: &Made, work: &Work) -> Value {
    json!({
        "answer": answer(made, work),
        "path": work.named,
        "facts": facts(made).join(", "),
        "servedBy": made.served_by,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::Bytes,
        extract::State,
        routing::{get, post},
        Json, Router,
    };
    use std::sync::{Arc, Mutex};

    #[test]
    fn a_picture_call_gets_a_game_models_defaults() {
        let call = parse_generate(&json!({ "image": " ref.png ", "path": "models/orc" })).unwrap();
        assert_eq!(
            (call.input.as_str(), call.path.as_str()),
            ("ref.png", "models/orc.glb")
        );
        // The server picks the resolution its instance can do.
        assert_eq!(
            Value::Object(call.fields),
            json!({ "faces": 15000, "texture_size": 1024, "normal_map": true })
        );
        let call = parse_generate(&json!({
            "image": "ref.png", "path": "orc.glb", "faces": "5000", "resolution": 512.0,
            "texture_size": 2048, "normal_map": false, "seed": "7"
        }))
        .unwrap();
        assert_eq!(
            Value::Object(call.fields),
            json!({ "faces": 5000, "texture_size": 2048, "normal_map": false, "seed": 7,
                    "resolution": 512 })
        );
    }

    #[test]
    fn a_call_the_server_would_refuse_says_why() {
        let with = |key: &str, value: Value| {
            let mut args = json!({ "image": "ref.png", "path": "orc.glb" });
            args[key] = value;
            parse_generate(&args).unwrap_err()
        };
        assert_eq!(
            with("faces", json!(10)),
            "faces must be from 1000 to 500000."
        );
        assert_eq!(
            with("resolution", json!(2048)),
            "resolution must be one of 512, 1024, 1536."
        );
        assert_eq!(
            with("faces", json!("many")),
            "faces must be a whole number."
        );
        assert_eq!(with("path", json!("orc.fbx")), "path must end in .glb.");
        assert_eq!(
            with("image", json!("")),
            "generate_3d_model needs \"image\"."
        );
        for seed in [json!(-1), json!(u32::MAX)] {
            assert_eq!(
                with("seed", seed),
                "seed must be a whole number from 0 to 2147483647."
            );
        }

        let rig = |bones: &str| {
            parse_rig(&json!({ "source": "orc.glb", "path": "orc-rig.glb", "bone_names": bones }))
        };
        assert_eq!(rig("").unwrap().fields["bone_names"], "mixamo");
        assert_eq!(rig("godot").unwrap().fields["bone_names"], "godot");
        assert_eq!(
            rig("unity").unwrap_err(),
            "bone_names must be one of mixamo, godot, none."
        );
        assert!(parse_rig(&json!({ "source": "orc.js", "path": "o.glb" })).is_err());
    }

    #[test]
    fn a_resolution_past_the_instances_is_lowered() {
        let instance = json!({ "id": "trellis", "meta": { "max_resolution": 1024 } });
        let mut fields = json!({ "resolution": 1536 }).as_object().unwrap().clone();
        assert_eq!(
            fit_resolution(&mut fields, &instance).as_deref(),
            Some("Resolution set to 1024, the most trellis takes.")
        );
        assert_eq!(fields["resolution"], 1024);
        assert_eq!(fit_resolution(&mut fields, &instance), None);
    }

    #[test]
    fn a_model_is_never_rigged_over_itself() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("orc.glb");
        std::fs::write(&file, b"glTF....").unwrap();
        let read = |source: &str, out: &str| {
            read_glb(source, Some(dir.path()), &dir.path().join(out)).map(|p| p.bytes)
        };
        assert_eq!(read("orc.glb", "orc-rig.glb").unwrap(), b"glTF....");
        assert!(read("./orc.glb", "orc.glb")
            .unwrap_err()
            .contains("source itself"));
        assert!(read("gone.glb", "new.glb")
            .unwrap_err()
            .starts_with("Could not read gone.glb"));
        std::fs::write(dir.path().join("text.glb"), "hello").unwrap();
        assert_eq!(
            read("text.glb", "new.glb").unwrap_err(),
            "text.glb is not a GLB file."
        );
    }

    #[test]
    fn numbers_read_in_thousands() {
        assert_eq!(thousands(7), "7");
        assert_eq!(thousands(14694), "14,694");
        assert_eq!(thousands(1_234_567), "1,234,567");
    }

    type Seen = Arc<Mutex<Vec<String>>>;

    /// A toolchest whose rig job answers `last` on its second poll. What it
    /// was asked, with a job's form as text.
    async fn serve(last: Value) -> (Seen, String) {
        let seen: Seen = Arc::default();
        let polls = Arc::new(Mutex::new(0));
        let app = Router::new()
            .route(
                "/v1/3d/rig/jobs",
                post(|State(seen): State<Seen>, body: Bytes| async move {
                    let body = String::from_utf8_lossy(&body).into_owned();
                    seen.lock().unwrap().push(body);
                    Json(json!({ "id": "r1", "status": "queued", "queue_position": 2 }))
                }),
            )
            .route(
                "/v1/3d/rig/jobs/{id}",
                get(move || async move {
                    let mut n = polls.lock().unwrap();
                    *n += 1;
                    Json(if *n > 1 {
                        last.clone()
                    } else {
                        json!({ "id": "r1", "status": "running", "phase": "rigging" })
                    })
                })
                .delete(|State(seen): State<Seen>| async move {
                    seen.lock().unwrap().push("deleted".into());
                }),
            )
            .route(
                "/v1/3d/rig/jobs/{id}/model",
                get(|| async { b"glTF-rigged".to_vec() }),
            )
            .with_state(seen.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (seen, format!("http://{addr}"))
    }

    /// A Code turn's context in `dir`.
    fn ctx(dir: &Path) -> ToolExecContext {
        use haruspex_core::tools::{
            HeadlessInteractionDelegate, NoopScreenCaptureService, ToolModeProfile,
        };
        ToolExecContext {
            descriptor: None,
            user_images: Vec::new(),
            user_audio: Vec::new(),
            skills: None,
            session_id: "model-3d-test".into(),
            turn_id: "t".into(),
            profile: ToolModeProfile::Code,
            pty_session: None,
            deep_research: false,
            read_only: false,
            workdir: Some(dir.to_path_buf()),
            db: None,
            user_db: None,
            user_paths: None,
            bus: haruspex_core::events::EventBus::default(),
            redactor: haruspex_core::secrets::SecretRedactor::new(),
            screen: Arc::new(NoopScreenCaptureService),
            interaction: Arc::new(HeadlessInteractionDelegate),
            external: None,
            cancel: CancellationToken::new(),
        }
    }

    /// Rig a model on `base`, into `dir`: what was made, and each phase said.
    async fn rig_on(base: String, dir: &Path) -> (Result<String, String>, Vec<String>) {
        let call = parse_rig(&json!({ "source": "orc.glb", "path": "out/orc-rig.glb", "seed": 3 }))
            .unwrap();
        let work = Work {
            order: Order {
                route: RIG_JOBS,
                upload: FilePart {
                    field: "file".into(),
                    filename: "model.glb".into(),
                    bytes: b"glTF-plain".to_vec(),
                },
                fields: call.fields.clone(),
            },
            call,
            file: dir.join("out/orc-rig.glb"),
            named: "out/orc-rig.glb".into(),
        };
        let picked = Picked {
            entry: Default::default(),
            server: Server {
                base_url: base,
                api_key: String::new(),
            },
            instance: json!({ "id": "skintokens" }),
        };
        let ctx = ctx(dir);
        let phases = Mutex::new(Vec::new());
        let on = |job: &Job| phases.lock().unwrap().push(phase_line(job));
        let cancel = CancellationToken::new();
        let every = Duration::from_millis(1);
        let made = make_and_save(&picked, &work, &ctx, &cancel, every, &on).await;
        let answered = made.map(|made| answer(&made, &work));
        let phases = phases.into_inner().unwrap();
        (answered, phases)
    }

    #[tokio::test]
    async fn a_model_is_sent_followed_and_written_and_its_job_deleted() {
        let (seen, base) = serve(json!({
            "id": "r1", "status": "succeeded", "seed": 3, "joints": 34, "triangles": 14694,
            "skeleton": "humanoid", "bone_names": "mixamo",
            "model_url": "/v1/3d/rig/jobs/r1/model"
        }))
        .await;
        let dir = tempfile::tempdir().unwrap();
        let host = base.trim_start_matches("http://").to_string();
        let (made, phases) = rig_on(base, dir.path()).await;
        assert_eq!(
            made.unwrap(),
            format!(
                "Wrote out/orc-rig.glb (14,694 triangles, 34 bones, 0.0 MB, seed 3, backend: \
                 llama-toolchest at {host}). The skeleton is human-like, and its main bones have \
                 Mixamo names."
            )
        );
        assert_eq!(phases[..2], ["Queued (2 ahead)", "Making the skeleton"]);
        let written = std::fs::read(dir.path().join("out/orc-rig.glb")).unwrap();
        assert_eq!(written, b"glTF-rigged");

        tokio::time::sleep(Duration::from_millis(100)).await;
        let seen = seen.lock().unwrap().clone();
        for part in [
            "name=\"file\"",
            "glTF-plain",
            "name=\"model\"",
            "skintokens",
        ] {
            assert!(seen[0].contains(part), "{part} in {}", seen[0]);
        }
        assert_eq!(seen[1], "deleted");
    }

    #[tokio::test]
    async fn a_failed_job_says_why_and_writes_nothing() {
        let (_, base) =
            serve(json!({ "id": "r1", "status": "failed", "error": "out of memory" })).await;
        let dir = tempfile::tempdir().unwrap();
        let (made, _) = rig_on(base, dir.path()).await;
        assert_eq!(made.unwrap_err(), "llama-toolchest: out of memory");
        assert!(!dir.path().join("out/orc-rig.glb").exists());
    }
}
