//! `draw_texture`: tiling textures drawn by code from a recipe, and the
//! transition sets between them. It needs no image backend and no window.
//!
//! A call starts from a preset, a texture it drew before, or a recipe
//! ([`material`]). The recipe's format is long, so it is returned on request
//! rather than sent with every turn.
//!
//! The one texture tool: the Code tab has it while its Textures helper is on,
//! the Shell with Full access, and a job when its tool list names it (the 3D
//! models job's Allow textures box). See [`TEXTURE_TOOL_FAMILY`].

mod ground_note;
pub mod io;
mod material;
mod smooth;
mod transition;

use async_trait::async_trait;
use serde_json::{json, Value};

use crate::image_ops::ops::{
    image_contact_sheet, image_extract_palette, texture_ground_contrast, texture_ground_preview,
    texture_render, texture_repeat_note, texture_validate,
};
use crate::image_ops::texture::drawn::{stamp, Drawn, Style};
use crate::image_ops::texture::edit::MAX_CHANGES;
use crate::image_ops::texture::guide::recipe_guide;
use crate::image_ops::texture::maps::Map;
use crate::image_ops::texture::presets::preset_names;
use crate::image_ops::texture::transition_map::transition_files;
use crate::image_ops::texture::{seed_of, TextureRecipe, MAX_VARIANTS};
use crate::tools::delegates::{ToolOutput, IMAGE_ATTACHED_NOTE};
use crate::tools::registry::{
    NativeTool, ToolDefinition, ToolExecContext, ToolMeta, TEXTURE_TOOL_FAMILY,
};
use ground_note::{ground_note, sprites_arg, MAX_SPRITES};
use io::{named_path, read, writable, write};
use material::{changed, first, Material};

pub const DRAW_TEXTURE_TOOL: &str = "draw_texture";

/// Its line in the Code system prompt, while the session is offered it.
pub const DRAW_TEXTURE_PROMPT: &str = "- draw_texture — draw a tiling texture (ground, wall, \
     floor) or the edge tiles between two, by code. To change one it drew (its colours, its \
     moss), pass that file's path as from, with changes and overwrite: true.";

/// A texture's edge when none is asked for: the tile its recipe is written for.
const TEXTURE_SIZE: u32 = 32;

/// How wide a tiled preview aims to be, in pixels.
const PREVIEW_EDGE: u32 = 480;

/// How many colours `palette_from` takes from its picture.
const PALETTE_COLOURS: u32 = 16;

/// What a refused recipe ends with.
const FORMAT_HINT: &str = "Call with guide: true for the format.";

pub struct DrawTextureTool;

/// What a call says whichever kind it draws.
struct Call {
    path: String,
    /// None for the material's own size, or the default.
    size: Option<u32>,
    overwrite: bool,
    /// Packed `0xRRGGBBAA`; empty keeps the material's own colours.
    palette: Vec<u32>,
    /// None for the material's own.
    style: Option<Style>,
    maps: Vec<Map>,
}

impl Call {
    fn size(&self, material: &Material) -> u32 {
        // A smooth texture's own size is no size for a pixel one.
        let own = material.size.filter(|_| material.style == Style::Pixel);
        self.size.or(own).unwrap_or(TEXTURE_SIZE)
    }
}

fn wants_guide(args: &Value) -> bool {
    args.get("guide").and_then(Value::as_bool) == Some(true)
}

/// The recipe's format, and how to change a part of one.
fn guide() -> String {
    let mut lines = recipe_guide();
    lines.extend([
        String::new(),
        "To change a drawn texture, pass its path as \"from\" and only what changes:".into(),
        r##"[{ "at": "layers.0.relief", "value": 0.6 }, { "at": "base.ramp.0", "value": "#2a2a2d" }]"##
            .into(),
        "\"layers.+\" adds a layer on top; value null removes what is there.".into(),
        String::new(),
        "With style: \"smooth\" the same recipe is drawn with soft edges and real height, for 3D.".into(),
        "It may also have, each 0 to 1:".into(),
        "- on base: relief, how bumpy; roughness (0 mirror, 1 chalk; 0.8 if left out); metalness".into(),
        "  (1 is bare metal; 0 if left out).".into(),
        "- on any layer: roughness, metalness, and glow for what gives off light. Left out, what is".into(),
        "  under it stays. On bricks, planks, stones, hex and herringbone, gap_material: {".into(),
        "  roughness?, metalness?, glow? } is the mortar's.".into(),
        "- on an expr layer: height, a formula. On the recipe: depth, how deep it all looks.".into(),
        "Rust on metal: base metalness 1 and roughness 0.4, under a rust layer with metalness 0 and".into(),
        "roughness 0.95.".into(),
    ]);
    lines.join("\n")
}

/// A second material makes a set of a call that doesn't say which it wants.
fn is_transition(args: &Value) -> bool {
    match args.get("kind").filter(|k| !k.is_null()) {
        Some(kind) => kind == "transition",
        None => has_second(args),
    }
}

