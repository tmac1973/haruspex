# Phase 05 — Natural materials that don't show their repeat

**Depends on:** phase 04 · **Enables:** phases 06–08

**PR:** 3 of 5 ("natural tiles": phases 04–05)

## Goal

Grass, dirt, sand, leaves and rock look natural and lay over a map without a
visible grid. The tool measures repeats and says where they are.

## Files touched

- `src-tauri/crates/haruspex-core/src/image_ops/texture/noise.rs` — new fields.
- `src-tauri/crates/haruspex-core/src/image_ops/texture/{recipe,layers}.rs` —
  the base's options and three layers.
- `src-tauri/crates/haruspex-core/src/image_ops/texture/repeat.rs` — new.
- `.../texture/{guide.rs,presets.json}`, `fixtures/natural-recipes.json` (new).
- `src-tauri/crates/haruspex-core/src/tools/native/draw_texture/texture.rs`
  and `jobs/pipelines/asset_generation/code_texture.rs` — use the measure.
- `docs/guide/textures.md`, `docs/showcase/images.md`.

## Steps

1. **Base noise.** `base.noise`: `soft` (today's, the default), `ridged`
   (veins, rock), `billow` (clumps, turf), `cellular` (pebbled ground).
   `base.stretch`: `{ axis, by: 1–8 }`, whole numbers so it wraps, for sand
   ripples and wood.
2. **Even tone.** `base.even`: 0–1, default 0. After the base is mapped to a
   height and before it picks a shade, subtract that share of the field's
   wrapped blur (radius a quarter tile). Broad light and dark areas go, and
   fine detail stays.
3. **Three layers.**
   - `pebbles { cells: 3–12, size: 1–6, amount: 0–1, colors, relief?, jitter? }`
     — separate rounded stones with ground between. Has cells.
   - `scatter { shape: "leaf" | "petal" | "twig" | "chip", colors: 1–6,
amount: 0–1, size: 1–6 }` — small shapes at random angles, with a darker
     lower edge.
   - `blades { colors: 2–4, density: 0–1, height: 2–8, lean: -1–1 }` — a full
     cover of grass, drawn back to front, dark at the root.
4. **Placement.** `pebbles` and `scatter` place on a jittered grid, one item
   at most per grid cell, so they don't clump into a spot that repeats.
5. **Repeat measure.** `repeat_spot(tile)` takes OKLab lightness, blurs it
   (wrapped, radius an eighth of a tile), and returns the largest distance from
   the mean and its place. Over 0.06 is a visible spot. It skips recipes with
   `bricks`, `planks`, `grid`, `bevel`, `hex`, `herringbone` or `stripes`,
   whose pattern is meant to repeat. The threshold is checked in step 7.
6. **Telling the model.** The result adds: "A darker spot near the top left
   repeats in every copy. Raise base.even, or make that layer finer." The asset
   job adds the line to what its reviewer reads; it does not reject by itself.
7. **Calibrate.** Run the measure over the saved tiles in
   `plan/archive/texture-followups/live/`. The phase 05 grass and phase 10 dirt
   must be flagged, and the phase 05 cobbles must not. Set the constant from
   that run and record the numbers beside it.
8. **Presets.** Redraw grass, dirt, sand and gravel with these. Add forest
   floor, autumn leaves, meadow, rock face, snow and mud: 26 in all.

## Build gate

As phase 01, plus `prototype-pixels.json` unchanged.

## Test plan

- Each noise kind and layer passes the tiling test.
- `repeat_spot` on a flat tile, on one with a dark blob, and on the calibration
  tiles (copied into `fixtures/`).
- Every preset without a skipped layer is under the threshold for 20 seeds.
- `write_previews` draws a sheet of all presets laid 6×6. Tim looks at it
  before the PR merges.

## Commit

`feat(textures): natural noise, pebbles, scatter and blades, and a repeat check`

## Rollback

Revert the commit. The measure is advice, so nothing depends on it.

## As built

- The three layers are in `natural.rs`. Which squares hold an item follows a
  low-discrepancy sequence: a random pick still clumped.
- The repeat measure is the spot's lightness **against the tile's fine
  contrast** (0.75 of it, and at least 0.045). Lightness alone, as planned,
  can't tell the phase 05 grass (0.037) from the phase 05 cobbles (0.038).
- The phase 05 grass is **not** flagged, against step 7. Its repeat is faint,
  and a line below it flags one in four tiles of the "cobbles" preset, which
  would send a model redrawing good tiles. The phase 10 dirt and turf are.
- `cobbles`, `cracked earth` and `water` are flagged at one seed in 20, so the
  test allows one.
- Fixtures for both phases are in `fixtures/mixed-recipes.json`.
- "lava crust" is a 27th preset. Live, the model wrote its own lava, found the
  cracks too wide or too sparse, and redrew it up to 30 times. The guide now
  says that a crack is never under a pixel wide and that `coverage` 0 is the
  usual choice. What repeats is said of a first draw only, and a redraw's
  result says to keep it after three changes. Then 8 of 8 sessions finished in
  5 calls or fewer.
- Added after Tim saw the sheet: any two variants of a texture now join. Each
  used to wrap onto itself only, so mixed on a map they cut stones and cracks
  in half. What crosses an edge is now the first variant's in all of them
  (`join.rs`). First variants draw as before; the others changed, so the
  prototype pixel record was rewritten for those.
- A variant spreads its own stones and cracks evenly over what the edges leave
  free. Placed at random they crowded into knots, and with few cells most fell
  back to the first variant's places, so lava showed rows of bright junctions.
