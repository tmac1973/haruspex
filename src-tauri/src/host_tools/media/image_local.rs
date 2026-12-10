//! `generate_image` with no window, on the bundled image engine (sd-server).
//!
//! The window's `src/lib/image/local/` as Rust: the engine is started on the
//! entry's catalogue model (idempotent; it restarts for another model), and
//! one A1111 request draws the picture, txt2img, or img2img from a clear
//! canvas for a transparent Ming picture. sd-server's spurious "no results"
//! is retried, as there, and a full GPU is said in words.
//!
//! The engine is reached through [`LocalEngine`], which the app implements
//! over its `ImageEngine` and the tests fake.

use std::sync::Arc;

use async_trait::async_trait;
use base64::Engine;
use haruspex_core::inference::CancellationToken;
use haruspex_core::job_images::{ImageCapabilities, ImageErrorKind, SamplerSettings};
use serde_json::{json, Value};

use super::image::{
    family_sampler, seen_notes, start_for, Drawn, Entry, Env, Family, ImageArgs, Made, Miss,
    Resolved, NON_COMMERCIAL,
};
use crate::image_engine::ImageEngineError;

/// The image backend this module speaks to.
pub const LOCAL: &str = "local";

const TXT2IMG: &str = "/sdapi/v1/txt2img";
const IMG2IMG: &str = "/sdapi/v1/img2img";
/// One picture, model load included.
const GENERATE_TIMEOUT_MS: u64 = 600_000;
/// Ming makes alpha only from a clear canvas at this strength (`CLEAR_START_STRENGTH`).
const CLEAR_START_STRENGTH: f64 = 0.9;
/// How far an inpaint departs from what's under its mask: all the way, since
/// what's there (a blurred border) is only colour to continue from, and the
/// mask's soft edge already blends it in (`INPAINT_STRENGTH`).
const INPAINT_STRENGTH: f64 = 1.0;
/// How far the seam repaint departs from the rolled texture (`SEAM_REPAINT_STRENGTH`).
const SEAM_REPAINT_STRENGTH: f64 = 0.75;
const EMPTY_RESULT: &str = "generate_image returned no results";
const EMPTY_RESULT_ATTEMPTS: u32 = 3;

/// What a failure from a full GPU looks like (`GPU_FULL` in `forTool.ts`).
pub(super) const GPU_FULL: [&str; 4] = [
    "vae encode compute failed",
    "cannot make enough memory available",
    "out of memory",
    EMPTY_RESULT,
];
pub(super) const GPU_FULL_SENTENCE: &str = "The image engine ran out of GPU memory beside the chat model. A smaller chat model in Settings → Inference → Models, or ComfyUI on another machine in Settings → Image generation, would leave room.";
const NOT_CONFIGURED: &str = "No image model is configured — Settings → Image generation.";

/// The bundled engine, as a drawing needs it.
#[async_trait]
pub trait LocalEngine: Send + Sync {
    /// Start the engine on catalogue model `model_id`, or return at once
    /// when it already serves it.
    async fn start(&self, model_id: &str) -> Result<(), ImageEngineError>;
    /// POST `body` to the running engine at `path`; its reply's text.
    async fn request(&self, path: &str, body: String, timeout_ms: u64) -> Result<String, String>;
    /// Catalogue model `model_id` can edit with what is on disk (Qwen with
    /// its vision weights).
    fn can_edit(&self, _model_id: &str) -> bool {
        false
    }
    /// The Real-ESRGAN upscaler is downloaded, so the engine can upscale.
    fn can_upscale(&self) -> bool {
        false
    }
    /// Upscale an RGB PNG ×4 on the running engine; the result as base64 PNG.
    async fn upscale(&self, _png: &[u8], _timeout_ms: u64) -> Result<String, String> {
        Err("This engine can't upscale pictures.".into())
    }
}

/// The app's engine.
pub struct AppEngine(pub tauri::AppHandle);

