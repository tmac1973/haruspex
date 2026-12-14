//! `upscale_image` with no window.
//!
//! The window's tool (`src/lib/agent/tools/image-upscale.ts`) and its route
//! (`upscaleForTool` in `src/lib/image/forTool.ts`): a picture made two or
//! four times larger with Real-ESRGAN. The upscalers in Settings → Image
//! generation → Upscalers (llama-toolchest instances) are tried first, in
//! order, then the image models that upscale with their own server's
//! upscaler: the bundled engine, Lemonade and ComfyUI. The result is
//! finished at the size asked for with the source's alpha put back
//! ([`haruspex_core::image_ops::upscale::finish_upscale`]), kept in the image
//! cache, and saved to `path` if asked. As in the window, it isn't shown to a
//! model that sees: it is the source, bigger.
//!
//! What differs, because nobody is there:
//!
//! - `background` is not honoured: the call waits for its picture;
//! - what a probe learns is not written back to Settings.

use base64::Engine;
use haruspex_core::inference::CancellationToken;
use haruspex_core::job_images::{EditPicture, ImageErrorKind};
use haruspex_core::tools::{ToolExecContext, ToolOutput};
use serde_json::{json, Value};

use super::image::{
    app_env, entries_with_keys, keep_picture, miss_of, place_of, runs_here, stoppable, Entry, Env,
    Miss, MODELS_ROUTE, NOT_SET_UP, SECTION, TOOLCHEST,
};
use super::music::{call_error, Server};
use super::{
    api_key, cache_url, failed, owner_of, prepare_save, read_picture, save_image_in, saved_line,
    setting, trimmed, TurnMedia,
};
use haruspex_core::db::InstanceDb;

/// The longest edge a result may have: a 16 MP picture stays inside the cache.
pub const MAX_EDGE: u32 = 4096;

/// Where the upscalers are set, for messages (`UPSCALERS_SECTION.image`).
const UPSCALERS: &str = "Settings → Image generation → Upscalers";

/// The route a toolchest build lists for an image upscaler, and serves.
const TOOLCHEST_API: &str = "images.upscale";
const TOOLCHEST_ROUTE: &str = "/v1/images/upscale";
/// llama-toolchest answers an upscale when it is done (`SYNC_TIMEOUT_MS`).
const TOOLCHEST_TIMEOUT_MS: u64 = 900_000;

/// Lemonade's Real-ESRGAN, which `/api/v1/images/upscale` runs on sd-cpp.
pub const LEMONADE_UPSCALER: &str = "RealESRGAN-x4plus";
const LEMONADE_ROUTE: &str = "/api/v1/images/upscale";
const LEMONADE_TIMEOUT_MS: u64 = 900_000;

/// The bundled engine's upscale, model load included (`GENERATE_TIMEOUT_MS`).
const LOCAL_TIMEOUT_MS: u64 = 600_000;

/// `upscale_image`'s graph's output node (`UPSCALE_OUTPUT`).
const COMFY_OUTPUT: &str = "4";

/// Said when no image model can upscale (`NO_UPSCALE_SENTENCE`).
pub const NO_UPSCALE: &str = "The image generation in Settings → Image generation can't upscale pictures. The bundled engine, ComfyUI and Lemonade can, once their upscaler is installed in Settings → Image generation, and a llama-toolchest upscaler can, added in Settings → Image generation → Upscalers.";

/// The size to finish at: `scale` times the source, brought down to fit
/// [`MAX_EDGE`], with a note when it was; or why it can't be made larger
/// (`targetSize`).
pub fn target_size(width: u32, height: u32, scale: u32) -> Result<Target, String> {
    let longest = width.max(height);
    // The model always makes ×4, and the engines stop at 8192 px.
    if longest > MAX_EDGE / 2 {
        return Err(format!(
            "It is {longest} px on its longest side; pictures up to {} px can be upscaled.",
            MAX_EDGE / 2
        ));
    }
    let fit = f64::from(scale).min(f64::from(MAX_EDGE) / f64::from(longest.max(1)));
    let width = (f64::from(width) * fit).round() as u32;
    let height = (f64::from(height) * fit).round() as u32;
    let note = (fit < f64::from(scale))
        .then(|| format!("Made {width}×{height}, the most it makes ({MAX_EDGE} px)."));
    Ok(Target {
        width,
        height,
        note,
    })
}

/// The size an upscale finishes at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub width: u32,
    pub height: u32,
    /// Said when it was brought down to fit.
    pub note: Option<String>,
}

/// One upscaler in Settings → Image generation → Upscalers (`imageUpscalers`).
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Upscaler {
    /// Its id in the list.
    pub id: String,
    pub name: String,
    pub url: String,
    pub key_id: String,
    /// Read from the key store; never printed.
    pub api_key: String,
    /// The toolchest instance it runs.
    pub model: String,
    pub disabled: bool,
}

impl std::fmt::Debug for Upscaler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Upscaler")
            .field("name", &self.name)
            .field("url", &self.url)
            .field("model", &self.model)
            .field("disabled", &self.disabled)
            .finish_non_exhaustive()
    }
}

/// Every image upscaler Settings keeps, turned off or not, in order.
pub fn read_upscalers(saved: Option<&Value>) -> Vec<Upscaler> {
    let text = |entry: &Value, key: &str| trimmed(entry.get(key)).to_string();
    saved
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|entry| Upscaler {
            id: text(entry, "id"),
            name: text(entry, "name"),
            url: text(entry, "url"),
            key_id: text(entry, "keyId"),
            api_key: String::new(),
            model: text(entry, "model"),
            disabled: entry.get("disabled").and_then(Value::as_bool) == Some(true),
        })
        .collect()
}

