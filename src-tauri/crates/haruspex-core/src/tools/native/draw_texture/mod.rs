//! `draw_texture`: tiling textures drawn by code from a recipe, and the
//! transition sets between them. It needs no image backend and no window.
//!
//! The one texture tool: the Code tab has it while its Textures helper is on,
//! the Shell with Full access, and a job when its tool list names it (the 3D
//! models job's Allow textures box). See [`TEXTURE_TOOL_FAMILY`].

mod ground_note;
mod io;
mod transition;

use async_trait::async_trait;
use serde_json::{json, Value};

use crate::image_ops::ops::{
    image_contact_sheet, image_extract_palette, texture_ground_contrast, texture_ground_preview,
    texture_render, texture_validate,
};
use crate::image_ops::texture::guide::recipe_guide;
use crate::image_ops::texture::transition_map::transition_files;
use crate::image_ops::texture::{seed_of, variant_paths, TextureRecipe, MAX_VARIANTS};
use crate::tools::delegates::{ToolOutput, IMAGE_ATTACHED_NOTE};
use crate::tools::registry::{
    NativeTool, ToolDefinition, ToolExecContext, ToolMeta, TEXTURE_TOOL_FAMILY,
};
use ground_note::{ground_note, sprites_arg, MAX_SPRITES};
use io::{named_path, read, writable, write};

pub const DRAW_TEXTURE_TOOL: &str = "draw_texture";

/// Its line in the Code system prompt, while the session is offered it.
pub const DRAW_TEXTURE_PROMPT: &str = "- draw_texture — draw a tiling texture (ground, wall, \
     floor) or the edge tiles between two, by code.";

/// A texture's edge when none is asked for: the tile its recipe is written for.
const TEXTURE_SIZE: u32 = 32;

/// How wide a tiled preview aims to be, in pixels.
const PREVIEW_EDGE: u32 = 480;

/// How many colours `palette_from` takes from its picture.
const PALETTE_COLOURS: u32 = 16;

pub struct DrawTextureTool;

/// What a call says whichever kind it draws.
struct Call {
    path: String,
    size: u32,
    overwrite: bool,
    /// Packed `0xRRGGBBAA`; empty keeps the recipe's own colours.
    palette: Vec<u32>,
}

fn is_transition(args: &Value) -> bool {
    args.get("kind").and_then(Value::as_str) == Some("transition")
}

/// The path, then one per extra variant.
fn texture_files(path: &str, variants: Option<&Value>) -> Vec<String> {
    let n = variants
        .and_then(Value::as_f64)
        .filter(|n| *n >= 1.0)
        .map(|n| (n.round() as u32).min(MAX_VARIANTS))
        .unwrap_or(1);
    variant_paths(path, n)
}