/// Whether a call names a material only a transition set has.
fn has_second(args: &Value) -> bool {
    ["recipe_b", "cap"]
        .iter()
        .any(|key| args.get(key).is_some_and(|v| !v.is_null()))
}

/// How many variants a call asks for.
fn variants_of(args: &Value) -> u32 {
    args.get("variants")
        .and_then(Value::as_f64)
        .filter(|n| *n >= 1.0)
        .map(|n| (n.round() as u32).min(MAX_VARIANTS))
        .unwrap_or(1)
}

/// The files a call writes, as it names them: what a Code turn's write guard
/// saves before it runs. None for a call with no path, or for the guide.
pub fn files_of(args: &Value) -> Vec<String> {
    if wants_guide(args) {
        return Vec::new();
    }
    let Some(path) = text(args, "path") else {
        return Vec::new();
    };
    if is_transition(args) {
        let (sheet, map) = transition_files(&path);
        return vec![sheet, map];
    }
    // Maps it doesn't know are refused, and nothing is written.
    let maps = smooth::maps_arg(args.get("maps")).unwrap_or_default();
    smooth::files(&path, variants_of(args), &maps)
}

fn refuse(message: impl AsRef<str>) -> ToolOutput {
    ToolOutput::err(format!("Error: {}", message.as_ref()))
}

/// A string argument, trimmed; None when it is blank or not a string.
fn text(args: &Value, key: &str) -> Option<String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
}

/// What every call needs, or what is wrong with it.
async fn parse_call(args: &Value, ctx: &ToolExecContext) -> Result<Call, String> {
    let kind = args.get("kind").filter(|k| !k.is_null());
    if kind.is_some_and(|k| !matches!(k.as_str(), Some("texture" | "transition"))) {
        return Err("kind must be texture or transition.".into());
    }
    if !is_transition(args) && has_second(args) {
        return Err("recipe_b and cap are for a transition set: pass kind: \"transition\".".into());
    }
    let Some(path) = text(args, "path") else {
        return Err(format!(
            "{DRAW_TEXTURE_TOOL} needs \"path\", where to write the PNG."
        ));
    };
    if !path.to_lowercase().ends_with(".png") {
        return Err(format!(
            "{DRAW_TEXTURE_TOOL} writes a PNG: give path a .png name."
        ));
    }
    let palette = match text(args, "palette_from") {
        Some(from) => read(&from, ctx.workdir.as_deref())
            .await
            .and_then(|bytes| image_extract_palette(bytes, PALETTE_COLOURS, None))
            .map_err(|e| format!("Could not read palette_from {from}: {e}"))?,
        None => Vec::new(),
    };
    let maps = smooth::maps_arg(args.get("maps"))?;
    let style = match args.get("style").filter(|s| !s.is_null()) {
        None => (!maps.is_empty()).then_some(Style::Smooth),
        Some(style) => Some(
            serde_json::from_value(style.clone())
                .map_err(|_| "style must be pixel or smooth.".to_string())?,
        ),
    };
    if style == Some(Style::Pixel) && !maps.is_empty() {
        return Err("maps need style: \"smooth\".".into());
    }
    Ok(Call {
        path,
        style,
        maps,
        size: args
            .get("size")
            .and_then(Value::as_f64)
            .filter(|n| *n > 0.0)
            .map(|n| n.round().min(f64::from(u32::MAX)) as u32),
        overwrite: args.get("overwrite").and_then(Value::as_bool) == Some(true),
        palette,
    })
}

/// The first tile as the model is shown it, laid 3×3 as a map lays it, with
/// the sprites that will stand on it, and what the check of those says.
async fn preview(
    tile: &[u8],
    size: u32,
    sprites: &[String],
    ctx: &ToolExecContext,
) -> Result<(Vec<u8>, Option<String>), String> {
    // A whole number, so the copies meet exactly.
    let scale = (PREVIEW_EDGE / 3 / size).max(1);
    if sprites.is_empty() {
        let sheet = image_contact_sheet(vec![tile.to_vec(); 9], size * scale)?;
        return Ok((sheet, None));
    }
    let mut images = Vec::with_capacity(sprites.len());
    for path in sprites {
        let bytes = read(path, ctx.workdir.as_deref()).await;
        images.push(bytes.map_err(|e| format!("Could not read the sprite {path}: {e}"))?);
    }
    let note = match texture_ground_contrast(tile.to_vec(), images.clone())? {
        Some(contrast) => ground_note(&contrast, sprites),
        None => "The sprites have no opaque pixels to measure.".into(),
    };
    let shown = texture_ground_preview(tile.to_vec(), scale, images)?;
    Ok((shown, Some(note)))
}

