//! `generate_image` with no window, on a Lemonade server's sd-cpp recipe.
//!
//! The checks, the request and the notes are the window backend's
//! (`src/lib/image/lemonade/`): the server is asked what it has, the model is
//! one of the catalogue's two, installed there from Settings → Image
//! generation, and the picture is one blocking request, sent again when
//! sd-server drops it before sampling. Installing a model stays in Settings.

use std::collections::HashSet;

use base64::Engine;
use haruspex_core::image_ops::mask::{self, Window};
use haruspex_core::image_ops::png;
use haruspex_core::inference::CancellationToken;
use haruspex_core::job_images::{ImageCapabilities, SamplerSettings};
use serde_json::{json, Value};

use super::image::{
    could_not_start, edit_fields, extras_block, family_sampler, seen_notes, send_form, start_for,
    stoppable, Drawn, Entry, Env, Family, ImageArgs, Made, Miss, Resolved, MAX_EXTRAS_CHARS,
    NON_COMMERCIAL, SECTION,
};
use super::music::{error_body, Server};
use crate::comfy::{ComfyCall, ComfyError};
use crate::lemonade::{lemonade_json, LemonadeModel};

/// Settings → Image generation's name for a Lemonade server.
pub const LEMONADE: &str = "lemonade";
/// As the answer names it.
const LABEL: &str = "Lemonade";

const HEALTH_ROUTE: &str = "/api/v1/health";
const SYSTEM_INFO_ROUTE: &str = "/api/v1/system-info";
const MODELS_ROUTE: &str = "/api/v1/models?show_all=true";
const GENERATE_ROUTE: &str = "/api/v1/images/generations";
const EDITS_ROUTE: &str = "/api/v1/images/edits";
/// Pictures one Qwen edit combines here, as on the bundled engine.
const MAX_EDIT_IMAGES: u32 = 3;
const UNLOAD_ROUTE: &str = "/api/v1/unload";
/// One generation, plus a model load when another image model is resident.
const GENERATE_TIMEOUT_MS: u64 = 900_000;

/// sd-server sometimes answers a Ming img2img with this before sampling
/// starts, and the same request succeeds straight after (`sdcpp.ts`).
const EMPTY_RESULT: &str = "generate_image returned no results";
const EMPTY_RESULT_ATTEMPTS: u32 = 3;
pub const EMPTY_RESULT_RETRY: std::time::Duration = std::time::Duration::from_secs(1);

/// Said of every tiling request: the seam pass's start image is too large to
/// ride in the prompt, the only way to hand Lemonade one (`NO_TILING`).
const NO_TILING: &str = "Lemonade cannot make tiling textures, so the edges may not wrap.";

/// Said when Ming's transparent start came back opaque.
const TRANSPARENCY_LOST: &str = "Lemonade returned it with a solid background although a transparent one was asked for, so the server may no longer read the settings Haruspex sends. The bundled engine and ComfyUI can make it transparent.";

fn options_route(name: &str) -> String {
    format!("/api/v1/models/{}/options", urlencoding::encode(name))
}

/// Lemonade answers with a model's id without the `user.` its name has.
fn bare_name(name: &str) -> &str {
    name.strip_prefix("user.").unwrap_or(name)
}

/// A model's name for a sentence: its description up to the dash.
fn label_of(model: &LemonadeModel) -> &str {
    model.description.split(" — ").next().unwrap_or("")
}

/// What the server says of itself, as far as a drawing needs it
/// (`readServer`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ServerState {
    pub version: String,
    /// The GPU it would run on, by name, when it reports one.
    pub gpu: Option<String>,
    /// Where its model files live.
    pub storage: Option<String>,
    /// The sd-cpp recipe can run here.
    pub usable: bool,
    /// The image model loaded now, without `user.`.
    pub loaded_image: Option<String>,
    /// Registered models whose files are all down, without `user.`.
    pub downloaded: HashSet<String>,
    /// Of those, the ones whose saved arguments an older Haruspex wrote.
    pub stale: HashSet<String>,
    /// Of those, the ones with vision weights (`llm_vision`), which edit.
    pub edits: HashSet<String>,
}

fn text(v: Option<&Value>) -> Option<&str> {
    v.and_then(Value::as_str).filter(|s| !s.is_empty())
}

