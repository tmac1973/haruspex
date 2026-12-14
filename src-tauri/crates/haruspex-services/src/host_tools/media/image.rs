//! `generate_image` with no window.
//!
//! The rules, the request and the answer are the window tool's
//! (`src/lib/agent/tools/image-gen.ts`, `src/lib/image/route.ts`): the image
//! models of Settings → Image generation are tried in the user's order, and
//! the picture is kept in the image cache. This module routes and speaks to
//! llama-toolchest (`src/lib/image/toolchest/`: a job on the server's queue
//! where its build has them, `/v1/images/jobs`, one blocking request where it
//! has not); Lemonade, the bundled engine, OpenRouter and ComfyUI have
//! modules of their own.
//!
//! What differs, because nobody is there:
//!
//! - nobody watches progress, so ComfyUI is polled rather than followed over
//!   its WebSocket;
//! - `background` is not honoured: the call waits for its picture;
//! - the answer never says the picture is attached, since a tool here cannot
//!   tell whether the model sees. A model that does is still handed it.

use std::time::Duration;

use base64::Engine;
use haruspex_core::inference::CancellationToken;
use haruspex_core::job_images::{
    EditPicture, ImageCapabilities, ImageErrorKind, LoraRef, SamplerSettings,
};
use haruspex_core::tools::{ModelImage, ToolExecContext, ToolOutput};
use serde_json::{json, Value};

use super::music::{call_error, served_by, CallError, Server};
use super::MediaHost;
use super::{
    api_key, cache_url, failed, owner_of, prepare_save, save_image_in, saved_line, setting,
    trimmed, TurnMedia,
};
use haruspex_core::db::{InstanceDb, UserDb};

/// The image backend this module speaks to.
pub const TOOLCHEST: &str = "llama-toolchest";

pub const SECTION: &str = "Settings → Image generation";
pub const MODELS_ROUTE: &str = "/v1/models";
const GENERATE_ROUTE: &str = "/v1/images/generations";
const JOBS_ROUTE: &str = "/v1/images/jobs";
/// The blocking edit form, for a build without edit jobs.
const EDITS_ROUTE: &str = "/v1/images/edits";
/// The blocking route waits through the queue and the render.
const SYNC_TIMEOUT_MS: u64 = 900_000;
/// sd-server fails above about this many characters of parameters.
pub const MAX_EXTRAS_CHARS: usize = 20_000;
/// The strength Ming's clear canvas is started at (`CLEAR_START_STRENGTH`).
const CLEAR_START_STRENGTH: &str = "0.9";
/// How often a job is asked how it is doing.
const POLL: Duration = Duration::from_secs(1);
/// Polls that may fail in a row before the job is given up on.
const MAX_FAILED_POLLS: u32 = 20;

pub const NOT_SET_UP: &str =
    "Image generation is not set up. The user can add an image model in Settings → Image generation.";
const NEEDS_WINDOW: &str = "it needs the Haruspex window open on this computer";
const BLANK_NOTE: &str = "It came out blank, one flat colour with nothing in it: the model failed even though the server said it was done. Try again with another seed, or another model.";
const NO_ALPHA_NOTE: &str = "No part of it is transparent: the background is solid, and a checkerboard in it is painted, not real transparency. Say so to the user rather than using it as a cutout.";

fn job_route(id: &str) -> String {
    format!("{JOBS_ROUTE}/{}", urlencoding::encode(id))
}

/// Whether an image model on `backend` can be run from here.
pub fn runs_here(backend: &str) -> bool {
    [
        TOOLCHEST,
        super::image_lemonade::LEMONADE,
        super::image_local::LOCAL,
        super::image_openrouter::OPENROUTER,
        super::image_comfy::COMFYUI,
    ]
    .contains(&backend)
}

/// One image model of Settings → Image generation (`ImageModelEntry`).
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Entry {
    /// Its id in the list, which a probe's answer is kept under.
    pub id: String,
    pub name: String,
    pub backend: String,
    pub url: String,
    pub key_id: String,
    /// The key's value, read just before a call (`with_keys`): never printed.
    pub api_key: String,
    pub model: String,
    pub disabled: bool,
    /// Whether it makes transparent pictures, once a probe has said.
    pub transparency: Option<bool>,
    /// Whether it upscales with its own server's upscaler, once a probe has said.
    pub upscale: Option<bool>,
    /// Whether it grows a picture past its edges, once a probe has said.
    pub inpaint: Option<bool>,
    /// All a probe said it can do (`caps`), once one has.
    pub caps: Option<ImageCapabilities>,
    /// A ComfyUI entry's own workflow and its field map (`options`), when set.
    pub workflow_path: String,
    pub field_map_path: String,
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

/// Every image model in Settings, in the user's order, turned off or not.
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
            disabled: entry.get("disabled").and_then(Value::as_bool) == Some(true),
            workflow_path: text(entry.get("options").unwrap_or(&Value::Null), "workflowPath"),
            field_map_path: text(entry.get("options").unwrap_or(&Value::Null), "fieldMapPath"),
            transparency: entry
                .get("caps")
                .filter(|caps| caps.is_object())
                .map(|caps| caps.get("transparency").and_then(Value::as_bool) == Some(true)),
            upscale: entry
                .get("caps")
                .filter(|caps| caps.is_object())
                .map(|caps| caps.get("upscale").and_then(Value::as_bool) == Some(true)),
            inpaint: entry
                .get("caps")
                .filter(|caps| caps.is_object())
                .map(|caps| caps.get("inpaint").and_then(Value::as_bool) == Some(true)),
            caps: entry
                .get("caps")
                .filter(|caps| caps.is_object())
                .map(caps_of),
        })
        .collect()
}

/// Saved capabilities (`ImageBackendCapabilities`), as far as a job reads them.
fn caps_of(caps: &Value) -> ImageCapabilities {
    let flag = |key: &str| caps.get(key).and_then(Value::as_bool) == Some(true);
    let count = |key: &str| {
        caps.get(key)
            .and_then(Value::as_u64)
            .map(|n| u32::try_from(n).unwrap_or(u32::MAX))
    };
    let loras = flag("loras");
    let edit = flag("edit");
    ImageCapabilities {
        transparency: flag("transparency"),
        seamless_tiling: flag("seamlessTiling"),
        loras,
        max_loras: if loras {
            count("maxLoras").unwrap_or(0)
        } else {
            0
        },
        edit,
        // Absent means one (`maxEditImages`).
        max_edit_images: if edit {
            count("maxEditImages").unwrap_or(1)
        } else {
            0
        },
    }
}

/// The backends of the image models that are on.
pub fn backends_on(db: &InstanceDb) -> Vec<String> {
    read_entries(setting(db, "imageModels").as_ref())
        .into_iter()
        .filter(|entry| !entry.disabled)
        .map(|entry| entry.backend)
        .collect()
}

/// What a call asked for.
#[derive(Clone, Debug, PartialEq)]
pub struct ImageArgs {
    pub prompt: String,
    pub width: u32,
    pub height: u32,
    pub transparent: bool,
    pub path: String,
    pub overwrite: bool,
    /// The image model the call named, if it named one.
    pub model: String,
    /// What to keep out of the picture; empty for none. Only a job sends one.
    pub negative_prompt: String,
    /// The checkpoint to draw with, where the backend takes one (ComfyUI);
    /// empty for the entry's own.
    pub checkpoint: String,
    /// The sampler to run; `None` for the model's own.
    pub sampler: Option<SamplerSettings>,
    pub loras: Vec<LoraRef>,
    /// An edge-wrapping picture (terrain textures).
    pub seamless: bool,
    /// The pictures to edit; empty for a drawing.
    pub edit: Vec<EditPicture>,
    /// An edit's mask, a PNG white where it may change (`ImageEdit.mask`).
    /// A backend that takes one is sent it; the edit is held to it after.
    pub mask: Option<Vec<u8>>,
    /// Grow a picture past its edges (`ImageRequest.inpaint`): the canvas
    /// to paint on and the mask over what to paint. Not with `edit`.
    pub inpaint: Option<Inpaint>,
}

/// An inpaint's canvas and mask, both PNG.
#[derive(Clone, Debug, PartialEq)]
pub struct Inpaint {
    pub canvas: Vec<u8>,
    pub mask: Vec<u8>,
}

/// The size of a shape: square unless the call says wide or tall.
fn size_of(shape: Option<&Value>) -> (u32, u32) {
    let shape = shape.and_then(Value::as_str).unwrap_or("").to_lowercase();
    if shape.starts_with("land") || shape == "wide" {
        (1344, 768)
    } else if shape.starts_with("port") || shape == "tall" {
        (768, 1344)
    } else {
        (1024, 1024)
    }
}

/// Alt text from the prompt: its first eight words.
pub fn alt_of(prompt: &str) -> String {
    let words = prompt
        .replace(['[', ']', '(', ')'], "")
        .split_whitespace()
        .take(8)
        .collect::<Vec<_>>()
        .join(" ");
    if words.is_empty() {
        "generated image".to_string()
    } else {
        words
    }
}

/// Parse the arguments, or say what is wrong.
pub fn parse_args(args: &Value) -> Result<ImageArgs, String> {
    let prompt = trimmed(args.get("prompt"));
    if prompt.is_empty() {
        return Err("generate_image needs a \"prompt\".".into());
    }
    let path = trimmed(args.get("path"));
    if !path.is_empty() && !path.to_lowercase().ends_with(".png") {
        return Err("path must end in .png.".into());
    }
    let (width, height) = size_of(args.get("shape"));
    Ok(ImageArgs {
        prompt: prompt.to_string(),
        width,
        height,
        transparent: args.get("transparent").and_then(Value::as_bool) == Some(true),
        path: path.to_string(),
        overwrite: args.get("overwrite").and_then(Value::as_bool) == Some(true),
        model: trimmed(args.get("model")).to_string(),
        negative_prompt: String::new(),
        checkpoint: String::new(),
        sampler: None,
        loras: Vec::new(),
        seamless: false,
        edit: Vec::new(),
        mask: None,
        inpaint: None,
    })
}

/// Why a model made no picture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Miss {
    /// The next model may be tried: this one is not set up, or not answering.
    pub pass_over: bool,
    pub message: String,
    /// The kind the window's backend would throw (`ImageBackendErrorKind`).
    pub kind: ImageErrorKind,
}

impl Miss {
    /// One to pass over. The window's probe says these, and a failed probe
    /// is `unreachable` there.
    pub fn pass(message: impl Into<String>) -> Self {
        Self {
            pass_over: true,
            message: message.into(),
            kind: ImageErrorKind::Unreachable,
        }
    }

    /// One that stops the drawing: `rejected`, or `cancelled` for a stop.
    pub fn stop(message: impl Into<String>) -> Self {
        let message = message.into();
        let kind = if message == "Cancelled." {
            ImageErrorKind::Cancelled
        } else {
            ImageErrorKind::Rejected
        };
        Self {
            pass_over: false,
            message,
            kind,
        }
    }

