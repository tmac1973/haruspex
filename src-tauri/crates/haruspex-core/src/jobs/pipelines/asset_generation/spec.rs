//! The asset spec as the asset job reads it from `assets.json`.
//!
//! Ports the types and `joinNegativePrompts` of `src/lib/assets/spec/types.ts`,
//! `parseAssetSpec` (`src/lib/assets/spec/parse.ts`) and the default paths of
//! `src/lib/assets/spec/paths.ts`. Guided planning writes the spec from its own
//! structs in `jobs::specs::assets`; these are the ones a run reads and edits.
//!
//! The profile, the kind and the transition view are the image pipeline's own
//! types (`image_ops`), so the spec and the pipeline cannot disagree.

use serde::Serialize;
use serde_json::{Map, Value};

use crate::image_ops::profile::{AssetKind, NormalizeProfile};
use crate::image_ops::texture::transition::TransitionView;
use crate::job_images::LoraRef;

/// Where the spec lives when the job names no path.
pub const DEFAULT_SPEC_PATH: &str = "assets/haruspex-assets.json";
pub const DEFAULT_ANCHOR_IMAGE: &str = "assets/haruspex-anchor.png";
pub const DEFAULT_ANCHOR_RECIPE: &str = "assets/haruspex-anchor.json";

/// The kind as the spec writes it.
pub fn kind_name(kind: AssetKind) -> &'static str {
    match kind {
        AssetKind::Sprite => "sprite",
        AssetKind::Texture => "texture",
        AssetKind::Icon => "icon",
    }
}

/// One image the project needs.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetEntry {
    /// Assigned by the runner, never by the model.
    pub id: String,
    pub kind: AssetKind,
    pub prompt: String,
    /// Output path, relative to the working folder.
    pub out: String,
    /// Overrides the profile's `target_size` for this entry only. A float
    /// because a hand-edited spec may say anything; validation checks it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<f64>,
    /// A texture is seamless unless it says otherwise; anything else is not
    /// unless it says so.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seamless: Option<bool>,
    /// The sheet this entry is drawn on, with the others that share the name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sheet: Option<String>,
    /// Pins this entry's seed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seed: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub negative_prompt: Option<String>,
    /// For whoever reads the file. No code reads it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    /// Why the last check failed, when every attempt was rejected.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rejected: Option<String>,
    /// A code-drawn texture's recipe, kept as written. Rust checks it when
    /// it draws (`image_ops::texture::validate`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recipe: Option<Value>,
    /// What the recipe draws, in one line. The judge checks a tile against it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub drawn: Option<String>,
    /// Every tile file of a code-drawn texture, `out` first.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub variants: Option<Vec<String>>,
}

/// Where the committed anchor lives, relative to the working folder.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AnchorRef {
    pub image: String,
    pub recipe: String,
    /// The sheet that serves as the style anchor. Unset means the first
    /// sheet of sprites.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sheet: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetStyle {
    /// Added to every entry's prompt.
    pub prompt: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub negative_prompt: Option<String>,
    /// Pins the checkpoint for the whole set.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The only source of LoRAs. `None` rather than an empty list.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub loras: Option<Vec<LoraRef>>,
}

/// A transition set: the edge tiles where two textures meet (`top`), or
/// platform ground against air (`side`).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TransitionEntry {
    pub id: String,
    pub view: TransitionView,
    /// A texture entry: material A, or the solid ground.
    pub a: String,
    /// A texture entry: material B. Top sets only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub b: Option<String>,
    /// A texture entry drawn on upward faces. Side sets only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cap: Option<String>,
    pub out: String,
    /// Kept as written. Rust checks it when the set is drawn.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub edge: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rejected: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct AssetSpec {
    pub version: u32,
    pub style: AssetStyle,
    pub anchor: AnchorRef,
    pub normalize: NormalizeProfile,
    pub entries: Vec<AssetEntry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transitions: Option<Vec<TransitionEntry>>,
    /// Top-level keys we did not recognise, kept so a user's own notes
    /// survive a job that rewrites the file.
    #[serde(flatten)]
    pub unknown: Map<String, Value>,
}

/// The negative prompt for one entry: the entry's own, then the style's.
pub fn join_negative_prompts(entry: Option<&str>, style: Option<&str>) -> String {
    [entry, style]
        .iter()
        .map(|s| s.unwrap_or("").trim())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(", ")
}

const KNOWN_KEYS: &[&str] = &[
    "version",
    "style",
    "anchor",
    "normalize",
    "entries",
    "transitions",
];

fn string_or(v: Option<&Value>, fallback: &str) -> String {
    v.and_then(Value::as_str).unwrap_or(fallback).to_string()
}

fn optional_str(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(String::from)
}

