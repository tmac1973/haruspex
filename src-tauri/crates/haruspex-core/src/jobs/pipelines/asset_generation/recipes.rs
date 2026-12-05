//! The recipe stage: the model writes how each texture is drawn, and code
//! draws it. Ports `src/lib/agent/jobs/types/asset-generation/recipes.ts`,
//! the recipe turn of `pipeline.ts` (`recipeDeps`), and `seedOf` and
//! `variantPaths` from `src/lib/assets/texture.ts`.
//!
//! Recipes are asked for together, in one turn, so a set of floors and walls
//! is designed as a set. Each is checked by Rust before anything is drawn
//! (`image_ops::ops::texture_validate`, `texture_transition_validate`). A
//! refused one is asked for once more with the refusal quoted, then given up
//! on, and that texture fails with the reason in the report.
//!
//! Recipes and edges stay as the model wrote them (`serde_json::Value`), as
//! the spec keeps them. A refusal quotes them as compact JSON, with keys in
//! `serde_json`'s order (sorted), where `JSON.stringify` keeps the order
//! they were written in.

use std::collections::HashMap;

use serde_json::{json, Value};

use crate::image_ops::ground::SpriteTone;
use crate::image_ops::ops::{texture_transition_validate, texture_validate};
use crate::image_ops::profile::AssetKind;
use crate::image_ops::texture::transition::TransitionView;

use super::deps::{AssetTurns, ForcedTurn, TurnError};
use super::prompts::{edge_revision_prompt, recipe_prompt, RecipeTexture, TransitionLine};
use super::spec::{AssetEntry, AssetSpec, TransitionEntry};
use super::tools::{parse_submitted, submit_texture_recipes_tool, upsert, Submitted};
use super::types::EntryOutcome;

/// What the recipe stage asks the model through.
pub struct RecipeDeps<'a> {
    pub turns: &'a dyn AssetTurns,
    /// The sprites' lightness, so the ground is drawn to stand apart from it.
    pub tone: Option<SpriteTone>,
}

impl RecipeDeps<'_> {
    /// One recipe turn with `prompt`: what it submitted. `image` goes in
    /// ahead of the prompt; pass one only to a model that can see.
    async fn ask(&self, prompt: String, image: Option<&[u8]>) -> Result<Submitted, TurnError> {
        let calls = self
            .turns
            .forced_turn(ForcedTurn {
                kind: "asset.recipes",
                prompt,
                images: image.into_iter().collect(),
                tool: submit_texture_recipes_tool(),
            })
            .await?;
        Ok(parse_submitted(calls.last()))
    }
}

/// `None` when Rust would draw the recipe, else what is wrong with it.
fn validate_recipe(recipe: &Value) -> Option<String> {
    texture_validate(recipe.clone()).err()
}

/// `None` when Rust would draw with these edge settings, else what is wrong.
fn validate_edge(view: TransitionView, edge: &Value) -> Option<String> {
    texture_transition_validate(view, edge.clone()).err()
}

/// A recipe that passed Rust's check, and the model's line on what it draws.
#[derive(Clone, Debug, PartialEq)]
pub struct DrawnRecipe {
    pub recipe: Value,
    pub drawn: String,
}

#[derive(Clone, Debug)]
pub struct RecipeResult {
    pub spec: AssetSpec,
    /// Ids given a recipe or an edge this time.
    pub written: Vec<String>,
    /// Ids left without one, and why.
    pub failed: HashMap<String, String>,
}

/// Whether a recipe or edge is there, as the TypeScript's truthiness reads it.
fn present(v: Option<&Value>) -> bool {
    v.is_some_and(|v| !v.is_null())
}

/// The transition sets that still need edge settings.
pub fn needing_edges(spec: &AssetSpec) -> Vec<&TransitionEntry> {
    spec.transitions
        .iter()
        .flatten()
        .filter(|t| !present(t.edge.as_ref()))
        .collect()
}

/// The texture entries that still need a recipe.
pub fn needing_recipes(spec: &AssetSpec) -> Vec<&AssetEntry> {
    spec.entries
        .iter()
        .filter(|e| e.kind == AssetKind::Texture && !present(e.recipe.as_ref()))
        .collect()
}

