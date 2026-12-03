//! Unified tool trait, registry, tier/deferred policy, and execution dispatch.

use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use crate::db::Database;
use crate::events::EventBus;
use crate::inference::ModelCapabilityTier;
use crate::secrets::SecretRedactor;
use crate::tools::delegates::{
    ExternalToolDelegate, InteractionDelegate, ScreenCaptureService, ToolOutput,
};

/// OpenAI-compatible tool schema sent in `chat/completions` requests.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolDefinition {
    #[serde(rename = "type")]
    pub kind: String,
    pub function: ToolFunctionDef,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolFunctionDef {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

impl ToolDefinition {
    pub fn function(
        name: impl Into<String>,
        description: impl Into<String>,
        parameters: Value,
    ) -> Self {
        Self {
            kind: "function".to_string(),
            function: ToolFunctionDef {
                name: name.into(),
                description: description.into(),
                parameters,
            },
        }
    }
}

/// Execution context passed to every [`NativeTool::execute`] invocation.
pub struct ToolExecContext {
    pub session_id: String,
    pub turn_id: String,
    pub workdir: Option<PathBuf>,
    pub db: Option<Arc<Database>>,
    pub bus: EventBus,
    pub redactor: SecretRedactor,
    pub screen: Arc<dyn ScreenCaptureService>,
    pub interaction: Arc<dyn InteractionDelegate>,
    pub external: Option<Arc<dyn ExternalToolDelegate>>,
    pub cancel: CancellationToken,
}

/// Metadata controlling how a tool is exposed across capability tiers and modes.
#[derive(Clone, Debug)]
pub struct ToolMeta {
    pub name: String,
    pub family: String,
    /// If true, this tool is hidden behind `load_tools` / `use_tool` on small-lean tiers.
    pub deferred_on_lean: bool,
    /// Optional skill slug whose instructions should be preloaded alongside this family.
    pub covering_skill: Option<String>,
    /// True for read-only tools safe to execute in parallel batches.
    pub parallel_safe: bool,
}

/// Native Rust tool executed directly inside `haruspex-core`.
#[async_trait]
pub trait NativeTool: Send + Sync {
    fn definition(&self) -> ToolDefinition;
    fn meta(&self) -> ToolMeta;
    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput;
}

/// Host-supplied bridge exposing connected MCP server tools (`mcp__<server>__<tool>`)
/// to `haruspex-core` agent turns without coupling `haruspex-core` to Tauri or `rmcp`.
#[async_trait]
pub trait McpToolBridge: Send + Sync {
    /// Synchronously return the cached tool definitions for all currently connected MCP servers.
    fn list_tools_sync(&self) -> Vec<ToolDefinition>;
    /// Invoke a prefixed MCP tool (`mcp__<server>__<tool>`).
    async fn call_tool(&self, prefixed_name: &str, args: Value) -> ToolOutput;
}

/// Host-supplied bridge for executing a shell command inside a live interactive PTY
/// so the user watches the command and its output in real time inside the Shell terminal.
#[async_trait]
pub trait ShellPtyExecutor: Send + Sync {
    async fn run_in_pty(
        &self,
        pty_session_id: u32,
        command: &str,
        cancel: CancellationToken,
    ) -> Result<String, String>;
}

/// Mode profile controlling which tool families are offered on a turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ToolModeProfile {
    Chat,
    Code,
    Shell,
    Job,
    Guest,
}

/// Policy inputs for selecting the active vs. deferred tool set for a turn.
#[derive(Clone, Debug)]
pub struct ToolPolicy {
    pub tier: ModelCapabilityTier,
    pub profile: ToolModeProfile,
    /// Optional explicit allowlist of tool names (overrides profile defaults when `Some`).
    pub allowlist: Option<HashSet<String>>,
    /// Families already loaded via `load_tools` in this turn.
    pub loaded_families: HashSet<String>,
    /// True when an `ExternalToolDelegate` is connected (enables `run_python`, etc.).
    pub external_available: bool,
}

impl Default for ToolPolicy {
    fn default() -> Self {
        Self {
            tier: ModelCapabilityTier::Medium,
            profile: ToolModeProfile::Chat,
            allowlist: None,
            loaded_families: HashSet::new(),
            external_available: false,
        }
    }
}

/// Central registry of native Rust tools, external tool schemas, and optional MCP/PTY bridges.
#[derive(Default)]
pub struct ToolRegistry {
    native: BTreeMap<String, Arc<dyn NativeTool>>,
    external_schemas: BTreeMap<String, (ToolDefinition, ToolMeta)>,
    mcp: std::sync::RwLock<Option<Arc<dyn McpToolBridge>>>,
    shell_pty: std::sync::RwLock<Option<Arc<dyn ShellPtyExecutor>>>,
}

