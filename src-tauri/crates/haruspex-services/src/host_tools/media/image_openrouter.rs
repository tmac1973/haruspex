//! `generate_image` with no window, on OpenRouter's images API.
//!
//! The window's `src/lib/image/openrouter/` as Rust: the model list (asked
//! for at most once an hour), the body built from only what the chosen model
//! lists, `POST /v1/images`, the picture cut and scaled to the size asked
//! for, and OpenRouter's refusals sorted into the ones another model may get
//! past and the ones it may not. Calls go through Settings → Network's proxy.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use base64::Engine;
use haruspex_core::generation_spend::{self, SpendKind};
use haruspex_core::inference::CancellationToken;
use haruspex_core::job_images::{ImageCapabilities, ImageErrorKind, SamplerSettings};
use serde_json::{json, Map, Value};

use crate::sync_util::LockExt;

use super::image::{seen_notes, Drawn, Entry, Env, ImageArgs, Made, Miss, Resolved, SECTION};

/// The image backend this module speaks to.
pub const OPENROUTER: &str = "openrouter";
/// OpenRouter's API, where a call goes unless a test says otherwise.
pub const OPENROUTER_BASE: &str = "https://openrouter.ai/api";

const GENERATE_TIMEOUT: Duration = Duration::from_secs(300);
const LIST_TIMEOUT: Duration = Duration::from_secs(20);
/// How long a model list is kept before it is asked for again.
const LIST_TTL: Duration = Duration::from_secs(60 * 60);
/// Some providers take a seed only below 2³¹.
pub const SEED_LIMIT: u64 = 1 << 31;
/// Said of every tiling request (`NO_TILING`).
const NO_TILING: &str = "OpenRouter cannot make tiling textures, so the edges may not wrap.";
pub const TRANSPARENCY_LOST: &str =
    "OpenRouter returned it with a solid background although a transparent one was asked for.";

/// One parameter a model takes, as the list describes it.
#[derive(Clone, Debug, PartialEq)]
enum Param {
    Enum(Vec<String>),
    Range { min: f64, max: f64 },
    Boolean,
}

/// One model from `GET /v1/images/models`.
#[derive(Clone, Debug, PartialEq)]
pub struct ImageModel {
    pub id: String,
    pub name: String,
    params: Map<String, Value>,
}

impl ImageModel {
    fn param(&self, key: &str) -> Option<Param> {
        let p = self.params.get(key)?;
        match p.get("type")?.as_str()? {
            "enum" => Some(Param::Enum(
                p.get("values")?
                    .as_array()?
                    .iter()
                    .filter_map(Value::as_str)
                    .map(String::from)
                    .collect(),
            )),
            "range" => Some(Param::Range {
                min: p.get("min")?.as_f64()?,
                max: p.get("max")?.as_f64()?,
            }),
            "boolean" => Some(Param::Boolean),
            _ => None,
        }
    }

    fn enum_of(&self, key: &str) -> Option<Vec<String>> {
        match self.param(key)? {
            Param::Enum(values) => Some(values),
            _ => None,
        }
    }

    /// It draws from a prompt alone and returns a raster picture (`drawsPictures`).
    fn draws_pictures(&self) -> bool {
        if let Some(Param::Range { min, .. }) = self.param("input_references") {
            if min > 0.0 {
                return false;
            }
        }
        self.enum_of("output_format")
            .is_none_or(|formats| formats.iter().any(|f| f != "svg"))
    }

    /// Pictures one edit takes (`input_references`'s most); 0 when it
    /// takes none.
    fn max_edit_images(&self) -> u32 {
        match self.param("input_references") {
            Some(Param::Range { max, .. }) if max > 0.0 => {
                max.floor().min(f64::from(u32::MAX)) as u32
            }
            _ => 0,
        }
    }

    fn transparency(&self) -> bool {
        self.enum_of("background")
            .is_some_and(|v| v.iter().any(|b| b == "transparent"))
    }
}

