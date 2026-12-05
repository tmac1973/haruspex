//! Turning a submitted asset list into a spec the job can run. Ports
//! `src/lib/agent/jobs/types/asset-generation/derive.ts` and the id and path
//! rules of `src/lib/assets/spec/paths.ts`.
//!
//! The model proposes titles, prompts and kinds. Everything the game will
//! later reference by name, ids and output paths, is assigned here, because a
//! model that renames a thing halfway down a list leaves the project pointing
//! at something that does not exist.
//!
//! Two derivations share the rules: the job's own (`derive_spec`, from a
//! `submit_asset_spec` call) and guided planning's (`derive_plan_spec`, from
//! `submit_plan_asset_spec`, which `jobs::specs::assets` checks and renders).
//! Both coerce their payload first, the way the window's tool registry does
//! (`coerceArgsToSchema`), since a forced turn hands over the raw arguments.

use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value};

use crate::image_ops::profile::{AssetKind, NormalizeProfile};
use crate::image_ops::texture::transition::TransitionView;
use crate::jobs::specs::assets::{coerce_payload, js_trim};

use super::spec::{
    kind_name, AnchorRef, AssetEntry, AssetSpec, AssetStyle, TransitionEntry, DEFAULT_ANCHOR_IMAGE,
    DEFAULT_ANCHOR_RECIPE,
};

/// Used when a derivation submits no style line at all. Neutral on purpose:
/// medium and line only, no colours (a colour scheme tints every asset).
/// Losing a whole set of art because the line is missing would be far worse.
pub const FALLBACK_STYLE: &str = "pixel art, flat shading, clean dark outlines";

// ---------------------------------------------------------------------------
// Ids and paths (`ID_PATTERN`, `paths.ts`).
// ---------------------------------------------------------------------------

/// `ID_PATTERN`: `^[a-z][a-z0-9_]{1,47}$`.
pub fn is_id(s: &str) -> bool {
    let b = s.as_bytes();
    (2..=48).contains(&b.len())
        && b[0].is_ascii_lowercase()
        && b[1..]
            .iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_')
}

/// Where a derived entry's PNG goes (`defaultOutPath`).
pub fn default_out_path(kind: AssetKind, id: &str) -> String {
    format!("assets/generated/{}/{id}.png", kind_name(kind))
}

/// Where a derived transition set's sheet goes (`defaultTransitionOut`).
pub fn default_transition_out(id: &str) -> String {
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
pub fn slugify(title: &str) -> String {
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

/// `slugify`, made unique against `taken` with a `_2`, `_3`… suffix
/// (`uniqueId`). It cuts far enough to leave room for the suffix.
pub fn unique_id(title: &str, taken: &HashSet<String>) -> String {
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
// The shared rules.
// ---------------------------------------------------------------------------

/// A string field of a JSON object, or nothing. The TypeScript would throw on
/// a non-string here; this treats it as missing.
fn str_field<'a>(raw: &'a Value, key: &str) -> Option<&'a str> {
    raw.as_object()?.get(key)?.as_str()
}

/// A field trimmed, or `""` when it is missing.
fn text(raw: &Value, key: &str) -> String {
    str_field(raw, key).map(js_trim).unwrap_or("").to_string()
}

/// A field trimmed, or `None` when it is missing or blank.
fn trimmed_field(raw: &Value, key: &str) -> Option<String> {
    Some(text(raw, key)).filter(|t| !t.is_empty())
}

/// The kind named, or `sprite` for anything else (`kindOf`).
pub fn kind_of(raw: Option<&Value>) -> AssetKind {
    match raw.and_then(Value::as_str) {
        Some("texture") => AssetKind::Texture,
        Some("icon") => AssetKind::Icon,
        _ => AssetKind::Sprite,
    }
}

/// A sheet name the spec will accept, or nothing (`sheetName`).
///
/// Slugified rather than rejected: "Small items" is a perfectly good group,
/// and failing the whole derivation over its capital letter would be absurd.
/// A texture's is dropped: it fills its own frame.
pub fn sheet_name(raw: Option<&Value>, kind: AssetKind) -> Option<String> {
    if kind == AssetKind::Texture {
        return None;
    }
    let slug = slug_runs(&js_trim(raw?.as_str()?).to_lowercase());
    let slug: String = slug.chars().take(48).collect();
    is_id(&slug).then_some(slug)
}

/// The style as submitted (`styleOf`), and whether `FALLBACK_STYLE` stood in
/// for a missing line.
///
/// A model may send the line as a plain string where the schema asks for
/// `{ prompt }`, the obvious intent, and coercion cannot make an object out
/// of prose. So a string is taken as the prompt.
pub fn style_of(raw: Option<&Value>) -> (AssetStyle, bool) {
    let (prompt, negative) = match raw {
        Some(Value::String(s)) => (js_trim(s).to_string(), String::new()),
        Some(v @ (Value::Object(_) | Value::Array(_))) => {
            (text(v, "prompt"), text(v, "negativePrompt"))
        }
        _ => (String::new(), String::new()),
    };
    let fallback = prompt.is_empty();
    let style = AssetStyle {
        prompt: if fallback {
            FALLBACK_STYLE.to_string()
        } else {
            prompt
        },
        negative_prompt: Some(negative).filter(|n| !n.is_empty()),
        model: None,
        loras: None,
    };
    (style, fallback)
}

/// The anchor sheet the model named, when it names a sheet that exists.
fn anchor_sheet_of(raw: Option<&Value>, entries: &[AssetEntry]) -> Option<String> {
    sheet_name(raw, AssetKind::Sprite)
        .filter(|name| entries.iter().any(|e| e.sheet.as_deref() == Some(name)))
}

/// What a submitted set says for its own id: its `title` and its `id`, both
/// trimmed, and the name made from its materials.
struct SetName<'a> {
    title: &'a str,
    id: &'a str,
    fallback: &'a str,
}

