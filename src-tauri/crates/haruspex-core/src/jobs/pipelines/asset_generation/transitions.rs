//! A transition set drawn in the asset job: the 16 edge tiles where two of the
//! spec's textures meet, or platform ground against air, drawn by code from
//! those textures' recipes. Ports
//! `src/lib/agent/jobs/types/asset-generation/transitions.ts`, the transition
//! drawing of `pipeline.ts` (`drawTransitions`), and `transitionFiles` and
//! `transitionMap` from `src/lib/assets/texture.ts`.
//!
//! Kept apart from `code_texture.rs` as that is from `generate.rs`: the steps
//! rhyme, but a set has no recipe of its own. Only its edge settings are its
//! own, so a judge's no revises those, once, and never a material.
//!
//! The sheet is drawn and previewed by `image_ops` directly. The judge is
//! [`VisionJudge::judge_transition`], and the revision is
//! [`recipes::revise_edge`](super::recipes::revise_edge).

use std::path::Path;
use std::time::Instant;

use serde::Serialize;
use serde_json::Value;

use crate::file_util::write_atomic;
use crate::image_ops::ops::{texture_transition_preview, texture_transition_render};
use crate::image_ops::texture::transition::{TransitionEdge, TransitionView};
use crate::image_ops::texture::TextureRecipe;
use crate::inference::CancellationToken;
use crate::tools::native::fs::resolve_path;

use super::deps::TurnError;
use super::gate::VisionJudge;
use super::guards::escapes_workdir;
use super::recipes::{revise_edge, texture_seed, RecipeDeps};
use super::spec::{AssetEntry, AssetSpec, TransitionEntry};
use super::types::EntryStatus;

/// What one set came to.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TransitionOutcome {
    pub id: String,
    pub status: EntryStatus,
    pub attempts: u32,
    pub duration_ms: u64,
    /// Why it failed, or what the judge last said against it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The edge, when the judge's no made the run revise it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub edge: Option<Value>,
    /// The sheet and its JSON map, when they were written.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub files: Option<Vec<String>>,
}

/// What a set is drawn, written and judged with.
pub struct TransitionDeps<'a> {
    pub spec: &'a AssetSpec,
    /// Every set and texture in a run is drawn at one size.
    pub tile_size: u32,
    /// The working folder the sheet and its map are written in.
    pub workdir: &'a Path,
    pub cancel: &'a CancellationToken,
    /// `None` when no judge will look: off, or the model can't see.
    pub judge: Option<&'a VisionJudge<'a>>,
    /// The turn that revises an edge after the judge's no.
    pub recipes: &'a RecipeDeps<'a>,
}

/// The sheet's path and its JSON map's, beside it (`transitionFiles`).
pub fn transition_files(path: &str) -> (String, String) {
    let slash = [path.rfind('/'), path.rfind('\\')]
        .into_iter()
        .flatten()
        .max();
    let stem = match path.rfind('.') {
        Some(dot) if slash.is_none_or(|s| dot > s) => &path[..dot],
        _ => path,
    };
    (path.to_string(), format!("{stem}.json"))
}

/// How a sheet's tiles are ordered, for whoever reads the map.
pub const TRANSITION_ORDER: &str = "NW=1 NE=2 SW=4 SE=8; a set bit is a/solid";

/// One tile of a transition sheet, as its JSON map names it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TransitionTile {
    pub index: u32,
    pub x: u32,
    pub y: u32,
    pub corners: Corners,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Corners {
    pub nw: String,
    pub ne: String,
    pub sw: String,
    pub se: String,
}

/// The JSON written beside a transition sheet, for an engine to read it by.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TransitionMap {
    pub version: u32,
    pub view: TransitionView,
    pub tile_size: u32,
    pub columns: u32,
    pub a: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub b: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cap: Option<String>,
    pub order: String,
    pub tiles: Vec<TransitionTile>,
}