/// The upscalers that are on, with their API keys read.
async fn upscalers_with_keys(db: &InstanceDb) -> Vec<Upscaler> {
    upscalers_on(db, "imageUpscalers").await
}

/// The upscalers in the `key` list that are on, with their API keys read.
pub async fn upscalers_on(db: &InstanceDb, key: &str) -> Vec<Upscaler> {
    let mut on: Vec<Upscaler> = read_upscalers(setting(db, key).as_ref())
        .into_iter()
        .filter(|u| !u.disabled)
        .collect();
    for upscaler in &mut on {
        upscaler.api_key = api_key(db, &upscaler.key_id).await.unwrap_or_default();
    }
    on
}

/// An image model that upscales with its own server's upscaler, or may (no
/// probe has said): the bundled engine, ComfyUI and Lemonade
/// (`modelUpscales`). A toolchest server's upscalers are entries of their
/// own, and OpenRouter has none.
pub fn model_upscales(entry: &Entry) -> bool {
    if entry.backend == TOOLCHEST || entry.backend == super::image_openrouter::OPENROUTER {
        return false;
    }
    runs_here(&entry.backend) && entry.upscale.unwrap_or(true)
}

/// `upscale_image` can run here: an upscaler is on, or an image model that
/// may upscale (`anyEntryCan('upscale')`).
pub fn can_upscale(db: &InstanceDb) -> bool {
    read_upscalers(setting(db, "imageUpscalers").as_ref())
        .iter()
        .any(|u| !u.disabled)
        || super::image::read_entries(setting(db, "imageModels").as_ref())
            .iter()
            .any(|e| !e.disabled && model_upscales(e))
}

/// A toolchest instance able to upscale pictures, as the server lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListedUpscaler {
    pub id: String,
    pub state: String,
    /// How many times larger it makes a picture, when the server says.
    pub scale: Option<serde_json::Number>,
}

impl ListedUpscaler {
    /// What a probe keeps on its entry (`upscalerCaps` for a picture):
    /// its scale, ×4 when the server doesn't say, and no clip limits.
    pub fn caps(&self) -> Value {
        let scale = self.scale.clone().map_or_else(|| json!(4), Value::Number);
        json!({ "scale": scale, "limits": null })
    }
}

/// The image upscalers in a `/v1/models` answer (`upscalersIn`).
pub fn upscalers_in(listed: &Value) -> Vec<ListedUpscaler> {
    listed
        .get("data")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|m| {
            m.get("owned_by").and_then(Value::as_str) == Some(TOOLCHEST)
                && m.pointer("/meta/kind").and_then(Value::as_str) == Some("upscale")
                && m.pointer("/meta/api")
                    .and_then(Value::as_array)
                    .is_some_and(|api| api.iter().any(|a| a.as_str() == Some(TOOLCHEST_API)))
        })
        .map(|m| ListedUpscaler {
            id: trimmed(m.get("id")).to_string(),
            state: Some(trimmed(m.pointer("/meta/state")))
                .filter(|s| !s.is_empty())
                .unwrap_or("unknown")
                .to_string(),
            // A positive number only (`num`).
            scale: m.pointer("/meta/scale").and_then(|v| match v {
                Value::Number(n) if n.as_f64().is_some_and(|f| f > 0.0) => Some(n.clone()),
                _ => None,
            }),
        })
        .filter(|u| !u.id.is_empty())
        .collect()
}

/// A state a toolchest instance can't be used in (`usable`).
fn unusable(state: &str) -> bool {
    ["failed", "error", "disabled"].contains(&state)
}

/// What an upscale on one server came back with: the RGB picture, and which
/// backend made it.
#[derive(Debug)]
struct Upscaled {
    bytes: Vec<u8>,
    served_by: String,
}

/// A picture's bytes from an OpenAI-shaped upscale answer: the first
/// `b64_json` under `key` (`upscaleVia`).
fn answered(answer: &Value, key: &str, server: &str) -> Result<Vec<u8>, Miss> {
    let none = || Miss::stop(format!("{server} returned no upscaled picture."));
    let b64 = answer
        .get(key)
        .and_then(|list| list.get(0))
        .and_then(|first| first.get("b64_json"))
        .and_then(Value::as_str)
        .ok_or_else(none)?;
    base64::engine::general_purpose::STANDARD
        .decode(b64)
        .map_err(|_| none())
}

/// `upscaler`'s instance, read fresh from its server since it may have been
/// stopped or removed since the last read (`readyUpscaler`); or why not.
/// What it learns is kept on the entry, as a probe keeps it.
async fn ready_upscaler(
    upscaler: &Upscaler,
    server: &Server,
    cancel: &CancellationToken,
    env: &Env,
) -> Result<String, Miss> {
    let unconfigured = |m: String| Miss::pass(m).of_kind(ImageErrorKind::Unconfigured);
    if server.base_url.is_empty() {
        return Err(unconfigured(format!(
            "{} has no server — {UPSCALERS}.",
            upscaler.name
        )));
    }
    let id = upscaler.model.trim();
    if id.is_empty() {
        return Err(unconfigured(format!(
            "{} has no upscaler picked — {UPSCALERS}.",
            upscaler.name
        )));
    }
    let listed = stoppable(
        server.request("GET", MODELS_ROUTE, None),
        cancel,
        crate::toolchest::toolchest_json,
        |e, path| Miss::pass(call_error(e, path).message()),
    )
    .await?;
    let Some(found) = upscalers_in(&listed).into_iter().find(|u| u.id == id) else {
        return Err(unconfigured(format!(
            "{id} is not on {} any more.",
            server.host()
        )));
    };
    if unusable(&found.state) {
        return Err(unconfigured(format!(
            "{id} is {} — check it in llama-toolchest.",
            found.state
        )));
    }
    if let Some(db) = env.db.as_ref() {
        let caps = found.caps();
        super::save_caps(
            db,
            env.events.as_ref(),
            ("imageUpscalers", &upscaler.id),
            caps.clone(),
            |kept| *kept == caps,
        );
    }
    Ok(found.id)
}