fn kind(v: Option<&Value>) -> AssetKind {
    match v.and_then(Value::as_str) {
        Some("texture") => AssetKind::Texture,
        Some("icon") => AssetKind::Icon,
        _ => AssetKind::Sprite,
    }
}

fn loras(v: Option<&Value>) -> Option<Vec<LoraRef>> {
    let list = v?.as_array()?;
    let out: Vec<LoraRef> = list
        .iter()
        .filter(|l| l.is_object())
        .map(|l| LoraRef {
            name: string_or(l.get("name"), ""),
            strength: l.get("strength").and_then(Value::as_f64).unwrap_or(1.0),
        })
        .filter(|l| !l.name.is_empty())
        .collect();
    (!out.is_empty()).then_some(out)
}

fn transition(raw: &Value) -> Option<TransitionEntry> {
    let t = raw.as_object()?;
    Some(TransitionEntry {
        id: string_or(t.get("id"), ""),
        view: if t.get("view").and_then(Value::as_str) == Some("side") {
            TransitionView::Side
        } else {
            TransitionView::Top
        },
        a: string_or(t.get("a"), ""),
        b: optional_str(t.get("b")),
        cap: optional_str(t.get("cap")),
        out: string_or(t.get("out"), ""),
        edge: t
            .get("edge")
            .filter(|e| e.is_object() || e.is_array())
            .cloned(),
        rejected: optional_str(t.get("rejected")),
        notes: optional_str(t.get("notes")),
    })
}

/// A seed as a backend takes it. A number that is not a whole, non-negative
/// one is dropped.
fn seed(v: Option<&Value>) -> Option<u64> {
    let v = v?;
    v.as_u64().or_else(|| {
        v.as_f64()
            .filter(|n| n.is_finite() && *n >= 0.0 && n.fract() == 0.0)
            .map(|n| n as u64)
    })
}

fn entry(raw: &Value) -> Option<AssetEntry> {
    let e = raw.as_object()?;
    let k = kind(e.get("kind"));
    let seamless = match e.get("seamless").and_then(Value::as_bool) {
        Some(b) => Some(b),
        None if k == AssetKind::Texture => Some(true),
        None => None,
    };
    let variants = e.get("variants").and_then(Value::as_array).and_then(|vs| {
        vs.iter()
            .map(|v| v.as_str().map(String::from))
            .collect::<Option<Vec<_>>>()
    });
    Some(AssetEntry {
        id: string_or(e.get("id"), ""),
        kind: k,
        prompt: string_or(e.get("prompt"), ""),
        out: string_or(e.get("out"), ""),
        size: e.get("size").and_then(Value::as_f64),
        seamless,
        sheet: optional_str(e.get("sheet")),
        seed: seed(e.get("seed")),
        negative_prompt: optional_str(e.get("negativePrompt")),
        notes: optional_str(e.get("notes")),
        rejected: optional_str(e.get("rejected")),
        recipe: e.get("recipe").filter(|r| r.is_object()).cloned(),
        drawn: optional_str(e.get("drawn")),
        variants,
    })
}

fn style(raw: Option<&Value>) -> AssetStyle {
    let empty = Map::new();
    let s = raw.and_then(Value::as_object).unwrap_or(&empty);
    AssetStyle {
        prompt: string_or(s.get("prompt"), ""),
        negative_prompt: optional_str(s.get("negativePrompt")),
        model: optional_str(s.get("model")),
        loras: loras(s.get("loras")),
    }
}

/// Parse a spec. Errors only when the file is not a spec at all: what a spec
/// can say but says wrongly is validation's job.
///
/// One difference from the TypeScript: the `normalize` profile is read into
/// the pipeline's typed profile here, so a profile with a missing or
/// mistyped field is an error now rather than later.
pub fn parse_asset_spec(json: &str) -> Result<AssetSpec, Vec<String>> {
    let raw: Value = serde_json::from_str(json)
        .map_err(|e| vec![format!("The spec is not valid JSON — {e}")])?;
    let Some(o) = raw.as_object() else {
        return Err(vec!["The spec must be a JSON object.".into()]);
    };
    let Some(entries) = o.get("entries").and_then(Value::as_array) else {
        return Err(vec!["The spec has no \"entries\" array.".into()]);
    };
    let Some(normalize) = o.get("normalize").filter(|n| n.is_object() || n.is_array()) else {
        return Err(vec!["The spec has no \"normalize\" profile.".into()]);
    };
    let normalize: NormalizeProfile = serde_json::from_value(normalize.clone()).map_err(|e| {
        vec![format!(
            "The spec's \"normalize\" profile is malformed — {e}"
        )]
    })?;

    let empty = Map::new();
    let anchor = o.get("anchor").and_then(Value::as_object).unwrap_or(&empty);
    let unknown: Map<String, Value> = o
        .iter()
        .filter(|(k, _)| !KNOWN_KEYS.contains(&k.as_str()))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();

    Ok(AssetSpec {
        version: 1,
        style: style(o.get("style")),
        anchor: AnchorRef {
            image: string_or(anchor.get("image"), DEFAULT_ANCHOR_IMAGE),
            recipe: string_or(anchor.get("recipe"), DEFAULT_ANCHOR_RECIPE),
            sheet: optional_str(anchor.get("sheet")),
        },
        normalize,
        entries: entries.iter().filter_map(entry).collect(),
        transitions: o
            .get("transitions")
            .and_then(Value::as_array)
            .map(|ts| ts.iter().filter_map(transition).collect()),
        unknown,
    })
}