/// Transition sets from what the model submitted (`transitionsOf`).
/// `resolve` turns a material as the model named it into an entry id; one it
/// can't resolve is kept as written, so validation names it and the retry
/// asks for it to be fixed. `id_for` gives the set's id.
fn transitions_of(
    raw: Option<&Value>,
    resolve: &dyn Fn(&str) -> String,
    id_for: &mut dyn FnMut(SetName<'_>) -> String,
) -> Vec<TransitionEntry> {
    let mut out = Vec::new();
    for t in raw
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
    {
        let a = text(t, "a");
        if a.is_empty() {
            continue;
        }
        let view = if str_field(t, "view") == Some("side") {
            TransitionView::Side
        } else {
            TransitionView::Top
        };
        let b = text(t, "b");
        let cap = text(t, "cap");
        let fallback = match view {
            TransitionView::Top => format!("{a} to {b}"),
            TransitionView::Side => format!("{a} platform"),
        };
        let id = id_for(SetName {
            title: &text(t, "title"),
            id: &text(t, "id"),
            fallback: &fallback,
        });
        out.push(TransitionEntry {
            out: default_transition_out(&id),
            id,
            view,
            a: resolve(&a),
            b: (view == TransitionView::Top && !b.is_empty()).then(|| resolve(&b)),
            cap: (view == TransitionView::Side && !cap.is_empty()).then(|| resolve(&cap)),
            edge: None,
            rejected: None,
            notes: None,
        });
    }
    out
}

/// The submitted list, or nothing when it is not a list.
fn list<'a>(payload: &'a Map<String, Value>, key: &str) -> &'a [Value] {
    payload
        .get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

/// One derived entry.
fn entry(id: String, kind: AssetKind, raw: &Value, prompt: String) -> AssetEntry {
    AssetEntry {
        out: default_out_path(kind, &id),
        id,
        kind,
        prompt,
        size: None,
        // A texture must tile; nothing else is asked to.
        seamless: (kind == AssetKind::Texture).then_some(true),
        sheet: sheet_name(raw.get("sheet"), kind),
        seed: None,
        negative_prompt: trimmed_field(raw, "negativePrompt"),
        notes: trimmed_field(raw, "notes"),
        rejected: None,
        recipe: None,
        drawn: None,
        variants: None,
    }
}

fn spec_of(
    style: AssetStyle,
    anchor_sheet: Option<String>,
    normalize: NormalizeProfile,
    entries: Vec<AssetEntry>,
    transitions: Vec<TransitionEntry>,
) -> AssetSpec {
    AssetSpec {
        version: 1,
        // `model` and `loras` are left unset: a derivation has no basis for
        // pinning either, and unset means "whatever the backend is configured
        // with" rather than a choice nobody made.
        style,
        // The anchor stage reads these paths, so this stage fills them in.
        anchor: AnchorRef {
            image: DEFAULT_ANCHOR_IMAGE.to_string(),
            recipe: DEFAULT_ANCHOR_RECIPE.to_string(),
            sheet: anchor_sheet,
        },
        normalize,
        entries,
        transitions: (!transitions.is_empty()).then_some(transitions),
        unknown: Map::new(),
    }
}