    /// The same miss, of another kind.
    pub fn of_kind(self, kind: ImageErrorKind) -> Self {
        Self { kind, ..self }
    }

    /// A miss for a failed call, of the kind the call's error is.
    pub fn kind_of(e: &crate::comfy::ComfyError) -> ImageErrorKind {
        use crate::comfy::ComfyError;
        match e {
            ComfyError::Unreachable { .. } => ImageErrorKind::Unreachable,
            ComfyError::Timeout { .. } => ImageErrorKind::Timeout,
            ComfyError::Cancelled => ImageErrorKind::Cancelled,
            ComfyError::Rejected { .. } | ComfyError::Invalid { .. } => ImageErrorKind::Rejected,
        }
    }
}

/// A server that could not start the model, not a request it refused
/// (`couldNotStart`): the next model may fit.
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

/// A failed call while drawing: a server that is gone is passed over, a
/// request it refused is not, unless it could not start the model.
pub fn miss_of(e: crate::comfy::ComfyError, path: &str) -> Miss {
    use crate::comfy::ComfyError;
    let unreachable = matches!(e, ComfyError::Unreachable { .. });
    let kind = Miss::kind_of(&e);
    let message = call_error(e, path).message();
    Miss {
        pass_over: unreachable || could_not_start(&message),
        message,
        kind,
    }
}

/// The catalogue family of an instance's recipe (`familyOfRecipe`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    Ming,
    Qwen21,
}

/// Each family's sampler as measured (`FAMILY_SAMPLER`).
pub fn family_sampler(family: Family) -> SamplerSettings {
    let steps = match family {
        Family::Ming => 12,
        Family::Qwen21 => 8,
    };
    SamplerSettings {
        name: "euler".to_string(),
        steps,
        cfg: 1.0,
    }
}

/// A number as JavaScript writes it to JSON: whole numbers without `.0`.
pub fn js_number(x: f64) -> String {
    if x.fract() == 0.0 && x.abs() < 9_007_199_254_740_992.0 {
        format!("{}", x as i64)
    } else {
        format!("{x}")
    }
}

fn family_of(recipe: &str) -> Option<Family> {
    if recipe.starts_with("ming-image") {
        Some(Family::Ming)
    } else if recipe.starts_with("qwen-image-21") || recipe.starts_with("qwen-image-2.1") {
        Some(Family::Qwen21)
    } else {
        None
    }
}

/// An image instance, as the server lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Instance {
    pub id: String,
    pub recipe: String,
    pub capabilities: Vec<String>,
    /// The routes this build serves; an old build lists none and has the
    /// blocking one.
    pub api: Vec<String>,
    /// How many pictures one edit takes, where the server says.
    pub max_edit_images: Option<u32>,
}

impl Instance {
    fn family(&self) -> Option<Family> {
        family_of(&self.recipe)
    }

    fn has(&self, capability: &str) -> bool {
        self.capabilities.iter().any(|c| c == capability)
    }

    fn can_be_transparent(&self) -> bool {
        self.has("alpha") || self.family().is_some()
    }

    fn has_jobs(&self) -> bool {
        self.serves("images.jobs")
    }

    fn serves(&self, api: &str) -> bool {
        self.api.iter().any(|route| route == api)
    }

    /// The set edits, and this build serves `/v1/images/edits` for it
    /// (`canEdit`).
    fn can_edit(&self) -> bool {
        self.has("edit") && self.serves("images.edits")
    }

    /// How many pictures one edit takes (`maxEditImages`): what the server
    /// says, or, from a build that doesn't, 3 for Qwen-Image (as the bundled
    /// engine takes) and FLUX.2 klein's 4 for any other.
    fn edit_limit(&self) -> u32 {
        self.max_edit_images
            .unwrap_or(if self.recipe.starts_with("qwen-image") {
                3
            } else {
                4
            })
    }
}

fn strings(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|s| s.as_str().map(str::to_string))
        .collect()
}

/// The image instance an entry names, checked against its server.
async fn ready_instance(server: &Server, chosen: &str) -> Result<Instance, String> {
    if server.base_url.is_empty() {
        return Err(format!("No llama-toolchest server is set — {SECTION}."));
    }
    if chosen.is_empty() {
        return Err(format!("No image model is chosen — {SECTION}."));
    }
    let listed = crate::toolchest::toolchest_json(server.request("GET", MODELS_ROUTE, None))
        .await
        .map_err(|e| call_error(e, MODELS_ROUTE).message())?;
    let found = listed
        .get("data")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|m| {
            m.get("owned_by").and_then(Value::as_str) == Some(TOOLCHEST)
                && m.pointer("/meta/kind").and_then(Value::as_str) == Some("image")
        })
        .find(|m| m.get("id").and_then(Value::as_str) == Some(chosen));
    let Some(found) = found else {
        return Err(format!(
            "{chosen} is not on {} any more — {SECTION}.",
            server.host()
        ));
    };
    let meta = found.get("meta");
    let state = trimmed(meta.and_then(|m| m.get("state")));
    if ["failed", "error", "disabled"].contains(&state) {
        return Err(format!(
            "{chosen} is {state} — check it in llama-toolchest."
        ));
    }
    let api = meta.and_then(|m| m.get("api"));
    Ok(Instance {
        id: chosen.to_string(),
        recipe: trimmed(meta.and_then(|m| m.get("recipe"))).to_string(),
        capabilities: strings(meta.and_then(|m| m.get("capabilities"))),
        api: if api.is_some_and(Value::is_array) {
            strings(api)
        } else {
            vec!["images.sync".to_string()]
        },
        max_edit_images: meta
            .and_then(|m| m.get("max_edit_images"))
            .and_then(Value::as_u64)
            .filter(|n| *n > 0)
            .map(|n| u32::try_from(n).unwrap_or(u32::MAX)),
    })
}

/// sd-server's own fields for a picture, as the JSON the window writes
/// (`buildImageBody`, `buildGeneration`): the same fields in the same order.
/// A negative prompt is sent trimmed when there is one; with no sampler the
/// server keeps its own.
pub fn extras_block(
    seed: u64,
    (width, height): (u32, u32),
    negative_prompt: &str,
    sampler: Option<&SamplerSettings>,
    clear_start: Option<&str>,
) -> String {
    let mut block = format!("{{\"seed\":{seed},\"width\":{width},\"height\":{height}");
    let negative = negative_prompt.trim();
    if !negative.is_empty() {
        block.push_str(&format!(",\"negative_prompt\":{}", json!(negative)));
    }
    if let Some(s) = sampler {
        block.push_str(&format!(
            ",\"sample_params\":{{\"sample_steps\":{},\"sample_method\":{},\"guidance\":{{\"txt_cfg\":{}}}}}",
            s.steps,
            json!(s.name),
            js_number(s.cfg)
        ));
    }
    if let Some(canvas) = clear_start {
        block.push_str(&format!(
            ",\"init_image\":\"{canvas}\",\"strength\":{CLEAR_START_STRENGTH}"
        ));
    }
    block.push('}');
    block
}

/// The request for one picture: OpenAI's, with sd-server's own fields in a
/// block at the front of the prompt, in the order the window writes them.
#[cfg(test)]
pub fn image_body(
    instance: &Instance,
    prompt: &str,
    seed: u64,
    size: (u32, u32),
    clear_start: Option<&str>,
) -> Result<Value, String> {
    let sampler = instance.family().map(family_sampler);
    image_body_with(
        instance,
        prompt,
        seed,
        size,
        "",
        sampler.as_ref(),
        clear_start,
    )
}

/// [`image_body`] with a job's negative prompt and the sampler it sends.
pub fn image_body_with(
    instance: &Instance,
    prompt: &str,
    seed: u64,
    (width, height): (u32, u32),
    negative_prompt: &str,
    sampler: Option<&SamplerSettings>,
    clear_start: Option<&str>,
) -> Result<Value, String> {
    let block = extras_block(seed, (width, height), negative_prompt, sampler, clear_start);
    if block.len() > MAX_EXTRAS_CHARS {
        return Err(format!(
            "This request is too large for sd-server ({} characters of parameters; it fails above about {MAX_EXTRAS_CHARS}).",
            block.len()
        ));
    }
    Ok(json!({
        "model": instance.id,
        "prompt": format!("<sd_cpp_extra_args>{block}</sd_cpp_extra_args> {prompt}"),
        "size": format!("{width}x{height}"),
        "n": 1,
        "response_format": "b64_json"
    }))
}

/// The prompt to send and the clear canvas to start from, for a transparent
/// picture: Ming needs both, Qwen its phrase alone, and an instance of
/// neither family that says `alpha` is started as Ming is.
fn transparent_start(
    instance: &Instance,
    args: &ImageArgs,
    transparent: bool,
) -> Result<(String, Option<String>), String> {
    let family = match instance.family() {
        Some(family) => family,
        None if instance.has("alpha") => Family::Ming,
        None => return Ok((args.prompt.clone(), None)),
    };
    start_for(family, args, transparent)
}

/// The prompt and the clear canvas a transparent picture of `family` starts
/// from (`transparentStart`); the prompt as it came when it is not one.
pub fn start_for(
    family: Family,
    args: &ImageArgs,
    transparent: bool,
) -> Result<(String, Option<String>), String> {
    if !transparent {
        return Ok((args.prompt.clone(), None));
    }
    match family {
        Family::Qwen21 => Ok((
            format!(
                "This is an RGBA format image with transparency. {} The image has an alpha channel and a transparent background.",
                args.prompt
            ),
            None,
        )),
        Family::Ming => {
            let canvas = haruspex_core::image_ops::ops::image_clear_canvas(args.width, args.height)?;
            Ok((
                format!("RGBA, 4-channel, transparent background. {}", args.prompt),
                Some(base64::engine::general_purpose::STANDARD.encode(canvas)),
            ))
        }
    }
}

/// An image job, as toolchest has it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Job {
    pub id: String,
    pub status: String,
    /// Paths of the finished pictures, in order.
    pub images: Vec<String>,
    pub error: Option<String>,
}

impl Job {
    fn ended(&self) -> bool {
        self.status != "queued" && self.status != "running"
    }
}

/// A job from the server's JSON, or `None` when it has no id.
pub fn read_job(v: &Value) -> Option<Job> {
    let id = v
        .get("id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())?;
    let status = v
        .get("status")
        .and_then(Value::as_str)
        .filter(|s| ["queued", "running", "succeeded", "failed", "cancelled"].contains(s))
        .unwrap_or("queued");
    Some(Job {
        id: id.to_string(),
        status: status.to_string(),
        images: v
            .get("images")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|image| image.get("url").and_then(Value::as_str))
            .filter(|url| url.starts_with('/'))
            .map(str::to_string)
            .collect(),
        error: v
            .get("error")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
    })
}