/// Test builders, as `_fixtures.ts` makes them.
#[cfg(test)]
pub(crate) mod fixtures {
    use std::collections::BTreeMap;

    use super::*;

    pub fn profile() -> NormalizeProfile {
        NormalizeProfile {
            palette_size: 16,
            by_kind: BTreeMap::new(),
            ..NormalizeProfile::default()
        }
    }

    pub fn entry(id: &str) -> AssetEntry {
        AssetEntry {
            id: id.into(),
            kind: AssetKind::Sprite,
            prompt: format!("a {id}"),
            out: format!("out/{id}.png"),
            size: None,
            seamless: None,
            sheet: None,
            seed: None,
            negative_prompt: None,
            notes: None,
            rejected: None,
            recipe: None,
            drawn: None,
            variants: None,
        }
    }

    pub fn spec() -> AssetSpec {
        AssetSpec {
            version: 1,
            style: AssetStyle {
                prompt: "flat pixel art".into(),
                ..AssetStyle::default()
            },
            anchor: AnchorRef {
                image: "a/anchor.png".into(),
                recipe: "a/anchor.json".into(),
                sheet: None,
            },
            normalize: profile(),
            entries: Vec::new(),
            transitions: None,
            unknown: Map::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile_json() -> Value {
        serde_json::to_value(NormalizeProfile::default()).unwrap()
    }

    fn parse(v: Value) -> Result<AssetSpec, Vec<String>> {
        parse_asset_spec(&v.to_string())
    }

    #[test]
    fn negative_prompts_join_entry_first_and_skip_blanks() {
        assert_eq!(join_negative_prompts(Some(" a "), Some("b")), "a, b");
        assert_eq!(join_negative_prompts(None, Some("b")), "b");
        assert_eq!(join_negative_prompts(Some("  "), None), "");
    }

    #[test]
    fn a_file_that_is_not_a_spec_is_an_error() {
        assert!(parse_asset_spec("{ nope").unwrap_err()[0].starts_with("The spec is not valid"));
        assert_eq!(
            parse(serde_json::json!([])).unwrap_err(),
            vec!["The spec must be a JSON object."]
        );
        assert_eq!(
            parse(serde_json::json!({ "normalize": profile_json() })).unwrap_err(),
            vec!["The spec has no \"entries\" array."]
        );
        assert_eq!(
            parse(serde_json::json!({ "entries": [] })).unwrap_err(),
            vec!["The spec has no \"normalize\" profile."]
        );
    }

    #[test]
    fn missing_fields_take_their_defaults() {
        let spec = parse(serde_json::json!({
            "normalize": profile_json(),
            "entries": [
                { "id": "grass", "kind": "texture", "prompt": "grass", "out": "g.png" },
                { "id": "sword", "kind": "weapon", "prompt": "a sword", "out": "s.png", "seed": 7 },
                "not an entry"
            ],
            "transitions": [{ "id": "t", "view": "other", "a": "grass", "b": "" }],
            "style": { "prompt": "pixel art", "loras": [{ "name": "x" }, { "name": "" }] },
            "mine": 1
        }))
        .unwrap();
        assert_eq!(spec.anchor.image, DEFAULT_ANCHOR_IMAGE);
        assert_eq!(spec.entries.len(), 2);
        assert_eq!(spec.entries[0].seamless, Some(true));
        assert_eq!(spec.entries[1].kind, AssetKind::Sprite);
        assert_eq!(spec.entries[1].seamless, None);
        assert_eq!(spec.entries[1].seed, Some(7));
        let t = &spec.transitions.as_ref().unwrap()[0];
        assert_eq!(t.view, TransitionView::Top);
        assert_eq!(t.b, None);
        let loras = spec.style.loras.unwrap();
        assert_eq!(loras.len(), 1);
        assert_eq!(loras[0].strength, 1.0);
        assert_eq!(spec.unknown.get("mine"), Some(&Value::from(1)));
    }
}