/// The list's models; anything malformed is left out (`parseImageModels`).
pub fn parse_models(payload: &Value) -> Vec<ImageModel> {
    payload
        .get("data")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|row| {
            let id = row.get("id")?.as_str().filter(|s| !s.is_empty())?;
            let name = row
                .get("name")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or(id);
            let params = row
                .get("supported_parameters")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            Some(ImageModel {
                id: id.into(),
                name: name.into(),
                params,
            })
        })
        .collect()
}

/// An aspect ratio such as `16:9` as a number.
pub fn ratio_of(value: &str) -> Option<f64> {
    let (w, h) = value.split_once(':')?;
    let (w, h): (f64, f64) = (w.trim().parse().ok()?, h.trim().parse().ok()?);
    (w > 0.0 && h > 0.0).then_some(w / h)
}

/// The listed ratio nearest `width` × `height` (`nearestAspectRatio`).
pub fn nearest_aspect_ratio(values: &[String], width: u32, height: u32) -> Option<String> {
    let want = (f64::from(width) / f64::from(height)).ln();
    let mut best: Option<(&String, f64)> = None;
    for v in values {
        let Some(r) = ratio_of(v) else { continue };
        let gap = (r.ln() - want).abs();
        if best.is_none_or(|(_, g)| gap < g) {
            best = Some((v, gap));
        }
    }
    best.map(|(v, _)| v.clone())
}

/// The long side each size tier draws at.
fn tier_pixels(tier: &str) -> Option<u32> {
    Some(match tier {
        "512" => 512,
        "768" => 768,
        "1K" => 1024,
        "1.5K" => 1536,
        "2K" => 2048,
        "4K" => 4096,
        _ => return None,
    })
}

/// The smallest listed tier whose long side reaches `long_side`, else the
/// largest (`nearestResolution`): drawing larger and scaling down keeps detail.
fn nearest_resolution(values: &[String], long_side: u32) -> Option<String> {
    let mut known: Vec<(&String, u32)> = values
        .iter()
        .filter_map(|v| tier_pixels(v).map(|px| (v, px)))
        .collect();
    known.sort_by_key(|(_, px)| *px);
    known
        .iter()
        .find(|(_, px)| *px >= long_side)
        .or(known.last())
        .map(|(v, _)| (*v).clone())
}

/// The body of `POST /v1/images`: only what `model` lists is sent (`buildImageBody`).
pub fn image_body(
    model: &ImageModel,
    prompt: &str,
    (width, height): (u32, u32),
    seed: u64,
    transparent: bool,
    references: &[String],
) -> Value {
    let mut body = json!({
        "model": model.id,
        "prompt": prompt,
        "response_format": "b64_json",
    });
    if let Some(ratio) = model
        .enum_of("aspect_ratio")
        .and_then(|r| nearest_aspect_ratio(&r, width, height))
    {
        body["aspect_ratio"] = json!(ratio);
    }
    if let Some(tier) = model
        .enum_of("resolution")
        .and_then(|t| nearest_resolution(&t, width.max(height)))
    {
        body["resolution"] = json!(tier);
    }
    if model
        .enum_of("output_format")
        .is_some_and(|f| f.iter().any(|x| x == "png"))
    {
        body["output_format"] = json!("png");
    }
    if transparent && model.transparency() {
        body["background"] = json!("transparent");
    }
    if model.params.contains_key("seed") {
        body["seed"] = json!(seed);
    }
    if !references.is_empty() {
        body["input_references"] = references
            .iter()
            .map(|url| json!({ "type": "image_url", "image_url": { "url": url } }))
            .collect();
    }
    body
}

/// A picture to edit as a data URL (`imageDataUrl`).
fn data_url(bytes: &[u8]) -> String {
    let mime = match image::guess_format(bytes) {
        Ok(image::ImageFormat::Jpeg) => "image/jpeg",
        Ok(image::ImageFormat::WebP) => "image/webp",
        Ok(image::ImageFormat::Gif) => "image/gif",
        _ => "image/png",
    };
    let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
    format!("data:{mime};base64,{b64}")
}

/// The pictures in an answer, as base64, in order (`picturesFrom`).
fn pictures_from(payload: &Value) -> Vec<String> {
    payload
        .get("data")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|d| d.get("b64_json").and_then(Value::as_str))
        .filter(|b| !b.is_empty())
        .map(String::from)
        .collect()
}