fn non_empty(s: &Option<String>) -> Option<String> {
    s.clone().filter(|s| !s.is_empty())
}

/// A set as the recipe stage lists it.
fn line_of(t: &TransitionEntry) -> TransitionLine {
    TransitionLine {
        id: t.id.clone(),
        view: t.view,
        a: t.a.clone(),
        b: non_empty(&t.b),
        cap: non_empty(&t.cap),
        notes: non_empty(&t.notes),
    }
}

struct Asked {
    /// In the order the entries were given.
    good: Vec<(String, DrawnRecipe)>,
    refused: HashMap<String, String>,
    edges: HashMap<String, Value>,
}

async fn ask_for(
    spec: &AssetSpec,
    entries: &[&AssetEntry],
    deps: &RecipeDeps<'_>,
    feedback: Option<&HashMap<String, String>>,
    image: Option<&[u8]>,
    sets: &[&TransitionEntry],
) -> Result<Asked, TurnError> {
    let shown = image.is_some() && deps.turns.vision_supported();
    // The ground each texture caps, when a side set uses it as a cap.
    let cap_of: HashMap<&str, &str> = spec
        .transitions
        .iter()
        .flatten()
        .filter_map(|t| {
            t.cap
                .as_deref()
                .filter(|c| !c.is_empty())
                .map(|c| (c, t.a.as_str()))
        })
        .collect();
    let textures: Vec<RecipeTexture> = entries
        .iter()
        .map(|e| RecipeTexture {
            id: e.id.clone(),
            prompt: e.prompt.clone(),
            cap_of: cap_of.get(e.id.as_str()).map(|a| a.to_string()),
        })
        .collect();
    let lines: Vec<TransitionLine> = sets.iter().map(|t| line_of(t)).collect();
    let prompt = recipe_prompt(
        &textures,
        &spec.normalize.palette,
        &spec.style.prompt,
        feedback,
        shown,
        &lines,
        deps.tone.as_ref(),
    );
    let submitted = deps.ask(prompt, image.filter(|_| shown)).await?;

    let mut asked = Asked {
        good: Vec::new(),
        refused: HashMap::new(),
        edges: HashMap::new(),
    };
    for t in sets {
        let Some(edge) = submitted.edge(&t.id) else {
            asked
                .refused
                .insert(t.id.clone(), "No edge was submitted for it.".into());
            continue;
        };
        match validate_edge(t.view, edge) {
            Some(why) => {
                asked
                    .refused
                    .insert(t.id.clone(), format!("{why} The edge was: {edge}"));
            }
            None => {
                asked.edges.insert(t.id.clone(), edge.clone());
            }
        }
    }
    for e in entries {
        let Some(r) = submitted.recipe(&e.id) else {
            asked
                .refused
                .insert(e.id.clone(), "No recipe was submitted for it.".into());
            continue;
        };
        match validate_recipe(&r.recipe) {
            Some(why) => {
                asked
                    .refused
                    .insert(e.id.clone(), format!("{why} The recipe was: {}", r.recipe));
            }
            None => upsert(
                &mut asked.good,
                e.id.clone(),
                DrawnRecipe {
                    recipe: r.recipe.clone(),
                    drawn: r.drawn.clone(),
                },
            ),
        }
    }
    Ok(asked)
}

