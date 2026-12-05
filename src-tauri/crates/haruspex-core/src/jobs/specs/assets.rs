//! The asset spec guided planning writes from a finished plan.
//!
//! The plan's asset stage ends with a `submit_plan_asset_spec` call. This
//! module turns that call's arguments into the `assets.json` text: it derives
//! the spec, checks it, and renders it exactly as the window does.
//!
//! The derivation, the check and the rendering are the asset job's own
//! (`derive`, `validate` and `write` in `jobs::pipelines::asset_generation`),
//! so a plan's spec and a job's cannot drift apart. This module keeps the
//! tool, the argument coercion, and the JavaScript string and number rules
//! both use. The rendered text must match the TypeScript byte for byte, so
//! numbers are formatted the way JavaScript formats them.

use std::io;

use serde::Serialize;
use serde_json::ser::{Formatter, PrettyFormatter};
use serde_json::{json, Map, Value};

use crate::image_ops::profile::NormalizeProfile;
use crate::jobs::pipelines::asset_generation::derive::derive_plan_spec;
use crate::jobs::pipelines::asset_generation::validate::validate_asset_spec;
use crate::jobs::pipelines::asset_generation::write::render_asset_spec;
use crate::tools::ToolDefinition;

pub use crate::jobs::pipelines::asset_generation::derive::FALLBACK_STYLE;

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
/// arguments, on the shipped default profile.
///
/// The arguments are first coerced the way the window's tool registry does
/// (`coerceArgsToSchema`): a JSON string where the schema wants an object or a
/// list is parsed, and a numeric string becomes a number.
pub fn derive_plan_asset_spec(payload: &Value) -> DerivedAssetSpec {
    let derived = derive_plan_spec(payload, NormalizeProfile::default());
    let spec = derived.spec;
    let mut out = DerivedAssetSpec {
        entries: spec
            .entries
            .iter()
            .map(|e| (e.id.clone(), e.out.clone()))
            .collect(),
        target_size: Some(spec.normalize.target_size),
        style_prompt: spec.style.prompt.clone(),
        rejected: derived.rejected,
        style_fallback: derived.style_fallback,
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
// Argument coercion (`coerceArgsToSchema` for this tool's top-level fields).
// ---------------------------------------------------------------------------

/// The payload with its top-level fields coerced toward the tool's schema.
/// Anything that is not an object counts as an empty one. The job's
/// `submit_asset_spec` has the same fields, bar `targetSize`, so it is
/// coerced the same way.
pub(crate) fn coerce_payload(payload: &Value) -> Map<String, Value> {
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
// Validation and rendering rules (`validate.ts`, `write.ts`).
// ---------------------------------------------------------------------------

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
pub(crate) fn is_power_of_two(n: f64) -> bool {
    n.is_finite() && n.fract() == 0.0 && n > 0.0 && (to_int32(n) & to_int32(n - 1.0)) == 0
}

/// JavaScript's ToInt32 for a finite whole number.
fn to_int32(n: f64) -> i32 {
    n.rem_euclid(4_294_967_296.0) as u32 as i32
}

/// `JSON.stringify(value, null, 2)` plus a newline: what `renderAssetSpec`
/// writes. Keys come out in the order `value` serializes them.
pub(crate) fn render_json<T: Serialize + ?Sized>(value: &T) -> String {
    let mut buf = Vec::new();
    let mut ser = serde_json::Serializer::with_formatter(&mut buf, JsFormatter::default());
    // Serializing into a Vec cannot fail for the spec's types: every map key
    // is a string and writing to a Vec does not error.
    value
        .serialize(&mut ser)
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

    /// The profile's thresholds are `f32`. The window receives them as
    /// serde_json writes an `f32` (`0.05`, its shortest form), so that is the
    /// number JavaScript then writes back, not the wider `f64` it widens to.
    fn write_f32<W: ?Sized + io::Write>(&mut self, writer: &mut W, value: f32) -> io::Result<()> {
        let shortest: f64 = value.to_string().parse().unwrap_or(f64::from(value));
        self.write_f64(writer, shortest)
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
pub(crate) fn is_js_whitespace(c: char) -> bool {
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
pub(crate) fn js_trim(s: &str) -> &str {
    s.trim_matches(is_js_whitespace)
}

/// A number as JavaScript's `String(n)` writes it: shortest round-trip
/// digits, positional from 1e-6 up to 1e21, exponent form outside that.
pub(crate) fn js_number_string(x: f64) -> String {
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
    use std::collections::HashSet;

    use super::*;
    use crate::image_ops::profile::AssetKind;
    use crate::jobs::pipelines::asset_generation::derive::{is_id, sheet_name, slugify, unique_id};

    /// The shipped profile's target size.
    const DEFAULT_TARGET_SIZE: u32 = 32;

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
