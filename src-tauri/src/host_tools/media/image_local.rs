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
use serde_json::{json, Value};

use super::image::{
    seen_notes, start_for, Entry, Env, Family, ImageArgs, Made, Miss, NON_COMMERCIAL,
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
const EMPTY_RESULT: &str = "generate_image returned no results";
const EMPTY_RESULT_ATTEMPTS: u32 = 3;

/// What a failure from a full GPU looks like (`GPU_FULL` in `forTool.ts`).
const GPU_FULL: [&str; 4] = [
    "vae encode compute failed",
    "cannot make enough memory available",
    "out of memory",
    EMPTY_RESULT,
];
const GPU_FULL_SENTENCE: &str = "The image engine ran out of GPU memory beside the chat model. A smaller chat model in Settings → Inference → Models, or ComfyUI on another machine in Settings → Image generation, would leave room.";
const NOT_CONFIGURED: &str = "No image model is configured — Settings → Image generation.";

/// The bundled engine, as a drawing needs it.
#[async_trait]
pub trait LocalEngine: Send + Sync {
    /// Start the engine on catalogue model `model_id`, or return at once
    /// when it already serves it.
    async fn start(&self, model_id: &str) -> Result<(), ImageEngineError>;
    /// POST `body` to the running engine at `path`; its reply's text.
    async fn request(&self, path: &str, body: String, timeout_ms: u64) -> Result<String, String>;
}

/// The app's engine.
pub struct AppEngine(pub tauri::AppHandle);

#[async_trait]
impl LocalEngine for AppEngine {
    async fn start(&self, model_id: &str) -> Result<(), ImageEngineError> {
        use tauri::Manager;
        let engine = self.0.state::<crate::image_engine::ImageEngine>();
        let models = self.0.state::<crate::models::ModelManager>();
        engine.start(&self.0, models.models_dir(), model_id).await
    }

    async fn request(&self, path: &str, body: String, timeout_ms: u64) -> Result<String, String> {
        crate::image_engine::image_engine_request(path.to_string(), body, timeout_ms).await
    }
}

/// A catalogue id's family; the catalogue's ids are their families.
fn family_of_id(id: &str) -> Option<Family> {
    match id {
        "ming" => Some(Family::Ming),
        "qwen21" => Some(Family::Qwen21),
        _ => None,
    }
}

/// Each family's sampler as measured (`FAMILY_SAMPLER`): name, steps, cfg.
fn sampler_of(family: Family) -> (&'static str, u32, f64) {
    match family {
        Family::Ming => ("euler", 12, 1.0),
        Family::Qwen21 => ("euler", 8, 1.0),
    }
}

/// The route and A1111 body of one picture (`buildRequest`): txt2img, or
/// img2img from `canvas` when there is one.
pub fn request_body(
    family: Family,
    prompt: &str,
    seed: u64,
    (width, height): (u32, u32),
    canvas: Option<&str>,
) -> (&'static str, Value) {
    let (name, steps, cfg) = sampler_of(family);
    let mut body = json!({
        "prompt": prompt,
        "negative_prompt": "",
        "seed": seed,
        "width": width,
        "height": height,
        "steps": steps,
        "cfg_scale": cfg,
        "sampler_name": name,
        "batch_size": 1,
        "n_iter": 1,
    });
    match canvas {
        Some(canvas) => {
            body["init_images"] = json!([canvas]);
            body["denoising_strength"] = json!(CLEAR_START_STRENGTH);
            (IMG2IMG, body)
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
fn start_miss(e: ImageEngineError) -> Miss {
    Miss::pass(match e {
        ImageEngineError::NoModel => NOT_CONFIGURED.to_string(),
        ImageEngineError::ModelMissing(detail) => format!(
            "The image model is not on disk ({detail}) — download it again in Settings → Image generation."
        ),
        ImageEngineError::SidecarMissing(detail) => format!(
            "The bundled image engine is missing ({detail}). Reinstall Haruspex, or in a \
             development checkout run ./scripts/fetch-sdcpp.sh."
        ),
        other => {
            let detail = other.to_string();
            if detail.trim().is_empty() {
                "The image engine did not start.".to_string()
            } else {
                detail
            }
        }
    })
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
pub async fn draw_on(
    entry: &Entry,
    engine: &Arc<dyn LocalEngine>,
    args: &ImageArgs,
    seed: u64,
    cancel: &CancellationToken,
    env: &Env,
) -> Result<Made, Miss> {
    let id = entry.model.trim();
    let family = family_of_id(id).ok_or_else(|| Miss::pass(NOT_CONFIGURED))?;
    tokio::select! {
        _ = cancel.cancelled() => return Err(Miss::stop("Cancelled.")),
        started = engine.start(id) => started.map_err(start_miss)?,
    }

    let (prompt, canvas) = start_for(family, args, args.transparent).map_err(Miss::stop)?;
    let size = (args.width, args.height);
    let (path, body) = request_body(family, &prompt, seed, size, canvas.as_deref());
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
    let bytes = images_from(&reply)
        .into_iter()
        .next()
        .ok_or_else(|| Miss::stop(format!("The image engine returned no image from {path}.")))?;

    let mut notes = seen_notes(&bytes, args.transparent);
    if family == Family::Qwen21 {
        notes.push(NON_COMMERCIAL.to_string());
    }
    Ok(Made {
        bytes,
        seed,
        model: id.to_string(),
        // `imageServedBy`: the label, since the engine has no address.
        served_by: "Bundled engine".to_string(),
        notes,
        cost_usd: None,
    })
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
}