/// The map of a sheet: each tile's place and corners, named. `other` is B's
/// name (top), or the cap's (side, optional); a side set's cleared corners
/// are "air".
pub fn transition_map(
    view: TransitionView,
    size: u32,
    a: &str,
    other: Option<&str>,
) -> TransitionMap {
    let off = match view {
        TransitionView::Top => other.unwrap_or("b"),
        TransitionView::Side => "air",
    };
    let name = |bit: u32| if bit != 0 { a } else { off }.to_string();
    TransitionMap {
        version: 1,
        view,
        tile_size: size,
        columns: 4,
        a: a.to_string(),
        b: (view == TransitionView::Top).then(|| off.to_string()),
        cap: match view {
            TransitionView::Side => other.map(String::from),
            TransitionView::Top => None,
        },
        order: TRANSITION_ORDER.to_string(),
        tiles: (0..16)
            .map(|index| TransitionTile {
                index,
                x: (index % 4) * size,
                y: (index / 4) * size,
                corners: Corners {
                    nw: name(index & 1),
                    ne: name(index & 2),
                    sw: name(index & 4),
                    se: name(index & 8),
                },
            })
            .collect(),
    }
}

/// `JSON.stringify(value, null, '\t')`.
fn tab_json<T: Serialize>(value: &T) -> Result<String, String> {
    let mut out = Vec::new();
    let fmt = serde_json::ser::PrettyFormatter::with_indent(b"\t");
    let mut ser = serde_json::Serializer::with_formatter(&mut out, fmt);
    value.serialize(&mut ser).map_err(|e| e.to_string())?;
    String::from_utf8(out).map_err(|e| e.to_string())
}

/// The material a set names: `other` is B (top) or the cap (side).
fn other_id(t: &TransitionEntry) -> Option<&str> {
    match t.view {
        TransitionView::Top => t.b.as_deref(),
        TransitionView::Side => t.cap.as_deref(),
    }
}

/// The set's materials as the spec has them, or why it can't be drawn.
fn materials<'s>(
    t: &TransitionEntry,
    spec: &'s AssetSpec,
) -> Result<(&'s AssetEntry, Option<&'s AssetEntry>), String> {
    let find = |id: Option<&str>| {
        id.filter(|id| !id.is_empty())
            .and_then(|id| spec.entries.iter().find(|e| e.id == id))
    };
    let a = find(Some(&t.a));
    let other = find(other_id(t));
    for (id, e) in [(Some(t.a.as_str()), a), (other_id(t), other)] {
        if let Some(id) = id.filter(|id| !id.is_empty()) {
            if e.and_then(|e| e.recipe.as_ref()).is_none() {
                return Err(format!("The set needs {id}'s recipe, and it has none."));
            }
        }
    }
    // A set always names `a`, so the loop above has returned when it is
    // missing; an empty `a` is a set with no material to draw.
    let a = a.ok_or_else(|| "The set needs a material, and it names none.".to_string())?;
    Ok((a, other))
}

fn exists(workdir: &Path, rel: &str) -> bool {
    resolve_path(rel, Some(workdir)).is_ok_and(|p| p.exists())
}

fn write(workdir: &Path, rel: &str, bytes: &[u8]) -> Result<(), String> {
    write_atomic(&resolve_path(rel, Some(workdir))?, bytes)
}

fn recipe_of(e: &AssetEntry) -> Result<TextureRecipe, String> {
    serde_json::from_value(e.recipe.clone().unwrap_or(Value::Null))
        .map_err(|err| format!("Not a texture recipe: {err}"))
}

/// Why a set's drawing stopped: a cancelled run, or a failure for the report.
enum Stop {
    Cancelled,
    Failed(String),
}

impl From<String> for Stop {
    fn from(e: String) -> Self {
        Self::Failed(e)
    }
}

impl From<TurnError> for Stop {
    fn from(e: TurnError) -> Self {
        match e {
            TurnError::Cancelled => Self::Cancelled,
            TurnError::Failed(why) => Self::Failed(why),
        }
    }
}

/// What a set came to, before its id and time are added.
struct Drawn {
    status: EntryStatus,
    attempts: u32,
    reason: Option<String>,
    edge: Option<Value>,
}

