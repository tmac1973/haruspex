//! `draw_texture`: `make_asset`'s texture branch as a tool of its own, for the
//! 3D models job's Allow textures box. It draws a tiling PNG by code from a
//! recipe and needs no image backend. Ports `src/lib/agent/tools/draw-texture.ts`
//! and the texture path of `make-asset.ts` (`drawTexture`).
//!
//! Its family is [`JOB_TOOL_FAMILY`]: no turn is offered it unless its tool
//! list names it, as the window keeps category `'job'` out of every default
//! toolset.
//!
//! Unlike the window's `make_asset`, it reads no `palette_from` and measures
//! no `sprites`: neither is in its schema.

use std::path::Path;

use async_trait::async_trait;
use serde_json::{json, Value};

use crate::image_ops::ops::{image_contact_sheet, texture_render, texture_validate};
use crate::image_ops::texture::guide::recipe_guide;
use crate::image_ops::texture::{seed_of, variant_paths, TextureRecipe, MAX_VARIANTS};
use crate::tools::delegates::{ToolOutput, IMAGE_ATTACHED_NOTE};
use crate::tools::native::fs::resolve_path;
use crate::tools::registry::{
    NativeTool, ToolDefinition, ToolExecContext, ToolMeta, JOB_TOOL_FAMILY,
};

pub const DRAW_TEXTURE_TOOL: &str = "draw_texture";

/// A texture's edge when none is asked for: the tile its recipe is written for.
const TEXTURE_SIZE: u32 = 32;

/// How wide a tiled preview aims to be, in pixels (`tiledPreview`).
const PREVIEW_EDGE: u32 = 480;

pub struct DrawTextureTool;

/// `resolveShellPath`: a relative path joined to the working folder as text,
/// an absolute one as it is. The seed is taken from this, as the window
/// takes it, so the same call draws the same tiles on either side.
fn shell_path(path: &str, cwd: Option<&Path>) -> String {
    let Some(cwd) = cwd else {
        return path.to_string();
    };
    let bytes = path.as_bytes();
    let drive = bytes.len() > 2
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'/' | b'\\');
    if path.is_empty() || path.starts_with('/') || path.starts_with("\\\\") || drive {
        return path.to_string();
    }
    let cwd = cwd.to_string_lossy();
    let base = cwd.trim_end_matches(['/', '\\']);
    let rel = path.strip_prefix("./").unwrap_or(path);
    format!("{base}/{rel}")
}

/// `textureFiles`: the path, then one per extra variant.
fn texture_files(path: &str, variants: Option<&Value>) -> Vec<String> {
    let n = variants
        .and_then(Value::as_f64)
        .filter(|n| *n >= 1.0)
        .map(|n| (n.round() as u32).min(MAX_VARIANTS))
        .unwrap_or(1);
    variant_paths(path, n)
}

fn refuse(message: impl AsRef<str>) -> ToolOutput {
    ToolOutput::err(format!("Error: {}", message.as_ref()))
}

/// Check `path` could be written (`writeAsset` with `dryRun`): the refusal,
/// or where it goes.
fn writable(
    path: &str,
    workdir: Option<&Path>,
    overwrite: bool,
) -> Result<std::path::PathBuf, String> {
    let resolved = resolve_path(path, workdir).map_err(|e| {
        let e = e.strip_prefix("Error: ").unwrap_or(&e).to_string();
        format!("Could not write {path}: {e}")
    })?;
    if !overwrite && resolved.exists() {
        return Err(format!(
            "{path} already exists. Choose another name, or pass overwrite: true."
        ));
    }
    Ok(resolved)
}

