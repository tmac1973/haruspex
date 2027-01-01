//! `make_asset`: one sprite, icon or picture for the project the agent works
//! on ("a 32 px coin sprite in assets/"), with a window or without.
//!
//! It comes back like the asset job's (transparent, cropped, sized, reduced
//! to a palette and checked), not as a raw 1024² picture: the job's own
//! request builders and image pipeline run on a spec of one entry, through
//! the same router as `generate_image`. What only makes sense for a set is
//! left out: the style anchor, and sheets of several subjects.

use base64::Engine;
use haruspex_core::image_ops::ops::{
    image_check, image_default_profile, image_effective_profile, image_extract_palette,
    image_normalize,
};
use haruspex_core::image_ops::profile::{AssetKind, NormalizeProfile};
use haruspex_core::inference::CancellationToken;
use haruspex_core::job_images::{ImageCapabilities, ImageRequest};
use haruspex_core::jobs::pipelines::asset_generation::gate::check_label;
use haruspex_core::jobs::pipelines::asset_generation::request::build_entry_request;
use haruspex_core::jobs::pipelines::asset_generation::sheets::sheet_request;
use haruspex_core::jobs::pipelines::asset_generation::spec::{
    AnchorRef, AssetEntry, AssetSpec, AssetStyle,
};
use haruspex_core::rpc_args::blocking;
use haruspex_core::tools::native::draw_texture::io::{named_path, read, writable, write};
use haruspex_core::tools::native::make_asset::{ICON_SIZE, IMAGE_SIZE, SPRITE_SIZE};
use haruspex_core::tools::{ToolExecContext, ToolOutput};
use serde_json::Value;

use super::image::{app_env, entries_with_keys, Entry, Env};
use super::job_images::{args_of, as_png, capabilities_for, drawing_entry, route_drawn};
use super::{failed, random_seed, trimmed, TurnMedia};

/// The style when none is given. Neutral on purpose: medium and line only,
/// no colours (a colour scheme tints every asset).
const FALLBACK_STYLE: &str = "pixel art, flat shading, clean dark outlines";

/// The largest edge a request is drawn at, as the job clamps it.
const MAX_EDGE: u32 = 1024;

/// The smallest edge a plain picture is drawn at: the models make mush below.
const MIN_PICTURE_EDGE: u32 = 512;

/// How many colours `palette_from` takes from its picture.
const PALETTE_COLOURS: u32 = 16;

/// How often a sprite or icon that fails its checks is drawn.
const ATTEMPTS: u32 = 2;

/// What a call makes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Making {
    /// A sprite or an icon: cut out, sized and checked.
    Asset(AssetKind),
    /// A plain picture, as drawn; one that tiles when asked to.
    Picture { seamless: bool },
}

#[derive(Clone, Debug, PartialEq)]
struct Call {
    making: Making,
    prompt: String,
    size: u32,
    style: String,
    path: String,
    palette_from: String,
    overwrite: bool,
}

/// The call's arguments, or what is wrong with them.
fn parse(args: &Value) -> Result<Call, String> {
    let (making, default_size) = match trimmed(args.get("kind")) {
        "sprite" => (Making::Asset(AssetKind::Sprite), SPRITE_SIZE),
        "icon" => (Making::Asset(AssetKind::Icon), ICON_SIZE),
        "image" => {
            let seamless = args.get("seamless").and_then(Value::as_bool) == Some(true);
            (Making::Picture { seamless }, IMAGE_SIZE)
        }
        "texture" | "transition" => return Err("Textures are drawn with draw_texture.".into()),
        _ => return Err("kind must be one of sprite, icon, image.".into()),
    };
    let prompt = trimmed(args.get("prompt"));
    let path = trimmed(args.get("path"));
    if prompt.is_empty() || path.is_empty() {
        return Err("make_asset needs \"prompt\" and \"path\".".into());
    }
    if !path.to_lowercase().ends_with(".png") {
        return Err("path must end in .png.".into());
    }
    let size = args
        .get("size")
        .and_then(Value::as_f64)
        .filter(|size| *size > 0.0)
        .map_or(default_size, |size| {
            (size.round() as u32).clamp(1, MAX_EDGE)
        });
    Ok(Call {
        making,
        prompt: prompt.to_string(),
        size,
        style: trimmed(args.get("style")).to_string(),
        path: path.to_string(),
        palette_from: trimmed(args.get("palette_from")).to_string(),
        overwrite: args.get("overwrite").and_then(Value::as_bool) == Some(true),
    })
}