/// A recipe for every texture entry that has none, and edge settings for
/// every transition set that has none, in one turn; one retry for refusals.
///
/// A set still without an edge takes the defaults (`{}`) rather than
/// failing: its materials are what matter, and they are drawn either way.
pub async fn write_recipes(
    spec: &AssetSpec,
    deps: &RecipeDeps<'_>,
) -> Result<RecipeResult, TurnError> {
    let todo = needing_recipes(spec);
    let sets = needing_edges(spec);
    if todo.is_empty() && sets.is_empty() {
        return Ok(RecipeResult {
            spec: spec.clone(),
            written: Vec::new(),
            failed: HashMap::new(),
        });
    }

    let first = ask_for(spec, &todo, deps, None, None, &sets).await?;
    let mut recipes = first.good;
    let mut edges = first.edges;
    let mut failed = first.refused;
    if !failed.is_empty() {
        let again: Vec<&AssetEntry> = todo
            .iter()
            .copied()
            .filter(|e| failed.contains_key(&e.id))
            .collect();
        let sets_again: Vec<&TransitionEntry> = sets
            .iter()
            .copied()
            .filter(|t| failed.contains_key(&t.id))
            .collect();
        let second = ask_for(spec, &again, deps, Some(&failed), None, &sets_again).await?;
        for (id, r) in second.good {
            upsert(&mut recipes, id, r);
        }
        edges.extend(second.edges);
        failed = second.refused;
    }
    for t in &sets {
        failed.remove(&t.id);
    }

    let mut next = spec.clone();
    for e in &mut next.entries {
        if let Some((_, r)) = recipes.iter().find(|(id, _)| *id == e.id) {
            e.recipe = Some(r.recipe.clone());
            if !r.drawn.is_empty() {
                e.drawn = Some(r.drawn.clone());
            }
        }
    }
    for t in next.transitions.iter_mut().flatten() {
        if !present(t.edge.as_ref()) {
            t.edge = Some(edges.get(&t.id).cloned().unwrap_or_else(|| json!({})));
        }
    }
    let written = recipes
        .into_iter()
        .map(|(id, _)| id)
        .chain(sets.iter().map(|t| t.id.clone()))
        .collect();
    Ok(RecipeResult {
        spec: next,
        written,
        failed,
    })
}

/// One set's edge again, after the judge said no, looking at the set laid
/// out as a map when the model can see. `None` when it gave nothing usable;
/// the caller keeps the sheet it has.
pub async fn revise_edge(
    t: &TransitionEntry,
    reason: &str,
    deps: &RecipeDeps<'_>,
    preview: Option<&[u8]>,
) -> Result<Option<Value>, TurnError> {
    let shown = preview.is_some() && deps.turns.vision_supported();
    let prompt = edge_revision_prompt(&line_of(t), reason, t.edge.as_ref(), shown);
    let submitted = deps.ask(prompt, preview.filter(|_| shown)).await?;
    Ok(submitted
        .edge(&t.id)
        .filter(|edge| validate_edge(t.view, edge).is_none())
        .cloned())
}

/// One texture's recipe again, after the judge said no. `preview` is the
/// tile laid 3×3 as the judge saw it, shown to a model that can see. `None`
/// when the model gave nothing usable; the caller keeps the tiles it has.
pub async fn revise_recipe(
    spec: &AssetSpec,
    entry: &AssetEntry,
    reason: &str,
    deps: &RecipeDeps<'_>,
    preview: Option<&[u8]>,
) -> Result<Option<DrawnRecipe>, TurnError> {
    let old = entry
        .recipe
        .as_ref()
        .map(Value::to_string)
        .unwrap_or_else(|| "undefined".into());
    let feedback = HashMap::from([(
        entry.id.clone(),
        format!("A reviewer looked at the tiles and said: {reason} The recipe was: {old}"),
    )]);
    let asked = ask_for(spec, &[entry], deps, Some(&feedback), preview, &[]).await?;
    Ok(asked
        .good
        .into_iter()
        .find(|(id, _)| *id == entry.id)
        .map(|(_, r)| r))
}