/// Ask the server to drop a job, without waiting on the answer.
fn remove_job(server: &Server, id: &str) {
    let call = server.request("DELETE", &job_route(id), None);
    tokio::spawn(async move {
        let _ = crate::toolchest::toolchest_json(call).await;
    });
}

/// Follow `job` until it ends. A stopped turn deletes it.
async fn follow_job(
    server: &Server,
    mut job: Job,
    cancel: &CancellationToken,
    every: Duration,
) -> Result<Job, Miss> {
    let mut failed_polls = 0;
    while !job.ended() {
        tokio::select! {
            _ = cancel.cancelled() => {
                remove_job(server, &job.id);
                return Err(Miss::stop("Cancelled."));
            }
            _ = tokio::time::sleep(every) => {}
        }
        let path = job_route(&job.id);
        match crate::toolchest::toolchest_json(server.request("GET", &path, None)).await {
            Ok(v) => {
                if let Some(next) = read_job(&v) {
                    job = next;
                }
                failed_polls = 0;
            }
            Err(e) => match call_error(e, &path) {
                CallError::Cancelled => return Err(Miss::stop("Cancelled.")),
                CallError::Refused { status: 404, .. } => {
                    return Err(Miss::stop(
                        "llama-toolchest no longer has this job: it was deleted, or ended over a day ago.",
                    ));
                }
                other => {
                    failed_polls += 1;
                    if failed_polls >= MAX_FAILED_POLLS {
                        return Err(Miss::stop(other.message()));
                    }
                }
            },
        }
    }
    Ok(job)
}

/// One call that a stopped turn drops (`comfy_cancel`, as the window does).
/// `miss` words a failure for the server it went to.
pub async fn stoppable<T, F>(
    mut call: crate::comfy::ComfyCall,
    cancel: &CancellationToken,
    send: fn(crate::comfy::ComfyCall) -> F,
    miss: fn(crate::comfy::ComfyError, &str) -> Miss,
) -> Result<T, Miss>
where
    F: std::future::Future<Output = Result<T, crate::comfy::ComfyError>>,
{
    let id = uuid::Uuid::new_v4().to_string();
    let path = call.path.clone();
    call.id = Some(id.clone());
    tokio::select! {
        _ = cancel.cancelled() => {
            crate::comfy::comfy_cancel(id);
            Err(Miss::stop("Cancelled."))
        }
        out = send(call) => out.map_err(|e| miss(e, &path)),
    }
}

/// An edit's form (`/v1/images/edits`, or a job of one) to `to`: the fields
/// as text parts, the pictures as `image[]` parts, then its `mask`, white
/// where it may change, as OpenAI's edits route names it (`editUploads`). A
/// stopped turn drops it; `miss` words a failure.
pub async fn send_form(
    mut call: crate::comfy::ComfyCall,
    pictures: &[EditPicture],
    mask: Option<&[u8]>,
    cancel: &CancellationToken,
    to: crate::comfy::ImageServer,
    miss: fn(crate::comfy::ComfyError, &str) -> Miss,
) -> Result<Value, Miss> {
    let parts = edit_parts(pictures, mask);
    let id = uuid::Uuid::new_v4().to_string();
    let path = call.path.clone();
    call.id = Some(id.clone());
    let send = crate::comfy::upload_json(call, to, parts, crate::comfy::FormShape::Fields);
    tokio::select! {
        _ = cancel.cancelled() => {
            crate::comfy::comfy_cancel(id);
            Err(Miss::stop("Cancelled."))
        }
        out = send => out.map_err(|e| miss(e, &path)),
    }
}

/// An edit's file parts (`editUploads`): `image[]` for each picture, then
/// `mask` when there is one.
pub fn edit_parts(pictures: &[EditPicture], mask: Option<&[u8]>) -> Vec<crate::comfy::FilePart> {
    pictures
        .iter()
        .map(|p| crate::comfy::FilePart {
            field: "image[]".to_string(),
            filename: p.name.clone(),
            bytes: p.bytes.clone(),
        })
        .chain(mask.map(|bytes| crate::comfy::FilePart {
            field: "mask".to_string(),
            filename: "mask.png".to_string(),
            bytes: bytes.to_vec(),
        }))
        .collect()
}

/// The fields of an edit form (`buildEditFields`): the drawing body's, each
/// as a text part, with the seed and sampler in the prompt's extras block.
pub fn edit_fields(body: Value) -> Value {
    let field = |k: &str| body.get(k).cloned().unwrap_or(Value::Null);
    json!({
        "model": field("model"),
        "prompt": field("prompt"),
        "size": field("size"),
        "n": "1",
        "response_format": field("response_format"),
    })
}

/// Draw with `instance`: the PNG bytes of its first picture. With
/// `pictures`, an edit of them, sent as a form with its mask.
async fn draw(
    server: &Server,
    body: Value,
    (pictures, mask): (&[EditPicture], Option<&[u8]>),
    instance: &Instance,
    cancel: &CancellationToken,
    every: Duration,
) -> Result<Vec<u8>, Miss> {
    let none = || Miss::stop("llama-toolchest returned no image.");
    let edit = !pictures.is_empty();
    let as_job = if edit {
        instance.serves("images.jobs.edits")
    } else {
        instance.has_jobs()
    };
    if !as_job {
        let route = if edit { EDITS_ROUTE } else { GENERATE_ROUTE };
        let mut call = server.request("POST", route, Some(body));
        call.timeout_ms = SYNC_TIMEOUT_MS;
        let answer = if edit {
            send_form(
                call,
                pictures,
                mask,
                cancel,
                crate::toolchest::TOOLCHEST,
                miss_of,
            )
            .await?
        } else {
            stoppable(call, cancel, crate::toolchest::toolchest_json, miss_of).await?
        };
        let b64 = answer
            .pointer("/data/0/b64_json")
            .and_then(Value::as_str)
            .ok_or_else(none)?;
        return base64::engine::general_purpose::STANDARD
            .decode(b64)
            .map_err(|_| none());
    }
    let call = server.request("POST", JOBS_ROUTE, Some(body));
    let created = if edit {
        send_form(
            call,
            pictures,
            mask,
            cancel,
            crate::toolchest::TOOLCHEST,
            miss_of,
        )
        .await?
    } else {
        stoppable(call, cancel, crate::toolchest::toolchest_json, miss_of).await?
    };
    let created = read_job(&created).ok_or_else(|| Miss::stop("llama-toolchest made no job."))?;
    let job = follow_job(server, created, cancel, every).await?;
    match job.status.as_str() {
        "cancelled" => return Err(Miss::stop("Cancelled.")),
        "failed" => {
            let message = format!(
                "llama-toolchest: {}",
                job.error.as_deref().unwrap_or("the job failed")
            );
            return Err(Miss {
                pass_over: could_not_start(&message),
                message,
                kind: ImageErrorKind::Rejected,
            });
        }
        _ => {}
    }
    let file = job.images.first().ok_or_else(none)?;
    let fetch = server.request("GET", file, None);
    let bytes = stoppable(fetch, cancel, crate::toolchest::toolchest_raw, miss_of).await?;
    remove_job(server, &job.id);
    Ok(bytes)
}

/// A picture a model made, with what the answer says about it.
#[derive(Clone, Debug, PartialEq)]
pub struct Made {
    pub bytes: Vec<u8>,
    pub seed: u64,
    pub model: String,
    pub served_by: String,
    pub notes: Vec<String>,
    /// What it cost in US dollars, from a backend that charges and said so.
    pub cost_usd: Option<f64>,
}

/// What a backend resolved for a picture, beyond [`Made`]: what a job's
/// anchor recipe records (`ImageResultMeta`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Resolved {
    /// As the backend ran it, not as the request left it.
    pub sampler: SamplerSettings,
    /// The LoRAs it applied.
    pub loras: Vec<LoraRef>,
    /// Set when a seamless request came back without tiling, and why.
    pub seam_failed: Option<String>,
    /// Set when a transparent request came back with no alpha, where the
    /// backend can tell why.
    pub transparency_failed: Option<String>,
}

/// A picture and what the backend resolved for it.
#[derive(Clone, Debug, PartialEq)]
pub struct Drawn {
    pub made: Made,
    pub resolved: Resolved,
}

/// A seed for a picture, as the window draws one.
pub fn random_seed() -> u64 {
    u64::from(uuid::Uuid::new_v4().as_u128() as u32 >> 1)
}

/// What the picture shows that the server's "done" does not (`resultNotes`):
/// a blank frame, or a transparent request with no alpha.
pub fn seen_notes(bytes: &[u8], transparent: bool) -> Vec<String> {
    let Ok(check) = haruspex_core::image_ops::ops::image_result_check(bytes.to_vec()) else {
        return Vec::new();
    };
    let mut seen = Vec::new();
    if check.blank {
        seen.push(BLANK_NOTE.to_string());
    }
    if transparent && check.transparent == 0.0 {
        seen.push(NO_ALPHA_NOTE.to_string());
    }
    seen
}

pub const NON_COMMERCIAL: &str = "The model that drew it is licensed for non-commercial use only.";

/// Said of every tiling request to toolchest (`NO_TILING`).
const NO_TILING: &str = "llama-toolchest cannot make tiling textures, so the edges may not wrap.";

/// Draw on one entry's server.
async fn draw_on(
    entry: &Entry,
    server: &Server,
    args: &ImageArgs,
    seed: u64,
    cancel: &CancellationToken,
    every: Duration,
) -> Result<Drawn, Miss> {
    // What a probe does in the window: a server that is not there, or that
    // has not got the model, is one to pass over.
    let instance = ready_instance(server, &entry.model)
        .await
        .map_err(Miss::pass)?;
    let editing = !args.edit.is_empty();
    if editing && !instance.can_edit() {
        return Err(Miss::pass(format!(
            "{} can't edit pictures — choose a model that can in {SECTION}.",
            instance.id
        ))
        .of_kind(ImageErrorKind::Unconfigured));
    }
    let mut notes = Vec::new();
    // An edit draws from its pictures: no clear start or RGBA phrase.
    let transparent = !editing && args.transparent && instance.can_be_transparent();
    if !editing && args.transparent && !transparent {
        notes.push(
            "This model cannot make transparent images, so the background is solid.".to_string(),
        );
    }
    // A tiling texture is opaque by nature; asked for both, it tiles
    // (`transparentStart`).
    let (prompt, canvas) = if editing {
        (args.prompt.clone(), None)
    } else {
        transparent_start(&instance, args, transparent && !args.seamless).map_err(Miss::stop)?
    };
    let size = (args.width, args.height);
    // The request's sampler, else the family's; with neither, the instance's own.
    let sent = args
        .sampler
        .clone()
        .or_else(|| instance.family().map(family_sampler));
    let body = image_body_with(
        &instance,
        &prompt,
        seed,
        size,
        &args.negative_prompt,
        sent.as_ref(),
        canvas.as_deref(),
    )
    .map_err(Miss::stop)?;
    let body = if editing { edit_fields(body) } else { body };
    let bytes = draw(
        server,
        body,
        (&args.edit, args.mask.as_deref()),
        &instance,
        cancel,
        every,
    )
    .await?;

    notes.splice(0..0, seen_notes(&bytes, transparent));
    if instance.family() == Some(Family::Qwen21) {
        notes.push(NON_COMMERCIAL.to_string());
    }
    let resolved = Resolved {
        sampler: sent.unwrap_or(SamplerSettings {
            name: "instance default".to_string(),
            steps: 0,
            cfg: 0.0,
        }),
        loras: Vec::new(),
        seam_failed: (args.seamless && !editing).then(|| NO_TILING.to_string()),
        transparency_failed: None,
    };
    Ok(Drawn {
        made: Made {
            bytes,
            seed,
            model: instance.id,
            served_by: served_by(server),
            notes,
            cost_usd: None,
        },
        resolved,
    })
}

