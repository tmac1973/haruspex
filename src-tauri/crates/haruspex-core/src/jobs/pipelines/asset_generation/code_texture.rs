//! A texture drawn by code from its recipe, in place of the image model.
//!
//! Kept apart from `generate` like the sheet loop is: the single-image path
//! and this one share bookkeeping (`Record`), not steps.

use std::collections::HashMap;
use std::time::Instant;

use async_trait::async_trait;
use serde_json::Value;

use super::deps::TurnError;
use super::gate::{judge_unavailable, maybe_judge};
use super::generate::{escapes_reason, outcome, GenerateDeps, Record};
use super::guards::escapes_workdir;
use super::recipes::{texture_seed, variant_paths, DrawnRecipe};
use super::spec::{AssetEntry, AssetSpec};
use super::tools::AssetJudgement;
use super::types::{EntryOutcome, EntryStatus};

/// How a code-drawn texture is drawn, shown and revised. The job builds it
/// from `image_ops::ops` (`texture_render`, the tiled or ground preview, the
/// ground contrast) and `recipes::revise_recipe`.
#[async_trait]
pub trait CodeTextureDraw: Send + Sync {
    /// PNG bytes for each variant, base first.
    async fn render(
        &self,
        recipe: &Value,
        seed: u32,
        variants: u32,
    ) -> Result<Vec<Vec<u8>>, String>;

    /// A tile laid 3×3, for the judge to see what repeats, with some of the
    /// set's sprites stood on it when `with_sprites`.
    async fn preview(&self, tile: &[u8]) -> Result<Vec<u8>, String>;

    /// `None` when the set's sprites show up on this tile, else why not,
    /// said to the recipe writer. Always `None` when the set has no sprites
    /// to measure.
    async fn contrast(&self, tile: &[u8]) -> Result<Option<String>, String>;

    /// `None` when the tile is even, else where a spot shows in every copy and
    /// how to take it out.
    async fn repeats(&self, recipe: &Value, tile: &[u8]) -> Result<Option<String>, String>;

    /// A new recipe after the judge's no, with what it draws, or `None`.
    /// `preview` is what the judge saw: the tile laid 3×3.
    async fn revise(
        &self,
        entry: &AssetEntry,
        reason: &str,
        preview: &[u8],
    ) -> Result<Option<DrawnRecipe>, TurnError>;
}

/// Textures drawn by code (`CodeTextureDeps`).
pub struct CodeTextureDeps<'a> {
    /// Tiles per texture.
    pub variants: u32,
    /// Whether `preview` stands sprites on the tile.
    pub with_sprites: bool,
    /// Why an entry has no recipe, when the recipe stage gave up on it.
    pub recipe_failures: HashMap<String, String>,
    pub draw: &'a dyn CodeTextureDraw,
}

/// One more sentence for the judge, about a tile drawn by code.
pub const CODE_TEXTURE_HINT: &str = concat!(
    "This tile was drawn by code from simple layers, not painted: judge only ",
    "whether it reads as the material, seen from directly above, not its detail. ",
    "It is shown laid 3×3, as a map lays it, so the nine copies are expected ",
    "and are not \"a grid of separate tiles\". Reject it if something that ",
    "should be occasional — a painted line, a stain, a crack, a patch — sits at ",
    "the same spot in every copy, so the copies read as a grid. A regular ",
    "pattern the material has, like bricks or floor tiles, is fine."
);

/// The judge's sentence for a preview with the set's sprites stood on it.
pub const SPRITES_HINT: &str = concat!(
    "Three of the set's sprites stand on the diagonal to show how they read on ",
    "this ground; they are not part of the tile. Reject it as well if any of ",
    "them is hard to pick out against the ground."
);

/// Goes before what the repeat measure found.
const REPEAT_HINT: &str = "A measure of the tile, to check by eye:";

/// How many times a rejected recipe is rewritten before its tiles are kept
/// as they are.
pub const MAX_RECIPE_REVISIONS: u32 = 2;

/// What one code-drawn texture runs with.
pub struct CodeTextureContext<'a> {
    pub spec: &'a AssetSpec,
    pub deps: &'a GenerateDeps<'a>,
    pub code: &'a CodeTextureDeps<'a>,
    pub record: Record<'a>,
}

fn failed(e: String) -> TurnError {
    TurnError::Failed(e)
}

