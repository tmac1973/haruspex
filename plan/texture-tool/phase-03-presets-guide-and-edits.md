# Phase 03 — Presets, the guide on request, and edits

**Depends on:** phases 01–02 · **Enables:** phases 04–08 (each adds to the
guide and the presets)

**PR:** 2 of 5

## Goal

The model starts from a named material or from a texture it already drew, and
changes only what it needs. The full guide leaves the schema.

## Files touched

- `src-tauri/crates/haruspex-core/src/image_ops/texture/presets.rs` and
  `presets.json` — new.
- `src-tauri/crates/haruspex-core/src/image_ops/texture/edit.rs` — new:
  `changes` applied to a recipe.
- `src-tauri/crates/haruspex-core/src/image_ops/png.rs` — write and read one
  text chunk.
- `src-tauri/crates/haruspex-core/src/image_ops/texture/guide.rs` — sections.
- `src-tauri/crates/haruspex-core/src/tools/native/draw_texture/` — the new
  arguments.
- `src-tauri/crates/haruspex-core/src/jobs/pipelines/asset_generation/draw.rs` —
  writes the chunk.
- `src-tauri/crates/haruspex-core/src/jobs/pipelines/model_generation/prompts.rs`
  — mentions presets.
- `src-tauri/resources/skills/game-assets/SKILL.md`, `docs/guide/textures.md`,
  `docs/showcase/images.md`.

## Steps

1. **Presets.** `presets.json` maps a name to a recipe. 20 names that today's
   layers draw well: oak planks, dark planks, cobbles, mossy cobbles,
   flagstones, red brick, grey brick, subway tiles, floor tiles, hex paving,
   herringbone brick, parquet, asphalt, cracked earth, gravel, sand, dirt,
   grass, water, metal plates. Phases 05 and 08 add more and improve the
   natural ones.
2. **Arguments.** `recipe` becomes optional. Add:
   - `from`: a preset name, or the path of a PNG this tool drew;
   - `changes`: up to 20 of `{ "at": "layers.0.colors", "value": … }`;
   - `guide: true`: returns the guide, and draws nothing. `prompt` and `path`
     are not required with it.
   Exactly one of `recipe` and `from` is needed to draw. The required list in
   the schema becomes empty, and the tool checks and names what is missing.
3. **`changes`.** `at` is a dotted path from the recipe's root. A number
   indexes a list, and `layers.+` appends. `value: null` removes the item. A
   path that isn't there is refused with the keys that are. Changes apply in
   order, then the result is validated as any recipe.
4. **The recipe in the file.** `draw_texture` writes a PNG `iTXt` chunk
   `haruspex-texture`: JSON with `version: 1`, `recipe`, `size`, `seed`, `variant`
   and `palette` (the colours `palette_from` gave, or none).
   Only this tool and the asset job's texture stage write it. `encode_rgba` and
   its "no metadata" rule stay for every other picture. The chunk holds nothing
   that varies between runs, so the same call gives the same bytes. Use the
   `png` crate, which `image` already pulls in.
5. **`from` a file** reads that chunk, and keeps the file's `size`, `seed` and
   `palette`, unless the call gives its own `size` or `palette_from`. From a
   variant (`grass_1.png`) the call starts from the same recipe and base seed,
   so the first tile written is the base, not that variant. A PNG without one is refused: "… was not
   drawn by draw_texture; pass a recipe." `recipe_b` and `cap` also accept a
   preset name or a path as a string; `seed_from` then defaults to that path.
   `seed_from` reads the seed from the file's chunk, and works it out from the
   path only when there is no chunk (textures from before this phase).
6. **The guide** is returned whole. The asset job's recipe stage still has it
   in its prompt.
7. **The description** has the preset names, one line on `guide`, and one on
   `changes`. A test holds the whole schema under 3,500 characters.
8. **A refused recipe** always ends with "Call with guide: true for the
   format."

## Build gate

As phase 01.

## Test plan

- Every preset validates, tiles at 16, 32 and 64 px, and is in the description.
- `edit.rs`: replace, append, remove, a bad path, and an edit whose result is
  out of range.
- A draw, then `from` its path with one colour changed: only pixels of that
  colour differ, and the seed is the same. (All layers share one random stream,
  so a change to a layer's cells may move the layers after it. That is today's
  behaviour, and saved pixels depend on it.)
- A texture drawn `from` another file, then used in a transition: the set's
  plain tile equals it.
- The chunk survives a read and write; two equal draws give equal bytes.
- By hand on the job model: "a mossy cobble floor", then "make the moss
  darker". The second call should use `from` and `changes`.

## As built

- `prompt` is gone: nothing read it, and the model took it for what is drawn.
  `path` is the one required argument.
- A result whose recipe the model didn't write includes that recipe, so it
  can name what to change. A refused change shows the recipe it was made to.
- `changes` is for a texture. A transition refuses it: the set's plain tiles
  would no longer match the texture.
- Each material in a set keeps its own file's colours, unless the call gives
  `palette_from`.
- A PNG without a recipe is told "has no recipe in it", since textures from
  before this phase have none either.

## Commit

`feat(textures): presets, small edits, and the recipe guide on request`

## Rollback

Revert the commit. PNGs with the chunk open everywhere as normal.