/// A texture: every variant written, and the first shown back tiled, so the
/// model sees what repeats.
async fn draw_texture(args: &Value, call: &Call, ctx: &ToolExecContext) -> ToolOutput {
    let started = first(args, ctx).await;
    let started = match started {
        Ok(material) => material,
        Err(e) => return refuse(e),
    };
    let before = started.recipe.clone();
    let material = match changed(started, args) {
        Ok(material) => material,
        Err(e) => return refuse(e),
    };
    if let Err(e) = texture_validate(material.recipe.clone()) {
        // A wrong change needs the recipe it was made to, not the whole guide.
        return refuse(match material.recipe == before {
            true => format!("The recipe was refused: {e} {FORMAT_HINT}"),
            false => {
                format!("The changed recipe was refused: {e} Before the changes it was {before}")
            }
        });
    }
    let workdir = ctx.workdir.as_deref();
    let variants = variants_of(args);
    let smooth = call.style.unwrap_or(material.style) == Style::Smooth;
    if smooth {
        if let Err(e) = smooth::check(call, args, &material, variants) {
            return refuse(e);
        }
    }
    let paths = smooth::files(&call.path, variants, &call.maps);
    let files: Result<Vec<_>, String> = paths
        .iter()
        .map(|p| writable(p, workdir, call.overwrite))
        .collect();
    let files = match files {
        Ok(files) => files,
        Err(e) => return refuse(e),
    };

    if smooth {
        return smooth::draw(call, &material, variants, &files, &paths, ctx).await;
    }
    let sprites = match sprites_arg(args.get("sprites")) {
        Ok(sprites) => sprites,
        Err(e) => return refuse(e),
    };

    // Seeded from the path, or as the file it starts from was, so a revised
    // recipe moves only what it changed.
    let target = named_path(&call.path, workdir);
    let size = call.size(&material);
    let seed = material.seed.unwrap_or_else(|| seed_of(&target));
    let palette = match call.palette.is_empty() {
        true => &material.palette,
        false => &call.palette,
    };
    let drawn = serde_json::from_value::<TextureRecipe>(material.recipe.clone())
        .map_err(|e| e.to_string())
        .and_then(|recipe| texture_render(recipe, size, seed, paths.len() as u32, palette.clone()))
        .and_then(|tiles| {
            let drawn = Drawn::pixel(material.recipe.clone(), size, seed, palette.clone());
            stamp(tiles, drawn)
        });
    let tiles = match drawn {
        Ok(tiles) => tiles,
        Err(e) => return refuse(format!("Could not draw it: {e}")),
    };
    // What repeats is said of a first draw only. Copies of one tile are always
    // alike, and told so after every change, a model redrew one thirty times.
    let redrawn = material.seed.is_some() || call.overwrite;
    let repeats = match redrawn {
        true => Ok(None),
        false => texture_repeat_note(material.recipe.clone(), &tiles[0]),
    };
    let repeats = match repeats {
        Ok(repeats) => repeats,
        Err(e) => return refuse(e),
    };
    let (shown, ground) = match preview(&tiles[0], size, &sprites, ctx).await {
        Ok(shown) => shown,
        Err(e) => return refuse(e),
    };
    for (file, bytes) in files.iter().zip(&tiles) {
        if let Err(e) = write(ctx, file, bytes).await {
            return refuse(e);
        }
    }

    let wrote: Vec<String> = paths.iter().map(|p| named_path(p, workdir)).collect();
    let on_it = match &ground {
        Some(_) => ", with the sprites on the diagonal",
        None => "",
    };
    let look = match redrawn {
        true => "It is done once it reads as the material: copies of a tile are always alike, and variants hide that. After three changes, keep it and say what you would still change.",
        false => "If a line or a spot sits in the same place in every copy, take it out, once.",
    };
    let mut note = format!(
        "Wrote {} ({size}×{size}). {IMAGE_ATTACHED_NOTE} The image shows \
         the first laid 3×3, as a map lays it{on_it}. {look} To change part of it, pass \
         from: \"{}\", changes and overwrite: true.",
        wrote.join(", "),
        call.path
    );
    if let Some(repeats) = repeats {
        note.push_str(&format!(" Measured: {repeats}"));
    }
    if material.unseen {
        note.push_str(&format!(" Its recipe: {}", material.recipe));
    }
    if let Some(ground) = ground {
        note.push(' ');
        note.push_str(&ground);
    }
    ToolOutput::with_picture(note, target, png_data_url(&shown))
}

