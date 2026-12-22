# Phase 06 — The expression layer

**Depends on:** phases 04–05 · **Enables:** nothing required later

**PR:** 4 of 5

## Goal

A layer drawn from a short formula the model writes, for patterns no layer
covers. It always tiles, because it can only read inputs that wrap.

## Files touched

- `src-tauri/crates/haruspex-core/src/image_ops/texture/expr.rs` — new: parser
  and evaluator.
- `.../texture/{recipe,layers,mix}.rs` — the `expr` layer and mask.
- `.../texture/guide.rs`, `fixtures/expr-recipes.json` (new),
  `docs/guide/textures.md`.

## Steps

1. **Layer.** `{ "type": "expr", "value": "…", "ramp": [2–8 colours],
"cover": "…"? }`. `value` (clamped to 0–1) picks from `ramp`. `cover`, if
   given, is how much of the layer shows, 0–1. All mix fields work.
2. **Mask.** `{ "in": "expr", "value": "…" }`.
3. **Language.** Numbers, `+ - * /`, unary minus, brackets, comparisons (giving
   0 or 1), and function calls. No variables, loops or assignment.
4. **Inputs**, each periodic. `n` is a whole number from 1 to 16, written as a
   literal, or the formula is refused:
   - `wave_x(n)`, `wave_y(n)`: a sine, 0–1, `n` times across the tile;
   - `wave(a, b)`: a diagonal wave, `a` across and `b` down, each a whole
     number from -16 to 16;
   - `saw_x(n)`, `saw_y(n)`: 0 to 1, `n` times, `n` from 2: with 1 its only
     jump would be a line on the tile's edge;
   - `tri_x(n)`, `tri_y(n)`: up and down, `n` times, with no jump;
   - `noise(n)`, `ridged(n)`: noise fields;
   - `cell(n)`: a random value per irregular cell; `cell_edge(n)`: 0 at its
     border, `n` from 2 for both;
   - `under()`: the lightness of what is drawn so far.
     A second literal argument on the noise and cell inputs picks another field:
     `noise(4, 2)`.
5. **Functions:** `min max abs floor fract sqrt pow sin clamp mix step
smoothstep`. Raw `x` and `y` don't exist, and asking for them is refused
   with "use saw_x or wave_x, which tile".
6. **Limits.** 400 characters, 80 nodes, nesting 16, 8 different fields per
   formula. A result that isn't finite counts as 0. Fields are computed once
   per formula.
7. **Our own parser**, about 250 lines with no new dependency: the periodic
   inputs and the refusals are the point, and a general crate has neither.
8. **Errors** give the position and what was expected.
9. **Guide.** One section of at most 15 lines with two examples (a woven cloth
   and scales), introduced with "Only when no layer fits."

## Build gate

As phase 01.

## Test plan

- Each input and both examples pass the tiling test at 16, 32 and 64 px. The
  saws, `cell` and both examples are held to its "patterned" bar, as bricks are.
- The parser: precedence, every refusal, the limits, deep nesting, and random
  strings (never panics).
- Division by zero and `sqrt(-1)` draw a tile.
- The same seed draws the same pixels.
- By hand: ask for "woven wicker" and "dragon scales" on the job model.

## Commit

`feat(textures): an expression layer over inputs that always tile`

## Rollback

Revert the commit. Recipes with an `expr` layer are then refused by name.

## As built

- Variants of a formula join, as every layer's do since phase 05: its noise and
  cells are the first variant's along the edges.
- A field's seed comes from its kind, size and number, so `noise(4)` is one
  field throughout a layer, and an edit to a formula moves nothing else.
- A comparison can't be chained (`0 < a < 1`), and `=` is refused with the
  comparisons there are. A bare number is read as a formula, since the model
  wrote `"value": 1`.
- The tiling test holds waves and triangles to the "patterned" bar too: a sine is
  steepest exactly at the tile's edge.
- The check for spots that repeat skips a formula with a wave, saw or triangle.
- `ramp` takes one colour too, for a formula that only says where to paint.
- Live on Qwen4-35B, the first guide text failed in two ways. Nothing said
  formulas exist without opening the guide, so scales came out as hex paving;
  the tool's description now does. And the model read `value` as where to paint,
  so "veins of crystal" covered the whole tile and it redrew until the time ran
  out; the guide now says what `cover` is for and has a full veins recipe. Then
  8 of 8 sessions (scales, wicker, denim, marble, crystal veins) finished in
  12 seconds or less. Tartan is still poor: stripes or a chequerboard.
