//! What is wrong with a spec, as sentences naming the entry at fault. Ports
//! `validateAssetSpec` (`src/lib/assets/spec/validate.ts`).
//!
//! Every message carries the id, because the only thing a user can do with
//! "an output path escapes the working directory" is search for it. Guided
//! planning checks the spec it writes with this too (`jobs::specs::assets`).

use std::collections::{HashMap, HashSet};

use crate::image_ops::profile::AssetKind;
use crate::image_ops::texture::transition::TransitionView;
use crate::jobs::specs::assets::{is_power_of_two, js_number_string, js_trim};

use super::derive::is_id;
use super::guards::escapes_workdir;
use super::spec::{kind_name, AssetSpec, TransitionEntry};

const ID_RULE: &str = "the id must start with a letter and use only lowercase letters, \
                       digits and underscores (2-48 characters).";

/// Every problem with the spec, in the order the TypeScript finds them.
/// Empty when the spec can be run.
pub fn validate_asset_spec(spec: &AssetSpec) -> Vec<String> {
    let mut problems = Vec::new();
    let mut seen_ids: HashSet<String> = HashSet::new();
    let mut seen_out: HashMap<String, String> = HashMap::new();
    // The kind each named sheet was first seen with, and by which entry.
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
                    kind_name(e.kind),
                    kind_name(*kind)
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
    // A texture's tile files: a sheet written over one would destroy it.
    let tiles: HashSet<&str> = spec
        .entries
        .iter()
        .flat_map(|e| e.variants.iter().flatten())
        .map(String::as_str)
        .collect();
    let material = |problems: &mut Vec<String>, at: &str, field: &str, id: Option<&str>| {
        let Some(id) = id else { return };
        match kinds.get(id) {
            None => problems.push(format!("{at}: {field} \"{id}\" names no entry.")),
            Some(AssetKind::Texture) => {}
            Some(kind) => problems.push(format!(
                "{at}: {field} \"{id}\" is a {}; a transition is drawn from textures.",
                kind_name(*kind)
            )),
        }
    };
    for t in spec.transitions.iter().flatten() {
        let at = if t.id.is_empty() { "(no id)" } else { &t.id };
        if !is_id(&t.id) {
            problems.push(format!("{at}: {ID_RULE}"));
        }
        if !ids.insert(t.id.clone()) {
            problems.push(format!("{at}: duplicate id."));
        }
        // The material checks come before the shape checks: in the
        // TypeScript they push while `shapeProblems` is still collecting.
        material(
            &mut problems,
            at,
            "a",
            Some(t.a.as_str()).filter(|a| !a.is_empty()),
        );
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
        } else if outs.contains_key(&t.out) || tiles.contains(t.out.as_str()) {
            let by = outs.get(&t.out).map_or("a texture", String::as_str);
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
    let truthy = |s: Option<&String>| s.is_some_and(|s| !s.is_empty());
    if t.a.is_empty() {
        problems.push(format!("{at}: names no material as \"a\"."));
    }
    let top = t.view == TransitionView::Top;
    if top && !truthy(t.b.as_ref()) {
        problems.push(format!("{at}: a top set needs a second material as \"b\"."));
    }
    if top && truthy(t.cap.as_ref()) {
        problems.push(format!("{at}: only a side set has a cap."));
    }
    if !top && truthy(t.b.as_ref()) {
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

#[cfg(test)]
mod tests {
    use super::super::spec::fixtures::{entry, spec};
    use super::*;

    fn set(id: &str, view: TransitionView, a: &str, b: Option<&str>, out: &str) -> TransitionEntry {
        TransitionEntry {
            id: id.into(),
            view,
            a: a.into(),
            b: b.map(String::from),
            cap: None,
            out: out.into(),
            edge: None,
            rejected: None,
            notes: None,
        }
    }

    #[test]
    fn an_empty_spec_with_no_style_has_two_problems() {
        let mut s = spec();
        s.style.prompt = "  ".into();
        assert_eq!(
            validate_asset_spec(&s),
            [
                "The spec lists no assets to generate.",
                "The style has no prompt — it is what makes the set coherent."
            ]
        );
    }

    #[test]
    fn names_each_entry_at_fault() {
        let mut s = spec();
        let mut evil = entry("evil");
        evil.out = "../evil.png".into();
        let mut twin = entry("coin");
        twin.out = "out/coin.png".into();
        let mut grass = entry("grass");
        grass.kind = AssetKind::Texture;
        grass.seamless = Some(false);
        grass.sheet = Some("Bad".into());
        grass.size = Some(48.0);
        let mut blank = entry("Blank");
        blank.prompt = " ".into();
        blank.out = String::new();
        s.entries = vec![evil, entry("coin"), twin, grass, blank];
        assert_eq!(
            validate_asset_spec(&s),
            [
                "evil: the output path \"../evil.png\" is outside the working directory.",
                "coin: duplicate id.",
                "coin: writes to \"out/coin.png\", which coin also writes to.",
                "grass: size 48 is not a positive power of two.",
                "grass: a texture with seamless off will not tile — drop one or the other.",
                "grass: the sheet name \"Bad\" must start with a letter and use only lowercase \
                 letters, digits and underscores.",
                "grass: a texture fills its own frame and cannot share a sheet — drop \"sheet\".",
                "Blank: the id must start with a letter and use only lowercase letters, digits \
                 and underscores (2-48 characters).",
                "Blank: empty prompt.",
                "Blank: no output path.",
            ]
        );
    }

    #[test]
    fn a_sheet_holds_one_kind() {
        let mut s = spec();
        let mut coin = entry("coin");
        coin.kind = AssetKind::Icon;
        coin.sheet = Some("items".into());
        let mut sword = entry("sword");
        sword.sheet = Some("items".into());
        s.entries = vec![coin, sword];
        assert_eq!(
            validate_asset_spec(&s),
            ["sword: sheet \"items\" mixes a sprite with coin, a icon; a sheet holds one kind."]
        );
    }

    #[test]
    fn checks_sets_materials_before_their_shape_and_guards_texture_tiles() {
        let mut s = spec();
        let mut grass = entry("grass");
        grass.kind = AssetKind::Texture;
        grass.variants = Some(vec!["out/grass.png".into(), "out/grass_1.png".into()]);
        s.entries = vec![grass, entry("well")];
        s.transitions = Some(vec![
            set(
                "shore",
                TransitionView::Top,
                "grass",
                Some("lava"),
                "out/grass_1.png",
            ),
            set(
                "ledge",
                TransitionView::Side,
                "well",
                Some("grass"),
                "out/well.png",
            ),
            set("empty", TransitionView::Top, "", None, "out/e.png"),
            set(
                "grass",
                TransitionView::Top,
                "grass",
                Some("grass"),
                "out/e.png",
            ),
        ]);
        assert_eq!(
            validate_asset_spec(&s),
            [
                "shore: b \"lava\" names no entry.",
                "shore: writes to \"out/grass_1.png\", which a texture also writes to.",
                "ledge: a \"well\" is a sprite; a transition is drawn from textures.",
                "ledge: a side set is ground against air; drop \"b\" (a surface goes in \"cap\").",
                "ledge: writes to \"out/well.png\", which well also writes to.",
                "empty: names no material as \"a\".",
                "empty: a top set needs a second material as \"b\".",
                "grass: duplicate id.",
                "grass: both materials are \"grass\".",
                "grass: writes to \"out/e.png\", which empty also writes to.",
            ]
        );
    }
}