/// What the answer says it cost, in US dollars (`costOf`).
fn cost_of(payload: &Value) -> Option<f64> {
    payload
        .pointer("/usage/cost")
        .and_then(Value::as_f64)
        .filter(|c| c.is_finite())
}

/// What OpenRouter said in a refusal's body, or its status.
pub fn said(status: u16, body: &str) -> String {
    serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| {
            v.pointer("/error/message")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|m| !m.is_empty())
                .map(String::from)
        })
        .unwrap_or_else(|| format!("status {status}"))
}

/// A refusal sorted as the window sorts it (`refusal`): a bad key, or no
/// provider for the model, passes over; so does a busy or broken server; no
/// credit, or a request it won't do, stops.
fn refusal(status: u16, body: &str, what: &str) -> Miss {
    let said = said(status, body);
    match status {
        401 => Miss::pass(format!(
            "OpenRouter refused the key: {said} — Settings → API keys."
        )),
        402 => Miss::stop(format!("OpenRouter: {said} (the key is out of credit).")),
        404 => Miss::pass(format!(
            "OpenRouter can't make the {what} with this model: {said}. The privacy settings on \
             openrouter.ai (data policy, zero data retention, allowed providers) can rule out \
             all of its providers."
        )),
        429 | 500..=599 => Miss::pass(format!("OpenRouter refused the {what}: {said}")),
        _ => Miss::stop(format!("OpenRouter refused the {what}: {said}")),
    }
}

fn client(env: &Env, timeout: Duration) -> Result<reqwest::Client, Miss> {
    crate::proxy::apply_proxy(
        reqwest::Client::builder().timeout(timeout),
        env.proxy.as_ref(),
    )
    .and_then(|b| b.build().map_err(|e| e.to_string()))
    .map_err(|e| Miss::stop(format!("Could not reach OpenRouter: {e}")))
}

/// The headers every call sends (`openRouterHeaders`), with the key when there is one.
pub fn request(
    client: &reqwest::Client,
    method: reqwest::Method,
    url: String,
    key: Option<&str>,
) -> reqwest::RequestBuilder {
    let mut req = client
        .request(method, url)
        .header("HTTP-Referer", "https://github.com/tmac1973/haruspex")
        .header("X-Title", "Haruspex");
    if let Some(key) = key {
        req = req.bearer_auth(key);
    }
    req
}

/// Send `req` and read its JSON, or the miss for what went wrong.
async fn json_of(
    req: reqwest::RequestBuilder,
    what: &str,
    cancel: &CancellationToken,
) -> Result<Value, Miss> {
    let sent = async {
        let res = req.send().await.map_err(|e| {
            if e.is_timeout() {
                Miss::pass("OpenRouter did not answer in time.").of_kind(ImageErrorKind::Timeout)
            } else {
                Miss::pass(format!("Could not reach OpenRouter: {e}"))
            }
        })?;
        let status = res.status().as_u16();
        let text = res
            .text()
            .await
            .map_err(|e| Miss::pass(format!("Could not reach OpenRouter: {e}")))?;
        if !(200..300).contains(&status) {
            return Err(refusal(status, &text, what));
        }
        serde_json::from_str(&text)
            .map_err(|_| Miss::stop("OpenRouter sent an answer that is not JSON."))
    };
    tokio::select! {
        _ = cancel.cancelled() => Err(Miss::stop("Cancelled.")),
        answer = sent => answer,
    }
}

/// Model lists by API base, kept an hour (`hourlyList`).
static MODELS: Mutex<Vec<(String, Instant, Vec<ImageModel>)>> = Mutex::new(Vec::new());

