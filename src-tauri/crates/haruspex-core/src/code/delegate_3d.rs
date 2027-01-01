//! `delegate_3d`: the Code agent hands one 3D asset to the 3D delegate, a
//! subtask on the model set in Settings → Code → Helpers → 3D (or the
//! session's own, under Extras). It starts with an empty context, writes the
//! build module and animation module, checks them with `check_3d` (which
//! writes the .glb) and may write nothing else. When it ends, the same check
//! runs in code on the files on disk ([`FinalCheck3d`]): a failing one sends
//! it back once, and the result says whether errors remain.
//!
//! It runs in the background unless the call asks to `wait`: the delegate
//! is on another model, often another server, so the agent and the user
//! carry on meanwhile, and its report reaches the session as its card's
//! `notice` (a notification turn). While it runs its files are held
//! (`delegate_holds`): other writes to them are refused, and so is a second
//! call on the same path. Its rounds and spend are capped by Settings; a cap
//! stops it with one last call, without tools, for its report. A waited-for
//! call's `check_3d` runs as the parent session's, in the window that
//! started the turn; a background one's in the app's (the main window, or a
//! headless browser), since that turn may be over.
//!
//! Offered by the 3D helper only while a delegate model is set. It shares
//! `delegate`'s per-turn limit, but not its setting: Settings → Code →
//! Subtasks is not read. Mirrors the window's `delegate-3d.ts`,
//! `delegatePrompt.ts` and `delegateCheck.ts` before #1607 removed them.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use base64::Engine;
use serde_json::{Map, Value};
use tokio_util::sync::CancellationToken;

use crate::agent::types::{CapPrompts, PersistedToolStep};
use crate::agent::{
    AgentTurnConfig, AgentTurnResult, ChatMessage, ImageUrlPart, MessageContent, MessageContentPart,
};
use crate::code::subtask_write::WritingSubtask;
use crate::code::subtasks::{
    cap_report, subtask_session_id, take_turn_subtask, without_recall, CardPublisher, Running,
    SUBTASKS_PER_TURN, SUBTASK_REPORT_CHARS,
};
use crate::core::HaruspexCore;
use crate::delegate_holds::{hold_files, holding, project_key};
use crate::events::SubtaskCard;
use crate::inference::BackendOverride;
use crate::model_rules::{build_module_rules, ANIM_MODULE_RULES, CLIP_MOTION_RULES, RIG_RULE};
use crate::settings::{get_section_value, section_for_app_key};
use crate::tools::{
    ExternalToolDelegate, InteractionDelegate, ToolDefinition, ToolExecContext, ToolOutput,
};

/// The tool's name.
pub const DELEGATE_3D: &str = "delegate_3d";

/// The most reference images one call may send.
pub const MAX_DELEGATE_IMAGES: usize = 3;
/// The largest reference image, in bytes.
pub const MAX_DELEGATE_IMAGE_BYTES: u64 = 8 * 1024 * 1024;

/// The tools the delegate is offered, and no others.
pub const DELEGATE_3D_TOOLS: &[&str] = &[
    "fs_list_dir",
    "fs_read_text",
    "fs_read_image",
    "code_grep",
    "code_glob",
    "fs_write_text",
    "fs_edit_text",
    "check_3d",
];

pub const NO_DELEGATE: &str = "No 3D delegate model is set. Set one in Settings → Code → Helpers → 3D, or for this session under Extras.";

/// Round caps (Settings → Code → Helpers → 3D), as `delegateConfig.ts`.
pub const DELEGATE_3D_DEFAULT_ROUNDS: u32 = 80;
pub const MIN_DELEGATE_ROUNDS: u32 = 5;
pub const MAX_DELEGATE_ROUNDS: u32 = 500;

// ---------------------------------------------------------------------------
// Settings.
// ---------------------------------------------------------------------------

/// The 3D delegate's settings: its model and the caps on one call.
#[derive(Clone, Debug, PartialEq)]
pub struct Delegate3dConfig {
    /// The delegate's model; `None` means none, so `delegate_3d` is not offered.
    pub backend: Option<BackendOverride>,
    /// The most model rounds one call takes.
    pub max_rounds: u32,
    /// The most one call may spend in USD; `None` for no limit.
    pub max_cost_usd: Option<f64>,
}

fn non_empty(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
}

/// A stored backend, or `None` when it lacks a server or a model. Each
/// other field is kept only when it is well formed.
fn parse_backend(raw: &Value) -> Option<BackendOverride> {
    let obj = raw.as_object()?;
    Some(BackendOverride {
        base_url: non_empty(obj.get("baseUrl"))?,
        model_id: Some(non_empty(obj.get("modelId"))?),
        api_key: non_empty(obj.get("apiKey")),
        api_key_id: non_empty(obj.get("apiKeyId")),
        context_size: obj
            .get("contextSize")
            .and_then(Value::as_u64)
            .filter(|n| *n > 0)
            .and_then(|n| u32::try_from(n).ok()),
        vision_supported: obj.get("visionSupported").and_then(Value::as_bool),
        discovered: obj
            .get("discovered")
            .filter(|d| d.is_object())
            .and_then(|d| serde_json::from_value(d.clone()).ok()),
    })
}

/// A round cap: a whole number within the bounds; the default otherwise.
pub fn clamp_delegate_rounds(raw: Option<&Value>) -> u32 {
    match raw.and_then(Value::as_f64).filter(|n| n.is_finite()) {
        Some(n) => {
            (n.round() as i64).clamp(MIN_DELEGATE_ROUNDS as i64, MAX_DELEGATE_ROUNDS as i64) as u32
        }
        None => DELEGATE_3D_DEFAULT_ROUNDS,
    }
}

/// Whatever is stored (absent, old or hand-edited), as a config.
pub fn parse_delegate_3d_config(raw: Option<&Value>) -> Delegate3dConfig {
    let empty = Map::new();
    let r = raw.and_then(Value::as_object).unwrap_or(&empty);
    Delegate3dConfig {
        backend: r.get("backend").and_then(parse_backend),
        max_rounds: clamp_delegate_rounds(r.get("maxRounds")),
        max_cost_usd: r
            .get("maxCostUsd")
            .and_then(Value::as_f64)
            .filter(|c| c.is_finite() && *c > 0.0),
    }
}

/// A session's own delegate model from its helper settings (JSON): a model,
/// `Some(None)` for none in this session, or `None` when it follows Settings.
pub fn session_delegate_backend(helper_config: Option<&str>) -> Option<Option<BackendOverride>> {
    let parsed: Value = serde_json::from_str(helper_config?).ok()?;
    let entry = parsed.get("3d")?.as_object()?;
    let backend = entry.get("backend")?;
    Some(parse_backend(backend))
}

/// The 3D delegate's settings for `session_id` (a subtask's are its
/// parent's): Settings', with the session's own model in place of the
/// Settings one when it names one. The caps always come from Settings.
pub fn delegate_3d_config(
    db: &crate::db::InstanceDb,
    user: &crate::db::UserDb,
    session_id: &str,
) -> Delegate3dConfig {
    let key = "codeHelperConfig";
    let stored = get_section_value(db, section_for_app_key(key))
        .ok()
        .flatten()
        .and_then(|s| s.get(key).and_then(|c| c.get("3d")).cloned());
    let mut config = parse_delegate_3d_config(stored.as_ref());
    let session_id = crate::code::subtasks::subtask_parent(session_id).unwrap_or(session_id);
    let own = user
        .load_code_session(session_id)
        .ok()
        .and_then(|row| session_delegate_backend(row.helper_config.as_deref()));
    if let Some(own) = own {
        config.backend = own;
    }
    config
}

/// The delegate's model when a Code turn of `session_id` is offered
/// `delegate_3d`: the 3D helper on (Settings → Code → Helpers, or the
/// session's own helpers), a delegate model set, and a session that may
/// write. `None` when it isn't offered.
pub fn offered_backend(
    db: &crate::db::InstanceDb,
    user: &crate::db::UserDb,
    session_id: &str,
    read_only: bool,
) -> Option<BackendOverride> {
    if read_only || crate::code::subtasks::subtask_parent(session_id).is_some() {
        return None;
    }
    let chosen = crate::tools::settings_gates::session_helpers(user, session_id);
    let off = crate::tools::settings_gates::code_helpers_switched_off(
        db,
        Some(user),
        chosen.as_deref(),
        |_| false,
    );
    if off.contains(&DELEGATE_3D) {
        return None;
    }
    delegate_3d_config(db, user, session_id).backend
}

/// What a model is called in the prompt: "model · OpenRouter" or "model ·
/// host" (`overrideModelLabel`).
pub fn model_label(backend: &BackendOverride) -> String {
    let model = backend
        .model_id
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .unwrap_or("default");
    let url = backend.base_url.trim();
    let kind = if url.contains("openrouter.ai") {
        "OpenRouter".to_string()
    } else {
        url.split("://")
            .nth(1)
            .unwrap_or(url)
            .split('/')
            .next()
            .unwrap_or(url)
            .to_string()
    };
    format!("{model} · {kind}")
}

