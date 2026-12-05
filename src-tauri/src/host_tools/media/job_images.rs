//! Pictures for jobs: the core's [`JobImageHost`] over the image router.
//!
//! The window's `routedImageBackend` (`src/lib/image/route.ts`) as Rust, for
//! the asset job when it runs in the core. It routes over the same image
//! models of Settings → Image generation that `generate_image` uses with no
//! window, and draws through the same backends, with what a job adds: a
//! negative prompt, a sampler, LoRAs, a seamless texture and a checkpoint.
//!
//! - [`JobImageHost::drawing_model`] is `drawingEntry`: the first model a
//!   transparent drawing would go to, here the first that runs here.
//! - [`JobImageHost::capabilities`] is `capabilitiesFor` a transparent
//!   drawing: what that model keeps from its last probe, else what its
//!   backend says.
//! - [`JobImageHost::generate`] is `routeImage`: the first model that can do
//!   the request and answers. Saved capabilities order the models, as
//!   `capableEntries` does, and a request for more LoRAs than a model has
//!   slots for passes it over.

use std::sync::Arc;

use async_trait::async_trait;
use haruspex_core::db::Database;
use haruspex_core::inference::CancellationToken;
use haruspex_core::job_images::{
    CatalogueModel, DrawingModel, ImageCapabilities, ImageError, ImageErrorKind, ImageRequest,
    ImageResult, JobImageHost,
};
use tauri::AppHandle;

use super::image::{
    app_env, entries_with_keys, order_for, place_of, random_seed, read_entries, runs_here,
    try_on_drawn, Drawn, Entry, Env, ImageArgs, Miss, NOT_SET_UP, TOOLCHEST,
};
use super::setting;

/// What `noneCanSay` says when no model can draw the request.
const NONE_CAN_DRAW: &str = "No image model in Settings → Image generation can draw this.";

/// The app's image models, as a job draws on them.
pub struct AppJobImages {
    app: AppHandle,
    db: Database,
}

impl AppJobImages {
    pub fn new(app: AppHandle, db: Database) -> Self {
        Self { app, db }
    }
}

#[async_trait]
impl JobImageHost for AppJobImages {
    fn drawing_model(&self) -> Option<DrawingModel> {
        let all = read_entries(setting(&self.db, "imageModels").as_ref());
        drawing_entry(&all).map(|entry| DrawingModel {
            name: entry.name.clone(),
            backend: entry.backend.clone(),
            model: entry.model.clone(),
        })
    }

    async fn capabilities(&self) -> ImageCapabilities {
        let all = entries_with_keys(&self.db).await;
        let env = app_env(&self.app, &self.db);
        match drawing_entry(&all) {
            Some(entry) => capabilities_for(&entry, &env).await,
            None => ImageCapabilities::default(),
        }
    }

    async fn generate(
        &self,
        request: &ImageRequest,
        cancel: &CancellationToken,
    ) -> Result<ImageResult, ImageError> {
        let all = entries_with_keys(&self.db).await;
        let env = app_env(&self.app, &self.db);
        generate_on(&all, request, cancel, &env).await
    }

    fn catalogue(&self) -> Vec<CatalogueModel> {
        catalogue_models()
    }

    async fn toolchest_family(&self) -> Option<String> {
        let all = entries_with_keys(&self.db).await;
        let entry = drawing_entry(&all).filter(|e| e.backend == TOOLCHEST)?;
        super::image::toolchest_family(&entry)
            .await
            .map(String::from)
    }

    /// In the image cache, as `image_store_bytes` keeps a generated picture.
    async fn store_image(&self, png: &[u8], width: u32, height: u32) -> Option<String> {
        let dir = crate::image_cache::cache_dir(&self.app)
            .map_err(|e| log::warn!("job image: no image cache: {e}"))
            .ok()?;
        let (db, png) = (self.db.clone(), png.to_vec());
        let stored = tokio::task::spawn_blocking(move || {
            crate::image_cache::commands::store_generated(
                &db,
                &dir,
                &png,
                "image/png".into(),
                width,
                height,
                None,
            )
        })
        .await;
        match stored {
            Ok(Ok(hash)) => Some(hash),
            Ok(Err(e)) => {
                log::warn!("job image: could not keep the picture: {e}");
                None
            }
            Err(e) => {
                log::warn!("job image: could not keep the picture: {e}");
                None
            }
        }
    }
}