/// A picture made larger by `upscaler` (`upscaleWithEntry`).
async fn on_upscaler(
    upscaler: &Upscaler,
    rgb_b64: &str,
    cancel: &CancellationToken,
    env: &Env,
) -> Result<Upscaled, Miss> {
    let server = Server {
        base_url: upscaler.url.trim().to_string(),
        api_key: upscaler.api_key.clone(),
    };
    let id = ready_upscaler(upscaler, &server, cancel, env).await?;
    let mut call = server.request(
        "POST",
        TOOLCHEST_ROUTE,
        Some(json!({ "model": id, "image": rgb_b64 })),
    );
    call.timeout_ms = TOOLCHEST_TIMEOUT_MS;
    let answer = stoppable(call, cancel, crate::toolchest::toolchest_json, miss_of).await?;
    Ok(Upscaled {
        bytes: answered(&answer, "images", "llama-toolchest")?,
        served_by: super::music::served_by(&server),
    })
}

/// Why an image model passed over can't upscale at all, as opposed to not
/// answering: the route says what can when every one is like this.
fn cannot(entry: &Entry) -> Miss {
    Miss::pass(format!("{} can't upscale pictures.", entry.name))
        .of_kind(ImageErrorKind::Unconfigured)
}

/// A miss that is [`cannot`]'s.
fn is_cannot(entry: &Entry, miss: &Miss) -> bool {
    miss.message == cannot(entry).message
}

/// An upscale on Lemonade's Real-ESRGAN, once the server says it is installed.
async fn on_lemonade(
    entry: &Entry,
    rgb_b64: &str,
    cancel: &CancellationToken,
) -> Result<Upscaled, Miss> {
    let server = Server {
        base_url: entry.url.trim().to_string(),
        api_key: entry.api_key.clone(),
    };
    if server.base_url.is_empty() {
        return Err(
            Miss::pass(format!("No Lemonade server is set — {SECTION}."))
                .of_kind(ImageErrorKind::Unconfigured),
        );
    }
    let state = super::image_lemonade::server_state(&server, cancel).await?;
    if !state.downloaded.contains(LEMONADE_UPSCALER) {
        return Err(cannot(entry));
    }
    let mut call = server.request(
        "POST",
        LEMONADE_ROUTE,
        Some(json!({ "model": LEMONADE_UPSCALER, "image": rgb_b64 })),
    );
    call.timeout_ms = LEMONADE_TIMEOUT_MS;
    let answer = super::image_lemonade::ask_call(call, cancel).await?;
    Ok(Upscaled {
        bytes: answered(&answer, "data", "Lemonade")?,
        served_by: super::image_lemonade::served_by(&server),
    })
}

/// The server's Real-ESRGAN x4plus, as the upscaler set installs it or under
/// a name of the user's, but not its anime variant (`findUpscaler`).
pub fn comfy_upscaler(names: &[String]) -> Option<&String> {
    names.iter().find(|name| {
        let lower = name.to_lowercase();
        ["realesrgan_x4plus", "realesrgan-x4plus", "realesrganx4plus"]
            .iter()
            .any(|stem| {
                lower
                    .match_indices(stem)
                    .any(|(at, _)| !lower[at + stem.len()..].starts_with("_anime"))
            })
    })
}

/// `upscale_image`'s graph (`upscaleGraph`): the picture through
/// `UpscaleModelLoader` and `ImageUpscaleWithModel`, which tiles it, so any
/// size the tool accepts fits.
pub fn comfy_graph(image: &str, model: &str, prefix: &str) -> Value {
    json!({
        "1": { "class_type": "LoadImage", "inputs": { "image": image } },
        "2": { "class_type": "UpscaleModelLoader", "inputs": { "model_name": model } },
        "3": {
            "class_type": "ImageUpscaleWithModel",
            "inputs": { "upscale_model": ["2", 0], "image": ["1", 0] }
        },
        "4": { "class_type": "SaveImage", "inputs": { "images": ["3", 0], "filename_prefix": prefix } }
    })
}

/// An upscale on a ComfyUI server's Real-ESRGAN, run as a graph like any other.
async fn on_comfy(
    entry: &Entry,
    rgb: &[u8],
    cancel: &CancellationToken,
    env: &Env,
) -> Result<Upscaled, Miss> {
    use super::comfy_graph::ComfyLister;
    let server = Server {
        base_url: entry.url.trim().to_string(),
        api_key: entry.api_key.clone(),
    };
    if server.base_url.is_empty() {
        return Err(Miss::pass(format!("No ComfyUI server is set — {SECTION}."))
            .of_kind(ImageErrorKind::Unconfigured));
    }
    let lister = super::image_comfy::Lister(&server);
    lister.get("/system_stats").await.map_err(Miss::pass)?;
    // A server that won't say has none.
    let names = super::comfy_graph::options_of(&lister, "UpscaleModelLoader", "model_name")
        .await
        .unwrap_or_default();
    let Some(model) = comfy_upscaler(&names).cloned() else {
        return Err(cannot(entry));
    };
    let picture = EditPicture {
        name: "image.png".into(),
        bytes: rgb.to_vec(),
    };
    let image =
        super::image_comfy::upload_as(&server, &picture, "haruspex-upscale", cancel).await?;
    let client_id = uuid::Uuid::new_v4().to_string();
    let graph = comfy_graph(&image, &model, &format!("haruspex/{client_id}"));
    let bytes = super::image_comfy::run(&server, graph, COMFY_OUTPUT, &client_id, cancel, env.poll)
        .await
        .map_err(|miss| {
            if miss.message == "The image backend returned no image." {
                Miss::stop("ComfyUI returned no upscaled picture.")
            } else {
                miss
            }
        })?;
    Ok(Upscaled {
        bytes,
        served_by: super::image_comfy::served_by(&server),
    })
}