/// Draw one set, write its sheet and JSON map, and show the judge the set
/// laid out as a map. One no gets one revised edge; a second keeps the sheet
/// and marks it rejected. `Err` only when the run was cancelled.
pub async fn run_transition(
    t: &TransitionEntry,
    deps: &TransitionDeps<'_>,
) -> Result<TransitionOutcome, TurnError> {
    let started = Instant::now();
    let done = |status, attempts, reason: Option<String>| TransitionOutcome {
        id: t.id.clone(),
        status,
        attempts,
        duration_ms: started.elapsed().as_millis() as u64,
        reason,
        edge: None,
        files: None,
    };
    if deps.cancel.is_cancelled() {
        return Err(TurnError::Cancelled);
    }
    if escapes_workdir(&t.out) {
        return Ok(done(
            EntryStatus::Failed,
            0,
            Some(format!("{} escapes the working directory.", t.out)),
        ));
    }
    if exists(deps.workdir, &t.out) {
        return Ok(done(EntryStatus::Skipped, 0, None));
    }
    let (a, other) = match materials(t, deps.spec) {
        Ok(m) => m,
        Err(why) => return Ok(done(EntryStatus::Failed, 0, Some(why))),
    };

    let (sheet_path, json_path) = transition_files(&t.out);
    let map = transition_map(t.view, deps.tile_size, &t.a, other_id(t));
    match draw_and_judge(t, a, other, &sheet_path, &json_path, &map, deps).await {
        Ok(d) => Ok(TransitionOutcome {
            edge: d.edge,
            files: Some(vec![sheet_path, json_path]),
            ..done(d.status, d.attempts, d.reason)
        }),
        Err(Stop::Cancelled) => Err(TurnError::Cancelled),
        Err(Stop::Failed(why)) => Ok(done(EntryStatus::Failed, 1, Some(why))),
    }
}

async fn draw_and_judge(
    t: &TransitionEntry,
    a: &AssetEntry,
    other: Option<&AssetEntry>,
    sheet_path: &str,
    json_path: &str,
    map: &TransitionMap,
    deps: &TransitionDeps<'_>,
) -> Result<Drawn, Stop> {
    let recipe_a = recipe_of(a)?;
    let recipe_other = other.map(recipe_of).transpose()?;
    // Each material's own seed, as its texture was drawn: the set's plain
    // tiles are then that texture's tiles.
    let seed_a = texture_seed(a);
    let seed_other = other.map(texture_seed).unwrap_or(0);
    let draw = |edge: &Value| -> Result<Vec<u8>, String> {
        let edge: TransitionEdge = serde_json::from_value(edge.clone())
            .map_err(|e| format!("Not a transition edge: {e}"))?;
        let sheet = texture_transition_render(
            t.view,
            recipe_a.clone(),
            recipe_other.clone(),
            edge,
            deps.tile_size,
            seed_a,
            seed_other,
            Vec::new(),
        )?;
        write(deps.workdir, sheet_path, &sheet)?;
        Ok(sheet)
    };

    let empty = Value::Object(Default::default());
    let mut edge = t.edge.clone().unwrap_or(empty);
    let mut sheet = draw(&edge)?;
    write(
        deps.workdir,
        json_path,
        format!("{}\n", tab_json(map)?).as_bytes(),
    )?;

    // The judge's look at the drawn set, and on a no one revised edge,
    // redrawn. Without a judge, it passes as drawn.
    let mut revised: Option<Value> = None;
    let mut attempt = 1;
    loop {
        let drawn = |status, reason| Drawn {
            status,
            attempts: attempt,
            reason,
            edge: revised.clone(),
        };
        let Some(judge) = deps.judge else {
            return Ok(drawn(EntryStatus::Done, None));
        };
        if deps.cancel.is_cancelled() {
            return Err(Stop::Cancelled);
        }
        let shown = texture_transition_preview(t.view, sheet.clone(), deps.tile_size)?;
        let verdict = judge.judge_transition(deps.spec, t, &shown).await?;
        let Some(verdict) = verdict.filter(|v| !v.ok) else {
            return Ok(drawn(EntryStatus::Done, None));
        };
        let next = if attempt == 1 {
            let asked = TransitionEntry {
                edge: Some(edge.clone()),
                ..t.clone()
            };
            revise_edge(&asked, &verdict.reason, deps.recipes, Some(&shown)).await?
        } else {
            None
        };
        let Some(next) = next else {
            return Ok(drawn(EntryStatus::Unresolved, Some(verdict.reason)));
        };
        edge = next.clone();
        revised = Some(next);
        sheet = draw(&edge)?;
        attempt += 1;
    }
}