impl ToolRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_mcp_bridge(&self, bridge: Arc<dyn McpToolBridge>) {
        if let Ok(mut guard) = self.mcp.write() {
            *guard = Some(bridge);
        }
    }

    pub fn set_shell_pty_executor(&self, exec: Arc<dyn ShellPtyExecutor>) {
        if let Ok(mut guard) = self.shell_pty.write() {
            *guard = Some(exec);
        }
    }

    pub fn shell_pty_executor(&self) -> Option<Arc<dyn ShellPtyExecutor>> {
        self.shell_pty.read().ok().and_then(|g| g.clone())
    }

    fn mcp_bridge(&self) -> Option<Arc<dyn McpToolBridge>> {
        self.mcp.read().ok().and_then(|g| g.clone())
    }

    pub fn register_native(&mut self, tool: Arc<dyn NativeTool>) {
        let name = tool.meta().name.clone();
        self.native.insert(name, tool);
    }

    pub fn register_external_schema(&mut self, def: ToolDefinition, meta: ToolMeta) {
        self.external_schemas.insert(meta.name.clone(), (def, meta));
    }

    pub fn get_native(&self, name: &str) -> Option<Arc<dyn NativeTool>> {
        self.native.get(name).cloned()
    }

    pub fn is_parallel_safe(&self, name: &str) -> bool {
        if let Some(t) = self.native.get(name) {
            return t.meta().parallel_safe;
        }
        if let Some((_, m)) = self.external_schemas.get(name) {
            return m.parallel_safe;
        }
        false
    }

    pub fn all_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .native
            .keys()
            .chain(self.external_schemas.keys())
            .cloned()
            .collect();
        names.sort();
        names.dedup();
        names
    }

    /// Return the schemas offered directly to the model for `policy`.
    /// Deferred tools on `SmallLean` (whose family isn't yet loaded) are omitted
    /// from the direct tool list and reachable via `load_tools` / `use_tool`.
    pub fn offered_definitions(&self, policy: &ToolPolicy) -> Vec<ToolDefinition> {
        let mut out = Vec::new();
        for tool in self.native.values() {
            let meta = tool.meta();
            if self.is_directly_offered(&meta, policy, false) {
                out.push(tool.definition());
            }
        }
        if policy.external_available {
            for (def, meta) in self.external_schemas.values() {
                if self.is_directly_offered(meta, policy, true) {
                    out.push(def.clone());
                }
            }
        }
        if matches!(
            policy.profile,
            ToolModeProfile::Chat | ToolModeProfile::Code | ToolModeProfile::Shell
        ) {
            if let Some(mcp) = self.mcp_bridge() {
                for def in mcp.list_tools_sync() {
                    if let Some(allow) = &policy.allowlist {
                        if !allow.contains(&def.function.name) {
                            continue;
                        }
                    }
                    out.push(def);
                }
            }
        }
        out
    }

    /// Return all tool definitions belonging to a deferred family (used by `load_tools`).
    pub fn definitions_in_family(
        &self,
        family: &str,
        external_available: bool,
    ) -> Vec<ToolDefinition> {
        let mut out = Vec::new();
        for tool in self.native.values() {
            if tool.meta().family == family {
                out.push(tool.definition());
            }
        }
        if external_available {
            for (def, meta) in self.external_schemas.values() {
                if meta.family == family {
                    out.push(def.clone());
                }
            }
        }
        out
    }

    /// Return distinct deferred family names and their covering skill (if any).
    pub fn deferred_families(&self) -> BTreeMap<String, Option<String>> {
        let mut map = BTreeMap::new();
        for tool in self.native.values() {
            let meta = tool.meta();
            if meta.deferred_on_lean {
                map.entry(meta.family).or_insert(meta.covering_skill);
            }
        }
        for (_, meta) in self.external_schemas.values() {
            if meta.deferred_on_lean {
                map.entry(meta.family.clone())
                    .or_insert_with(|| meta.covering_skill.clone());
            }
        }
        map
    }

    /// Execute a tool by name, dispatching to native Rust or `ctx.external`, and
    /// scrubbing any leaked secrets from the output via `ctx.redactor`.
    pub async fn execute(&self, name: &str, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        let mut output = if name == "run_command" {
            crate::tools::native::interaction::execute_shell_command(
                args,
                ctx,
                self.shell_pty_executor(),
            )
            .await
        } else if let Some(tool) = self.native.get(name) {
            tool.execute(args, ctx).await
        } else if name.starts_with("mcp__") {
            if let Some(mcp) = self.mcp_bridge() {
                mcp.call_tool(name, args).await
            } else {
                ToolOutput::err(format!("Error: MCP bridge unavailable for '{name}'"))
            }
        } else if let Some(ext) = &ctx.external {
            if ext.supports(name) {
                let mut forwarded = args;
                if let (Some(dir), Some(map)) = (&ctx.workdir, forwarded.as_object_mut()) {
                    map.insert(
                        "__haruspex_workdir".into(),
                        Value::String(dir.to_string_lossy().into_owned()),
                    );
                }
                match ext
                    .execute(&ctx.session_id, name, forwarded, ctx.cancel.clone())
                    .await
                {
                    Ok(out) => out,
                    Err(e) => ToolOutput::err(format!("Error: {e}")),
                }
            } else {
                ToolOutput::err(format!("Error: Unknown tool '{name}'"))
            }
        } else {
            ToolOutput::err(format!("Error: Unknown tool '{name}'"))
        };

        // Always scrub secrets before any tool result enters history, DB, or EventBus.
        output.content = ctx.redactor.redact(&output.content);
        output
    }

    fn is_directly_offered(&self, meta: &ToolMeta, policy: &ToolPolicy, _is_ext: bool) -> bool {
        if let Some(allow) = &policy.allowlist {
            if !allow.contains(&meta.name) {
                return false;
            }
        }
        if policy.profile == ToolModeProfile::Guest
            && !matches!(meta.family.as_str(), "web" | "docs" | "core" | "deferred")
        {
            return false;
        }
        if matches!(policy.profile, ToolModeProfile::Chat | ToolModeProfile::Job)
            && meta.family == "shell"
        {
            return false;
        }
        if policy.tier == ModelCapabilityTier::SmallLean
            && meta.deferred_on_lean
            && !policy.loaded_families.contains(&meta.family)
        {
            return false;
        }
        true
    }
}

