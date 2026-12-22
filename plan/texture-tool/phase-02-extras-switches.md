# Phase 02 — Two switches in Extras

**Depends on:** phase 01 · **Enables:** phase 03 (its schema test assumes the
split)

**PR:** 1 of 5 ("switches": phases 01–02)

## Goal

**Textures** and **Sprites and icons** are helpers. Each has a switch in
Settings → Code → Helpers (on by default) and a checkbox in a session's Extras
menu. A session that chose its helpers before the update keeps both.

## Files touched

- `src/lib/helpers/textures/helper.ts`, `src/lib/helpers/assets/helper.ts` —
  new; imported in `src/lib/helpers/index.ts`.
- `src/lib/helpers/registry.ts` — `followsSettings`, `available`, and the
  stored-list rules.
- `src/lib/components/code/ExtrasMenu.svelte` — stores unticks, and disables a
  helper that isn't available.
- `src/lib/components/settings/HelpersSection.svelte` — the same disabled state.
- `src/lib/agent/tools/registry/policy.ts` — `make_asset`'s own rule, ahead of
  the helper rule.
- `src-tauri/crates/haruspex-core/src/code/turn.rs` — the prompt line follows
  the switch.
- `src-tauri/crates/haruspex-core/src/tools/settings_gates.rs` — the Rust side.
- `src-tauri/crates/haruspex-core/src/core.rs` — the switch is Code's only.
- `docs/guide/{helpers,textures,images}.md`, `docs/showcase/code.md`.

## Steps

1. **Helpers.**
   - `textures`: label "Textures", summary "Draws tiling textures by code.",
     tools `['draw_texture']`, `writes: true`, `defaultOn: true`,
     `followsSettings: true`. No `prompt`: core writes the line (phase 01).
   - `assets`: label "Sprites and icons", summary "Makes sprites, icons and
     pictures with the image model.", tools `['make_asset']`, `writes: true`,
     `defaultOn: true`, `followsSettings: true`, `prompt` "- make_asset — make
     a sprite, icon or picture file for the project.",
     `available: () => imageEntries().length > 0`.
2. **Stored lists.** For a helper with `followsSettings`, `sessionHelpers`
   reads a stored list as: `id` present → on; `-id` present → off; neither →
   the Settings switch. Other helpers keep today's rule. When the Extras menu
   stores a list, it writes `id` or `-id` for each `followsSettings` helper.
   A null list still means Settings for everything.
3. **Rust.** `CODE_HELPER_TOOLS` gains `("draw_texture", "textures")` and
   `("make_asset", "assets")`; both ids join `CODE_HELPERS_ON_BY_DEFAULT`. A
   new list `FOLLOWS_SETTINGS = ["textures", "assets"]` applies the same rule
   in `code_helpers_switched_off`. `delegate_3d.rs` calls the same function
   and needs no change.
4. **The Shell keeps `make_asset`.** A helper's tool is offered in the Code tab
   only (`helperToolOffered`), so `make_asset` gets a case before that branch in
   `shouldIncludeCrossMode`: interactive, an image model, not read-only; and in
   the Code tab, the `assets` helper on as well.
5. **The prompt line.** `code/turn.rs` builds the prompt before the switches
   are applied. It calls `code_helpers_switched_off` with the session's list, as
   `delegate_3d::offered_backend` does, and adds phase 01's line only when
   `draw_texture` is not in the answer and the session can write.
6. **Code only.** `without_switched_off_tools` skips `draw_texture` and
   `make_asset` for a Shell turn, so the Code switch doesn't change the Shell.
   A job that names `draw_texture` gets it whatever the switch says.
7. **Not available.** With no image model, "Sprites and icons" shows unticked
   and disabled in both places, with the tooltip "Needs an image model
   (Settings → Image generation)." It isn't counted in **Extras: N**. Its
   stored choice is kept, not overwritten.
8. **Read-only sessions** disable both boxes already, through `writes`.
9. **Guide.** `helpers.md` is 30 bytes under its cap. Move its "What the 3D
   helper hands back" list out, since `3d-helper.md` covers it, and add a short
   section for each new helper.

## Build gate

As phase 01, plus `node scripts/guide-check.mjs`, `node
scripts/build-showcase.mjs` and the guide page size test (`pages.test.ts`).

## Test plan

- `registry.test.ts` and `settings_gates.rs` share one table: null list,
  `["3d"]` (an old list: both new helpers follow Settings), `["textures"]`,
  `["-textures"]`, `[]`, each with the Settings switch on and off.
- Extras menu: untick Textures, and the stored list has `-textures`; **Use
  defaults** clears it.
- An e2e or component test: no image model, and the Sprites box is disabled.
- `policy.ts`: with the `assets` helper off, a Shell turn still gets
  `make_asset`, and a Code turn doesn't.
- `code/turn.rs`: with Textures off, the prompt has no `draw_texture` line.
- By hand: untick **Textures**, send a message, and check the turn's tool list
  in the transcript viewer. Tick it again and check it returns.

## Commit

`feat(code): switch textures and sprites off per session in Extras`

## Rollback

Revert the commit. A stored `-textures` is an id no helper has, which older
code ignores.