/// The Code prompt's TOOLS line for `delegate_3d`, naming its model.
pub fn delegate_3d_prompt_line(backend: &BackendOverride) -> String {
    format!(
        "- delegate_3d — hand a new 3D asset, or a change to one it made, to {}; describe it fully. Pass a .glb path to export a GLB, or a .js/.mjs path for a native Three.js module (no GLB written). It runs in the background and its report comes to you in a new turn, so do not pass wait just to see or tell the user the result; pass it only when a step in this turn uses the finished asset, such as placing it in a scene. Use check_3d yourself to look at or measure an asset (or inspect native Three.js code with glb: false), not to build one.",
        model_label(backend)
    )
}

// ---------------------------------------------------------------------------
// Files, label and prompts.
// ---------------------------------------------------------------------------

/// The files one call may write (three for a GLB, two for native Three.js).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Delegate3dFiles {
    /// The build / Three.js module, `<stem>.js` or `<stem>.mjs`.
    pub module: String,
    /// The animation module, `<stem>.anim.js` or `<stem>.anim.mjs`.
    pub anim: String,
    /// The GLB, or `None` for native Three.js (no .glb written).
    pub glb: Option<String>,
}

impl Delegate3dFiles {
    /// All the files the call owns.
    pub fn owned(&self) -> Vec<String> {
        let mut out = vec![self.module.clone(), self.anim.clone()];
        out.extend(self.glb.clone());
        out
    }
}

fn file_name_is_bare(path: &str, ext_len: usize) -> bool {
    let stem = &path[..path.len() - ext_len];
    stem.is_empty() || stem.ends_with('/') || stem.ends_with('\\')
}

/// The files for a `.glb` or `.js`/`.mjs` path; `None` otherwise.
pub fn delegate_3d_files(path: &str) -> Option<Delegate3dFiles> {
    let target = path.trim();
    let lower = target.to_ascii_lowercase();
    if lower.ends_with(".glb") {
        if file_name_is_bare(target, 4) {
            return None;
        }
        let stem = &target[..target.len() - 4];
        return Some(Delegate3dFiles {
            module: format!("{stem}.js"),
            anim: format!("{stem}.anim.js"),
            glb: Some(target.to_string()),
        });
    }
    let ext_len = if lower.ends_with(".mjs") {
        4
    } else if lower.ends_with(".js") {
        3
    } else {
        return None;
    };
    if file_name_is_bare(target, ext_len) {
        return None;
    }
    let stem = &target[..target.len() - ext_len];
    let ext = &target[target.len() - ext_len + 1..];
    Some(Delegate3dFiles {
        module: target.to_string(),
        anim: format!("{stem}.anim.{ext}"),
        glb: None,
    })
}

/// The label shown for a call: the model's, else "3D: <file name>".
pub fn delegate_3d_label(args: &Value) -> String {
    let label = args
        .get("label")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if !label.is_empty() {
        return label.to_string();
    }
    let path = args
        .get("path")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    let name = path.rsplit(['/', '\\']).next().unwrap_or("");
    format!("3D: {}", if name.is_empty() { "asset" } else { name })
}

/// The delegate's whole system prompt.
pub fn delegate_3d_system_prompt(native: bool) -> String {
    let chars = "4,000";
    debug_assert_eq!(SUBTASK_REPORT_CHARS, 4000);
    let intro = if native {
        "You make one native Three.js 3D asset, the one the task describes: a Three.js module checked with `check_3d` (`glb: false`), with no .glb written. Another agent handed you the task; it sees only your report."
    } else {
        "You make one 3D asset, the one the task describes: a Three.js build module, checked with `check_3d`, which also writes the .glb. Another agent handed you the task; it sees only your report."
    };
    let check_line = if native {
        "- check_3d — run the module (and anim module) with `glb: false`, inspect the live Three.js Object3D directly and show you the render sheet."
    } else {
        "- check_3d — build the module (and anim module), check it, write the .glb and show you the render sheet."
    };
    let write_rule = if native {
        "You may write only two files: your Three.js module and your animation module, named in the first message. Any other write is refused."
    } else {
        "You may write only three files: your build module, your animation module and the .glb, named in the first message. Any other write is refused."
    };
    let module_section: Vec<String> = if native {
        [
            "The Three.js module:",
            "- May either `import * as THREE from 'three'` (plus bundled addons and relative project files) or `export default function build(THREE, kit)`.",
            "- Returns an Object3D or `{ object, animations }` (or exports a named function passed as `export`).",
            "- Native Three.js materials and objects (ShaderMaterial, MeshToonMaterial, Points, Lines, InstancedMesh, etc.) are supported; no glTF export or validation runs.",
            "- Units are metres, y is up, the front faces +z, the feet stand on y = 0.",
            "- Name every mesh.",
            "- kit.texture takes a PNG already in the project; you write no textures.",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect()
    } else {
        let mut lines = vec!["The build module:".to_string()];
        lines.extend(build_module_rules(true));
        lines.push(
            "- kit.texture takes a PNG already in the project; you write no textures.".into(),
        );
        lines
    };
    let first_check = if native {
        "- Run `check_3d` with `glb: false` as soon as the module builds: write a rough first version, check it, then add detail."
    } else {
        "- Run `check_3d` as soon as the module builds: write a rough first version, check it, then add detail."
    };
    let how_check = "- Run `check_3d` after every change, and look at the sheet: the shape, proportions and colours must match the task. Check each clip with clip: <name>.";
    let mut lines: Vec<String> = vec![
        intro.into(),
        String::new(),
        "Tools:".into(),
        "- fs_list_dir, fs_read_text, fs_read_image, code_grep, code_glob — look at the project: how the asset will be used, its scale, other models and textures. Paths are relative to the project folder.".into(),
        "- fs_write_text, fs_edit_text — write your modules.".into(),
        check_line.into(),
        String::new(),
        write_rule.into(),
        String::new(),
    ];
    lines.extend(module_section);
    lines.push(String::new());
    lines.push(format!("Rig, for an asset that moves: {RIG_RULE}"));
    lines.push(String::new());
    lines.push(
        "The animation module, only when the task asks for clips or motion (a still asset has none: write no animation module):"
            .into(),
    );
    lines.extend(ANIM_MODULE_RULES.iter().map(|s| s.to_string()));
    lines.extend(CLIP_MOTION_RULES.iter().map(|s| s.to_string()));
    lines.push(
        "- Keep clips in the animation module, not in the build module, and pass it to check_3d as anim.".into(),
    );
    lines.push(String::new());
    lines.push("How to work:".into());
    lines.push(first_check.into());
    lines.push(how_check.into());
    lines.push("- From the second check on, the report says what changed since the last one. \"Nothing changed since the last check\" means your edit did not change the asset: read the file before checking again.".into());
    lines
        .push("- You are done when `check_3d` reports no errors and the asset looks right.".into());
    lines.push("- Nobody will answer questions: decide, and say what you assumed.".into());
    lines.push(String::new());
    lines.push("Report:".into());
    lines.push(format!("Your final answer is the report. At most {chars} characters: the files written, the size, the named parts, the clips, any problems left, and what you assumed."));
    lines.join("\n")
}

/// The delegate's one opening message: the task, its files, and what exists.
pub fn delegate_3d_first_message(
    files: &Delegate3dFiles,
    task: &str,
    existing: (bool, bool),
    image_paths: &[String],
) -> String {
    let exists =
        |file: &str| format!("{file} exists: read it and change it rather than starting again.");
    let mut lines = vec![
        task.trim().to_string(),
        String::new(),
        "Files:".to_string(),
        format!(
            "- {}: {}",
            if files.glb.is_some() {
                "Build module"
            } else {
                "Three.js module"
            },
            files.module
        ),
        format!(
            "- Animation module, only if the task asks for clips: {}",
            files.anim
        ),
    ];
    match &files.glb {
        Some(glb) => lines.push(format!("- GLB: {glb}")),
        None => {
            lines.push("- Mode: native Three.js (no .glb — pass glb: false to check_3d).".into())
        }
    }
    if existing.0 {
        lines.push(String::new());
        lines.push(exists(&files.module));
    }
    if existing.1 {
        lines.push(String::new());
        lines.push(exists(&files.anim));
    }
    if !image_paths.is_empty() {
        lines.push(String::new());
        lines.push("Reference images (attached):".into());
        lines.extend(image_paths.iter().map(|p| format!("- {p}")));
    }
    lines.join("\n")
}

/// The message for the last call, with no tools, once a cap has stopped it.
pub fn delegate_3d_final_report(cost: bool) -> String {
    format!(
        "You've reached this call's {} limit. Stop working and give your report now: what is built, what the last check said, and what is left.",
        if cost { "cost" } else { "round" }
    )
}

/// The cap messages, for the delegate's turn.
pub fn delegate_3d_cap_prompts() -> CapPrompts {
    CapPrompts {
        rounds: delegate_3d_final_report(false),
        cost: delegate_3d_final_report(true),
    }
}

// ---------------------------------------------------------------------------
// The final check.
// ---------------------------------------------------------------------------

/// Whether a call is done, decided in code: the same build and check as
/// `check_3d`, on the files on disk, so the delegate's own steps can't get
/// round it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FinalCheck3d {
    /// The report has no error lines.
    pub ok: bool,
    /// The check's report, or why there was none.
    pub text: String,
    /// The error lines; empty when `ok`.
    pub problems: Vec<String>,
    /// The render sheet, when one was drawn.
    pub png: Option<String>,
}

