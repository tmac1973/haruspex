//! Making pictures, music, speech and video, and saving what was made.
//!
//! The eight generation tools run in the Desktop window, which holds the
//! backends (ComfyUI graphs, the bundled image engine, job polling, progress
//! cards). Core has no implementation of them, so they are registered as
//! schemas the window answers: offered while a window is attached, and
//! switched off with their backend (see `tools::settings_gates`). A turn with
//! no window, in the tray or on a server, is not offered them.
//!
//! `save_generated` copies something already made into the working folder,
//! which needs no window.

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{json, Value};

use crate::tools::delegates::ToolOutput;
use crate::tools::registry::{
    forward_to_external, NativeTool, ToolDefinition, ToolExecContext, ToolMeta, ToolRegistry,
};

/// The family every tool here belongs to.
const FAMILY: &str = "media";

fn media_tool(
    name: &str,
    description: &str,
    parameters: Value,
    deferred_on_lean: bool,
) -> (ToolDefinition, ToolMeta) {
    (
        ToolDefinition::function(name, description, parameters),
        ToolMeta {
            name: name.into(),
            family: FAMILY.into(),
            deferred_on_lean,
            covering_skill: None,
            parallel_safe: false,
        },
    )
}

/// The generation tools, as the window's schemas for them read.
fn generation_tools() -> Vec<(ToolDefinition, ToolMeta)> {
    vec![
        media_tool(
            "generate_image",
            "Generate a picture from a description using the image generation backend configured in Settings -> Image. Use when the user asks you to draw, paint, illustrate, or generate an image.",
            json!({
                "type": "object",
                "properties": {
                    "prompt": { "type": "string", "description": "What to draw: subject, setting, style." },
                    "shape": { "type": "string", "enum": ["square", "landscape", "portrait"], "description": "Aspect shape. Default square." },
                    "transparent": { "type": "boolean", "description": "Transparent background for isolated objects. Default false." },
                    "path": { "type": "string", "description": "Optional relative path in the working folder ending in .png." },
                    "overwrite": { "type": "boolean", "description": "Replace existing file. Default false." },
                    "background": { "type": "boolean", "description": "Run in background and deliver via notification." },
                    "model": { "type": "string", "description": "Optional configured image model name." }
                },
                "required": ["prompt"]
            }),
            false,
        ),
        media_tool(
            "edit_image",
            "Edit an existing image from this conversation or working folder using the configured image generation backend.",
            json!({
                "type": "object",
                "properties": {
                    "image": { "type": "string", "description": "Image source: 'attached', a haruspex-img:// URL, or a relative file path." },
                    "prompt": { "type": "string", "description": "Describe the edit to make." },
                    "path": { "type": "string", "description": "Optional relative path to save the edited .png." },
                    "overwrite": { "type": "boolean" },
                    "model": { "type": "string" }
                },
                "required": ["image", "prompt"]
            }),
            true,
        ),
        media_tool(
            "upscale_image",
            "Upscale an existing image from this conversation or working folder to higher resolution.",
            json!({
                "type": "object",
                "properties": {
                    "image": { "type": "string", "description": "Image source: 'attached', a haruspex-img:// URL, or a relative file path." },
                    "scale": { "type": "integer", "enum": [2, 4], "description": "Upscale factor (2 or 4)." },
                    "path": { "type": "string" },
                    "overwrite": { "type": "boolean" }
                },
                "required": ["image"]
            }),
            true,
        ),
        media_tool(
            "generate_music",
            "Make a song or instrumental from a description using the music generation backend in Settings -> Music generation.",
            json!({
                "type": "object",
                "properties": {
                    "caption": { "type": "string", "description": "Genre, mood, instruments, and tempo feel as comma-separated tags." },
                    "lyrics": { "type": "string", "description": "Optional song lyrics with [verse]/[chorus] tags. Omit for instrumental." },
                    "instrumental": { "type": "boolean", "description": "No vocals. Default true without lyrics." },
                    "duration_seconds": { "type": "number", "description": "Length in seconds (5 to 240)." },
                    "bpm": { "type": "integer" },
                    "key": { "type": "string" },
                    "language": { "type": "string" },
                    "format": { "type": "string", "enum": ["mp3", "wav"] },
                    "title": { "type": "string" },
                    "path": { "type": "string" },
                    "overwrite": { "type": "boolean" },
                    "style_reference": { "type": "string" }
                },
                "required": ["caption"]
            }),
            false,
        ),
        media_tool(
            "edit_music",
            "Edit, repaint, cover, or extract stems from an existing song using the configured music backend.",
            json!({
                "type": "object",
                "properties": {
                    "source": { "type": "string", "description": "Audio source: 'attached', a haruspex-audio:// URL, or a file path." },
                    "action": { "type": "string", "description": "Edit operation (e.g. cover, repaint, extract_instrument, add_instrument)." },
                    "caption": { "type": "string" },
                    "lyrics": { "type": "string" },
                    "title": { "type": "string" },
                    "path": { "type": "string" },
                    "overwrite": { "type": "boolean" }
                },
                "required": ["source", "action"]
            }),
            true,
        ),
        media_tool(
            "generate_speech",
            "Speak text aloud into an audio file using the configured local voice (Kokoro or llama.cpp speech server).",
            json!({
                "type": "object",
                "properties": {
                    "text": { "type": "string", "description": "Plain text to speak aloud." },
                    "lines": { "type": "array", "items": { "type": "object" }, "description": "Optional multi-line script with per-line voices." },
                    "voice": { "type": "string" },
                    "speed": { "type": "number" },
                    "seed": { "type": "integer" },
                    "title": { "type": "string" },
                    "path": { "type": "string" },
                    "overwrite": { "type": "boolean" }
                }
            }),
            false,
        ),
        media_tool(
            "generate_video",
            "Make a short video clip from a description (and optional start/end/reference images or speech audio) using Settings -> Video generation.",
            json!({
                "type": "object",
                "properties": {
                    "prompt": { "type": "string", "description": "What happens in the clip: subject, action, camera, and style." },
                    "negative_prompt": { "type": "string" },
                    "seconds": { "type": "number" },
                    "orientation": { "type": "string", "enum": ["landscape", "portrait"] },
                    "start_image": { "type": "string" },
                    "end_image": { "type": "string" },
                    "reference_images": { "type": "array", "items": { "type": "string" } },
                    "audio": { "type": "string" },
                    "sound": { "type": "boolean" },
                    "model": { "type": "string" },
                    "seed": { "type": "integer" },
                    "path": { "type": "string" },
                    "overwrite": { "type": "boolean" }
                },
                "required": ["prompt"]
            }),
            false,
        ),
        media_tool(
            "upscale_video",
            "Upscale an existing generated video clip to higher resolution.",
            json!({
                "type": "object",
                "properties": {
                    "video": { "type": "string", "description": "Video source: haruspex-video:// URL or relative file path." },
                    "path": { "type": "string" },
                    "overwrite": { "type": "boolean" }
                },
                "required": ["video"]
            }),
            true,
        ),
    ]
}