/// An upscale on the bundled engine, started on the entry's model first as
/// the server needs one, with a full GPU said in words (`explained`).
async fn on_local(entry: &Entry, rgb: &[u8], env: &Env) -> Result<Upscaled, Miss> {
    use super::image_local::{start_miss, GPU_FULL, GPU_FULL_SENTENCE};
    let Some(engine) = env.local.as_ref() else {
        return Err(Miss::pass("This computer has no bundled image engine.")
            .of_kind(ImageErrorKind::Unconfigured));
    };
    if !engine.can_upscale() {
        return Err(cannot(entry));
    }
    engine.start(entry.model.trim()).await.map_err(start_miss)?;
    let b64 = engine.upscale(rgb, LOCAL_TIMEOUT_MS).await.map_err(|e| {
        let lower = e.to_lowercase();
        if GPU_FULL.iter().any(|sign| lower.contains(sign)) {
            Miss::pass(format!("{GPU_FULL_SENTENCE} ({e})"))
        } else {
            Miss::stop(e)
        }
    })?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b64.trim())
        .map_err(|_| Miss::stop("The image engine returned no upscaled picture."))?;
    Ok(Upscaled {
        bytes,
        served_by: "Bundled engine".to_string(),
    })
}

/// An upscale on one image model's own upscaler.
async fn on_model(
    entry: &Entry,
    rgb: &[u8],
    rgb_b64: &str,
    cancel: &CancellationToken,
    env: &Env,
) -> Result<Upscaled, Miss> {
    let done = match entry.backend.as_str() {
        super::image_local::LOCAL => on_local(entry, rgb, env).await,
        super::image_lemonade::LEMONADE => on_lemonade(entry, rgb_b64, cancel).await,
        super::image_comfy::COMFYUI => on_comfy(entry, rgb, cancel, env).await,
        _ => Err(cannot(entry)),
    };
    // Its server answered, upscaling or saying it can't: keep what it can
    // do, as the window's probe does, so the next call knows.
    if done.is_ok() || matches!(&done, Err(miss) if is_cannot(entry, miss)) {
        super::image_caps::keep(entry, env).await;
    }
    done
}

/// The image models to try, in order (`capableEntries` for an upscale):
/// those known to upscale, then those no probe has answered for.
fn model_order(on: &[Entry]) -> Vec<&Entry> {
    let candidates = || {
        on.iter()
            .filter(|e| e.backend != TOOLCHEST && runs_here(&e.backend))
    };
    let mut order: Vec<&Entry> = candidates().filter(|e| e.upscale == Some(true)).collect();
    order.extend(candidates().filter(|e| e.upscale.is_none()));
    order
}

/// The upscale on the image model the call named, or on the first image
/// model that upscales (`upscaleOnModel`, through `routeImage`).
async fn route_models(
    all: &[Entry],
    named: &str,
    rgb: &[u8],
    rgb_b64: &str,
    cancel: &CancellationToken,
    env: &Env,
) -> Result<Upscaled, Miss> {
    let on: Vec<Entry> = all.iter().filter(|e| !e.disabled).cloned().collect();
    if on.is_empty() {
        return Err(Miss::pass(NOT_SET_UP).of_kind(ImageErrorKind::Unconfigured));
    }
    if !named.is_empty() {
        let entry = super::image::named_entry(all, &on, named).map_err(Miss::stop)?;
        let can = |e: &Entry| model_upscales(e) && e.name != entry.name && e.upscale == Some(true);
        let refuse = || {
            let others: Vec<&str> = on
                .iter()
                .filter(|e| can(e))
                .map(|e| e.name.as_str())
                .collect();
            let who = if others.is_empty() {
                NO_UPSCALE.to_string()
            } else {
                format!("{} can.", others.join(", "))
            };
            Miss::stop(format!("{} can't upscale pictures. {who}", entry.name))
        };
        if !model_upscales(entry) {
            return Err(refuse());
        }
        return match on_model(entry, rgb, rgb_b64, cancel, env).await {
            Err(miss) if is_cannot(entry, &miss) => Err(refuse()),
            Err(miss) if miss.pass_over => Err(Miss {
                message: format!("{} isn't ready: {}", entry.name, miss.message),
                ..miss
            }),
            other => other,
        };
    }

    let order = model_order(&on);
    if order.is_empty() {
        return Err(Miss::pass(NO_UPSCALE).of_kind(ImageErrorKind::Unconfigured));
    }
    let mut missed: Vec<(&Entry, Miss)> = Vec::new();
    for entry in order {
        match on_model(entry, rgb, rgb_b64, cancel, env).await {
            Ok(done) => return Ok(done),
            Err(miss) if miss.pass_over => missed.push((entry, miss)),
            Err(miss) => return Err(miss),
        }
    }
    if missed.iter().all(|(entry, miss)| is_cannot(entry, miss)) {
        return Err(Miss::pass(NO_UPSCALE).of_kind(ImageErrorKind::Unconfigured));
    }
    if missed.len() == 1 {
        return Err(missed.remove(0).1);
    }
    let each = missed
        .iter()
        .map(|(entry, miss)| format!("{} ({}): {}", entry.name, place_of(entry), miss.message))
        .collect::<Vec<_>>()
        .join("; ");
    Err(Miss::pass(format!("No image model answered: {each}.")))
}

