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
use haruspex_core::db::{InstanceDb, UserDb};
use haruspex_core::inference::CancellationToken;
use haruspex_core::job_images::{
    CatalogueModel, DrawingModel, ImageCapabilities, ImageError, ImageErrorKind, ImageRequest,
    ImageResult, JobImageHost,
};
use haruspex_core::scope::UserScope;

use super::image::{
    app_env, entries_with_keys, order_for, place_of, read_entries, runs_here, try_on_drawn, Drawn,
    Entry, Env, ImageArgs, Miss, NOT_SET_UP, TOOLCHEST,
};
use super::MediaHost;
use super::{random_seed, setting};

/// What `noneCanSay` says when no model can draw the request.
const NONE_CAN_DRAW: &str = "No image model in Settings → Image generation can draw this.";

/// The app's image models, as a job draws on them.
pub struct AppJobImages {
    host: MediaHost,
    db: InstanceDb,
    /// Whose tables what a job makes is kept in: the run's owner.
    user: UserDb,
}

impl AppJobImages {
    pub fn new(host: MediaHost, db: InstanceDb, user: UserDb) -> Self {
        Self { host, db, user }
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
        let env = app_env(&self.host, &self.db);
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
        let env = app_env(&self.host, &self.db);
        generate_on(&all, request, cancel, &env).await
    }

    async fn can_edit(&self) -> bool {
        can_edit(&read_entries(setting(&self.db, "imageModels").as_ref()))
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
        let dir = self
            .host
            .image_dir()
            .map_err(|e| log::warn!("job image: no image cache: {e}"))
            .ok()?;
        let (db, png) = (self.user.clone(), png.to_vec());
        let stored = tokio::task::spawn_blocking(move || {
            crate::image_cache::store_generated(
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
        super::image_local::LOCAL => super::image_local::capabilities_of(entry, env.local.as_ref()),
        super::image_lemonade::LEMONADE => super::image_lemonade::capabilities_of(entry).await,
        super::image_openrouter::OPENROUTER => {
            super::image_openrouter::capabilities_of(entry, env).await
        }
        TOOLCHEST => super::image::toolchest_capabilities(entry).await,
        _ => ImageCapabilities::default(),
    }
}

/// What a request asks of an image model (`ImageNeed`): the pictures one
/// edit combines (0 for a drawing) and the LoRAs it fills, which it needs;
/// transparency and tiling, which it only wants.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Need {
    pub pictures: usize,
    pub loras: usize,
    pub transparent: bool,
    pub seamless: bool,
    /// Grow a picture past its edges (`op: 'extend'`).
    pub extend: bool,
}

impl Need {
    pub fn of(args: &ImageArgs) -> Self {
        Self {
            pictures: args.edit.len(),
            loras: args.loras.len(),
            transparent: args.transparent,
            seamless: args.seamless,
            extend: args.inpaint.is_some(),
        }
    }

    /// The need of an edit of `pictures` pictures, and nothing more.
    pub fn edit(pictures: usize) -> Self {
        Self {
            pictures,
            ..Self::default()
        }
    }

    /// Asks more than drawing: a probe must say the model can.
    fn asks_more(&self) -> bool {
        self.pictures > 0 || self.loras > 0 || self.extend
    }
}

/// `caps` can do what `need` requires; what it only wants is not asked
/// (`meetsNeed`).
pub fn meets_need(caps: &ImageCapabilities, need: &Need) -> bool {
    let fits = |n: usize, most: u32| u32::try_from(n).is_ok_and(|n| n <= most);
    let slots = if caps.loras { caps.max_loras } else { 0 };
    if !fits(need.loras, slots) {
        return false;
    }
    need.pictures == 0 || (caps.edit && fits(need.pictures, caps.max_edit_images))
}

/// `caps` does what the request would like: transparency and tiling
/// (`meetsWants`).
fn meets_wants(caps: &ImageCapabilities, need: &Need) -> bool {
    (!need.transparent || caps.transparency) && (!need.seamless || caps.seamless_tiling)
}

/// "can't edit pictures": what a model with `caps` lacks for `need`
/// (`cannot`).
fn cannot(need: &Need, caps: &ImageCapabilities) -> String {
    if need.extend {
        return "can't grow a picture past its edges".to_string();
    }
    if need.pictures > 0 {
        return if caps.edit && need.pictures > 1 {
            format!("can't combine {} pictures in one edit", need.pictures)
        } else {
            "can't edit pictures".to_string()
        };
    }
    if need.loras > 0 {
        format!("can't take {} LoRAs", need.loras)
    } else {
        "can't draw this".to_string()
    }
}

/// What the window says when no image model can edit (`NO_EDIT_SENTENCE`).
pub const NO_EDIT: &str = "The image generation in Settings → Image generation can't edit pictures. Qwen-Image 2.1 can, on the bundled engine or Lemonade (Settings → Image generation → Add editing) or ComfyUI 0.39 or later, and so can FLUX.2 klein 4B (on ComfyUI or llama-toolchest) and Qwen-Image-Edit-2511 (on ComfyUI).";

/// What the window says when no image model can extend (`NO_EXTEND_SENTENCE`).
pub const NO_EXTEND: &str = "The image generation in Settings → Image generation can't grow a picture past its edges. The bundled engine and ComfyUI can, with any of their models.";

/// Why no model with these capabilities can do `need` (`noneCanSay`).
fn none_can_say<'a>(need: &Need, all: impl IntoIterator<Item = &'a ImageCapabilities>) -> String {
    if need.extend {
        return NO_EXTEND.to_string();
    }
    if need.pictures == 0 {
        return NONE_CAN_DRAW.to_string();
    }
    let most = all
        .into_iter()
        .filter(|c| c.edit)
        .map(|c| c.max_edit_images)
        .max()
        .unwrap_or(0);
    match most {
        0 => NO_EDIT.to_string(),
        1 => "This model combines at most 1 picture in one edit.".to_string(),
        n => format!("This model combines at most {n} pictures in one edit."),
    }
}

/// The models to try for `request`, in order (`capableEntries`): those known
/// to be able to, the ones that also do what it would like first; then
/// those no probe has answered for.
#[cfg(test)]
pub fn capable_entries<'a>(on: &'a [Entry], request: &ImageRequest) -> Vec<&'a Entry> {
    capable_for(on, &Need::of(&args_of(request)))
}

