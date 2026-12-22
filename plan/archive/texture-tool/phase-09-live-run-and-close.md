# Phase 09 — Live run and close

**Depends on:** phases 01–08 · **Enables:** nothing

**PR:** 5 of 5 ("3D materials": phases 07–09)

## Goal

Prove the tool with a real model, fix what that shows, and close the plan.

## Files touched

- `plan/texture-tool/live/` — cases, results, pictures and transcripts.
- Whatever the run finds wrong in the guide, presets or messages.
- `plan/texture-tool/` → `plan/archive/texture-tool/` at the end.

## Steps

1. Write `live/cases.json` for `scripts/drive.mjs`, each case in a fresh folder:
   1. "a 32 px grass tile with 4 variants, and a dirt path to match"
   2. "the edge tiles between them"
   3. "a cobble floor with moss only in the gaps", then "make the moss darker"
   4. "woven wicker" (should reach the expression layer or a preset)
   5. "a low-poly tree with a real bark material" (3D helper on)
   6. "a rusty metal crate" (3D helper on)
   7. the same as case 1 with **Textures** unticked: no `draw_texture` call
2. Snapshot the settings just before the run and restore them after.
3. Run on the current job model, over the Remote control API.
4. Run one Asset generation job (top-down farm) and one 3D models job with
   **Allow textures** on.
5. For each case record: calls to a kept result, refusals, guide requests and
   time. Lay the ground tiles 6×6.
6. Fix the guide, presets or messages where the model went wrong, and rerun
   that case.
7. Tim looks at the pictures and approves them.
8. File leftovers in one GitHub issue, then move the plan to the archive.

Never delete what the run generates: Tim collects the models and assets.

## Build gate

As phase 01, on the final commit.

## Test plan

The cases above, with these bars: every case ends in a kept texture within 5
draw calls; no case ends on a refusal; case 7 makes no texture; both `check_3d`
models pass.

## Commit

`docs(plan): texture tool live run, and close the plan`

## Rollback

Nothing ships in this phase but text and fixes, each its own commit.
