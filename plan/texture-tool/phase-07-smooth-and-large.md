# Phase 07 — Smooth textures up to 1024 px

**Depends on:** phases 04–06 · **Enables:** phase 08

**PR:** 5 of 5 ("3D materials": phases 07–09)

## Goal

`style: "smooth"` draws the same recipe with no dither, soft edges and shading
from height, up to 1024 px. `style: "pixel"` stays the default and the same.

## Files touched

- `src-tauri/crates/haruspex-core/src/image_ops/texture/smooth.rs` — new: the
  smooth renderer.
- `.../texture/surface.rs` — new: what a layer hands the smooth renderer.
- `.../texture/{mod,noise,layers}.rs` — `Style`, size checks, faster cells.
- `.../texture/ops` callers: `image_ops/ops.rs`,
  `jobs/pipelines/asset_generation/draw.rs` — pass `Style::Pixel`.
- `src-tauri/crates/haruspex-core/src/tools/native/draw_texture/` — `style`,
  sizes, preview.
- `docs/guide/textures.md`.

## Steps

1. **Arguments.** `style: "pixel" | "smooth"`, default `pixel`. Sizes: pixel 8
   to 256 in steps of 4, as now; smooth 128, 256, 512 or 1024, default 512. The
   style is saved in the PNG's chunk, and `from` a file keeps it.
2. **Surface.** For the smooth style each layer fills a `Surface` in place of
   painting pixels: colour (linear RGB), coverage 0–1, height 0–1 and cell ids.
   Coverage comes from the distance to the edge the layer already computes, so
   edges are soft over about 1.5 px.
3. **Height** per layer: cell layers rise from the gap to a rounded top;
   `cracks` cut in; `blotches`, `pebbles`, `blades` and `scatter` rise;
   `tufts` rise like `blades`; `bevel` rises to a flat plate with sloped
   edges; `waves` follow the wave; the flat ones (`speckle`, `stripes`, `expr`)
   stay at the base, and `grid` slightly below it. `expr` takes an optional
   `height` formula. `wall_face` darkens the colour and changes no height. The base's noise is a small height.
   `relief` scales a layer's height, 0.5 when absent.
4. **Colour.** The base mixes between ramp shades in linear light. With no
   maps asked for, the shading is baked in from the height, lit from the top
   left. With a normal map (phase 08) it isn't, or the light would count twice.
5. **Random numbers.** Each layer has its own stream in the smooth style,
   `variant_seed(seed, 2000 + layer index)`. `speckle` and `tufts` place by
   design unit, not by pixel. So a recipe looks the same at every size, and an
   edit to one layer leaves the others in place.
6. **Detail.** The design tile stays 32 units, so a recipe looks the same at
   any size. The base's fractal noise adds octaves until its cells are 4 px,
   so 1024 px isn't blurry.
7. **Speed.** For the smooth style, the cellular fields search only the 5×5
   grid cells round a pixel: points sit anywhere in their cell, so the second
   nearest can lie outside 3×3. With 5 cells or fewer they search all points,
   as a wrapped 5×5 would meet the same point twice. `hex` does the same. The pixel style keeps the full search, which guards its pixels.
   Rows are drawn in parallel with `std::thread::scope`; random numbers are all
   drawn before that, so the result doesn't depend on the thread count.
   Drawing runs in `spawn_blocking`.
8. **Preview.** The 3×3 sheet is scaled down to 768 px for smooth textures.
9. **Transitions** refuse `style: "smooth"`.

## Build gate

As phase 01, plus `prototype-pixels.json` unchanged.

## Test plan

- Every layer in the smooth style passes the tiling test at 128 and 256 px.
- The 5×5 search equals the full search for both distances and the cell id, for
  1 to 16 cells and 50 seeds each.
- One thread and eight threads draw the same bytes.
- Downscaled 1024 px and 256 px of one recipe have the same mean colour within
  2 levels.
- An ignored timing test prints the time for each preset at 1024 px.

## Commit

`feat(textures): a smooth style, up to 1024 px`

## Rollback

Revert the commit. The pixel style doesn't share the new code paths.