#[async_trait]
impl NativeTool for DrawTextureTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            DRAW_TEXTURE_TOOL,
            "Draw a tiling texture PNG by code from a recipe, for kit.texture() in a build \
             module. Put it in the model's textures/ folder.",
            json!({
                "type": "object",
                "properties": {
                    "prompt": {
                        "type": "string",
                        "description": "The subject, in a short phrase: \"mossy cobblestones\"."
                    },
                    "path": {
                        "type": "string",
                        "description": "Where to write the PNG, relative to the current directory or absolute. Its folder must exist."
                    },
                    "recipe": {
                        "type": "object",
                        "description": format!("How code draws it. {}", recipe_guide().join("\n"))
                    },
                    "size": {
                        "type": "number",
                        "description": "Edge in px: a multiple of 4 from 8 to 256, 32 by default."
                    },
                    "variants": {
                        "type": "number",
                        "description": format!(
                            "Tiles to write, 1–{MAX_VARIANTS}, default 1. The same material with its details moved; the second is <name>_1.png."
                        )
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
            family: JOB_TOOL_FAMILY.into(),
            deferred_on_lean: false,
            covering_skill: None,
            parallel_safe: false,
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        let text = |key: &str| {
            args.get(key)
                .and_then(Value::as_str)
                .map(|s| s.trim().to_string())
                .unwrap_or_default()
        };
        let path = text("path");
        if !path.is_empty() && !path.to_lowercase().ends_with(".png") {
            return refuse(format!(
                "{DRAW_TEXTURE_TOOL} writes a PNG: give path a .png name."
            ));
        }
        if text("prompt").is_empty() || path.is_empty() {
            return refuse(format!(
                "{DRAW_TEXTURE_TOOL} needs \"prompt\" and \"path\"."
            ));
        }
        let size = args
            .get("size")
            .and_then(Value::as_f64)
            .filter(|n| *n > 0.0)
            .map(|n| n.round().min(f64::from(u32::MAX)) as u32)
            .unwrap_or(TEXTURE_SIZE);
        let Some(recipe) = args.get("recipe").filter(|r| r.is_object()).cloned() else {
            return refuse(
                "A texture is drawn from a recipe: pass \"recipe\" as described in its parameter.",
            );
        };
        let overwrite = args.get("overwrite").and_then(Value::as_bool) == Some(true);
        let workdir = ctx.workdir.as_deref();
        let target = shell_path(&path, workdir);

        if let Err(e) = texture_validate(recipe.clone()) {
            return refuse(format!("The recipe was refused: {e}"));
        }
        let paths: Vec<String> = texture_files(&path, args.get("variants"))
            .iter()
            .map(|f| shell_path(f, workdir))
            .collect();
        let mut resolved = Vec::with_capacity(paths.len());
        for p in &paths {
            match writable(p, workdir, overwrite) {
                Ok(r) => resolved.push(r),
                Err(e) => return refuse(e),
            }
        }

        // Seeded from the path, so a revised recipe moves only what it changed.
        let drawn = serde_json::from_value::<TextureRecipe>(recipe)
            .map_err(|e| e.to_string())
            .and_then(|recipe| {
                texture_render(recipe, size, seed_of(&target), paths.len() as u32, vec![])
            });
        let tiles = match drawn {
            Ok(tiles) => tiles,
            Err(e) => return refuse(format!("Could not draw it: {e}")),
        };
        for ((p, file), bytes) in paths.iter().zip(&resolved).zip(&tiles) {
            let written = match file.parent() {
                Some(parent) => tokio::fs::create_dir_all(parent).await,
                None => Ok(()),
            };
            let scope = crate::tools::created_files::scope_for(ctx.profile, &ctx.session_id);
            let saved = crate::tools::created_files::track_write(
                ctx.db.as_deref(),
                scope.as_deref(),
                file,
                tokio::fs::write(file, bytes),
            );
            if let Err(e) = written.and(saved.await) {
                return refuse(format!("Could not write {p}: {e}"));
            }
        }

        // One tile laid 3×3, as a map lays it, scaled by a whole number.
        let scale = (PREVIEW_EDGE / 3 / size).max(1);
        let preview = match image_contact_sheet(vec![tiles[0].clone(); 9], size * scale) {
            Ok(png) => png,
            Err(e) => return refuse(format!("Could not draw it: {e}")),
        };
        let note = format!(
            "Wrote {} ({size}×{size}, drawn from the recipe). {IMAGE_ATTACHED_NOTE} The image \
             shows the first laid 3×3, as a map lays it. If a line or a spot sits in the same \
             place in every copy, take it out of the recipe and draw again with overwrite: true.",
            paths.join(", ")
        );
        ToolOutput::with_picture(note, target, png_data_url(&preview))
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
        assert_eq!(shell_path("a/b.png", Some(dir)), "/work/proj/a/b.png");
        assert_eq!(shell_path("./b.png", Some(dir)), "/work/proj/b.png");
        assert_eq!(shell_path("/abs/b.png", Some(dir)), "/abs/b.png");
        assert_eq!(shell_path("C:\\x\\b.png", Some(dir)), "C:\\x\\b.png");
        assert_eq!(shell_path("b.png", None), "b.png");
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
    fn it_is_offered_only_to_a_turn_that_names_it() {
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
        for profile in [
            ToolModeProfile::Job,
            ToolModeProfile::Code,
            ToolModeProfile::Chat,
            ToolModeProfile::Shell,
            ToolModeProfile::Guest,
        ] {
            assert!(!offered(profile, None), "{profile:?}");
        }
        // Named anyway, it runs only in a job's turn.
        assert!(registry.is_callable_in_profile(DRAW_TEXTURE_TOOL, ToolModeProfile::Job));
        assert!(registry.is_callable_in_profile(DRAW_TEXTURE_TOOL, ToolModeProfile::Code));
        assert!(!registry.is_callable_in_profile(DRAW_TEXTURE_TOOL, ToolModeProfile::Chat));
        assert!(!registry.is_callable_in_profile(DRAW_TEXTURE_TOOL, ToolModeProfile::Guest));
    }
}