// ---------------------------------------------------------------------------
// The job's derivation (`deriveSpec`).
// ---------------------------------------------------------------------------

/// Build a spec from a `submit_asset_spec` call's arguments plus the run's
/// own settings (`deriveSpec`).
///
/// `profile` is the shipped default with the job's target size and upscale
/// applied (`stages::derive_profile`). Ids are made from titles, made unique,
/// and transition sets name their materials by title.
pub fn derive_spec(payload: &Value, profile: NormalizeProfile) -> AssetSpec {
    let payload = coerce_payload(payload);
    let mut taken: HashSet<String> = HashSet::new();
    let mut entries = Vec::new();
    // Each entry's id by its title, lowercased: transitions name materials so.
    let mut by_title: HashMap<String, String> = HashMap::new();
    let (style, _) = style_of(payload.get("style"));
    for raw in list(&payload, "entries") {
        let title = text(raw, "title");
        let prompt = text(raw, "prompt");
        if title.is_empty() || prompt.is_empty() {
            continue;
        }
        let kind = kind_of(raw.get("kind"));
        let id = unique_id(&title, &taken);
        taken.insert(id.clone());
        by_title.insert(title.to_lowercase(), id.clone());
        entries.push(entry(id, kind, raw, prompt));
    }

    let resolve = |name: &str| {
        by_title
            .get(&name.to_lowercase())
            .cloned()
            .unwrap_or_else(|| name.to_string())
    };
    let mut id_for = |t: SetName<'_>| {
        let title = if t.title.is_empty() {
            t.fallback
        } else {
            t.title
        };
        let id = unique_id(title, &taken);
        taken.insert(id.clone());
        id
    };
    let transitions = transitions_of(payload.get("transitions"), &resolve, &mut id_for);
    let anchor_sheet = anchor_sheet_of(payload.get("anchorSheet"), &entries);
    spec_of(style, anchor_sheet, profile, entries, transitions)
}

// ---------------------------------------------------------------------------
// Guided planning's derivation (`derivePlanSpec`).
// ---------------------------------------------------------------------------

/// A target size worth honouring: a whole number from 8 to 256, a sprite
/// edge and not a typo (`planTargetSize`).
pub fn plan_target_size(raw: Option<&Value>) -> Option<u32> {
    let n = raw?.as_f64()?;
    (n.fract() == 0.0 && (8.0..=256.0).contains(&n)).then_some(n as u32)
}

/// What `derive_plan_spec` makes.
#[derive(Clone, Debug)]
pub struct PlanDeriveResult {
    pub spec: AssetSpec,
    /// Ids the model submitted that the shape rule rejected, verbatim.
    pub rejected: Vec<String>,
    /// No style line was submitted, so `FALLBACK_STYLE` stands in.
    pub style_fallback: bool,
}