/// The tile laid 3×3 for the judge; built only when the judge will look.
async fn for_judge(tile: &[u8], ctx: &CodeTextureContext<'_>) -> Result<Vec<u8>, TurnError> {
    let judge = &ctx.deps.judge;
    if judge.judge.turns.vision_supported() && judge.enabled {
        ctx.code.draw.preview(tile).await.map_err(failed)
    } else {
        Ok(tile.to_vec())
    }
}

/// The measured check first, then the judge. A tile the sprites vanish into
/// goes back to the recipe writer with the numbers, without spending a look.
async fn review(
    recipe: &Value,
    tile: &[u8],
    shown: &[u8],
    subject: &AssetEntry,
    ctx: &CodeTextureContext<'_>,
    degraded: &mut Vec<String>,
) -> Result<Option<AssetJudgement>, TurnError> {
    if let Some(blends) = ctx.code.draw.contrast(tile).await.map_err(failed)? {
        return Ok(Some(AssetJudgement {
            ok: false,
            reason: blends,
        }));
    }
    let mut hint = CODE_TEXTURE_HINT.to_string();
    if ctx.code.with_sprites {
        hint.push_str(&format!(" {SPRITES_HINT}"));
    }
    // Only advice: the judge decides whether it shows.
    let repeats = ctx.code.draw.repeats(recipe, tile).await.map_err(failed)?;
    if let Some(spot) = &repeats {
        hint.push_str(&format!(" {REPEAT_HINT} {spot}"));
    }
    let judged = maybe_judge(subject, shown, &ctx.deps.judge, false, Some(&hint)).await?;
    if let Some(why) = &judged.unavailable {
        degraded.push(judge_unavailable(why));
    }
    let mut verdict = judged.verdict;
    if let (Some(v), Some(spot)) = (verdict.as_mut().filter(|v| !v.ok), repeats) {
        v.reason.push_str(&format!(" Measured: {spot}"));
    }
    Ok(verdict)
}

/// Render a recipe's tiles and write them; the base tile.
async fn draw(
    recipe: &Value,
    seed: u32,
    paths: &[String],
    ctx: &CodeTextureContext<'_>,
) -> Result<Vec<u8>, TurnError> {
    let tiles = ctx
        .code
        .draw
        .render(recipe, seed, ctx.code.variants)
        .await
        .map_err(failed)?;
    for (path, bytes) in paths.iter().zip(&tiles) {
        ctx.deps.write_bytes(path, bytes).await.map_err(failed)?;
    }
    tiles
        .into_iter()
        .next()
        .ok_or_else(|| failed("The recipe drew no tiles.".into()))
}

fn non_empty(s: &Option<String>) -> Option<&str> {
    s.as_deref().filter(|s| !s.is_empty())
}