pub const MODULE_NEVER_WRITTEN: &str = "The module was never written.";

impl FinalCheck3d {
    fn failed(why: &str) -> Self {
        Self {
            ok: false,
            text: why.to_string(),
            problems: vec![format!("- {why}")],
            png: None,
        }
    }
}

/// The `check_3d` options that change what the GLB is or how its clips are
/// judged. The final check keeps the delegate's own, so it neither undoes a
/// scaled, grounded GLB nor fails a clip the delegate marked airborne. `clip`
/// and `view` only pick what the sheet shows, and are left out.
const KEPT_OPTIONS: &[&str] = &[
    "height",
    "ground",
    "clips",
    "max_triangles",
    "spec_height",
    "export",
];

fn same_path(a: Option<&Value>, b: &str) -> bool {
    let norm = |s: &str| {
        let s = s.trim().replace('\\', "/");
        let mut t = s.as_str();
        while let Some(rest) = t.strip_prefix("./") {
            t = rest;
        }
        t.to_string()
    };
    a.and_then(Value::as_str)
        .is_some_and(|a| norm(a) == b.replace('\\', "/"))
}

/// The kept options of the delegate's last `check_3d` call on `module`; empty
/// when it made none.
pub fn last_check_options(steps: &[PersistedToolStep], module: &str) -> Map<String, Value> {
    let last = steps.iter().rev().find(|s| {
        s.tool_name == "check_3d" && same_path(s.args.as_ref().and_then(|a| a.get("path")), module)
    });
    let Some(args) = last.and_then(|s| s.args.as_ref()) else {
        return Map::new();
    };
    KEPT_OPTIONS
        .iter()
        .filter_map(|k| {
            args.get(*k)
                .filter(|v| !v.is_null())
                .map(|v| (k.to_string(), v.clone()))
        })
        .collect()
}

/// The final check's `check_3d` arguments: the delegate's own `options`,
/// the module, the animation module when there is one, and the .glb to
/// write (or `glb: false`, without `height` and `ground`, for native).
pub fn final_check_args(
    files: &Delegate3dFiles,
    options: &Map<String, Value>,
    anim_exists: bool,
) -> Value {
    let mut args = options.clone();
    if files.glb.is_none() {
        args.remove("height");
        args.remove("ground");
    }
    args.insert("path".into(), files.module.clone().into());
    if anim_exists {
        args.insert("anim".into(), files.anim.clone().into());
    }
    match &files.glb {
        Some(glb) => {
            args.insert("out".into(), glb.clone().into());
        }
        None => {
            args.insert("glb".into(), false.into());
        }
    }
    Value::Object(args)
}

/// A `check_3d` call with `verdict: true`'s answer, as a final check.
pub fn final_check_of(out: &ToolOutput) -> FinalCheck3d {
    let parsed: Option<Value> = (!out.is_error)
        .then(|| serde_json::from_str(&out.content).ok())
        .flatten();
    let Some(v) = parsed.filter(|v| v.get("text").is_some()) else {
        // The window's error is `{"error": …}`; the app's, `Error: …`.
        let error = serde_json::from_str::<Value>(&out.content)
            .ok()
            .and_then(|v| v.get("error").and_then(Value::as_str).map(String::from));
        let content = error.unwrap_or_else(|| out.content.clone());
        let why = content.trim().trim_start_matches("Error: ");
        return FinalCheck3d::failed(if why.is_empty() {
            "check_3d gave no report."
        } else {
            why
        });
    };
    let problems: Vec<String> = v
        .get("problems")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(String::from)
                .collect()
        })
        .unwrap_or_default();
    FinalCheck3d {
        ok: v.get("ok").and_then(Value::as_bool).unwrap_or(false) && problems.is_empty(),
        text: v
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        problems,
        png: v
            .get("png")
            .and_then(Value::as_str)
            .filter(|p| p.starts_with("data:image/"))
            .map(String::from),
    }
}

/// The nudge for a failing final check, or `None` when it passes.
pub fn delegate_3d_nudge(check: &FinalCheck3d) -> Option<String> {
    (!check.ok).then(|| {
        format!(
            "The final check still fails:\n{}\nFix them, run check_3d, then give your report.",
            check.problems.join("\n")
        )
    })
}

// ---------------------------------------------------------------------------
// The result.
// ---------------------------------------------------------------------------

/// How a delegate run ended.
#[derive(Clone, Debug, PartialEq)]
pub enum Delegate3dOutcome {
    /// `limit`: it stopped at its round or cost limit, not because it was done.
    Done {
        report: String,
        limit: Option<Delegate3dLimit>,
    },
    Stopped {
        report: String,
    },
    Failed {
        error: String,
    },
}

/// A limit from Settings → Code → Helpers → 3D that a run stopped at.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Delegate3dLimit {
    Rounds(u32),
    /// In USD.
    Cost(f64),
}

impl Delegate3dLimit {
    /// The limit a turn that stopped for `stop_reason` reached, if any.
    fn of(stop_reason: Option<&str>, config: &Delegate3dConfig) -> Option<Self> {
        match stop_reason {
            Some("cost_cap") => config.max_cost_usd.map(Self::Cost),
            Some("max_iterations") => Some(Self::Rounds(config.max_rounds)),
            _ => None,
        }
    }

    fn describe(self) -> String {
        match self {
            Self::Rounds(n) => format!("round limit of {n}"),
            Self::Cost(usd) => format!("cost limit of ${usd}"),
        }
    }
}

/// What its calls cost and used.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Delegate3dUsage {
    /// USD; `None` when no call reported a cost.
    pub cost_usd: Option<f64>,
    pub tokens: u64,
}

/// `$0.42`, or `<$0.01` for a cost under a cent (`formatCost`).
pub fn format_cost(usd: f64) -> String {
    if usd > 0.0 && usd < 0.01 {
        "<$0.01".into()
    } else {
        format!("${usd:.2}")
    }
}

/// `950`, `12.3K`, `4M` (`formatTokens`).
pub fn format_tokens(n: u64) -> String {
    let short = |v: f64| {
        let s = if v < 10.0 {
            format!("{v:.1}")
        } else {
            format!("{v:.0}")
        };
        s.strip_suffix(".0").map(String::from).unwrap_or(s)
    };
    if n < 1000 {
        n.to_string()
    } else if n < 1_000_000 {
        format!("{}K", short(n as f64 / 1000.0))
    } else {
        format!("{}M", short(n as f64 / 1_000_000.0))
    }
}

/// What the parent is told once the delegate ends.
pub fn delegate_3d_result_text(
    label: &str,
    outcome: &Delegate3dOutcome,
    calls: usize,
    check: &FinalCheck3d,
    written: &[String],
    usage: Delegate3dUsage,
) -> String {
    let word = match outcome {
        Delegate3dOutcome::Done { .. } => "done",
        Delegate3dOutcome::Stopped { .. } => "stopped",
        Delegate3dOutcome::Failed { .. } => "failed",
    };
    let head = format!(
        "3D delegate \"{label}\" ({word}, {calls} tool call{})",
        if calls == 1 { "" } else { "s" }
    );
    let body = match outcome {
        Delegate3dOutcome::Done { report, limit } => format!(
            "{head}:{}\n\n{}",
            // Said outright: otherwise the agent takes an unfinished asset
            // for a failed call and starts another, so a limit per asset
            // becomes one per call.
            limit.map_or(String::new(), |limit| format!(
                " it reached its {} (Settings → Code → Helpers → 3D) before it finished. \
                 Do not call delegate_3d again for this asset unless the user asks: tell \
                 them what it got done.",
                limit.describe()
            )),
            if report.is_empty() {
                "(It gave no report.)"
            } else {
                report
            }
        ),
        // Only the user stops a delegate: its card's Stop, or the turn's,
        // after which no agent reads this.
        Delegate3dOutcome::Stopped { report } => format!(
            "{head}: the user stopped it; do not start it again.{}",
            if report.is_empty() {
                String::new()
            } else {
                format!("\n\nWhat it had so far:\n{report}")
            }
        ),
        Delegate3dOutcome::Failed { error } => format!("{head}: {error}"),
    };
    let verdict = if check.ok {
        "Final check: clean.".to_string()
    } else {
        format!("Final check: errors remain:\n{}", check.problems.join("\n"))
    };
    let files = format!(
        "Files: {}.",
        if written.is_empty() {
            "none written".to_string()
        } else {
            written.join(", ")
        }
    );
    let cost = match usage.cost_usd {
        Some(usd) => format!(
            "Cost: {} ({} tokens).",
            format_cost(usd),
            format_tokens(usage.tokens)
        ),
        None if usage.tokens > 0 => format!("Tokens: {}.", format_tokens(usage.tokens)),
        None => String::new(),
    };
    let mut parts = vec![body, String::new(), verdict, files];
    if !cost.is_empty() {
        parts.push(cost);
    }
    parts.join("\n")
}

// ---------------------------------------------------------------------------
// The call.
// ---------------------------------------------------------------------------