async fn image_models(env: &Env, cancel: &CancellationToken) -> Result<Vec<ImageModel>, Miss> {
    let base = &env.openrouter_base;
    if let Some((_, _, models)) = MODELS
        .lock_or_recover()
        .iter()
        .find(|(b, at, _)| b == base && at.elapsed() < LIST_TTL)
    {
        return Ok(models.clone());
    }
    let client = client(env, LIST_TIMEOUT)?;
    let payload = json_of(
        request(
            &client,
            reqwest::Method::GET,
            format!("{base}/v1/images/models"),
            None,
        ),
        "request",
        cancel,
    )
    .await?;
    let models = parse_models(&payload);
    let mut kept = MODELS.lock_or_recover();
    kept.retain(|(b, _, _)| b != base);
    kept.push((base.clone(), Instant::now(), models.clone()));
    Ok(models)
}

/// `$0.04`, as the window writes a price (`formatUsd`).
pub fn format_usd(n: f64) -> String {
    if n >= 1.0 {
        return format!("${n:.2}");
    }
    // Two significant figures, then at least two places.
    let rounded: f64 = format!("{n:.1e}").parse().unwrap_or(n);
    let text = format!("{rounded}");
    let places = text.split_once('.').map_or(0, |(_, frac)| frac.len());
    format!("${rounded:.*}", places.max(2))
}

/// What `entry`'s model can do, from the model list (`capabilitiesOf`):
/// transparency when it lists a transparent background; never tiling or
/// LoRAs. Nothing, when the list can't be had or no longer has the model.
pub async fn capabilities_of(entry: &Entry, env: &Env) -> ImageCapabilities {
    let id = entry.model.trim();
    let models = image_models(env, &CancellationToken::new()).await;
    let model = models.ok().and_then(|m| m.into_iter().find(|m| m.id == id));
    let most = model.as_ref().map_or(0, ImageModel::max_edit_images);
    ImageCapabilities {
        transparency: model.is_some_and(|m| m.transparency()),
        seamless_tiling: false,
        loras: false,
        max_loras: 0,
        edit: most > 0,
        max_edit_images: most,
    }
}

/// Draw on `entry`'s OpenRouter model.
#[cfg(test)]
pub async fn draw_on(
    entry: &Entry,
    args: &ImageArgs,
    seed: u64,
    cancel: &CancellationToken,
    env: &Env,
) -> Result<Made, Miss> {
    draw_drawn(entry, args, seed, cancel, env)
        .await
        .map(|drawn| drawn.made)
}

