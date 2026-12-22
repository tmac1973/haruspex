# Phase 01 — One texture tool, in Rust

**Depends on:** nothing · **Enables:** every later phase

**PR:** 1 of 5 ("switches": phases 01–02)

## Goal

`draw_texture` in `haruspex-core` becomes the only texture tool, offered in
Code, in the Shell with Full access, and in jobs that name it. It gains what
only `make_asset` has today: transition sets, `palette_from` and `sprites`.
`make_asset` keeps sprites, icons and pictures.

## Files touched

- `src-tauri/crates/haruspex-core/src/tools/native/draw_texture.rs` → becomes
  the folder `draw_texture/`: `mod.rs` (schema, dispatch), `texture.rs`,
  `transition.rs`, `ground_note.rs`, `io.rs`.
- `src-tauri/crates/haruspex-core/src/tools/registry.rs` — the new family.
- `src-tauri/crates/haruspex-core/src/code_writes/turn_writes.rs` —
  `writes_of` knows `draw_texture`; a changed binary file counts as changed.
- `src-tauri/crates/haruspex-core/src/code/{turn,subtasks}.rs` — denied when
  read-only and in subtasks; the prompt line.
- `src-tauri/crates/haruspex-core/src/shell/turn.rs` — offered with Full
  access, outside a nested session.
- `src-tauri/crates/haruspex-core/src/agent/nudges.rs` — list `draw_texture`
  beside `make_asset`.
- `src/lib/agent/tools/make-asset.ts` — drops both kinds and their arguments.
- `src/lib/agent/tools/draw-texture.ts`, `_assetTransition.ts`,
  `_assetGround.ts` and their tests — deleted.
- `src/lib/assets/texture.ts`, `src-tauri/src/image_gen/commands.rs`,
  `src-tauri/src/lib.rs` — drop the wrappers and commands nothing calls now.
- `src/lib/agent/jobs/types/asset-generation/prompts.ts` — `recipeGuide` and
  its test go; the Rust guide is the only copy.
- `src/lib/agent/tools/registry/{policy,execute}.ts`,
  `src/lib/delegates/hostedTools.ts` — texture cases and comments.
- `scripts/check-ipc.mjs` — lower `RAW_INVOKE_LIMIT` to the new count.
- `src-tauri/resources/skills/game-assets/SKILL.md` — textures and
  transitions through `draw_texture`. `haruspex-tools` stays `make_asset`: only
  the window's tools load a skill that way, and `draw_texture` is core's. The
  skill's description names tiling textures, so the model can load it itself.
- `docs/guide/textures.md` — which tool does what. `images.md` is at its size
  cap: only reword it where it is now wrong.

## Steps

1. **Family.** Replace `JOB_TOOL_FAMILY` with `TEXTURE_TOOL_FAMILY =
   "textures"` (`draw_texture` is its only member). `profile_allows_family`:
   Code, Shell and Job yes; Chat and Guest no. In `is_directly_offered` and
   the run check near line 504, a Job turn gets it only when its allowlist
   names it, as `CODE_HELPER_FAMILY` already works.
2. **Arguments.** Add `kind: "texture" | "transition"` (default `texture`),
   `palette_from`, `sprites` (at most 8), and for a transition `view`,
   `recipe_b`, `cap`, `edge`, `seed_from`, `seed_from_b`, with the wording
   `make-asset.ts` has now.
3. **Port** `parseTransition`, `makeTransition`, `transitionMap`,
   `groundNote`, `greyOf` and `spritesArg` to Rust. Reuse the asset job's
   transition map and ground code in `jobs/pipelines/asset_generation/` by
   moving what both need to `image_ops::texture`. The strings and the JSON map
   stay byte for byte the same.
4. **Reading and writing.** Reads and writes go through `resolve_path`, as
   today, which handles the session's boundary and WSL folders. Check every
   output before drawing anything.
5. **Path check.** `path` must end in `.png`.
6. **Seed.** `seed_of(shell_path(path))`, as both tools do today, so textures
   drawn before this change come out the same. In a WSL session core's folder
   is the distro's share, where the window seeded from the Linux path. So take
   the seed from the Linux root (`wsl_path::parse_wsl_unc`) there. `seed_from`
   uses the same function.
7. **Writes.** `writes_of("draw_texture", args)` returns every file: the
   variants, or the sheet and its JSON. The folder lease and Rewind then work.
   The notice to other sessions does not: `after_write` compares text, and a
   PNG reads as `None` before and after. Make `before_write` also keep each
   file's hash when it isn't text, and compare that. A binary file then joins
   `changed`, with no diff text.
8. **Read-only and subtasks.** Add `draw_texture` to the read-only denied list
   in `code/turn.rs` and to both denied lists in `code/subtasks.rs`.
9. **Prompt line** in the Code system prompt, added by core when the tool is
   offered (as `delegate_3d`'s is): "- draw_texture — draw a tiling texture
   (ground, wall, floor) or the edge tiles between two, by code."
10. **`make_asset`.** Offered only when `imageEntries().length > 0`, in Code
    and Shell alike, and only in interactive turns, as now. Called with `kind:
    "texture"` or `"transition"` (an older conversation may do this), it
    answers: "Textures are drawn with draw_texture." With no image model it is
    not offered, and such a call gets core's usual "not permitted" refusal.
    Remove its exemption in `generationRefusal`.
11. **Lean mode** changes nothing: it applies to Chat only, and the tool keeps
    `deferred_on_lean: false`.

## Build gate

- `cargo test`, `cargo clippy`, `cargo fmt -- --check` in `src-tauri/`
- `npm run check`, `npm run lint`, `npm run format:check`, `npm run test`
- `./scripts/export-ipc-types.sh` leaves no diff
- `node scripts/check-ipc.mjs`, `node scripts/check-rust-cycles.mjs`

## Test plan

- The cases in `make-asset.test.ts` and `make-asset.transition.test.ts` for
  textures move to Rust with the same expected text.
- Registry: Code gets the tool; Shell only with Full access; a read-only
  session, a subtask, Chat and an unnamed Job turn do not.
- `writes_of` names all variants, and the sheet with its JSON. A redrawn PNG is
  reported to the other sessions in the folder; an unchanged one is not.
- A WSL share path and its Linux path give the same seed.
- A fixture recipe drawn at a fixed path matches the bytes from `main`.
- By hand in a dev build: ask Code for a gravel tile with 4 variants, then
  Rewind. All four files go.

## Commit

`refactor(textures): draw_texture is the one texture tool, in Rust`

## Rollback

Revert the commit. No stored data changes.