/// A 32-bit seed from text (FNV-1a over UTF-16 code units, as `seedOf`
/// reads them), so the same name draws the same tiles.
pub fn seed_of(text: &str) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    for ch in text.chars() {
        // `charCodeAt(0)` of each code point: the high surrogate for one
        // outside the Basic Multilingual Plane.
        let mut buf = [0u16; 2];
        h ^= ch.encode_utf16(&mut buf)[0] as u32;
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

/// A texture's seed: the entry's pinned one (its low 32 bits), else one from
/// its id, so a re-run draws the same tiles and two textures never share
/// noise.
pub fn texture_seed(entry: &AssetEntry) -> u32 {
    match entry.seed {
        Some(seed) => (seed & 0xffff_ffff) as u32,
        None => seed_of(&entry.id),
    }
}

/// Every tile file of a texture with `n` variants: `out` first, then
/// `<stem>_k`.
pub fn variant_paths(out: &str, n: u32) -> Vec<String> {
    let slash = out.rfind('/');
    let dot = out.rfind('.');
    let (stem, ext) = match dot {
        Some(d) if slash.is_none_or(|s| d > s) => (&out[..d], &out[d..]),
        _ => (out, ""),
    };
    std::iter::once(out.to_string())
        .chain((1..n).map(|k| format!("{stem}_{k}{ext}")))
        .collect()
}

/// The spec after a run drew textures in code: each gets its tile list, and
/// a recipe the judge made the run revise replaces the old one. `None` when
/// nothing changed.
pub fn apply_code_textures(spec: &AssetSpec, outcomes: &[EntryOutcome]) -> Option<AssetSpec> {
    let by_id: HashMap<&str, &EntryOutcome> = outcomes
        .iter()
        .filter(|o| o.code_drawn == Some(true))
        .map(|o| (o.id.as_str(), o))
        .collect();
    if by_id.is_empty() {
        return None;
    }
    let mut changed = false;
    let mut next = spec.clone();
    for e in &mut next.entries {
        let Some(o) = by_id.get(e.id.as_str()) else {
            continue;
        };
        let variants = o.variants.clone().or_else(|| e.variants.clone());
        let recipe = o.recipe.clone().or_else(|| e.recipe.clone());
        let drawn = o.drawn.clone().or_else(|| e.drawn.clone());
        if variants == e.variants && recipe == e.recipe && drawn == e.drawn {
            continue;
        }
        changed = true;
        e.variants = variants;
        e.recipe = recipe;
        if drawn.as_deref().is_some_and(|d| !d.is_empty()) {
            e.drawn = drawn;
        }
    }
    changed.then_some(next)
}

#[cfg(test)]
mod tests {
    use super::super::deps::fake::FakeTurns;
    use super::super::spec::fixtures;
    use super::super::types::EntryStatus;
    use super::*;

    fn r() -> Value {
        json!({ "base": { "ramp": ["#000000", "#ffffff"] }, "layers": [] })
    }

    fn entry(id: &str, kind: AssetKind, prompt: &str, out: &str) -> AssetEntry {
        let mut e = fixtures::entry(id);
        e.kind = kind;
        e.prompt = prompt.into();
        e.out = out.into();
        e
    }

    fn spec() -> AssetSpec {
        let mut s = fixtures::spec();
        s.style.prompt = "pixel art".into();
        s.normalize.palette = vec![0x2a2a_2dff];
        s.entries = vec![
            entry(
                "street",
                AssetKind::Texture,
                "cracked asphalt",
                "t/street.png",
            ),
            entry("grass", AssetKind::Texture, "short grass", "t/grass.png"),
            entry("rat", AssetKind::Sprite, "a rat", "s/rat.png"),
        ];
        s
    }

    /// One turn's call: recipes by texture id, each drawn `drawn <id>`, and
    /// edges by set id.
    fn answer(recipes: &[(&str, Value)], edges: &[(&str, Value)]) -> Value {
        json!({
            "recipes": recipes.iter().map(|(id, r)| json!({
                "id": id, "recipe": r, "drawn": format!("drawn {id}")
            })).collect::<Vec<_>>(),
            "edges": edges.iter().map(|(id, e)| json!({ "id": id, "edge": e }))
                .collect::<Vec<_>>()
        })
    }

    fn deps(turns: &FakeTurns) -> RecipeDeps<'_> {
        RecipeDeps { turns, tone: None }
    }

    fn block_on<F: std::future::Future>(f: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(f)
    }

    fn find<'a>(s: &'a AssetSpec, id: &str) -> &'a AssetEntry {
        s.entries.iter().find(|e| e.id == id).unwrap()
    }

    #[test]
    fn asks_once_for_every_texture_without_a_recipe_and_leaves_sprites_alone() {
        let turns = FakeTurns::new(true).call(answer(&[("street", r()), ("grass", r())], &[]));
        let res = block_on(write_recipes(&spec(), &deps(&turns))).unwrap();
        let mut written = res.written.clone();
        written.sort();
        assert_eq!(written, ["grass", "street"]);
        assert_eq!(res.spec.entries[0].drawn.as_deref(), Some("drawn street"));
        assert!(res.failed.is_empty());
        assert_eq!(find(&res.spec, "rat").recipe, None);
        let seen = turns.seen();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].kind, "asset.recipes");
        assert_eq!(seen[0].tool, "submit_texture_recipes");
        assert!(seen[0].prompt.contains("#2a2a2d"));
        assert!(seen[0].prompt.contains("street: cracked asphalt"));
        assert!(!seen[0].prompt.contains("- rat"));
    }

    #[test]
    fn asks_again_once_for_a_refused_recipe_quoting_the_refusal() {
        let bad = json!({ "base": { "ramp": ["#000000"] } });
        let turns = FakeTurns::new(true)
            .call(answer(&[("street", bad), ("grass", r())], &[]))
            .call(answer(&[("street", r())], &[]));
        let res = block_on(write_recipes(&spec(), &deps(&turns))).unwrap();
        assert!(res.failed.is_empty());
        let retry = &turns.seen()[1].prompt;
        assert!(retry.contains(
            "base.ramp: give 2 to 8 colours, darkest first. The recipe was: \
             {\"base\":{\"ramp\":[\"#000000\"]}}"
        ));
        assert!(!retry.contains("grass: short grass"));
        assert_eq!(res.written, ["grass", "street"]);
    }

    #[test]
    fn gives_up_after_the_retry_with_the_reason() {
        let turns = FakeTurns::new(true)
            .call(answer(&[("grass", r())], &[]))
            .call(answer(&[], &[]));
        let res = block_on(write_recipes(&spec(), &deps(&turns))).unwrap();
        assert!(res.failed["street"].contains("No recipe"));
        assert_eq!(find(&res.spec, "street").recipe, None);
    }

    #[test]
    fn does_nothing_when_every_texture_has_a_recipe() {
        let mut s = spec();
        for e in &mut s.entries {
            if e.kind == AssetKind::Texture {
                e.recipe = Some(r());
            }
        }
        assert!(needing_recipes(&s).is_empty());
        let turns = FakeTurns::new(true);
        block_on(write_recipes(&s, &deps(&turns))).unwrap();
        assert!(turns.seen().is_empty());
    }

    #[test]
    fn a_failed_turn_fails_the_stage() {
        let turns = FakeTurns::new(true).reply(Err(TurnError::Failed("down".into())));
        let got = block_on(write_recipes(&spec(), &deps(&turns)));
        assert_eq!(got.unwrap_err(), TurnError::Failed("down".into()));
    }

    fn with_recipe(s: &AssetSpec) -> AssetEntry {
        AssetEntry {
            recipe: Some(r()),
            ..s.entries[0].clone()
        }
    }

    #[test]
    fn a_revision_gives_the_reviewer_the_judge_and_the_old_recipe() {
        let turns = FakeTurns::new(true).call(answer(&[("street", r())], &[]));
        let s = spec();
        let got = block_on(revise_recipe(
            &s,
            &with_recipe(&s),
            "looks like carpet",
            &deps(&turns),
            None,
        ))
        .unwrap();
        assert_eq!(
            got,
            Some(DrawnRecipe {
                recipe: r(),
                drawn: "drawn street".into()
            })
        );
        let seen = &turns.seen()[0];
        assert!(seen.prompt.contains("looks like carpet"));
        assert!(seen.prompt.contains("\"ramp\":[\"#000000\",\"#ffffff\"]"));
        assert!(seen.images.is_empty());
        assert!(!seen.prompt.contains("laid 3×3"));
    }

    #[test]
    fn a_revision_shows_the_tiled_preview_and_says_so() {
        let turns = FakeTurns::new(true).call(answer(&[("street", r())], &[]));
        let s = spec();
        block_on(revise_recipe(
            &s,
            &with_recipe(&s),
            "looks like carpet",
            &deps(&turns),
            Some(&[1, 2, 3]),
        ))
        .unwrap();
        let seen = &turns.seen()[0];
        assert_eq!(seen.images, vec![vec![1, 2, 3]]);
        assert!(seen
            .prompt
            .contains("The image shows your last recipe laid 3×3"));
    }

    #[test]
    fn a_revision_neither_sends_nor_mentions_the_preview_to_a_model_that_cannot_see() {
        let turns = FakeTurns::new(false).call(answer(&[("street", r())], &[]));
        let s = spec();
        block_on(revise_recipe(
            &s,
            &with_recipe(&s),
            "looks like carpet",
            &deps(&turns),
            Some(&[1, 2, 3]),
        ))
        .unwrap();
        let seen = &turns.seen()[0];
        assert!(seen.images.is_empty());
        assert!(!seen.prompt.contains("laid 3×3"));
    }

    #[test]
    fn variants_are_named_beside_the_base() {
        assert_eq!(
            variant_paths("t/street.png", 3),
            ["t/street.png", "t/street_1.png", "t/street_2.png"]
        );
        assert_eq!(variant_paths("street", 2), ["street", "street_1"]);
        assert_eq!(variant_paths("t/street.png", 1), ["t/street.png"]);
        assert_eq!(
            variant_paths("t.d/street", 2),
            ["t.d/street", "t.d/street_1"]
        );
        assert_eq!(variant_paths("a.png", 0), ["a.png"]);
    }

    #[test]
    fn a_seed_comes_from_a_pinned_seed_else_from_the_id_stably() {
        let s = spec();
        let e = &s.entries[0];
        let pinned = AssetEntry {
            seed: Some(7),
            ..e.clone()
        };
        assert_eq!(texture_seed(&pinned), 7);
        assert_eq!(texture_seed(e), texture_seed(&e.clone()));
        assert_ne!(texture_seed(e), texture_seed(&s.entries[1]));
    }

    #[test]
    fn seed_of_is_fnv_1a_as_the_typescript_computes_it() {
        // Values from `seedOf` in src/lib/assets/texture.ts.
        assert_eq!(seed_of(""), 0x811c_9dc5);
        assert_eq!(seed_of("a"), 0xe40c_292c);
        assert_eq!(seed_of("street"), 0x7665_043e);
        assert_eq!(seed_of("💧"), 0x3782_2568);
    }

    #[test]
    fn code_textures_record_their_tiles_and_any_revised_recipe() {
        let revised = json!({ "base": { "ramp": ["#111111", "#eeeeee"] }, "layers": [] });
        let mut street = EntryOutcome::new("street", EntryStatus::Done);
        street.code_drawn = Some(true);
        street.variants = Some(vec!["t/street.png".into(), "t/street_1.png".into()]);
        street.recipe = Some(revised.clone());
        let rat = EntryOutcome::new("rat", EntryStatus::Done);
        let next = apply_code_textures(&spec(), &[street, rat.clone()]).unwrap();
        assert_eq!(
            next.entries[0].variants,
            Some(vec!["t/street.png".to_string(), "t/street_1.png".into()])
        );
        assert_eq!(next.entries[0].recipe, Some(revised));
        assert_eq!(next.entries[2].variants, None);
        assert!(apply_code_textures(&spec(), &[rat]).is_none());
    }

    #[test]
    fn code_textures_that_changed_nothing_leave_the_spec_alone() {
        let mut s = spec();
        s.entries[0].variants = Some(vec!["t/street.png".into()]);
        let mut o = EntryOutcome::new("street", EntryStatus::Done);
        o.code_drawn = Some(true);
        o.variants = Some(vec!["t/street.png".into()]);
        assert!(apply_code_textures(&s, &[o]).is_none());
    }

    fn with_sets() -> AssetSpec {
        let mut s = spec();
        s.transitions = Some(vec![
            TransitionEntry {
                id: "grass_street".into(),
                view: TransitionView::Top,
                a: "grass".into(),
                b: Some("street".into()),
                cap: None,
                out: "t/gs.png".into(),
                edge: None,
                rejected: None,
                notes: None,
            },
            TransitionEntry {
                id: "kerb".into(),
                view: TransitionView::Top,
                a: "street".into(),
                b: Some("grass".into()),
                cap: None,
                out: "t/k.png".into(),
                edge: Some(json!({ "wobble": 0.1 })),
                rejected: None,
                notes: None,
            },
        ]);
        s
    }

    fn e() -> Value {
        json!({ "wobble": 0.2, "rim": "#202020" })
    }

    #[test]
    fn edges_are_asked_for_in_the_same_turn_as_the_recipes() {
        let turns = FakeTurns::new(true).call(answer(
            &[("street", r()), ("grass", r())],
            &[("grass_street", e())],
        ));
        let res = block_on(write_recipes(&with_sets(), &deps(&turns))).unwrap();
        let seen = turns.seen();
        assert_eq!(seen.len(), 1);
        assert!(seen[0]
            .prompt
            .contains("- grass_street: top, grass meets street"));
        assert!(!seen[0].prompt.contains("- kerb:"));
        let got: Vec<Option<Value>> = res
            .spec
            .transitions
            .unwrap()
            .into_iter()
            .map(|t| t.edge)
            .collect();
        assert_eq!(got, [Some(e()), Some(json!({ "wobble": 0.1 }))]);
        assert_eq!(res.written, ["street", "grass", "grass_street"]);
    }

    #[test]
    fn a_refused_edge_is_asked_for_again_then_takes_the_defaults() {
        let bad = json!({ "wobble": 0.9 });
        let turns = FakeTurns::new(true)
            .call(answer(
                &[("street", r()), ("grass", r())],
                &[("grass_street", bad.clone())],
            ))
            .call(answer(&[], &[("grass_street", bad)]));
        let res = block_on(write_recipes(&with_sets(), &deps(&turns))).unwrap();
        let seen = turns.seen();
        assert_eq!(seen.len(), 2);
        assert!(seen[1].prompt.contains(
            "Your last edge for this needs changing: edge.wobble: 0.9 is outside 0–0.25. \
             The edge was: {\"wobble\":0.9}"
        ));
        assert_eq!(res.spec.transitions.unwrap()[0].edge, Some(json!({})));
        assert!(res.failed.is_empty());
    }

    #[test]
    fn edges_alone_are_asked_for_when_every_texture_has_its_recipe() {
        let mut s = with_sets();
        for e in &mut s.entries {
            if e.kind == AssetKind::Texture {
                e.recipe = Some(r());
            }
        }
        s.transitions.as_mut().unwrap()[0].notes = Some("a softer edge".into());
        let turns = FakeTurns::new(true).call(answer(&[], &[("grass_street", e())]));
        block_on(write_recipes(&s, &deps(&turns))).unwrap();
        let prompt = &turns.seen()[0].prompt;
        assert!(prompt.contains("with `recipes` empty"));
        assert!(prompt.contains("The user asked for this set: a softer edge"));
        assert!(!prompt.contains("The textures:"));
    }

    #[test]
    fn one_edge_is_revised_showing_the_map_to_a_model_that_can_see() {
        let s = with_sets();
        let t = &s.transitions.as_ref().unwrap()[1];
        let turns = FakeTurns::new(true).call(answer(&[], &[("kerb", e())]));
        let got = block_on(revise_edge(t, "a ruler line", &deps(&turns), Some(&[4]))).unwrap();
        assert_eq!(got, Some(e()));
        let seen = &turns.seen()[0];
        assert_eq!(seen.images, vec![vec![4]]);
        assert!(seen.prompt.contains("A reviewer said: a ruler line"));
        assert!(seen.prompt.contains("The edge was: {\"wobble\":0.1}"));
    }

    #[test]
    fn a_revised_edge_rust_refuses_is_given_up_on() {
        let s = with_sets();
        let t = &s.transitions.as_ref().unwrap()[1];
        let turns = FakeTurns::new(true).call(answer(&[], &[("kerb", json!({ "wobble": 0.9 }))]));
        let got = block_on(revise_edge(t, "no", &deps(&turns), None)).unwrap();
        assert_eq!(got, None);
    }

    #[test]
    fn a_texture_used_as_a_cap_is_asked_for_as_the_surface_itself() {
        let mut s = spec();
        s.transitions = Some(vec![TransitionEntry {
            id: "ledge".into(),
            view: TransitionView::Side,
            a: "street".into(),
            b: None,
            cap: Some("grass".into()),
            out: "t/l.png".into(),
            edge: Some(json!({})),
            rejected: None,
            notes: None,
        }]);
        let turns = FakeTurns::new(true).call(answer(&[("street", r()), ("grass", r())], &[]));
        block_on(write_recipes(&s, &deps(&turns))).unwrap();
        let prompt = &turns.seen()[0].prompt;
        assert!(prompt.contains(
            "- grass: short grass\n  It is also the top surface of street in a side view"
        ));
        assert!(!prompt.contains("- street: cracked asphalt\n  It is also"));
    }
}
