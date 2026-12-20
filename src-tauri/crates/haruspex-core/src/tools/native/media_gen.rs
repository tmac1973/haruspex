//! Making pictures, music, sound effects, speech and video, and saving what
//! was made.
//!
//! `generate_sound` runs only in the host (`host_tools::media::sound`), with
//! a window or without. The other eight generation tools run in the Desktop window, which holds the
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

/// The Kokoro voices `generate_speech` may use: the ids of `TTS_VOICES` in
/// `src/lib/audio/voices.ts`, which a test here reads to keep the two the same.
pub const KOKORO_VOICES: &[&str] = &[
    "af_heart",
    "af_sky",
    "af_nicole",
    "af_bella",
    "af_nova",
    "af_sarah",
    "af_alloy",
    "af_river",
    "am_adam",
    "am_michael",
    "am_echo",
    "am_eric",
    "am_liam",
    "ef_dora",
    "em_alex",
];

/// The most characters one `generate_speech` call speaks: about 15 minutes,
/// under the audio cache's 50 MB a file.
pub const SPEECH_MAX_CHARS: usize = 12_000;

/// The most `lines` one `generate_speech` call speaks.
pub const SPEECH_MAX_LINES: usize = 40;

/// One generation tool's schema and metadata, by name: what the model is
/// shown whether the Desktop window or the host runs the call.
pub fn generation_tool(name: &str) -> Option<(ToolDefinition, ToolMeta)> {
    generation_tools()
        .into_iter()
        .find(|(_, meta)| meta.name == name)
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
                    "background": { "type": "boolean", "description": "Run it in the background: for a batch or anything slow. The answer says it started, and the picture arrives later as a notification. Default false." },
                    "model": { "type": "string", "description": "Optional configured image model name." }
                },
                "required": ["prompt"]
            }),
            false,
        ),
        media_tool(
            "edit_image",
            "Change a picture: a picture the user attached, one you drew earlier, or a file in the working folder. Describe the change (\"make it night\", \"remove the car\"), or combine pictures (\"put the cat from the second picture on the sofa\"). Uses the image generation in Settings → Image generation; takes 10 s to a few minutes. The original is kept.",
            json!({
                "type": "object",
                "properties": {
                    "image": { "type": "string", "description": "The picture: \"attached\" (or \"attached:2\" for the user's second), a haruspex-img:// URL from this conversation, or an image file in the working folder." },
                    "prompt": { "type": "string", "description": "The change, in one or two plain sentences. Say what stays the same if it matters." },
                    "also": { "type": "array", "items": { "type": "string" }, "description": "More pictures to combine with it, named the same way." },
                    "area": { "type": "object", "description": "Change only this rectangle of the picture, as fractions of its width and height from the top left: {\"x\":0.5,\"y\":0,\"width\":0.5,\"height\":1} is the right half. The rest stays exactly as it is.", "properties": { "x": { "type": "number" }, "y": { "type": "number" }, "width": { "type": "number" }, "height": { "type": "number" } } },
                    "extend": { "type": "object", "description": "Make the picture larger, painting the new part: how far to grow each side, as a fraction of its size. {\"left\":0.5,\"right\":0.5} makes it twice as wide. The picture is kept, blended into the new part at the join. With extend, look at the picture first, then make the prompt describe the whole picture as it shows it, its sky, light and colours too (\"a country road through green fields in golden evening haze\"), not a change: the new part is drawn from those words. Only some backends can.", "properties": { "left": { "type": "number" }, "right": { "type": "number" }, "top": { "type": "number" }, "bottom": { "type": "number" } } },
                    "path": { "type": "string", "description": "Also save it here, in the working folder, ending .png." },
                    "overwrite": { "type": "boolean", "description": "Replace an existing file. Default false." },
                    "background": { "type": "boolean", "description": "Run it in the background: for a batch or anything slow. The answer says it started, and the picture arrives later as a notification. Default false." },
                    "model": { "type": "string", "description": "Optional configured image model name." }
                },
                "required": ["image", "prompt"]
            }),
            true,
        ),
        media_tool(
            "upscale_image",
            "Make a picture larger and sharper, two or four times: a picture the user attached, one you drew earlier, or a file in the working folder. Uses the image generation in Settings → Image generation. Up to 4096 px on the longest side. The original is kept.",
            json!({
                "type": "object",
                "properties": {
                    "image": { "type": "string", "description": "The picture: \"attached\" (or \"attached:2\" for the user's second), a haruspex-img:// URL from this conversation, or an image file in the working folder." },
                    "scale": { "type": "integer", "enum": [2, 4], "description": "How many times larger. Default 4." },
                    "path": { "type": "string", "description": "Also save it here, in the working folder, ending .png." },
                    "overwrite": { "type": "boolean", "description": "Replace an existing file. Default false." },
                    "background": { "type": "boolean", "description": "Run it in the background: for a batch or anything slow. The answer says it started, and the picture arrives later as a notification. Default false." },
                    "model": { "type": "string", "description": "Optional configured upscaler or image model name." }
                },
                "required": ["image"]
            }),
            true,
        ),
        media_tool(
            "generate_music",
            "Make a song or instrumental from a description, with the music models in Settings → Music generation. Takes a minute or more. Use it when the user asks for music, a song or a soundtrack.",
            json!({
                "type": "object",
                "properties": {
                    "caption": { "type": "string", "description": "Genre, mood, instruments and tempo feel, as comma-separated tags." },
                    "lyrics": { "type": "string", "description": "Song lyrics with [verse]/[chorus] section tags. Every line is sung, so no stage directions. Omit for an instrumental." },
                    "instrumental": { "type": "boolean", "description": "No vocals. Default: true without lyrics." },
                    "duration_seconds": { "type": "number", "description": "Length, 5 to 600; a model that makes shorter songs makes its longest. Default from Settings → Music generation." },
                    "bpm": { "type": "integer", "description": "Tempo, 40 to 220. Omit to let it choose." },
                    "key": { "type": "string", "description": "Key, e.g. \"C major\". Omit to let it choose." },
                    "language": { "type": "string", "description": "ISO code of the lyrics, e.g. \"en\"." },
                    "time_signature": { "type": "string", "enum": ["2/4", "3/4", "4/4", "6/8"], "description": "Omit to let it choose." },
                    "seed": { "type": "integer", "description": "Reuse the seed of an earlier song to change one thing and keep the rest. Omit for a new one." },
                    "format": { "type": "string", "enum": ["mp3", "wav"], "description": "Default mp3." },
                    "title": { "type": "string", "description": "A short title for the player and the file." },
                    "path": { "type": "string", "description": "Also save it here, in the working folder, ending .mp3 or .wav." },
                    "overwrite": { "type": "boolean", "description": "Replace an existing file. Default false." },
                    "style_reference": { "type": "string", "description": "A song whose sound (voice, timbre) to borrow: \"attached\" for audio the user attached, a haruspex-audio:// URL from this conversation, or an audio file in the working folder. For just a voice, pass vocals that edit_music extract_instrument pulled out." },
                    "score": { "type": "string", "description": "A cover that keeps a tune and chords; the caption sets the style. An .abc file in the working folder, or the haruspex-audio:// URL of a song an ACE Music model made. Give its lyrics again to keep the words." },
                    "model": { "type": "string", "description": "The music model to use, by name. Leave out to use the first model that can do this." },
                    "background": { "type": "boolean", "description": "Run it in the background: for several songs or a long one. The answer says it started, and the song arrives later as a notification. Default false." }
                },
                "required": ["caption"]
            }),
            false,
        ),
        media_tool(
            "generate_sound",
            "Make a short sound effect from a description: footsteps, a door, an explosion, rain, a UI click, a creature. With the sound models in Settings → Sound effects. Not for music or speech. A take can take from a second (Stable Audio) to half a minute or more (MOSS).",
            json!({
                "type": "object",
                "properties": {
                    "prompt": { "type": "string", "description": "The sound, in English: the source, the action, the material and the space, e.g. \"heavy wooden door creaking open slowly in a stone hall\"." },
                    "negative_prompt": { "type": "string", "description": "What to keep out, e.g. \"music, voices\"." },
                    "duration_seconds": { "type": "number", "description": "Length, 0.1 to 30. Default 3." },
                    "takes": { "type": "integer", "description": "How many versions to make, 1 to 8, each with the next seed, so the user can pick. Default 1." },
                    "seed": { "type": "integer", "description": "Reuse an earlier take's seed to change one thing and keep the rest. Omit for a new one." },
                    "title": { "type": "string", "description": "A short title for the player and the file." },
                    "path": { "type": "string", "description": "Also save it here, in the working folder, ending .wav. Several takes save as name-1.wav, name-2.wav, …" },
                    "overwrite": { "type": "boolean", "description": "Replace existing files. Default false." },
                    "model": { "type": "string", "description": "The sound model to use, by name. Leave out to use the first in Settings." },
                    "background": { "type": "boolean", "description": "Run it in the background: for many takes on a slow model. The answer says it started, and the sounds arrive later as a notification. Default false." }
                },
                "required": ["prompt"]
            }),
            true,
        ),
        media_tool(
            "edit_music",
            "Edit, repaint, cover, or extract stems from an existing song using the configured music backend. To keep an ACE Music song's tune in a new style, use generate_music with score instead.",
            json!({
                "type": "object",
                "properties": {
                    "source": { "type": "string", "description": "Audio source: 'attached', a haruspex-audio:// URL, or a file path." },
                    "action": { "type": "string", "description": "Edit operation (e.g. restyle, redo, extend, add_instrument, extract_instrument, retake)." },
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
            "Speak text aloud into an audio file, with a voice on this computer: a voiceover, narration, or lines for a game. Write the text to be heard: plain sentences, numbers and abbreviations as they are said, no markdown.",
            json!({
                "type": "object",
                "properties": {
                    "text": {
                        "type": "string",
                        "description": format!("What to say, up to {SPEECH_MAX_CHARS} characters. Leave it out when you give lines.")
                    },
                    "lines": {
                        "type": "array",
                        "description": format!("Instead of text: up to {SPEECH_MAX_LINES} lines, each spoken into its own file in its own voice, such as a scene's character lines for a game."),
                        "items": {
                            "type": "object",
                            "properties": {
                                "text": { "type": "string", "description": "What this line says." },
                                "voice": { "type": "string", "description": "Its voice; default the call's \"voice\"." },
                                "speed": { "type": "number", "description": "Its speed; default the call's \"speed\"." },
                                "title": { "type": "string", "description": "A short title; default the file name." },
                                "path": { "type": "string", "description": "Save it here, in the working folder, ending .wav." }
                            },
                            "required": ["text"]
                        }
                    },
                    "voice": {
                        "type": "string",
                        "description": format!("With Kokoro: {} (af_/am_ American female/male, ef_/em_ European; default from Settings → Audio). With a llama.cpp speech server: a saved voice's name, or leave it out for the model's own voice.", KOKORO_VOICES.join(", "))
                    },
                    "speed": { "type": "number", "description": "0.5 to 2; 1 is normal." },
                    "seed": {
                        "type": "integer",
                        "description": "llama.cpp server only: a different seed makes another take. The same seed does not make the same take again, so keep a take you like."
                    },
                    "title": { "type": "string", "description": "A short title for the player and the file." },
                    "path": { "type": "string", "description": "Also save it here, in the working folder, ending .wav." },
                    "overwrite": { "type": "boolean", "description": "Replace an existing file. Default false." }
                },
                "required": []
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
            "Make a video clip larger and sharper, two or four times, with a video upscaler in Settings → Video generation → Upscalers: a clip made in this conversation or a video file in the working folder. Short clips only (a few seconds; the answer says when one is too long). Keeps the sound. It takes minutes, and the answer comes with the clip.",
            json!({
                "type": "object",
                "properties": {
                    "video": { "type": "string", "description": "The clip: a haruspex-video:// URL from this conversation, or a video file in the working folder (MP4, WebM, MOV, AVI…)." },
                    "scale": { "type": "integer", "enum": [2, 4], "description": "How many times larger. Default the smallest there is, usually 2." },
                    "model": { "type": "string", "description": "The upscaler, by its name in Settings, such as relayvsr-x2 or seedvr2-3b. Leave out to use the first in the list at the scale that takes the clip." },
                    "seed": { "type": "integer", "description": "Reuse the seed of an earlier song to change one thing and keep the rest. Omit for a new one." },
                    "title": { "type": "string", "description": "A short title for the player and the file." },
                    "path": { "type": "string", "description": "Also save it here, in the working folder, ending .webm." },
                    "overwrite": { "type": "boolean", "description": "Replace an existing file. Default false." }
                },
                "required": ["video"]
            }),
            true,
        ),
    ]
}

/// The generation tools only the host runs: never registered as a schema
/// the window answers, so the host bridge offers and runs them.
pub const HOST_ONLY_GENERATION_TOOLS: &[&str] = &["generate_sound"];

/// Register the generation tools as window-hosted schemas, and
/// `save_generated`, which reads the media caches under `data_dir`.
pub fn register_media_tools(registry: &mut ToolRegistry, data_dir: PathBuf) {
    for (definition, meta) in generation_tools() {
        if HOST_ONLY_GENERATION_TOOLS.contains(&meta.name.as_str()) {
            continue;
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_kokoro_voices_are_the_pages() {
        let page = include_str!("../../../../../../src/lib/audio/voices.ts");
        let ids: Vec<&str> = page
            .lines()
            .filter_map(|line| line.trim().strip_prefix("{ id: '"))
            .filter_map(|rest| rest.split('\'').next())
            .collect();
        assert_eq!(ids, KOKORO_VOICES);
    }

    #[test]
    fn every_generation_tool_is_found_by_name() {
        for name in [
            "generate_image",
            "edit_image",
            "upscale_image",
            "generate_music",
            "edit_music",
            "generate_sound",
            "generate_speech",
            "generate_video",
            "upscale_video",
        ] {
            let (definition, meta) = generation_tool(name).expect(name);
            assert_eq!(definition.function.name, name);
            assert_eq!(meta.family, "media");
        }
        assert!(generation_tool("save_generated").is_none());
    }
}