/// A picture made larger (`upscaleForTool`): by the upscaler the call names,
/// or the first in Settings → Image generation → Upscalers that answers,
/// else by an image model that upscales with its own server's upscaler; or a
/// sentence the model can pass on. RGB: the caller puts the alpha back.
async fn upscale(
    upscalers: &[Upscaler],
    models: &[Entry],
    named: &str,
    source: &[u8],
    cancel: &CancellationToken,
    env: &Env,
) -> Result<Upscaled, String> {
    let rgb = crate::image_engine::rgb_png(source)?;
    let rgb_b64 = base64::engine::general_purpose::STANDARD.encode(&rgb);
    let want = named.trim().to_lowercase();
    if !want.is_empty() {
        if let Some(upscaler) = upscalers.iter().find(|u| u.name.to_lowercase() == want) {
            return on_upscaler(upscaler, &rgb_b64, cancel, env)
                .await
                .map_err(|miss| miss.message);
        }
    }
    let mut reasons = Vec::new();
    if want.is_empty() {
        for upscaler in upscalers {
            match on_upscaler(upscaler, &rgb_b64, cancel, env).await {
                Ok(done) => return Ok(done),
                Err(miss) if miss.kind == ImageErrorKind::Cancelled => return Err(miss.message),
                Err(miss) => reasons.push(format!(
                    "{}: {}",
                    upscaler.name,
                    miss.message.trim_end_matches('.')
                )),
            }
        }
    }
    match route_models(models, named.trim(), &rgb, &rgb_b64, cancel, env).await {
        Ok(done) => Ok(done),
        Err(miss) if reasons.is_empty() || miss.kind == ImageErrorKind::Cancelled => {
            Err(miss.message)
        }
        Err(_) => Err(format!("No upscaler worked: {}.", reasons.join("; "))),
    }
}

/// The answer for a finished upscale (`upscaleAnswerText`).
pub fn answer(
    (width, height): (u32, u32),
    url: &str,
    served_by: &str,
    saved: Option<&str>,
    note: Option<&str>,
) -> String {
    let first = if served_by.is_empty() {
        format!("Upscaled to {width}×{height}.")
    } else {
        format!("Upscaled to {width}×{height} (backend: {served_by}).")
    };
    let mut lines = vec![
        first,
        format!(
            "Put ![upscaled picture]({url}) in your answer where it belongs; it needs no other images."
        ),
        saved
            .unwrap_or("It is only in the chat: no file was saved.")
            .to_string(),
    ];
    lines.extend(note.map(str::to_string));
    lines.join(" ")
}

pub async fn run(media: &TurnMedia, args: &Value, ctx: &ToolExecContext) -> ToolOutput {
    let scale = if args.get("scale").and_then(Value::as_u64) == Some(2) {
        2
    } else {
        4
    };
    let image_dir = match media.host.image_dir() {
        Ok(dir) => dir,
        Err(e) => return failed(format!("Could not upscale it: {e}")),
    };
    let source = match read_picture(
        trimmed(args.get("image")),
        "image",
        ctx,
        &media.user,
        &image_dir,
    ) {
        Ok(source) => source,
        Err(e) => return failed(e),
    };
    let size = match target_size(source.width, source.height, scale) {
        Ok(size) => size,
        Err(e) => return failed(e),
    };
    let path = trimmed(args.get("path"));
    if !path.is_empty() && !path.to_lowercase().ends_with(".png") {
        return failed("path must end in .png.");
    }
    let overwrite = args.get("overwrite").and_then(Value::as_bool) == Some(true);
    let target = if path.is_empty() {
        None
    } else {
        match prepare_save(ctx, path, overwrite) {
            Ok(target) => Some(target),
            Err(e) => return failed(e),
        }
    };

    let upscalers = upscalers_with_keys(&media.db).await;
    let models = entries_with_keys(&media.db).await;
    let env = app_env(&media.host, &media.db);
    let named = trimmed(args.get("model")).to_string();
    if let Some(place) = super::image_task::place(media, args, ctx) {
        if let Some(why) = super::image_task::unknown_model(media, args) {
            return failed(why);
        }
        let source_hash = match keep_picture(
            &media.user,
            &image_dir,
            &source.bytes,
            (source.width, source.height),
            owner_of(ctx),
        ) {
            Ok(hash) => hash,
            Err(e) => return failed(format!("Could not upscale it: {e}")),
        };
        let job = json!({
            "op": "upscale",
            "sourceHash": source_hash,
            "width": size.width,
            "height": size.height,
            "note": size.note,
        });
        let spec = super::image_task::spec(job, target.as_ref(), ctx, &named);
        return super::image_task::start(
            media,
            ctx,
            place,
            ("Upscaling a picture", spec),
            target,
            move |run| async move {
                let (bytes, finished, served_by) = make(
                    &upscalers,
                    &models,
                    &named,
                    source.bytes,
                    &size,
                    &run.cancel,
                    &env,
                )
                .await?;
                Ok(super::image_task::Finished {
                    op: "upscale",
                    bytes,
                    size: finished,
                    model: None,
                    seed: None,
                    served_by,
                    cost_usd: None,
                    alt: "upscaled picture".into(),
                    verb: "Upscaled".into(),
                    notes: size.note.into_iter().collect(),
                })
            },
        );
    }
    let upscaling = make(
        &upscalers,
        &models,
        &named,
        source.bytes,
        &size,
        &ctx.cancel,
        &env,
    );
    let made = crate::host_tools::progress::ticking("Upscaling", upscaling).await;
    let (png, (width, height), served_by) = match made {
        Ok(made) => made,
        Err(e) => return failed(e),
    };
    let hash = match keep_picture(
        &media.user,
        &image_dir,
        &png,
        (width, height),
        owner_of(ctx),
    ) {
        Ok(hash) => hash,
        Err(_) => return failed("The picture was upscaled but could not be stored."),
    };
    let saved = match &target {
        Some(target) => {
            let written = save_image_in(&media.user, &image_dir, target, &hash).await;
            Some(saved_line(target, written))
        }
        None => None,
    };
    ToolOutput::ok(answer(
        (width, height),
        &cache_url("haruspex-img", &hash),
        &served_by,
        saved.as_deref(),
        size.note.as_deref(),
    ))
}