/// [`capable_entries`] for a need.
pub fn capable_for<'a>(on: &'a [Entry], need: &Need) -> Vec<&'a Entry> {
    if need.extend {
        // Those known to extend, then those no probe has answered for.
        let mut order: Vec<&Entry> = on.iter().filter(|e| e.inpaint == Some(true)).collect();
        order.extend(on.iter().filter(|e| e.inpaint.is_none()));
        return order;
    }
    let known: Vec<&Entry> = on
        .iter()
        .filter(|e| e.caps.as_ref().is_some_and(|c| meets_need(c, need)))
        .collect();
    let wanted = |e: &&Entry| e.caps.as_ref().is_some_and(|c| meets_wants(c, need));
    let mut order: Vec<&Entry> = known.iter().copied().filter(wanted).collect();
    order.extend(known.iter().copied().filter(|e| !wanted(e)));
    order.extend(on.iter().filter(|e| e.caps.is_none()));
    order
}

/// The router's request for a job's picture. A job never names a model to
/// route to; its `model` is a checkpoint.
pub fn args_of(request: &ImageRequest) -> ImageArgs {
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
        edit: request.edit.clone(),
        mask: None,
        inpaint: None,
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
    let seed = request.seed.unwrap_or_else(random_seed);
    let (drawn, entry) = route_drawn(all, &args_of(request), seed, cancel, env).await?;
    result_of(drawn, &entry)
}

/// What a model that no probe has answered for can do, when `need` asks more
/// than drawing: `None` when it can, else why not (what `ready` checks
/// after its probe).
async fn unable(entry: &Entry, need: &Need, env: &Env) -> Option<(String, ImageCapabilities)> {
    if !need.asks_more() {
        return None;
    }
    let caps = match &entry.caps {
        Some(caps) => caps.clone(),
        None => live_capabilities(entry, env).await,
    };
    let can = if need.extend {
        entry.inpaint.unwrap_or_else(|| inpaints(entry))
    } else {
        meets_need(&caps, need)
    };
    (!can).then(|| (format!("{} {}.", entry.name, cannot(need, &caps)), caps))
}