fn list(v: Option<&Value>) -> &[Value] {
    v.and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

/// `--backend te=cpu` in saved arguments (`STALE_ARGS`).
fn stale_args(args: &str) -> bool {
    args.match_indices("--backend").any(|(at, flag)| {
        let rest = &args[at + flag.len()..];
        let value = rest.trim_start();
        value.len() < rest.len() && value.starts_with("te=cpu")
    })
}

pub fn read_server(health: &Value, system_info: &Value, models: &Value) -> ServerState {
    let devices = system_info.get("devices");
    let gpu = ["amd_gpu", "nvidia_gpu"]
        .iter()
        .flat_map(|kind| list(devices.and_then(|d| d.get(kind))))
        .find(|gpu| gpu.get("available").and_then(Value::as_bool) == Some(true));
    let usable = system_info
        .pointer("/recipes/sd-cpp/backends")
        .and_then(Value::as_object)
        .is_some_and(|backends| {
            backends.values().any(|backend| {
                matches!(
                    text(backend.get("state")),
                    Some("installed" | "installable")
                )
            })
        });
    let loaded = list(health.get("all_models_loaded"))
        .iter()
        .find(|m| m.get("type").and_then(Value::as_str) == Some("image"));
    let down: Vec<&Value> = list(models.get("data"))
        .iter()
        .filter(|m| m.get("downloaded").and_then(Value::as_bool) == Some(true))
        .collect();
    let named = |models: &mut dyn Iterator<Item = &&Value>| -> HashSet<String> {
        models
            .map(|m| bare_name(text(m.get("id")).unwrap_or("")).to_string())
            .collect()
    };
    ServerState {
        version: text(health.get("version"))
            .unwrap_or("unknown version")
            .to_string(),
        gpu: gpu.and_then(|g| text(g.get("name"))).map(str::to_string),
        storage: text(system_info.pointer("/model_storage/path")).map(str::to_string),
        usable,
        loaded_image: loaded
            .and_then(|m| text(m.get("model_name")))
            .map(bare_name)
            .filter(|name| !name.is_empty())
            .map(str::to_string),
        downloaded: named(&mut down.iter()),
        stale: named(
            &mut down.iter().filter(|m| {
                stale_args(text(m.pointer("/recipe_options/sdcpp_args")).unwrap_or(""))
            }),
        ),
        edits: named(&mut down.iter().filter(|m| {
            m.get("checkpoints")
                .and_then(Value::as_object)
                .is_some_and(|c| c.contains_key("llm_vision"))
        })),
    }
}

/// A failed call: a server that is gone is passed over, a request it refused
/// is not, unless it could not start the model.
fn miss_of(e: ComfyError, path: &str) -> Miss {
    let kind = Miss::kind_of(&e);
    match e {
        ComfyError::Cancelled => Miss::stop("Cancelled."),
        ComfyError::Unreachable { message } => Miss::pass(message),
        ComfyError::Rejected { status, body } => {
            let said = error_body(&body)
                .0
                .unwrap_or_else(|| format!("status {status}"));
            let message = format!("Lemonade refused {path}: {said}");
            Miss {
                pass_over: could_not_start(&message),
                message,
                kind,
            }
        }
        other => Miss::stop(other.to_string()).of_kind(kind),
    }
}

fn request(server: &Server, method: &str, path: &str, body: Option<Value>) -> ComfyCall {
    server.request(method, path, body)
}

pub async fn ask(
    server: &Server,
    method: &str,
    path: &str,
    body: Option<Value>,
    cancel: &CancellationToken,
) -> Result<Value, Miss> {
    stoppable(
        request(server, method, path, body),
        cancel,
        lemonade_json,
        miss_of,
    )
    .await
}

/// [`ask`] with a call of the caller's own, as one with a longer time to answer in.
pub async fn ask_call(call: ComfyCall, cancel: &CancellationToken) -> Result<Value, Miss> {
    stoppable(call, cancel, lemonade_json, miss_of).await
}

/// The server's state, from the three calls a probe makes.
pub async fn server_state(
    server: &Server,
    cancel: &CancellationToken,
) -> Result<ServerState, Miss> {
    let (health, system_info, models) = tokio::join!(
        ask(server, "GET", HEALTH_ROUTE, None, cancel),
        ask(server, "GET", SYSTEM_INFO_ROUTE, None, cancel),
        ask(server, "GET", MODELS_ROUTE, None, cancel),
    );
    Ok(read_server(&health?, &system_info?, &models?))
}

/// What a Lemonade entry can do (`capabilities()`): both families draw
/// transparent pictures, neither tiles here, and LoRAs are not offered.
/// Editing depends on what is installed, so the server is asked.
pub async fn capabilities_of(entry: &Entry) -> ImageCapabilities {
    let known = matches!(entry.model.trim(), "ming" | "qwen21");
    let edits = known && edits_here(entry).await;
    ImageCapabilities {
        transparency: known,
        edit: edits,
        max_edit_images: if edits { MAX_EDIT_IMAGES } else { 0 },
        ..ImageCapabilities::default()
    }
}

/// The entry's model has its vision weights on the server, so it edits.
async fn edits_here(entry: &Entry) -> bool {
    let Some(model) = crate::lemonade::lemonade_catalogue()
        .into_iter()
        .find(|m| m.id == entry.model.trim())
    else {
        return false;
    };
    let server = Server {
        base_url: entry.url.trim().to_string(),
        api_key: entry.api_key.clone(),
    };
    if server.base_url.is_empty() {
        return false;
    }
    server_state(&server, &CancellationToken::new())
        .await
        .is_ok_and(|state| state.edits.contains(bare_name(&model.name)))
}

/// The request for one picture (`buildGeneration`).
#[cfg(test)]
pub fn generation_body(
    model: &str,
    family: Family,
    prompt: &str,
    seed: u64,
    size: (u32, u32),
    clear_start: Option<&str>,
) -> Result<Value, String> {
    let sampler = family_sampler(family);
    generation_body_with(model, prompt, "", &sampler, seed, size, clear_start)
}

/// [`generation_body`] with a job's negative prompt and sampler.
pub fn generation_body_with(
    model: &str,
    prompt: &str,
    negative_prompt: &str,
    sampler: &SamplerSettings,
    seed: u64,
    (width, height): (u32, u32),
    clear_start: Option<&str>,
) -> Result<Value, String> {
    let block = extras_block(
        seed,
        (width, height),
        negative_prompt,
        Some(sampler),
        clear_start,
    );
    if block.len() > MAX_EXTRAS_CHARS {
        return Err(format!(
            "This request is too large for Lemonade ({} characters of parameters; sd-server fails above about {MAX_EXTRAS_CHARS}).",
            block.len()
        ));
    }
    Ok(json!({
        "model": model,
        "prompt": format!("<sd_cpp_extra_args>{block}</sd_cpp_extra_args> {prompt}"),
        "size": format!("{width}x{height}"),
        "seed": seed,
        "n": 1,
        "response_format": "b64_json"
    }))
}

/// A masked edit's canvas and the window of it Lemonade was sent
/// ([`frame_masked_edit`]).
struct Framed {
    canvas: ::image::RgbaImage,
    window: Window,
}

impl Framed {
    /// Lemonade's edit of the window, laid back over the canvas, as PNG.
    fn place(&self, edited: &[u8]) -> Result<Vec<u8>, String> {
        let edited = png::decode_rgba(edited, "edited picture")?;
        png::encode_rgba(
            &mask::place(&self.canvas, &edited, self.window),
            "edited picture",
        )
    }
}

/// An edit held to a mask, as Lemonade can make it: sd-server's edits route
/// takes every picture as a reference and sets no start image, so a mask sent
/// with them keeps nothing outside it and the area comes back a scene of its
/// own. So the mask is not sent; the canvas is cut down to the window around
/// it ([`mask::edit_window`]) and asked for at the whole picture's pixel count,
/// and the answer is laid back over the canvas before the edit is pasted back
/// through the mask.
fn frame_masked_edit(args: &ImageArgs) -> Result<(ImageArgs, Option<Framed>), String> {
    let mut out = args.clone();
    out.mask = None;
    let (Some(held), Some(first)) = (args.mask.as_deref(), args.edit.first()) else {
        return Ok((out, None));
    };
    let canvas = png::decode_rgba(&first.bytes, "picture")?;
    let mut held = png::decode(held, "mask")?.to_luma8();
    if held.dimensions() != canvas.dimensions() {
        let (w, h) = canvas.dimensions();
        held = ::image::imageops::resize(&held, w, h, ::image::imageops::FilterType::Triangle);
    }
    let Some(window) = mask::edit_window(&held) else {
        return Ok((out, None));
    };
    (out.width, out.height) = mask::window_size(window, (args.width, args.height));
    out.edit[0].bytes = png::encode_rgba(&mask::crop(&canvas, window), "picture")?;
    Ok((out, Some(Framed { canvas, window })))
}

/// "Lemonade at asmodean:13305", or just the name when the host says it.
pub fn served_by(server: &Server) -> String {
    let host = server.host();
    if server.base_url.is_empty() || host.to_lowercase().contains(LEMONADE) {
        LABEL.to_string()
    } else {
        format!("{LABEL} at {host}")
    }
}

/// Why `entry`'s model cannot draw now, as a probe says it; else the model
/// and its family.
fn ready(entry: &Entry, state: &ServerState) -> Result<(LemonadeModel, Family), String> {
    if !state.usable {
        let mut place = format!("Lemonade {}", state.version);
        if let Some(gpu) = &state.gpu {
            place.push_str(&format!(" on {gpu}"));
        }
        return Err(format!(
            "{place} cannot run stable-diffusion.cpp on this hardware."
        ));
    }
    let family = match entry.model.as_str() {
        "ming" => Some(Family::Ming),
        "qwen21" => Some(Family::Qwen21),
        _ => None,
    };
    let model = crate::lemonade::lemonade_catalogue()
        .into_iter()
        .find(|m| m.id == entry.model);
    let (Some(model), Some(family)) = (model, family) else {
        return Err(format!("No model is chosen — {SECTION}."));
    };
    if !state.downloaded.contains(bare_name(&model.name)) {
        return Err(format!(
            "{} is not installed on the server — {SECTION} → Install.",
            label_of(&model)
        ));
    }
    Ok((model, family))
}

/// Rewrite an older install's saved arguments, then unload the model if it is
/// loaded, so the picture loads it with them (`refreshOptions`).
async fn refresh_options(
    server: &Server,
    model: &LemonadeModel,
    state: &ServerState,
    loaded: bool,
    cancel: &CancellationToken,
    env: &Env,
) -> Result<(), Miss> {
    let storage = state
        .storage
        .clone()
        .ok_or_else(|| Miss::stop("Lemonade did not say where it keeps model files."))?;
    let args = crate::lemonade::lemonade_sdcpp_args(model.id.clone(), storage, env.proxy.clone())
        .await
        .map_err(Miss::stop)?;
    let saved = json!({ "sdcpp_args": args });
    let route = options_route(&model.name);
    ask(server, "POST", &route, Some(saved), cancel).await?;
    if loaded {
        let unload = json!({ "model_name": model.name });
        ask(server, "POST", UNLOAD_ROUTE, Some(unload), cancel).await?;
    }
    Ok(())
}

/// Draw on one entry's Lemonade server.
#[cfg(test)]
pub async fn draw_on(
    entry: &Entry,
    server: &Server,
    args: &ImageArgs,
    seed: u64,
    cancel: &CancellationToken,
    env: &Env,
) -> Result<Made, Miss> {
    draw_drawn(entry, server, args, seed, cancel, env)
        .await
        .map(|drawn| drawn.made)
}

/// [`draw_on`], with what it resolved (`generateWith`): the request's
/// sampler or the family's, no LoRAs, `NO_TILING` for a seamless request,
/// and `TRANSPARENCY_LOST` when Ming's clear start came back opaque.
pub async fn draw_drawn(
    entry: &Entry,
    server: &Server,
    args: &ImageArgs,
    seed: u64,
    cancel: &CancellationToken,
    env: &Env,
) -> Result<Drawn, Miss> {
    // What a probe does in the window: a server that is not there, or that
    // has not got the model, is one to pass over.
    if server.base_url.is_empty() {
        return Err(Miss::pass(format!("No server address — {SECTION}.")));
    }
    let state = server_state(server, cancel).await.map_err(|miss| Miss {
        pass_over: miss.message != "Cancelled.",
        ..miss
    })?;
    let (model, family) = ready(entry, &state).map_err(Miss::pass)?;
    let editing = !args.edit.is_empty();
    let framed_args;
    let (args, framed) = if editing && args.mask.is_some() {
        let (a, f) = frame_masked_edit(args).map_err(Miss::stop)?;
        framed_args = a;
        (&framed_args, f)
    } else {
        (args, None)
    };
    if editing && !state.edits.contains(bare_name(&model.name)) {
        return Err(Miss::pass(format!(
            "{} on Lemonade can't edit — {SECTION} → Add editing.",
            label_of(&model)
        ))
        .of_kind(haruspex_core::job_images::ImageErrorKind::Unconfigured));
    }

    let name = bare_name(&model.name);
    if state.stale.contains(name) {
        let loaded = state.loaded_image.as_deref() == Some(name);
        refresh_options(server, &model, &state, loaded, cancel, env).await?;
    }

    // Both families draw transparent pictures. A tiling texture is opaque by
    // nature; asked for both, it would tile (`transparentStart`). An edit
    // draws from its pictures: no clear start or RGBA phrase.
    let transparent = !editing && args.transparent && !args.seamless;
    let (prompt, canvas) = if editing {
        (args.prompt.clone(), None)
    } else {
        start_for(family, args, transparent).map_err(Miss::stop)?
    };
    let size = (args.width, args.height);
    let sampler = args
        .sampler
        .clone()
        .unwrap_or_else(|| family_sampler(family));
    let body = generation_body_with(
        &model.name,
        &prompt,
        &args.negative_prompt,
        &sampler,
        seed,
        size,
        canvas.as_deref(),
    )
    .map_err(Miss::stop)?;

    // An edit's pictures travel as file parts beside the fields
    // (`buildEditFields`), so the limit on the prompt's block doesn't reach them.
    let (route, body) = if editing {
        (EDITS_ROUTE, edit_fields(body))
    } else {
        (GENERATE_ROUTE, body)
    };
    let mut attempt = 1;
    let answer = loop {
        let mut call = request(server, "POST", route, Some(body.clone()));
        call.timeout_ms = GENERATE_TIMEOUT_MS;
        let sent = if editing {
            send_form(
                call,
                &args.edit,
                args.mask.as_deref(),
                cancel,
                crate::lemonade::LEMONADE,
                miss_of,
            )
            .await
        } else {
            stoppable(call, cancel, lemonade_json, miss_of).await
        };
        match sent {
            Err(miss) if attempt < EMPTY_RESULT_ATTEMPTS && miss.message.contains(EMPTY_RESULT) => {
                attempt += 1;
                tokio::select! {
                    _ = cancel.cancelled() => return Err(Miss::stop("Cancelled.")),
                    _ = tokio::time::sleep(env.retry_wait) => {}
                }
            }
            out => break out?,
        }
    };
    let none = || Miss::stop("Lemonade returned no image.");
    let b64 = answer
        .pointer("/data/0/b64_json")
        .and_then(Value::as_str)
        .ok_or_else(none)?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b64)
        .map_err(|_| none())?;
    let bytes = match framed {
        Some(f) => f.place(&bytes).map_err(Miss::stop)?,
        None => bytes,
    };

    // Ming's clear start rides in the prompt; a server that dropped it hands
    // back a solid picture without a word.
    let lost = canvas.is_some()
        && haruspex_core::image_ops::ops::image_transparent_fraction(bytes.clone())
            .is_ok_and(|clear| clear <= 0.0);
    let mut notes = seen_notes(&bytes, transparent && !lost);
    if lost {
        notes.push(TRANSPARENCY_LOST.to_string());
    }
    if family == Family::Qwen21 {
        notes.push(NON_COMMERCIAL.to_string());
    }
    Ok(Drawn {
        made: Made {
            bytes,
            seed,
            model: model.id,
            served_by: served_by(server),
            notes,
            cost_usd: None,
        },
        resolved: Resolved {
            sampler,
            loras: Vec::new(),
            seam_failed: (args.seamless && !editing).then(|| NO_TILING.to_string()),
            transparency_failed: lost.then(|| TRANSPARENCY_LOST.to_string()),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::extract::State;
    use axum::http::{HeaderMap, StatusCode};
    use axum::routing::{get, post};
    use axum::Json;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    const KEY: &str = "sk-lemonade-secret";

    fn env() -> Env {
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

    fn call(extra: Value) -> ImageArgs {
        let mut call = json!({ "prompt": "a red fox" });
        for (k, v) in extra.as_object().unwrap() {
            call[k] = v.clone();
        }
        super::super::image::parse_args(&call).unwrap()
    }

    /// A small picture in three colours, its last column clear if `alpha`.
    fn png(alpha: bool) -> Vec<u8> {
        let last = if alpha {
            [0, 0, 0, 0]
        } else {
            [255, 255, 0, 255]
        };
        let columns = [[255, 0, 0, 255], [0, 0, 255, 255], [0, 255, 0, 255], last];
        let img = image::RgbaImage::from_fn(4, 4, |x, _| image::Rgba(columns[x as usize]));
        let mut out = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    fn solid() -> Vec<u8> {
        png(false)
    }

    fn health() -> Value {
        json!({
            "version": "2026.43.3",
            "all_models_loaded": [
                { "type": "llm", "model_name": "Qwen" },
                { "type": "image", "model_name": "user.Ming-Image-0.2-Design-GGUF" }
            ]
        })
    }

    fn system_info(state: &str) -> Value {
        json!({
            "devices": { "amd_gpu": [{ "available": true, "name": "Radeon R9700" }], "nvidia_gpu": {} },
            "model_storage": { "path": "/var/lemonade" },
            "recipes": { "sd-cpp": { "default_backend": "vulkan",
                "backends": { "cpu": { "state": "unsupported" }, "vulkan": { "state": state } } } }
        })
    }

    fn models() -> Value {
        json!({ "data": [
            { "id": "Ming-Image-0.2-Design-GGUF", "downloaded": true,
              "recipe_options": { "sdcpp_args": "--diffusion-fa --vae-tiling" } },
            { "id": "Qwen-Image-2.1-Turbo-GGUF", "downloaded": false },
            { "id": "Old", "downloaded": true,
              "recipe_options": { "sdcpp_args": "--vae-tiling --backend  te=cpu" } }
        ] })
    }

    #[test]
    fn the_servers_state_is_read_as_the_window_reads_it() {
        let state = read_server(&health(), &system_info("installed"), &models());
        assert_eq!(state.version, "2026.43.3");
        assert_eq!(state.gpu.as_deref(), Some("Radeon R9700"));
        assert_eq!(state.storage.as_deref(), Some("/var/lemonade"));
        assert!(state.usable);
        assert_eq!(
            state.loaded_image.as_deref(),
            Some("Ming-Image-0.2-Design-GGUF")
        );
        assert!(state.downloaded.contains("Ming-Image-0.2-Design-GGUF"));
        assert!(!state.downloaded.contains("Qwen-Image-2.1-Turbo-GGUF"));
        assert_eq!(state.stale, HashSet::from(["Old".to_string()]));
        // An engine it can install counts; one it cannot run does not.
        assert!(read_server(&health(), &system_info("installable"), &models()).usable);
        assert!(!read_server(&health(), &system_info("unsupported"), &models()).usable);
        // A server that says nothing.
        let blank = read_server(&json!({}), &json!({}), &json!(null));
        assert_eq!(blank.version, "unknown version");
        assert!(!blank.usable);
        assert!(!stale_args("--backend vulkan --te=cpu"));
        assert!(!stale_args("--backendte=cpu"));
    }

    #[test]
    fn the_request_is_the_one_the_window_sends() {
        let body = generation_body("user.M", Family::Ming, "a fox", 7, (1024, 1024), None).unwrap();
        assert_eq!(
            body,
            json!({
                "model": "user.M",
                "prompt": "<sd_cpp_extra_args>{\"seed\":7,\"width\":1024,\"height\":1024,\"sample_params\":{\"sample_steps\":12,\"sample_method\":\"euler\",\"guidance\":{\"txt_cfg\":1}}}</sd_cpp_extra_args> a fox",
                "size": "1024x1024",
                "seed": 7,
                "n": 1,
                "response_format": "b64_json"
            })
        );
        let huge = "A".repeat(MAX_EXTRAS_CHARS);
        assert!(
            generation_body("m", Family::Ming, "x", 1, (8, 8), Some(&huge))
                .unwrap_err()
                .starts_with("This request is too large for Lemonade (")
        );
    }

    /// A Lemonade server with Ming installed.
    #[derive(Clone, Default)]
    struct Fake {
        /// The sd-cpp engine's state; `installed` when empty.
        engine: Arc<Mutex<String>>,
        posted: Arc<Mutex<Vec<Value>>>,
        /// What each generation answers, in turn; the last one repeats.
        answers: Arc<Mutex<Vec<(StatusCode, Value)>>>,
        keys: Arc<Mutex<Vec<String>>>,
        /// Ming has vision weights, so it edits.
        vision: Arc<Mutex<bool>>,
        /// Each edit form, as the text it was sent as.
        edits: Arc<Mutex<Vec<String>>>,
    }

    fn picture(bytes: Vec<u8>) -> (StatusCode, Value) {
        let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
        (StatusCode::OK, json!({ "data": [{ "b64_json": b64 }] }))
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
        if fake.answers.lock().unwrap().is_empty() {
            *fake.answers.lock().unwrap() = vec![picture(solid())];
        }
        let app = axum::Router::new()
            .route(
                "/api/v1/health",
                get(|State(fake): State<Fake>, headers: HeaderMap| async move {
                    note_key(&fake, &headers);
                    Json(health())
                }),
            )
            .route(
                "/api/v1/system-info",
                get(|State(fake): State<Fake>| async move {
                    let engine = fake.engine.lock().unwrap().clone();
                    Json(system_info(if engine.is_empty() {
                        "installed"
                    } else {
                        &engine
                    }))
                }),
            )
            .route(
                "/api/v1/models",
                get(|State(fake): State<Fake>| async move {
                    let mut all = models();
                    if *fake.vision.lock().unwrap() {
                        all["data"][0]["checkpoints"] = json!({ "main": "m.gguf", "llm_vision": "v.gguf" });
                    }
                    Json(all)
                }),
            )
            .route(
                "/api/v1/images/edits",
                post(|State(fake): State<Fake>, body: axum::body::Bytes| async move {
                    fake.edits
                        .lock()
                        .unwrap()
                        .push(String::from_utf8_lossy(&body).into_owned());
                    let (status, answer) = picture(solid());
                    (status, Json(answer))
                }),
            )
            .route(
                "/api/v1/images/generations",
                post(
                    |State(fake): State<Fake>, headers: HeaderMap, Json(body): Json<Value>| async move {
                        note_key(&fake, &headers);
                        let mut posted = fake.posted.lock().unwrap();
                        let answers = fake.answers.lock().unwrap();
                        let (status, answer) = answers[posted.len().min(answers.len() - 1)].clone();
                        posted.push(body);
                        (status, Json(answer))
                    },
                ),
            )
            .with_state(fake);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Server {
            base_url: format!("http://{addr}"),
            api_key: KEY.into(),
        }
    }

    fn entry(model: &str) -> Entry {
        Entry {
            name: "Ming on Lemonade".into(),
            backend: LEMONADE.into(),
            model: model.into(),
            ..Entry::default()
        }
    }

    async fn make(server: &Server, model: &str, args: &ImageArgs) -> Result<Made, Miss> {
        draw_on(
            &entry(model),
            server,
            args,
            7,
            &CancellationToken::new(),
            &env(),
        )
        .await
    }

    #[tokio::test]
    async fn a_picture_is_one_request_to_the_installed_model() {
        let fake = Fake::default();
        let server = serve(fake.clone()).await;

        let made = make(&server, "ming", &call(json!({}))).await.unwrap();
        assert_eq!(made.bytes, solid());
        assert_eq!((made.seed, made.model.as_str()), (7, "ming"));
        assert!(made.served_by.starts_with("Lemonade at 127.0.0.1:"));
        assert_eq!(made.notes, Vec::<String>::new());
        let posted = fake.posted.lock().unwrap().clone();
        assert_eq!(posted.len(), 1);
        assert_eq!(posted[0]["model"], "user.Ming-Image-0.2-Design-GGUF");
        assert_eq!(posted[0]["seed"], 7);
        assert_eq!(posted[0]["size"], "1024x1024");
        assert!(posted[0]["prompt"]
            .as_str()
            .unwrap()
            .ends_with("</sd_cpp_extra_args> a red fox"));
        let keys = fake.keys.lock().unwrap().clone();
        assert!(!keys.is_empty());
        assert!(keys.iter().all(|key| key == &format!("Bearer {KEY}")));
    }

    #[tokio::test]
    async fn an_edit_is_a_form_to_a_model_with_vision_weights() {
        let fake = Fake::default();
        let server = serve(fake.clone()).await;
        let mut ming = entry("ming");
        ming.url = server.base_url.clone();
        ming.api_key = KEY.into();
        let edit = ImageArgs {
            edit: vec![haruspex_core::job_images::EditPicture {
                name: "fox.png".into(),
                bytes: solid(),
            }],
            transparent: true,
            ..call(json!({ "prompt": "make it night" }))
        };

        // Without its vision weights it can't, and says where to add them.
        assert!(!capabilities_of(&ming).await.edit);
        let miss = make(&server, "ming", &edit).await.unwrap_err();
        assert!(miss.pass_over);
        assert_eq!(
            miss.message,
            "Ming-Image 0.2 Design on Lemonade can't edit — Settings → Image generation → Add editing."
        );
        assert!(fake.edits.lock().unwrap().is_empty());

        *fake.vision.lock().unwrap() = true;
        let caps = capabilities_of(&ming).await;
        assert!(caps.edit && caps.transparency);
        assert_eq!(caps.max_edit_images, 3);
        let made = make(&server, "ming", &edit).await.unwrap();
        assert_eq!(made.bytes, solid());
        assert!(made.notes.is_empty(), "{:?}", made.notes);
        let form = fake.edits.lock().unwrap()[0].clone();
        for want in [
            "name=\"image[]\"; filename=\"fox.png\"",
            "name=\"model\"\r\n\r\nuser.Ming-Image-0.2-Design-GGUF\r\n",
            "name=\"n\"\r\n\r\n1\r\n",
        ] {
            assert!(form.contains(want), "{want:?} missing from the form");
        }
        assert!(form.contains("</sd_cpp_extra_args> make it night"));
        assert!(!form.contains("init_image"));
        assert!(fake.posted.lock().unwrap().is_empty());
    }

    fn png_of(img: &image::RgbaImage) -> Vec<u8> {
        png::encode_rgba(img, "test").unwrap()
    }

    /// A 200×100 canvas and a mask over x 120–160, y 40–60.
    fn masked_canvas() -> (Vec<u8>, Vec<u8>) {
        let canvas = image::RgbaImage::from_pixel(200, 100, image::Rgba([10, 20, 30, 255]));
        let held = image::GrayImage::from_fn(200, 100, |x, y| {
            image::Luma([if (120..160).contains(&x) && (40..60).contains(&y) {
                255
            } else {
                0
            }])
        });
        let mut mask_png = Vec::new();
        image::DynamicImage::ImageLuma8(held)
            .write_to(
                &mut std::io::Cursor::new(&mut mask_png),
                image::ImageFormat::Png,
            )
            .unwrap();
        (png_of(&canvas), mask_png)
    }

    #[test]
    fn a_masked_edit_sends_the_window_around_the_mask_and_no_mask() {
        let (canvas, held) = masked_canvas();
        let args = ImageArgs {
            edit: vec![haruspex_core::job_images::EditPicture {
                name: "canvas.png".into(),
                bytes: canvas,
            }],
            mask: Some(held),
            ..call(json!({ "prompt": "add a buoy" }))
        };
        let (sent, framed) = frame_masked_edit(&args).unwrap();
        let framed = framed.unwrap();
        assert_eq!(sent.mask, None);
        // 40×20 grown by 32 a side (the least margin), inside the canvas.
        assert_eq!(
            framed.window,
            Window {
                x: 88,
                y: 8,
                width: 104,
                height: 84
            }
        );
        let window = png::decode_rgba(&sent.edit[0].bytes, "w").unwrap();
        assert_eq!(window.dimensions(), (104, 84));
        assert_eq!((sent.width % 16, sent.height % 16), (0, 0));
        assert!(sent.width > sent.height);

        // The answer, at whatever size, goes back over the canvas there.
        let answer =
            image::RgbaImage::from_pixel(sent.width, sent.height, image::Rgba([250, 0, 0, 255]));
        let placed = png::decode_rgba(&framed.place(&png_of(&answer)).unwrap(), "p").unwrap();
        assert_eq!(placed.dimensions(), (200, 100));
        assert_eq!(placed.get_pixel(140, 50).0, [250, 0, 0, 255]);
        assert_eq!(placed.get_pixel(20, 50).0, [10, 20, 30, 255]);
    }

    #[tokio::test]
    async fn a_masked_edit_reaches_lemonade_without_its_mask() {
        let fake = Fake::default();
        *fake.vision.lock().unwrap() = true;
        let server = serve(fake.clone()).await;
        let (canvas, held) = masked_canvas();
        let edit = ImageArgs {
            edit: vec![haruspex_core::job_images::EditPicture {
                name: "canvas.png".into(),
                bytes: canvas,
            }],
            mask: Some(held),
            ..call(json!({ "prompt": "add a buoy" }))
        };
        let made = make(&server, "ming", &edit).await.unwrap();
        let form = fake.edits.lock().unwrap()[0].clone();
        assert!(form.contains("name=\"image[]\"; filename=\"canvas.png\""));
        assert!(!form.contains("name=\"mask\""));
        // The whole canvas comes back, ready to paste through the mask.
        let out = png::decode_rgba(&made.bytes, "made").unwrap();
        assert_eq!(out.dimensions(), (200, 100));
    }

    #[tokio::test]
    async fn a_transparent_ming_starts_clear_and_a_solid_answer_is_said() {
        let fake = Fake::default();
        // Came back with real alpha, then with none.
        *fake.answers.lock().unwrap() = vec![picture(png(true)), picture(solid())];
        let server = serve(fake.clone()).await;
        let cutout = call(json!({ "transparent": true }));

        let made = make(&server, "ming", &cutout).await.unwrap();
        assert_eq!(made.notes, Vec::<String>::new());
        let sent = fake.posted.lock().unwrap()[0]["prompt"].to_string();
        assert!(sent.contains("init_image"));
        assert!(sent.contains("\\\"strength\\\":0.9"));
        assert!(sent.contains("RGBA, 4-channel, transparent background. a red fox"));

        let lost = make(&server, "ming", &cutout).await.unwrap();
        assert_eq!(lost.notes, [TRANSPARENCY_LOST]);
    }

    #[tokio::test]
    async fn a_server_or_model_that_is_not_ready_is_passed_over() {
        let fake = Fake::default();
        let server = serve(fake.clone()).await;
        let args = call(json!({}));
        let pass = |miss: Miss| {
            assert!(miss.pass_over, "{}", miss.message);
            miss.message
        };

        assert_eq!(
            pass(make(&server, "", &args).await.unwrap_err()),
            "No model is chosen — Settings → Image generation."
        );
        let label = label_of(
            &crate::lemonade::lemonade_catalogue()
                .into_iter()
                .find(|m| m.id == "qwen21")
                .unwrap(),
        )
        .to_string();
        assert_eq!(
            pass(make(&server, "qwen21", &args).await.unwrap_err()),
            format!(
                "{label} is not installed on the server — Settings → Image generation → Install."
            )
        );
        *fake.engine.lock().unwrap() = "unsupported".into();
        assert_eq!(
            pass(make(&server, "ming", &args).await.unwrap_err()),
            "Lemonade 2026.43.3 on Radeon R9700 cannot run stable-diffusion.cpp on this hardware."
        );
        let unset = Server {
            base_url: String::new(),
            api_key: String::new(),
        };
        assert_eq!(
            pass(make(&unset, "ming", &args).await.unwrap_err()),
            "No server address — Settings → Image generation."
        );
        assert!(fake.posted.lock().unwrap().is_empty());

        // A port nothing listens on.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        let down = Server {
            base_url: format!("http://{addr}"),
            api_key: KEY.into(),
        };
        let gone = pass(make(&down, "ming", &args).await.unwrap_err());
        assert!(!gone.contains(KEY), "{gone}");
    }

    #[tokio::test]
    async fn a_refusal_and_an_empty_answer_are_sentences_without_the_key() {
        let fake = Fake::default();
        *fake.answers.lock().unwrap() = vec![(
            StatusCode::BAD_REQUEST,
            json!({ "error": { "message": "prompt too long" } }),
        )];
        let server = serve(fake.clone()).await;
        let args = call(json!({}));

        let refused = make(&server, "ming", &args).await.unwrap_err();
        assert_eq!(
            refused.message,
            "Lemonade refused /api/v1/images/generations: prompt too long"
        );
        // The request's own fault: not one to try on another model.
        assert!(!refused.pass_over);
        assert!(!refused.message.contains(KEY));

        *fake.answers.lock().unwrap() = vec![(StatusCode::INTERNAL_SERVER_ERROR, json!("oops"))];
        assert_eq!(
            make(&server, "ming", &args).await.unwrap_err().message,
            "Lemonade refused /api/v1/images/generations: status 500"
        );
        *fake.answers.lock().unwrap() = vec![(StatusCode::OK, json!({ "data": [] }))];
        assert_eq!(
            make(&server, "ming", &args).await.unwrap_err().message,
            "Lemonade returned no image."
        );
        // It could not start the model: the next may fit.
        *fake.answers.lock().unwrap() = vec![(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({ "error": { "message": "failed to load the model" } }),
        )];
        assert!(make(&server, "ming", &args).await.unwrap_err().pass_over);
    }

    #[tokio::test]
    async fn sd_servers_empty_result_is_asked_again_three_times_at_most() {
        let empty = || {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                json!({ "error": { "message": "generate_image returned no results" } }),
            )
        };
        let fake = Fake::default();
        *fake.answers.lock().unwrap() = vec![empty(), empty(), picture(solid())];
        let server = serve(fake.clone()).await;
        let args = call(json!({}));
        assert!(make(&server, "ming", &args).await.is_ok());
        assert_eq!(fake.posted.lock().unwrap().len(), 3);

        fake.posted.lock().unwrap().clear();
        *fake.answers.lock().unwrap() = vec![empty()];
        let failed = make(&server, "ming", &args).await.unwrap_err();
        assert!(failed
            .message
            .ends_with("generate_image returned no results"));
        assert_eq!(fake.posted.lock().unwrap().len(), 3);
    }

    #[tokio::test]
    async fn a_stopped_turn_drops_the_request() {
        let fake = Fake::default();
        let server = serve(fake.clone()).await;
        let cancel = CancellationToken::new();
        cancel.cancel();
        let stopped = draw_on(
            &entry("ming"),
            &server,
            &call(json!({})),
            7,
            &cancel,
            &env(),
        )
        .await;
        let miss = stopped.unwrap_err();
        assert_eq!(miss.message, "Cancelled.");
        assert!(!miss.pass_over);
        assert!(fake.posted.lock().unwrap().is_empty());
    }
}
