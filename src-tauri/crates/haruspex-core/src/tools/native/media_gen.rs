//! Headless-capable media generation & asset-saving tools (`generate_image`,
//! `edit_image`, `upscale_image`, `generate_music`, `edit_music`,
//! `generate_speech`, `generate_video`, `upscale_video`, `save_generated`).
//!
//! When a Desktop `ExternalToolDelegate` is attached, calls forward to the
//! WebView executor so live Desktop TaskCard progress meters, ComfyUI graph
//! orchestration, and local sidecar auto-start work identically.
//!
//! When running headlessly (tray mode, scheduled jobs, or standalone server
//! binary with `ctx.external == None`), HTTP-backed providers (OpenAI-compatible
//! / Lemonade / Toolchest / speech servers) execute directly from Rust using
//! `SettingsSection::Media` + `SecretStore`, writing outputs to `<data_dir>`
//! media caches and SQLite.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use base64::Engine as _;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::secrets::SecretStore;
use crate::settings::{get_section_value, SettingsSection};
use crate::tools::delegates::ToolOutput;
use crate::tools::registry::{NativeTool, ToolDefinition, ToolExecContext, ToolMeta};

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn find_server_for_model(
    media: &Value,
    list_key: &str,
    model_hint: Option<&str>,
) -> Option<(String, String, Option<String>)> {
    let models = media.get(list_key).and_then(Value::as_array)?;
    let chosen = if let Some(hint) = model_hint.filter(|s| !s.trim().is_empty()) {
        models
            .iter()
            .find(|m| {
                m.get("name").and_then(Value::as_str) == Some(hint)
                    || m.get("modelId").and_then(Value::as_str) == Some(hint)
                    || m.get("id").and_then(Value::as_str) == Some(hint)
            })
            .or_else(|| models.first())
    } else {
        models.first()
    }?;

    let model_id = chosen
        .get("modelId")
        .or_else(|| chosen.get("model"))
        .or_else(|| chosen.get("name"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let server_id = chosen.get("serverId").and_then(Value::as_str);

    let servers = media.get("generationServers").and_then(Value::as_array);
    let server = server_id
        .and_then(|sid| {
            servers.and_then(|list| {
                list.iter()
                    .find(|s| s.get("id").and_then(Value::as_str) == Some(sid))
            })
        })
        .or_else(|| servers.and_then(|list| list.first()));

    let base_url = server
        .and_then(|s| s.get("baseUrl").or_else(|| s.get("url")))
        .and_then(Value::as_str)
        .or_else(|| chosen.get("baseUrl").and_then(Value::as_str))?
        .trim_end_matches('/')
        .to_string();
    if base_url.is_empty() {
        return None;
    }
    let api_key_id = server
        .and_then(|s| s.get("apiKeyId"))
        .and_then(Value::as_str)
        .map(String::from);
    Some((base_url, model_id, api_key_id))
}

fn resolve_api_key(secrets: &dyn SecretStore, api_key_id: Option<&str>) -> Option<String> {
    let id = api_key_id?.trim();
    if id.is_empty() {
        return None;
    }
    secrets
        .get_secret(&format!("api_key:{id}"))
        .ok()
        .flatten()
        .or_else(|| secrets.get_secret(id).ok().flatten())
        .filter(|s| !s.trim().is_empty())
}

fn save_image_to_cache(data_dir: &Path, bytes: &[u8], ext: &str) -> Result<String, String> {
    let hash = sha256_hex(bytes);
    let dir = data_dir.join("images");
    std::fs::create_dir_all(&dir).map_err(|e| format!("failed creating image cache dir: {e}"))?;
    let path = dir.join(format!("{hash}.{ext}"));
    std::fs::write(&path, bytes).map_err(|e| format!("failed writing cached image: {e}"))?;
    Ok(hash)
}

fn save_audio_to_cache(data_dir: &Path, bytes: &[u8], ext: &str) -> Result<String, String> {
    let hash = sha256_hex(bytes);
    let dir = data_dir.join("audio");
    std::fs::create_dir_all(&dir).map_err(|e| format!("failed creating audio cache dir: {e}"))?;
    let path = dir.join(format!("{hash}.{ext}"));
    std::fs::write(&path, bytes).map_err(|e| format!("failed writing cached audio: {e}"))?;
    Ok(hash)
}

/// Shared native media tool adapter supporting both Desktop WebView delegation
/// and direct headless Rust HTTP execution.
pub struct MediaGenTool {
    name: &'static str,
    description: &'static str,
    parameters: Value,
    deferred_on_lean: bool,
    data_dir: PathBuf,
    secrets: Arc<dyn SecretStore>,
}

impl MediaGenTool {
    fn new(
        name: &'static str,
        description: &'static str,
        parameters: Value,
        deferred_on_lean: bool,
        data_dir: PathBuf,
        secrets: Arc<dyn SecretStore>,
    ) -> Self {
        Self {
            name,
            description,
            parameters,
            deferred_on_lean,
            data_dir,
            secrets,
        }
    }

    async fn execute_headless(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        if self.name == "save_generated" {
            return self.execute_save_generated(&args, ctx);
        }

        let Some(db) = ctx.db.as_ref() else {
            return ToolOutput::err(format!(
                "{} requires a configured media backend in Settings → Media.",
                self.name
            ));
        };
        let media = get_section_value(db, SettingsSection::Media)
            .ok()
            .flatten()
            .unwrap_or(Value::Null);

        match self.name {
            "generate_image" => self.headless_generate_image(&args, &media, ctx).await,
            "generate_speech" => self.headless_generate_speech(&args, &media, ctx).await,
            "generate_music" => self.headless_generate_music(&args, &media, ctx).await,
            _ => ToolOutput::err(format!(
                "'{}' requires a configured headless provider or an open Desktop window.",
                self.name
            )),
        }
    }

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

    async fn headless_generate_image(
        &self,
        args: &Value,
        media: &Value,
        ctx: &ToolExecContext,
    ) -> ToolOutput {
        let prompt = args
            .get("prompt")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        if prompt.is_empty() {
            return ToolOutput::err("generate_image requires a non-empty 'prompt'.");
        }
        let model_hint = args.get("model").and_then(Value::as_str);
        let Some((base_url, model_id, api_key_id)) =
            find_server_for_model(media, "imageModels", model_hint)
        else {
            return ToolOutput::err(
                "No image generation server configured in Settings → Image generation.",
            );
        };
        let endpoint = if base_url.ends_with("/v1") {
            format!("{base_url}/images/generations")
        } else {
            format!("{base_url}/v1/images/generations")
        };
        let mut body = json!({
            "prompt": prompt,
            "response_format": "b64_json",
        });
        if !model_id.is_empty() {
            body["model"] = json!(model_id);
        }
        if let (Some(w), Some(h)) = (
            args.get("width").and_then(Value::as_u64),
            args.get("height").and_then(Value::as_u64),
        ) {
            body["size"] = json!(format!("{w}x{h}"));
        }

        let client = reqwest::Client::new();
        let mut req = client.post(&endpoint).json(&body);
        if let Some(key) = resolve_api_key(self.secrets.as_ref(), api_key_id.as_deref()) {
            req = req.bearer_auth(key);
        }
        let resp = match req.send().await {
            Ok(r) => r,
            Err(e) => return ToolOutput::err(format!("Image generation request failed: {e}")),
        };
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            return ToolOutput::err(format!(
                "Image server returned {status}: {}",
                ctx.redactor.redact(&text)
            ));
        }
        let json_body: Value = match resp.json().await {
            Ok(v) => v,
            Err(e) => return ToolOutput::err(format!("Invalid image server JSON response: {e}")),
        };
        let Some(b64) = json_body
            .get("data")
            .and_then(Value::as_array)
            .and_then(|arr| arr.first())
            .and_then(|item| item.get("b64_json"))
            .and_then(Value::as_str)
        else {
            return ToolOutput::err("Image server response did not include data[0].b64_json");
        };
        let bytes = match base64::engine::general_purpose::STANDARD.decode(b64) {
            Ok(b) => b,
            Err(e) => return ToolOutput::err(format!("Invalid base64 image payload: {e}")),
        };
        let hash = match save_image_to_cache(&self.data_dir, &bytes, "png") {
            Ok(h) => h,
            Err(e) => return ToolOutput::err(e),
        };
        let url = format!("haruspex-img://localhost/{hash}");
        let mut out = ToolOutput::ok(format!("Generated image: ![{prompt}]({url})"));
        out.images.push(format!("data:image/png;base64,{b64}"));
        out
    }

    async fn headless_generate_speech(
        &self,
        args: &Value,
        media: &Value,
        ctx: &ToolExecContext,
    ) -> ToolOutput {
        let text = args
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        if text.is_empty() {
            return ToolOutput::err("generate_speech requires non-empty 'text'.");
        }
        let base_url = media
            .get("speechServerBaseUrl")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim_end_matches('/');
        if base_url.is_empty() {
            return ToolOutput::err(
                "No headless speech server URL configured in Settings → Audio.",
            );
        }
        let model_id = media
            .get("speechServerModelId")
            .and_then(Value::as_str)
            .unwrap_or("tts-1");
        let voice = args
            .get("voice")
            .and_then(Value::as_str)
            .or_else(|| media.get("ttsVoice").and_then(Value::as_str))
            .unwrap_or("alloy");
        let api_key_id = media.get("speechServerApiKeyId").and_then(Value::as_str);

        let endpoint = if base_url.ends_with("/v1") {
            format!("{base_url}/audio/speech")
        } else {
            format!("{base_url}/v1/audio/speech")
        };
        let client = reqwest::Client::new();
        let mut req = client.post(&endpoint).json(&json!({
            "model": model_id,
            "input": text,
            "voice": voice,
            "response_format": "wav"
        }));
        if let Some(key) = resolve_api_key(self.secrets.as_ref(), api_key_id) {
            req = req.bearer_auth(key);
        }
        let resp = match req.send().await {
            Ok(r) => r,
            Err(e) => return ToolOutput::err(format!("Speech generation request failed: {e}")),
        };
        if !resp.status().is_success() {
            let status = resp.status();
            let err_txt = resp.text().await.unwrap_or_default();
            return ToolOutput::err(format!(
                "Speech server returned {status}: {}",
                ctx.redactor.redact(&err_txt)
            ));
        }
        let bytes = match resp.bytes().await {
            Ok(b) => b,
            Err(e) => return ToolOutput::err(format!("Failed reading speech audio: {e}")),
        };
        let hash = match save_audio_to_cache(&self.data_dir, &bytes, "wav") {
            Ok(h) => h,
            Err(e) => return ToolOutput::err(e),
        };
        ToolOutput::ok(format!(
            "Generated speech audio: [speech](haruspex-audio://localhost/{hash})"
        ))
    }

    async fn headless_generate_music(
        &self,
        args: &Value,
        media: &Value,
        ctx: &ToolExecContext,
    ) -> ToolOutput {
        let prompt = args
            .get("caption")
            .or_else(|| args.get("prompt"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        if prompt.is_empty() {
            return ToolOutput::err("generate_music requires a non-empty 'caption'.");
        }
        let base_url = media
            .get("musicToolchestBaseUrl")
            .or_else(|| media.get("musicAceBaseUrl"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim_end_matches('/');
        if base_url.is_empty() {
            return ToolOutput::err(
                "No headless music generation server configured in Settings → Audio.",
            );
        }
        let api_key_id = media.get("musicToolchestApiKeyId").and_then(Value::as_str);
        let endpoint = format!("{base_url}/v1/audio/music");
        let client = reqwest::Client::new();
        let mut req = client.post(&endpoint).json(args);
        if let Some(key) = resolve_api_key(self.secrets.as_ref(), api_key_id) {
            req = req.bearer_auth(key);
        }
        let resp = match req.send().await {
            Ok(r) => r,
            Err(e) => return ToolOutput::err(format!("Music generation request failed: {e}")),
        };
        if !resp.status().is_success() {
            let status = resp.status();
            let err_txt = resp.text().await.unwrap_or_default();
            return ToolOutput::err(format!(
                "Music server returned {status}: {}",
                ctx.redactor.redact(&err_txt)
            ));
        }
        let bytes = match resp.bytes().await {
            Ok(b) => b,
            Err(e) => return ToolOutput::err(format!("Failed reading generated music: {e}")),
        };
        let hash = match save_audio_to_cache(&self.data_dir, &bytes, "mp3") {
            Ok(h) => h,
            Err(e) => return ToolOutput::err(e),
        };
        ToolOutput::ok(format!(
            "Generated music: [track](haruspex-audio://localhost/{hash})"
        ))
    }
}

#[async_trait]
impl NativeTool for MediaGenTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(self.name, self.description, self.parameters.clone())
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: self.name.into(),
            family: "media".into(),
            deferred_on_lean: self.deferred_on_lean,
            covering_skill: None,
            parallel_safe: false,
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        if let Some(ext) = ctx.external.as_ref() {
            if ext.supports(self.name) {
                let mut forwarded = args;
                if let Some(wd) = ctx.workdir.as_ref() {
                    if let Some(obj) = forwarded.as_object_mut() {
                        obj.insert(
                            "__haruspexWorkdir".into(),
                            json!(wd.to_string_lossy().into_owned()),
                        );
                    }
                }
                return match ext
                    .execute(&ctx.session_id, self.name, forwarded, ctx.cancel.clone())
                    .await
                {
                    Ok(out) => out,
                    Err(e) => ToolOutput::err(format!("Tool '{}' failed: {e}", self.name)),
                };
            }
        }
        self.execute_headless(args, ctx).await
    }
}

/// Build all 9 media-generation & asset-saving native tools for [`crate::tools::ToolRegistry`].
pub fn build_media_gen_tools(
    data_dir: PathBuf,
    secrets: Arc<dyn SecretStore>,
) -> Vec<Arc<dyn NativeTool>> {
    vec![
        Arc::new(MediaGenTool::new(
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
            data_dir.clone(),
            secrets.clone(),
        )),
        Arc::new(MediaGenTool::new(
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
            data_dir.clone(),
            secrets.clone(),
        )),
        Arc::new(MediaGenTool::new(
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
            data_dir.clone(),
            secrets.clone(),
        )),
        Arc::new(MediaGenTool::new(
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
            data_dir.clone(),
            secrets.clone(),
        )),
        Arc::new(MediaGenTool::new(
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
            data_dir.clone(),
            secrets.clone(),
        )),
        Arc::new(MediaGenTool::new(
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
            data_dir.clone(),
            secrets.clone(),
        )),
        Arc::new(MediaGenTool::new(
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
            data_dir.clone(),
            secrets.clone(),
        )),
        Arc::new(MediaGenTool::new(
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
            data_dir.clone(),
            secrets.clone(),
        )),
        Arc::new(MediaGenTool::new(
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
            true,
            data_dir,
            secrets,
        )),
    ]
}