/// Make `args` on the model it names, or on the first in `all` that can and
/// answers (`routeImage`), and say which ran. A model that isn't reachable
/// or set up is passed over; a request one refuses is not tried elsewhere.
pub async fn route_drawn(
    all: &[Entry],
    args: &ImageArgs,
    seed: u64,
    cancel: &CancellationToken,
    env: &Env,
) -> Result<(Drawn, Entry), ImageError> {
    let on: Vec<Entry> = all.iter().filter(|e| !e.disabled).cloned().collect();
    if on.is_empty() {
        return Err(ImageError::new(ImageErrorKind::Unconfigured, NOT_SET_UP));
    }
    let need = Need::of(args);
    let saved = || on.iter().filter_map(|e| e.caps.as_ref());
    if !args.model.is_empty() {
        return route_named(all, &on, args, &need, seed, cancel, env).await;
    }
    let order = capable_for(&on, &need);
    if order.is_empty() {
        return Err(ImageError::new(
            ImageErrorKind::Unconfigured,
            none_can_say(&need, saved()),
        ));
    }

    // Each model passed over, with why, and what it can do when that was why.
    let mut missed: Vec<(&Entry, Miss, Option<ImageCapabilities>)> = Vec::new();
    for entry in order {
        if cancel.is_cancelled() {
            return Err(ImageError::new(ImageErrorKind::Cancelled, "Cancelled."));
        }
        if entry.caps.is_none() {
            if let Some((why, caps)) = unable(entry, &need, env).await {
                let miss = Miss::pass(why).of_kind(ImageErrorKind::Unconfigured);
                missed.push((entry, miss, Some(caps)));
                continue;
            }
        }
        match try_on_drawn(entry, on.len(), args, seed, cancel, env).await {
            Ok(drawn) => return Ok((drawn, entry.clone())),
            Err(miss) if miss.pass_over => missed.push((entry, miss, None)),
            Err(miss) => return Err(error_of(miss)),
        }
    }
    // None could, now that they were asked: say what can.
    if missed.iter().all(|(_, _, caps)| caps.is_some()) {
        let live: Vec<ImageCapabilities> = missed.iter().filter_map(|m| m.2.clone()).collect();
        return Err(ImageError::new(
            ImageErrorKind::Unconfigured,
            none_can_say(&need, live.iter().chain(saved())),
        ));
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

/// Run `args` on the model it names, or refuse saying who can (`routeNamed`).
async fn route_named(
    all: &[Entry],
    on: &[Entry],
    args: &ImageArgs,
    need: &Need,
    seed: u64,
    cancel: &CancellationToken,
    env: &Env,
) -> Result<(Drawn, Entry), ImageError> {
    let entry = super::image::named_entry(all, on, &args.model)
        .map_err(|why| ImageError::new(ImageErrorKind::Rejected, why))?;
    if let Some((why, caps)) = unable(entry, need, env).await {
        let can: Vec<&str> = capable_for(on, need)
            .into_iter()
            .filter(|e| e.caps.is_some() && e.name != entry.name)
            .map(|e| e.name.as_str())
            .collect();
        let tail = if can.is_empty() {
            none_can_say(
                need,
                std::iter::once(&caps).chain(on.iter().filter_map(|e| e.caps.as_ref())),
            )
        } else {
            format!("{} can.", can.join(", "))
        };
        return Err(ImageError::new(
            ImageErrorKind::Rejected,
            format!("{why} {tail}"),
        ));
    }
    match try_on_drawn(entry, on.len(), args, seed, cancel, env).await {
        Ok(drawn) => Ok((drawn, entry.clone())),
        Err(miss) if miss.pass_over => Err(ImageError::new(
            miss.kind,
            format!("{} isn't ready: {}", entry.name, miss.message),
        )),
        Err(miss) => Err(error_of(miss)),
    }
}

/// Whether some model that is on and runs here can edit one picture
/// (`canEdit`): one known to, or one no probe has answered for.
pub fn can_edit(all: &[Entry]) -> bool {
    let on: Vec<Entry> = all
        .iter()
        .filter(|e| !e.disabled && runs_here(&e.backend))
        .cloned()
        .collect();
    !capable_for(&on, &Need::edit(1)).is_empty()
}

/// What `entry`'s backend says about extending (`capabilities().inpaint`):
/// the bundled engine with any model it knows, and ComfyUI with a workflow
/// that has an inpaint binding.
fn inpaints(entry: &Entry) -> bool {
    match entry.backend.as_str() {
        super::image_local::LOCAL => super::image_local::inpaints(entry),
        super::image_comfy::COMFYUI => super::image_comfy::inpaints(entry),
        _ => false,
    }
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

/// The host as the core takes it: one for each run's owner.
pub fn host(host: MediaHost, db: InstanceDb) -> haruspex_core::HostFor<dyn JobImageHost> {
    Arc::new(move |scope: &UserScope| {
        Arc::new(AppJobImages::new(
            host.for_scope(scope),
            db.clone(),
            scope.db.clone(),
        )) as Arc<dyn JobImageHost>
    })
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use axum::routing::{get, post};
    use axum::{Json, Router};
    use haruspex_core::job_images::{EditPicture, LoraRef, SamplerSettings};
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

    pub fn env(openrouter_base: &str) -> Env {
        Env {
            poll: Duration::from_millis(5),
            retry_wait: Duration::from_millis(5),
            proxy: None,
            local: None,
            openrouter_base: openrouter_base.to_string(),
            db: None,
            events: None,
        }
    }

    pub fn entry(name: &str, backend: &str, model: &str) -> Entry {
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
                ..ImageCapabilities::default()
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
                ..ImageCapabilities::default()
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
                ..ImageCapabilities::default()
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
                ..ImageCapabilities::default()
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

    fn editor(name: &str, max_edit_images: u32) -> Entry {
        Entry {
            caps: Some(ImageCapabilities {
                edit: max_edit_images > 0,
                max_edit_images,
                ..ImageCapabilities::default()
            }),
            ..entry(name, "comfyui", "m")
        }
    }

    fn edit_of(pictures: usize) -> ImageRequest {
        ImageRequest {
            edit: (0..pictures)
                .map(|i| EditPicture {
                    name: format!("p{i}.png"),
                    bytes: vec![1],
                })
                .collect(),
            ..request()
        }
    }

    #[tokio::test]
    async fn an_edit_goes_only_to_models_that_take_that_many_pictures() {
        let on = [
            entry("Unknown", "comfyui", "m"),
            editor("Drawer", 0),
            editor("One", 1),
            editor("Three", 3),
        ];
        let names = |req: &ImageRequest| {
            capable_entries(&on, req)
                .iter()
                .map(|e| e.name.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(&edit_of(1)), ["One", "Three", "Unknown"]);
        assert_eq!(names(&edit_of(2)), ["Three", "Unknown"]);
        assert!(can_edit(&on));
        assert!(!can_edit(&[editor("Drawer", 0)]));
        assert!(can_edit(&[entry("Unknown", "comfyui", "m")]));

        // None known to: say what can, as the window does.
        let cancel = CancellationToken::new();
        let none = generate_on(&[editor("Drawer", 0)], &edit_of(1), &cancel, &env(""))
            .await
            .unwrap_err();
        assert_eq!(
            (none.kind, none.message.as_str()),
            (ImageErrorKind::Unconfigured, NO_EDIT)
        );
        let few = generate_on(&[editor("One", 1)], &edit_of(2), &cancel, &env(""))
            .await
            .unwrap_err();
        assert_eq!(
            few.message,
            "This model combines at most 1 picture in one edit."
        );
    }

    #[tokio::test]
    async fn a_named_model_that_cannot_edit_says_which_can() {
        let all = [editor("Drawer", 0), editor("Three", 3)];
        let args = ImageArgs {
            model: "drawer".into(),
            ..args_of(&edit_of(1))
        };
        let cancel = CancellationToken::new();
        let refused = route_drawn(&all, &args, 7, &cancel, &env(""))
            .await
            .unwrap_err();
        assert_eq!(refused.kind, ImageErrorKind::Rejected);
        assert_eq!(refused.message, "Drawer can't edit pictures. Three can.");
        let alone = route_drawn(&all[..1], &args, 7, &cancel, &env(""))
            .await
            .unwrap_err();
        assert_eq!(
            alone.message,
            format!("Drawer can't edit pictures. {NO_EDIT}")
        );
        let missing = ImageArgs {
            model: "nobody".into(),
            ..args.clone()
        };
        assert_eq!(
            route_drawn(&all, &missing, 7, &cancel, &env(""))
                .await
                .unwrap_err()
                .message,
            "There is no image model called \"nobody\". The models are: Drawer, Three."
        );
    }

    /// One edit on a real server, through the router as a job asks:
    /// `HARUSPEX_EDIT_BACKEND` (`llama-toolchest`, `lemonade`, `comfyui`),
    /// `HARUSPEX_EDIT_URL`, `HARUSPEX_EDIT_MODEL` (the instance, or the
    /// catalogue id on Lemonade), `HARUSPEX_EDIT_PICTURE` (a file),
    /// `HARUSPEX_EDIT_PROMPT` (a night scene when unset), and
    /// `HARUSPEX_LIVE_OUT` to keep the result: `cargo test -- --ignored live_edit`.
    #[tokio::test]
    #[ignore]
    async fn live_edit() {
        let var = |k: &str| std::env::var(k).unwrap_or_default();
        let mut live = entry(
            "Live",
            &var("HARUSPEX_EDIT_BACKEND"),
            &var("HARUSPEX_EDIT_MODEL"),
        );
        live.url = var("HARUSPEX_EDIT_URL");
        let picture = std::fs::read(var("HARUSPEX_EDIT_PICTURE")).unwrap();
        let mut real = env("");
        real.poll = Duration::from_secs(1);
        let caps = capabilities_for(&live, &real).await;
        eprintln!("{caps:?}");
        let req = ImageRequest {
            prompt: Some(var("HARUSPEX_EDIT_PROMPT"))
                .filter(|p| !p.is_empty())
                .unwrap_or_else(|| "the same scene at night, lit by a full moon".into()),
            width: 1024,
            height: 1024,
            edit: vec![EditPicture {
                name: "source.png".into(),
                bytes: picture,
            }],
            ..ImageRequest::default()
        };
        let started = std::time::Instant::now();
        let got = generate_on(&[live], &req, &CancellationToken::new(), &real)
            .await
            .unwrap();
        eprintln!(
            "{}x{} by {} on {} in {:?}",
            got.width,
            got.height,
            got.model,
            got.backend,
            started.elapsed()
        );
        let out = var("HARUSPEX_LIVE_OUT");
        if !out.is_empty() {
            std::fs::create_dir_all(&out).unwrap();
            let file =
                std::path::Path::new(&out).join(format!("edit-{}-{}.png", got.backend, got.seed));
            std::fs::write(&file, &got.bytes).unwrap();
            eprintln!("kept {}", file.display());
        }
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
    pub async fn comfy(picture: Vec<u8>, sent: Arc<std::sync::Mutex<Vec<Value>>>) -> String {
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

    #[test]
    fn an_extend_goes_to_the_models_that_grow_pictures() {
        let with = |name: &str, backend: &str, inpaint: Option<bool>| Entry {
            inpaint,
            ..entry(name, backend, "ming")
        };
        let on = [
            with("Unprobed", "comfyui", None),
            with("No", "llama-toolchest", Some(false)),
            with("Yes", "local", Some(true)),
        ];
        let need = Need {
            extend: true,
            ..Need::default()
        };
        let names: Vec<&str> = capable_for(&on, &need)
            .iter()
            .map(|e| e.name.as_str())
            .collect();
        assert_eq!(names, ["Yes", "Unprobed"]);
        assert_eq!(none_can_say(&need, []), NO_EXTEND);
        assert_eq!(
            cannot(&need, &ImageCapabilities::default()),
            "can't grow a picture past its edges"
        );
        // The bundled engine extends with a model it knows; ComfyUI with a
        // bundled workflow; a server that only edits does not.
        assert!(inpaints(&entry("L", "local", "ming")));
        assert!(!inpaints(&entry("L", "local", "something")));
        assert!(inpaints(&entry(
            "C",
            "comfyui",
            "flux-2-klein-4b.safetensors"
        )));
        assert!(!inpaints(&entry("T", "llama-toolchest", "flux")));
    }
}