/// What a toolchest entry's instance can do (`capabilities()`): transparency
/// when it says `alpha` or is of a family Haruspex knows; never tiling or
/// LoRAs. Nothing, when the instance can't be found or isn't ready.
pub async fn toolchest_capabilities(entry: &Entry) -> ImageCapabilities {
    let server = Server {
        base_url: entry.url.clone(),
        api_key: entry.api_key.clone(),
    };
    let instance = ready_instance(&server, &entry.model).await.ok();
    let edit = instance.as_ref().is_some_and(Instance::can_edit);
    ImageCapabilities {
        transparency: instance.as_ref().is_some_and(Instance::can_be_transparent),
        edit,
        max_edit_images: instance.filter(|_| edit).map_or(0, |i| i.edit_limit()),
        ..ImageCapabilities::default()
    }
}

/// The catalogue id of the instance `entry` names (`toolchestFamily`), when
/// its recipe is of a family Haruspex knows. Asks the server.
pub async fn toolchest_family(entry: &Entry) -> Option<&'static str> {
    let server = Server {
        base_url: entry.url.clone(),
        api_key: entry.api_key.clone(),
    };
    let instance = ready_instance(&server, &entry.model).await.ok()?;
    instance.family().map(|family| match family {
        Family::Ming => "ming",
        Family::Qwen21 => "qwen21",
    })
}

/// Where an entry is, for an error: its host, or this computer.
pub fn place_of(entry: &Entry) -> String {
    if entry.url.is_empty() {
        "this computer".to_string()
    } else {
        Server {
            base_url: entry.url.clone(),
            api_key: String::new(),
        }
        .host()
    }
}

/// The entries to try for a drawing, in order: those known to do what it
/// would like first, then the other known ones, then those no probe has
/// answered for (`capableEntries`).
pub fn order_for(entries: &[Entry], transparent: bool) -> Vec<&Entry> {
    let wanted = |e: &&Entry| e.transparency.is_some_and(|can| can || !transparent);
    let known_not = |e: &&Entry| e.transparency.is_some_and(|can| !can && transparent);
    let unknown = |e: &&Entry| e.transparency.is_none();
    let mut order: Vec<&Entry> = entries.iter().filter(wanted).collect();
    order.extend(entries.iter().filter(known_not));
    order.extend(entries.iter().filter(unknown));
    order
}