/// The files a call writes, as it names them: what a Code turn's write guard
/// saves before it runs. None for a call with no path.
pub fn files_of(args: &Value) -> Vec<String> {
    let Some(path) = text(args, "path") else {
        return Vec::new();
    };
    if is_transition(args) {
        let (sheet, map) = transition_files(&path);
        return vec![sheet, map];
    }
    texture_files(&path, args.get("variants"))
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

fn object(args: &Value, key: &str) -> Option<Value> {
    args.get(key).filter(|v| v.is_object()).cloned()
}

/// What every call needs, or what is wrong with it.
async fn parse_call(args: &Value, ctx: &ToolExecContext) -> Result<Call, String> {
    let kind = args.get("kind").filter(|k| !k.is_null());
    if kind.is_some_and(|k| !matches!(k.as_str(), Some("texture" | "transition"))) {
        return Err("kind must be texture or transition.".into());
    }
    let (Some(_), Some(path)) = (text(args, "prompt"), text(args, "path")) else {
        return Err(format!(
            "{DRAW_TEXTURE_TOOL} needs \"prompt\" and \"path\"."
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
    Ok(Call {
        path,
        size: args
            .get("size")
            .and_then(Value::as_f64)
            .filter(|n| *n > 0.0)
            .map(|n| n.round().min(f64::from(u32::MAX)) as u32)
            .unwrap_or(TEXTURE_SIZE),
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
    let Some(recipe) = object(args, "recipe") else {
        return refuse(
            "A texture is drawn from a recipe: pass \"recipe\" as described in its parameter.",
        );
    };
    let sprites = match sprites_arg(args.get("sprites")) {
        Ok(sprites) => sprites,
        Err(e) => return refuse(e),
    };
    if let Err(e) = texture_validate(recipe.clone()) {
        return refuse(format!("The recipe was refused: {e}"));
    }
    let workdir = ctx.workdir.as_deref();
    let paths = texture_files(&call.path, args.get("variants"));
    let files: Result<Vec<_>, String> = paths
        .iter()
        .map(|p| writable(p, workdir, call.overwrite))
        .collect();
    let files = match files {
        Ok(files) => files,
        Err(e) => return refuse(e),
    };

    // Seeded from the path, so a revised recipe moves only what it changed.
    let target = named_path(&call.path, workdir);
    let size = call.size;
    let drawn = serde_json::from_value::<TextureRecipe>(recipe)
        .map_err(|e| e.to_string())
        .and_then(|recipe| {
            let count = paths.len() as u32;
            texture_render(recipe, size, seed_of(&target), count, call.palette.clone())
        });
    let tiles = match drawn {
        Ok(tiles) => tiles,
        Err(e) => return refuse(format!("Could not draw it: {e}")),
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
    let mut note = format!(
        "Wrote {} ({size}×{size}, drawn from the recipe). {IMAGE_ATTACHED_NOTE} The image shows \
         the first laid 3×3, as a map lays it{on_it}. If a line or a spot sits in the same place \
         in every copy, take it out of the recipe and draw again with overwrite: true.",
        wrote.join(", ")
    );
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
            "Draw a tiling texture PNG by code from a recipe, in about a second: ground, floors, \
             walls, and textures for kit.texture() in a 3D build module. Or a transition set, the \
             16 edge tiles where two of your textures meet. A texture is a surface that fills the \
             tile: it cannot draw an object.",
            json!({
                "type": "object",
                "properties": {
                    "kind": {
                        "type": "string",
                        "enum": ["texture", "transition"],
                        "description": "What to draw, texture by default."
                    },
                    "prompt": {
                        "type": "string",
                        "description": "The subject, in a short phrase: \"mossy cobblestones\"."
                    },
                    "path": {
                        "type": "string",
                        "description": "Where to write the PNG, relative to the current directory or absolute."
                    },
                    "recipe": {
                        "type": "object",
                        "description": format!(
                            "How code draws it (for a transition, the first material or the solid). {}",
                            recipe_guide().join("\n")
                        )
                    },
                    "size": {
                        "type": "number",
                        "description": "Edge in px: a multiple of 4 from 8 to 256, 32 by default. Use the size the project uses."
                    },
                    "variants": {
                        "type": "number",
                        "description": format!(
                            "Texture only: tiles to write, 1–{MAX_VARIANTS}, default 1. The same material with its details moved, to mix on a map; the second is <name>_1.png."
                        )
                    },
                    "sprites": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": format!(
                            "Texture only: up to {MAX_SPRITES} sprite files that will stand on it. The result says whether they would be hard to see on it, and the preview shows them on the tile."
                        )
                    },
                    "palette_from": {
                        "type": "string",
                        "description": "Another texture whose colours to draw in. Never a sprite: ground in the sprites' colours hides them."
                    },
                    "view": {
                        "type": "string",
                        "enum": ["top", "side"],
                        "description": "Transition only: top for two ground textures meeting, side for platform ground against air."
                    },
                    "recipe_b": {
                        "type": "object",
                        "description": "Transition, top only: the second material's recipe, as you wrote it for its texture."
                    },
                    "cap": {
                        "type": "object",
                        "description": "Transition, side only: a recipe drawn along upward faces (grass on dirt). Optional."
                    },
                    "edge": {
                        "type": "object",
                        "description": "Transition only: { wobble?: 0–0.25, how far the border wanders; rim?: \"#rrggbb\", a line along it; cap_height?: 1–8, side only }."
                    },
                    "seed_from": {
                        "type": "string",
                        "description": "Transition only: the texture file you drew recipe into, so the set's plain tiles match it exactly."
                    },
                    "seed_from_b": {
                        "type": "string",
                        "description": "Transition, top only: the texture file you drew recipe_b into."
                    },
                    "overwrite": {
                        "type": "boolean",
                        "description": "Replace an existing file. Default false."
                    }
                },
                "required": ["prompt", "path", "recipe"]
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
mod tests {
    use super::*;
    use crate::events::EventBus;
    use crate::secrets::SecretRedactor;
    use crate::tools::{HeadlessInteractionDelegate, NoopScreenCaptureService};
    use std::path::Path;
    use std::sync::Arc;
    use tokio_util::sync::CancellationToken;

    fn ctx_for(dir: &Path) -> ToolExecContext {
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
        assert_eq!(texture_files("t/a.png", None), vec!["t/a.png"]);
        assert_eq!(texture_files("t/a.png", Some(&json!(0))), vec!["t/a.png"]);
        assert_eq!(
            texture_files("t/a.png", Some(&json!(2.4))),
            vec!["t/a.png", "t/a_1.png"]
        );
        assert_eq!(texture_files("t/a.png", Some(&json!(99))).len(), 8);
        assert_eq!(texture_files("t/a.png", Some(&json!("3"))).len(), 1);
    }

    #[tokio::test]
    async fn it_draws_every_variant_and_shows_the_first_tiled() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("knight/textures")).unwrap();
        let ctx = ctx_for(dir.path());
        let out = DrawTextureTool
            .execute(
                json!({
                    "prompt": "grey stone",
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
        assert!(out.content.contains("(16×16, drawn from the recipe)"));
        assert!(out.content.contains(IMAGE_ATTACHED_NOTE));
        assert_eq!(out.model_images.len(), 1);
        assert!(out.model_images[0]
            .data_url
            .starts_with("data:image/png;base64,"));

        // The same call again is refused until it says overwrite.
        let again = json!({
            "prompt": "grey stone",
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
        let base = json!({ "prompt": "moss", "path": "moss.png", "recipe": recipe() });

        let mut jpg = base.clone();
        jpg["path"] = json!("moss.jpg");
        assert!(call(jpg).await.contains("writes a PNG"));

        let mut no_recipe = base.clone();
        no_recipe["recipe"] = json!("speckle");
        assert!(call(no_recipe).await.contains("drawn from a recipe"));

        let mut bad = base.clone();
        bad["recipe"] = json!({ "base": { "ramp": [] }, "layers": [{ "type": "lava" }] });
        assert!(call(bad).await.contains("The recipe was refused"));

        let mut odd = base.clone();
        odd["size"] = json!(30);
        assert!(call(odd).await.contains("Could not draw it"));

        let mut outside = base.clone();
        outside["path"] = json!("../moss.png");
        assert!(call(outside).await.contains("Could not write"));

        let mut no_prompt = base;
        no_prompt["prompt"] = json!(" ");
        assert!(call(no_prompt)
            .await
            .contains("needs \"prompt\" and \"path\""));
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
        let mut args = json!({ "prompt": "x", "path": "a.png", "recipe": recipe() });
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
                "prompt": "x", "path": path, "recipe": recipe(), "sprites": sprites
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
            let args = json!({ "prompt": "x", "path": path, "recipe": recipe });
            assert!(!DrawTextureTool.execute(args, &ctx).await.is_error);
        }
        let mut args = json!({
            "kind": "transition", "prompt": "stone meets dirt", "path": "t/set.png",
            "view": "top", "recipe": recipe(), "recipe_b": dirt,
            "seed_from": "t/stone.png", "seed_from_b": "t/dirt.png"
        });
        let out = DrawTextureTool.execute(args.clone(), &ctx).await;
        assert!(!out.is_error, "{}", out.content);
        assert!(out.content.contains("In the JSON, \"a\" is recipe"));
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
        assert!(files_of(&json!({ "prompt": "x" })).is_empty());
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