/// The shipped image catalogue as a job reads it. A model is matched by its
/// diffusion weights' file name.
pub fn catalogue_models() -> Vec<CatalogueModel> {
    crate::image_models::image_registry()
        .into_iter()
        .map(|m| CatalogueModel {
            filename: m
                .files
                .iter()
                .find(|f| f.role == crate::image_models::ImageFileRole::Diffusion)
                .map(|f| f.filename.clone())
                .unwrap_or_default(),
            id: m.id,
            native_edge: m.native_edge,
            license: m.license,
            description: m.description,
        })
        .collect()
}

/// The model a transparent drawing would go to (`drawingEntry`), among those
/// that are on and run here.
pub fn drawing_entry(all: &[Entry]) -> Option<Entry> {
    let on: Vec<Entry> = all.iter().filter(|e| !e.disabled).cloned().collect();
    order_for(&on, true)
        .into_iter()
        .find(|e| runs_here(&e.backend))
        .cloned()
}

/// What `entry` can do: what it keeps from its last probe, else what its
/// backend says now (`capabilitiesFor`).
pub async fn capabilities_for(entry: &Entry, env: &Env) -> ImageCapabilities {
    if let Some(caps) = &entry.caps {
        return caps.clone();
    }
    live_capabilities(entry, env).await
}

/// What `entry`'s backend says it can do (each backend's `capabilities()`).
async fn live_capabilities(entry: &Entry, env: &Env) -> ImageCapabilities {
    match entry.backend.as_str() {
        super::image_comfy::COMFYUI => super::image_comfy::capabilities_of(entry),
        super::image_local::LOCAL => super::image_local::capabilities_of(entry),
        super::image_lemonade::LEMONADE => super::image_lemonade::capabilities_of(entry),
        super::image_openrouter::OPENROUTER => {
            super::image_openrouter::capabilities_of(entry, env).await
        }
        TOOLCHEST => super::image::toolchest_capabilities(entry).await,
        _ => ImageCapabilities::default(),
    }
}

/// `caps` can take `loras` LoRAs (`meetsNeed` for a drawing).
fn takes_loras(caps: &ImageCapabilities, loras: usize) -> bool {
    let slots = if caps.loras { caps.max_loras } else { 0 };
    u32::try_from(loras).is_ok_and(|n| n <= slots)
}

/// `caps` does what the request would like: transparency and tiling
/// (`meetsWants`).
fn meets_wants(caps: &ImageCapabilities, request: &ImageRequest) -> bool {
    (!request.transparent || caps.transparency) && (!request.seamless || caps.seamless_tiling)
}

/// The models to try for `request`, in order (`capableEntries`): those known
/// to be able to, the ones that also do what it would like first; then
/// those no probe has answered for.
pub fn capable_entries<'a>(on: &'a [Entry], request: &ImageRequest) -> Vec<&'a Entry> {
    let loras = request.loras.len();
    let known: Vec<&Entry> = on
        .iter()
        .filter(|e| e.caps.as_ref().is_some_and(|c| takes_loras(c, loras)))
        .collect();
    let wanted = |e: &&Entry| e.caps.as_ref().is_some_and(|c| meets_wants(c, request));
    let mut order: Vec<&Entry> = known.iter().copied().filter(wanted).collect();
    order.extend(known.iter().copied().filter(|e| !wanted(e)));
    order.extend(on.iter().filter(|e| e.caps.is_none()));
    order
}

/// The router's request for a job's picture. A job never names a model to
/// route to; its `model` is a checkpoint.
fn args_of(request: &ImageRequest) -> ImageArgs {
    ImageArgs {
        prompt: request.prompt.clone(),
        width: request.width,
        height: request.height,
        transparent: request.transparent,
        path: String::new(),
        overwrite: false,
        model: String::new(),
        negative_prompt: request.negative_prompt.clone(),
        checkpoint: request.model.clone(),
        sampler: request.sampler.clone(),
        loras: request.loras.clone(),
        seamless: request.seamless,
    }
}