/// [`draw_on`], with what it resolved (`generateWith`): the providers' own
/// sampler, which they don't say, no LoRAs, `NO_TILING` for a seamless
/// request, and `TRANSPARENCY_LOST` when the alpha asked for didn't come.
/// OpenRouter takes no negative prompt.
pub async fn draw_drawn(
    entry: &Entry,
    args: &ImageArgs,
    seed: u64,
    cancel: &CancellationToken,
    env: &Env,
) -> Result<Drawn, Miss> {
    // Refused before anything is paid for (`refuseUnsupported`).
    let unsupported = |m: &str| {
        Err(Miss::pass(m).of_kind(haruspex_core::job_images::ImageErrorKind::Unconfigured))
    };
    if args.inpaint.is_some() {
        return unsupported("OpenRouter models cannot extend pictures.");
    }
    if args.mask.is_some() {
        return unsupported("OpenRouter models cannot change only part of a picture.");
    }
    let id = entry.model.trim();
    if id.is_empty() {
        return Err(Miss::pass(format!(
            "No OpenRouter image model is chosen — {SECTION}."
        )));
    }
    let models = image_models(env, cancel).await?;
    let model = models
        .into_iter()
        .find(|m| m.id == id)
        .filter(ImageModel::draws_pictures)
        .ok_or_else(|| Miss::pass(format!("OpenRouter no longer lists {id} — {SECTION}.")))?;
    let key = entry.api_key.trim();
    if key.is_empty() {
        return Err(Miss::pass(format!(
            "No OpenRouter API key is chosen — {SECTION}."
        )));
    }

    if !args.edit.is_empty() && model.max_edit_images() == 0 {
        return Err(
            Miss::pass(format!("{} on OpenRouter can't edit pictures.", model.name))
                .of_kind(haruspex_core::job_images::ImageErrorKind::Unconfigured),
        );
    }
    let references: Vec<String> = args.edit.iter().map(|p| data_url(&p.bytes)).collect();
    let seed = seed % SEED_LIMIT;
    let transparent = args.transparent && model.transparency();
    let mut notes = Vec::new();
    if args.transparent && !transparent {
        notes.push(
            "This model cannot make transparent images, so the background is solid.".to_string(),
        );
    }
    let size = (args.width, args.height);
    let body = image_body(&model, &args.prompt, size, seed, transparent, &references);
    let client = client(env, GENERATE_TIMEOUT)?;
    let payload = json_of(
        request(
            &client,
            reqwest::Method::POST,
            format!("{}/v1/images", env.openrouter_base),
            Some(key),
        )
        .json(&body),
        "picture",
        cancel,
    )
    .await?;
    let pictures = pictures_from(&payload);
    let Some(picture) = pictures.first().cloned() else {
        return Err(Miss::stop("OpenRouter returned no picture."));
    };
    // Counted here, where it was paid, whatever happens to the pictures after.
    let cost = cost_of(&payload);
    if let Some(db) = &env.db {
        generation_spend::record(db, SpendKind::Picture, pictures.len() as u32, cost);
    }
    let raw = base64::engine::general_purpose::STANDARD
        .decode(picture.split_once(',').map_or(picture.as_str(), |(_, d)| d))
        .map_err(|e| Miss::stop(format!("OpenRouter's picture could not be read: {e}")))?;
    // Every backend returns a PNG of the size asked for.
    let bytes = haruspex_core::image_ops::ops::image_fit_cover(raw, args.width, args.height)
        .map_err(|e| Miss::stop(format!("OpenRouter's picture could not be read: {e}")))?;

    let lost = transparent
        && haruspex_core::image_ops::ops::image_transparent_fraction(bytes.clone())
            .is_ok_and(|f| f == 0.0);
    // `seen_notes` would also say "no part of it is transparent": the
    // backend's own sentence says it better.
    notes.splice(0..0, seen_notes(&bytes, args.transparent && !lost));
    if lost {
        notes.push(TRANSPARENCY_LOST.to_string());
    }
    Ok(Drawn {
        made: Made {
            bytes,
            seed,
            model: model.id,
            served_by: "OpenRouter".to_string(),
            notes,
            cost_usd: cost,
        },
        resolved: Resolved {
            // `PROVIDER_SAMPLER`: OpenRouter's providers don't say theirs.
            sampler: SamplerSettings {
                name: "provider".to_string(),
                steps: 0,
                cfg: 0.0,
            },
            loras: Vec::new(),
            seam_failed: args.seamless.then(|| NO_TILING.to_string()),
            transparency_failed: lost.then(|| TRANSPARENCY_LOST.to_string()),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::routing::{get, post};
    use axum::{Json, Router};
    use std::sync::Arc;

    fn png(width: u32, height: u32) -> String {
        base64::engine::general_purpose::STANDARD
            .encode(haruspex_core::image_ops::ops::image_clear_canvas(width, height).unwrap())
    }

    fn model_list() -> Value {
        json!({ "data": [
            {
                "id": "acme/painter",
                "name": "Painter",
                "supported_parameters": {
                    "aspect_ratio": { "type": "enum", "values": ["1:1", "16:9", "9:16"] },
                    "resolution": { "type": "enum", "values": ["1K", "2K"] },
                    "output_format": { "type": "enum", "values": ["png", "jpeg"] },
                    "background": { "type": "enum", "values": ["opaque", "transparent"] },
                    "seed": { "type": "range", "min": 0, "max": 2147483647 }
                }
            },
            {
                "id": "acme/editor",
                "supported_parameters": {
                    "input_references": { "type": "range", "min": 1, "max": 4 }
                }
            },
            {
                "id": "acme/mixer",
                "name": "Mixer",
                "supported_parameters": {
                    "input_references": { "type": "range", "min": 0, "max": 2 }
                }
            },
            { "name": "no id" }
        ]})
    }

    /// A mock OpenRouter; the bodies it was sent, and its base URL.
    async fn server(answer: (u16, Value)) -> (String, Arc<Mutex<Vec<Value>>>) {
        let sent = Arc::new(Mutex::new(Vec::new()));
        let seen = sent.clone();
        let app = Router::new()
            .route("/v1/images/models", get(|| async { Json(model_list()) }))
            .route(
                "/v1/images",
                post(move |Json(body): Json<Value>| {
                    let seen = seen.clone();
                    let answer = answer.clone();
                    async move {
                        seen.lock().unwrap().push(body);
                        (
                            axum::http::StatusCode::from_u16(answer.0).unwrap(),
                            Json(answer.1),
                        )
                    }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (format!("http://{addr}"), sent)
    }

    fn env(base: &str) -> Env {
        Env {
            poll: Duration::from_millis(5),
            retry_wait: Duration::from_millis(5),
            proxy: None,
            local: None,
            openrouter_base: base.into(),
            db: None,
            events: None,
        }
    }

    fn entry(model: &str, key: &str) -> Entry {
        Entry {
            name: "Painter".into(),
            backend: OPENROUTER.into(),
            model: model.into(),
            api_key: key.into(),
            ..Entry::default()
        }
    }

    fn args(extra: Value) -> ImageArgs {
        let mut call = json!({ "prompt": "a red fox" });
        for (k, v) in extra.as_object().unwrap() {
            call[k] = v.clone();
        }
        super::super::image::parse_args(&call).unwrap()
    }

    #[test]
    fn a_body_sends_only_what_the_model_lists() {
        let models = parse_models(&model_list());
        assert_eq!(models.len(), 3, "the row with no id is left out");
        assert!(models[0].draws_pictures() && !models[1].draws_pictures());
        let wide = image_body(&models[0], "fox", (1344, 768), 7, true, &[]);
        assert_eq!(wide["aspect_ratio"], "16:9");
        assert_eq!(
            wide["resolution"], "2K",
            "the smallest tier that reaches 1344"
        );
        assert_eq!(wide["output_format"], "png");
        assert_eq!(wide["background"], "transparent");
        assert_eq!(wide["seed"], 7);
        let bare = image_body(&models[1], "fox", (1024, 1024), 7, true, &[]);
        assert_eq!(
            bare,
            json!({ "model": "acme/editor", "prompt": "fox", "response_format": "b64_json" })
        );
    }

    #[test]
    fn prices_read_as_the_window_writes_them() {
        assert_eq!(format_usd(0.04), "$0.04");
        assert_eq!(format_usd(0.0123), "$0.012");
        assert_eq!(format_usd(0.5), "$0.50");
        assert_eq!(format_usd(2.0), "$2.00");
    }

    #[tokio::test]
    async fn a_picture_is_drawn_fitted_and_its_cost_kept() {
        let (base, sent) = server((
            200,
            json!({ "data": [{ "b64_json": png(64, 32) }], "usage": { "cost": 0.04 } }),
        ))
        .await;
        let cancel = CancellationToken::new();
        let db = haruspex_core::db::InstanceDb::open_in_memory();
        let env = Env {
            db: Some(db.clone()),
            ..env(&base)
        };

        let made = draw_on(
            &entry("acme/painter", "sk-or-key"),
            &args(json!({ "shape": "landscape" })),
            (1u64 << 31) + 5,
            &cancel,
            &env,
        )
        .await
        .unwrap();

        assert_eq!(made.seed, 5, "seeds stay under 2^31");
        assert_eq!(made.cost_usd, Some(0.04));
        // Counted toward the total Settings shows.
        let spent = generation_spend::spend(&db);
        assert_eq!((spent.pictures, spent.usd), (1, 0.04));
        assert_eq!(made.served_by, "OpenRouter");
        let picture = image::load_from_memory(&made.bytes).unwrap();
        assert_eq!(
            (picture.width(), picture.height()),
            (1344, 768),
            "fitted to the size asked for"
        );
        assert_eq!(sent.lock().unwrap()[0]["aspect_ratio"], "16:9");
    }

    #[tokio::test]
    async fn an_edit_sends_its_pictures_as_data_urls_to_a_model_that_takes_them() {
        let (base, sent) = server((200, json!({ "data": [{ "b64_json": png(8, 8) }] }))).await;
        let cancel = CancellationToken::new();
        let edit = ImageArgs {
            edit: vec![haruspex_core::job_images::EditPicture {
                name: "fox.png".into(),
                bytes: base64::engine::general_purpose::STANDARD
                    .decode(png(4, 4))
                    .unwrap(),
            }],
            ..args(json!({ "prompt": "make it night" }))
        };

        let mixer = entry("acme/mixer", "sk-or-key");
        let caps = capabilities_of(&mixer, &env(&base)).await;
        assert_eq!((caps.edit, caps.max_edit_images), (true, 2));
        draw_on(&mixer, &edit, 7, &cancel, &env(&base))
            .await
            .unwrap();
        let refs = sent.lock().unwrap()[0]["input_references"].clone();
        assert_eq!(refs[0]["type"], "image_url");
        assert!(refs[0]["image_url"]["url"]
            .as_str()
            .unwrap()
            .starts_with("data:image/png;base64,iVBOR"));

        // One that takes no pictures is passed over before anything is paid.
        let painter = entry("acme/painter", "sk-or-key");
        assert!(!capabilities_of(&painter, &env(&base)).await.edit);
        let miss = draw_on(&painter, &edit, 7, &cancel, &env(&base))
            .await
            .unwrap_err();
        assert!(miss.pass_over);
        assert_eq!(miss.message, "Painter on OpenRouter can't edit pictures.");
        assert_eq!(sent.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn refusals_pass_over_or_stop_as_the_window_sorts_them() {
        let cancel = CancellationToken::new();
        for (status, pass_over, starts) in [
            (
                401,
                true,
                "OpenRouter refused the key: Bad key — Settings → API keys.",
            ),
            (
                402,
                false,
                "OpenRouter: Bad key (the key is out of credit).",
            ),
            (429, true, "OpenRouter refused the picture: Bad key"),
            (400, false, "OpenRouter refused the picture: Bad key"),
        ] {
            let (base, _) = server((status, json!({ "error": { "message": "Bad key" } }))).await;
            let miss = draw_on(
                &entry("acme/painter", "k"),
                &args(json!({})),
                1,
                &cancel,
                &env(&base),
            )
            .await
            .unwrap_err();
            assert_eq!(miss.pass_over, pass_over, "{status}");
            assert!(
                miss.message.starts_with(starts),
                "{status}: {}",
                miss.message
            );
        }
    }

    #[tokio::test]
    async fn no_key_or_an_unlisted_model_is_passed_over_before_anything_is_paid() {
        let (base, sent) = server((200, json!({}))).await;
        let cancel = CancellationToken::new();
        let no_key = draw_on(
            &entry("acme/painter", " "),
            &args(json!({})),
            1,
            &cancel,
            &env(&base),
        )
        .await
        .unwrap_err();
        assert!(no_key.pass_over && no_key.message.starts_with("No OpenRouter API key"));
        let gone = draw_on(
            &entry("acme/gone", "k"),
            &args(json!({})),
            1,
            &cancel,
            &env(&base),
        )
        .await
        .unwrap_err();
        assert!(
            gone.pass_over
                && gone
                    .message
                    .starts_with("OpenRouter no longer lists acme/gone")
        );
        assert!(sent.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_mask_or_an_extend_is_refused_before_anything_is_paid_for() {
        let cancel = CancellationToken::new();
        let mut masked = args(json!({}));
        masked.mask = Some(vec![1]);
        let miss = draw_on(&entry("m", "k"), &masked, 7, &cancel, &env(""))
            .await
            .unwrap_err();
        assert_eq!(
            miss.message,
            "OpenRouter models cannot change only part of a picture."
        );
        assert!(miss.pass_over);
        let mut grown = args(json!({}));
        grown.inpaint = Some(super::super::image::Inpaint {
            canvas: vec![1],
            mask: vec![2],
        });
        let miss = draw_on(&entry("m", "k"), &grown, 7, &cancel, &env(""))
            .await
            .unwrap_err();
        assert_eq!(miss.message, "OpenRouter models cannot extend pictures.");
    }
}
