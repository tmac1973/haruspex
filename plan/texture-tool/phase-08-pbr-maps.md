# Phase 08 — Normal, roughness, metalness, AO, height and emissive maps

**Depends on:** phase 07 · **Enables:** phase 09

**PR:** 5 of 5 ("3D materials": phases 07–09)

## Goal

One call writes a colour texture and the maps a 3D material needs, all from
one recipe, so they line up.

## Files touched

- `src-tauri/crates/haruspex-core/src/image_ops/texture/maps.rs` — new.
- `.../texture/lit_preview.rs` — new.
- `.../texture/{recipe,surface,smooth}.rs` — the material fields.
- `src-tauri/crates/haruspex-core/src/tools/native/draw_texture/` — `maps`.
- `src-tauri/crates/haruspex-core/src/code_writes/turn_writes.rs` — map files.
- `src-tauri/crates/haruspex-core/src/jobs/pipelines/model_generation/prompts.rs`
  — `colour_rule` says how to use the maps.
- `.../texture/{guide.rs,presets.json}`.
- `docs/guide/{textures,3d-models,3d-helper,helpers}.md`,
  `docs/showcase/{images,jobs}.md`.

## Steps

1. **Argument.** `maps`: a list of `normal`, `roughness`, `metalness`, `ao`,
   `height`, `emissive`. Smooth style only; asking with `pixel` is refused.
   With maps, `variants` is at most 2.
2. **Files.** `bark.png` is the colour. The rest are `bark_normal.png`,
   `bark_roughness.png` and so on; the second variant's is
   `bark_1_normal.png`. `writes_of` lists them all, and every path is checked
   before drawing.
3. **Recipe fields.** On `base` and on any layer: `roughness` 0–1 (base default
   0.8), `metalness` 0–1 (base default 0), and on layers `glow` 0–1 (default
   0). A layer without one leaves what is under it. They mix by the layer's
   coverage, opacity and mask. A `gap` object on cell layers (`roughness`,
   `metalness`, `glow`) sets the mortar's own.
4. **Making them.**
   - Height: the surface's height, as a 16-bit grey PNG.
   - Normal: wrapped Sobel of the height before it is rounded, +Y up. Strength
     is the recipe's `depth`, 0–1, default 0.5.
   - AO: the height against its wrapped blur at three radii, darkest in gaps.
     It is not multiplied into the colour.
   - Roughness, metalness: 8-bit grey.
   - Emissive: the layer's colour × `glow`, RGB. With no `glow` in the recipe
     the call is refused, and says which field to set.
5. **Lit preview.** The model sees one picture: the material laid 3×3 on a
   plane, lit from the top left with a highlight, and a strip of the maps
   below. A simple GGX shader in Rust, about 80 lines.
6. **The result** ends with how to load them:
   `const n = kit.texture('textures/bark_normal.png'); n.colorSpace =
   THREE.NoColorSpace;` for every map but the colour and emissive ones, with
   `RepeatWrapping`. AO needs no second UV set in the Three.js version the
   checker ships.
7. **3D models job.** With **Allow textures** on, `colour_rule` says to use
   `style: "smooth"`, 512 px, and the `normal` and `roughness` maps where the
   surface isn't flat, with the loading lines above.
8. **`check_3d`'s limits.** 16 images and 4 MB each. A 1024 px RGB PNG is at
   most about 3 MB. The result says so when a set has more than 5 files.
9. **Guide pages.** The new text goes in `textures.md`. The other three pages
   are at their size cap: each gets one sentence that names the `textures` page,
   and loses a sentence that page now covers.
10. **Presets** for materials: bark, rusty metal, brushed metal, leather, woven
   cloth, concrete, marble, lava. 34 in all. The description lists them under
   "For 3D", and the schema test's limit still holds.

## Build gate

As phase 01, plus the 3,500-character schema test.

## Test plan

- Every map tiles.
- A flat recipe's normal map is (128, 128, 255) everywhere. A single raised
  cell's left side leans left, and its top side leans up.
- Rust metal: rust patches are rough and not metal, the rest is the reverse.
- The colour file is the same whichever of the other five maps are asked for,
  given `normal` is.
- A `check_3d` fixture module with all the maps passes and has no colour-space
  warning; the GLB holds them.
- All six maps at 1024 px in under 5 s in a release build.

## Commit

`feat(textures): PBR maps for 3D materials`

## Rollback

Revert the commit. Files already written are plain PNGs.