/// Register the generation tools as window-hosted schemas, and
/// `save_generated`, which reads the media caches under `data_dir`.
pub fn register_media_tools(registry: &mut ToolRegistry, data_dir: PathBuf) {
    for (definition, meta) in generation_tools() {
        registry.register_external_schema(definition, meta);
    }
    registry.register_native(Arc::new(SaveGeneratedTool { data_dir }));
}

/// `save_generated`: copy a generated picture, song, clip or voice line from
/// the app's cache into the working folder.
pub struct SaveGeneratedTool {
    data_dir: PathBuf,
}

impl SaveGeneratedTool {
    fn execute_save_generated(&self, args: &Value, ctx: &ToolExecContext) -> ToolOutput {
        let Some(url) = args.get("url").and_then(Value::as_str) else {
            return ToolOutput::err("save_generated requires 'url'");
        };
        let Some(rel_path) = args.get("path").and_then(Value::as_str) else {
            return ToolOutput::err("save_generated requires 'path'");
        };
        let Some(workdir) = ctx.workdir.as_deref() else {
            return ToolOutput::err("save_generated requires a working directory to be selected.");
        };
        let (subdir, hash) = if let Some(h) = url
            .strip_prefix("haruspex-img://localhost/")
            .or_else(|| url.strip_prefix("/api/v1/media/images/"))
            .or_else(|| url.strip_prefix("/api/v1/image/"))
        {
            ("images", h)
        } else if let Some(h) = url
            .strip_prefix("haruspex-audio://localhost/")
            .or_else(|| url.strip_prefix("haruspex-video://localhost/"))
            .or_else(|| url.strip_prefix("/api/v1/media/audio/"))
            .or_else(|| url.strip_prefix("/api/v1/media/video/"))
        {
            ("audio", h)
        } else {
            return ToolOutput::err(
                "url must be a haruspex-img://, haruspex-audio:// or haruspex-video:// URL from something made here.",
            );
        };
        let clean_hash = hash.split(['?', '#']).next().unwrap_or(hash);
        if clean_hash.is_empty()
            || clean_hash.contains('/')
            || clean_hash.contains('\\')
            || clean_hash.contains("..")
        {
            return ToolOutput::err("Invalid generated media hash");
        }
        let cache_dir = self.data_dir.join(subdir);
        let source = std::fs::read_dir(&cache_dir)
            .ok()
            .and_then(|rd| {
                rd.flatten()
                    .find(|e| e.file_name().to_string_lossy().starts_with(clean_hash))
            })
            .map(|e| e.path());
        let Some(src_path) = source else {
            return ToolOutput::err(format!("Cached generated asset '{clean_hash}' not found."));
        };

        // Resolve destination safely inside workdir.
        let canon_wd = match std::fs::canonicalize(workdir) {
            Ok(p) => p,
            Err(e) => return ToolOutput::err(format!("Invalid working directory: {e}")),
        };
        let dest = canon_wd.join(rel_path);
        if let Some(parent) = dest.parent() {
            if let Err(e) = std::fs::create_dir_all(parent) {
                return ToolOutput::err(format!("Failed creating parent directory: {e}"));
            }
            let canon_parent = match std::fs::canonicalize(parent) {
                Ok(p) => p,
                Err(e) => return ToolOutput::err(format!("Invalid destination path: {e}")),
            };
            if !canon_parent.starts_with(&canon_wd) {
                return ToolOutput::err("Destination path escapes the working directory.");
            }
        }
        match std::fs::copy(&src_path, &dest) {
            Ok(bytes) => ToolOutput::ok(format!("Saved {bytes} bytes to {}", dest.display())),
            Err(e) => ToolOutput::err(format!("Failed saving generated asset: {e}")),
        }
    }
}

#[async_trait]
impl NativeTool for SaveGeneratedTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "save_generated",
            "Save a previously generated image, audio, or video from this conversation into the working folder.",
            json!({
                "type": "object",
                "properties": {
                    "url": { "type": "string", "description": "The haruspex-img://, haruspex-audio://, or haruspex-video:// URL of something made here." },
                    "path": { "type": "string", "description": "Destination relative path in the working folder (.png, .mp3, .wav, .webm)." },
                    "overwrite": { "type": "boolean" }
                },
                "required": ["url", "path"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "save_generated".into(),
            family: FAMILY.into(),
            deferred_on_lean: true,
            covering_skill: None,
            parallel_safe: false,
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        // The window's own save asks before it replaces a file. Without a
        // window, the copy below refuses nothing but a path outside the folder.
        match ctx
            .external
            .as_ref()
            .filter(|ext| ext.supports("save_generated"))
        {
            Some(ext) => forward_to_external(ext.as_ref(), "save_generated", args, ctx).await,
            None => self.execute_save_generated(&args, ctx),
        }
    }
}
