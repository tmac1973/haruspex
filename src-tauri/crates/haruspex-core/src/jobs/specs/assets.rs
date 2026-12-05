//! The asset spec guided planning writes from a finished plan.
//!
//! The plan's asset stage ends with a `submit_plan_asset_spec` call. This
//! module turns that call's arguments into the `assets.json` text: it derives
//! the spec, checks it, and renders it exactly as the window does.
//!
//! Ports of `derivePlanSpec` (`src/lib/agent/jobs/types/asset-generation/derive.ts`),
//! `validateAssetSpec` (`src/lib/assets/spec/validate.ts`), `renderAssetSpec`
//! (`src/lib/assets/spec/write.ts`) and the path rules in
//! `src/lib/assets/spec/paths.ts`. The rendered text must match the
//! TypeScript byte for byte, so the spec is written from structs in the
//! TypeScript's key order, and numbers are formatted the way JavaScript
//! formats them.

use std::collections::{HashMap, HashSet};
use std::io;

use serde::Serialize;
use serde_json::ser::{Formatter, PrettyFormatter};
use serde_json::{json, Map, Value};

use crate::tools::ToolDefinition;

/// The forced tool guided planning's asset stage ends with.
pub const SUBMIT_PLAN_ASSET_SPEC_TOOL: &str = "submit_plan_asset_spec";

/// The tool as the model is offered it. Same schema as the window's.
pub fn submit_plan_asset_spec_tool() -> ToolDefinition {
    ToolDefinition::function(
        SUBMIT_PLAN_ASSET_SPEC_TOOL,
        "Report the images this plan needs, as structured data. Call this exactly \
         once, at the end. Every id must be an id the plan already names.",
        plan_tool_parameters(),
    )
}

fn plan_tool_parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "style": {
                "type": "object",
                "description": "What every asset has in common. This is what makes the set cohere.",
                "properties": {
                    "prompt": {
                        "type": "string",
                        "description": "ONE SHORT LINE, at most about 25 words: medium, line \
                            weight and saturation. The image model reads only the first 77 \
                            tokens of a prompt, so a long style pushes the subject out of the \
                            window. Never a colour scheme (it tints every asset), a subject, a \
                            camera angle or a genre."
                    },
                    "negativePrompt": {
                        "type": "string",
                        "description": "What the whole set avoids. Usually a short list."
                    }
                },
                "required": ["prompt"]
            },
            "targetSize": {
                "type": "number",
                "description": "The pixel size the plan draws its tiles and sprites at, e.g. \
                    32. Every asset is made at this size."
            },
            "anchorSheet": {
                "type": "string",
                "description": "The one sheet name, from the entries, whose subjects together \
                    show the set's look best. Not four characters, not four icons: a spread."
            },
            "entries": {
                "type": "array",
                "description": "Every image the plan needs, and nothing it does not.",
                "items": {
                    "type": "object",
                    "properties": {
                        "id": {
                            "type": "string",
                            "description": "The content id the plan uses for this thing, \
                                exactly. Lowercase letters, digits and underscores, starting \
                                with a letter."
                        },
                        "kind": {
                            "type": "string",
                            "enum": ["sprite", "texture", "icon"],
                            "description": "sprite for an object or character needing a \
                                transparent background, texture for ground or walls that must \
                                tile, icon for a UI symbol."
                        },
                        "prompt": {
                            "type": "string",
                            "description": "The SUBJECT only, with its own colours. The shared \
                                style is added automatically. For a texture, the surface alone: \
                                \"seamless\" or \"tiling\" draws a grid."
                        },
                        "sheet": {
                            "type": "string",
                            "description": "Sprites and icons only. A short group name, e.g. \
                                \"items\" or \"enemies\": entries with the same name are drawn \
                                together, at one scale and from one view. Never a coin with a \
                                building."
                        },
                        "size": {
                            "type": "number",
                            "description": "Pixel size, if this one differs."
                        },
                        "seamless": {
                            "type": "boolean",
                            "description": "Must tile. Implied for textures."
                        },
                        "negativePrompt": {
                            "type": "string",
                            "description": "Anything to avoid for this asset in particular."
                        },
                        "notes": {
                            "type": "string",
                            "description": "A note for whoever reads the file."
                        }
                    },
                    "required": ["id", "kind", "prompt"]
                }
            },
            "transitions": {
                "type": "array",
                "description": "Edge tile sets where textures meet: \"top\" for two ground \
                    textures that touch on the map, \"side\" for platform ground against air. \
                    Both name texture entries.",
                "items": {
                    "type": "object",
                    "properties": {
                        "id": {
                            "type": "string",
                            "description": "The set's id: lowercase letters, digits and \
                                underscores, e.g. \"grass_dirt\"."
                        },
                        "view": { "type": "string", "enum": ["top", "side"] },
                        "a": {
                            "type": "string",
                            "description": "The id of a texture entry: one material, or the \
                                platform ground."
                        },
                        "b": {
                            "type": "string",
                            "description": "Top only: the id of the other texture entry."
                        },
                        "cap": {
                            "type": "string",
                            "description": "Side only, optional: the id of the texture on its \
                                upward faces (grass on dirt)."
                        }
                    },
                    "required": ["view", "a"]
                }
            }
        },
        "required": ["style", "entries"]
    })
}

/// How the prompt says which entries are textures. Indented to sit under the
/// entry bullets.
pub const KIND_RULE: &[&str] = &[
    "   - `kind`: `texture` ONLY for a surface seen from directly above that",
    "     fills the tile edge to edge: ground, floor, road, grass, water, roof,",
    "     the top of a wall. Anything with an outline is a `sprite`, drawn over a",
    "     floor texture: an entrance, exit, door, stairs, hatch, camp, tent,",
    "     furniture, vehicle, sign, crate or building seen as a whole. `icon` for",
    "     a small UI symbol.",
    "     Good textures: \"cracked grey asphalt\", \"short green grass\", \"white",
    "     subway wall tiles\". Not textures: \"subway entrance\" (a sprite over a",
    "     floor), \"survivor camp\" (tent and fire sprites over dirt), \"building\"",
    "     (a roof texture, or a building sprite).",
];

/// How the prompt asks for transition sets. Indented to sit under the entry
/// bullets.
pub const TRANSITION_RULE: &[&str] = &[
    "   - `transitions`: where two ground textures touch on the map (grass and",
    "     a dirt path, sand and water), list one `top` set naming both, as `a`",
    "     and `b`. For a side-view game, list one `side` set per platform ground,",
    "     naming its texture as `a` and, if its top surface differs (grass on",
    "     dirt, snow on rock), that surface's texture as `cap`. Skip pairs that",
    "     never meet. Both materials must be texture entries in your list.",
];

/// The style used when the model submits no style line. Medium and line only,
/// no colours, as in `FALLBACK_STYLE` in `derive.ts`.
pub const FALLBACK_STYLE: &str = "pixel art, flat shading, clean dark outlines";

const DEFAULT_ANCHOR_IMAGE: &str = "assets/haruspex-anchor.png";
const DEFAULT_ANCHOR_RECIPE: &str = "assets/haruspex-anchor.json";