/// A finished file, and what the answer says about it.
struct Asset {
    png: Vec<u8>,
    width: u32,
    height: u32,
    seed: u64,
    model: String,
    /// The checks it failed, in plain words.
    failed: Vec<&'static str>,
    notes: Vec<String>,
}

/// The image models a call draws on.
struct Models<'a> {
    all: &'a [Entry],
    env: &'a Env,
    cancel: &'a CancellationToken,
}

impl Models<'_> {
    /// One drawing, by the first model that can and answers.
    async fn draw(&self, request: &ImageRequest) -> Result<Asset, String> {
        let seed = request.seed.unwrap_or_else(random_seed);
        let (drawn, _) = route_drawn(self.all, &args_of(request), seed, self.cancel, self.env)
            .await
            .map_err(|e| e.message)?;
        let (png, width, height) = as_png(drawn.made.bytes).map_err(|e| e.message)?;
        let mut notes = drawn.made.notes;
        if let Some(why) = drawn.resolved.seam_failed {
            notes.push(format!("It does not tile: {why}"));
        }
        Ok(Asset {
            png,
            width,
            height,
            seed: drawn.made.seed,
            model: drawn.made.model,
            failed: Vec::new(),
            notes,
        })
    }

    /// What the model a transparent drawing goes to can do.
    async fn capabilities(&self) -> ImageCapabilities {
        match drawing_entry(self.all) {
            Some(entry) => capabilities_for(&entry, self.env).await,
            None => ImageCapabilities::default(),
        }
    }
}

/// A plain picture's request. It is not made smaller, so it is drawn at a
/// size the models can draw.
fn picture_request(call: &Call, seamless: bool) -> ImageRequest {
    let edge = call.size.clamp(MIN_PICTURE_EDGE, MAX_EDGE);
    let edge = (f64::from(edge) / 64.0).round() as u32 * 64;
    ImageRequest {
        prompt: call.prompt.clone(),
        width: edge,
        height: edge,
        seamless,
        ..ImageRequest::default()
    }
}

/// A sprite's or icon's request, as the job asks for one: with alpha, a sheet
/// of one with a transparent background; without, the single entry on a
/// colour that is cut away.
fn asset_request(
    call: &Call,
    kind: AssetKind,
    profile: &NormalizeProfile,
    caps: &ImageCapabilities,
) -> ImageRequest {
    let entry = AssetEntry {
        id: "asset".into(),
        kind,
        prompt: call.prompt.clone(),
        out: "asset.png".into(),
        size: None,
        seamless: None,
        sheet: None,
        seed: None,
        negative_prompt: None,
        notes: None,
        rejected: None,
        recipe: None,
        drawn: None,
        variants: None,
    };
    let style = match call.style.is_empty() {
        true => FALLBACK_STYLE.to_string(),
        false => call.style.clone(),
    };
    let spec = AssetSpec {
        version: 1,
        style: AssetStyle {
            prompt: style,
            ..AssetStyle::default()
        },
        anchor: AnchorRef {
            image: String::new(),
            recipe: String::new(),
            sheet: None,
        },
        normalize: profile.clone(),
        entries: vec![entry.clone()],
        transitions: None,
        unknown: Default::default(),
    };
    if caps.transparency {
        sheet_request(&[entry], &spec)
    } else {
        build_entry_request(&entry, &spec, profile, caps, MAX_EDGE, None).request
    }
}