#[async_trait]
impl NativeTool for DrawTextureTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            DRAW_TEXTURE_TOOL,
            format!(
                "Draw a tiling texture PNG by code, in about a second: ground, floors, walls, or \
                 a 3D model's material with its maps. Or a transition set, the 16 edge tiles \
                 where two of your textures meet. It draws surfaces, not objects. Start from a \
                 preset or a texture you drew, and pass changes for what should differ. For a \
                 material no preset is close to, write a recipe, after a call with guide: true: \
                 it has layers for most surfaces, and formulas for patterns such as wicker or \
                 scales. Presets: {}.",
                preset_names().join(", ")
            ),
            json!({
                "type": "object",
                "properties": {
                    "guide": {
                        "type": "boolean",
                        "description": "true: returns the recipe format, draws nothing."
                    },
                    "kind": {
                        "type": "string",
                        "enum": ["texture", "transition"],
                        "description": "Default texture."
                    },
                    "path": {
                        "type": "string",
                        "description": "Where to write the PNG."
                    },
                    "from": {
                        "type": "string",
                        "description": "What to draw: a preset, or a PNG this tool drew, which keeps its size, seed and colours. Default: path's name. Transition: the first material or the solid."
                    },
                    "changes": {
                        "type": "array",
                        "description": format!(
                            "Up to {MAX_CHANGES} edits to the recipe. at is a path in it (layers.0.colors; layers.+ appends); value null removes."
                        ),
                        "items": {
                            "type": "object",
                            "properties": {
                                "at": { "type": "string" },
                                "value": {
                                    "type": ["string", "number", "boolean", "array", "object", "null"]
                                }
                            },
                            "required": ["at", "value"]
                        }
                    },
                    "recipe": {
                        "type": "object",
                        "description": "Instead of from: how code draws it. See guide."
                    },
                    "size": {
                        "type": "number",
                        "description": "Edge in px. pixel: a multiple of 4, 8 to 256, default 32; use the project's. smooth: 128, 256, 512 (default), 1024."
                    },
                    "style": {
                        "type": "string",
                        "enum": ["pixel", "smooth"],
                        "description": "pixel (default) for 2D games, smooth for 3D."
                    },
                    "maps": {
                        "type": "array",
                        "items": { "enum": Map::ALL.map(Map::name) },
                        "description": "smooth: also written, as <name>_normal.png. The result says how to load them."
                    },
                    "variants": {
                        "type": "number",
                        "description": format!(
                            "Tiles to write, 1–{MAX_VARIANTS}, 2 with maps: its details moved. The second is <name>_1.png."
                        )
                    },
                    "sprites": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": format!(
                            "pixel: up to {MAX_SPRITES} sprites that will stand on it, to check they show."
                        )
                    },
                    "palette_from": {
                        "type": "string",
                        "description": "pixel: another texture whose colours to draw in. Never a sprite's: it would hide."
                    },
                    "view": {
                        "type": "string",
                        "enum": ["top", "side"],
                        "description": "Transition: top for two grounds meeting, side for platform ground against air."
                    },
                    "recipe_b": {
                        "type": ["string", "object"],
                        "description": "Transition, top: the second material: a drawn PNG, a preset or a recipe."
                    },
                    "cap": {
                        "type": ["string", "object"],
                        "description": "Transition, side: a material along upward faces (grass on dirt), as recipe_b."
                    },
                    "edge": {
                        "type": "object",
                        "description": "Transition: { wobble?: 0–0.25, how far the border wanders; rim?: \"#rrggbb\", a line along it; cap_height?: 1–8, side }."
                    },
                    "seed_from": {
                        "type": "string",
                        "description": "Transition: the file recipe was drawn into, to match it."
                    },
                    "seed_from_b": {
                        "type": "string",
                        "description": "The same for recipe_b."
                    },
                    "overwrite": {
                        "type": "boolean",
                        "description": "Replace an existing file."
                    }
                },
                "required": ["path"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: DRAW_TEXTURE_TOOL.into(),
            family: TEXTURE_TOOL_FAMILY.into(),
            deferred_on_lean: false,
            covering_skill: None,
            parallel_safe: false,
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        if wants_guide(&args) {
            return ToolOutput::ok(guide());
        }
        let call = match parse_call(&args, ctx).await {
            Ok(call) => call,
            Err(e) => return refuse(e),
        };
        if is_transition(&args) {
            transition::draw(&args, &call, ctx).await
        } else {
            draw_texture(&args, &call, ctx).await
        }
    }
}