#[async_trait]
impl LocalEngine for AppEngine {
    async fn start(&self, model_id: &str) -> Result<(), ImageEngineError> {
        use tauri::Manager;
        let engine = self.0.state::<crate::image_engine::ImageEngine>();
        let models = self.0.state::<crate::models::ModelManager>();
        engine
            .start(
                &crate::image_engine::engine_host(&self.0),
                models.models_dir(),
                model_id,
            )
            .await
    }

    async fn request(&self, path: &str, body: String, timeout_ms: u64) -> Result<String, String> {
        crate::image_engine::image_engine_request(path.to_string(), body, timeout_ms).await
    }

    fn can_edit(&self, model_id: &str) -> bool {
        use tauri::Manager;
        let models = self.0.state::<crate::models::ModelManager>();
        crate::image_models::catalogue_with_state(models.models_dir())
            .iter()
            .any(|m| m.id == model_id && m.can_edit)
    }

    fn can_upscale(&self) -> bool {
        use tauri::Manager;
        let models = self.0.state::<crate::models::ModelManager>();
        crate::image_models::upscaler_path(models.models_dir()).is_file()
    }

    async fn upscale(&self, png: &[u8], timeout_ms: u64) -> Result<String, String> {
        use tauri::Manager;
        let models = self.0.state::<crate::models::ModelManager>();
        crate::image_engine::upscale_picture(
            &crate::image_engine::engine_host(&self.0),
            models.models_dir(),
            png,
            timeout_ms,
        )
        .await
    }
}

/// Pictures one Qwen edit combines (`MAX_EDIT_IMAGES`).
const MAX_EDIT_IMAGES: u32 = 3;

const NO_EDIT_HERE: &str = "The bundled engine edits only with Qwen-Image 2.1 and its editing weights — Settings → Image generation → Add editing.";

/// `id` edits on `engine`: Qwen with its vision weights on disk.
fn edits(engine: Option<&Arc<dyn LocalEngine>>, id: &str) -> bool {
    family_of_id(id) == Some(Family::Qwen21) && engine.is_some_and(|e| e.can_edit(id))
}

/// A catalogue id's family; the catalogue's ids are their families.
fn family_of_id(id: &str) -> Option<Family> {
    match id {
        "ming" => Some(Family::Ming),
        "qwen21" => Some(Family::Qwen21),
        _ => None,
    }
}

/// What the engine can do with the model it would run (`declaredCapabilities`):
/// both families draw transparent pictures and tile through the seam pass,
/// and neither takes LoRAs here. A model it does not know gets what the
/// pinned build declares (`capabilities.json`). Qwen edits with its vision
/// weights, when `engine` says they are on disk.
pub fn capabilities_of(entry: &Entry, engine: Option<&Arc<dyn LocalEngine>>) -> ImageCapabilities {
    let id = entry.model.trim();
    let edit = edits(engine, id);
    match family_of_id(id) {
        Some(_) => ImageCapabilities {
            transparency: true,
            seamless_tiling: true,
            loras: false,
            max_loras: 0,
            edit,
            max_edit_images: if edit { MAX_EDIT_IMAGES } else { 0 },
        },
        None => ImageCapabilities {
            transparency: false,
            seamless_tiling: true,
            loras: true,
            max_loras: 4,
            ..ImageCapabilities::default()
        },
    }
}

/// `entry`'s model can extend a picture: masked img2img, which every model
/// of the engine draws with (`inpaint: true`).
pub fn inpaints(entry: &Entry) -> bool {
    family_of_id(entry.model.trim()).is_some()
}