/// Cut out, size, reduce and check one drawing.
async fn finish(
    drawn: Asset,
    kind: AssetKind,
    profile: &NormalizeProfile,
) -> Result<Asset, String> {
    let profile = profile.clone();
    blocking(move || {
        let made = image_normalize(drawn.png, profile.clone(), kind)?;
        let report = image_check(made.stats, profile, kind);
        let (png, width, height) = as_png(made.bytes).map_err(|e| e.message)?;
        Ok(Asset {
            png,
            width,
            height,
            failed: report.failed.into_iter().map(check_label).collect(),
            ..drawn
        })
    })
    .await
}

/// Draw what `call` asks for. A sprite or icon that fails its checks is drawn
/// once more, and the one that failed fewer is kept: a usable picture is
/// never thrown away.
async fn make(call: &Call, palette: Vec<u32>, models: &Models<'_>) -> Result<Asset, String> {
    let kind = match call.making {
        Making::Picture { seamless } => {
            return models.draw(&picture_request(call, seamless)).await;
        }
        Making::Asset(kind) => kind,
    };
    // An empty palette lets the asset take its own.
    let profile = NormalizeProfile {
        target_size: call.size,
        palette,
        ..image_default_profile()
    };
    let profile = image_effective_profile(profile, kind);
    let request = asset_request(call, kind, &profile, &models.capabilities().await);

    let mut best: Option<Asset> = None;
    let mut trouble = String::new();
    for _ in 0..ATTEMPTS {
        let made = match models.draw(&request).await {
            Ok(drawn) => finish(drawn, kind, &profile).await,
            Err(e) => Err(e),
        };
        match made {
            Ok(asset) if asset.failed.is_empty() => return Ok(asset),
            Ok(asset) => {
                if best
                    .as_ref()
                    .is_none_or(|b| asset.failed.len() < b.failed.len())
                {
                    best = Some(asset);
                }
            }
            // A second drawing that failed doesn't lose the first.
            Err(e) => {
                trouble = e;
                break;
            }
        }
    }
    best.ok_or(trouble)
}

/// What the call answers: the file it wrote, and what to know about it.
fn answer(asset: &Asset, file: &str) -> String {
    let checks = if asset.failed.is_empty() {
        "It passed its checks.".to_string()
    } else {
        format!(
            "It failed these checks: {} — look at it and decide whether to redo it.",
            asset.failed.join("; ")
        )
    };
    let mut lines = vec![
        format!(
            "Wrote {file} ({}×{}, {}, seed {}).",
            asset.width, asset.height, asset.model, asset.seed
        ),
        checks,
    ];
    lines.extend(asset.notes.iter().cloned());
    lines.join(" ")
}

/// The colours of the picture `path` names; none when no path is given.
async fn palette_from(path: &str, ctx: &ToolExecContext) -> Result<Vec<u32>, String> {
    if path.is_empty() {
        return Ok(Vec::new());
    }
    let colours = match read(path, ctx.workdir.as_deref()).await {
        Ok(bytes) => blocking(move || image_extract_palette(bytes, PALETTE_COLOURS, None)).await,
        Err(e) => Err(e),
    };
    colours.map_err(|e| format!("Could not read palette_from {path}: {e}"))
}

async fn make_and_write(
    args: &Value,
    ctx: &ToolExecContext,
    (all, env): (&[Entry], &Env),
) -> Result<ToolOutput, String> {
    let call = parse(args)?;
    let workdir = ctx.workdir.as_deref();
    // Refuse a path it could not write before spending a minute drawing.
    let file = writable(&call.path, workdir, call.overwrite)?;
    let palette = palette_from(&call.palette_from, ctx).await?;

    let models = Models {
        all,
        env,
        cancel: &ctx.cancel,
    };
    let making = make(&call, palette, &models);
    let asset = crate::host_tools::progress::ticking("Drawing", making)
        .await
        .map_err(|e| format!("Could not make it: {e}"))?;
    // Something else may have written there while it was drawn.
    writable(&call.path, workdir, call.overwrite)?;
    write(ctx, &file, &asset.png).await?;

    let named = named_path(&call.path, workdir);
    let picture = base64::engine::general_purpose::STANDARD.encode(&asset.png);
    // So a model that sees can look at what it made, and redo it.
    Ok(ToolOutput::with_picture(
        answer(&asset, &named),
        named,
        format!("data:image/png;base64,{picture}"),
    ))
}