/// Why this call can't start, or `None` when it can (its arguments come
/// after).
pub fn refusal(ctx: &ToolExecContext, config: &Delegate3dConfig) -> Option<String> {
    if crate::code::subtasks::subtask_parent(&ctx.session_id).is_some() {
        return Some("A subtask cannot start subtasks of its own.".into());
    }
    if ctx.profile != crate::tools::ToolModeProfile::Code {
        return Some("delegate_3d works only in a Code session.".into());
    }
    if ctx.workdir.is_none() {
        return Some("No project folder set.".into());
    }
    if ctx.read_only {
        return Some("This session is read-only: delegate_3d writes files.".into());
    }
    if config.backend.is_none() {
        return Some(NO_DELEGATE.into());
    }
    None
}

/// The files, as project paths, or why `path` can't be used.
fn files_for(raw: Option<&Value>, folder: &str) -> Result<Delegate3dFiles, String> {
    let path = raw.and_then(Value::as_str).map(str::trim).unwrap_or("");
    let bad = "path must end in .glb (to export a GLB) or .js/.mjs (for a native Three.js module).";
    let lower = path.to_ascii_lowercase();
    if !(lower.ends_with(".glb") || lower.ends_with(".js") || lower.ends_with(".mjs")) {
        return Err(bad.into());
    }
    let key = project_key(path, folder).ok_or("path must be inside the project folder.")?;
    delegate_3d_files(&key).ok_or_else(|| bad.into())
}

/// Why `files` can't be handed out now: a running delegate holds one.
fn busy_with(folder: &str, files: &Delegate3dFiles) -> Option<String> {
    files.owned().iter().find_map(|path| {
        holding(folder, path).map(|label| format!(
            "The 3D delegate \"{label}\" is still working on {path}. Wait for its report, then call again with the same path to change the asset."
        ))
    })
}

fn file_in(workdir: &Path, rel: &str) -> Option<PathBuf> {
    crate::tools::native::fs::resolve_path(rel, Some(workdir)).ok()
}

fn exists(workdir: &Path, rel: &str) -> bool {
    file_in(workdir, rel).is_some_and(|p| p.is_file())
}

/// Why `files` can't be the delegate's, or `None`: a module path that
/// already holds a file with no default export is some other script (a
/// game's `player.js` beside `player.glb`), not a build module to edit.
fn not_build_modules(workdir: &Path, files: &Delegate3dFiles) -> Option<String> {
    files.glb.as_ref()?;
    for path in [&files.module, &files.anim] {
        let Some(file) = file_in(workdir, path).filter(|p| p.is_file()) else {
            continue;
        };
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        if !has_default_export(&text) {
            return Some(format!(
                "{path} already exists and is not a build or animation module (it has no export default). Pick another name for the .glb, so the delegate's modules don't replace it."
            ));
        }
    }
    None
}

/// Whether `text` has `export default` (`/\bexport\s+default\b/`).
fn has_default_export(text: &str) -> bool {
    let bytes = text.as_bytes();
    let word = |i: usize| i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_');
    let mut from = 0;
    while let Some(at) = text[from..].find("export") {
        let start = from + at;
        let end = start + "export".len();
        from = end;
        if start > 0 && word(start - 1) {
            continue;
        }
        let rest = &text[end..];
        let trimmed = rest.trim_start();
        if trimmed.len() == rest.len() {
            continue;
        }
        if let Some(after) = trimmed.strip_prefix("default") {
            if !after
                .bytes()
                .next()
                .is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_')
            {
                return true;
            }
        }
    }
    false
}

/// A reference image, read for the first message.
#[derive(Clone, Debug)]
pub struct RefImage {
    pub path: String,
    pub data_url: String,
}

/// The reference images as data URLs, or why one can't be used.
fn load_images(raw: Option<&Value>, workdir: &Path, folder: &str) -> Result<Vec<RefImage>, String> {
    let Some(raw) = raw.filter(|v| !v.is_null()) else {
        return Ok(Vec::new());
    };
    let list = raw
        .as_array()
        .filter(|a| {
            a.iter()
                .all(|p| p.as_str().is_some_and(|s| !s.trim().is_empty()))
        })
        .ok_or("images must be a list of file paths.")?;
    if list.len() > MAX_DELEGATE_IMAGES {
        return Err(format!("Pass at most {MAX_DELEGATE_IMAGES} images."));
    }
    let mut out = Vec::new();
    for p in list.iter().filter_map(Value::as_str) {
        let p = p.trim();
        let Some(path) = project_key(p, folder) else {
            return Err(format!("{p}: images must be inside the project folder."));
        };
        let lower = path.to_ascii_lowercase();
        let mime = if lower.ends_with(".png") {
            "image/png"
        } else if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
            "image/jpeg"
        } else if lower.ends_with(".webp") {
            "image/webp"
        } else {
            return Err(format!("{path}: images must be PNG, JPEG or WebP."));
        };
        let file = file_in(workdir, &path).ok_or_else(|| format!("Could not read {path}."))?;
        let size = std::fs::metadata(&file)
            .map_err(|e| format!("Could not read {path}: {e}"))?
            .len();
        if size > MAX_DELEGATE_IMAGE_BYTES {
            return Err(format!("{path} is over 8 MB."));
        }
        let bytes = std::fs::read(&file).map_err(|e| format!("Could not read {path}: {e}"))?;
        let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
        out.push(RefImage {
            path,
            data_url: format!("data:{mime};base64,{b64}"),
        });
    }
    Ok(out)
}

/// The opening message: its text, and its pictures when its model sees them.
pub fn first_message(text: String, images: &[RefImage], vision: bool) -> ChatMessage {
    if images.is_empty() {
        return ChatMessage::user(text);
    }
    if !vision {
        let paths: Vec<&str> = images.iter().map(|i| i.path.as_str()).collect();
        return ChatMessage::user(format!(
            "{text}\n\nReference images, not attached because this model can't see images: {}.",
            paths.join(", ")
        ));
    }
    let mut parts = vec![MessageContentPart::Text { text }];
    parts.extend(images.iter().map(|i| MessageContentPart::ImageUrl {
        image_url: ImageUrlPart {
            url: i.data_url.clone(),
        },
    }));
    ChatMessage::user(MessageContent::Parts(parts))
}

/// The tools the window hosts for the parent's turn, as the delegate's: only
/// `check_3d`, run as the parent's session, whose context the window has.
struct ParentSessionTools {
    inner: Arc<dyn ExternalToolDelegate>,
    parent: String,
}

#[async_trait]
impl ExternalToolDelegate for ParentSessionTools {
    fn supports(&self, tool_name: &str) -> bool {
        tool_name == "check_3d" && self.inner.supports(tool_name)
    }

    fn hosted_definitions(&self) -> Vec<ToolDefinition> {
        self.inner
            .hosted_definitions()
            .into_iter()
            .filter(|d| d.function.name == "check_3d")
            .collect()
    }

    async fn execute(
        &self,
        _session_id: &str,
        tool_name: &str,
        args: Value,
        cancel: CancellationToken,
    ) -> Result<ToolOutput, String> {
        self.inner
            .execute(&self.parent, tool_name, args, cancel)
            .await
    }
}

/// Run the final check on the files on disk, where the parent's own
/// `check_3d` runs: the window that hosts the parent's turn, else the app's
/// (the main window, or a headless browser).
async fn final_check(job: &Job, options: &Map<String, Value>) -> FinalCheck3d {
    let (workdir, files) = (&job.prep.workdir, &job.prep.files);
    if !exists(workdir, &files.module) {
        return FinalCheck3d::failed(MODULE_NEVER_WRITTEN);
    }
    let mut args = final_check_args(files, options, exists(workdir, &files.anim));
    args["verdict"] = true.into();
    // Stopped by nothing: what the delegate left is checked even after a stop.
    let cancel = CancellationToken::new();
    let hosted = job
        .check_external
        .as_ref()
        .filter(|ext| ext.hosts("check_3d") || ext.supports("check_3d"));
    let out = match hosted {
        Some(ext) => ext
            .execute(&job.parent, "check_3d", args, cancel)
            .await
            .unwrap_or_else(ToolOutput::err),
        None => {
            if !job.core.tools.has_tool("check_3d") {
                return FinalCheck3d::failed(
                    "check_3d needs the Haruspex window open, or a Chromium-family browser installed.",
                );
            }
            let ctx = ToolExecContext {
                session_id: job.parent.clone(),
                turn_id: job.parent_turn.clone(),
                profile: crate::tools::ToolModeProfile::Code,
                pty_session: None,
                deep_research: false,
                read_only: false,
                workdir: Some(workdir.clone()),
                db: Some(job.core.db.clone()),
                user_db: None,
                user_paths: None,
                bus: job.core.events.clone(),
                redactor: job.core.redactor.clone(),
                screen: job.core.screen.clone(),
                interaction: job.interaction.clone(),
                external: job.check_external.clone(),
                cancel,
                user_images: Vec::new(),
                user_audio: Vec::new(),
                skills: None,
                descriptor: None,
            };
            job.core.tools.execute("check_3d", args, &ctx).await
        }
    };
    final_check_of(&out)
}

/// Everything a run needs once its arguments are checked.
struct Prepared {
    files: Delegate3dFiles,
    task: String,
    images: Vec<RefImage>,
    config: Delegate3dConfig,
    backend: BackendOverride,
    workdir: PathBuf,
    folder: String,
}

