# Live run, 2026-12-22

Qwen4-35B-A3B on a throwaway `haruspex-server`, over the Remote control API, so
no saved settings were touched. The prompts are in `cases.py`, an extract of
the driving script. Everything the run made is in `~/scratch/texture-live/`:
`ws` is the first run, `ws2` a rerun with the model's calls logged, `ws3` the
rerun after the fixes. The pictures are `tiles.png` and `models.jpg`.

The counts are of every `draw_texture` call up to the kept file, refusals
included and calls for the guide not. The bar is 5.

| Case                              | First run                       | After the fixes      |
| --------------------------------- | ------------------------------- | -------------------- |
| Grass with 4 variants, and dirt   | 2 each, 1 refused each          | 1 each               |
| Edge tiles                        | 2, 1 refused                    | 1                    |
| Cobbles, moss only in the gaps    | 5, 1 refused                    | 2, 1 refused         |
| "Make the moss darker"            | 2, 1 refused                    | 2, 1 refused         |
| Woven wicker                      | 2, 1 refused                    | not rerun            |
| Tree with real bark, 3D helper on | 1; `check_3d` passed            | not rerun            |
| Rusty metal crate, 3D helper on   | 2, 1 refused; `check_3d` passed | 1; `check_3d` passed |
| Textures unticked                 | no `draw_texture`, no file      | not rerun            |
| 3D models job, Allow textures     | both models done                | not rerun            |
| Asset generation job              | 4 of 4, 1 edge set              | 4 of 4, 1 edge set   |

## What it showed, and the fixes

- **The model put the material in the file name and left `from` out**
  (`tiles/grass.png`). That was refused in four cases. A new file named after a
  preset is now drawn from it.
- **`recipe_b` without `kind: "transition"` was ignored.** In the logged rerun
  the model asked for edge tiles and got a plain tile, reported as a success. A
  second material now makes it a set, and is refused with `kind: "texture"`.
- **The job's dirt had one dark patch in every tile.** Its spec asked for a
  "slightly darker scuffed centre", and the repeat check stayed quiet because
  the recipe used `tri_x(1)`, which it took for a pattern. One wave across is no
  longer one, and the spec writer is told to describe a texture as the same all
  over.

## Still weak

- The 3D models job may leave a material out: its stump has plain sides, though
  the request asked for real bark. Its spec said "flat colours".
- The model still guesses at layer names and numbers when it changes a recipe.
  The refusal puts it right.