fn error_of(miss: Miss) -> ImageError {
    ImageError::new(miss.kind, miss.message)
}

/// Draw `request` on the first model in `all` that can and answers
/// (`routeImage`). A model that isn't reachable or set up is passed over; a
/// request one refuses is not tried elsewhere.
pub async fn generate_on(
    all: &[Entry],
    request: &ImageRequest,
    cancel: &CancellationToken,
    env: &Env,
) -> Result<ImageResult, ImageError> {
    let on: Vec<Entry> = all.iter().filter(|e| !e.disabled).cloned().collect();
    if on.is_empty() {
        return Err(ImageError::new(ImageErrorKind::Unconfigured, NOT_SET_UP));
    }
    let order = capable_entries(&on, request);
    if order.is_empty() {
        return Err(ImageError::new(ImageErrorKind::Unconfigured, NONE_CAN_DRAW));
    }

    let args = args_of(request);
    let seed = request.seed.unwrap_or_else(random_seed);
    // Each model passed over, with why, and whether it was only unable.
    let mut missed: Vec<(&Entry, Miss, bool)> = Vec::new();
    for entry in order {
        if cancel.is_cancelled() {
            return Err(ImageError::new(ImageErrorKind::Cancelled, "Cancelled."));
        }
        // What `ready` checks after its probe: a model no probe has answered
        // for may have fewer LoRA slots than the request fills.
        if !request.loras.is_empty() && entry.caps.is_none() {
            let caps = live_capabilities(entry, env).await;
            if !takes_loras(&caps, request.loras.len()) {
                let message = format!("{} can't take {} LoRAs.", entry.name, request.loras.len());
                let miss = Miss::pass(message).of_kind(ImageErrorKind::Unconfigured);
                missed.push((entry, miss, true));
                continue;
            }
        }
        match try_on_drawn(entry, on.len(), &args, seed, cancel, env).await {
            Ok(drawn) => return result_of(drawn, entry),
            Err(miss) if miss.pass_over => missed.push((entry, miss, false)),
            Err(miss) => return Err(error_of(miss)),
        }
    }
    if missed.iter().all(|(_, _, unable)| *unable) {
        return Err(ImageError::new(ImageErrorKind::Unconfigured, NONE_CAN_DRAW));
    }
    if missed.len() == 1 {
        let (_, miss, _) = missed.remove(0);
        return Err(error_of(miss));
    }
    let each = missed
        .iter()
        .map(|(entry, miss, _)| format!("{} ({}): {}", entry.name, place_of(entry), miss.message))
        .collect::<Vec<_>>()
        .join("; ");
    Err(ImageError::new(
        ImageErrorKind::Unreachable,
        format!("No image model answered: {each}."),
    ))
}

/// A drawn picture as the core reads it: PNG bytes, with the size from
/// their header.
fn result_of(drawn: Drawn, entry: &Entry) -> Result<ImageResult, ImageError> {
    let Drawn { made, resolved } = drawn;
    let (bytes, width, height) = as_png(made.bytes)?;
    Ok(ImageResult {
        bytes,
        width,
        height,
        seed: made.seed,
        model: made.model,
        backend: entry.backend.clone(),
        sampler: resolved.sampler,
        loras: resolved.loras,
        seam_failed: resolved.seam_failed,
        transparency_failed: resolved.transparency_failed,
        cost_usd: made.cost_usd,
    })
}

const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];

/// `bytes` as a PNG and its size: read from the header of one, else decoded
/// and written again as one.
pub fn as_png(bytes: Vec<u8>) -> Result<(Vec<u8>, u32, u32), ImageError> {
    let be =
        |at: usize| u32::from_be_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
    if bytes.len() >= 24 && bytes[..8] == PNG_SIGNATURE && &bytes[12..16] == b"IHDR" {
        let (width, height) = (be(16), be(20));
        return Ok((bytes, width, height));
    }
    let unreadable = |e: image::ImageError| {
        ImageError::new(
            ImageErrorKind::Rejected,
            format!("The picture that came back could not be read: {e}"),
        )
    };
    let img = image::load_from_memory(&bytes).map_err(unreadable)?;
    let mut png = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .map_err(unreadable)?;
    Ok((png, img.width(), img.height()))
}