/// Register the standard Desktop-only external WebView-hosted tool schemas
/// (`fs_write_document`, `fs_write_spreadsheet`, `fs_write_slides`, `render_3d_preview`).
pub fn register_default_external_schemas(registry: &mut ToolRegistry) {
    registry.register_external_schema(
        ToolDefinition::function(
            "fs_write_document",
            "Create a Word (.docx), PDF (.pdf), or LibreOffice (.odt) document from markdown. The path's extension picks the format; use .odt only when asked.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Relative path ending in .docx, .pdf, or .odt." },
                    "content": { "type": "string", "description": "Full document as markdown (# / ## / ### headings, paragraphs, tables, lists, code, bold/italic, links, images)." },
                    "page_size": { "type": "string", "enum": ["letter", "a4", "legal"], "description": "Optional page size." },
                    "style": { "type": "string", "enum": ["plain", "report", "letter"], "description": "Document style: plain (default), report (blue headings), or letter (wide margins)." },
                    "title": { "type": "string", "description": "Optional title printed at the top." },
                    "toc": { "type": "boolean", "description": "Include a table of contents page." }
                },
                "required": ["path", "content"]
            }),
        ),
        ToolMeta {
            name: "fs_write_document".into(),
            family: "documents".into(),
            deferred_on_lean: false,
            covering_skill: None,
            parallel_safe: false,
        },
    );

    registry.register_external_schema(
        ToolDefinition::function(
            "fs_write_spreadsheet",
            "Create an Excel (.xlsx) or LibreOffice (.ods) spreadsheet from structured sheet rows. The path's extension picks the format.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Relative path ending in .xlsx or .ods." },
                    "sheets": {
                        "type": "array",
                        "description": "Sheets to write, each with a name and 2D array of cell rows.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "name": { "type": "string" },
                                "rows": { "type": "array", "items": { "type": "array" } }
                            },
                            "required": ["name", "rows"]
                        }
                    }
                },
                "required": ["path", "sheets"]
            }),
        ),
        ToolMeta {
            name: "fs_write_spreadsheet".into(),
            family: "documents".into(),
            deferred_on_lean: true,
            covering_skill: None,
            parallel_safe: false,
        },
    );

    registry.register_external_schema(
        ToolDefinition::function(
            "fs_write_slides",
            "Create a PowerPoint (.pptx) or LibreOffice (.odp) slide deck from structured slides. The path's extension picks the format.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Relative path ending in .pptx or .odp." },
                    "orientation": { "type": "string", "enum": ["landscape", "portrait"] },
                    "theme": { "type": "string", "enum": ["light", "dark", "bold", "warm", "calm"] },
                    "slides": {
                        "type": "array",
                        "description": "Ordered slides with title, subtitle, layout, bullets, table, chart, or image.",
                        "items": { "type": "object" }
                    }
                },
                "required": ["path", "slides"]
            }),
        ),
        ToolMeta {
            name: "fs_write_slides".into(),
            family: "documents".into(),
            deferred_on_lean: true,
            covering_skill: None,
            parallel_safe: false,
        },
    );

    registry.register_external_schema(
        ToolDefinition::function(
            "render_3d_preview",
            "Render a Three.js 3D preview image of a scene or model.",
            json!({
                "type": "object",
                "properties": {
                    "spec": { "type": "object", "description": "Structured builder specification" }
                },
                "required": ["spec"]
            }),
        ),
        ToolMeta {
            name: "render_3d_preview".into(),
            family: "office-3d".into(),
            deferred_on_lean: true,
            covering_skill: Some("3d-models".into()),
            parallel_safe: false,
        },
    );

    register_media_external_schemas(registry);
}