/// What an img2img starts from.
#[derive(Clone, Copy, Debug)]
pub enum Start<'a> {
    /// A clear canvas, for a transparent Ming picture.
    Clear(&'a str),
    /// The seam pass: the rolled texture and the mask over its seams.
    Repaint { image: &'a str, mask: &'a str },
    /// An edit's pictures, base64: a txt2img with them as `extra_images`.
    References(&'a [String]),
    /// An inpaint (`edit_image`'s `extend`): the canvas and the mask over
    /// what to paint, redrawn all the way (`INPAINT_STRENGTH`).
    Inpaint { image: &'a str, mask: &'a str },
}

/// The route and A1111 body of one picture (`buildRequest`): txt2img, or
/// img2img from `start` when there is one.
pub fn request_body(
    prompt: &str,
    negative_prompt: &str,
    seed: u64,
    (width, height): (u32, u32),
    sampler: &SamplerSettings,
    start: Option<Start>,
) -> (&'static str, Value) {
    let mut body = json!({
        "prompt": prompt,
        "negative_prompt": negative_prompt,
        "seed": seed,
        "width": width,
        "height": height,
        "steps": sampler.steps,
        "cfg_scale": sampler.cfg,
        "sampler_name": sampler.name,
        "batch_size": 1,
        "n_iter": 1,
    });
    match start {
        Some(Start::Repaint { image, mask }) => {
            body["init_images"] = json!([image]);
            body["mask"] = json!(mask);
            body["denoising_strength"] = json!(SEAM_REPAINT_STRENGTH);
            (IMG2IMG, body)
        }
        Some(Start::Inpaint { image, mask }) => {
            body["init_images"] = json!([image]);
            body["mask"] = json!(mask);
            body["denoising_strength"] = json!(INPAINT_STRENGTH);
            (IMG2IMG, body)
        }
        Some(Start::Clear(canvas)) => {
            body["init_images"] = json!([canvas]);
            body["denoising_strength"] = json!(CLEAR_START_STRENGTH);
            (IMG2IMG, body)
        }
        Some(Start::References(pictures)) => {
            body["extra_images"] = json!(pictures);
            (TXT2IMG, body)
        }
        None => (TXT2IMG, body),
    }
}

/// The pictures in an A1111 reply, in order; a data URL is read too.
fn images_from(reply: &Value) -> Vec<Vec<u8>> {
    reply
        .get("images")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter_map(|b64| {
            let raw = b64.split_once(',').map_or(b64, |(_, data)| data);
            base64::engine::general_purpose::STANDARD.decode(raw).ok()
        })
        .collect()
}

/// A start failure in words (`engineSetupMessage`), or the engine's own.
/// Every one passes the model over: another may draw.
pub(super) fn start_miss(e: ImageEngineError) -> Miss {
    let unconfigured = |message: String| Miss::pass(message).of_kind(ImageErrorKind::Unconfigured);
    match e {
        ImageEngineError::NoModel => unconfigured(NOT_CONFIGURED.to_string()),
        ImageEngineError::ModelMissing(detail) => unconfigured(format!(
            "The image model is not on disk ({detail}) — download it again in Settings → Image generation."
        )),
        ImageEngineError::SidecarMissing(detail) => unconfigured(format!(
            "The bundled image engine is missing ({detail}). Reinstall Haruspex, or in a \
             development checkout run ./scripts/fetch-sdcpp.sh."
        )),
        other => Miss::pass({
            let detail = other.to_string();
            if detail.trim().is_empty() {
                "The image engine did not start.".to_string()
            } else {
                detail
            }
        }),
    }
}

/// A drawing that failed, with a full GPU said in words (`explained`).
fn draw_miss(path: &str, error: &str) -> Miss {
    let detail = format!("The image engine failed {path} — {error}");
    let lower = detail.to_lowercase();
    if GPU_FULL.iter().any(|sign| lower.contains(sign)) {
        return Miss::pass(format!("{GPU_FULL_SENTENCE} ({detail})"));
    }
    Miss::pass(detail)
}

/// Draw on the bundled engine, started on `entry`'s model.
#[cfg(test)]
pub async fn draw_on(
    entry: &Entry,
    engine: &Arc<dyn LocalEngine>,
    args: &ImageArgs,
    seed: u64,
    cancel: &CancellationToken,
    env: &Env,
) -> Result<Made, Miss> {
    draw_drawn(entry, engine, args, seed, cancel, env)
        .await
        .map(|drawn| drawn.made)
}

/// [`draw_on`], with what it resolved (`generateWith`): the request's
/// sampler or the family's, no LoRAs (this build takes none per request),
/// and for a seamless request the seam pass, whose failure keeps the
/// texture and says why.
pub async fn draw_drawn(
    entry: &Entry,
    engine: &Arc<dyn LocalEngine>,
    args: &ImageArgs,
    seed: u64,
    cancel: &CancellationToken,
    env: &Env,
) -> Result<Drawn, Miss> {
    let id = entry.model.trim();
    let family = family_of_id(id)
        .ok_or_else(|| Miss::pass(NOT_CONFIGURED).of_kind(ImageErrorKind::Unconfigured))?;
    let editing = !args.edit.is_empty();
    if editing && !edits(Some(engine), id) {
        return Err(Miss::pass(NO_EDIT_HERE).of_kind(ImageErrorKind::Unconfigured));
    }
    tokio::select! {
        _ = cancel.cancelled() => return Err(Miss::stop("Cancelled.")),
        started = engine.start(id) => started.map_err(start_miss)?,
    }

    let sampler = args
        .sampler
        .clone()
        .unwrap_or_else(|| family_sampler(family));
    // A tiling texture is opaque by nature; asked for both, it tiles
    // (`transparentStart`). An edit draws from its pictures: no clear start
    // or RGBA phrase.
    let transparent = !editing && args.transparent && !args.seamless;
    // An edit or inpaint draws from its pictures: no clear start or RGBA phrase.
    let transparent = transparent && args.inpaint.is_none();
    let (prompt, canvas) = if editing || args.inpaint.is_some() {
        (args.prompt.clone(), None)
    } else {
        start_for(family, args, transparent).map_err(Miss::stop)?
    };
    let encode = |bytes: &[u8]| base64::engine::general_purpose::STANDARD.encode(bytes);
    let references: Vec<String> = args.edit.iter().map(|p| encode(&p.bytes)).collect();
    let inpaint = args
        .inpaint
        .as_ref()
        .map(|i| (encode(&i.canvas), encode(&i.mask)));
    let start = if editing {
        Some(Start::References(&references))
    } else if let Some((image, mask)) = &inpaint {
        Some(Start::Inpaint { image, mask })
    } else {
        canvas.as_deref().map(Start::Clear)
    };
    let size = (args.width, args.height);
    let (path, body) = request_body(&prompt, &args.negative_prompt, seed, size, &sampler, start);
    let mut bytes = send(engine, path, body, cancel, env).await?;

    let mut seam_failed = None;
    if args.seamless {
        let tiled = tile(
            engine,
            &bytes,
            &prompt,
            &args.negative_prompt,
            seam_seed(seed),
            size,
            &sampler,
            cancel,
            env,
        )
        .await;
        match tiled {
            Ok(tile) => bytes = tile,
            // Keep the texture the engine did draw: a visible seam beats none.
            Err(miss) if miss.kind != ImageErrorKind::Cancelled => seam_failed = Some(miss.message),
            Err(miss) => return Err(miss),
        }
    }

    let mut notes = seen_notes(&bytes, transparent);
    if family == Family::Qwen21 {
        notes.push(NON_COMMERCIAL.to_string());
    }
    Ok(Drawn {
        made: Made {
            bytes,
            seed,
            model: id.to_string(),
            // `imageServedBy`: the label, since the engine has no address.
            served_by: "Bundled engine".to_string(),
            notes,
            cost_usd: None,
        },
        resolved: Resolved {
            sampler,
            loras: Vec::new(),
            seam_failed,
            transparency_failed: None,
        },
    })
}

/// The seam pass's seed: another one than the base's, since the same one
/// redraws the same layout on the rolled texture (`seamSeed`).
fn seam_seed(seed: u64) -> u64 {
    seed.wrapping_add(1)
}

/// Make a texture tile (`tileTexture`): roll it by half so its seams cross
/// in the middle, repaint a band over them with a masked img2img, and blend
/// the repaint back through the mask.
#[allow(clippy::too_many_arguments)]
async fn tile(
    engine: &Arc<dyn LocalEngine>,
    base: &[u8],
    prompt: &str,
    negative_prompt: &str,
    seed: u64,
    size: (u32, u32),
    sampler: &SamplerSettings,
    cancel: &CancellationToken,
    env: &Env,
) -> Result<Vec<u8>, Miss> {
    use haruspex_core::image_ops::ops::{image_seam_finish, image_seam_inputs};
    let b64 = |bytes: &[u8]| base64::engine::general_purpose::STANDARD.encode(bytes);
    let inputs = image_seam_inputs(base.to_vec()).map_err(Miss::stop)?;
    let (image, mask) = (b64(&inputs.rolled), b64(&inputs.mask));
    let repaint = Start::Repaint {
        image: &image,
        mask: &mask,
    };
    let (path, body) = request_body(prompt, negative_prompt, seed, size, sampler, Some(repaint));
    let repainted = send(engine, path, body, cancel, env)
        .await
        .map_err(|miss| {
            if miss
                .message
                .starts_with("The image engine returned no image")
            {
                Miss::stop("The image engine returned no image for the seam pass.")
            } else {
                miss
            }
        })?;
    image_seam_finish(inputs.rolled, repainted).map_err(Miss::stop)
}

/// Send one request to the running engine and read its first picture.
/// sd-server's spurious "no results" is sent again (`retryEmptyResult`).
async fn send(
    engine: &Arc<dyn LocalEngine>,
    path: &'static str,
    body: Value,
    cancel: &CancellationToken,
    env: &Env,
) -> Result<Vec<u8>, Miss> {
    let body = body.to_string();
    let mut attempt = 1;
    let reply = loop {
        // The engine takes no cancel: a stop is honoured before and after.
        if cancel.is_cancelled() {
            return Err(Miss::stop("Cancelled."));
        }
        match engine
            .request(path, body.clone(), GENERATE_TIMEOUT_MS)
            .await
        {
            Ok(text) => break text,
            Err(e) if attempt < EMPTY_RESULT_ATTEMPTS && e.contains(EMPTY_RESULT) => {
                attempt += 1;
                tokio::select! {
                    _ = cancel.cancelled() => return Err(Miss::stop("Cancelled.")),
                    _ = tokio::time::sleep(env.retry_wait) => {}
                }
            }
            Err(e) => {
                if cancel.is_cancelled() {
                    return Err(Miss::stop("Cancelled."));
                }
                return Err(draw_miss(path, &e));
            }
        }
    };
    if cancel.is_cancelled() {
        return Err(Miss::stop("Cancelled."));
    }
    let reply: Value = serde_json::from_str(&reply)
        .map_err(|e| Miss::stop(format!("The image engine's answer could not be read: {e}")))?;
    images_from(&reply)
        .into_iter()
        .next()
        .ok_or_else(|| Miss::stop(format!("The image engine returned no image from {path}.")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::time::Duration;

    /// An engine that records what it was asked, and answers from a script.
    #[derive(Default)]
    struct Fake {
        started: Mutex<Vec<String>>,
        bodies: Mutex<Vec<(String, Value)>>,
        start_error: Mutex<Option<ImageEngineError>>,
        replies: Mutex<Vec<Result<String, String>>>,
        /// Qwen's vision weights are on disk.
        vision: bool,
    }

    #[async_trait]
    impl LocalEngine for Fake {
        async fn start(&self, model_id: &str) -> Result<(), ImageEngineError> {
            self.started.lock().unwrap().push(model_id.into());
            match self.start_error.lock().unwrap().take() {
                Some(e) => Err(e),
                None => Ok(()),
            }
        }

        async fn request(
            &self,
            path: &str,
            body: String,
            _timeout_ms: u64,
        ) -> Result<String, String> {
            self.bodies
                .lock()
                .unwrap()
                .push((path.into(), serde_json::from_str(&body).unwrap()));
            self.replies.lock().unwrap().remove(0)
        }

        fn can_edit(&self, model_id: &str) -> bool {
            self.vision && model_id == "qwen21"
        }
    }

    #[tokio::test]
    async fn an_edit_sends_its_pictures_to_qwen_with_its_vision_weights() {
        let edit = ImageArgs {
            edit: vec![haruspex_core::job_images::EditPicture {
                name: "fox.png".into(),
                bytes: vec![1, 2, 3],
            }],
            transparent: true,
            ..args(false)
        };
        let run = |fake: &Arc<Fake>, model: &str| {
            let engine: Arc<dyn LocalEngine> = fake.clone();
            let (entry, edit) = (entry(model), edit.clone());
            async move { draw_on(&entry, &engine, &edit, 7, &CancellationToken::new(), &env()).await }
        };
        // Without the weights, or with Ming, it can't, and nothing starts.
        for (vision, model) in [(false, "qwen21"), (true, "ming")] {
            let fake = Arc::new(Fake {
                vision,
                ..Fake::default()
            });
            let engine: Arc<dyn LocalEngine> = fake.clone();
            assert!(!capabilities_of(&entry(model), Some(&engine)).edit);
            let miss = run(&fake, model).await.unwrap_err();
            assert!(miss.pass_over);
            assert_eq!(miss.message, NO_EDIT_HERE);
            assert!(fake.started.lock().unwrap().is_empty());
        }

        let fake = Arc::new(Fake {
            vision: true,
            ..Fake::default()
        });
        *fake.replies.lock().unwrap() = vec![Ok(picture_reply())];
        let engine: Arc<dyn LocalEngine> = fake.clone();
        let caps = capabilities_of(&entry("qwen21"), Some(&engine));
        assert_eq!((caps.edit, caps.max_edit_images), (true, 3));
        run(&fake, "qwen21").await.unwrap();
        let (path, body) = fake.bodies.lock().unwrap()[0].clone();
        assert_eq!(path, TXT2IMG);
        assert_eq!(body["extra_images"], json!(["AQID"]));
        assert_eq!(body["prompt"], "a red fox");
        assert!(body.get("init_images").is_none());
    }

    fn png() -> Vec<u8> {
        haruspex_core::image_ops::ops::image_clear_canvas(8, 8).unwrap()
    }

    fn picture_reply() -> String {
        json!({ "images": [base64::engine::general_purpose::STANDARD.encode(png())] }).to_string()
    }

    fn entry(model: &str) -> Entry {
        Entry {
            name: "Bundled".into(),
            backend: LOCAL.into(),
            model: model.into(),
            ..Entry::default()
        }
    }

    fn args(transparent: bool) -> ImageArgs {
        let mut call = json!({ "prompt": "a red fox" });
        if transparent {
            call["transparent"] = json!(true);
        }
        super::super::image::parse_args(&call).unwrap()
    }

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

    async fn draw(fake: &Arc<Fake>, model: &str, transparent: bool) -> Result<Made, Miss> {
        let engine: Arc<dyn LocalEngine> = fake.clone();
        let cancel = CancellationToken::new();
        draw_on(
            &entry(model),
            &engine,
            &args(transparent),
            42,
            &cancel,
            &env(),
        )
        .await
    }

    #[tokio::test]
    async fn a_picture_is_drawn_on_the_started_model_with_its_sampler() {
        let fake = Arc::new(Fake::default());
        fake.replies.lock().unwrap().push(Ok(picture_reply()));

        let made = draw(&fake, "qwen21", false).await.unwrap();

        assert_eq!(*fake.started.lock().unwrap(), vec!["qwen21".to_string()]);
        let (path, body) = fake.bodies.lock().unwrap()[0].clone();
        assert_eq!(path, TXT2IMG);
        assert_eq!(body["prompt"], "a red fox");
        assert_eq!(body["seed"], 42);
        assert_eq!(
            (body["width"].clone(), body["height"].clone()),
            (json!(1024), json!(1024))
        );
        assert_eq!(
            (body["steps"].clone(), body["sampler_name"].clone()),
            (json!(8), json!("euler"))
        );
        assert_eq!(made.model, "qwen21");
        assert_eq!(made.served_by, "Bundled engine");
        assert!(made.notes.contains(&NON_COMMERCIAL.to_string()));
    }

    #[tokio::test]
    async fn a_transparent_ming_starts_from_a_clear_canvas() {
        let fake = Arc::new(Fake::default());
        fake.replies.lock().unwrap().push(Ok(picture_reply()));

        let made = draw(&fake, "ming", true).await.unwrap();

        let (path, body) = fake.bodies.lock().unwrap()[0].clone();
        assert_eq!(path, IMG2IMG);
        assert_eq!(body["denoising_strength"], 0.9);
        assert_eq!(body["steps"], 12);
        assert!(body["prompt"]
            .as_str()
            .unwrap()
            .starts_with("RGBA, 4-channel, transparent background. a red fox"));
        assert_eq!(body["init_images"].as_array().unwrap().len(), 1);
        assert!(!made.notes.contains(&NON_COMMERCIAL.to_string()));
    }

    #[tokio::test]
    async fn a_spurious_empty_result_is_retried_and_a_full_gpu_is_said() {
        let fake = Arc::new(Fake::default());
        fake.replies
            .lock()
            .unwrap()
            .extend([Err(format!("500: {EMPTY_RESULT}")), Ok(picture_reply())]);
        assert!(draw(&fake, "ming", false).await.is_ok());
        assert_eq!(fake.bodies.lock().unwrap().len(), 2);

        let full = Arc::new(Fake::default());
        full.replies
            .lock()
            .unwrap()
            .push(Err("CUDA error: out of memory".into()));
        let miss = draw(&full, "ming", false).await.unwrap_err();
        assert!(miss.pass_over);
        assert!(
            miss.message.starts_with(GPU_FULL_SENTENCE),
            "{}",
            miss.message
        );
    }

    #[tokio::test]
    async fn a_model_that_is_not_there_is_passed_over_with_what_to_do() {
        let fake = Arc::new(Fake::default());
        *fake.start_error.lock().unwrap() = Some(ImageEngineError::ModelMissing("/m/ming".into()));
        let miss = draw(&fake, "ming", false).await.unwrap_err();
        assert!(miss.pass_over);
        assert_eq!(
            miss.message,
            "The image model is not on disk (/m/ming) — download it again in Settings → Image generation."
        );

        let unknown = draw(&Arc::new(Fake::default()), "sdxl", false)
            .await
            .unwrap_err();
        assert_eq!(
            (unknown.pass_over, unknown.message.as_str()),
            (true, NOT_CONFIGURED)
        );
    }

    async fn draw_job(fake: &Arc<Fake>, model: &str, args: &ImageArgs) -> Result<Drawn, Miss> {
        let engine: Arc<dyn LocalEngine> = fake.clone();
        let cancel = CancellationToken::new();
        draw_drawn(&entry(model), &engine, args, 42, &cancel, &env()).await
    }

    #[tokio::test]
    async fn a_job_s_negative_prompt_and_sampler_are_sent_and_the_tool_sends_none() {
        let fake = Arc::new(Fake::default());
        fake.replies
            .lock()
            .unwrap()
            .extend([Ok(picture_reply()), Ok(picture_reply())]);
        let job = ImageArgs {
            negative_prompt: "blurry".into(),
            sampler: Some(SamplerSettings {
                name: "dpm++2m".into(),
                steps: 30,
                cfg: 4.5,
            }),
            ..args(false)
        };
        let drawn = draw_job(&fake, "ming", &job).await.unwrap();
        let (_, body) = fake.bodies.lock().unwrap()[0].clone();
        assert_eq!(body["negative_prompt"], "blurry");
        assert_eq!(
            (&body["sampler_name"], &body["steps"], &body["cfg_scale"]),
            (&json!("dpm++2m"), &json!(30), &json!(4.5))
        );
        assert_eq!(drawn.resolved.sampler.steps, 30);
        assert!(drawn.resolved.loras.is_empty());

        // The tool: no negative, the family's sampler.
        let drawn = draw_job(&fake, "ming", &args(false)).await.unwrap();
        let (_, body) = fake.bodies.lock().unwrap()[1].clone();
        assert_eq!(body["negative_prompt"], "");
        assert_eq!(drawn.resolved.sampler, family_sampler(Family::Ming));
    }

    #[tokio::test]
    async fn a_seamless_texture_gets_the_seam_pass() {
        let fake = Arc::new(Fake::default());
        fake.replies
            .lock()
            .unwrap()
            .extend([Ok(picture_reply()), Ok(picture_reply())]);
        // Transparent too: a tiling texture is opaque, so no clear start.
        let job = ImageArgs {
            seamless: true,
            ..args(true)
        };
        let drawn = draw_job(&fake, "ming", &job).await.unwrap();
        let bodies = fake.bodies.lock().unwrap().clone();
        assert_eq!(bodies.len(), 2);
        assert_eq!(bodies[0].0, TXT2IMG);
        assert_eq!(bodies[0].1["prompt"], "a red fox");
        let (path, seam) = &bodies[1];
        assert_eq!(path, IMG2IMG);
        assert_eq!(seam["denoising_strength"], 0.75);
        assert_eq!(seam["seed"], 43);
        assert!(seam["mask"].as_str().is_some_and(|m| !m.is_empty()));
        assert_eq!(seam["init_images"].as_array().unwrap().len(), 1);
        assert_eq!(drawn.resolved.seam_failed, None);
        assert!(!drawn.made.bytes.is_empty());
    }

    #[tokio::test]
    async fn a_failed_seam_pass_keeps_the_texture_and_says_why() {
        let fake = Arc::new(Fake::default());
        fake.replies
            .lock()
            .unwrap()
            .extend([Ok(picture_reply()), Ok(json!({ "images": [] }).to_string())]);
        let job = ImageArgs {
            seamless: true,
            ..args(false)
        };
        let drawn = draw_job(&fake, "qwen21", &job).await.unwrap();
        assert_eq!(drawn.made.bytes, png());
        assert_eq!(
            drawn.resolved.seam_failed.as_deref(),
            Some("The image engine returned no image for the seam pass.")
        );
    }

    #[test]
    fn both_families_draw_transparent_and_tile_and_take_no_loras() {
        let ming = capabilities_of(&entry("ming"), None);
        assert_eq!(
            ming,
            ImageCapabilities {
                transparency: true,
                seamless_tiling: true,
                loras: false,
                max_loras: 0,
                ..ImageCapabilities::default()
            }
        );
        // Not a catalogue model: what the pinned build declares.
        assert_eq!(capabilities_of(&entry("sdxl"), None).max_loras, 4);
    }

    #[tokio::test]
    async fn no_picture_in_the_answer_stops() {
        let fake = Arc::new(Fake::default());
        fake.replies
            .lock()
            .unwrap()
            .push(Ok(json!({ "images": [] }).to_string()));
        let miss = draw(&fake, "ming", false).await.unwrap_err();
        assert!(!miss.pass_over);
        assert_eq!(
            miss.message,
            "The image engine returned no image from /sdapi/v1/txt2img."
        );
    }

    #[test]
    fn an_extend_is_a_masked_img2img_redrawn_all_the_way() {
        let sampler = family_sampler(Family::Ming);
        let start = Start::Inpaint {
            image: "CANVAS",
            mask: "MASK",
        };
        let (path, body) = request_body("a beach", "", 7, (1456, 720), &sampler, Some(start));
        assert_eq!(path, IMG2IMG);
        assert_eq!(body["init_images"], json!(["CANVAS"]));
        assert_eq!(body["mask"], "MASK");
        assert_eq!(body["denoising_strength"], 1.0);
    }
}