/// Build a spec from guided planning's asset stage (`derivePlanSpec`).
///
/// The ids come from the model because they come from the plan, and they are
/// validated rather than slugified: slugifying would quietly turn an id the
/// plan does not use into another it does not use. A rejected id is reported
/// instead. A duplicate is a rejection too: picking one of two pictures
/// claiming one id is a decision this code has no basis for.
pub fn derive_plan_spec(payload: &Value, profile: NormalizeProfile) -> PlanDeriveResult {
    let payload = coerce_payload(payload);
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

    // Anything but a list is not a list of entries. A JSON string here (a
    // model stringifying the array) was once read character by character.
    for raw in list(&payload, "entries") {
        let id = text(raw, "id");
        let prompt = text(raw, "prompt");
        if prompt.is_empty() || !is_id(&id) || seen.contains(&id) {
            rejected.push(no_id(&id));
            continue;
        }
        seen.insert(id.clone());
        let kind = kind_of(raw.get("kind"));
        let size = raw
            .get("size")
            .filter(|v| v.is_number())
            .and_then(Value::as_f64)
            .filter(|n| *n > 0.0);
        entries.push(AssetEntry {
            size,
            ..entry(id, kind, raw, prompt)
        });
    }

    // Ids are the plan's, used as given; a set's own id is checked the same
    // way.
    let mut id_for = |t: SetName<'_>| {
        let id = if !t.id.is_empty() && is_id(t.id) && !seen.contains(t.id) {
            t.id.to_string()
        } else {
            unique_id(t.fallback, &seen)
        };
        seen.insert(id.clone());
        id
    };
    let transitions = transitions_of(
        payload.get("transitions"),
        &|name| name.to_string(),
        &mut id_for,
    );
    let anchor_sheet = anchor_sheet_of(payload.get("anchorSheet"), &entries);
    let normalize = NormalizeProfile {
        target_size: plan_target_size(payload.get("targetSize")).unwrap_or(profile.target_size),
        ..profile
    };
    PlanDeriveResult {
        spec: spec_of(style, anchor_sheet, normalize, entries, transitions),
        rejected,
        style_fallback,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn profile() -> NormalizeProfile {
        NormalizeProfile {
            target_size: 64,
            ..NormalizeProfile::default()
        }
    }

    fn sheets(spec: &AssetSpec) -> Vec<(&str, Option<&str>)> {
        spec.entries
            .iter()
            .map(|e| (e.id.as_str(), e.sheet.as_deref()))
            .collect()
    }

    #[test]
    fn sheet_name_slugifies_a_group_name_rather_than_failing_over_it() {
        assert_eq!(
            sheet_name(Some(&json!("Small Items")), AssetKind::Sprite).as_deref(),
            Some("small_items")
        );
        assert_eq!(
            sheet_name(Some(&json!("  characters ")), AssetKind::Icon).as_deref(),
            Some("characters")
        );
    }

    #[test]
    fn sheet_name_drops_a_name_on_a_texture() {
        assert_eq!(sheet_name(Some(&json!("ground")), AssetKind::Texture), None);
    }

    #[test]
    fn sheet_name_drops_what_cannot_become_a_valid_name() {
        assert_eq!(sheet_name(Some(&json!("!!!")), AssetKind::Sprite), None);
        assert_eq!(sheet_name(Some(&json!(42)), AssetKind::Sprite), None);
        assert_eq!(sheet_name(None, AssetKind::Sprite), None);
    }

    #[test]
    fn derive_spec_carries_the_sheet_the_model_grouped_an_entry_on() {
        let spec = derive_spec(
            &json!({
                "style": { "prompt": "pixel art" },
                "entries": [
                    {
                        "title": "Iron sword", "kind": "sprite",
                        "prompt": "an iron sword", "sheet": "Items"
                    },
                    { "title": "Grass", "kind": "texture", "prompt": "grass", "sheet": "Items" },
                    { "title": "Coin", "kind": "icon", "prompt": "a coin" }
                ]
            }),
            profile(),
        );
        assert_eq!(
            sheets(&spec),
            [
                ("iron_sword", Some("items")),
                ("grass", None),
                ("coin", None)
            ]
        );
    }

    fn two_sheets(anchor: &str) -> Value {
        json!({
            "style": { "prompt": "x" },
            "anchorSheet": anchor,
            "entries": [
                {
                    "title": "Iron sword", "kind": "sprite",
                    "prompt": "an iron sword", "sheet": "Items"
                },
                { "title": "Ghoul", "kind": "sprite", "prompt": "a ghoul", "sheet": "characters" }
            ]
        })
    }

    #[test]
    fn the_anchor_sheet_is_carried_when_it_names_a_sheet_the_entries_use() {
        let spec = derive_spec(&two_sheets("Items"), profile());
        assert_eq!(spec.anchor.sheet.as_deref(), Some("items"));
    }

    #[test]
    fn the_anchor_sheet_is_dropped_when_it_names_no_sheet_that_exists() {
        let spec = derive_spec(&two_sheets("vehicles"), profile());
        assert_eq!(spec.anchor.sheet, None);
    }

    #[test]
    fn derive_spec_assigns_ids_paths_and_the_profile_itself() {
        let spec = derive_spec(
            &json!({
                "style": { "prompt": " chunky ", "negativePrompt": " blur " },
                "entries": [
                    { "title": "Iron sword", "kind": "sprite", "prompt": " an iron sword ",
                      "negativePrompt": " text ", "notes": " n " },
                    { "title": "iron  SWORD", "kind": "weapon", "prompt": "another" },
                    { "title": "Grass", "kind": "texture", "prompt": "grass" },
                    { "title": "  ", "prompt": "no title" },
                    { "title": "No prompt" },
                    null
                ]
            }),
            profile(),
        );
        let ids: Vec<&str> = spec.entries.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, ["iron_sword", "iron_sword_2", "grass"]);
        let sword = &spec.entries[0];
        assert_eq!(sword.prompt, "an iron sword");
        assert_eq!(sword.out, "assets/generated/sprite/iron_sword.png");
        assert_eq!(sword.negative_prompt.as_deref(), Some("text"));
        assert_eq!(sword.notes.as_deref(), Some("n"));
        assert_eq!(sword.seamless, None);
        assert_eq!(spec.entries[1].kind, AssetKind::Sprite);
        assert_eq!(spec.entries[2].seamless, Some(true));
        assert_eq!(spec.style.prompt, "chunky");
        assert_eq!(spec.style.negative_prompt.as_deref(), Some("blur"));
        assert_eq!(spec.normalize.target_size, 64);
        assert_eq!(spec.anchor.image, DEFAULT_ANCHOR_IMAGE);
        assert_eq!(spec.transitions, None);
    }

    #[test]
    fn derive_spec_names_sets_by_their_materials_titles() {
        let spec = derive_spec(
            &json!({
                "style": "pixel art",
                "entries": [
                    { "title": "Grass", "kind": "texture", "prompt": "grass" },
                    { "title": "Dirt Path", "kind": "texture", "prompt": "dirt" }
                ],
                "transitions": [
                    { "title": "Grass", "view": "top", "a": "grass", "b": "DIRT PATH", "cap": "x" },
                    { "view": "side", "a": "Dirt path", "cap": "Lava", "b": "grass" },
                    { "view": "top", "a": " " }
                ]
            }),
            profile(),
        );
        let sets = spec.transitions.unwrap();
        assert_eq!(sets.len(), 2);
        assert_eq!(sets[0].id, "grass_2");
        assert_eq!(sets[0].a, "grass");
        assert_eq!(sets[0].b.as_deref(), Some("dirt_path"));
        assert_eq!(sets[0].cap, None);
        assert_eq!(sets[0].out, "assets/generated/transition/grass_2.png");
        assert_eq!(sets[1].id, "dirt_path_platform");
        assert_eq!(sets[1].view, TransitionView::Side);
        assert_eq!(sets[1].a, "dirt_path");
        assert_eq!(sets[1].cap.as_deref(), Some("Lava"));
        assert_eq!(sets[1].b, None);
    }

    fn grass_path_well(transitions: Value) -> AssetSpec {
        derive_spec(
            &json!({
                "style": { "prompt": "x" },
                "entries": [
                    { "title": "Short grass", "kind": "texture", "prompt": "short grass" },
                    { "title": "Dirt path", "kind": "texture", "prompt": "a dirt path" },
                    { "title": "Well", "kind": "sprite", "prompt": "a stone well" }
                ],
                "transitions": transitions
            }),
            profile(),
        )
    }

    #[test]
    fn a_set_names_materials_by_their_entries_ids_with_an_id_and_a_path() {
        let spec = grass_path_well(json!([
            { "title": "Grass to path", "view": "top", "a": "Short grass", "b": "dirt path" },
            { "view": "side", "a": "Dirt path", "cap": "Short grass" }
        ]));
        let sets = spec.transitions.unwrap();
        let got: Vec<_> = sets
            .iter()
            .map(|t| {
                (
                    t.id.as_str(),
                    t.a.as_str(),
                    t.b.as_deref(),
                    t.cap.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            got,
            [
                ("grass_to_path", "short_grass", Some("dirt_path"), None),
                ("dirt_path_platform", "dirt_path", None, Some("short_grass"))
            ]
        );
        assert_eq!(
            sets[1].out,
            "assets/generated/transition/dirt_path_platform.png"
        );
    }

    #[test]
    fn a_set_keeps_a_material_it_cannot_find_so_validation_names_it() {
        let spec = grass_path_well(json!([
            { "view": "top", "a": "Short grass", "b": "Lava" },
            { "view": "top", "a": "Well", "b": "Short grass" }
        ]));
        let problems = super::super::validate::validate_asset_spec(&spec).join("\n");
        assert!(problems.contains("b \"Lava\" names no entry"), "{problems}");
        assert!(problems.contains("a \"well\" is a sprite"), "{problems}");
    }

    #[test]
    fn a_set_gets_an_id_no_entry_has_and_no_key_when_there_are_none() {
        let spec = grass_path_well(json!([
            { "title": "Well", "view": "top", "a": "Short grass", "b": "Dirt path" }
        ]));
        assert_ne!(spec.transitions.unwrap()[0].id, "well");
        assert_eq!(grass_path_well(Value::Null).transitions, None);
    }

    #[test]
    fn a_plan_set_takes_the_plans_id_as_given() {
        let r = derive_plan_spec(
            &json!({
                "style": { "prompt": "x" },
                "entries": [
                    { "id": "grass", "kind": "texture", "prompt": "grass" },
                    { "id": "water", "kind": "texture", "prompt": "water" }
                ],
                "transitions": [
                    { "id": "shore", "view": "top", "a": "grass", "b": "water" },
                    { "id": "Bad Id", "view": "top", "a": "water", "b": "grass" }
                ]
            }),
            profile(),
        );
        let sets = r.spec.transitions.as_ref().unwrap();
        let got: Vec<_> = sets
            .iter()
            .map(|t| (t.id.as_str(), t.a.as_str(), t.b.as_deref()))
            .collect();
        assert_eq!(
            got,
            [
                ("shore", "grass", Some("water")),
                ("water_to_grass", "water", Some("grass"))
            ]
        );
        assert!(super::super::validate::validate_asset_spec(&r.spec).is_empty());
    }

    #[test]
    fn derive_spec_reads_a_list_sent_as_a_json_string() {
        let entries = json!([{ "title": "Coin", "kind": "icon", "prompt": "a coin" }]);
        let spec = derive_spec(
            &json!({ "style": "{\"prompt\":\"pixel art\"}", "entries": entries.to_string() }),
            profile(),
        );
        assert_eq!(spec.entries.len(), 1);
        assert_eq!(spec.style.prompt, "pixel art");
    }

    #[test]
    fn plan_spec_reads_entries_a_model_sent_as_a_json_string() {
        let raw = json!({
            "style": "{\"prompt\":\"pixel art\"}",
            "entries": json!([
                { "id": "coin", "kind": "sprite", "prompt": "a coin" },
                { "id": "grass", "kind": "texture", "prompt": "a grass" }
            ]).to_string()
        });
        let r = derive_plan_spec(&raw, profile());
        assert!(r.rejected.is_empty());
        let ids: Vec<&str> = r.spec.entries.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, ["coin", "grass"]);
        assert_eq!(r.spec.style.prompt, "pixel art");
    }

    #[test]
    fn plan_spec_keeps_sheets_and_the_anchor_sheet_and_draws_at_the_plan_size() {
        let r = derive_plan_spec(
            &json!({
                "targetSize": 32,
                "anchorSheet": "Items",
                "entries": [
                    { "id": "coin", "kind": "sprite", "prompt": "a coin", "sheet": "Items" },
                    { "id": "potion", "kind": "sprite", "prompt": "a potion", "sheet": "items" },
                    { "id": "grass", "kind": "texture", "prompt": "a grass", "sheet": "items" }
                ]
            }),
            profile(),
        );
        let s: Vec<Option<&str>> = r.spec.entries.iter().map(|e| e.sheet.as_deref()).collect();
        assert_eq!(s, [Some("items"), Some("items"), None]);
        assert_eq!(r.spec.anchor.sheet.as_deref(), Some("items"));
        assert_eq!(r.spec.normalize.target_size, 32);
    }

    #[test]
    fn plan_spec_ignores_a_size_that_is_not_a_sprite_edge() {
        for target in [0.0, 3.0, 1024.0, 32.5] {
            let r = derive_plan_spec(&json!({ "targetSize": target, "entries": [] }), profile());
            assert_eq!(r.spec.normalize.target_size, 64, "{target}");
        }
    }

    #[test]
    fn a_plain_string_style_is_the_prompt_and_a_missing_one_falls_back() {
        let entries = json!([{ "id": "coin", "kind": "sprite", "prompt": "a coin" }]);
        let r = derive_plan_spec(
            &json!({ "style": "chunky pixel art, dark outlines", "entries": entries }),
            profile(),
        );
        assert_eq!(r.spec.style.prompt, "chunky pixel art, dark outlines");
        assert!(!r.style_fallback);
        for style in [Value::Null, json!({ "prompt": "  " }), json!(42)] {
            let r = derive_plan_spec(&json!({ "style": style, "entries": entries }), profile());
            assert_eq!(r.spec.style.prompt, FALLBACK_STYLE);
            assert!(r.style_fallback);
        }
    }
}