/// The host as the core takes it.
pub fn host(app: AppHandle, db: Database) -> Arc<dyn JobImageHost> {
    Arc::new(AppJobImages::new(app, db))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::routing::{get, post};
    use axum::{Json, Router};
    use haruspex_core::job_images::{LoraRef, SamplerSettings};
    use serde_json::{json, Value};
    use std::time::Duration;

    #[test]
    fn the_catalogue_names_each_model_by_its_diffusion_file() {
        let models = catalogue_models();
        let ming = models.iter().find(|m| m.id == "ming").unwrap();
        assert!(ming.filename.ends_with(".gguf"), "{}", ming.filename);
        assert_eq!(ming.native_edge, 1024);
        assert!(models
            .iter()
            .all(|m| !m.filename.is_empty() && !m.license.is_empty()));
    }

    fn env(openrouter_base: &str) -> Env {
        Env {
            poll: Duration::from_millis(5),
            retry_wait: Duration::from_millis(5),
            proxy: None,
            local: None,
            openrouter_base: openrouter_base.to_string(),
        }
    }

    fn entry(name: &str, backend: &str, model: &str) -> Entry {
        Entry {
            name: name.into(),
            backend: backend.into(),
            model: model.into(),
            ..Entry::default()
        }
    }

    fn request() -> ImageRequest {
        ImageRequest {
            prompt: "a tin can".into(),
            width: 64,
            height: 64,
            transparent: true,
            ..ImageRequest::default()
        }
    }

    #[test]
    fn the_drawing_model_is_the_first_a_transparent_drawing_would_go_to_here() {
        let saved = json!([
            { "name": "Off", "backend": "comfyui", "model": "a", "disabled": true,
              "caps": { "transparency": true } },
            { "name": "Forge", "backend": "forge", "model": "f", "caps": { "transparency": true } },
            { "name": "Opaque", "backend": "lemonade", "model": "ming",
              "caps": { "transparency": false } },
            { "name": "Ming", "backend": "comfyui", "model": "ming.safetensors",
              "caps": { "transparency": true, "seamlessTiling": true, "loras": false,
                        "maxLoras": 3 } }
        ]);
        let all = read_entries(Some(&saved));
        let first = drawing_entry(&all).unwrap();
        assert_eq!(
            (first.name.as_str(), first.backend.as_str()),
            ("Ming", "comfyui")
        );
        // `maxLoras` counts only where `loras` says yes.
        assert_eq!(
            first.caps,
            Some(ImageCapabilities {
                transparency: true,
                seamless_tiling: true,
                loras: false,
                max_loras: 0,
            })
        );
        assert!(drawing_entry(&read_entries(None)).is_none());
        let only_window = read_entries(Some(&json!([{ "name": "F", "backend": "forge" }])));
        assert!(drawing_entry(&only_window).is_none());
    }

    #[tokio::test]
    async fn a_comfyui_ming_entry_can_do_what_its_workflows_can() {
        let ming = entry(
            "Ming",
            "comfyui",
            "ming_image_0.2_design_int8_convrot.safetensors",
        );
        let caps = capabilities_for(&ming, &env("")).await;
        // An RGBA workflow and a seamless one, and no LoRA slots.
        assert_eq!(
            caps,
            ImageCapabilities {
                transparency: true,
                seamless_tiling: true,
                loras: false,
                max_loras: 0,
            }
        );
        let sd = capabilities_for(&entry("SD", "comfyui", "sd15.safetensors"), &env("")).await;
        assert_eq!((sd.transparency, sd.loras, sd.max_loras), (false, true, 2));
        // What a probe saved wins over what the workflows say.
        let saved = Entry {
            caps: Some(ImageCapabilities::default()),
            ..ming
        };
        assert_eq!(
            capabilities_for(&saved, &env("")).await,
            ImageCapabilities::default()
        );
    }

    /// A mock OpenRouter that lists one model with a transparent background.
    async fn openrouter() -> String {
        let app = Router::new().route(
            "/v1/images/models",
            get(|| async {
                Json(json!({ "data": [{
                    "id": "acme/clear",
                    "supported_parameters": {
                        "background": { "type": "enum", "values": ["opaque", "transparent"] }
                    }
                }, { "id": "acme/solid", "supported_parameters": {} }] }))
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        format!("http://{addr}")
    }

    #[tokio::test]
    async fn an_openrouter_entry_can_do_what_its_model_lists() {
        let base = openrouter().await;
        let clear = capabilities_for(&entry("C", "openrouter", "acme/clear"), &env(&base)).await;
        assert_eq!(
            clear,
            ImageCapabilities {
                transparency: true,
                seamless_tiling: false,
                loras: false,
                max_loras: 0,
            }
        );
        let solid = capabilities_for(&entry("S", "openrouter", "acme/solid"), &env(&base)).await;
        assert!(!solid.transparency);
        let gone = capabilities_for(&entry("G", "openrouter", "acme/gone"), &env(&base)).await;
        assert_eq!(gone, ImageCapabilities::default());
    }

    #[test]
    fn models_that_do_what_is_wanted_go_first_and_too_few_lora_slots_are_left_out() {
        let with = |name: &str, transparency: bool, max_loras: u32| Entry {
            caps: Some(ImageCapabilities {
                transparency,
                seamless_tiling: false,
                loras: max_loras > 0,
                max_loras,
            }),
            ..entry(name, "comfyui", "m")
        };
        let on = [
            entry("Unknown", "comfyui", "m"),
            with("Opaque", false, 2),
            with("Clear", true, 0),
        ];
        let names = |req: &ImageRequest| {
            capable_entries(&on, req)
                .iter()
                .map(|e| e.name.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(&request()), ["Clear", "Opaque", "Unknown"]);
        let loras = ImageRequest {
            loras: vec![LoraRef {
                name: "style.safetensors".into(),
                strength: 0.8,
            }],
            ..request()
        };
        assert_eq!(names(&loras), ["Opaque", "Unknown"]);
    }

    #[tokio::test]
    async fn failures_come_back_as_the_kinds_the_window_s_would() {
        let cancel = CancellationToken::new();
        let none = generate_on(&[], &request(), &cancel, &env(""))
            .await
            .unwrap_err();
        assert_eq!(
            (none.kind, none.message.as_str()),
            (ImageErrorKind::Unconfigured, NOT_SET_UP)
        );

        // Only the window speaks to it: not set up here.
        let forge = [entry("Forge", "forge", "f")];
        let window = generate_on(&forge, &request(), &cancel, &env(""))
            .await
            .unwrap_err();
        assert_eq!(window.kind, ImageErrorKind::Unconfigured);
        assert!(
            window.message.contains("needs the Haruspex window"),
            "{}",
            window.message
        );

        // A server that isn't there: unreachable, which may pass.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let dead = format!("http://{}", listener.local_addr().unwrap());
        drop(listener);
        let down = [Entry {
            url: dead,
            ..entry("Down", "comfyui", "sd15.safetensors")
        }];
        let unreachable = generate_on(&down, &request(), &cancel, &env(""))
            .await
            .unwrap_err();
        assert_eq!(unreachable.kind, ImageErrorKind::Unreachable);
        assert!(unreachable.kind.is_transient());

        // Two missed: each one's reason, and unreachable.
        let both = [forge[0].clone(), down[0].clone()];
        let all = generate_on(&both, &request(), &cancel, &env(""))
            .await
            .unwrap_err();
        assert_eq!(all.kind, ImageErrorKind::Unreachable);
        assert!(
            all.message.starts_with("No image model answered: Forge ("),
            "{}",
            all.message
        );

        // More LoRAs than any model has slots for: none can draw it.
        let ming = [entry(
            "Ming",
            "comfyui",
            "ming_image_0.2_design_int8_convrot.safetensors",
        )];
        let loras = ImageRequest {
            loras: vec![LoraRef {
                name: "style".into(),
                strength: 1.0,
            }],
            sampler: Some(SamplerSettings::default()),
            ..request()
        };
        let unable = generate_on(&ming, &loras, &cancel, &env(""))
            .await
            .unwrap_err();
        assert_eq!(
            (unable.kind, unable.message.as_str()),
            (ImageErrorKind::Unconfigured, NONE_CAN_DRAW)
        );

        // A stopped job.
        cancel.cancel();
        let stopped = generate_on(&down, &request(), &cancel, &env(""))
            .await
            .unwrap_err();
        assert_eq!(stopped.kind, ImageErrorKind::Cancelled);
    }

    /// A ComfyUI that has `sd15.safetensors` and hands back `picture`.
    async fn comfy(picture: Vec<u8>, sent: Arc<std::sync::Mutex<Vec<Value>>>) -> String {
        let app = Router::new()
            .route(
                "/system_stats",
                get(|| async { Json(json!({ "devices": [] })) }),
            )
            .route(
                "/object_info/{node}",
                get(|| async {
                    Json(json!({ "CheckpointLoaderSimple": { "input": { "required": {
                        "ckpt_name": [["sd15.safetensors"]] } } } }))
                }),
            )
            .route(
                "/prompt",
                post(move |Json(body): Json<Value>| {
                    let sent = sent.clone();
                    async move {
                        sent.lock().unwrap().push(body);
                        Json(json!({ "prompt_id": "p-1" }))
                    }
                }),
            )
            .route(
                "/history/{id}",
                get(|| async {
                    Json(
                        json!({ "p-1": { "status": { "status_str": "success", "completed": true },
                        "outputs": { "9": { "images": [
                            { "filename": "a.png", "subfolder": "", "type": "output" }
                        ] } } } }),
                    )
                }),
            )
            .route(
                "/view",
                get(move || {
                    let picture = picture.clone();
                    async move { picture }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        format!("http://{addr}")
    }

    #[tokio::test]
    async fn a_job_s_picture_comes_back_as_a_png_with_what_ran() {
        let png = haruspex_core::image_ops::ops::image_clear_canvas(12, 8).unwrap();
        let sent = Arc::new(std::sync::Mutex::new(Vec::new()));
        let url = comfy(png.clone(), sent.clone()).await;
        let sd = [Entry {
            url,
            ..entry("SD", "comfyui", "sd15.safetensors")
        }];
        let req = ImageRequest {
            seed: Some(9),
            negative_prompt: "blurry".into(),
            transparent: false,
            ..request()
        };
        let got = generate_on(&sd, &req, &CancellationToken::new(), &env(""))
            .await
            .unwrap();
        assert_eq!((got.width, got.height), (12, 8));
        assert_eq!(got.bytes, png);
        assert_eq!((got.seed, got.backend.as_str()), (9, "comfyui"));
        assert_eq!(got.model, "sd15.safetensors");
        // The workflow's own sampler, as it ran.
        assert_eq!(got.sampler.name, "euler_ancestral");
        assert_eq!((got.sampler.steps, got.sampler.cfg), (28, 7.0));
        let graph = &sent.lock().unwrap()[0]["prompt"];
        assert_eq!(graph["5"]["inputs"]["text"], "blurry");
    }

    #[test]
    fn a_picture_that_is_not_a_png_is_written_as_one() {
        let png = haruspex_core::image_ops::ops::image_clear_canvas(5, 3).unwrap();
        assert_eq!(as_png(png.clone()).unwrap(), (png, 5, 3));
        let mut jpeg = Vec::new();
        image::DynamicImage::new_rgb8(4, 6)
            .write_to(
                &mut std::io::Cursor::new(&mut jpeg),
                image::ImageFormat::Jpeg,
            )
            .unwrap();
        let (bytes, w, h) = as_png(jpeg).unwrap();
        assert_eq!((w, h), (4, 6));
        assert_eq!(bytes[..8], PNG_SIGNATURE);
        assert_eq!(
            as_png(b"nope".to_vec()).unwrap_err().kind,
            ImageErrorKind::Rejected
        );
    }
}