/// What a submitted list makes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DerivedAssetSpec {
    /// Each entry's id and its out path, in spec order.
    pub entries: Vec<(String, String)>,
    /// `spec.normalize.target_size`, when the spec has one.
    pub target_size: Option<u32>,
    /// The style prompt the spec uses (the submitted one, or the fallback).
    pub style_prompt: String,
    /// Ids rejected for an unusable shape (derivePlanSpec's `rejected`).
    pub rejected: Vec<String>,
    /// No style line was submitted, so the fallback was used.
    pub style_fallback: bool,
    /// `validateAssetSpec`'s problems; empty when valid. Empty too when there are no entries.
    pub problems: Vec<String>,
    /// The file text `renderAssetSpec` writes. Empty when there are no
    /// entries or there are problems, since nothing should be written then.
    pub rendered: String,
}

/// Derive, check and render the spec from a `submit_plan_asset_spec` call's
/// arguments.
///
/// The arguments are first coerced the way the window's tool registry does
/// (`coerceArgsToSchema`): a JSON string where the schema wants an object or a
/// list is parsed, and a numeric string becomes a number.
pub fn derive_plan_asset_spec(payload: &Value) -> DerivedAssetSpec {
    let payload = coerce_payload(payload);
    let (spec, rejected, style_fallback) = derive_plan_spec(&payload);
    let mut out = DerivedAssetSpec {
        entries: spec
            .entries
            .iter()
            .map(|e| (e.id.clone(), e.out.clone()))
            .collect(),
        target_size: Some(spec.normalize.target_size),
        style_prompt: spec.style.prompt.clone(),
        rejected,
        style_fallback,
        problems: Vec::new(),
        rendered: String::new(),
    };
    if spec.entries.is_empty() {
        return out;
    }
    out.problems = validate_asset_spec(&spec);
    if out.problems.is_empty() {
        out.rendered = render_asset_spec(&spec);
    }
    out
}

// ---------------------------------------------------------------------------
// The spec, in the key order `renderAssetSpec` writes.
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
enum AssetKind {
    Sprite,
    Texture,
    Icon,
}