/// The picture made larger and brought to its finished size, with its
/// alpha back (`upscaleForTool` and `image_store_upscaled`): the PNG, its
/// size, and the backend that upscaled it.
async fn make(
    upscalers: &[Upscaler],
    models: &[Entry],
    named: &str,
    source: Vec<u8>,
    size: &Target,
    cancel: &CancellationToken,
    env: &Env,
) -> Result<(Vec<u8>, (u32, u32), String), String> {
    let upscaled = upscale(upscalers, models, named, &source, cancel, env)
        .await
        .map_err(|e| format!("Could not upscale it: {e}"))?;
    let (width, height) = (size.width, size.height);
    let finished = tokio::task::spawn_blocking(move || {
        haruspex_core::image_ops::upscale::finish_upscale(&upscaled.bytes, &source, width, height)
    })
    .await
    .map_err(|e| e.to_string())
    .and_then(|done| done)
    .map_err(|e| format!("Could not upscale it: {e}"))?;
    Ok((
        finished.png,
        (finished.width, finished.height),
        upscaled.served_by,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image_engine::ImageEngineError;
    use axum::extract::State;
    use axum::routing::{get, post};
    use axum::Json;
    use base64::Engine as _;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    #[test]
    fn scales_and_brings_a_result_over_4096_px_down_to_fit_saying_so() {
        let plain = |w, h| Target {
            width: w,
            height: h,
            note: None,
        };
        assert_eq!(target_size(512, 384, 4).unwrap(), plain(2048, 1536));
        assert_eq!(target_size(512, 384, 2).unwrap(), plain(1024, 768));
        let fitted = target_size(1344, 768, 4).unwrap();
        assert_eq!((fitted.width, fitted.height), (4096, 2341));
        assert!(fitted.note.unwrap().contains("the most it makes"));
        assert!(target_size(3000, 2000, 2)
            .unwrap_err()
            .contains("up to 2048 px can be upscaled"));
    }

    #[test]
    fn the_answer_reads_as_the_windows() {
        assert_eq!(
            answer(
                (1024, 768),
                "haruspex-img://localhost/c",
                "llama-toolchest at compute2:9000",
                None,
                None
            ),
            "Upscaled to 1024×768 (backend: llama-toolchest at compute2:9000). Put ![upscaled picture](haruspex-img://localhost/c) in your answer where it belongs; it needs no other images. It is only in the chat: no file was saved."
        );
        assert_eq!(
            answer((8, 8), "u", "", Some("Wrote big.png."), Some("Made 8×8.")),
            "Upscaled to 8×8. Put ![upscaled picture](u) in your answer where it belongs; it needs no other images. Wrote big.png. Made 8×8."
        );
    }

    #[test]
    fn upscalers_are_read_from_settings_and_listed_from_the_server() {
        let saved = json!([
            { "id": "1", "name": "Big", "backend": "llama-toolchest", "url": " http://c:9000 ",
              "keyId": "k", "model": "esrgan" },
            { "id": "2", "name": "Off", "url": "http://c", "model": "x", "disabled": true }
        ]);
        let all = read_upscalers(Some(&saved));
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].url, "http://c:9000");
        assert_eq!(
            (all[0].key_id.as_str(), all[0].model.as_str()),
            ("k", "esrgan")
        );
        assert!(all[1].disabled);

        let listed = json!({ "data": [
            { "id": "esrgan", "owned_by": "llama-toolchest",
              "meta": { "kind": "upscale", "state": "stopped", "api": ["images.upscale"] } },
            { "id": "vid", "owned_by": "llama-toolchest",
              "meta": { "kind": "vupscale", "state": "running", "api": ["video.upscale.jobs"] } },
            { "id": "old", "owned_by": "llama-toolchest", "meta": { "kind": "upscale" } },
            { "id": "img", "owned_by": "llama-toolchest", "meta": { "kind": "image" } }
        ] });
        assert_eq!(
            upscalers_in(&listed),
            [ListedUpscaler {
                id: "esrgan".into(),
                state: "stopped".into(),
                scale: None
            }]
        );
        assert!(unusable("failed") && !unusable("stopped"));
    }

    fn model(name: &str, backend: &str, upscale: Option<bool>) -> Entry {
        Entry {
            name: name.into(),
            backend: backend.into(),
            upscale,
            ..Entry::default()
        }
    }

    #[test]
    fn image_models_that_may_upscale_are_tried_known_first() {
        assert!(model_upscales(&model("L", "local", None)));
        assert!(!model_upscales(&model("L", "local", Some(false))));
        assert!(!model_upscales(&model("T", "llama-toolchest", Some(true))));
        assert!(!model_upscales(&model("O", "openrouter", None)));
        assert!(!model_upscales(&model("F", "forge", None)));
        let on = [
            model("Unknown", "comfyui", None),
            model("No", "lemonade", Some(false)),
            model("Yes", "local", Some(true)),
            model("Tc", "llama-toolchest", Some(true)),
        ];
        let names: Vec<&str> = model_order(&on).iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["Yes", "Unknown"]);
    }

    #[test]
    fn comfyuis_real_esrgan_is_found_but_not_its_anime_one() {
        let names = |all: &[&str]| all.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            comfy_upscaler(&names(&[
                "RealESRGAN_x4plus_anime_6B.pth",
                "RealESRGAN_x4plus.pth"
            ])),
            Some(&"RealESRGAN_x4plus.pth".to_string())
        );
        assert_eq!(
            comfy_upscaler(&names(&["mine/realesrgan-x4plus.safetensors"])),
            Some(&"mine/realesrgan-x4plus.safetensors".to_string())
        );
        assert!(comfy_upscaler(&names(&[
            "RealESRGAN_x4plus_anime_6B.pth",
            "4x-UltraSharp.pth"
        ]))
        .is_none());
        let graph = comfy_graph("in.png", "RealESRGAN_x4plus.pth", "haruspex/c");
        assert_eq!(graph["3"]["class_type"], "ImageUpscaleWithModel");
        assert_eq!(graph["3"]["inputs"]["image"], json!(["1", 0]));
        assert_eq!(
            graph[COMFY_OUTPUT]["inputs"]["filename_prefix"],
            "haruspex/c"
        );
    }

    /// A small PNG with a transparent corner, as a sprite would have.
    fn sprite() -> Vec<u8> {
        let mut img = image::RgbaImage::from_pixel(4, 4, image::Rgba([200, 20, 20, 255]));
        img.put_pixel(0, 0, image::Rgba([0, 0, 0, 0]));
        haruspex_core::image_ops::png::encode_rgba(&img, "sprite").unwrap()
    }

    /// The picture each fake answers with.
    fn bigger() -> Vec<u8> {
        let img = image::RgbImage::from_pixel(16, 16, image::Rgb([1, 2, 3]));
        haruspex_core::image_ops::png::encode_rgb(&img, "big").unwrap()
    }

    #[derive(Clone, Default)]
    struct Toolchest {
        state: Arc<Mutex<String>>,
        sent: Arc<Mutex<Vec<Value>>>,
    }

    async fn toolchest(fake: Toolchest) -> String {
        let app = axum::Router::new()
            .route(
                "/v1/models",
                get(|State(fake): State<Toolchest>| async move {
                    let state = fake.state.lock().unwrap().clone();
                    Json(json!({ "data": [
                        { "id": "esrgan", "owned_by": "llama-toolchest",
                          "meta": { "kind": "upscale", "state": state, "api": ["images.upscale"], "scale": 4 } }
                    ] }))
                }),
            )
            .route(
                "/v1/images/upscale",
                post(|State(fake): State<Toolchest>, Json(body): Json<Value>| async move {
                    fake.sent.lock().unwrap().push(body);
                    let b64 = base64::engine::general_purpose::STANDARD.encode(bigger());
                    Json(json!({ "images": [{ "b64_json": b64 }] }))
                }),
            )
            .with_state(fake);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        format!("http://{addr}")
    }

    #[derive(Default)]
    struct Engine {
        upscaler: bool,
        started: Mutex<Vec<String>>,
    }

    #[async_trait::async_trait]
    impl super::super::image_local::LocalEngine for Engine {
        async fn start(&self, model_id: &str) -> Result<(), ImageEngineError> {
            self.started.lock().unwrap().push(model_id.into());
            Ok(())
        }
        async fn request(&self, _: &str, _: String, _: u64) -> Result<String, String> {
            Err("not drawing here".into())
        }
        fn can_upscale(&self) -> bool {
            self.upscaler
        }
        async fn upscale(&self, png: &[u8], _: u64) -> Result<String, String> {
            // The engine is handed RGB.
            let got = image::load_from_memory(png).unwrap();
            assert_eq!(got.color(), image::ColorType::Rgb8);
            Ok(base64::engine::general_purpose::STANDARD.encode(bigger()))
        }
    }

    fn env(engine: Option<Arc<Engine>>) -> Env {
        Env {
            poll: Duration::from_millis(5),
            retry_wait: Duration::from_millis(5),
            proxy: None,
            local: engine.map(|e| e as Arc<dyn super::super::image_local::LocalEngine>),
            openrouter_base: String::new(),
            db: None,
            events: None,
        }
    }

    fn upscaler(name: &str, url: &str) -> Upscaler {
        Upscaler {
            name: name.into(),
            url: url.into(),
            model: "esrgan".into(),
            ..Upscaler::default()
        }
    }

    #[tokio::test]
    async fn an_upscaler_on_a_toolchest_server_makes_it_larger_from_rgb() {
        let fake = Toolchest::default();
        *fake.state.lock().unwrap() = "running".into();
        let url = toolchest(fake.clone()).await;
        let cancel = CancellationToken::new();
        let done = upscale(
            &[upscaler("Big", &url)],
            &[],
            "",
            &sprite(),
            &cancel,
            &env(None),
        )
        .await
        .unwrap();
        assert_eq!(done.bytes, bigger());
        assert!(done.served_by.starts_with("llama-toolchest at 127.0.0.1:"));
        let sent = fake.sent.lock().unwrap()[0].clone();
        assert_eq!(sent["model"], "esrgan");
        let png = base64::engine::general_purpose::STANDARD
            .decode(sent["image"].as_str().unwrap())
            .unwrap();
        assert_eq!(
            image::load_from_memory(&png).unwrap().color(),
            image::ColorType::Rgb8
        );
    }

    #[tokio::test]
    async fn an_upscaler_that_cant_run_passes_to_the_bundled_engine() {
        let fake = Toolchest::default();
        *fake.state.lock().unwrap() = "failed".into();
        let url = toolchest(fake.clone()).await;
        let engine = Arc::new(Engine {
            upscaler: true,
            ..Engine::default()
        });
        let cancel = CancellationToken::new();
        let models = [model("Ming", "local", None)];
        let mut ming = models[0].clone();
        ming.model = "ming".into();
        let done = upscale(
            &[upscaler("Big", &url)],
            &[ming],
            "",
            &sprite(),
            &cancel,
            &env(Some(engine.clone())),
        )
        .await
        .unwrap();
        assert_eq!(done.served_by, "Bundled engine");
        assert_eq!(*engine.started.lock().unwrap(), ["ming"]);
        assert!(fake.sent.lock().unwrap().is_empty());

        // Named, the upscaler alone is tried, and says why it can't.
        let named = upscale(
            &[upscaler("Big", &url)],
            &models,
            "big",
            &sprite(),
            &cancel,
            &env(Some(engine)),
        )
        .await
        .unwrap_err();
        assert_eq!(named, "esrgan is failed — check it in llama-toolchest.");
    }

    /// A database holding Settings → Image generation's lists, and a bus a
    /// window would hear on.
    fn kept_env(
        engine: Option<Arc<Engine>>,
        saved: Value,
    ) -> (Env, haruspex_core::events::EventReceiver) {
        use haruspex_core::settings::{put_section_value, section_for_app_key};
        let db = InstanceDb::open_in_memory();
        put_section_value(&db, section_for_app_key("imageModels"), &saved).unwrap();
        let bus = haruspex_core::events::EventBus::default();
        let heard = bus.subscribe();
        let mut env = env(engine);
        env.db = Some(db);
        env.events = Some(bus);
        (env, heard)
    }

    fn kept(env: &Env, key: &str) -> Vec<Value> {
        super::super::setting(env.db.as_ref().unwrap(), key)
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default()
    }

    #[tokio::test]
    async fn an_upscaler_that_answers_keeps_its_scale_in_settings_once() {
        let fake = Toolchest::default();
        *fake.state.lock().unwrap() = "running".into();
        let url = toolchest(fake.clone()).await;
        let (env, mut heard) = kept_env(
            None,
            json!({ "imageModels": [], "imageUpscalers": [
                { "id": "u1", "name": "Big", "url": url, "model": "esrgan" }
            ] }),
        );
        let big = Upscaler {
            id: "u1".into(),
            ..upscaler("Big", &url)
        };
        let cancel = CancellationToken::new();
        upscale(
            std::slice::from_ref(&big),
            &[],
            "",
            &sprite(),
            &cancel,
            &env,
        )
        .await
        .unwrap();
        let list = kept(&env, "imageUpscalers");
        assert_eq!(list[0]["caps"], json!({ "scale": 4, "limits": null }));
        let at = list[0]["capsAt"].as_i64().unwrap();
        assert!(matches!(
            heard.try_recv().unwrap().event,
            haruspex_core::events::CoreEvent::SettingsChanged { .. }
        ));
        // The same answer again writes nothing.
        upscale(&[big], &[], "", &sprite(), &cancel, &env)
            .await
            .unwrap();
        assert_eq!(kept(&env, "imageUpscalers")[0]["capsAt"].as_i64(), Some(at));
        assert!(heard.try_recv().is_none());
    }

    #[tokio::test]
    async fn an_image_model_keeps_whether_it_upscales_once_it_has_answered() {
        let saved = json!({ "imageModels": [
            { "id": "m1", "name": "Ming", "backend": "local", "model": "ming" }
        ] });
        let ming = Entry {
            id: "m1".into(),
            model: "ming".into(),
            ..model("Ming", "local", None)
        };
        let cancel = CancellationToken::new();

        // An engine with an upscaler: it upscales, and keeps that it can.
        let engine = Arc::new(Engine {
            upscaler: true,
            ..Engine::default()
        });
        let (env, _heard) = kept_env(Some(engine), saved.clone());
        upscale(
            &[],
            std::slice::from_ref(&ming),
            "",
            &sprite(),
            &cancel,
            &env,
        )
        .await
        .unwrap();
        let caps = &kept(&env, "imageModels")[0]["caps"];
        assert_eq!(caps["upscale"], json!(true));
        assert_eq!(caps["inpaint"], json!(true));
        assert_eq!(caps["transparency"], json!(true));

        // One without: it says it can't, and keeps that, so the next call
        // knows without asking.
        let (env, _heard) = kept_env(Some(Arc::new(Engine::default())), saved);
        let said = upscale(&[], &[ming], "", &sprite(), &cancel, &env)
            .await
            .unwrap_err();
        assert_eq!(said, NO_UPSCALE);
        let list = kept(&env, "imageModels");
        assert_eq!(list[0]["caps"]["upscale"], json!(false));
        let again = super::super::image::read_entries(Some(&Value::Array(list)));
        assert_eq!(again[0].upscale, Some(false));
        assert!(!model_upscales(&again[0]));
    }

    #[tokio::test]
    async fn with_nothing_that_upscales_it_says_what_can() {
        let cancel = CancellationToken::new();
        let none = Arc::new(Engine::default());
        // An engine with no upscaler downloaded, and OpenRouter, which has none.
        let models = [
            model("Ming", "local", None),
            model("Router", "openrouter", None),
        ];
        let said = upscale(
            &[],
            &models,
            "",
            &sprite(),
            &cancel,
            &env(Some(none.clone())),
        )
        .await
        .unwrap_err();
        assert_eq!(said, NO_UPSCALE);
        assert_eq!(
            upscale(&[], &[], "", &sprite(), &cancel, &env(None))
                .await
                .unwrap_err(),
            NOT_SET_UP
        );
        // A model named that can't.
        assert_eq!(
            upscale(&[], &models, "router", &sprite(), &cancel, &env(Some(none)))
                .await
                .unwrap_err(),
            format!("Router can't upscale pictures. {NO_UPSCALE}")
        );
    }

    #[tokio::test]
    async fn every_upscaler_failing_says_each_reason() {
        let cancel = CancellationToken::new();
        let all = [upscaler("A", ""), {
            let mut b = upscaler("B", "http://x");
            b.model = String::new();
            b
        }];
        let said = upscale(&all, &[], "", &sprite(), &cancel, &env(None))
            .await
            .unwrap_err();
        assert_eq!(
            said,
            format!("No upscaler worked: A: A has no server — {UPSCALERS}; B: B has no upscaler picked — {UPSCALERS}.")
        );
    }
}