fn png_data_url(bytes: &[u8]) -> String {
    use base64::Engine;
    format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    )
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::events::EventBus;
    use crate::secrets::SecretRedactor;
    use crate::tools::{HeadlessInteractionDelegate, NoopScreenCaptureService};
    use std::path::Path;
    use std::sync::Arc;
    use tokio_util::sync::CancellationToken;

    pub(super) fn ctx_for(dir: &Path) -> ToolExecContext {
        ToolExecContext {
            descriptor: None,
            user_images: Vec::new(),
            user_audio: Vec::new(),
            session_id: "draw-texture-test".into(),
            turn_id: "t1".into(),
            profile: crate::tools::ToolModeProfile::Job,
            pty_session: None,
            deep_research: false,
            read_only: false,
            workdir: Some(dir.to_path_buf()),
            interaction: Arc::new(HeadlessInteractionDelegate),
            external: None,
            screen: Arc::new(NoopScreenCaptureService),
            db: None,
            user_db: None,
            user_paths: None,
            bus: EventBus::default(),
            redactor: SecretRedactor::new(),
            cancel: CancellationToken::new(),
        }
    }

    fn recipe() -> Value {
        json!({
            "base": { "ramp": ["#2a2a2d", "#34343a", "#3e3e44"], "cells": 4 },
            "layers": [{ "type": "speckle", "color": "#4c4c52", "amount": 0.05 }]
        })
    }

    #[test]
    fn a_relative_path_joins_the_folder_as_the_window_joins_it() {
        let dir = Path::new("/work/proj/");
        assert_eq!(named_path("a/b.png", Some(dir)), "/work/proj/a/b.png");
        assert_eq!(named_path("./b.png", Some(dir)), "/work/proj/b.png");
        assert_eq!(named_path("/abs/b.png", Some(dir)), "/abs/b.png");
        assert_eq!(named_path("C:\\x\\b.png", Some(dir)), "C:\\x\\b.png");
        assert_eq!(named_path("b.png", None), "b.png");
    }

    #[test]
    fn variants_are_counted_as_the_window_counts_them() {
        assert_eq!(files_of(&json!({ "path": "t/a.png" })), vec!["t/a.png"]);
        assert_eq!(
            files_of(&json!({ "path": "t/a.png", "variants": 0 })),
            vec!["t/a.png"]
        );
        assert_eq!(
            files_of(&json!({ "path": "t/a.png", "variants": 2.4 })),
            vec!["t/a.png", "t/a_1.png"]
        );
        assert_eq!(
            files_of(&json!({ "path": "t/a.png", "variants": 99 })).len(),
            8
        );
        assert_eq!(
            files_of(&json!({ "path": "t/a.png", "variants": "3" })).len(),
            1
        );
    }

    #[tokio::test]
    async fn it_draws_every_variant_and_shows_the_first_tiled() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("knight/textures")).unwrap();
        let ctx = ctx_for(dir.path());
        let out = DrawTextureTool
            .execute(
                json!({
                    "path": "knight/textures/stone.png",
                    "recipe": recipe(),
                    "size": 16,
                    "variants": 2
                }),
                &ctx,
            )
            .await;
        assert!(!out.is_error, "{}", out.content);
        let first = dir.path().join("knight/textures/stone.png");
        let second = dir.path().join("knight/textures/stone_1.png");
        assert!(std::fs::read(&first).unwrap().starts_with(b"\x89PNG"));
        assert!(second.exists());
        assert!(out.content.contains("(16×16)."));
        assert!(out.content.contains(IMAGE_ATTACHED_NOTE));
        assert_eq!(out.model_images.len(), 1);
        assert!(out.model_images[0]
            .data_url
            .starts_with("data:image/png;base64,"));

        // The same call again is refused until it says overwrite.
        let again = json!({
            "path": "knight/textures/stone.png",
            "recipe": recipe()
        });
        let refused = DrawTextureTool.execute(again.clone(), &ctx).await;
        assert!(refused.is_error);
        assert!(
            refused.content.contains("already exists"),
            "{}",
            refused.content
        );
        let mut forced = again;
        forced["overwrite"] = json!(true);
        assert!(!DrawTextureTool.execute(forced, &ctx).await.is_error);
    }

    #[tokio::test]
    async fn what_it_cannot_draw_it_says_why() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = ctx_for(dir.path());
        let call = |args: Value| {
            let ctx = &ctx;
            async move { DrawTextureTool.execute(args, ctx).await.content }
        };
        let base = json!({ "path": "moss.png", "recipe": recipe() });

        let mut jpg = base.clone();
        jpg["path"] = json!("moss.jpg");
        assert!(call(jpg).await.contains("writes a PNG"));

        let mut no_recipe = base.clone();
        no_recipe["recipe"] = json!("speckle");
        assert!(call(no_recipe).await.contains("no preset \"speckle\""));

        let mut bad = base.clone();
        bad["recipe"] = json!({ "base": { "ramp": [] }, "layers": [{ "type": "lava" }] });
        assert!(call(bad).await.contains("The recipe was refused"));

        let mut odd = base.clone();
        odd["size"] = json!(30);
        assert!(call(odd).await.contains("Could not draw it"));

        let mut outside = base.clone();
        outside["path"] = json!("../moss.png");
        assert!(call(outside).await.contains("Could not write"));

        let mut no_path = base;
        no_path["path"] = json!(" ");
        assert!(call(no_path).await.contains("needs \"path\""));
    }

    #[test]
    fn a_wsl_session_is_seeded_from_its_linux_path() {
        let share = Path::new(r"\\wsl.localhost\Ubuntu\home\tim\game");
        let want = "/home/tim/game/tiles/grass.png";
        assert_eq!(named_path("tiles/grass.png", Some(share)), want);
        assert_eq!(named_path(want, Some(share)), want);
        assert_eq!(
            named_path(
                r"\\wsl.localhost\Ubuntu\home\tim\game\tiles\grass.png",
                Some(share)
            ),
            want
        );
    }

    /// A 32 px picture of one colour, as a sprite or a palette's source.
    fn flat_png(rgb: [u8; 3]) -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(32, 32, image::Rgba([rgb[0], rgb[1], rgb[2], 255]));
        crate::image_ops::png::encode_rgba(&img, "test").unwrap()
    }

    fn pixels(path: &Path) -> image::RgbaImage {
        image::open(path).unwrap().to_rgba8()
    }

    #[tokio::test]
    async fn it_draws_in_the_colours_of_palette_from() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("red.png"), flat_png([200, 10, 10])).unwrap();
        let mut args = json!({ "path": "a.png", "recipe": recipe() });
        args["palette_from"] = json!("red.png");
        let out = DrawTextureTool
            .execute(args.clone(), &ctx_for(dir.path()))
            .await;
        assert!(!out.is_error, "{}", out.content);
        let img = pixels(&dir.path().join("a.png"));
        assert!(img.pixels().all(|p| p.0[0] > 150 && p.0[1] < 60));

        args["path"] = json!("b.png");
        args["palette_from"] = json!("none.png");
        let out = DrawTextureTool.execute(args, &ctx_for(dir.path())).await;
        assert!(out.content.contains("Could not read palette_from none.png"));
        assert!(!dir.path().join("b.png").exists());
    }

    #[tokio::test]
    async fn it_says_whether_the_sprites_show_up_on_it() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("light.png"), flat_png([240, 240, 240])).unwrap();
        std::fs::write(dir.path().join("dark.png"), flat_png([0x34, 0x34, 0x3a])).unwrap();
        let ctx = ctx_for(dir.path());
        let call = |path: &str, sprites: Value| {
            let args = json!({
                "path": path, "recipe": recipe(), "sprites": sprites
            });
            let ctx = &ctx;
            async move { DrawTextureTool.execute(args, ctx).await }
        };
        let seen = call("a.png", json!(["light.png"])).await;
        assert!(seen.content.contains("with the sprites on the diagonal"));
        assert!(seen.content.contains("The sprites show up on it"));
        let lost = call("b.png", json!(["dark.png", "light.png"])).await;
        assert!(lost.content.contains("hard to see on it: dark.png"));
        // A sprite it can't read stops it before it writes.
        let missing = call("c.png", json!(["none.png"])).await;
        assert!(missing.is_error);
        assert!(missing
            .content
            .contains("Could not read the sprite none.png"));
        assert!(!dir.path().join("c.png").exists());
        assert!(call("c.png", json!([3]))
            .await
            .content
            .contains("file paths"));
    }

    #[tokio::test]
    async fn a_transition_sets_plain_tiles_are_its_textures_own() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = ctx_for(dir.path());
        let dirt = json!({ "base": { "ramp": ["#403020", "#504030"] }, "layers": [] });
        for (path, recipe) in [("t/stone.png", recipe()), ("t/dirt.png", dirt.clone())] {
            let args = json!({ "path": path, "recipe": recipe });
            assert!(!DrawTextureTool.execute(args, &ctx).await.is_error);
        }
        let mut args = json!({
            "kind": "transition", "path": "t/set.png",
            "view": "top", "recipe": recipe(), "recipe_b": dirt,
            "seed_from": "t/stone.png", "seed_from_b": "t/dirt.png"
        });
        let out = DrawTextureTool.execute(args.clone(), &ctx).await;
        assert!(!out.is_error, "{}", out.content);
        assert!(out.content.contains("In the JSON, \"a\" is the first"));
        assert_eq!(out.model_images.len(), 1);

        let sheet = pixels(&dir.path().join("t/set.png"));
        assert_eq!(sheet.dimensions(), (128, 128));
        let tile = |i: u32| {
            image::imageops::crop_imm(&sheet, (i % 4) * 32, (i / 4) * 32, 32, 32).to_image()
        };
        assert_eq!(tile(15), pixels(&dir.path().join("t/stone.png")));
        assert_eq!(tile(0), pixels(&dir.path().join("t/dirt.png")));
        let map = std::fs::read_to_string(dir.path().join("t/set.json")).unwrap();
        assert!(map.ends_with("}\n") && map.contains("\n\t\"tiles\""));
        let map: Value = serde_json::from_str(&map).unwrap();
        assert_eq!((&map["a"], &map["b"]), (&json!("a"), &json!("b")));

        // An existing map stops it, as an existing sheet does.
        std::fs::remove_file(dir.path().join("t/set.png")).unwrap();
        let again = DrawTextureTool.execute(args.clone(), &ctx).await;
        assert!(again.content.contains("t/set.json already exists"));
        assert!(!dir.path().join("t/set.png").exists());

        args["overwrite"] = json!(true);
        args["recipe_b"] = json!({ "base": { "ramp": [] }, "layers": [] });
        let bad = DrawTextureTool.execute(args, &ctx).await;
        assert!(bad.content.contains("recipe_b was refused: base.ramp"));
    }

    async fn drew(args: Value, ctx: &ToolExecContext) -> String {
        let out = DrawTextureTool.execute(args, ctx).await;
        assert!(!out.is_error, "{}", out.content);
        out.content
    }

    async fn refused(args: Value, ctx: &ToolExecContext) -> String {
        let out = DrawTextureTool.execute(args, ctx).await;
        assert!(out.is_error, "{}", out.content);
        out.content
    }

    #[tokio::test]
    async fn a_change_to_a_drawn_texture_moves_only_what_it_changed() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = ctx_for(dir.path());
        let first = json!({
            "path": "a.png", "from": "Mossy_Cobbles", "size": 64, "variants": 2
        });
        let said = drew(first, &ctx).await;
        assert!(said.contains("Its recipe: {\"base\""), "{said}");
        assert!(said.contains("pass from: \"a.png\""), "{said}");

        let moss = json!([{ "at": "layers.1.color", "value": "#ff00ff" }, { "at": "layers.1.relief", "value": null }]);
        let flat = json!([{ "at": "layers.1.relief", "value": null }]);
        for (path, changes) in [("flat.png", flat), ("pink.png", moss)] {
            // From the variant, whose recipe and seed are the texture's.
            drew(
                json!({ "path": path, "from": "a_1.png", "changes": changes }),
                &ctx,
            )
            .await;
        }
        let (flat, pink) = (
            pixels(&dir.path().join("flat.png")),
            pixels(&dir.path().join("pink.png")),
        );
        assert_eq!(flat.dimensions(), (64, 64));
        let mut moved = 0;
        for (was, now) in flat.pixels().zip(pink.pixels()) {
            if was != now {
                assert_eq!(
                    (was.0, now.0),
                    ([0x55, 0x70, 0x3a, 255], [255, 0, 255, 255])
                );
                moved += 1;
            }
        }
        assert!(moved > 0);

        // The same call gives the same bytes, chunk and all.
        let read = || std::fs::read(dir.path().join("pink.png")).unwrap();
        let before = read();
        drew(
            json!({ "path": "pink.png", "from": "pink.png", "overwrite": true }),
            &ctx,
        )
        .await;
        assert_eq!(read(), before);
    }

    #[tokio::test]
    async fn it_says_where_a_spot_repeats_and_nothing_of_an_even_tile() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = ctx_for(dir.path());
        let broad = json!({ "path": "broad.png", "recipe": { "base": {
            "ramp": ["#303030", "#707070", "#b0b0b0"], "cells": 2, "octaves": 1, "dither": false
        } } });
        let said = drew(broad, &ctx).await;
        assert!(said.contains("Measured: A "), "{said}");
        assert!(said.contains("base.even"), "{said}");
        // Once: not again of a change to it.
        let changes = json!([{ "at": "base.octaves", "value": 2 }]);
        let again = json!({ "path": "broad.png", "from": "broad.png", "changes": changes,
            "overwrite": true });
        let said = drew(again, &ctx).await;
        assert!(
            !said.contains("Measured") && said.contains("It is done once"),
            "{said}"
        );
        let said = drew(json!({ "path": "grass.png", "from": "grass" }), &ctx).await;
        assert!(!said.contains("Measured"), "{said}");
    }

    #[tokio::test]
    async fn a_set_drawn_from_files_has_their_tiles_and_their_colours() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = ctx_for(dir.path());
        drew(
            json!({ "path": "sand.png", "from": "sand", "size": 16 }),
            &ctx,
        )
        .await;
        // Grass in the sand's colours, drawn from another file and seeded as it.
        drew(
            json!({ "path": "first.png", "from": "grass", "size": 16 }),
            &ctx,
        )
        .await;
        drew(
            json!({ "path": "dry.png", "from": "first.png", "palette_from": "sand.png" }),
            &ctx,
        )
        .await;
        drew(
            json!({ "path": "dirt.png", "from": "dirt", "size": 16 }),
            &ctx,
        )
        .await;
        drew(
            json!({
                "kind": "transition", "view": "top", "path": "set.png",
                "from": "dry.png", "recipe_b": "dirt.png"
            }),
            &ctx,
        )
        .await;
        let sheet = pixels(&dir.path().join("set.png"));
        assert_eq!(sheet.dimensions(), (64, 64));
        let tile = |x, y| image::imageops::crop_imm(&sheet, x, y, 16, 16).to_image();
        assert_eq!(tile(48, 48), pixels(&dir.path().join("dry.png")));
        assert_eq!(tile(0, 0), pixels(&dir.path().join("dirt.png")));
    }

    #[tokio::test]
    async fn the_guide_draws_nothing_and_a_refusal_points_at_it() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = ctx_for(dir.path());
        let guide = drew(json!({ "guide": true, "path": "a.png" }), &ctx).await;
        assert!(guide.starts_with("A recipe is JSON") && guide.contains("layers.+"));
        assert!(files_of(&json!({ "guide": true, "path": "a.png" })).is_empty());

        let call = |extra: Value| {
            let mut args = json!({ "path": "a.png" });
            args.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            args
        };
        let none = refused(call(json!({})), &ctx).await;
        assert!(none.contains("\"from\"") && none.contains("guide: true"));
        let both = refused(call(json!({ "from": "sand", "recipe": recipe() })), &ctx).await;
        assert!(both.contains("not both"));
        let lava = refused(call(json!({ "from": "lava" })), &ctx).await;
        assert!(lava.contains("no preset \"lava\"") && lava.contains("oak planks"));
        let bad = json!([{ "at": "layers.0.amount", "value": 3 }]);
        let bad = refused(call(json!({ "from": "sand", "changes": bad })), &ctx).await;
        assert!(bad.contains("layers[0].amount: 3 is outside") && bad.contains("\"amount\":0.05"));

        let odd = refused(call(json!({ "recipe": { "base": {} } })), &ctx).await;
        assert!(odd.ends_with(FORMAT_HINT), "{odd}");

        let plain = image::RgbaImage::from_pixel(8, 8, image::Rgba([1, 2, 3, 255]));
        plain.save(dir.path().join("photo.png")).unwrap();
        let photo = refused(call(json!({ "from": "photo.png" })), &ctx).await;
        assert!(photo.contains("photo.png has no recipe in it"), "{photo}");
        assert!(!dir.path().join("a.png").exists());
    }

    #[test]
    fn the_schema_stays_short_and_names_every_preset() {
        let def = DrawTextureTool.definition();
        let length = serde_json::to_string(&def).unwrap().chars().count();
        assert!(length < 3_500, "{length} characters");
        for name in preset_names() {
            assert!(def.function.description.contains(name), "{name}");
        }
    }

    #[tokio::test]
    async fn a_new_file_named_after_a_preset_is_that_preset() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = ctx_for(dir.path());
        drew(json!({ "path": "t/rusty_metal.png" }), &ctx).await;
        let bytes = std::fs::read(dir.path().join("t/rusty_metal.png")).unwrap();
        let drawn = crate::image_ops::texture::drawn::drawn_of(&bytes).unwrap();
        assert_eq!(
            drawn.recipe,
            crate::image_ops::texture::presets::preset("rusty metal").unwrap()
        );
        // Changes, or writing over a file, may mean the file already there.
        for args in [
            json!({ "path": "t/rusty_metal.png", "overwrite": true }),
            json!({ "path": "grass.png", "changes": [{ "at": "layers", "value": [] }] }),
            json!({ "path": "floor.png" }),
        ] {
            let said = refused(args, &ctx).await;
            assert!(
                said.contains("Pass \"from\"") && said.contains("grass"),
                "{said}"
            );
        }
    }

    #[tokio::test]
    async fn a_second_material_makes_it_a_set() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = ctx_for(dir.path());
        let set =
            json!({ "path": "edges.png", "from": "grass", "recipe_b": "dirt", "view": "top" });
        assert_eq!(files_of(&set), ["edges.png", "edges.json"]);
        drew(set.clone(), &ctx).await;
        assert!(dir.path().join("edges.json").exists());
        let mut plain = set;
        plain["kind"] = json!("texture");
        plain["path"] = json!("other.png");
        let said = refused(plain, &ctx).await;
        assert!(said.contains("kind: \"transition\""), "{said}");
    }

    #[test]
    fn a_call_names_every_file_it_writes() {
        assert_eq!(
            files_of(&json!({ "path": "t/a.png", "variants": 3 })),
            ["t/a.png", "t/a_1.png", "t/a_2.png"]
        );
        assert_eq!(
            files_of(&json!({ "kind": "transition", "path": "t/a.png", "variants": 3 })),
            ["t/a.png", "t/a.json"]
        );
        assert!(files_of(&json!({})).is_empty());
    }

    #[test]
    fn code_and_the_shell_get_it_and_a_job_only_by_name() {
        use crate::tools::{ToolModeProfile, ToolPolicy};
        let registry = crate::tools::native::default_tool_registry();
        let offered = |profile, allowlist: Option<&[&str]>| {
            let policy = ToolPolicy {
                profile,
                allowlist: allowlist.map(|a| a.iter().map(|s| s.to_string()).collect()),
                ..ToolPolicy::default()
            };
            registry
                .offered_definitions(&policy)
                .iter()
                .any(|def| def.function.name == DRAW_TEXTURE_TOOL)
        };
        assert!(offered(ToolModeProfile::Job, Some(&[DRAW_TEXTURE_TOOL])));
        assert!(!offered(ToolModeProfile::Job, Some(&["fs_read_text"])));
        for (profile, want) in [
            (ToolModeProfile::Code, true),
            (ToolModeProfile::Shell, true),
            (ToolModeProfile::Job, false),
            (ToolModeProfile::Chat, false),
            (ToolModeProfile::Guest, false),
        ] {
            assert_eq!(offered(profile, None), want, "{profile:?}");
            let runs = registry.is_callable_in_profile(DRAW_TEXTURE_TOOL, profile);
            assert_eq!(runs, want || profile == ToolModeProfile::Job, "{profile:?}");
        }
    }
}