fn prepare(core: &HaruspexCore, args: &Value, ctx: &ToolExecContext) -> Result<Prepared, String> {
    let user = ctx
        .user_db
        .as_ref()
        .ok_or("delegate_3d runs only in a user's turn.")?;
    let config = delegate_3d_config(&core.db, user, &ctx.session_id);
    if let Some(why) = refusal(ctx, &config) {
        return Err(why);
    }
    let workdir = ctx.workdir.clone().ok_or("No project folder set.")?;
    let folder = workdir.to_string_lossy().to_string();
    let files = files_for(args.get("path"), &folder)?;
    let task = args
        .get("task")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    if task.is_empty() {
        return Err("delegate_3d requires a task.".into());
    }
    let images = load_images(args.get("images"), &workdir, &folder)?;
    let backend = config.backend.clone().ok_or(NO_DELEGATE)?;
    if let Some(busy) = busy_with(&folder, &files) {
        return Err(busy);
    }
    if let Some(foreign) = not_build_modules(&workdir, &files) {
        return Err(foreign);
    }
    Ok(Prepared {
        files,
        task,
        images,
        config,
        backend,
        workdir,
        folder,
    })
}

/// What the agent is told when the delegate starts in the background.
pub fn delegate_3d_started_text(label: &str, target: &str) -> String {
    format!(
        "The 3D delegate is working on \"{label}\" ({target}) in the background. Its report, with the final check, comes to you in a new turn when it finishes. Do not build this asset yourself, and do not write to its files meanwhile. Tell the user it has started, then carry on with other work or end your turn."
    )
}

/// One delegate call, with everything it needs to run on its own.
struct Job {
    core: Arc<HaruspexCore>,
    /// The parent's session and turn.
    parent: String,
    parent_turn: String,
    /// The delegate's own session.
    session: String,
    label: String,
    prep: Prepared,
    card: Arc<CardPublisher>,
    stop: CancellationToken,
    /// The parent's user, for anything the delegate must ask.
    interaction: Arc<dyn InteractionDelegate>,
    /// What runs the delegate's own `check_3d`: the parent turn's window as
    /// the parent's session, in the foreground; the app's, in the background,
    /// where the turn that started it may be over.
    child_external: Option<Arc<dyn ExternalToolDelegate>>,
    /// What runs the final check, likewise.
    check_external: Option<Arc<dyn ExternalToolDelegate>>,
    /// The parent turn's write guard, in the foreground.
    guard: Option<Arc<crate::code_writes::TurnWriteGuard>>,
    background: bool,
}

/// What a finished call hands its parent.
struct JobEnd {
    text: String,
    done: bool,
    whole: Option<String>,
    png: Option<String>,
}

/// The tool: hand one asset to the 3D delegate. It runs in the background
/// unless the call asks to `wait`, and its report comes as a notification
/// turn; with `wait` the call returns the report.
pub async fn execute_delegate_3d(
    core: &Arc<HaruspexCore>,
    args: &Value,
    ctx: &ToolExecContext,
) -> ToolOutput {
    let prep = match prepare(core, args, ctx) {
        Ok(p) => p,
        Err(why) => return ToolOutput::err(format!("Error: {why}")),
    };
    if !take_turn_subtask(&ctx.turn_id) {
        return ToolOutput::err(format!(
            "Error: This turn has already started {SUBTASKS_PER_TURN} subtasks, the most it may. Do the rest yourself."
        ));
    }
    // A job's turn has no session to report back to: it waits.
    let background = args.get("wait").and_then(Value::as_bool) != Some(true)
        && !crate::code::subtasks::is_job_turn(&ctx.session_id);
    let label = delegate_3d_label(args);
    let session = subtask_session_id(&ctx.session_id);
    let id = crate::agent::iteration::current_tool_call_id().unwrap_or_else(|| session.clone());
    // Held from here until the run is over, however it ends.
    let hold = hold_files(&prep.folder, &prep.files.owned(), &label, &session);
    let card = Arc::new(CardPublisher {
        bus: ctx.bus.clone(),
        session_id: ctx.session_id.clone(),
        turn_id: ctx.turn_id.clone(),
        card: Mutex::new(SubtaskCard {
            id: id.clone(),
            session: session.clone(),
            label: label.clone(),
            task: prep.task.clone(),
            mode: "write".into(),
            status: "queued".into(),
            report: None,
            error: None,
            started_at: None,
            ended_at: None,
            apply: None,
            background,
            notice: None,
            own_model: true,
            sheet: None,
        }),
    });
    card.update(|_| {});
    let target = prep.files.glb.clone().unwrap_or(prep.files.module.clone());
    let (stop, child_external, check_external, guard) = if background {
        // Its own stop: the turn's Stop leaves it running; its card's Stop,
        // or closing the session, ends it.
        let app = core.external_delegate();
        (CancellationToken::new(), app.clone(), app, None)
    } else {
        let parent = ctx.external.clone().map(|inner| {
            Arc::new(ParentSessionTools {
                inner,
                parent: ctx.session_id.clone(),
            }) as Arc<dyn ExternalToolDelegate>
        });
        (
            ctx.cancel.child_token(),
            parent,
            ctx.external.clone(),
            crate::agent::iteration::current_write_guard(),
        )
    };
    let job = Job {
        core: core.clone(),
        parent: ctx.session_id.clone(),
        parent_turn: ctx.turn_id.clone(),
        session,
        label: label.clone(),
        prep,
        card: card.clone(),
        stop,
        interaction: ctx.interaction.clone(),
        child_external,
        check_external,
        guard,
        background,
    };
    let _running = Running::register(&id, &ctx.session_id, job.stop.clone());
    if background {
        tokio::spawn(async move {
            let _running = _running;
            let _hold = hold;
            let end = run_job(job).await;
            card.update(|c| c.notice = Some(end.text));
        });
        return ToolOutput::ok(delegate_3d_started_text(&label, &target));
    }
    let end = run_job(job).await;
    drop(hold);
    if !end.done {
        return ToolOutput::err(end.text);
    }
    let mut out = match end.png {
        Some(png) => ToolOutput::with_picture(end.text, target, png),
        None => ToolOutput::ok(end.text),
    };
    if let Some(whole) = end.whole {
        out.keep_whole = Some(Box::new((format!("delegate_3d({label})"), whole)));
    }
    out
}

/// Run a delegate call from its slot to its end, keeping its card current.
async fn run_job(job: Job) -> JobEnd {
    let card = job.card.clone();
    let _slot = if job.background {
        let slots = crate::code::subtasks::background_slots(&job.parent);
        tokio::select! {
            permit = slots.acquire_owned() => permit.ok(),
            () = job.stop.cancelled() => {
                card.update(|c| {
                    c.status = "stopped".into();
                    c.ended_at = Some(crate::time_util::now_ms());
                });
                return JobEnd {
                    text: format!("3D delegate \"{}\" was stopped by the user before it started; do not start it again.", job.label),
                    done: false,
                    whole: None,
                    png: None,
                };
            }
        }
    } else {
        None
    };
    card.update(|c| {
        c.status = "running".into();
        c.started_at = Some(crate::time_util::now_ms());
    });
    let run = run_delegate(&job).await;
    let check = final_check(
        &job,
        &last_check_options(&run.steps, &job.prep.files.module),
    )
    .await;
    let written: Vec<String> = job
        .prep
        .files
        .owned()
        .into_iter()
        .filter(|f| exists(&job.prep.workdir, f))
        .collect();
    let (outcome, whole) = match run.end {
        RunEnd::Done(text, limit) => {
            let (report, whole) = cap_report(&text);
            (Delegate3dOutcome::Done { report, limit }, whole)
        }
        RunEnd::Stopped(text) => {
            let (report, whole) = cap_report(&text);
            (Delegate3dOutcome::Stopped { report }, whole)
        }
        RunEnd::Failed(error) => (Delegate3dOutcome::Failed { error }, None),
    };
    let text = delegate_3d_result_text(
        &job.label,
        &outcome,
        run.steps.len(),
        &check,
        &written,
        run.usage,
    );
    let ended = crate::time_util::now_ms();
    // The card is the user's: it shows the whole report.
    let shown = |report: &String| {
        let shown = whole.as_deref().unwrap_or(report);
        (!shown.is_empty()).then(|| shown.to_string())
    };
    card.update(|c| {
        c.ended_at = Some(ended);
        c.sheet = check.png.clone();
        match &outcome {
            Delegate3dOutcome::Done { report, .. } => {
                c.status = "done".into();
                c.report = shown(report);
            }
            Delegate3dOutcome::Stopped { report } => {
                c.status = "stopped".into();
                c.report = shown(report);
            }
            Delegate3dOutcome::Failed { error } => {
                c.status = "failed".into();
                c.error = Some(error.clone());
            }
        }
    });
    // A background report reaches the parent in a new turn, where nothing
    // keeps the whole: it stays cut.
    let (text, whole) = if job.background {
        (without_recall(&text), None)
    } else {
        (text, whole)
    };
    JobEnd {
        text,
        done: matches!(outcome, Delegate3dOutcome::Done { .. }),
        whole,
        png: check.png,
    }
}