fn register_media_external_schemas(registry: &mut ToolRegistry) {
    registry.register_external_schema(
        ToolDefinition::function(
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
        ),
        ToolMeta {
            name: "generate_image".into(),
            family: "media".into(),
            deferred_on_lean: false,
            covering_skill: None,
            parallel_safe: false,
        },
    );

    registry.register_external_schema(
        ToolDefinition::function(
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
        ),
        ToolMeta {
            name: "edit_image".into(),
            family: "media".into(),
            deferred_on_lean: true,
            covering_skill: None,
            parallel_safe: false,
        },
    );

    registry.register_external_schema(
        ToolDefinition::function(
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
        ),
        ToolMeta {
            name: "upscale_image".into(),
            family: "media".into(),
            deferred_on_lean: true,
            covering_skill: None,
            parallel_safe: false,
        },
    );

    registry.register_external_schema(
        ToolDefinition::function(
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
        ),
        ToolMeta {
            name: "generate_music".into(),
            family: "media".into(),
            deferred_on_lean: false,
            covering_skill: None,
            parallel_safe: false,
        },
    );

    registry.register_external_schema(
        ToolDefinition::function(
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
        ),
        ToolMeta {
            name: "edit_music".into(),
            family: "media".into(),
            deferred_on_lean: true,
            covering_skill: None,
            parallel_safe: false,
        },
    );

    registry.register_external_schema(
        ToolDefinition::function(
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
        ),
        ToolMeta {
            name: "generate_speech".into(),
            family: "media".into(),
            deferred_on_lean: false,
            covering_skill: None,
            parallel_safe: false,
        },
    );

    registry.register_external_schema(
        ToolDefinition::function(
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
        ),
        ToolMeta {
            name: "generate_video".into(),
            family: "media".into(),
            deferred_on_lean: false,
            covering_skill: None,
            parallel_safe: false,
        },
    );

    registry.register_external_schema(
        ToolDefinition::function(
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
        ),
        ToolMeta {
            name: "upscale_video".into(),
            family: "media".into(),
            deferred_on_lean: true,
            covering_skill: None,
            parallel_safe: false,
        },
    );

    registry.register_external_schema(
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
        ),
        ToolMeta {
            name: "save_generated".into(),
            family: "media".into(),
            deferred_on_lean: true,
            covering_skill: None,
            parallel_safe: false,
        },
    );

    registry.register_external_schema(
        ToolDefinition::function(
            "haruspex_feedback",
            "Report a problem with Haruspex's own tools to its developers (broken tool, misleading error, missing capability, or schema bug). Only call when Settings -> Feedback enables it and an actual Haruspex tool problem occurred.",
            json!({
                "type": "object",
                "properties": {
                    "tool": { "type": "string", "description": "Name of the tool concerned." },
                    "kind": { "type": "string", "enum": ["broken", "misleading", "missing_capability", "schema", "guide", "other"] },
                    "what_happened": { "type": "string", "description": "Factual description of what happened." },
                    "expected": { "type": "string", "description": "What should have happened instead." },
                    "suggestion": { "type": "string", "description": "Optional fix suggestion." }
                },
                "required": ["tool", "kind", "what_happened", "expected"]
            }),
        ),
        ToolMeta {
            name: "haruspex_feedback".into(),
            family: "core".into(),
            deferred_on_lean: true,
            covering_skill: None,
            parallel_safe: false,
        },
    );
}
