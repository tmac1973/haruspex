# Texture tool — Project Overview

Builds on `plan/archive/texture-followups/` and
`plan/misc_futures/phase-17-code-drawn-textures.md`.

## Problem

Haruspex draws tiling textures by code from a JSON recipe. In the Code tab
and the Shell this is one kind inside `make_asset`, which also makes sprites
and icons. It cannot be turned off, and the whole recipe guide sits in the
tool's schema in every writable Code session, games or not. The same
renderer is a second tool, `draw_texture`, in the 3D models job only.

The drawing has limits too. Bricks, planks and herringbone look good, but
grass and dirt show an obvious repeat. Layers can only paint over each other,
so moss can't sit only in the gaps between stones. Tiles stop at 256 px, are
always pixel art, and are colour only, so a 3D surface looks flat under light.

## Goals

- Two switches in a Code session's Extras menu, and in Settings → Code →
  Helpers: **Textures** and **Sprites and icons**. Both default to on.
- One texture tool, `draw_texture`, run in Rust, for Code, the Shell with
  Full access and the 3D models job. It also draws transition sets.
- A short tool description: named presets, the full guide on request, and
  small edits to a texture already drawn.
- Better natural 2D tiles: opacity, blend modes, masks, warp, more kinds of
  noise, new layers, and a measured warning when a spot repeats.
- An expression layer: a short formula over inputs that always tile.
- Smooth textures up to 1024 px, with normal, roughness, metalness, ambient
  occlusion, height and emissive maps, usable by `check_3d` models.
- The asset job's recipes gain the same layers and mixing.

## Non-goals

- Model-written drawing code in a sandbox (Python or JavaScript).
- Textures by the image model. `make_asset`'s `seamless` picture stays as is.
- Transition sets above 256 px, in the smooth style, or with maps.
- 47-tile sets, isometric tiles, animated tiles.
- Textures from subtasks or the 3D delegate. The delegate still uses PNGs
  already in the project.
- Engine-specific material files (Godot `.tres`, Unity materials).
- A visual recipe editor.
- Changes to the `3d_model_checker_core` package: version 0.1.3 already loads
  16 images of up to 4 MB, and warns about a data map left in sRGB.

## Users & primary flow

Someone using the Code tab on a game or a 3D project.

1. They ask for "a mossy cobble floor in tiles/".
2. The model calls `draw_texture` with `from: "mossy cobbles"` and a path. If
   no preset fits, it calls with `guide: true` first, then writes a recipe.
3. It gets the tile laid 3×3, and a warning if one spot stands out in every
   copy. It redraws with a small change: `from: "tiles/cobble.png"` and
   `changes`.
4. For a 3D model it asks for `style: "smooth"`, `size: 1024` and `maps`, and
   gets a lit preview. It loads the files with `kit.texture`.
5. In a project that needs no art, the user opens **Extras** and unticks
   **Textures** and **Sprites and icons**. The next turn has neither tool.

## Constraints

- Every texture tiles, whatever the recipe says. Each new feature passes
  `every_layer_tiles_at_every_size`.
- A recipe written before this work draws the same pixels after it
  (`fixtures/prototype-pixels.json`). New features take their random numbers
  from their own streams, and absent fields mean today's behaviour.
- Saved asset-job specs hold recipes, so the recipe JSON only grows.
- Refusals name the field and its range: models act on them.
- Image bytes do not cross IPC: a 1024 px set as JSON number arrays is tens of
  megabytes.
- Changing a `#[ts(export)]` type or a command means running
  `./scripts/export-ipc-types.sh`.
- Each PR updates its guide pages (each under 6000 bytes; `helpers.md` is at
  5970 already) and `docs/showcase/` where a user can do something new.
- Work happens in this worktree, never in the main checkout.

## Success criteria

- With **Textures** unticked, the next Code turn's tool list has no
  `draw_texture` and its prompt has no line for it. The same holds for
  **Sprites and icons** and `make_asset`. A session that chose its helpers
  before this update still has both tools.
- `make_asset` is not offered when no image model is set up.
- `draw_texture`'s schema is under 3,500 characters, checked by a test.
- Every preset draws, tiles and passes the repeat check, in a test.
- `prototype-pixels.json` is unchanged at the end.
- A 1024 px smooth texture with all six maps draws in under 5 s in a release
  build on Tim's desktop.
- A `check_3d` model using all the maps passes with no colour-space warning.
- A live run on Tim's current job model draws grass, dirt, a mossy floor, a
  bark material and rusty metal. Tim approves the pictures.

## Decisions

- **Which improvement matters most** → all of them: better 2D tiles,
  materials for 3D, more freedom for the model, easier for the model to use.
- **What the Extras switch turns off** → two switches: Textures, and Sprites
  and icons, with the tools split.
- **How much freedom** → both: a richer JSON recipe, plus an expression layer
  limited to inputs that tile.
- **3D maps** → the full PBR set: colour, normal, roughness, metalness,
  ambient occlusion, height, emissive.
- **Defaults** → both switches on.
- **How the model learns the format** → presets, with the guide on request.
- **Delivery** → a plan, then one PR per part, with the switches first.

Settled from the code while writing the plan:

- **One implementation** → the Rust `draw_texture`. The window's copy and
  `make_asset`'s texture and transition kinds go. This also makes textures
  work in a browser and on `haruspex-server`.
- **Sessions with their own helper list** → a new helper that the list does
  not mention follows Settings. An untick is stored as `-textures`. This needs
  no database migration, so an older build still opens the file.
- **Where a recipe is kept** → in the PNG, as a text chunk. It adds no files
  to the project.
- **Normal maps** → OpenGL direction (+Y up), as glTF, Godot and Blender use.