impl AssetKind {
    fn as_str(self) -> &'static str {
        match self {
            AssetKind::Sprite => "sprite",
            AssetKind::Texture => "texture",
            AssetKind::Icon => "icon",
        }
    }

    /// The kind named, or `sprite` for anything else (`kindOf`).
    fn of(raw: Option<&Value>) -> AssetKind {
        match raw.and_then(Value::as_str) {
            Some("texture") => AssetKind::Texture,
            Some("icon") => AssetKind::Icon,
            _ => AssetKind::Sprite,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
enum TransitionView {
    Top,
    Side,
}

#[derive(Debug, Serialize)]
struct AssetSpec {
    version: u32,
    style: AssetStyle,
    anchor: AnchorRef,
    normalize: NormalizeProfile,
    entries: Vec<AssetEntry>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    transitions: Vec<TransitionEntry>,
}

#[derive(Debug, Serialize)]
struct AssetStyle {
    prompt: String,
    #[serde(rename = "negativePrompt", skip_serializing_if = "Option::is_none")]
    negative_prompt: Option<String>,
}

#[derive(Debug, Serialize)]
struct AnchorRef {
    image: String,
    recipe: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    sheet: Option<String>,
}

/// One entry. Fields a derivation never sets (`seed`, `rejected`, `recipe`,
/// `drawn`, `variants`) are left out; the order is `orderedEntry`'s.
#[derive(Debug, Serialize)]
struct AssetEntry {
    id: String,
    kind: AssetKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    sheet: Option<String>,
    prompt: String,
    #[serde(rename = "negativePrompt", skip_serializing_if = "Option::is_none")]
    negative_prompt: Option<String>,
    out: String,
    /// A float because the model may send any number; validation checks it.
    #[serde(skip_serializing_if = "Option::is_none")]
    size: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    seamless: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    notes: Option<String>,
}

/// One transition set, in `orderedTransition`'s order. `edge`, `notes` and
/// `rejected` are never set by a derivation.
#[derive(Debug, Serialize)]
struct TransitionEntry {
    id: String,
    view: TransitionView,
    a: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    b: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cap: Option<String>,
    out: String,
}

// The default normalize profile. Core cannot depend on the app crate, so these
// are copied from `NormalizeProfile::default()` in
// `src-tauri/crates/haruspex-core/src/image_ops/profile.rs`, which the window fetches through the
// `image_default_profile` command and spreads whole into the spec. Keep them
// in step with that function. The field order is the Rust struct's, which is
// the order the window receives and writes.

#[derive(Debug, Serialize)]
struct NormalizeProfile {
    target_size: u32,
    upscale: u32,
    palette_size: u32,
    palette: Vec<u32>,
    background: Background,
    crop: Crop,
    outline: Outline,
    checks: CheckThresholds,
    by_kind: ByKind,
}

#[derive(Debug, Serialize)]
struct Background {
    color: u32,
    tolerance: u32,
    hue_tolerance_deg: u32,
    min_saturation: u32,
    min_value: u32,
    auto_detect: bool,
}

#[derive(Debug, Serialize)]
struct Crop {
    enabled: bool,
    margin: u32,
    min_island_fraction: f64,
}

#[derive(Debug, Serialize)]
struct Outline {
    enabled: bool,
    color: u32,
    width: u32,
}

#[derive(Debug, Serialize)]
struct CheckThresholds {
    alpha_min: f64,
    alpha_max: f64,
    entropy_min: f64,
    palette_distance_max: f64,
}

#[derive(Debug, Serialize)]
struct ByKind {
    texture: KindOverride,
}

#[derive(Debug, Serialize)]
struct KindOverride {
    crop_enabled: bool,
    outline_enabled: bool,
    background_auto: bool,
    alpha_min: f64,
    alpha_max: f64,
}

/// The default profile's target size (`NormalizeProfile::default()`).
const DEFAULT_TARGET_SIZE: u32 = 32;

/// `NormalizeProfile::default()`, with `target_size` set.
fn default_profile(target_size: u32) -> NormalizeProfile {
    NormalizeProfile {
        target_size,
        upscale: 16,
        palette_size: 32,
        palette: Vec::new(),
        background: Background {
            color: 0xFF_00_FF_FF,
            tolerance: 40,
            hue_tolerance_deg: 20,
            min_saturation: 90,
            min_value: 60,
            auto_detect: true,
        },
        crop: Crop {
            enabled: true,
            margin: 1,
            min_island_fraction: 0.05,
        },
        outline: Outline {
            enabled: true,
            color: 0x1A_1A_1A_FF,
            width: 2,
        },
        checks: CheckThresholds {
            alpha_min: 0.05,
            alpha_max: 0.95,
            entropy_min: 1.0,
            palette_distance_max: 0.15,
        },
        by_kind: ByKind {
            texture: KindOverride {
                crop_enabled: false,
                outline_enabled: false,
                background_auto: false,
                alpha_min: 0.999,
                alpha_max: 1.0,
            },
        },
    }
}

// ---------------------------------------------------------------------------
// Argument coercion (`coerceArgsToSchema` for this tool's top-level fields).
// ---------------------------------------------------------------------------

/// The payload with its top-level fields coerced toward the tool's schema.
/// Anything that is not an object counts as an empty one.
fn coerce_payload(payload: &Value) -> Map<String, Value> {
    let mut out = payload.as_object().cloned().unwrap_or_default();
    for (key, value) in out.iter_mut() {
        if value.is_null() {
            continue;
        }
        let coerced = match key.as_str() {
            "style" => coerce_object(value),
            "entries" | "transitions" => coerce_array(value),
            "targetSize" => coerce_number(value),
            "anchorSheet" => coerce_string(value),
            _ => None,
        };
        if let Some(v) = coerced {
            *value = v;
        }
    }
    out
}

fn coerce_array(raw: &Value) -> Option<Value> {
    match raw {
        Value::Array(_) => None,
        Value::String(s) => match try_json(js_trim(s)) {
            Some(Value::Array(a)) => Some(Value::Array(a)),
            Some(Value::Object(o)) => Some(Value::Array(vec![Value::Object(o)])),
            _ => None,
        },
        // A bare object where a list was meant is a list of one.
        Value::Object(_) => Some(Value::Array(vec![raw.clone()])),
        _ => None,
    }
}

fn coerce_object(raw: &Value) -> Option<Value> {
    let Value::String(s) = raw else { return None };
    match try_json(js_trim(s)) {
        Some(Value::Object(o)) => Some(Value::Object(o)),
        _ => None,
    }
}

fn coerce_number(raw: &Value) -> Option<Value> {
    let Value::String(s) = raw else { return None };
    let t = js_trim(s);
    let digits = t.strip_prefix('-').unwrap_or(t);
    let (whole, frac) = match digits.split_once('.') {
        Some((w, f)) => (w, Some(f)),
        None => (digits, None),
    };
    let all_digits = |p: &str| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit());
    if !all_digits(whole) || !frac.is_none_or(all_digits) {
        return None;
    }
    let n: f64 = t.parse().ok()?;
    serde_json::Number::from_f64(n).map(Value::Number)
}

fn coerce_string(raw: &Value) -> Option<Value> {
    match raw {
        Value::Bool(b) => Some(Value::String(b.to_string())),
        Value::Number(n) => n.as_f64().map(|f| Value::String(js_number_string(f))),
        Value::Array(items) if !items.is_empty() && items.iter().all(Value::is_string) => {
            let parts: Vec<&str> = items.iter().filter_map(Value::as_str).collect();
            Some(Value::String(parts.join("\n")))
        }
        _ => None,
    }
}

/// Parse `s` as JSON when it starts with `{` or `[`. A valid value followed by
/// stray text is still read: the longest balanced prefix is tried next.
fn try_json(s: &str) -> Option<Value> {
    if !s.starts_with('{') && !s.starts_with('[') {
        return None;
    }
    if let Ok(v) = serde_json::from_str::<Value>(s) {
        return Some(v);
    }
    let prefix = balanced_prefix(s)?;
    if prefix.len() == s.len() {
        return None;
    }
    serde_json::from_str(prefix).ok()
}

/// The longest balanced `[...]` or `{...}` at the start of `s`. String-aware,
/// so a bracket inside a string does not end it. Every byte it looks for is
/// ASCII, so walking bytes is safe in UTF-8.
fn balanced_prefix(s: &str) -> Option<&str> {
    let bytes = s.as_bytes();
    let open = *bytes.first()?;
    let close = match open {
        b'[' => b']',
        b'{' => b'}',
        _ => return None,
    };
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    for (i, &c) in bytes.iter().enumerate() {
        if escaped {
            escaped = false;
            continue;
        }
        if in_string {
            if c == b'\\' {
                escaped = true;
            } else if c == b'"' {
                in_string = false;
            }
            continue;
        }
        if c == b'"' {
            in_string = true;
        } else if c == open {
            depth += 1;
        } else if c == close {
            depth -= 1;
            if depth == 0 {
                return Some(&s[..=i]);
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Derivation (`derivePlanSpec`).
// ---------------------------------------------------------------------------

/// A string field of a JSON object, or nothing. The TypeScript would throw on
/// a non-string here; this treats it as missing.
fn str_field<'a>(raw: &'a Value, key: &str) -> Option<&'a str> {
    raw.as_object()?.get(key)?.as_str()
}

/// A field trimmed, or `None` when it is missing or blank.
fn trimmed_field(raw: &Value, key: &str) -> Option<String> {
    let t = js_trim(str_field(raw, key)?);
    (!t.is_empty()).then(|| t.to_string())
}

/// The style as submitted, or the fallback (`styleOf`). A plain string is
/// taken as the prompt.
fn style_of(raw: Option<&Value>) -> (AssetStyle, bool) {
    let (prompt, negative) = match raw {
        Some(Value::String(s)) => (js_trim(s), ""),
        Some(v @ (Value::Object(_) | Value::Array(_))) => (
            str_field(v, "prompt").map(js_trim).unwrap_or(""),
            str_field(v, "negativePrompt").map(js_trim).unwrap_or(""),
        ),
        _ => ("", ""),
    };
    let fallback = prompt.is_empty();
    let style = AssetStyle {
        prompt: if fallback { FALLBACK_STYLE } else { prompt }.to_string(),
        negative_prompt: (!negative.is_empty()).then(|| negative.to_string()),
    };
    (style, fallback)
}

/// A sheet name the spec accepts, slugified, or nothing (`sheetName`). A
/// texture has none: it fills its own frame.
fn sheet_name(raw: Option<&Value>, kind: AssetKind) -> Option<String> {
    if kind == AssetKind::Texture {
        return None;
    }
    let s = raw?.as_str()?;
    let slug = slug_runs(&js_trim(s).to_lowercase());
    let slug: String = slug.chars().take(48).collect();
    is_id(&slug).then_some(slug)
}

/// A target size worth honouring: a whole number from 8 to 256
/// (`planTargetSize`).
fn plan_target_size(raw: Option<&Value>) -> Option<u32> {
    let n = raw?.as_f64()?;
    (n.fract() == 0.0 && (8.0..=256.0).contains(&n)).then_some(n as u32)
}

/// `derivePlanSpec`: the spec, the rejected ids, and whether the style fell
/// back.
fn derive_plan_spec(payload: &Map<String, Value>) -> (AssetSpec, Vec<String>, bool) {
    let (style, style_fallback) = style_of(payload.get("style"));
    let mut entries = Vec::new();
    let mut rejected = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let no_id = |id: &str| {
        if id.is_empty() {
            "(an entry with no id)".to_string()
        } else {
            id.to_string()
        }
    };

    // Anything but a list is not a list of entries.
    let list = payload
        .get("entries")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    for raw in list {
        let id = str_field(raw, "id").map(js_trim).unwrap_or("");
        let prompt = str_field(raw, "prompt").map(js_trim).unwrap_or("");
        if prompt.is_empty() || !is_id(id) || seen.contains(id) {
            rejected.push(no_id(id));
            continue;
        }
        seen.insert(id.to_string());
        let kind = AssetKind::of(raw.get("kind"));
        let size = raw
            .get("size")
            .filter(|v| v.is_number())
            .and_then(Value::as_f64)
            .filter(|n| *n > 0.0);
        entries.push(AssetEntry {
            id: id.to_string(),
            kind,
            sheet: sheet_name(raw.get("sheet"), kind),
            prompt: prompt.to_string(),
            negative_prompt: trimmed_field(raw, "negativePrompt"),
            out: default_out_path(kind, id),
            size,
            seamless: (kind == AssetKind::Texture).then_some(true),
            notes: trimmed_field(raw, "notes"),
        });
    }

    let transitions = plan_transitions(payload.get("transitions"), &mut seen);
    let anchor_sheet = sheet_name(payload.get("anchorSheet"), AssetKind::Sprite)
        .filter(|name| entries.iter().any(|e| e.sheet.as_deref() == Some(name)));
    let target_size = plan_target_size(payload.get("targetSize")).unwrap_or(DEFAULT_TARGET_SIZE);

    let spec = AssetSpec {
        version: 1,
        style,
        anchor: AnchorRef {
            image: DEFAULT_ANCHOR_IMAGE.to_string(),
            recipe: DEFAULT_ANCHOR_RECIPE.to_string(),
            sheet: anchor_sheet,
        },
        normalize: default_profile(target_size),
        entries,
        transitions,
    };
    (spec, rejected, style_fallback)
}

/// The submitted transition sets (`transitionsOf` as `derivePlanSpec` calls
/// it). Materials are kept as named; a set's id is used when it is valid and
/// free, and made from its materials otherwise.
fn plan_transitions(raw: Option<&Value>, seen: &mut HashSet<String>) -> Vec<TransitionEntry> {
    let mut out = Vec::new();
    for t in raw
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
    {
        let text = |key: &str| str_field(t, key).map(js_trim).unwrap_or("").to_string();
        let a = text("a");
        if a.is_empty() {
            continue;
        }
        let view = if str_field(t, "view") == Some("side") {
            TransitionView::Side
        } else {
            TransitionView::Top
        };
        let b = text("b");
        let cap = text("cap");
        let fallback = match view {
            TransitionView::Top => format!("{a} to {b}"),
            TransitionView::Side => format!("{a} platform"),
        };
        let given = text("id");
        let id = if !given.is_empty() && is_id(&given) && !seen.contains(&given) {
            given
        } else {
            unique_id(&fallback, seen)
        };
        seen.insert(id.clone());
        out.push(TransitionEntry {
            out: default_transition_out(&id),
            id,
            view,
            a,
            b: (view == TransitionView::Top && !b.is_empty()).then_some(b),
            cap: (view == TransitionView::Side && !cap.is_empty()).then_some(cap),
        });
    }
    out
}

// ---------------------------------------------------------------------------
// Paths and ids (`paths.ts`, `ID_PATTERN`).
// ---------------------------------------------------------------------------

/// `ID_PATTERN`: `^[a-z][a-z0-9_]{1,47}$`.
fn is_id(s: &str) -> bool {
    let b = s.as_bytes();
    (2..=48).contains(&b.len())
        && b[0].is_ascii_lowercase()
        && b[1..]
            .iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_')
}

/// Where a derived entry's PNG goes.
fn default_out_path(kind: AssetKind, id: &str) -> String {
    format!("assets/generated/{}/{id}.png", kind.as_str())
}

/// Where a derived transition set's sheet goes.
fn default_transition_out(id: &str) -> String {
    format!("assets/generated/transition/{id}.png")
}

/// Runs of anything but `a-z0-9` become one `_`, then leading and trailing
/// `_` go. Expects lowercased input. The result is ASCII.
fn slug_runs(lower: &str) -> String {
    let mut out = String::with_capacity(lower.len());
    let mut in_run = false;
    for c in lower.chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            out.push(c);
            in_run = false;
        } else if !in_run {
            out.push('_');
            in_run = true;
        }
    }
    out.trim_matches('_').to_string()
}

/// A title as an id: slugged, prefixed when it would not start with a letter,
/// cut to 48 characters (`slugify`).
fn slugify(title: &str) -> String {
    let base = slug_runs(&title.to_lowercase());
    if base.is_empty() {
        return "asset".to_string();
    }
    let prefixed = if base.starts_with(|c: char| c.is_ascii_lowercase()) {
        base
    } else {
        format!("a_{base}")
    };
    // ASCII, so a byte cut is a character cut.
    prefixed[..prefixed.len().min(48)].to_string()
}

/// `slugify`, made unique against `taken` with a `_2`, `_3`… suffix.
fn unique_id(title: &str, taken: &HashSet<String>) -> String {
    let base = slugify(title);
    if !taken.contains(&base) {
        return base;
    }
    (2..)
        .map(|n| {
            let suffix = format!("_{n}");
            let keep = base.len().min(48 - suffix.len());
            format!("{}{suffix}", &base[..keep])
        })
        .find(|id| !taken.contains(id))
        .unwrap_or(base)
}

// ---------------------------------------------------------------------------
// Validation (`validateAssetSpec`).
// ---------------------------------------------------------------------------

const ID_RULE: &str = "the id must start with a letter and use only lowercase letters, \
                       digits and underscores (2-48 characters).";

/// Absolute, drive-lettered, or climbing out of the working directory.
pub fn escapes_workdir(p: &str) -> bool {
    let n = p.replace('\\', "/");
    let b = n.as_bytes();
    n.starts_with('/')
        || (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':')
        || n.split('/').any(|part| part == "..")
}

/// JavaScript's `isPowerOfTwo`: a positive whole number whose low 32 bits,
/// ANDed with those of one less, are zero. The 32-bit `&` is kept on purpose,
/// so this agrees with the window on numbers past 2^32.
fn is_power_of_two(n: f64) -> bool {
    n.is_finite() && n.fract() == 0.0 && n > 0.0 && (to_int32(n) & to_int32(n - 1.0)) == 0
}

/// JavaScript's ToInt32 for a finite whole number.
fn to_int32(n: f64) -> i32 {
    n.rem_euclid(4_294_967_296.0) as u32 as i32
}

fn validate_asset_spec(spec: &AssetSpec) -> Vec<String> {
    let mut problems = Vec::new();
    let mut seen_ids: HashSet<String> = HashSet::new();
    let mut seen_out: HashMap<String, String> = HashMap::new();
    // The kind each sheet was first seen with, and by which entry.
    let mut sheet_kinds: HashMap<String, (AssetKind, String)> = HashMap::new();

    if spec.entries.is_empty() {
        problems.push("The spec lists no assets to generate.".to_string());
    }
    if js_trim(&spec.style.prompt).is_empty() {
        problems.push("The style has no prompt — it is what makes the set coherent.".to_string());
    }

    for e in &spec.entries {
        let at = if e.id.is_empty() { "(no id)" } else { &e.id };
        if !is_id(&e.id) {
            problems.push(format!("{at}: {ID_RULE}"));
        }
        if !seen_ids.insert(e.id.clone()) {
            problems.push(format!("{at}: duplicate id."));
        }
        if js_trim(&e.prompt).is_empty() {
            problems.push(format!("{at}: empty prompt."));
        }
        let out_blank = js_trim(&e.out).is_empty();
        if out_blank {
            problems.push(format!("{at}: no output path."));
        } else if escapes_workdir(&e.out) {
            problems.push(format!(
                "{at}: the output path \"{}\" is outside the working directory.",
                e.out
            ));
        }
        if let Some(clash) = seen_out.get(&e.out) {
            problems.push(format!(
                "{at}: writes to \"{}\", which {clash} also writes to.",
                e.out
            ));
        } else if !out_blank {
            seen_out.insert(e.out.clone(), at.to_string());
        }
        if let Some(size) = e.size {
            if !is_power_of_two(size) {
                problems.push(format!(
                    "{at}: size {} is not a positive power of two.",
                    js_number_string(size)
                ));
            }
        }
        if e.kind == AssetKind::Texture && e.seamless == Some(false) {
            problems.push(format!(
                "{at}: a texture with seamless off will not tile — drop one or the other."
            ));
        }
        if let Some(sheet) = &e.sheet {
            if !is_id(sheet) {
                problems.push(format!(
                    "{at}: the sheet name \"{sheet}\" must start with a letter and use only \
                     lowercase letters, digits and underscores."
                ));
            }
            if e.kind == AssetKind::Texture {
                problems.push(format!(
                    "{at}: a texture fills its own frame and cannot share a sheet — drop \"sheet\"."
                ));
            }
            match sheet_kinds.get(sheet) {
                Some((kind, by)) if *kind != e.kind => problems.push(format!(
                    "{at}: sheet \"{sheet}\" mixes a {} with {by}, a {}; a sheet holds one kind.",
                    e.kind.as_str(),
                    kind.as_str()
                )),
                Some(_) => {}
                None => {
                    sheet_kinds.insert(sheet.clone(), (e.kind, at.to_string()));
                }
            }
        }
    }
    problems.extend(transition_problems(spec, &mut seen_ids, &mut seen_out));
    problems
}

/// What is wrong with the spec's transition sets, each naming its set.
fn transition_problems(
    spec: &AssetSpec,
    ids: &mut HashSet<String>,
    outs: &mut HashMap<String, String>,
) -> Vec<String> {
    let mut problems = Vec::new();
    let kinds: HashMap<&str, AssetKind> = spec
        .entries
        .iter()
        .map(|e| (e.id.as_str(), e.kind))
        .collect();
    let material = |problems: &mut Vec<String>, at: &str, field: &str, id: Option<&str>| {
        let Some(id) = id else { return };
        match kinds.get(id) {
            None => problems.push(format!("{at}: {field} \"{id}\" names no entry.")),
            Some(AssetKind::Texture) => {}
            Some(kind) => problems.push(format!(
                "{at}: {field} \"{id}\" is a {}; a transition is drawn from textures.",
                kind.as_str()
            )),
        }
    };
    for t in &spec.transitions {
        let at = if t.id.is_empty() { "(no id)" } else { &t.id };
        if !is_id(&t.id) {
            problems.push(format!("{at}: {ID_RULE}"));
        }
        if !ids.insert(t.id.clone()) {
            problems.push(format!("{at}: duplicate id."));
        }
        // The material checks come before the shape checks, as in the
        // TypeScript, where they push while `shapeProblems` is collecting.
        let a = (!t.a.is_empty()).then_some(t.a.as_str());
        material(&mut problems, at, "a", a);
        material(&mut problems, at, "b", t.b.as_deref());
        material(&mut problems, at, "cap", t.cap.as_deref());
        problems.extend(shape_problems(at, t));
        if js_trim(&t.out).is_empty() {
            problems.push(format!("{at}: no output path."));
        } else if escapes_workdir(&t.out) {
            problems.push(format!(
                "{at}: the output path \"{}\" is outside the working directory.",
                t.out
            ));
        } else if let Some(by) = outs.get(&t.out) {
            problems.push(format!(
                "{at}: writes to \"{}\", which {by} also writes to.",
                t.out
            ));
        } else {
            outs.insert(t.out.clone(), at.to_string());
        }
    }
    problems
}

/// What is wrong with a set's view and how its materials combine.
fn shape_problems(at: &str, t: &TransitionEntry) -> Vec<String> {
    let mut problems = Vec::new();
    if t.a.is_empty() {
        problems.push(format!("{at}: names no material as \"a\"."));
    }
    let top = t.view == TransitionView::Top;
    if top && t.b.as_deref().is_none_or(str::is_empty) {
        problems.push(format!("{at}: a top set needs a second material as \"b\"."));
    }
    if top && t.cap.as_deref().is_some_and(|c| !c.is_empty()) {
        problems.push(format!("{at}: only a side set has a cap."));
    }
    if !top && t.b.as_deref().is_some_and(|b| !b.is_empty()) {
        problems.push(format!(
            "{at}: a side set is ground against air; drop \"b\" (a surface goes in \"cap\")."
        ));
    }
    if !t.a.is_empty()
        && (t.b.as_deref() == Some(t.a.as_str()) || t.cap.as_deref() == Some(t.a.as_str()))
    {
        problems.push(format!("{at}: both materials are \"{}\".", t.a));
    }
    problems
}

// ---------------------------------------------------------------------------
// Rendering (`renderAssetSpec`).
// ---------------------------------------------------------------------------

/// The file text: `JSON.stringify(spec, null, 2)` plus a newline.
fn render_asset_spec(spec: &AssetSpec) -> String {
    let mut buf = Vec::new();
    let mut ser = serde_json::Serializer::with_formatter(&mut buf, JsFormatter::default());
    // Serializing these structs into a Vec cannot fail: every map key is a
    // string and writing to a Vec does not error.
    spec.serialize(&mut ser)
        .expect("an asset spec always serializes");
    // serde_json writes only valid UTF-8.
    let mut text = String::from_utf8(buf).expect("serde_json writes UTF-8");
    text.push('\n');
    text
}

/// serde_json's pretty printer with two-space indents, but with floats
/// written the way JavaScript writes numbers (`1`, not `1.0`). Its string
/// escaping already matches `JSON.stringify`.
struct JsFormatter(PrettyFormatter<'static>);

impl Default for JsFormatter {
    fn default() -> Self {
        JsFormatter(PrettyFormatter::with_indent(b"  "))
    }
}

impl Formatter for JsFormatter {
    fn write_f64<W: ?Sized + io::Write>(&mut self, writer: &mut W, value: f64) -> io::Result<()> {
        writer.write_all(js_number_string(value).as_bytes())
    }

    fn write_f32<W: ?Sized + io::Write>(&mut self, writer: &mut W, value: f32) -> io::Result<()> {
        self.write_f64(writer, f64::from(value))
    }

    fn begin_array<W: ?Sized + io::Write>(&mut self, writer: &mut W) -> io::Result<()> {
        self.0.begin_array(writer)
    }

    fn end_array<W: ?Sized + io::Write>(&mut self, writer: &mut W) -> io::Result<()> {
        self.0.end_array(writer)
    }

    fn begin_array_value<W: ?Sized + io::Write>(
        &mut self,
        writer: &mut W,
        first: bool,
    ) -> io::Result<()> {
        self.0.begin_array_value(writer, first)
    }

    fn end_array_value<W: ?Sized + io::Write>(&mut self, writer: &mut W) -> io::Result<()> {
        self.0.end_array_value(writer)
    }

    fn begin_object<W: ?Sized + io::Write>(&mut self, writer: &mut W) -> io::Result<()> {
        self.0.begin_object(writer)
    }

    fn end_object<W: ?Sized + io::Write>(&mut self, writer: &mut W) -> io::Result<()> {
        self.0.end_object(writer)
    }

    fn begin_object_key<W: ?Sized + io::Write>(
        &mut self,
        writer: &mut W,
        first: bool,
    ) -> io::Result<()> {
        self.0.begin_object_key(writer, first)
    }

    fn begin_object_value<W: ?Sized + io::Write>(&mut self, writer: &mut W) -> io::Result<()> {
        self.0.begin_object_value(writer)
    }

    fn end_object_value<W: ?Sized + io::Write>(&mut self, writer: &mut W) -> io::Result<()> {
        self.0.end_object_value(writer)
    }
}

// ---------------------------------------------------------------------------
// JavaScript string and number rules.
// ---------------------------------------------------------------------------

/// Whitespace as `String.prototype.trim` sees it. Unlike Rust's `trim`, this
/// includes U+FEFF and excludes U+0085.
fn is_js_whitespace(c: char) -> bool {
    matches!(
        c,
        '\u{9}' | '\u{A}' | '\u{B}' | '\u{C}' | '\u{D}' | ' ' | '\u{A0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200A}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202F}'
                | '\u{205F}'
                | '\u{3000}'
                | '\u{FEFF}'
    )
}

/// `String.prototype.trim`.
fn js_trim(s: &str) -> &str {
    s.trim_matches(is_js_whitespace)
}

/// A number as JavaScript's `String(n)` writes it: shortest round-trip
/// digits, positional from 1e-6 up to 1e21, exponent form outside that.
fn js_number_string(x: f64) -> String {
    if x.is_nan() {
        return "NaN".to_string();
    }
    if x.is_infinite() {
        return if x > 0.0 { "Infinity" } else { "-Infinity" }.to_string();
    }
    if x == 0.0 {
        return "0".to_string();
    }
    if x < 0.0 {
        return format!("-{}", js_number_string(-x));
    }
    // Rust's `{:e}` gives the shortest round-trip digits, e.g. "1.5e-7".
    let sci = format!("{x:e}");
    let (mantissa, exp) = sci.split_once('e').unwrap_or((sci.as_str(), "0"));
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let exp: i32 = exp.parse().unwrap_or(0);
    let k = digits.len() as i32;
    let n = exp + 1;
    if k <= n && n <= 21 {
        format!("{digits}{}", "0".repeat((n - k) as usize))
    } else if 0 < n && n <= 21 {
        let (whole, frac) = digits.split_at(n as usize);
        format!("{whole}.{frac}")
    } else if -6 < n && n <= 0 {
        format!("0.{}{digits}", "0".repeat((-n) as usize))
    } else {
        let e = n - 1;
        let sign = if e >= 0 { '+' } else { '-' };
        let (first, rest) = digits.split_at(1);
        if rest.is_empty() {
            format!("{first}e{sign}{}", e.abs())
        } else {
            format!("{first}.{rest}e{sign}{}", e.abs())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str, kind: &str) -> Value {
        json!({ "id": id, "kind": kind, "prompt": format!("a {id}") })
    }

    /// What `renderAssetSpec` writes for one coin, taken from the TypeScript.
    const COIN_SPEC: &str = r#"{
  "version": 1,
  "style": {
    "prompt": "pixel art"
  },
  "anchor": {
    "image": "assets/haruspex-anchor.png",
    "recipe": "assets/haruspex-anchor.json"
  },
  "normalize": {
    "target_size": 32,
    "upscale": 16,
    "palette_size": 32,
    "palette": [],
    "background": {
      "color": 4278255615,
      "tolerance": 40,
      "hue_tolerance_deg": 20,
      "min_saturation": 90,
      "min_value": 60,
      "auto_detect": true
    },
    "crop": {
      "enabled": true,
      "margin": 1,
      "min_island_fraction": 0.05
    },
    "outline": {
      "enabled": true,
      "color": 437918463,
      "width": 2
    },
    "checks": {
      "alpha_min": 0.05,
      "alpha_max": 0.95,
      "entropy_min": 1,
      "palette_distance_max": 0.15
    },
    "by_kind": {
      "texture": {
        "crop_enabled": false,
        "outline_enabled": false,
        "background_auto": false,
        "alpha_min": 0.999,
        "alpha_max": 1
      }
    }
  },
  "entries": [
    {
      "id": "coin",
      "kind": "sprite",
      "prompt": "a gold coin",
      "out": "assets/generated/sprite/coin.png"
    }
  ]
}
"#;

    #[test]
    fn renders_a_small_spec_exactly_as_the_window_does() {
        let d = derive_plan_asset_spec(&json!({
            "style": { "prompt": "pixel art" },
            "entries": [{ "id": "coin", "kind": "sprite", "prompt": "a gold coin" }]
        }));
        assert_eq!(d.problems, Vec::<String>::new());
        assert_eq!(d.rendered, COIN_SPEC);
        assert_eq!(
            d.entries,
            vec![("coin".into(), "assets/generated/sprite/coin.png".into())]
        );
        assert_eq!(d.target_size, Some(32));
    }

    #[test]
    fn renders_every_derived_field_exactly_as_the_window_does() {
        // Output taken from the TypeScript for the same payload.
        let d = derive_plan_asset_spec(&json!({
            "style": { "prompt": "  chunky pixel art ", "negativePrompt": "blurry" },
            "targetSize": 16,
            "anchorSheet": "Items",
            "entries": [
                {
                    "id": "coin", "kind": "icon", "prompt": "a coin", "sheet": "Items",
                    "size": 64, "negativePrompt": " text ", "notes": "shop \"gold\"\n"
                },
                { "id": "grass", "kind": "texture", "prompt": "short grass", "sheet": "ground" },
                { "id": "dirt", "kind": "texture", "prompt": "dirt" },
                { "id": "Bad", "kind": "sprite", "prompt": "x" },
                { "id": "coin", "prompt": "again" },
                { "id": "empty", "prompt": " " }
            ],
            "transitions": [
                { "id": "grass_dirt", "view": "top", "a": "grass", "b": "dirt", "cap": "grass" },
                { "view": "side", "a": "dirt", "cap": "grass", "b": "x" }
            ]
        }));
        assert_eq!(d.rejected, vec!["Bad", "coin", "empty"]);
        assert!(!d.style_fallback);
        assert_eq!(d.style_prompt, "chunky pixel art");
        assert_eq!(d.problems, Vec::<String>::new());
        assert_eq!(d.target_size, Some(16));
        let head =
            "{\n  \"version\": 1,\n  \"style\": {\n    \"prompt\": \"chunky pixel art\",\n    \
                    \"negativePrompt\": \"blurry\"\n  },\n  \"anchor\": {\n    \"image\": \
                    \"assets/haruspex-anchor.png\",\n    \"recipe\": \
                    \"assets/haruspex-anchor.json\",\n    \"sheet\": \"items\"\n  },\n  \
                    \"normalize\": {\n    \"target_size\": 16,\n";
        assert!(d.rendered.starts_with(head), "{}", d.rendered);
        let tail = r#"  "entries": [
    {
      "id": "coin",
      "kind": "icon",
      "sheet": "items",
      "prompt": "a coin",
      "negativePrompt": "text",
      "out": "assets/generated/icon/coin.png",
      "size": 64,
      "notes": "shop \"gold\""
    },
    {
      "id": "grass",
      "kind": "texture",
      "prompt": "short grass",
      "out": "assets/generated/texture/grass.png",
      "seamless": true
    },
    {
      "id": "dirt",
      "kind": "texture",
      "prompt": "dirt",
      "out": "assets/generated/texture/dirt.png",
      "seamless": true
    }
  ],
  "transitions": [
    {
      "id": "grass_dirt",
      "view": "top",
      "a": "grass",
      "b": "dirt",
      "out": "assets/generated/transition/grass_dirt.png"
    },
    {
      "id": "dirt_platform",
      "view": "side",
      "a": "dirt",
      "cap": "grass",
      "out": "assets/generated/transition/dirt_platform.png"
    }
  ]
}
"#;
        assert!(d.rendered.ends_with(tail), "{}", d.rendered);
    }

    #[test]
    fn reports_problems_in_the_windows_words_and_order() {
        // Problems taken from the TypeScript for the same payload.
        let d = derive_plan_asset_spec(&json!({
            "style": "x",
            "entries": [
                { "id": "coin", "kind": "icon", "prompt": "a", "sheet": "items", "size": 48 },
                { "id": "sword", "kind": "sprite", "prompt": "b", "sheet": "items", "size": 1.5 }
            ],
            "transitions": [
                { "view": "top", "a": "lava", "b": "sword" },
                { "view": "side", "a": "", "cap": "x" },
                { "id": "coin", "view": "side", "a": "coin", "cap": "coin" }
            ]
        }));
        assert_eq!(
            d.problems,
            vec![
                "coin: size 48 is not a positive power of two.",
                "sword: size 1.5 is not a positive power of two.",
                "sword: sheet \"items\" mixes a sprite with coin, a icon; a sheet holds one kind.",
                "lava_to_sword: a \"lava\" names no entry.",
                "lava_to_sword: b \"sword\" is a sprite; a transition is drawn from textures.",
                "coin_platform: a \"coin\" is a icon; a transition is drawn from textures.",
                "coin_platform: cap \"coin\" is a icon; a transition is drawn from textures.",
                "coin_platform: both materials are \"coin\".",
            ]
        );
        assert_eq!(d.rendered, "");
    }

    #[test]
    fn reads_entries_a_model_sent_as_a_json_string() {
        let raw = json!({
            "style": "{\"prompt\":\"pixel art\"}",
            "entries": serde_json::to_string(&json!([
                entry("coin", "sprite"),
                entry("grass", "texture")
            ]))
                .unwrap()
        });
        let d = derive_plan_asset_spec(&raw);
        assert!(d.rejected.is_empty());
        let ids: Vec<&str> = d.entries.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(ids, ["coin", "grass"]);
        assert_eq!(d.style_prompt, "pixel art");
    }

    #[test]
    fn takes_nothing_from_entries_that_are_not_a_list() {
        for entries in [json!("coin, grass"), json!(42), json!(true)] {
            let d = derive_plan_asset_spec(&json!({ "entries": entries }));
            assert!(d.entries.is_empty());
            assert!(d.rejected.is_empty());
            assert!(d.problems.is_empty());
            assert_eq!(d.rendered, "");
        }
    }

    #[test]
    fn reads_a_bare_object_as_a_list_of_one() {
        let d = derive_plan_asset_spec(&json!({ "entries": entry("coin", "sprite") }));
        assert_eq!(d.entries.len(), 1);
    }

    #[test]
    fn keeps_sheets_and_the_anchor_sheet_and_draws_at_the_plan_size() {
        let d = derive_plan_asset_spec(&json!({
            "targetSize": "32",
            "anchorSheet": "Items",
            "entries": [
                { "id": "coin", "kind": "sprite", "prompt": "a coin", "sheet": "Items" },
                { "id": "potion", "kind": "sprite", "prompt": "a potion", "sheet": "items" },
                { "id": "grass", "kind": "texture", "prompt": "grass", "sheet": "items" }
            ]
        }));
        assert_eq!(d.target_size, Some(32));
        assert!(d.rendered.contains("\"sheet\": \"items\"\n  },"));
        assert_eq!(d.rendered.matches("\"sheet\": \"items\"").count(), 3);
    }

    #[test]
    fn drops_an_anchor_sheet_no_entry_uses() {
        let d = derive_plan_asset_spec(&json!({
            "anchorSheet": "vehicles",
            "entries": [{ "id": "coin", "kind": "sprite", "prompt": "a coin", "sheet": "items" }]
        }));
        assert!(!d.rendered.contains("\"sheet\": \"vehicles\""));
        assert!(d
            .rendered
            .contains("\"recipe\": \"assets/haruspex-anchor.json\"\n  },"));
    }

    #[test]
    fn ignores_a_size_that_is_not_a_sprite_edge() {
        for target in [json!(0), json!(3), json!(1024), json!(32.5), json!("big")] {
            let d = derive_plan_asset_spec(&json!({ "targetSize": target, "entries": [] }));
            assert_eq!(d.target_size, Some(DEFAULT_TARGET_SIZE), "{target}");
        }
        let d = derive_plan_asset_spec(&json!({ "targetSize": 64.0, "entries": [] }));
        assert_eq!(d.target_size, Some(64));
    }

    #[test]
    fn rejects_ids_the_plan_cannot_use() {
        let d = derive_plan_asset_spec(&json!({
            "entries": [
                entry("Iron Sword", "sprite"),
                entry("coin", "sprite"),
                entry("coin", "icon"),
                { "kind": "sprite", "prompt": "nameless" },
                { "id": "potion", "kind": "sprite" },
                null,
                "a string"
            ]
        }));
        assert_eq!(
            d.rejected,
            vec![
                "Iron Sword",
                "coin",
                "(an entry with no id)",
                "potion",
                "(an entry with no id)",
                "(an entry with no id)"
            ]
        );
        assert_eq!(d.entries.len(), 1);
    }

    #[test]
    fn accepts_a_plain_string_style() {
        let d = derive_plan_asset_spec(&json!({
            "style": "chunky pixel art, dark outlines",
            "entries": [entry("coin", "sprite")]
        }));
        assert_eq!(d.style_prompt, "chunky pixel art, dark outlines");
        assert!(!d.style_fallback);
    }

    #[test]
    fn falls_back_to_a_neutral_style_rather_than_losing_the_art() {
        for style in [Value::Null, json!({ "prompt": "  " }), json!(42)] {
            let d = derive_plan_asset_spec(&json!({
                "style": style,
                "entries": [entry("coin", "sprite")]
            }));
            assert_eq!(d.style_prompt, FALLBACK_STYLE);
            assert!(d.style_fallback);
            assert_eq!(d.entries.len(), 1);
            assert!(d.problems.is_empty());
        }
    }

    #[test]
    fn takes_the_plans_transition_ids_as_given() {
        let d = derive_plan_asset_spec(&json!({
            "style": { "prompt": "x" },
            "entries": [entry("grass", "texture"), entry("water", "texture")],
            "transitions": [
                { "id": "shore", "view": "top", "a": "grass", "b": "water" },
                { "id": "Bad Id", "view": "top", "a": "water", "b": "grass" }
            ]
        }));
        assert!(d.problems.is_empty(), "{:?}", d.problems);
        assert!(d.rendered.contains("\"id\": \"shore\""));
        assert!(d.rendered.contains("\"id\": \"water_to_grass\""));
    }

    #[test]
    fn leaves_transitions_out_when_there_are_none() {
        let d = derive_plan_asset_spec(&json!({ "entries": [entry("coin", "sprite")] }));
        assert!(!d.rendered.contains("transitions"));
        assert!(!d.rendered.contains("null"));
    }

    #[test]
    fn names_a_transition_material_that_is_missing_or_not_a_texture() {
        let d = derive_plan_asset_spec(&json!({
            "entries": [entry("grass", "texture"), entry("well", "sprite")],
            "transitions": [
                { "view": "top", "a": "grass", "b": "Lava" },
                { "view": "top", "a": "well", "b": "grass" }
            ]
        }));
        let all = d.problems.join("\n");
        assert!(all.contains("b \"Lava\" names no entry"), "{all}");
        assert!(all.contains("a \"well\" is a sprite"), "{all}");
    }

    #[test]
    fn sheet_names_are_slugified_or_dropped() {
        let s = |v: Value, k| sheet_name(Some(&v), k);
        assert_eq!(
            s(json!("Small Items"), AssetKind::Sprite).as_deref(),
            Some("small_items")
        );
        assert_eq!(
            s(json!("  characters "), AssetKind::Icon).as_deref(),
            Some("characters")
        );
        assert_eq!(s(json!("ground"), AssetKind::Texture), None);
        assert_eq!(s(json!("!!!"), AssetKind::Sprite), None);
        assert_eq!(s(json!(42), AssetKind::Sprite), None);
        assert_eq!(sheet_name(None, AssetKind::Sprite), None);
    }

    #[test]
    fn slugifies_and_deduplicates_ids() {
        assert_eq!(slugify("Iron Sword (rusty)"), "iron_sword_rusty");
        assert_eq!(slugify("  spaced  out  "), "spaced_out");
        assert_eq!(slugify("2 handed axe"), "a_2_handed_axe");
        assert_eq!(slugify("!!!"), "asset");
        assert_eq!(slugify(&"x".repeat(80)).len(), 48);
        let mut taken = HashSet::new();
        let ids: Vec<String> = ["Iron Sword", "iron sword", "IRON  SWORD"]
            .iter()
            .map(|t| {
                let id = unique_id(t, &taken);
                taken.insert(id.clone());
                id
            })
            .collect();
        assert_eq!(ids, ["iron_sword", "iron_sword_2", "iron_sword_3"]);
        let long = slugify(&"x".repeat(80));
        let id = unique_id(&"x".repeat(80), &HashSet::from([long]));
        assert!(is_id(&id) && id.len() <= 48, "{id}");
    }

    #[test]
    fn checks_ids_paths_and_sizes_like_the_window() {
        for id in [
            "Sword",
            "1sword",
            "iron sword",
            "a",
            &"x".repeat(49),
            "iron-sword",
        ] {
            assert!(!is_id(id), "{id}");
        }
        assert!(is_id("iron_sword"));
        for out in [
            "../evil.png",
            "/etc/passwd",
            "C:\\windows\\evil.png",
            "a/../../b.png",
        ] {
            assert!(escapes_workdir(out), "{out}");
        }
        assert!(!escapes_workdir("a/my..thing.png"));
        for size in [30.0, 0.0, -32.0, 33.0, 1.5] {
            assert!(!is_power_of_two(size), "{size}");
        }
        for size in [1.0, 2.0, 64.0, 4096.0] {
            assert!(is_power_of_two(size), "{size}");
        }
    }

    #[test]
    fn formats_numbers_as_javascript_does() {
        let cases = [
            (1.0, "1"),
            (0.05, "0.05"),
            (0.999, "0.999"),
            (1.5, "1.5"),
            (4278255615.0, "4278255615"),
            (0.000001, "0.000001"),
            (1e-7, "1e-7"),
            (1.5e-7, "1.5e-7"),
            (1e21, "1e+21"),
            (123456789012345680000.0, "123456789012345680000"),
            (-2.5, "-2.5"),
        ];
        for (n, want) in cases {
            assert_eq!(js_number_string(n), want);
        }
    }

    #[test]
    fn trims_as_javascript_does() {
        assert_eq!(js_trim("\u{FEFF} coin \n"), "coin");
        assert_eq!(js_trim("\u{85}coin"), "\u{85}coin");
    }

    #[test]
    fn recovers_a_list_with_text_after_it() {
        let d = derive_plan_asset_spec(&json!({
            "entries": "[{\"id\":\"coin\",\"kind\":\"sprite\",\"prompt\":\"a coin\"}], \"x\": 1}"
        }));
        assert_eq!(d.entries.len(), 1);
    }

    #[test]
    fn offers_the_tool_with_the_windows_name_and_schema() {
        let tool = submit_plan_asset_spec_tool();
        let v = serde_json::to_value(&tool).unwrap();
        assert_eq!(v["function"]["name"], SUBMIT_PLAN_ASSET_SPEC_TOOL);
        assert_eq!(SUBMIT_PLAN_ASSET_SPEC_TOOL, "submit_plan_asset_spec");
        let params = &v["function"]["parameters"];
        assert_eq!(params["required"], json!(["style", "entries"]));
        assert_eq!(
            params["properties"]["entries"]["items"]["required"],
            json!(["id", "kind", "prompt"])
        );
        assert_eq!(
            params["properties"]["transitions"]["items"]["required"],
            json!(["view", "a"])
        );
    }

    #[test]
    fn keeps_the_prompt_rules_line_for_line() {
        assert_eq!(KIND_RULE.len(), 10);
        assert!(KIND_RULE[0].starts_with("   - `kind`: `texture` ONLY"));
        assert_eq!(TRANSITION_RULE.len(), 6);
        assert!(TRANSITION_RULE[5].ends_with("texture entries in your list."));
    }
}
