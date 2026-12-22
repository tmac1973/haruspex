# Phase 04 — Opacity, blend modes, masks and warp

**Depends on:** phase 03 · **Enables:** phases 05–08

**PR:** 3 of 5 ("natural tiles": phases 04–05)

## Goal

Every layer can be mixed with what is under it, limited to part of the tile,
and bent out of its straight lines.

## Files touched

- `src-tauri/crates/haruspex-core/src/image_ops/texture/recipe.rs` — the
  `LayerEntry` wrapper and its checks.
- `src-tauri/crates/haruspex-core/src/image_ops/texture/mix.rs` — new: blend
  modes, masks, warp.
- `src-tauri/crates/haruspex-core/src/image_ops/texture/layers.rs` — each layer
  reports its coverage and cells.
- `src-tauri/crates/haruspex-core/src/image_ops/texture/guide.rs`,
  `presets.json`, `fixtures/mixed-recipes.json` (new).
- `src/lib/ipc/gen/` — regenerated.

## Steps

1. **`LayerEntry`** holds today's `Layer` and a `LayerMix`. `Layer` uses
   `deny_unknown_fields`, which serde does not combine with `flatten`, so
   `LayerEntry` has its own `Deserialize`: take the mix keys out of the map,
   then parse the rest as `Layer`. JSON stays flat, and a wrong key is still
   refused by name. `TextureRecipe.layers` becomes `Vec<LayerEntry>`.
2. **Mix fields**, all optional:
   - `opacity`: 0–1, default 1;
   - `blend`: `normal`, `multiply`, `screen`, `overlay`, `add`; default
     `normal`;
   - `warp`: 0–1, default 0;
   - `mask`: see step 5.
3. **Drawing.** With no mix field, a layer draws exactly as now, onto the
   image. With any, it draws onto a copy. The result is
   `lerp(under, blend(under, drawn), opacity × mask)`, on the pixels the layer
   covers.
4. **Coverage.** `layer()` returns a `Drawn`: covered pixels, and the cell id
   per pixel for the cell layers (`NONE` for mortar). It is kept for later
   layers' masks.
5. **Masks**, one per layer:
   - `{ "in": "gaps", "of": 0 }` — the mortar or seams of an earlier layer;
   - `{ "in": "cells", "of": 0, "share": 0.4 }` — its bricks or stones,
     optionally a random share of them;
   - `{ "in": "edges", "of": 0, "width": 2 }` — a band inside each cell;
   - `{ "in": "noise", "cells": 4, "above": 0.6, "soft": 0.1 }` — patches.
     `invert: true` works with each. `of` must be an earlier layer that has
     cells, or the recipe is refused by name.
6. **Warp** moves each pixel's sample by a periodic noise field of up to
   `4 × warp` design pixels, wrapping, with nearest sampling. It moves the
   layer's colour, coverage and cell ids together, so a mask still fits.
7. **Random numbers** for masks and warp come from
   `Rng::new(variant_seed(seed, 1000 + layer index))`, never the main stream.
8. **The guide** gains one short section, "Mixing", and one example: moss in
   the gaps of cobbles. The "mossy cobbles" preset uses it.

## Build gate

As phase 01, plus `prototype-pixels.json` unchanged.

## Test plan

- Each layer × each mix field passes the tiling test at 16, 32 and 64 px.
- `opacity: 1, blend: "normal"` given explicitly equals leaving both out.
- A `gaps` mask paints no pixel inside a cell; `share` picks whole cells.
- Unknown keys, `of` a later layer, and `of` a layer without cells are refused
  with the field's name.
- Transition sets: the plain tiles still equal the materials' own.

## Commit

`feat(textures): mix layers with opacity, blend modes, masks and warp`

## Rollback

Revert the commit. A recipe saved with mix fields is then refused by name, and
can be drawn again without them.

## As built

- The mix types, their checks and the drawing are all in `mix.rs`; `layers.rs`
  only returns each layer's cells.
- `cracks` can be named by a `gaps` or an `edges` mask, and `grid` by all of
  them. `of` a layer drawn with no gap is refused too.
- Coverage is the alpha of the layer's copy. A crack's lit lip isn't covered,
  so it is mixed in as `normal` whatever the blend.
- The "mossy cobbles" preset keeps its moss in one layer, so "darker moss" is
  one change.