/// A texture drawn by code: render its variants, write them, and show the
/// judge the first, tiled 3×3. Each no gets a revised recipe, written while
/// looking at that preview, up to [`MAX_RECIPE_REVISIONS`]. One more no keeps
/// the tiles and marks them rejected, like any other asset that never passed.
pub async fn run_code_texture(index: usize, ctx: &CodeTextureContext<'_>) -> Result<(), TurnError> {
    let (spec, deps, code) = (ctx.spec, ctx.deps, ctx.code);
    deps.check_cancel()?;
    let entry = &spec.entries[index];
    let started = Instant::now();
    let record = |o: EntryOutcome| (ctx.record)(index, started, o, None);
    let fail = |reason: String| record(outcome(EntryStatus::Failed, 0, None, vec![], Some(reason)));
    if escapes_workdir(&entry.out) {
        fail(escapes_reason(&entry.out));
        return Ok(());
    }
    if deps.exists(&entry.out).await {
        record(outcome(EntryStatus::Skipped, 0, None, vec![], None));
        return Ok(());
    }
    let Some(mut recipe) = entry.recipe.clone().filter(|r| !r.is_null()) else {
        let reason = code
            .recipe_failures
            .get(&entry.id)
            .cloned()
            .unwrap_or_else(|| "No recipe was written for this texture.".into());
        fail(reason);
        return Ok(());
    };
    let seed = texture_seed(entry);
    let paths = variant_paths(&entry.out, code.variants);

    let mut drawn = entry.drawn.clone();
    let mut revised: Option<Value> = None;
    let mut degraded: Vec<String> = Vec::new();
    let result: Result<(), TurnError> = async {
        let mut first = draw(&recipe, seed, &paths, ctx).await?;
        let mut attempt: u32 = 1;
        loop {
            // Judged against what the recipe draws, when the model said: the
            // prompt may name details no recipe can draw
            // ("graffiti-covered").
            let subject = match non_empty(&drawn) {
                Some(d) => AssetEntry {
                    prompt: d.to_string(),
                    ..entry.clone()
                },
                None => entry.clone(),
            };
            let shown = for_judge(&first, ctx).await?;
            let verdict = review(&recipe, &first, &shown, &subject, ctx, &mut degraded).await?;
            let base = |status: EntryStatus, reason: Option<String>| {
                let mut o = outcome(status, attempt, Some(seed as u64), degraded.clone(), reason);
                o.code_drawn = Some(true);
                o.variants = Some(paths.clone());
                if let Some(r) = &revised {
                    o.recipe = Some(r.clone());
                    o.drawn = non_empty(&drawn).map(String::from);
                }
                o
            };
            let verdict = match verdict {
                Some(v) if !v.ok => v,
                _ => {
                    record(base(EntryStatus::Done, None));
                    return Ok(());
                }
            };
            let next = if attempt <= MAX_RECIPE_REVISIONS {
                let asked = AssetEntry {
                    recipe: Some(recipe.clone()),
                    drawn: drawn.clone(),
                    ..entry.clone()
                };
                code.draw.revise(&asked, &verdict.reason, &shown).await?
            } else {
                None
            };
            let Some(next) = next else {
                // The tiles stay: they tile, which is more than the image
                // model's would. The spec marks them for Review assets.
                let mut o = base(EntryStatus::Unresolved, Some(verdict.reason));
                o.kept = Some(true);
                record(o);
                return Ok(());
            };
            recipe = next.recipe.clone();
            revised = Some(next.recipe);
            if !next.drawn.is_empty() {
                drawn = Some(next.drawn);
            }
            first = draw(&recipe, seed, &paths, ctx).await?;
            attempt += 1;
        }
    }
    .await;
    match result {
        Ok(()) => Ok(()),
        Err(TurnError::Cancelled) => Err(TurnError::Cancelled),
        Err(TurnError::Failed(e)) => {
            fail(e);
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use serde_json::json;

    use super::super::deps::fake::FakeTurns;
    use super::super::generate::harness::{entry, full, spec_of, Harness};
    use super::super::generate::{generate_entries, EntryResult};
    use super::*;
    use crate::image_ops::profile::AssetKind;
    use crate::sync_util::LockExt;

    type Contrast = Box<dyn Fn(usize) -> Option<String> + Send + Sync>;
    type Revise = Box<dyn Fn(usize) -> Option<DrawnRecipe> + Send + Sync>;

    /// Tiles `[k]` for variant k; the preview of a tile is `[9, ..tile]`.
    struct FakeDraw {
        contrast: Contrast,
        revise: Revise,
        repeats: Option<String>,
        renders: Mutex<Vec<(Value, u32)>>,
        previews: Mutex<Vec<Vec<u8>>>,
        contrasts: Mutex<usize>,
        revisions: Mutex<Vec<(AssetEntry, String, Vec<u8>)>>,
        render_fails: bool,
    }

    impl Default for FakeDraw {
        fn default() -> Self {
            Self {
                contrast: Box::new(|_| None),
                revise: Box::new(|_| None),
                repeats: None,
                renders: Mutex::default(),
                previews: Mutex::default(),
                contrasts: Mutex::default(),
                revisions: Mutex::default(),
                render_fails: false,
            }
        }
    }

    #[async_trait]
    impl CodeTextureDraw for FakeDraw {
        async fn render(
            &self,
            recipe: &Value,
            seed: u32,
            variants: u32,
        ) -> Result<Vec<Vec<u8>>, String> {
            if self.render_fails {
                return Err("layers[0]: unknown variant `lava`".into());
            }
            self.renders.lock_or_recover().push((recipe.clone(), seed));
            Ok((0..variants).map(|k| vec![k as u8]).collect())
        }

        async fn preview(&self, tile: &[u8]) -> Result<Vec<u8>, String> {
            self.previews.lock_or_recover().push(tile.to_vec());
            Ok([&[9u8][..], tile].concat())
        }

        async fn contrast(&self, _: &[u8]) -> Result<Option<String>, String> {
            let n = {
                let mut c = self.contrasts.lock_or_recover();
                *c += 1;
                *c
            };
            Ok((self.contrast)(n))
        }

        async fn repeats(&self, _: &Value, _: &[u8]) -> Result<Option<String>, String> {
            Ok(self.repeats.clone())
        }

        async fn revise(
            &self,
            entry: &AssetEntry,
            reason: &str,
            preview: &[u8],
        ) -> Result<Option<DrawnRecipe>, TurnError> {
            let n = {
                let mut seen = self.revisions.lock_or_recover();
                seen.push((entry.clone(), reason.to_string(), preview.to_vec()));
                seen.len()
            };
            Ok((self.revise)(n))
        }
    }

    fn recipe() -> Value {
        json!({ "base": { "ramp": ["#000000", "#ffffff"] }, "layers": [] })
    }

    fn texture(i: usize) -> AssetEntry {
        AssetEntry {
            kind: AssetKind::Texture,
            recipe: Some(recipe()),
            ..entry(i)
        }
    }

    fn verdict(ok: bool, reason: &str) -> Value {
        json!({ "ok": ok, "reason": reason })
    }

    fn judging(turns: FakeTurns) -> Harness {
        Harness::new(full()).seeing(turns, true)
    }

    fn revising(drawn: &'static str, recipe: Value) -> Revise {
        Box::new(move |_| {
            Some(DrawnRecipe {
                recipe: recipe.clone(),
                drawn: drawn.into(),
            })
        })
    }

    async fn run_with(
        h: &Harness,
        draw: &FakeDraw,
        spec: &AssetSpec,
        with_sprites: bool,
        failures: HashMap<String, String>,
    ) -> Vec<EntryResult> {
        let code = CodeTextureDeps {
            variants: 4,
            with_sprites,
            recipe_failures: failures,
            draw,
        };
        generate_entries(spec, &h.deps(Some(code))).await.unwrap()
    }

    async fn run(h: &Harness, draw: &FakeDraw, spec: &AssetSpec) -> Vec<EntryResult> {
        run_with(h, draw, spec, false, HashMap::new()).await
    }

    const TILES: [&str; 4] = ["out/e0.png", "out/e0_1.png", "out/e0_2.png", "out/e0_3.png"];

    #[tokio::test]
    async fn never_sends_a_texture_to_the_image_model_and_writes_every_variant() {
        let (h, draw) = (Harness::new(full()), FakeDraw::default());
        let r = &run(&h, &draw, &spec_of(vec![texture(0)])).await[0];
        assert!(h.images.requests().is_empty());
        assert_eq!(h.written(), TILES);
        assert_eq!(r.outcome.status, EntryStatus::Done);
        assert_eq!(r.outcome.code_drawn, Some(true));
        assert_eq!(
            r.outcome.variants.as_deref(),
            Some(&TILES.map(String::from)[..])
        );
    }

    #[tokio::test]
    async fn still_sends_sprites_to_the_image_model() {
        let (h, draw) = (Harness::new(full()), FakeDraw::default());
        run(&h, &draw, &spec_of(vec![texture(0), entry(1)])).await;
        assert_eq!(h.images.requests().len(), 1);
    }

    #[tokio::test]
    async fn fails_a_texture_the_recipe_stage_gave_up_on_with_its_reason() {
        let (h, draw) = (Harness::new(full()), FakeDraw::default());
        let spec = spec_of(vec![AssetEntry {
            recipe: None,
            ..texture(0)
        }]);
        let failures = HashMap::from([("e0".to_string(), "layers[0].color: bad".to_string())]);
        let r = &run_with(&h, &draw, &spec, false, failures).await[0];
        assert_eq!(r.outcome.status, EntryStatus::Failed);
        assert_eq!(r.outcome.reason.as_deref(), Some("layers[0].color: bad"));
        assert!(h.written().is_empty());
    }

    #[tokio::test]
    async fn fails_a_texture_whose_recipe_cannot_be_drawn() {
        let h = Harness::new(full());
        let draw = FakeDraw {
            render_fails: true,
            ..FakeDraw::default()
        };
        let r = &run(&h, &draw, &spec_of(vec![texture(0)])).await[0];
        assert_eq!(r.outcome.status, EntryStatus::Failed);
        assert_eq!(r.outcome.attempts, 0);
        assert!(r.outcome.reason.as_deref().unwrap().contains("lava"));
    }

    #[tokio::test]
    async fn skips_a_texture_already_on_disk() {
        let (mut h, draw) = (Harness::new(full()), FakeDraw::default());
        h.present("out/e0.png");
        let r = &run(&h, &draw, &spec_of(vec![texture(0)])).await[0];
        assert_eq!(r.outcome.status, EntryStatus::Skipped);
        assert!(draw.renders.lock_or_recover().is_empty());
    }

    #[tokio::test]
    async fn revises_the_recipe_on_a_no_and_keeps_the_revision() {
        let revised = json!({ "base": { "ramp": ["#111111", "#eeeeee"] }, "layers": [] });
        let turns = FakeTurns::new(true)
            .call(verdict(false, "looks like carpet"))
            .call(verdict(true, ""));
        let h = judging(turns);
        let draw = FakeDraw {
            revise: revising("dark tiles", revised.clone()),
            ..FakeDraw::default()
        };
        let o = &run(&h, &draw, &spec_of(vec![texture(0)])).await[0].outcome;
        assert_eq!((o.status, o.attempts), (EntryStatus::Done, 2));
        assert_eq!(o.recipe.as_ref(), Some(&revised));
        assert_eq!(o.drawn.as_deref(), Some("dark tiles"));
        let renders = draw.renders.lock_or_recover();
        assert_eq!(renders.len(), 2);
        assert_eq!(renders[1].0, revised);
    }

    #[tokio::test]
    async fn tells_the_judge_and_the_reviser_of_a_spot_that_repeats() {
        let turns = FakeTurns::new(true)
            .call(verdict(false, "a dark patch."))
            .call(verdict(true, ""));
        let h = judging(turns);
        let draw = FakeDraw {
            repeats: Some("A darker spot near the top left.".into()),
            revise: revising("", recipe()),
            ..FakeDraw::default()
        };
        let o = &run(&h, &draw, &spec_of(vec![texture(0)])).await[0].outcome;
        // Advice only: the judge's yes stands, with the spot still there.
        assert_eq!((o.status, o.attempts), (EntryStatus::Done, 2));
        let seen = h.turns.seen();
        assert!(seen[0].prompt.contains("A darker spot near the top left."));
        assert_eq!(
            draw.revisions.lock_or_recover()[0].1,
            "a dark patch. Measured: A darker spot near the top left."
        );
    }

    #[tokio::test]
    async fn revises_twice_showing_the_reviser_what_the_judge_saw() {
        let no = verdict(false, "looks like carpet");
        let turns = FakeTurns::new(true)
            .call(no.clone())
            .call(no)
            .call(verdict(true, ""));
        let h = judging(turns);
        let draw = FakeDraw {
            revise: revising("", recipe()),
            ..FakeDraw::default()
        };
        let o = &run(&h, &draw, &spec_of(vec![texture(0)])).await[0].outcome;
        assert_eq!((o.status, o.attempts), (EntryStatus::Done, 3));
        let revisions = draw.revisions.lock_or_recover();
        assert_eq!(revisions.len(), 2);
        // The preview: 9, then the base tile's bytes.
        assert_eq!(revisions[0].2, [9, 0]);
    }

    #[tokio::test]
    async fn keeps_the_tiles_and_marks_them_rejected_after_a_third_no() {
        let no = verdict(false, "looks like carpet");
        let turns = FakeTurns::new(true)
            .call(no.clone())
            .call(no.clone())
            .call(no);
        let h = judging(turns);
        let draw = FakeDraw {
            revise: revising("", recipe()),
            ..FakeDraw::default()
        };
        let o = &run(&h, &draw, &spec_of(vec![texture(0)])).await[0].outcome;
        assert_eq!(o.status, EntryStatus::Unresolved);
        assert_eq!(o.kept, Some(true));
        assert_eq!(o.reason.as_deref(), Some("looks like carpet"));
        assert_eq!(h.turns.seen().len(), 3);
        assert_eq!(draw.revisions.lock_or_recover().len(), 2);
    }

    #[tokio::test]
    async fn shows_the_judge_the_base_tile_laid_3x3_not_the_tile_alone() {
        let h = judging(FakeTurns::new(true).call(verdict(true, "")));
        let draw = FakeDraw::default();
        run(&h, &draw, &spec_of(vec![texture(0)])).await;
        assert_eq!(*draw.previews.lock_or_recover(), [vec![0]]);
        assert_eq!(h.turns.seen()[0].images[1], [9, 0]);
    }

    #[tokio::test]
    async fn sends_a_tile_the_sprites_vanish_into_back_without_asking_the_judge() {
        let h = judging(FakeTurns::new(true).call(verdict(true, "")));
        let draw = FakeDraw {
            contrast: Box::new(|n| (n == 1).then(|| "hard to see".to_string())),
            revise: revising("", recipe()),
            ..FakeDraw::default()
        };
        let o = &run(&h, &draw, &spec_of(vec![texture(0)])).await[0].outcome;
        assert_eq!((o.status, o.attempts), (EntryStatus::Done, 2));
        assert_eq!(draw.revisions.lock_or_recover()[0].1, "hard to see");
        assert_eq!(h.turns.seen().len(), 1);
    }

    #[tokio::test]
    async fn checks_contrast_even_when_nothing_will_judge_it() {
        let h = Harness::new(full());
        let draw = FakeDraw {
            contrast: Box::new(|_| Some("hard to see".into())),
            ..FakeDraw::default()
        };
        let o = &run(&h, &draw, &spec_of(vec![texture(0)])).await[0].outcome;
        assert_eq!(o.status, EntryStatus::Unresolved);
        assert_eq!(o.reason.as_deref(), Some("hard to see"));
    }

    #[tokio::test]
    async fn tells_the_judge_about_the_sprites_stood_on_the_tile() {
        let h = judging(FakeTurns::new(true).call(verdict(true, "")));
        let draw = FakeDraw::default();
        run_with(&h, &draw, &spec_of(vec![texture(0)]), true, HashMap::new()).await;
        let prompt = &h.turns.seen()[0].prompt;
        assert!(prompt.contains(&format!("{CODE_TEXTURE_HINT} {SPRITES_HINT}")));
    }

    #[tokio::test]
    async fn builds_no_preview_when_nothing_will_judge_it() {
        let (h, draw) = (Harness::new(full()), FakeDraw::default());
        run(&h, &draw, &spec_of(vec![texture(0)])).await;
        assert!(draw.previews.lock_or_recover().is_empty());
    }

    #[tokio::test]
    async fn judges_the_tile_against_what_the_recipe_draws_not_the_prompt() {
        // "graffiti-covered subway wall" drawn as plain tiles was rejected
        // for lacking graffiti no recipe can draw (run 111).
        let turns = FakeTurns::new(true)
            .call(verdict(true, ""))
            .call(verdict(true, ""));
        let h = judging(turns);
        let spec = spec_of(vec![
            AssetEntry {
                prompt: "graffiti-covered subway tile wall".into(),
                drawn: Some("white tile wall with a rusted pipe".into()),
                ..texture(0)
            },
            AssetEntry {
                prompt: "cracked asphalt".into(),
                ..texture(1)
            },
        ]);
        run(&h, &FakeDraw::default(), &spec).await;
        let subjects: Vec<bool> = h
            .turns
            .seen()
            .iter()
            .zip(["white tile wall with a rusted pipe", "cracked asphalt"])
            .map(|(t, s)| {
                t.prompt
                    .contains(&format!("The asset is supposed to be: {s}\n"))
            })
            .collect();
        assert_eq!(subjects, [true, true]);
    }

    #[tokio::test]
    async fn draws_the_same_seed_for_the_same_entry_run_after_run() {
        let street = || {
            spec_of(vec![AssetEntry {
                id: "street".into(),
                ..texture(0)
            }])
        };
        let (a, b) = (FakeDraw::default(), FakeDraw::default());
        run(&Harness::new(full()), &a, &street()).await;
        run(&Harness::new(full()), &b, &street()).await;
        assert_eq!(
            a.renders.lock_or_recover()[0].1,
            b.renders.lock_or_recover()[0].1
        );
    }

    #[test]
    fn the_hints_read_as_the_typescript_wrote_them() {
        // The hints word for word, as the judge is given them.
        assert_eq!(
            CODE_TEXTURE_HINT,
            "This tile was drawn by code from simple layers, not painted: judge only whether \
             it reads as the material, seen from directly above, not its detail. It is shown \
             laid 3×3, as a map lays it, so the nine copies are expected and are not \"a grid \
             of separate tiles\". Reject it if something that should be occasional — a painted \
             line, a stain, a crack, a patch — sits at the same spot in every copy, so the \
             copies read as a grid. A regular pattern the material has, like bricks or floor \
             tiles, is fine."
        );
        assert_eq!(
            SPRITES_HINT,
            "Three of the set's sprites stand on the diagonal to show how they read on this \
             ground; they are not part of the tile. Reject it as well if any of them is hard to \
             pick out against the ground."
        );
    }
}