/// The spec after a run drew its sets: a revised edge kept, a set the judge
/// never passed marked `rejected`, one that passed unmarked. `None` when
/// nothing changed.
pub fn apply_transitions(spec: &AssetSpec, outcomes: &[TransitionOutcome]) -> Option<AssetSpec> {
    let sets = spec.transitions.as_ref().filter(|ts| !ts.is_empty())?;
    if outcomes.is_empty() {
        return None;
    }
    let mut changed = false;
    let transitions = sets
        .iter()
        .map(|t| {
            // The last outcome for an id wins, as a `Map` built from them keeps.
            let Some(o) = outcomes.iter().rev().find(|o| o.id == t.id) else {
                return t.clone();
            };
            let mut next = t.clone();
            if let Some(edge) = &o.edge {
                next.edge = Some(edge.clone());
            }
            if o.status == EntryStatus::Unresolved {
                next.rejected = Some(
                    o.reason
                        .clone()
                        .unwrap_or_else(|| "rejected by the check".into()),
                );
            }
            if o.status == EntryStatus::Done {
                next.rejected = None;
            }
            if next != *t {
                changed = true;
            }
            next
        })
        .collect();
    changed.then(|| AssetSpec {
        transitions: Some(transitions),
        ..spec.clone()
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::image_ops::png::encode_rgba;
    use crate::image_ops::profile::AssetKind;
    use crate::jobs::pipelines::asset_generation::deps::fake::FakeTurns;
    use crate::jobs::pipelines::asset_generation::spec::fixtures;

    fn r() -> Value {
        json!({ "base": { "ramp": ["#000000", "#ffffff"] }, "layers": [] })
    }

    fn texture(id: &str, recipe: Option<Value>) -> AssetEntry {
        AssetEntry {
            kind: AssetKind::Texture,
            prompt: id.into(),
            out: format!("t/{id}.png"),
            recipe,
            ..fixtures::entry(id)
        }
    }

    fn spec() -> AssetSpec {
        AssetSpec {
            style: crate::jobs::pipelines::asset_generation::spec::AssetStyle {
                prompt: "pixel art".into(),
                ..Default::default()
            },
            entries: vec![
                texture("grass", Some(r())),
                texture("dirt", Some(r())),
                texture("mud", None),
            ],
            ..fixtures::spec()
        }
    }

    fn top() -> TransitionEntry {
        TransitionEntry {
            id: "grass_dirt".into(),
            view: TransitionView::Top,
            a: "grass".into(),
            b: Some("dirt".into()),
            cap: None,
            out: "t/sets/grass_dirt.png".into(),
            edge: Some(json!({ "wobble": 0.1 })),
            rejected: None,
            notes: None,
        }
    }

    fn side() -> TransitionEntry {
        TransitionEntry {
            id: "ledge".into(),
            view: TransitionView::Side,
            a: "dirt".into(),
            b: None,
            cap: Some("grass".into()),
            out: "t/l.png".into(),
            edge: None,
            rejected: None,
            notes: None,
        }
    }

    /// A run's surroundings: a working folder, a model, and the spec.
    struct Harness {
        dir: tempfile::TempDir,
        cancel: CancellationToken,
        spec: AssetSpec,
        anchor: Vec<u8>,
    }

    impl Harness {
        fn new() -> Self {
            let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([1, 2, 3, 255]));
            Self {
                dir: tempfile::tempdir().unwrap(),
                cancel: CancellationToken::new(),
                spec: spec(),
                anchor: encode_rgba(&img, "anchor").unwrap(),
            }
        }

        /// Draw `t` with `turns` as the judge and the reviser; no judge when
        /// `judging` is false.
        async fn run(
            &self,
            t: &TransitionEntry,
            turns: &FakeTurns,
            judging: bool,
        ) -> Result<TransitionOutcome, TurnError> {
            let judge = VisionJudge {
                turns,
                style_prompt: &self.spec.style.prompt,
                anchor: &self.anchor,
            };
            let recipes = RecipeDeps { turns, tone: None };
            let deps = TransitionDeps {
                spec: &self.spec,
                tile_size: 32,
                workdir: self.dir.path(),
                cancel: &self.cancel,
                judge: judging.then_some(&judge),
                recipes: &recipes,
            };
            run_transition(t, &deps).await
        }

        fn read(&self, rel: &str) -> Option<Vec<u8>> {
            std::fs::read(self.dir.path().join(rel)).ok()
        }

        fn files(&self) -> Vec<String> {
            let mut out = Vec::new();
            for e in walk(self.dir.path()) {
                let rel = e.strip_prefix(self.dir.path()).unwrap();
                out.push(rel.to_string_lossy().replace('\\', "/"));
            }
            out.sort();
            out
        }
    }

    fn walk(dir: &Path) -> Vec<std::path::PathBuf> {
        let mut out = Vec::new();
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                out.extend(walk(&p));
            } else {
                out.push(p);
            }
        }
        out
    }

    fn rendered(view: TransitionView, other: bool, edge: Value, seeds: (u32, u32)) -> Vec<u8> {
        let recipe: TextureRecipe = serde_json::from_value(r()).unwrap();
        texture_transition_render(
            view,
            recipe.clone(),
            other.then_some(recipe),
            serde_json::from_value(edge).unwrap(),
            32,
            seeds.0,
            seeds.1,
            Vec::new(),
        )
        .unwrap()
    }

    fn judgement(ok: bool) -> Value {
        json!({ "ok": ok, "reason": "a ruler line" })
    }

    fn revision(wobble: f64) -> Value {
        json!({ "edges": [{ "id": "grass_dirt", "edge": { "wobble": wobble } }] })
    }

    #[tokio::test]
    async fn draws_a_top_set_from_both_materials_recipes_and_seeds_and_writes_its_map() {
        let h = Harness::new();
        let o = h.run(&top(), &FakeTurns::new(true), false).await.unwrap();
        assert_eq!((o.status, o.attempts), (EntryStatus::Done, 1));
        let s = spec();
        let seeds = (texture_seed(&s.entries[0]), texture_seed(&s.entries[1]));
        let want = rendered(TransitionView::Top, true, json!({ "wobble": 0.1 }), seeds);
        assert_eq!(h.read("t/sets/grass_dirt.png"), Some(want));
        assert_eq!(
            h.files(),
            vec!["t/sets/grass_dirt.json", "t/sets/grass_dirt.png"]
        );
        let text = String::from_utf8(h.read("t/sets/grass_dirt.json").unwrap()).unwrap();
        assert!(text.ends_with("}\n") && text.contains("\n\t\"view\": \"top\""));
        let map: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(map["view"], "top");
        assert_eq!(map["a"], "grass");
        assert_eq!(map["b"], "dirt");
        assert_eq!(map["tile_size"], 32);
        assert_eq!(
            o.files,
            Some(vec![
                "t/sets/grass_dirt.png".to_string(),
                "t/sets/grass_dirt.json".to_string()
            ])
        );
    }

    #[tokio::test]
    async fn skips_a_set_whose_sheet_is_already_there() {
        let h = Harness::new();
        std::fs::create_dir_all(h.dir.path().join("t/sets")).unwrap();
        std::fs::write(h.dir.path().join("t/sets/grass_dirt.png"), b"x").unwrap();
        let o = h.run(&top(), &FakeTurns::new(true), false).await.unwrap();
        assert_eq!(o.status, EntryStatus::Skipped);
        assert_eq!(h.read("t/sets/grass_dirt.png"), Some(b"x".to_vec()));
        assert_eq!(h.read("t/sets/grass_dirt.json"), None);
    }

    #[tokio::test]
    async fn fails_a_set_whose_material_has_no_recipe_naming_it() {
        let h = Harness::new();
        let t = TransitionEntry {
            b: Some("mud".into()),
            ..top()
        };
        let o = h.run(&t, &FakeTurns::new(true), false).await.unwrap();
        assert_eq!(o.status, EntryStatus::Failed);
        assert_eq!(
            o.reason.as_deref(),
            Some("The set needs mud's recipe, and it has none.")
        );
    }

    #[tokio::test]
    async fn fails_a_set_that_leaves_the_working_folder() {
        let h = Harness::new();
        let t = TransitionEntry {
            out: "../x.png".into(),
            ..top()
        };
        let o = h.run(&t, &FakeTurns::new(true), false).await.unwrap();
        assert_eq!(o.status, EntryStatus::Failed);
        assert_eq!(
            o.reason.as_deref(),
            Some("../x.png escapes the working directory.")
        );
    }

    #[tokio::test]
    async fn revises_the_edge_once_on_a_no_and_keeps_the_revision() {
        let h = Harness::new();
        let turns = FakeTurns::new(true)
            .call(judgement(false))
            .call(revision(0.22))
            .call(judgement(true));
        let o = h.run(&top(), &turns, true).await.unwrap();
        assert_eq!((o.status, o.attempts), (EntryStatus::Done, 2));
        assert_eq!(o.edge, Some(json!({ "wobble": 0.22 })));
        let s = spec();
        let seeds = (texture_seed(&s.entries[0]), texture_seed(&s.entries[1]));
        let first = rendered(TransitionView::Top, true, json!({ "wobble": 0.1 }), seeds);
        let second = rendered(TransitionView::Top, true, json!({ "wobble": 0.22 }), seeds);
        assert_eq!(h.read("t/sets/grass_dirt.png"), Some(second));
        // The reviser saw what the judge saw: the set laid out as a map.
        let seen = turns.seen();
        let preview = texture_transition_preview(TransitionView::Top, first, 32).unwrap();
        assert_eq!(seen[0].kind, "asset.judge");
        assert_eq!(seen[0].images, vec![h.anchor.clone(), preview.clone()]);
        assert_eq!(seen[1].kind, "asset.recipes");
        assert_eq!(seen[1].images, vec![preview]);
    }

    #[tokio::test]
    async fn keeps_the_sheet_and_says_why_after_a_second_no() {
        let h = Harness::new();
        let turns = FakeTurns::new(true)
            .call(judgement(false))
            .call(revision(0.2))
            .call(judgement(false));
        let o = h.run(&top(), &turns, true).await.unwrap();
        assert_eq!((o.status, o.attempts), (EntryStatus::Unresolved, 2));
        assert_eq!(o.reason.as_deref(), Some("a ruler line"));
        let judged = turns
            .seen()
            .iter()
            .filter(|s| s.kind == "asset.judge")
            .count();
        assert_eq!(judged, 2);
        assert!(h.read("t/sets/grass_dirt.png").is_some());
    }

    #[tokio::test]
    async fn asks_no_judge_when_none_will_look() {
        let h = Harness::new();
        let turns = FakeTurns::new(true);
        h.run(&top(), &turns, false).await.unwrap();
        assert!(turns.seen().is_empty());
    }

    #[tokio::test]
    async fn a_judge_that_fails_fails_the_set_and_a_cancelled_run_stops() {
        let h = Harness::new();
        let turns = FakeTurns::new(true).reply(Err(TurnError::Failed("down".into())));
        let o = h.run(&top(), &turns, true).await.unwrap();
        assert_eq!((o.status, o.attempts), (EntryStatus::Failed, 1));
        assert_eq!(o.reason.as_deref(), Some("down"));

        let h = Harness::new();
        let turns = FakeTurns::new(true).reply(Err(TurnError::Cancelled));
        assert_eq!(h.run(&top(), &turns, true).await, Err(TurnError::Cancelled));
        h.cancel.cancel();
        assert_eq!(
            h.run(&top(), &FakeTurns::new(true), false).await,
            Err(TurnError::Cancelled)
        );
    }

    #[tokio::test]
    async fn draws_a_side_set_from_the_ground_and_its_cap_or_the_ground_alone() {
        let h = Harness::new();
        h.run(&side(), &FakeTurns::new(true), false).await.unwrap();
        let s = spec();
        let seeds = (texture_seed(&s.entries[1]), texture_seed(&s.entries[0]));
        let want = rendered(TransitionView::Side, true, json!({}), seeds);
        assert_eq!(h.read("t/l.png"), Some(want));
        let map: Value = serde_json::from_slice(&h.read("t/l.json").unwrap()).unwrap();
        assert_eq!(map["cap"], "grass");

        let h = Harness::new();
        let bare = TransitionEntry {
            cap: None,
            ..side()
        };
        h.run(&bare, &FakeTurns::new(true), false).await.unwrap();
        let alone = rendered(TransitionView::Side, false, json!({}), (seeds.0, 0));
        assert_eq!(h.read("t/l.png"), Some(alone));
        let map: Value = serde_json::from_slice(&h.read("t/l.json").unwrap()).unwrap();
        assert!(map.get("cap").is_none());
        assert!(map.get("b").is_none());
        assert_eq!(map["tiles"][0]["corners"]["nw"], "air");
    }

    #[test]
    fn transition_files_put_the_map_beside_the_sheet() {
        let files = |p: &str| transition_files(p);
        assert_eq!(files("t/a.png"), ("t/a.png".into(), "t/a.json".into()));
        assert_eq!(files("t.d/a"), ("t.d/a".into(), "t.d/a.json".into()));
        assert_eq!(files("a\\b.png"), ("a\\b.png".into(), "a\\b.json".into()));
    }

    #[test]
    fn a_map_names_each_tiles_corners() {
        let m = transition_map(TransitionView::Top, 16, "grass", Some("dirt"));
        assert_eq!(m.tiles.len(), 16);
        let t5 = &m.tiles[5];
        assert_eq!((t5.x, t5.y), (16, 16));
        assert_eq!(
            [
                &t5.corners.nw,
                &t5.corners.ne,
                &t5.corners.sw,
                &t5.corners.se
            ],
            ["grass", "dirt", "grass", "dirt"]
        );
        let unnamed = transition_map(TransitionView::Top, 16, "grass", None);
        assert_eq!(unnamed.b.as_deref(), Some("b"));
    }

    fn with_set(rejected: Option<&str>) -> AssetSpec {
        AssetSpec {
            transitions: Some(vec![TransitionEntry {
                rejected: rejected.map(String::from),
                ..top()
            }]),
            ..spec()
        }
    }

    fn outcome(status: EntryStatus) -> TransitionOutcome {
        TransitionOutcome {
            id: "grass_dirt".into(),
            status,
            attempts: 1,
            duration_ms: 1,
            reason: None,
            edge: None,
            files: None,
        }
    }

    #[test]
    fn keeps_a_revised_edge_and_marks_a_set_the_judge_never_passed() {
        let o = TransitionOutcome {
            attempts: 2,
            reason: Some("seams".into()),
            edge: Some(json!({ "wobble": 0.2 })),
            ..outcome(EntryStatus::Unresolved)
        };
        let s = apply_transitions(&with_set(None), &[o]).unwrap();
        let t = &s.transitions.unwrap()[0];
        assert_eq!(t.edge, Some(json!({ "wobble": 0.2 })));
        assert_eq!(t.rejected.as_deref(), Some("seams"));
    }

    #[test]
    fn unmarks_a_set_that_passed_this_time_and_changes_nothing_otherwise() {
        let s = apply_transitions(&with_set(Some("seams")), &[outcome(EntryStatus::Done)]).unwrap();
        assert_eq!(s.transitions.unwrap()[0].rejected, None);
        assert!(apply_transitions(&with_set(None), &[outcome(EntryStatus::Done)]).is_none());
    }

    #[test]
    fn an_outcome_serializes_as_the_typescript_names_it() {
        let o = TransitionOutcome {
            files: Some(vec!["a.png".into()]),
            ..outcome(EntryStatus::Done)
        };
        assert_eq!(
            serde_json::to_value(&o).unwrap(),
            json!({ "id": "grass_dirt", "status": "done", "attempts": 1, "durationMs": 1,
                    "files": ["a.png"] })
        );
    }
}