/// The entry a call named, or why there is none (`namedImageEntry`): its
/// name, in any case, or the model on its server when one entry has it (a
/// chat model writes "ming-gpu1" for Ming after reading it in an answer).
pub fn named_entry<'a>(all: &'a [Entry], on: &'a [Entry], name: &str) -> Result<&'a Entry, String> {
    let want = name.trim().to_lowercase();
    let by_model: Vec<&Entry> = on
        .iter()
        .filter(|e| e.model.to_lowercase() == want)
        .collect();
    if let Some(entry) = on
        .iter()
        .find(|e| e.name == name)
        .or_else(|| on.iter().find(|e| e.name.to_lowercase() == want))
        .or(match by_model.as_slice() {
            [only] => Some(*only),
            _ => None,
        })
    {
        return Ok(entry);
    }
    let names = on
        .iter()
        .map(|e| e.name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let off = all
        .iter()
        .find(|e| e.disabled && e.name.to_lowercase() == want);
    Err(match off {
        Some(off) => format!(
            "{} is turned off in {SECTION}. The models on are: {names}.",
            off.name
        ),
        None => format!("There is no image model called \"{name}\". The models are: {names}."),
    })
}

/// What a drawing waits on, and the proxy settings a download of the
/// user's goes through.
#[derive(Clone)]
pub struct Env {
    /// How often a job is asked how it is doing.
    pub poll: Duration,
    /// How long before a request sd-server dropped is sent again.
    pub retry_wait: Duration,
    /// Settings → Network (`proxy`).
    pub proxy: Option<crate::proxy::ProxyConfig>,
    /// The bundled image engine, where the app has one.
    pub local: Option<std::sync::Arc<dyn super::image_local::LocalEngine>>,
    /// OpenRouter's API (`image_openrouter::OPENROUTER_BASE`, or a test's).
    pub openrouter_base: String,
    /// Where what paid pictures cost is counted (`generation_spend`), and
    /// what a model can do is kept; `None` in a test.
    pub db: Option<InstanceDb>,
    /// Where a window hears that Settings changed; `None` in a test.
    pub events: Option<haruspex_core::events::EventBus>,
}

/// Draw on `entry`, one of `models_on` that are on, if it can be run here.
async fn try_on(
    entry: &Entry,
    models_on: usize,
    args: &ImageArgs,
    seed: u64,
    cancel: &CancellationToken,
    env: &Env,
) -> Result<Made, Miss> {
    try_on_drawn(entry, models_on, args, seed, cancel, env)
        .await
        .map(|drawn| drawn.made)
}

/// [`try_on`], with what the backend resolved.
pub async fn try_on_drawn(
    entry: &Entry,
    models_on: usize,
    args: &ImageArgs,
    seed: u64,
    cancel: &CancellationToken,
    env: &Env,
) -> Result<Drawn, Miss> {
    let server = Server {
        base_url: entry.url.clone(),
        api_key: entry.api_key.clone(),
    };
    let inpaints = [
        super::image_local::LOCAL,
        super::image_comfy::COMFYUI,
        super::image_openrouter::OPENROUTER,
    ];
    if args.inpaint.is_some() && !inpaints.contains(&entry.backend.as_str()) {
        return Err(Miss::pass(format!(
            "{} can't grow a picture past its edges.",
            entry.name
        ))
        .of_kind(ImageErrorKind::Unconfigured));
    }
    let mut drawn = match entry.backend.as_str() {
        TOOLCHEST => draw_on(entry, &server, args, seed, cancel, env.poll).await?,
        super::image_lemonade::LEMONADE => {
            super::image_lemonade::draw_drawn(entry, &server, args, seed, cancel, env).await?
        }
        super::image_local::LOCAL => match &env.local {
            Some(engine) => {
                super::image_local::draw_drawn(entry, engine, args, seed, cancel, env).await?
            }
            None => {
                return Err(Miss::pass("This computer has no bundled image engine.")
                    .of_kind(ImageErrorKind::Unconfigured))
            }
        },
        super::image_openrouter::OPENROUTER => {
            super::image_openrouter::draw_drawn(entry, args, seed, cancel, env).await?
        }
        super::image_comfy::COMFYUI => {
            super::image_comfy::draw_drawn(entry, &server, args, seed, cancel, env).await?
        }
        other => {
            return Err(
                Miss::pass(format!("{NEEDS_WINDOW} (its backend is {other}).",))
                    .of_kind(ImageErrorKind::Unconfigured),
            )
        }
    };
    if models_on > 1 && entry.name != drawn.made.model {
        drawn.made.notes.push(format!("Made with {}.", entry.name));
    }
    // It answered, so what it says it can do is worth keeping, as the
    // window's probe keeps it.
    super::image_caps::keep(entry, env).await;
    Ok(drawn)
}

/// Make the picture on the model the call named, or on the first that
/// answers (`routeImage`).
pub async fn route(
    all: &[Entry],
    args: &ImageArgs,
    seed: u64,
    cancel: &CancellationToken,
    env: &Env,
) -> Result<Made, String> {
    let on: Vec<Entry> = all.iter().filter(|e| !e.disabled).cloned().collect();
    if on.is_empty() {
        return Err(NOT_SET_UP.into());
    }

    if !args.model.is_empty() {
        let entry = named_entry(all, &on, &args.model)?;
        let tried = try_on(entry, on.len(), args, seed, cancel, env).await;
        return tried.map_err(|miss| {
            if miss.pass_over {
                format!("{} isn't ready: {}", entry.name, miss.message)
            } else {
                miss.message
            }
        });
    }

    let mut missed: Vec<(&Entry, String)> = Vec::new();
    for entry in order_for(&on, args.transparent) {
        match try_on(entry, on.len(), args, seed, cancel, env).await {
            Ok(made) => return Ok(made),
            Err(miss) if miss.pass_over => missed.push((entry, miss.message)),
            Err(miss) => return Err(miss.message),
        }
    }
    if let [(_, only)] = missed.as_slice() {
        return Err(only.clone());
    }
    let each = missed
        .iter()
        .map(|(entry, message)| format!("{} ({}): {message}", entry.name, place_of(entry)))
        .collect::<Vec<_>>()
        .join("; ");
    Err(format!("No image model answered: {each}."))
}

/// Every image model in Settings, each one that is on and runs here with
/// its API key read.
pub async fn entries_with_keys(db: &InstanceDb) -> Vec<Entry> {
    let mut all = read_entries(setting(db, "imageModels").as_ref());
    for entry in all
        .iter_mut()
        .filter(|e| !e.disabled && runs_here(&e.backend))
    {
        entry.api_key = api_key(db, &entry.key_id).await.unwrap_or_default();
    }
    all
}

/// What a drawing in the app waits on: the real intervals, Settings →
/// Network's proxy, and the app's bundled engine.
pub fn app_env(host: &MediaHost, db: &InstanceDb) -> Env {
    Env {
        poll: POLL,
        retry_wait: super::image_lemonade::EMPTY_RESULT_RETRY,
        proxy: setting(db, "proxy").and_then(|v| serde_json::from_value(v).ok()),
        local: Some(host.engine.clone()),
        openrouter_base: super::image_openrouter::OPENROUTER_BASE.to_string(),
        db: Some(db.clone()),
        events: host.events.clone(),
    }
}

/// The answer for a finished picture (`imageAnswerText`, for a model that is
/// not told it sees).
#[cfg(test)]
pub fn answer(made: &Made, size: (u32, u32), markdown: &str, saved: Option<&str>) -> String {
    answer_as("Image ready", made, size, markdown, saved)
}

/// [`answer`] with its first word: "Edited" for an edit.
pub fn answer_as(
    verb: &str,
    made: &Made,
    size: (u32, u32),
    markdown: &str,
    saved: Option<&str>,
) -> String {
    let backend = if made.served_by.is_empty() {
        String::new()
    } else {
        format!(", backend: {}", made.served_by)
    };
    let cost = made
        .cost_usd
        .map(|c| format!(", cost {}", super::image_openrouter::format_usd(c)))
        .unwrap_or_default();
    let mut lines = vec![
        format!(
            "{verb} ({}×{}, {}, seed {}{backend}{cost}).",
            size.0, size.1, made.model, made.seed
        ),
        format!("Put {markdown} in your answer where it belongs; it needs no other images."),
        saved
            .unwrap_or("It is only in the chat: no file was saved.")
            .to_string(),
    ];
    lines.extend(made.notes.iter().cloned());
    lines.join(" ")
}

/// Keep a picture in the image cache in `dir`, for the chat or Code session
/// `owner` (`image_store_bytes`); its hash.
/// What Settings → Image generation's Test generation asks for.
pub const TEST_PROMPT: &str = "a red apple on a plain background";

/// Settings → Image generation's Test generation, for a browser on Remote
/// control: one picture on the saved entry `id`, whether it is on or not,
/// kept in the image cache (linked to nothing, so the next sweep lets it go).
/// Its hash. It is kept in `user`'s cache (whoever pressed Test).
pub async fn test_generation(
    host: &MediaHost,
    (db, user): (&InstanceDb, &UserDb),
    id: &str,
) -> Result<String, String> {
    let saved = setting(db, "imageModels");
    let index = saved
        .as_ref()
        .and_then(Value::as_array)
        .and_then(|all| {
            all.iter()
                .position(|e| e.get("id").and_then(Value::as_str) == Some(id))
        })
        .ok_or("That image model isn't saved in Settings → Image generation.")?;
    let mut entry = read_entries(saved.as_ref())
        .into_iter()
        .nth(index)
        .ok_or("That image model isn't saved in Settings → Image generation.")?;
    if !runs_here(&entry.backend) {
        return Err(format!(
            "{} can only be tested in the Haruspex window.",
            entry.name
        ));
    }
    entry.disabled = false;
    entry.api_key = api_key(db, &entry.key_id).await.unwrap_or_default();
    let args = ImageArgs {
        prompt: TEST_PROMPT.into(),
        width: 1024,
        height: 1024,
        transparent: false,
        path: String::new(),
        overwrite: false,
        model: String::new(),
        negative_prompt: String::new(),
        checkpoint: String::new(),
        sampler: None,
        loras: Vec::new(),
        seamless: false,
        edit: Vec::new(),
        mask: None,
        inpaint: None,
    };
    let run = super::test_runs::TestRun::start(&super::test_runs::image_key(id));
    let made = route(
        &[entry],
        &args,
        random_seed(),
        run.token(),
        &app_env(host, db),
    )
    .await?;
    let cache = host.image_dir()?;
    keep_picture(
        user,
        &cache,
        &made.bytes,
        (args.width, args.height),
        (None, None),
    )
}

pub fn keep_picture(
    db: &crate::db::UserDb,
    dir: &std::path::Path,
    bytes: &[u8],
    (width, height): (u32, u32),
    (conversation_id, code_session_id): (Option<String>, Option<String>),
) -> Result<String, String> {
    let hash = crate::image_cache::store_generated(
        db,
        dir,
        bytes,
        "image/png".to_string(),
        width,
        height,
        conversation_id.as_deref(),
    )?;
    if let Some(id) = code_session_id {
        db.link_code_session_image(&id, &hash)?;
    }
    Ok(hash)
}

/// `generate_image`.
pub async fn run(media: &TurnMedia, args: &Value, ctx: &ToolExecContext) -> ToolOutput {
    let parsed = match parse_args(args) {
        Ok(parsed) => parsed,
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

    let all = entries_with_keys(&media.db).await;
    let env = app_env(&media.host, &media.db);
    if let Some(place) = super::image_task::place(media, args, ctx) {
        if let Some(why) = super::image_task::unknown_model(media, args) {
            return failed(why);
        }
        let alt = alt_of(&parsed.prompt);
        let job = json!({
            "op": "draw",
            "request": {
                "prompt": parsed.prompt, "width": parsed.width, "height": parsed.height,
                "seed": null, "transparent": parsed.transparent,
            },
            "alt": alt,
            "verb": "Image ready",
        });
        let spec = super::image_task::spec(job, target.as_ref(), ctx, &parsed.model);
        let label = format!("Drawing {alt}");
        return super::image_task::start(
            media,
            ctx,
            place,
            (&label, spec),
            target,
            move |run| async move {
                let made = route(&all, &parsed, random_seed(), &run.cancel, &env).await?;
                let size = (parsed.width, parsed.height);
                Ok(super::image_task::Finished::drawn(
                    made,
                    size,
                    &alt,
                    "Image ready",
                ))
            },
        );
    }
    let drawing = route(&all, &parsed, random_seed(), &ctx.cancel, &env);
    let made = match crate::host_tools::progress::ticking("Drawing", drawing).await {
        Ok(made) => made,
        Err(e) => return failed(format!("Could not draw it: {e}")),
    };

    let size = (parsed.width, parsed.height);
    deliver(
        media,
        ctx,
        &made,
        size,
        &alt_of(&parsed.prompt),
        "Image ready",
        target.as_ref(),
    )
    .await
}

/// Keep a made picture in the image cache, save it where the call said, and
/// answer with it: shown to a model that sees (`answerWithImage`).
pub async fn deliver(
    media: &TurnMedia,
    ctx: &ToolExecContext,
    made: &Made,
    size: (u32, u32),
    alt: &str,
    verb: &str,
    target: Option<&super::SaveTarget>,
) -> ToolOutput {
    let cache = match media.host.image_dir() {
        Ok(cache) => cache,
        Err(e) => return failed(format!("The image was drawn but could not be stored: {e}")),
    };
    let hash = match keep_picture(&media.user, &cache, &made.bytes, size, owner_of(ctx)) {
        Ok(hash) => hash,
        Err(e) => return failed(format!("The image was drawn but could not be stored: {e}")),
    };
    let url = cache_url("haruspex-img", &hash);

    let saved = match target {
        Some(target) => {
            let written = save_image_in(&media.user, &cache, target, &hash).await;
            Some(saved_line(target, written))
        }
        None => None,
    };
    let markdown = format!("![{alt}]({url})");
    let mut out = ToolOutput::ok(answer_as(verb, made, size, &markdown, saved.as_deref()));
    // The loop hands this to a model that sees, and to no other.
    out.model_images.push(ModelImage {
        label: url,
        data_url: format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(&made.bytes)
        ),
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::extract::{Path, State};
    use axum::http::{HeaderMap, StatusCode};
    use axum::routing::{get, post};
    use axum::Json;
    use std::sync::{Arc, Mutex};

    const KEY: &str = "sk-toolchest-secret";

    fn fast() -> Env {
        Env {
            poll: Duration::from_millis(5),
            retry_wait: Duration::from_millis(5),
            proxy: None,
            local: None,
            openrouter_base: String::new(),
            db: None,
            events: None,
        }
    }

    fn args(extra: Value) -> ImageArgs {
        let mut call = json!({ "prompt": "a red fox in the snow" });
        for (k, v) in extra.as_object().unwrap() {
            call[k] = v.clone();
        }
        parse_args(&call).unwrap()
    }

    /// A small real PNG: half red, half blue, so it is not blank.
    fn png() -> Vec<u8> {
        let mut img = image::RgbaImage::from_pixel(4, 4, image::Rgba([255, 0, 0, 255]));
        for x in 0..2 {
            for y in 0..4 {
                img.put_pixel(x, y, image::Rgba([0, 0, 255, 255]));
            }
        }
        let mut out = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    #[test]
    fn a_prompt_alone_is_a_square_picture_kept_in_the_chat() {
        let parsed = args(json!({}));
        assert_eq!((parsed.width, parsed.height), (1024, 1024));
        assert!(!parsed.transparent);
        assert_eq!(parsed.path, "");
        assert_eq!(
            parse_args(&json!({ "prompt": "  " })).unwrap_err(),
            "generate_image needs a \"prompt\"."
        );
    }

    #[test]
    fn the_shape_and_the_path_are_read_as_the_window_reads_them() {
        let wide = args(json!({ "shape": "Landscape" }));
        assert_eq!((wide.width, wide.height), (1344, 768));
        let tall = args(json!({ "shape": "tall" }));
        assert_eq!((tall.width, tall.height), (768, 1344));
        assert_eq!(args(json!({ "shape": "round" })).width, 1024);
        assert_eq!(args(json!({ "path": "art/Fox.PNG" })).path, "art/Fox.PNG");
        assert_eq!(
            parse_args(&json!({ "prompt": "x", "path": "fox.jpg" })).unwrap_err(),
            "path must end in .png."
        );
    }

    #[test]
    fn alt_text_is_the_prompts_first_eight_words() {
        assert_eq!(
            alt_of("a [red] fox (running) in the deep snow at dusk, oil"),
            "a red fox running in the deep snow"
        );
        assert_eq!(alt_of(" () "), "generated image");
    }

    #[test]
    fn entries_are_read_with_their_switch_and_what_a_probe_said() {
        let saved = json!([
            { "name": "Ming", "backend": "llama-toolchest", "url": " http://c:3000 ", "keyId": "k1",
              "model": "ming", "caps": { "transparency": true } },
            { "name": "Comfy", "backend": "comfyui", "url": "http://a:8188", "keyId": null,
              "model": "chroma", "caps": null, "disabled": true }
        ]);
        let entries = read_entries(Some(&saved));
        assert_eq!(entries[0].url, "http://c:3000");
        assert_eq!(entries[0].key_id, "k1");
        assert_eq!(entries[0].transparency, Some(true));
        assert!(!entries[0].disabled);
        assert_eq!(entries[1].transparency, None);
        assert!(entries[1].disabled);
        assert!(read_entries(None).is_empty());
    }

    fn instance(recipe: &str, capabilities: &[&str]) -> Instance {
        Instance {
            id: "img".into(),
            recipe: recipe.into(),
            capabilities: capabilities.iter().map(|c| c.to_string()).collect(),
            api: vec!["images.jobs".into()],
            max_edit_images: None,
        }
    }

    #[test]
    fn the_request_is_the_one_the_window_sends() {
        let ming = instance("ming-image-0.2", &[]);
        let body = image_body(&ming, "a fox", 7, (1024, 1024), None).unwrap();
        assert_eq!(
            body,
            json!({
                "model": "img",
                "prompt": "<sd_cpp_extra_args>{\"seed\":7,\"width\":1024,\"height\":1024,\"sample_params\":{\"sample_steps\":12,\"sample_method\":\"euler\",\"guidance\":{\"txt_cfg\":1}}}</sd_cpp_extra_args> a fox",
                "size": "1024x1024",
                "n": 1,
                "response_format": "b64_json"
            })
        );
        // A model Haruspex does not know keeps the server's own sampler.
        let other =
            image_body(&instance("flux2-klein", &[]), "a fox", 7, (768, 1344), None).unwrap();
        assert_eq!(
            other["prompt"],
            "<sd_cpp_extra_args>{\"seed\":7,\"width\":768,\"height\":1344}</sd_cpp_extra_args> a fox"
        );
        assert_eq!(other["size"], "768x1344");
        let qwen = image_body(&instance("qwen-image-2.1", &[]), "x", 1, (8, 8), None).unwrap();
        assert!(qwen["prompt"]
            .as_str()
            .unwrap()
            .contains("\"sample_steps\":8"));
    }

    #[test]
    fn a_transparent_picture_starts_as_its_family_needs() {
        let call = args(json!({ "transparent": true }));
        let (prompt, canvas) =
            transparent_start(&instance("ming-image-0.2", &[]), &call, true).unwrap();
        assert_eq!(
            prompt,
            "RGBA, 4-channel, transparent background. a red fox in the snow"
        );
        let canvas = canvas.unwrap();
        let body = image_body(
            &instance("ming-image-0.2", &[]),
            &prompt,
            7,
            (1024, 1024),
            Some(&canvas),
        )
        .unwrap();
        let sent = body["prompt"].as_str().unwrap();
        assert!(sent.contains(&format!(",\"init_image\":\"{canvas}\",\"strength\":0.9}}")));

        let (prompt, canvas) =
            transparent_start(&instance("qwen-image-21-q4", &[]), &call, true).unwrap();
        assert_eq!(
            prompt,
            "This is an RGBA format image with transparency. a red fox in the snow The image has an alpha channel and a transparent background."
        );
        assert_eq!(canvas, None);

        // Neither family, but it says alpha: started as Ming is.
        let (prompt, canvas) =
            transparent_start(&instance("other", &["alpha"]), &call, true).unwrap();
        assert!(prompt.starts_with("RGBA, 4-channel"));
        assert!(canvas.is_some());
        // Not asked for, or not able: the prompt as it came.
        let plain = transparent_start(&instance("ming-image-0.2", &[]), &call, false).unwrap();
        assert_eq!(plain, ("a red fox in the snow".to_string(), None));
        assert!(!instance("other", &[]).can_be_transparent());
    }

    #[test]
    fn a_request_too_large_for_sd_server_is_refused_here() {
        let huge = "A".repeat(MAX_EXTRAS_CHARS);
        let refused = image_body(&instance("ming-image", &[]), "x", 1, (8, 8), Some(&huge));
        assert!(refused
            .unwrap_err()
            .starts_with("This request is too large for sd-server ("));
    }

    #[test]
    fn a_job_is_read_as_toolchest_writes_it() {
        assert_eq!(read_job(&json!({ "status": "running" })), None);
        let job = read_job(&json!({
            "id": "j1", "status": "succeeded",
            "images": [{ "url": "/v1/images/jobs/j1/0" }, { "url": "http://x/1" }, {}]
        }))
        .unwrap();
        assert!(job.ended());
        assert_eq!(job.images, ["/v1/images/jobs/j1/0"]);
        assert_eq!(
            read_job(&json!({ "id": "j2", "status": "odd" }))
                .unwrap()
                .status,
            "queued"
        );
    }

    #[test]
    fn the_answer_reads_as_the_windows_does() {
        let made = Made {
            bytes: Vec::new(),
            seed: 7,
            model: "ming".into(),
            served_by: "llama-toolchest at compute:3000".into(),
            notes: vec!["Made with Ming.".into()],
            cost_usd: None,
        };
        assert_eq!(
            answer(
                &made,
                (1024, 1024),
                "![a fox](haruspex-img://localhost/x)",
                None
            ),
            "Image ready (1024×1024, ming, seed 7, backend: llama-toolchest at compute:3000). \
             Put ![a fox](haruspex-img://localhost/x) in your answer where it belongs; it needs no \
             other images. It is only in the chat: no file was saved. Made with Ming."
        );
        let bare = Made {
            served_by: String::new(),
            notes: Vec::new(),
            ..made
        };
        assert!(answer(&bare, (8, 8), "![x](y)", Some("Wrote fox.png."))
            .ends_with("(8×8, ming, seed 7). Put ![x](y) in your answer where it belongs; it needs no other images. Wrote fox.png."));
    }

    #[tokio::test]
    async fn a_picture_is_kept_in_the_cache_and_saved_where_the_call_said() {
        use super::super::SaveTarget;
        let db = InstanceDb::open_in_memory();
        db.user().create_conversation("chat-1", "Chat").unwrap();
        let cache = crate::test_util::temp_dir("media_image_cache");
        let folder = crate::test_util::temp_dir("media_image_folder");

        let owner = (Some("chat-1".to_string()), None);
        let hash = keep_picture(&db.user(), &cache, &png(), (4, 4), owner).unwrap();
        let kept = crate::image_cache::store::read_cached(&db.user(), &cache, &hash).unwrap();
        assert_eq!(kept, png());
        // Nothing at all is not kept.
        assert!(keep_picture(&db.user(), &cache, b"", (4, 4), (None, None)).is_err());

        let mut target = SaveTarget {
            workdir: folder.to_string_lossy().into_owned(),
            path: "art/fox.png".into(),
            overwrite: false,
        };
        let written = save_image_in(&db.user(), &cache, &target, &hash).await;
        assert_eq!(saved_line(&target, written), "Wrote art/fox.png.");
        let file = folder.join("art").join("fox.png");
        assert_eq!(std::fs::read(&file).unwrap(), png());
        // Nobody is there to ask, so a file is replaced only when told to.
        std::fs::write(&file, b"mine").unwrap();
        let again = save_image_in(&db.user(), &cache, &target, &hash).await;
        let line = saved_line(&target, again);
        assert!(
            line.starts_with("It is in the chat, but Could not write art/fox.png: "),
            "{line}"
        );
        assert_eq!(std::fs::read(&file).unwrap(), b"mine");
        target.overwrite = true;
        let replaced = save_image_in(&db.user(), &cache, &target, &hash).await;
        assert_eq!(saved_line(&target, replaced), "Wrote art/fox.png.");
        assert_eq!(std::fs::read(&file).unwrap(), png());
    }

    #[test]
    fn an_entry_never_prints_its_key() {
        let printed = format!("{:?}", toolchest("Ming", "http://c:3000"));
        assert!(printed.contains("Ming"));
        assert!(!printed.contains(KEY), "{printed}");
    }

    #[test]
    fn entries_known_to_do_what_is_wanted_go_first() {
        let entry = |name: &str, transparency: Option<bool>| Entry {
            name: name.into(),
            transparency,
            ..Entry::default()
        };
        let entries = [
            entry("unknown", None),
            entry("opaque", Some(false)),
            entry("alpha", Some(true)),
        ];
        let names = |transparent| {
            order_for(&entries, transparent)
                .iter()
                .map(|e| e.name.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(true), ["alpha", "opaque", "unknown"]);
        assert_eq!(names(false), ["opaque", "alpha", "unknown"]);
    }

    /// A toolchest with image instances and one job.
    #[derive(Clone, Default)]
    struct Fake {
        /// `meta` of the instance `img`.
        meta: Arc<Mutex<Value>>,
        posted: Arc<Mutex<Vec<(String, Value)>>>,
        /// What each poll answers, in turn; the last one repeats.
        polls: Arc<Mutex<Vec<(StatusCode, Value)>>>,
        asked: Arc<Mutex<usize>>,
        deleted: Arc<Mutex<Vec<String>>>,
        /// What a POST answers, when not the usual.
        created: Arc<Mutex<Option<(StatusCode, Value)>>>,
        keys: Arc<Mutex<Vec<String>>>,
        /// The picture a finished job or a blocking call hands back.
        picture: Arc<Mutex<Vec<u8>>>,
    }

    fn note_key(fake: &Fake, headers: &HeaderMap) {
        let key = headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        fake.keys.lock().unwrap().push(key);
    }

    /// A posted body: its JSON, or a form as the text it was sent as.
    fn sent(body: &[u8]) -> Value {
        serde_json::from_slice(body)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(body).into_owned()))
    }

    async fn serve(fake: Fake) -> String {
        if fake.meta.lock().unwrap().is_null() {
            *fake.meta.lock().unwrap() = json!({
                "kind": "image", "state": "running", "recipe": "ming-image-0.2",
                "capabilities": ["alpha"], "api": ["images.sync", "images.jobs"]
            });
        }
        if fake.picture.lock().unwrap().is_empty() {
            *fake.picture.lock().unwrap() = png();
        }
        let app = axum::Router::new()
            .route(
                "/v1/models",
                get(|State(fake): State<Fake>, headers: HeaderMap| async move {
                    note_key(&fake, &headers);
                    let meta = fake.meta.lock().unwrap().clone();
                    Json(json!({ "data": [
                        { "id": "ace", "owned_by": "llama-toolchest", "meta": { "kind": "music", "state": "running" } },
                        { "id": "img", "owned_by": "llama-toolchest", "meta": meta }
                    ] }))
                }),
            )
            .route(
                "/v1/images/jobs",
                post(|State(fake): State<Fake>, headers: HeaderMap, body: axum::body::Bytes| async move {
                    note_key(&fake, &headers);
                    fake.posted.lock().unwrap().push(("jobs".into(), sent(&body)));
                    let answer = fake.created.lock().unwrap().clone();
                    let (status, body) = answer
                        .unwrap_or((StatusCode::ACCEPTED, json!({ "id": "j1", "status": "queued" })));
                    (status, Json(body))
                }),
            )
            .route(
                "/v1/images/edits",
                post(|State(fake): State<Fake>, headers: HeaderMap, body: axum::body::Bytes| async move {
                    note_key(&fake, &headers);
                    fake.posted.lock().unwrap().push(("edits".into(), sent(&body)));
                    let b64 = base64::engine::general_purpose::STANDARD
                        .encode(fake.picture.lock().unwrap().clone());
                    (StatusCode::OK, Json(json!({ "data": [{ "b64_json": b64 }] })))
                }),
            )
            .route(
                "/v1/images/generations",
                post(|State(fake): State<Fake>, headers: HeaderMap, Json(body): Json<Value>| async move {
                    note_key(&fake, &headers);
                    fake.posted.lock().unwrap().push(("generations".into(), body));
                    let b64 = base64::engine::general_purpose::STANDARD
                        .encode(fake.picture.lock().unwrap().clone());
                    let answer = fake.created.lock().unwrap().clone();
                    let (status, body) = answer
                        .unwrap_or((StatusCode::OK, json!({ "data": [{ "b64_json": b64 }] })));
                    (status, Json(body))
                }),
            )
            .route(
                "/v1/images/jobs/{id}",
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
                "/v1/images/jobs/{id}/{n}",
                get(|State(fake): State<Fake>, headers: HeaderMap| async move {
                    note_key(&fake, &headers);
                    fake.picture.lock().unwrap().clone()
                }),
            )
            .with_state(fake);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        format!("http://{addr}")
    }

    fn done() -> (StatusCode, Value) {
        (
            StatusCode::OK,
            json!({ "id": "j1", "status": "succeeded", "images": [{ "url": "/v1/images/jobs/j1/0" }] }),
        )
    }

    fn running() -> (StatusCode, Value) {
        (
            StatusCode::OK,
            json!({ "id": "j1", "status": "running", "phase": "generating" }),
        )
    }

    fn toolchest(name: &str, url: &str) -> Entry {
        Entry {
            name: name.into(),
            backend: TOOLCHEST.into(),
            url: url.into(),
            key_id: "k1".into(),
            api_key: KEY.into(),
            model: "img".into(),
            ..Entry::default()
        }
    }

    async fn make(entries: &[Entry], call: &ImageArgs) -> Result<Made, String> {
        route(entries, call, 7, &CancellationToken::new(), &fast()).await
    }

    async fn wait_for_delete(fake: &Fake) {
        for _ in 0..50 {
            if !fake.deleted.lock().unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    #[tokio::test]
    async fn a_picture_is_queued_followed_fetched_and_the_job_deleted() {
        let fake = Fake::default();
        *fake.polls.lock().unwrap() = vec![running(), done()];
        let url = serve(fake.clone()).await;

        let made = make(&[toolchest("Ming", &url)], &args(json!({})))
            .await
            .unwrap();
        assert_eq!(made.bytes, png());
        assert_eq!((made.seed, made.model.as_str()), (7, "img"));
        assert!(made.served_by.starts_with("llama-toolchest at 127.0.0.1:"));
        // One model, and the picture is neither blank nor asked transparent.
        assert_eq!(made.notes, Vec::<String>::new());
        assert_eq!(*fake.asked.lock().unwrap(), 2);
        let posted = fake.posted.lock().unwrap().clone();
        assert_eq!(posted.len(), 1);
        assert_eq!(posted[0].0, "jobs");
        assert_eq!(posted[0].1["model"], "img");
        assert_eq!(posted[0].1["size"], "1024x1024");
        assert!(posted[0].1["prompt"]
            .as_str()
            .unwrap()
            .ends_with("</sd_cpp_extra_args> a red fox in the snow"));
        assert!(fake
            .keys
            .lock()
            .unwrap()
            .iter()
            .all(|key| key == &format!("Bearer {KEY}")));
        wait_for_delete(&fake).await;
        assert_eq!(*fake.deleted.lock().unwrap(), ["j1"]);
    }

    #[tokio::test]
    async fn an_older_build_draws_with_one_blocking_request() {
        let fake = Fake::default();
        *fake.meta.lock().unwrap() =
            json!({ "kind": "image", "state": "running", "recipe": "qwen-image-2.1" });
        let url = serve(fake.clone()).await;

        let made = make(&[toolchest("Qwen", &url)], &args(json!({})))
            .await
            .unwrap();
        assert_eq!(made.bytes, png());
        assert_eq!(fake.posted.lock().unwrap()[0].0, "generations");
        assert_eq!(
            made.notes,
            ["The model that drew it is licensed for non-commercial use only."]
        );

        // An answer with no picture in it.
        *fake.created.lock().unwrap() = Some((StatusCode::OK, json!({ "data": [] })));
        assert_eq!(
            make(&[toolchest("Qwen", &url)], &args(json!({})))
                .await
                .unwrap_err(),
            "llama-toolchest returned no image."
        );
    }

    #[tokio::test]
    async fn what_the_picture_shows_is_said() {
        let fake = Fake::default();
        *fake.polls.lock().unwrap() = vec![done()];
        // One flat, opaque colour: blank, and not the cutout asked for.
        let mut flat = Vec::new();
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            4,
            4,
            image::Rgba([0, 0, 0, 255]),
        ))
        .write_to(
            &mut std::io::Cursor::new(&mut flat),
            image::ImageFormat::Png,
        )
        .unwrap();
        *fake.picture.lock().unwrap() = flat;
        let url = serve(fake.clone()).await;

        let made = make(
            &[toolchest("Ming", &url)],
            &args(json!({ "transparent": true })),
        )
        .await
        .unwrap();
        assert_eq!(made.notes, [BLANK_NOTE, NO_ALPHA_NOTE]);
        let sent = fake.posted.lock().unwrap()[0].1["prompt"].to_string();
        assert!(sent.contains("init_image"));
        assert!(sent.contains("RGBA, 4-channel, transparent background. a red fox"));

        // A model that cannot: drawn opaque, with a note and no canvas.
        *fake.meta.lock().unwrap() = json!({
            "kind": "image", "state": "running", "recipe": "flux2-klein", "api": ["images.jobs"]
        });
        *fake.asked.lock().unwrap() = 0;
        let made = make(
            &[toolchest("Klein", &url)],
            &args(json!({ "transparent": true })),
        )
        .await
        .unwrap();
        assert_eq!(
            made.notes,
            [
                BLANK_NOTE,
                "This model cannot make transparent images, so the background is solid."
            ]
        );
        assert!(!fake.posted.lock().unwrap()[1].1["prompt"]
            .to_string()
            .contains("init_image"));
    }

    #[tokio::test]
    async fn a_model_that_is_gone_or_stopped_is_said_before_anything_is_sent() {
        let fake = Fake::default();
        let url = serve(fake.clone()).await;
        let host = url.trim_start_matches("http://").to_string();
        let one = |model: &str| {
            let mut entry = toolchest("Ming", &url);
            entry.model = model.into();
            [entry]
        };
        let call = args(json!({}));

        assert_eq!(
            make(&one(""), &call).await.unwrap_err(),
            "No image model is chosen — Settings → Image generation."
        );
        assert_eq!(
            make(&one("old"), &call).await.unwrap_err(),
            format!("old is not on {host} any more — Settings → Image generation.")
        );
        // A music instance of the same server is not an image model.
        assert!(make(&one("ace"), &call)
            .await
            .unwrap_err()
            .contains("not on"));
        fake.meta.lock().unwrap()["state"] = json!("failed");
        assert_eq!(
            make(&one("img"), &call).await.unwrap_err(),
            "img is failed — check it in llama-toolchest."
        );
        assert_eq!(
            make(&[toolchest("Ming", "")], &call).await.unwrap_err(),
            "No llama-toolchest server is set — Settings → Image generation."
        );
        assert!(fake.posted.lock().unwrap().is_empty());
        assert_eq!(make(&[], &call).await.unwrap_err(), NOT_SET_UP);
    }

    #[tokio::test]
    async fn a_refusal_a_failed_job_and_a_bad_answer_are_sentences_without_the_key() {
        let fake = Fake::default();
        let url = serve(fake.clone()).await;
        let entries = [toolchest("Ming", &url)];
        let call = args(json!({}));
        let mut said = Vec::new();

        *fake.created.lock().unwrap() = Some((
            StatusCode::TOO_MANY_REQUESTS,
            json!({ "error": { "message": "busy", "code": "queue_full" } }),
        ));
        said.push(make(&entries, &call).await.unwrap_err());
        assert_eq!(
            said[0],
            "llama-toolchest's queue is full; try again in a minute."
        );

        *fake.created.lock().unwrap() = Some((StatusCode::UNAUTHORIZED, json!({})));
        said.push(make(&entries, &call).await.unwrap_err());
        assert_eq!(said[1], "llama-toolchest refused the API key.");

        *fake.created.lock().unwrap() = Some((StatusCode::OK, json!({ "ok": true })));
        assert_eq!(
            make(&entries, &call).await.unwrap_err(),
            "llama-toolchest made no job."
        );

        *fake.created.lock().unwrap() = None;
        *fake.polls.lock().unwrap() = vec![(
            StatusCode::OK,
            json!({ "id": "j1", "status": "failed", "error": "out of VRAM" }),
        )];
        said.push(make(&entries, &call).await.unwrap_err());
        assert_eq!(said[2], "llama-toolchest: out of VRAM");

        // Ended well, with no picture.
        *fake.polls.lock().unwrap() =
            vec![(StatusCode::OK, json!({ "id": "j1", "status": "succeeded" }))];
        assert_eq!(
            make(&entries, &call).await.unwrap_err(),
            "llama-toolchest returned no image."
        );

        // The server forgot the job.
        *fake.asked.lock().unwrap() = 0;
        *fake.polls.lock().unwrap() = vec![running(), (StatusCode::NOT_FOUND, json!({}))];
        assert_eq!(
            make(&entries, &call).await.unwrap_err(),
            "llama-toolchest no longer has this job: it was deleted, or ended over a day ago."
        );
        assert!(said.iter().all(|message| !message.contains(KEY)));
    }

    /// The address of a port nothing listens on.
    async fn dead() -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        format!("http://{addr}")
    }

    #[tokio::test]
    async fn a_model_that_does_not_answer_is_passed_over_for_the_next() {
        let fake = Fake::default();
        *fake.polls.lock().unwrap() = vec![done()];
        let url = serve(fake.clone()).await;
        let down = dead().await;
        let comfy = Entry {
            name: "Chroma".into(),
            // A backend only the window speaks to.
            backend: "forge".into(),
            url: "http://asmodean:8188".into(),
            ..Entry::default()
        };
        let call = args(json!({}));

        let entries = [
            comfy.clone(),
            toolchest("Down", &down),
            toolchest("Ming", &url),
        ];
        let made = make(&entries, &call).await.unwrap();
        // Which model ran is said when there is more than one.
        assert_eq!(made.notes, ["Made with Ming."]);

        // None answered: each one's reason, without the key.
        let none = make(&[comfy.clone(), toolchest("Down", &down)], &call)
            .await
            .unwrap_err();
        assert!(none.starts_with(
            "No image model answered: Chroma (asmodean:8188): it needs the Haruspex window open on this computer (its backend is forge).; Down (127.0.0.1:"
        ), "{none}");
        assert!(!none.contains(KEY));

        // One model: its own reason.
        let alone = make(&[toolchest("Down", &down)], &call).await.unwrap_err();
        assert!(!alone.starts_with("No image model answered"), "{alone}");
        assert!(!alone.contains(KEY));

        // A request the server refuses is not tried elsewhere.
        *fake.created.lock().unwrap() = Some((
            StatusCode::BAD_REQUEST,
            json!({ "error": { "message": "prompt too long" } }),
        ));
        let before = fake.posted.lock().unwrap().len();
        let refused = make(&[toolchest("Ming", &url), toolchest("Second", &url)], &call)
            .await
            .unwrap_err();
        assert_eq!(
            refused,
            "llama-toolchest refused /v1/images/jobs: prompt too long"
        );
        assert_eq!(fake.posted.lock().unwrap().len(), before + 1);

        // Unless it could not start the model: the next may fit.
        *fake.created.lock().unwrap() = Some((
            StatusCode::SERVICE_UNAVAILABLE,
            json!({ "error": { "message": "not enough VRAM for img" } }),
        ));
        let both = make(&[toolchest("Ming", &url), toolchest("Second", &url)], &call)
            .await
            .unwrap_err();
        assert!(
            both.starts_with("No image model answered: Ming ("),
            "{both}"
        );
    }

    #[tokio::test]
    async fn the_model_that_drew_keeps_what_it_can_do_in_settings_once() {
        use haruspex_core::settings::{put_section_value, section_for_app_key};
        let fake = Fake::default();
        *fake.polls.lock().unwrap() = vec![done(), done()];
        let url = serve(fake.clone()).await;
        let down = dead().await;
        let db = InstanceDb::open_in_memory();
        let saved = json!({ "imageModels": [
            { "id": "d", "name": "Down", "backend": TOOLCHEST, "url": down },
            { "id": "m", "name": "Ming", "backend": TOOLCHEST, "url": url }
        ] });
        put_section_value(&db, section_for_app_key("imageModels"), &saved).unwrap();
        let bus = haruspex_core::events::EventBus::default();
        let mut heard = bus.subscribe();
        let env = Env {
            db: Some(db.clone()),
            events: Some(bus),
            ..fast()
        };
        let entries = [
            Entry {
                id: "d".into(),
                ..toolchest("Down", &down)
            },
            Entry {
                id: "m".into(),
                ..toolchest("Ming", &url)
            },
        ];
        let call = args(json!({}));
        let cancel = CancellationToken::new();
        route(&entries, &call, 7, &cancel, &env).await.unwrap();

        let kept = || {
            setting(&db, "imageModels")
                .and_then(|v| v.as_array().cloned())
                .unwrap()
        };
        let list = kept();
        // The one away keeps nothing; the one that drew, the window's shape.
        assert!(list[0].get("caps").is_none());
        let caps = &list[1]["caps"];
        assert_eq!(caps["upscale"], json!(false));
        assert!(caps.get("inpaint").is_none(), "{caps}");
        for key in [
            "transparency",
            "seamlessTiling",
            "loras",
            "maxLoras",
            "edit",
            "maxEditImages",
        ] {
            assert!(caps.get(key).is_some(), "{key} in {caps}");
        }
        let at = list[1]["capsAt"].as_i64().unwrap();
        assert!(matches!(
            heard.try_recv().unwrap().event,
            haruspex_core::events::CoreEvent::SettingsChanged { .. }
        ));
        // Read back, the entry knows it can't upscale.
        assert_eq!(
            read_entries(Some(&Value::Array(list)))[1].upscale,
            Some(false)
        );

        // The same answer again writes nothing.
        route(&entries, &call, 7, &cancel, &env).await.unwrap();
        assert_eq!(kept()[1]["capsAt"].as_i64(), Some(at));
        assert!(heard.try_recv().is_none());
    }

    #[test]
    fn a_call_may_name_the_model_on_the_server_when_one_entry_has_it() {
        let ming = Entry {
            name: "Ming".into(),
            model: "ming-gpu1".into(),
            ..Entry::default()
        };
        let other = Entry {
            name: "Klein".into(),
            model: "flux3-image-klein".into(),
            ..Entry::default()
        };
        let on = [ming.clone(), other];
        assert_eq!(named_entry(&on, &on, "ming-gpu1").unwrap().name, "Ming");
        assert_eq!(named_entry(&on, &on, " Ming-GPU1 ").unwrap().name, "Ming");

        // Two entries on one model: the name has to say which.
        let twice = [
            ming.clone(),
            Entry {
                name: "Ming 2".into(),
                ..ming
            },
        ];
        assert_eq!(
            named_entry(&twice, &twice, "ming-gpu1").unwrap_err(),
            "There is no image model called \"ming-gpu1\". The models are: Ming, Ming 2."
        );
    }

    #[tokio::test]
    async fn a_named_model_alone_is_tried() {
        let fake = Fake::default();
        *fake.polls.lock().unwrap() = vec![done()];
        let url = serve(fake.clone()).await;
        let down = dead().await;
        let mut off = toolchest("Old", &url);
        off.disabled = true;
        let comfy = Entry {
            name: "Chroma".into(),
            // A backend only the window speaks to.
            backend: "forge".into(),
            ..Entry::default()
        };
        let entries = [
            toolchest("Down", &down),
            toolchest("Ming", &url),
            off,
            comfy,
        ];
        let named = |name: &str| args(json!({ "model": name }));

        // Found whatever its capitals.
        assert!(make(&entries, &named("ming")).await.is_ok());
        assert_eq!(
            make(&entries, &named("Flux")).await.unwrap_err(),
            "There is no image model called \"Flux\". The models are: Down, Ming, Chroma."
        );
        assert_eq!(
            make(&entries, &named("old")).await.unwrap_err(),
            "Old is turned off in Settings → Image generation. The models on are: Down, Ming, Chroma."
        );
        // It is not passed over for one that works.
        let unready = make(&entries, &named("Down")).await.unwrap_err();
        assert!(unready.starts_with("Down isn't ready: "), "{unready}");
        assert_eq!(
            make(&entries, &named("Chroma")).await.unwrap_err(),
            "Chroma isn't ready: it needs the Haruspex window open on this computer (its backend is forge)."
        );
    }

    fn pictures(n: usize) -> Vec<EditPicture> {
        (0..n)
            .map(|i| EditPicture {
                name: format!("p{i}.png"),
                bytes: png(),
            })
            .collect()
    }

    fn editor(api: &[&str]) -> Value {
        json!({
            "kind": "image", "state": "running", "recipe": "flux2-klein",
            "capabilities": ["edit"], "api": api, "max_edit_images": 2
        })
    }

    #[tokio::test]
    async fn an_edit_is_a_form_of_its_pictures_sent_as_a_job() {
        let fake = Fake::default();
        *fake.meta.lock().unwrap() = editor(&["images.jobs", "images.edits", "images.jobs.edits"]);
        *fake.polls.lock().unwrap() = vec![done()];
        let url = serve(fake.clone()).await;
        let entry = toolchest("Klein", &url);
        let caps = toolchest_capabilities(&entry).await;
        assert!(caps.edit && !caps.transparency);
        assert_eq!(caps.max_edit_images, 2);

        let call = ImageArgs {
            edit: pictures(2),
            transparent: true,
            ..args(json!({ "prompt": "make it night" }))
        };
        let made = make(&[entry], &call).await.unwrap();
        assert_eq!(made.bytes, png());
        // An edit draws from its pictures: no transparency note or canvas.
        assert!(made.notes.is_empty(), "{:?}", made.notes);
        let (route, form) = fake.posted.lock().unwrap()[0].clone();
        assert_eq!(route, "jobs");
        let form = form.as_str().unwrap().to_string();
        for want in [
            "name=\"image[]\"; filename=\"p0.png\"",
            "name=\"image[]\"; filename=\"p1.png\"",
            "name=\"model\"\r\n\r\nimg\r\n",
            "name=\"n\"\r\n\r\n1\r\n",
            "name=\"size\"\r\n\r\n1024x1024\r\n",
        ] {
            assert!(form.contains(want), "{want:?} missing from the form");
        }
        assert!(form.contains("</sd_cpp_extra_args> make it night"));
        assert!(!form.contains("init_image") && !form.contains("RGBA"));
    }

    #[tokio::test]
    async fn an_older_build_edits_with_one_blocking_form() {
        let fake = Fake::default();
        *fake.meta.lock().unwrap() = editor(&["images.jobs", "images.edits"]);
        let url = serve(fake.clone()).await;
        let call = ImageArgs {
            edit: pictures(1),
            ..args(json!({ "prompt": "make it night" }))
        };
        let made = make(&[toolchest("Klein", &url)], &call).await.unwrap();
        assert_eq!(made.bytes, png());
        assert_eq!(fake.posted.lock().unwrap()[0].0, "edits");
    }

    #[tokio::test]
    async fn a_model_that_cannot_edit_is_passed_over_before_anything_is_sent() {
        let fake = Fake::default();
        let url = serve(fake.clone()).await;
        let entry = toolchest("Ming", &url);
        let caps = toolchest_capabilities(&entry).await;
        assert!(!caps.edit && caps.max_edit_images == 0);
        let call = ImageArgs {
            edit: pictures(1),
            ..args(json!({ "prompt": "make it night" }))
        };
        let miss = draw_on(
            &entry,
            &Server {
                base_url: url.clone(),
                api_key: KEY.into(),
            },
            &call,
            7,
            &CancellationToken::new(),
            Duration::from_millis(5),
        )
        .await
        .unwrap_err();
        assert!(miss.pass_over);
        assert_eq!(
            miss.message,
            "img can't edit pictures — choose a model that can in Settings → Image generation."
        );
        assert!(fake.posted.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn stopping_the_turn_deletes_the_job() {
        let fake = Fake::default();
        *fake.polls.lock().unwrap() = vec![running()];
        let url = serve(fake.clone()).await;
        let cancel = CancellationToken::new();
        let stop = cancel.clone();
        let polled = fake.asked.clone();
        // Once the job is there and being followed.
        tokio::spawn(async move {
            while *polled.lock().unwrap() == 0 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            stop.cancel();
        });
        let entries = [toolchest("Ming", &url)];
        let stopped = route(&entries, &args(json!({})), 7, &cancel, &fast()).await;
        assert_eq!(stopped.unwrap_err(), "Cancelled.");
        wait_for_delete(&fake).await;
        assert_eq!(*fake.deleted.lock().unwrap(), ["j1"]);
    }

    #[test]
    fn an_edits_form_sends_its_mask_after_its_pictures() {
        let pictures = [EditPicture {
            name: "canvas.png".into(),
            bytes: vec![1],
        }];
        let fields: Vec<String> = edit_parts(&pictures, Some(&[2]))
            .into_iter()
            .map(|p| format!("{}={}", p.field, p.filename))
            .collect();
        assert_eq!(fields, ["image[]=canvas.png", "mask=mask.png"]);
        assert_eq!(edit_parts(&pictures, None).len(), 1);
    }
}