/// `make_asset`.
pub async fn run(media: &TurnMedia, args: &Value, ctx: &ToolExecContext) -> ToolOutput {
    let all = entries_with_keys(&media.db).await;
    let env = app_env(&media.host, &media.db);
    make_and_write(args, ctx, (&all, &env))
        .await
        .unwrap_or_else(failed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host_tools::media::job_images::tests::{comfy, entry, env};
    use haruspex_core::image_ops::png::encode_rgba;
    use haruspex_core::tools::native::make_asset;
    use image::{Rgba, RgbaImage};
    use serde_json::json;
    use std::path::Path;
    use std::sync::{Arc, Mutex};

    #[test]
    fn a_call_is_read_with_each_kinds_size() {
        let of = |args: Value| parse(&args);
        let call = |kind: &str| json!({ "kind": kind, "prompt": " a coin ", "path": "c.png" });
        let sprite = of(call("sprite")).unwrap();
        assert_eq!(sprite.making, Making::Asset(AssetKind::Sprite));
        assert_eq!((sprite.size, sprite.prompt.as_str()), (64, "a coin"));
        assert_eq!(of(call("icon")).unwrap().size, 32);
        assert_eq!(of(call("image")).unwrap().size, 1024);
        let mut sized = call("icon");
        sized["size"] = json!(47.6);
        sized["seamless"] = json!(true);
        let sized = of(sized).unwrap();
        assert_eq!(
            (sized.size, sized.making),
            (48, Making::Asset(AssetKind::Icon))
        );
        let mut tiling = call("image");
        tiling["seamless"] = json!(true);
        assert_eq!(
            of(tiling).unwrap().making,
            Making::Picture { seamless: true }
        );

        for kind in ["texture", "transition"] {
            assert_eq!(
                of(call(kind)).unwrap_err(),
                "Textures are drawn with draw_texture."
            );
        }
        assert!(of(call("model")).unwrap_err().contains("must be one of"));
        assert!(of(json!({ "kind": "icon", "prompt": "a coin" })).is_err());
        let jpg = json!({ "kind": "icon", "prompt": "a coin", "path": "c.jpg" });
        assert_eq!(of(jpg).unwrap_err(), "path must end in .png.");
    }

    /// The schema's kinds are the ones a call may name.
    #[test]
    fn the_schema_lists_the_kinds_it_makes() {
        let (definition, _) = make_asset::definition();
        let kinds = definition.function.parameters["properties"]["kind"]["enum"].clone();
        for kind in kinds.as_array().unwrap() {
            let args = json!({ "kind": kind, "prompt": "x", "path": "x.png" });
            assert!(parse(&args).is_ok(), "{kind}");
        }
    }

    #[test]
    fn a_model_with_alpha_is_asked_for_a_clear_sheet_of_one() {
        let call = parse(&json!({ "kind": "sprite", "prompt": "a slime", "path": "s.png" }));
        let call = call.unwrap();
        let profile = image_effective_profile(image_default_profile(), AssetKind::Sprite);
        let with = |transparency: bool| ImageCapabilities {
            transparency,
            ..ImageCapabilities::default()
        };
        let clear = asset_request(&call, AssetKind::Sprite, &profile, &with(true));
        assert!(clear.transparent);
        assert!(clear.prompt.starts_with(FALLBACK_STYLE), "{}", clear.prompt);
        assert!(clear.prompt.contains("a slime"));
        let keyed = asset_request(&call, AssetKind::Sprite, &profile, &with(false));
        assert!(!keyed.transparent);
        assert!(keyed.prompt.contains("background"), "{}", keyed.prompt);
        assert_ne!(keyed.negative_prompt, "");
    }

    #[test]
    fn a_plain_picture_is_drawn_no_smaller_than_the_models_can() {
        let sized = |size: u32| {
            let args = json!({ "kind": "image", "prompt": "x", "path": "x.png", "size": size });
            picture_request(&parse(&args).unwrap(), true)
        };
        assert_eq!((sized(64).width, sized(64).height), (512, 512));
        assert_eq!(sized(700).width, 704);
        assert_eq!(sized(4000).width, 1024);
        assert!(sized(64).seamless);
    }

    /// A shaded ball on a flat field, as an opaque model draws one.
    fn ball() -> Vec<u8> {
        let img = RgbaImage::from_fn(256, 256, |x, y| {
            let (dx, dy) = (x as f32 - 128.0, y as f32 - 128.0);
            if (dx * dx + dy * dy).sqrt() > 80.0 {
                return Rgba([255, 0, 255, 255]);
            }
            let shade = 60 + ((x / 16 + y / 16) % 6) as u8 * 30;
            Rgba([shade / 3, shade, shade / 2, 255])
        });
        encode_rgba(&img, "test").unwrap()
    }

    /// A Code turn's context in `dir`.
    fn ctx(dir: &Path) -> ToolExecContext {
        use haruspex_core::events::EventBus;
        use haruspex_core::secrets::SecretRedactor;
        use haruspex_core::tools::{
            HeadlessInteractionDelegate, NoopScreenCaptureService, ToolModeProfile,
        };
        ToolExecContext {
            descriptor: None,
            user_images: Vec::new(),
            user_audio: Vec::new(),
            skills: None,
            session_id: "make-asset-test".into(),
            turn_id: "t".into(),
            profile: ToolModeProfile::Code,
            pty_session: None,
            deep_research: false,
            read_only: false,
            workdir: Some(dir.to_path_buf()),
            db: None,
            user_db: None,
            user_paths: None,
            bus: EventBus::default(),
            redactor: SecretRedactor::new(),
            screen: Arc::new(NoopScreenCaptureService),
            interaction: Arc::new(HeadlessInteractionDelegate),
            external: None,
            cancel: CancellationToken::new(),
        }
    }

    struct Ran {
        out: Result<ToolOutput, String>,
        /// The workflows the image server was sent.
        sent: Vec<Value>,
    }

    /// `args` in `dir`, on a ComfyUI that hands back `picture`.
    async fn ran(dir: &Path, picture: Vec<u8>, args: Value) -> Ran {
        let sent = Arc::new(Mutex::new(Vec::new()));
        let url = comfy(picture, sent.clone()).await;
        let all = [Entry {
            url,
            ..entry("SD", "comfyui", "sd15.safetensors")
        }];
        let out = make_and_write(&args, &ctx(dir), (&all, &env(""))).await;
        let sent = sent.lock().unwrap().clone();
        Ran { out, sent }
    }

    #[tokio::test]
    async fn a_sprite_is_cut_out_and_written_at_its_size() {
        let dir = tempfile::tempdir().unwrap();
        let args = json!({
            "kind": "sprite", "prompt": "a green ball", "path": "art/ball.png", "size": 32
        });
        let ran = ran(dir.path(), ball(), args).await;
        let out = ran.out.unwrap();
        assert_eq!(ran.sent.len(), 1, "{}", out.content);
        let file = dir.path().join("art/ball.png");
        let img = image::open(&file).unwrap().to_rgba8();
        assert!(img.width() <= 32 && img.height() <= 32);
        assert_eq!(img.get_pixel(0, 0)[3], 0, "the background is gone");
        assert!(img.pixels().any(|p| p[3] == 255));
        // The checkpoint and the step's file link read this start.
        assert!(
            out.content
                .starts_with(&format!("Wrote {}/art/ball.png (", dir.path().display())),
            "{}",
            out.content
        );
        assert!(
            out.content.contains("It passed its checks."),
            "{}",
            out.content
        );
        assert_eq!((out.images.len(), out.model_images.len()), (1, 1));
    }

    #[tokio::test]
    async fn one_that_fails_its_checks_is_drawn_again_then_kept_and_said() {
        let dir = tempfile::tempdir().unwrap();
        // Nothing but its outline's colour: too little detail, twice.
        let flat = RgbaImage::from_fn(256, 256, |x, y| {
            match (64..192).contains(&x) && (64..192).contains(&y) {
                true => Rgba([26, 26, 26, 255]),
                false => Rgba([255, 0, 255, 255]),
            }
        });
        let args = json!({ "kind": "icon", "prompt": "a square", "path": "s.png" });
        let ran = ran(dir.path(), encode_rgba(&flat, "test").unwrap(), args).await;
        assert_eq!(ran.sent.len(), 2);
        let said = ran.out.unwrap().content;
        assert!(
            said.contains("It failed these checks: too little detail"),
            "{said}"
        );
        assert!(dir.path().join("s.png").exists());
    }

    #[tokio::test]
    async fn a_picture_is_kept_as_drawn_and_said_when_it_does_not_tile() {
        let dir = tempfile::tempdir().unwrap();
        let args = json!({ "kind": "image", "prompt": "a ball", "path": "p.png" });
        let ran = ran(dir.path(), ball(), args).await;
        assert!(ran.out.unwrap().content.contains("(256×256, "));
        assert_eq!(std::fs::read(dir.path().join("p.png")).unwrap(), ball());
    }

    #[tokio::test]
    async fn a_sprite_takes_the_colours_of_palette_from() {
        let dir = tempfile::tempdir().unwrap();
        let red = RgbaImage::from_fn(8, 8, |x, _| Rgba([200 + x as u8, 10, 10, 255]));
        std::fs::write(
            dir.path().join("hero.png"),
            encode_rgba(&red, "test").unwrap(),
        )
        .unwrap();
        let args = json!({
            "kind": "sprite", "prompt": "a ball", "path": "b.png", "palette_from": "hero.png"
        });
        ran(dir.path(), ball(), args).await.out.unwrap();
        let img = image::open(dir.path().join("b.png")).unwrap().to_rgba8();
        let outline = Rgba([0x1a, 0x1a, 0x1a, 0xff]);
        for p in img.pixels().filter(|p| p[3] > 0 && **p != outline) {
            assert!(p[0] >= 200 && p[1] == 10, "{p:?} is not the hero's");
        }

        let missing = json!({
            "kind": "sprite", "prompt": "a ball", "path": "c.png", "palette_from": "no.png"
        });
        let ran = ran(dir.path(), ball(), missing).await;
        assert!(ran.out.unwrap_err().contains("palette_from no.png"));
        assert!(ran.sent.is_empty());
    }

    #[tokio::test]
    async fn a_file_it_may_not_write_is_refused_before_anything_is_drawn() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("coin.png"), "mine").unwrap();
        let args = |path: &str| json!({ "kind": "image", "prompt": "a coin", "path": path });
        let taken = ran(dir.path(), ball(), args("coin.png")).await;
        let said = taken.out.unwrap_err();
        assert!(
            said.contains("already exists") && said.contains("overwrite: true"),
            "{said}"
        );
        let outside = ran(dir.path(), ball(), args("../coin.png")).await;
        assert!(outside.out.is_err());
        assert!(taken.sent.is_empty() && outside.sent.is_empty());
        assert_eq!(
            std::fs::read_to_string(dir.path().join("coin.png")).unwrap(),
            "mine"
        );

        let mut replace = args("coin.png");
        replace["overwrite"] = json!(true);
        ran(dir.path(), ball(), replace).await.out.unwrap();
        assert_eq!(std::fs::read(dir.path().join("coin.png")).unwrap(), ball());
    }
}