enum RunEnd {
    /// Its report, and the limit it stopped at, if it did.
    Done(String, Option<Delegate3dLimit>),
    Stopped(String),
    Failed(String),
}

struct DelegateRun {
    end: RunEnd,
    steps: Vec<PersistedToolStep>,
    usage: Delegate3dUsage,
}

fn add_usage(usage: &mut Delegate3dUsage, result: &AgentTurnResult) {
    usage.tokens += result.spent_tokens;
    if let Some(usd) = result.spent_usd {
        usage.cost_usd = Some(usage.cost_usd.unwrap_or(0.0) + usd);
    }
}

/// Run the delegate to its report: one pass, and one more when its final
/// check fails and its caps leave room.
async fn run_delegate(job: &Job) -> DelegateRun {
    let (core, prep, stop) = (&job.core, &job.prep, &job.stop);
    let descriptor = crate::inference::resolve_override_from_db(
        &core.db,
        core.secrets.as_ref(),
        Some(&prep.backend),
    );
    let vision = descriptor.vision;
    let context_size = descriptor.context_size;
    let mut cfg = AgentTurnConfig::new(
        job.session.clone(),
        format!("delegate-3d-{}", uuid::Uuid::new_v4()),
        descriptor,
    );
    cfg.profile = crate::tools::ToolModeProfile::Code;
    cfg.read_only = false;
    cfg.workdir = Some(prep.workdir.clone());
    cfg.max_iterations = Some(prep.config.max_rounds);
    cfg.max_cost_usd = prep.config.max_cost_usd;
    cfg.cap_prompts = Some(delegate_3d_cap_prompts());
    cfg.tool_allowlist = Some(DELEGATE_3D_TOOLS.iter().map(|t| t.to_string()).collect());
    cfg.allowlist_keeps_hosted = true;
    cfg.writable_paths = Some(prep.files.owned());
    // Nobody is at a sub-agent to approve a call: no MCP tools.
    cfg.mcp_allowlist = Some(Default::default());
    // In the foreground its writes take the folder's lease and are saved for
    // Rewind with the parent turn's. In the background the turn may be over,
    // and a lease held for the whole run would keep the session's next turns
    // from writing: it writes only its own held files, with no lease.
    cfg.write_guard = job.guard.clone();
    // A delegate writes a whole module in one call: the global response cap
    // (8K by default) cuts that off, so it scales with the model's window.
    let inference = get_section_value(&core.db, crate::settings::SettingsSection::Inference)
        .ok()
        .flatten();
    cfg.max_response_tokens =
        crate::agent::response_room::scaled_response_cap(inference.as_ref(), context_size);

    let waiting_card = job.card.clone();
    let interaction: Arc<dyn InteractionDelegate> = Arc::new(WritingSubtask {
        parent: job.interaction.clone(),
        parent_session: job.parent.clone(),
        label: job.label.clone(),
        waiting: Arc::new(move |waiting| {
            waiting_card.update(|c| {
                c.status = if waiting { "approval" } else { "running" }.into();
            });
        }),
    });
    let external = job.child_external.clone();
    let existing = (
        exists(&prep.workdir, &prep.files.module),
        exists(&prep.workdir, &prep.files.anim),
    );
    let image_paths: Vec<String> = prep.images.iter().map(|i| i.path.clone()).collect();
    let text = delegate_3d_first_message(&prep.files, &prep.task, existing, &image_paths);
    let messages = vec![
        ChatMessage::system(delegate_3d_system_prompt(prep.files.glb.is_none())),
        first_message(text, &prep.images, vision),
    ];

    let mut usage = Delegate3dUsage::default();
    let first = core
        .run_agent_turn(
            cfg.clone(),
            messages,
            interaction.clone(),
            external.clone(),
            stop.clone(),
        )
        .await;
    let first = match first {
        Ok(r) => r,
        Err(_) if stop.is_cancelled() => {
            return DelegateRun {
                end: RunEnd::Stopped(String::new()),
                steps: Vec::new(),
                usage,
            }
        }
        Err(e) => {
            return DelegateRun {
                end: RunEnd::Failed(e.to_string()),
                steps: Vec::new(),
                usage,
            }
        }
    };
    add_usage(&mut usage, &first);
    let mut steps = first.tool_steps.clone();
    if stop.is_cancelled() {
        return DelegateRun {
            end: RunEnd::Stopped(first.final_answer),
            steps,
            usage,
        };
    }
    let limit = Delegate3dLimit::of(first.stop_reason.as_deref(), &prep.config);
    let capped = matches!(
        first.stop_reason.as_deref(),
        Some("max_iterations") | Some("cost_cap")
    );
    let rounds_left = prep.config.max_rounds.saturating_sub(first.iterations);
    let cost_left = prep
        .config
        .max_cost_usd
        .map(|max| max - usage.cost_usd.unwrap_or(0.0));
    if capped || rounds_left == 0 || cost_left.is_some_and(|left| left <= 0.0) {
        return DelegateRun {
            end: RunEnd::Done(first.final_answer, limit),
            steps,
            usage,
        };
    }
    let check = final_check(job, &last_check_options(&steps, &prep.files.module)).await;
    let Some(nudge) = delegate_3d_nudge(&check) else {
        return DelegateRun {
            end: RunEnd::Done(first.final_answer, None),
            steps,
            usage,
        };
    };
    let mut messages = first.messages;
    if !matches!(messages.last(), Some(m) if m.role == "assistant") {
        messages.push(ChatMessage::assistant(first.final_answer.clone()));
    }
    messages.push(ChatMessage::user(nudge));
    let mut again = cfg;
    again.turn_id = format!("{}-nudge", again.turn_id);
    again.max_iterations = Some(rounds_left);
    again.max_cost_usd = cost_left;
    let second = core
        .run_agent_turn(again, messages, interaction, external, stop.clone())
        .await;
    match second {
        Ok(r) => {
            add_usage(&mut usage, &r);
            steps.extend(r.tool_steps.clone());
            let end = if stop.is_cancelled() {
                RunEnd::Stopped(r.final_answer)
            } else {
                let limit = Delegate3dLimit::of(r.stop_reason.as_deref(), &prep.config);
                RunEnd::Done(r.final_answer, limit)
            };
            DelegateRun { end, steps, usage }
        }
        Err(_) if stop.is_cancelled() => DelegateRun {
            end: RunEnd::Stopped(first.final_answer),
            steps,
            usage,
        },
        Err(e) => DelegateRun {
            end: RunEnd::Failed(e.to_string()),
            steps,
            usage,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn files(module: &str, anim: &str, glb: Option<&str>) -> Delegate3dFiles {
        Delegate3dFiles {
            module: module.into(),
            anim: anim.into(),
            glb: glb.map(String::from),
        }
    }

    #[test]
    fn names_the_module_and_anim_module_beside_the_glb() {
        assert_eq!(
            delegate_3d_files("assets/goblin.glb"),
            Some(files(
                "assets/goblin.js",
                "assets/goblin.anim.js",
                Some("assets/goblin.glb")
            ))
        );
    }

    #[test]
    fn takes_js_and_mjs_paths_for_native_three_js() {
        assert_eq!(
            delegate_3d_files("src/models/hero.js"),
            Some(files("src/models/hero.js", "src/models/hero.anim.js", None))
        );
        assert_eq!(
            delegate_3d_files("src/models/hero.mjs"),
            Some(files(
                "src/models/hero.mjs",
                "src/models/hero.anim.mjs",
                None
            ))
        );
    }

    #[test]
    fn refuses_anything_but_glb_js_or_mjs() {
        for bad in ["assets/goblin.png", "assets/.glb", "assets/.js", ".mjs", ""] {
            assert_eq!(delegate_3d_files(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_label_is_the_models_else_the_file_name() {
        assert_eq!(delegate_3d_label(&json!({ "label": " Goblin " })), "Goblin");
        assert_eq!(
            delegate_3d_label(&json!({ "path": "assets/goblin.glb" })),
            "3D: goblin.glb"
        );
        assert_eq!(delegate_3d_label(&json!({})), "3D: asset");
    }

    #[test]
    fn the_prompt_says_in_order_its_job_tools_files_rules_loop_questions_and_report() {
        let prompt = delegate_3d_system_prompt(false);
        let order: Vec<usize> = [
            "You make one 3D asset",
            "Tools:",
            "You may write only three files",
            "`export default function build(THREE, kit)`",
            RIG_RULE,
            "`export default function animate(THREE, object, kit)`",
            "Keep clips in the animation module",
            "Run `check_3d` as soon as the module builds",
            "Run `check_3d` after every change, and look at the sheet",
            "Nothing changed since the last check",
            "You are done when `check_3d` reports no errors",
            "Nobody will answer questions: decide, and say what you assumed.",
            "At most 4,000 characters",
        ]
        .iter()
        .map(|s| prompt.find(s).unwrap_or_else(|| panic!("missing {s}")))
        .collect();
        let mut sorted = order.clone();
        sorted.sort_unstable();
        assert_eq!(order, sorted);
        for t in [
            "fs_read_text",
            "code_grep",
            "fs_write_text",
            "fs_edit_text",
            "check_3d",
        ] {
            assert!(prompt.contains(t), "{t}");
        }
        assert!(!prompt.contains("run_command"));
        assert!(!prompt.contains("delegate("));
        assert!(prompt.contains(
            "The animation module, only when the task asks for clips or motion (a still asset has none: write no animation module):"
        ));
    }

    #[test]
    fn the_native_prompt_says_glb_false_and_two_files() {
        let prompt = delegate_3d_system_prompt(true);
        assert!(prompt.contains("native Three.js"));
        assert!(prompt.contains("glb: false"));
        assert!(prompt.contains("Run `check_3d` with `glb: false` as soon as the module builds"));
        assert!(prompt.contains("You may write only two files"));
        assert!(prompt.contains("import * as THREE from 'three'"));
        assert!(!prompt.contains("You may write only three files"));
    }

    #[test]
    fn the_first_message_gives_the_task_then_the_files() {
        let f = files(
            "assets/goblin.js",
            "assets/goblin.anim.js",
            Some("assets/goblin.glb"),
        );
        let task = "  A goblin, 1.2 m tall, with Idle and Walk.  ";
        assert_eq!(
            delegate_3d_first_message(&f, task, (false, false), &[]),
            [
                "A goblin, 1.2 m tall, with Idle and Walk.",
                "",
                "Files:",
                "- Build module: assets/goblin.js",
                "- Animation module, only if the task asks for clips: assets/goblin.anim.js",
                "- GLB: assets/goblin.glb",
            ]
            .join("\n")
        );
        let text = delegate_3d_first_message(&f, task, (true, true), &["refs/goblin.png".into()]);
        assert!(text.contains(
            "assets/goblin.js exists: read it and change it rather than starting again."
        ));
        assert!(text.contains(
            "assets/goblin.anim.js exists: read it and change it rather than starting again."
        ));
        assert!(text.ends_with("Reference images (attached):\n- refs/goblin.png"));
        let only_module = delegate_3d_first_message(&f, task, (true, false), &[]);
        assert!(only_module.contains("assets/goblin.js exists"));
        assert!(!only_module.contains("assets/goblin.anim.js exists"));
        assert!(!only_module.contains("Reference images"));
    }

    #[test]
    fn the_first_message_names_native_mode_without_a_glb_line() {
        let f = files("assets/goblin.js", "assets/goblin.anim.js", None);
        let text = delegate_3d_first_message(&f, "A goblin.", (false, false), &[]);
        assert!(text.contains("- Three.js module: assets/goblin.js"));
        assert!(text.contains("Mode: native Three.js (no .glb — pass glb: false to check_3d)."));
        assert!(!text.contains("- GLB:"));
    }

    #[test]
    fn a_model_that_cant_see_is_told_the_images_paths_instead() {
        let images = [RefImage {
            path: "refs/a.png".into(),
            data_url: "data:image/png;base64,QQ==".into(),
        }];
        let blind = first_message("Make it.".into(), &images, false);
        assert_eq!(
            blind.content,
            MessageContent::Text(
                "Make it.\n\nReference images, not attached because this model can't see images: refs/a.png.".into()
            )
        );
        let sees = first_message("Make it.".into(), &images, true);
        let MessageContent::Parts(parts) = sees.content else {
            panic!("no parts");
        };
        assert_eq!(parts.len(), 2);
    }

    #[test]
    fn the_cap_message_names_the_cap_reached() {
        assert_eq!(
            delegate_3d_final_report(false),
            "You've reached this call's round limit. Stop working and give your report now: what is built, what the last check said, and what is left."
        );
        assert!(delegate_3d_final_report(true).contains("this call's cost limit"));
        assert_eq!(SUBTASK_REPORT_CHARS, 4000, "the prompt says 4,000");
    }

    fn step(tool: &str, args: Value) -> PersistedToolStep {
        PersistedToolStep {
            id: "s".into(),
            tool_name: tool.into(),
            query: String::new(),
            status: "done".into(),
            result: None,
            args: Some(args),
            artifacts: None,
        }
    }

    #[test]
    fn the_final_check_keeps_the_delegates_last_options_on_the_module_without_clip_or_view() {
        let steps = [
            step(
                "check_3d",
                json!({ "path": "assets/crate.js", "height": 2 }),
            ),
            step("fs_write_text", json!({ "path": "assets/crate.js" })),
            step(
                "check_3d",
                json!({ "path": "./assets/crate.js", "ground": true, "clip": "Walk", "view": "head", "out": "x.glb" }),
            ),
            step(
                "check_3d",
                json!({ "path": "assets/barrel.js", "height": 1 }),
            ),
        ];
        let kept = last_check_options(&steps, "assets/crate.js");
        assert_eq!(Value::Object(kept), json!({ "ground": true }));
        assert!(last_check_options(&[], "assets/crate.js").is_empty());
    }

    #[test]
    fn the_final_checks_arguments_write_the_glb_or_check_native_without_one() {
        let glb = files(
            "assets/crate.js",
            "assets/crate.anim.js",
            Some("assets/crate.glb"),
        );
        let clips = json!({ "Hover": { "loop": true, "airborne": true } });
        let mut options = Map::new();
        options.insert("height".into(), json!(0.6));
        options.insert("ground".into(), json!(true));
        options.insert("clips".into(), clips.clone());
        assert_eq!(
            final_check_args(&glb, &options, true),
            json!({ "height": 0.6, "ground": true, "clips": clips, "path": "assets/crate.js", "anim": "assets/crate.anim.js", "out": "assets/crate.glb" })
        );
        let native = files("src/hero.js", "src/hero.anim.js", None);
        assert_eq!(
            final_check_args(&native, &options, false),
            json!({ "clips": clips, "path": "src/hero.js", "glb": false })
        );
    }

    #[test]
    fn reads_the_verdict_or_the_error() {
        let clean = final_check_of(&ToolOutput::ok(
            json!({ "ok": true, "text": "Size: 1 m", "problems": [], "png": "data:image/png;base64,AA" })
                .to_string(),
        ));
        assert_eq!(
            clean,
            FinalCheck3d {
                ok: true,
                text: "Size: 1 m".into(),
                problems: vec![],
                png: Some("data:image/png;base64,AA".into())
            }
        );
        let failing = final_check_of(&ToolOutput::ok(
            json!({ "ok": false, "text": "x", "problems": ["- line 7: boom"], "png": null })
                .to_string(),
        ));
        assert!(!failing.ok);
        assert_eq!(failing.problems, ["- line 7: boom"]);
        assert_eq!(failing.png, None);
        let window_error =
            final_check_of(&ToolOutput::err(json!({ "error": "no WebGL" }).to_string()));
        assert_eq!(window_error, FinalCheck3d::failed("no WebGL"));
        let app_error = final_check_of(&ToolOutput::err("Error: check_3d was stopped."));
        assert_eq!(app_error.problems, ["- check_3d was stopped."]);
    }

    fn failing() -> FinalCheck3d {
        FinalCheck3d {
            ok: false,
            text: String::new(),
            problems: vec!["- line 3: boom".into()],
            png: None,
        }
    }

    #[test]
    fn the_nudge_lists_what_still_fails_and_a_clean_check_has_none() {
        assert_eq!(
            delegate_3d_nudge(&failing()).unwrap(),
            "The final check still fails:\n- line 3: boom\nFix them, run check_3d, then give your report."
        );
        assert_eq!(
            delegate_3d_nudge(&FinalCheck3d {
                ok: true,
                ..Default::default()
            }),
            None
        );
    }

    #[test]
    fn the_result_says_plainly_when_errors_remain() {
        let text = delegate_3d_result_text(
            "3D: crate.glb",
            &Delegate3dOutcome::Done {
                report: "Done.".into(),
                limit: None,
            },
            0,
            &failing(),
            &["assets/crate.js".into()],
            Delegate3dUsage::default(),
        );
        assert_eq!(
            text,
            [
                "3D delegate \"3D: crate.glb\" (done, 0 tool calls):",
                "",
                "Done.",
                "",
                "Final check: errors remain:",
                "- line 3: boom",
                "Files: assets/crate.js.",
            ]
            .join("\n")
        );
    }

    #[test]
    fn the_result_says_which_limit_stopped_it_and_not_to_start_again() {
        let at = |limit| {
            delegate_3d_result_text(
                "Ship",
                &Delegate3dOutcome::Done {
                    report: "Hull and masts; no sails yet.".into(),
                    limit: Some(limit),
                },
                7,
                &failing(),
                &[],
                Delegate3dUsage::default(),
            )
        };
        let cost = at(Delegate3dLimit::Cost(0.003));
        assert!(cost.starts_with(
            "3D delegate \"Ship\" (done, 7 tool calls): it reached its cost limit of $0.003 \
             (Settings → Code → Helpers → 3D) before it finished. Do not call delegate_3d \
             again for this asset unless the user asks: tell them what it got done.\n\n\
             Hull and masts; no sails yet."
        ));
        assert!(at(Delegate3dLimit::Rounds(40)).contains("it reached its round limit of 40 ("));
    }

    #[test]
    fn a_turn_that_stopped_at_a_cap_names_that_limit() {
        let config = Delegate3dConfig {
            backend: None,
            max_rounds: 40,
            max_cost_usd: Some(0.5),
        };
        assert_eq!(
            Delegate3dLimit::of(Some("cost_cap"), &config),
            Some(Delegate3dLimit::Cost(0.5))
        );
        assert_eq!(
            Delegate3dLimit::of(Some("max_iterations"), &config),
            Some(Delegate3dLimit::Rounds(40))
        );
        assert_eq!(Delegate3dLimit::of(None, &config), None);
        assert_eq!(Delegate3dLimit::of(Some("stuck"), &config), None);
    }

    #[test]
    fn the_result_gives_the_files_and_the_cost_or_tokens() {
        let clean = FinalCheck3d {
            ok: true,
            ..Default::default()
        };
        let done = Delegate3dOutcome::Done {
            report: String::new(),
            limit: None,
        };
        let files = [
            "assets/crate.js".to_string(),
            "assets/crate.glb".to_string(),
        ];
        let text = delegate_3d_result_text(
            "Crate",
            &done,
            1,
            &clean,
            &files,
            Delegate3dUsage {
                cost_usd: Some(0.05),
                tokens: 1200,
            },
        );
        assert!(
            text.starts_with("3D delegate \"Crate\" (done, 1 tool call):\n\n(It gave no report.)")
        );
        assert!(text.contains("Final check: clean.\nFiles: assets/crate.js, assets/crate.glb."));
        assert!(text.ends_with("Cost: $0.05 (1.2K tokens)."));
        let tokens_only = delegate_3d_result_text(
            "Crate",
            &done,
            1,
            &clean,
            &[],
            Delegate3dUsage {
                cost_usd: None,
                tokens: 950,
            },
        );
        assert!(tokens_only.ends_with("Files: none written.\nTokens: 950."));
    }

    #[test]
    fn the_result_says_it_stopped_or_failed() {
        let stopped = delegate_3d_result_text(
            "3D",
            &Delegate3dOutcome::Stopped {
                report: "Half a crate.".into(),
            },
            2,
            &failing(),
            &[],
            Delegate3dUsage::default(),
        );
        assert!(stopped.starts_with(
            "3D delegate \"3D\" (stopped, 2 tool calls): the user stopped it; do not start it again.\n\nWhat it had so far:\nHalf a crate."
        ));
        let by_user = delegate_3d_result_text(
            "3D",
            &Delegate3dOutcome::Stopped {
                report: String::new(),
            },
            0,
            &failing(),
            &[],
            Delegate3dUsage::default(),
        );
        assert!(by_user.starts_with(
            "3D delegate \"3D\" (stopped, 0 tool calls): the user stopped it; do not start it again.\n"
        ));
        let failed = delegate_3d_result_text(
            "3D",
            &Delegate3dOutcome::Failed {
                error: "server down".into(),
            },
            0,
            &failing(),
            &[],
            Delegate3dUsage::default(),
        );
        assert!(failed.starts_with("3D delegate \"3D\" (failed, 0 tool calls): server down\n"));
    }

    #[test]
    fn formats_cost_and_tokens_as_the_window_does() {
        assert_eq!(format_cost(0.004), "<$0.01");
        assert_eq!(format_cost(0.0), "$0.00");
        assert_eq!(format_cost(1.234), "$1.23");
        assert_eq!(format_tokens(999), "999");
        assert_eq!(format_tokens(1000), "1K");
        assert_eq!(format_tokens(12_345), "12K");
        assert_eq!(format_tokens(4_500), "4.5K");
        assert_eq!(format_tokens(2_000_000), "2M");
    }

    #[test]
    fn tells_a_build_module_from_another_script() {
        assert!(has_default_export("export default function build() {}"));
        assert!(has_default_export(
            "const a = 1;\nexport  default (T) => 1;"
        ));
        assert!(!has_default_export("const speed = 3;"));
        assert!(!has_default_export("export defaults = 1"));
        assert!(!has_default_export("reexport default"));
        assert!(!has_default_export("exportdefault"));
    }

    #[test]
    fn parses_the_defaults_for_nothing_stored() {
        let defaults = Delegate3dConfig {
            backend: None,
            max_rounds: 80,
            max_cost_usd: None,
        };
        assert_eq!(parse_delegate_3d_config(None), defaults);
        assert_eq!(parse_delegate_3d_config(Some(&json!("junk"))), defaults);
    }

    #[test]
    fn clamps_the_round_cap_to_5_to_500_and_rounds_it() {
        let rounds =
            |v: Value| parse_delegate_3d_config(Some(&json!({ "maxRounds": v }))).max_rounds;
        assert_eq!(rounds(json!(3)), 5);
        assert_eq!(rounds(json!(1000)), 500);
        assert_eq!(rounds(json!(42.4)), 42);
        assert_eq!(rounds(json!("x")), 80);
    }

    #[test]
    fn keeps_a_positive_dollar_cap_and_makes_anything_else_unlimited() {
        let cost =
            |v: Value| parse_delegate_3d_config(Some(&json!({ "maxCostUsd": v }))).max_cost_usd;
        for bad in [json!(0), json!(-1), json!("x"), Value::Null] {
            assert_eq!(cost(bad.clone()), None, "{bad}");
        }
        assert_eq!(cost(json!(2.5)), Some(2.5));
    }

    #[test]
    fn needs_a_server_and_a_model_for_a_backend() {
        let backend = |v: Value| parse_delegate_3d_config(Some(&json!({ "backend": v }))).backend;
        assert_eq!(backend(json!({ "baseUrl": "http://box:8080" })), None);
        assert_eq!(backend(json!({ "modelId": "m" })), None);
        let got = backend(json!({
            "baseUrl": "https://openrouter.ai/api",
            "modelId": "anthropic/claude-x",
            "apiKeyId": "k1",
            "visionSupported": true,
            "contextSize": "x"
        }))
        .unwrap();
        assert_eq!(got.base_url, "https://openrouter.ai/api");
        assert_eq!(got.model_id.as_deref(), Some("anthropic/claude-x"));
        assert_eq!(got.api_key_id.as_deref(), Some("k1"));
        assert_eq!(got.vision_supported, Some(true));
        assert_eq!(got.context_size, None);
    }

    #[test]
    fn a_sessions_own_delegate_is_a_model_none_or_settings() {
        let own = r#"{"3d":{"backend":{"baseUrl":"http://gpu-box:8080","modelId":"qwen-big"}}}"#;
        let got = session_delegate_backend(Some(own)).unwrap().unwrap();
        assert_eq!(got.model_id.as_deref(), Some("qwen-big"));
        assert_eq!(
            session_delegate_backend(Some(r#"{"3d":{"backend":null}}"#)),
            Some(None)
        );
        assert_eq!(session_delegate_backend(Some(r#"{"3d":{}}"#)), None);
        assert_eq!(session_delegate_backend(Some(r#"{"search":{}}"#)), None);
        assert_eq!(session_delegate_backend(None), None);
        // A model with no server is none, not Settings'.
        assert_eq!(
            session_delegate_backend(Some(r#"{"3d":{"backend":{"modelId":"x"}}}"#)),
            Some(None)
        );
    }

    fn db() -> (tempfile::TempDir, crate::db::InstanceDb) {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::InstanceDb::open(&dir.path().join("d3d.db")).unwrap();
        (dir, db)
    }

    fn save(db: &crate::db::InstanceDb, key: &str, value: Value) {
        let section = section_for_app_key(key);
        let mut stored = get_section_value(db, section)
            .unwrap()
            .unwrap_or_else(|| json!({}));
        stored[key] = value;
        crate::settings::put_section_value(db, section, &stored).unwrap();
    }

    #[test]
    fn is_offered_only_with_3d_on_and_a_delegate_model_set_to_a_session_that_writes() {
        let (_dir, db) = db();
        let model = json!({ "baseUrl": "https://openrouter.ai/api", "modelId": "m" });
        save(&db, "codeHelpers", json!({ "3d": true }));
        assert!(offered_backend(&db, &db.user(), "code-1", false).is_none());
        save(
            &db,
            "codeHelperConfig",
            json!({ "3d": { "backend": model } }),
        );
        assert!(offered_backend(&db, &db.user(), "code-1", false).is_some());
        assert!(
            offered_backend(&db, &db.user(), "code-1", true).is_none(),
            "read-only"
        );
        assert!(
            offered_backend(&db, &db.user(), "code-1#subtask-abc", false).is_none(),
            "never to a subtask"
        );
        save(&db, "codeHelpers", json!({ "3d": false }));
        assert!(offered_backend(&db, &db.user(), "code-1", false).is_none());
    }

    #[test]
    fn its_prompt_line_names_the_model_and_where_it_runs() {
        let or = parse_backend(
            &json!({ "baseUrl": "https://openrouter.ai/api", "modelId": "anthropic/claude-x" }),
        )
        .unwrap();
        assert_eq!(model_label(&or), "anthropic/claude-x · OpenRouter");
        let local =
            parse_backend(&json!({ "baseUrl": "http://gpu-box:8080/v1", "modelId": "qwen-big" }))
                .unwrap();
        assert_eq!(model_label(&local), "qwen-big · gpu-box:8080");
        assert!(delegate_3d_prompt_line(&local)
            .starts_with("- delegate_3d — hand a new 3D asset, or a change to one it made, to qwen-big · gpu-box:8080;"));
    }
}
