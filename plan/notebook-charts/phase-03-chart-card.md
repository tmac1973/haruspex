# Phase 03 — The Chart card on the desktop

**Depends on:** 01, 02 · **Enables:** 04 (exports need the `chart` kind
stored), 05 (the phone and peers show stored chart cards), 06 (agents add
the kind), 07 (docs and e2e describe the card)

## Goal

Make Chart cards real on the desktop. The schema accepts the `chart` kind,
"+ Add card → Chart" adds one, its settings editor writes a `ChartSpec` to
`meta`, and the card draws its table — every row, not only the first 200 —
and redraws whenever the table's version changes. Tooltips show on hover,
and the chart follows the light and dark themes. On a paired computer's
notebook the card draws but its settings can't be opened, since a peer
refuses `meta` changes.

## Files touched

- `src-tauri/src/db/notebooks.rs` — `CARD_KINDS` becomes `[&str; 7]` with
  `"chart"`; add a test that a chart card can be added and its `meta`
  updated.
- `src/lib/notebooks/api.ts` — add `'chart'` to `CardKind`.
- `src/lib/notebooks/tableRows.ts` — new: `allRows(card, read)`, the one
  "every row of a table" reader.
- `src/lib/notebooks/pythonRun.ts` — `tableSpecs` uses `allRows`.
- `src/lib/notebooks/export.ts` — `fullNotebook` uses `allRows`.
- `src/lib/components/notebooks/cards/ChartCard.svelte` — new: view,
  tooltip and settings editor.
- `src/lib/components/notebooks/cards/ChartSettings.svelte` — new: the
  settings form.
- `src/lib/notebooks/cardKinds.ts` — register `chart`.
- `src/lib/notebooks/tableRows.test.ts`,
  `src/lib/components/notebooks/cards/ChartSettings.test.ts` — new.

## Steps

1. **Rust.** Add `"chart"` to `CARD_KINDS`. Charts have no rows, so the
   `"table" | "checklist"` matches in `notebooks.rs`, `notebook_rows.rs`,
   `notebook_revisions.rs` and `notebook_search.rs` stay as they are;
   search indexes the card's title, and semantic search falls through
   `_` with no rows, which indexes nothing. No IPC types change, so
   `export-ipc-types.sh` has nothing to regenerate; run it anyway to
   confirm no drift.
2. **All rows.** `allRows(card, read)` returns `card.rows` when
   `row_count <= rows.length`, else `read(card.id, 0, row_count)`. `read`
   is passed in so the desktop store (`loadRows`), the phone client
   (`notebooks.rows` op) and exports each supply their own. Replace the
   copies in `tableSpecs` and `fullNotebook` with it.
3. **Register the kind** in `cardKinds.ts` after Table:
   `create: () => ({ kind: 'chart', title: '', body: '', meta: '{}',
   rows: null })`. A chart card whose `meta` has no `table` opens its
   settings editor by itself when it mounts (and `backend.can.meta` is
   true), so "+ Add card → Chart" lands straight in the settings, filled
   from `defaultSpec` (step 5).
4. **ChartCard view.**
   - Find the table: `getOpenNotebook().cards` by `spec.table`, ignoring
     deleted cards.
   - Load rows with an `$effect` keyed on the table card's `id` and
     `version` (every row or column write bumps `version`), calling
     `allRows(table, loadRows)`. A newer effect run discards an older
     run's result.
   - Measure width with a `ResizeObserver`; height 280 px (240 for pie).
     Build with `buildChart(..., themeFromCss(host))`. Rebuild when the
     width, rows, spec or theme changes, at most once per animation
     frame (`requestAnimationFrame` coalesces bursts of edits); watch the
     theme with a
     `matchMedia('(prefers-color-scheme: dark)')` listener and a
     `MutationObserver` on `document.documentElement`'s `data-theme`.
   - Render `{@html result.svg}` (safe: phase 02's serializer escapes
     everything).
   - Tooltip: one `pointermove` listener on the host reads the nearest
     `data-tip` ancestor and shows `scene.tips[i]` in a positioned
     `role="tooltip"` element; `pointerleave` hides it.
   - Under the chart, when `skipped > 0`: "N rows skipped" with a `title`
     tooltip "Values that aren't numbers, or are missing, aren't drawn."
   - Problems show `problemText(result.problem)` (phase 01) in place of
     the chart.
5. **Settings.** **Edit** in the card frame (and double-click on the
   chart) opens `ChartSettings.svelte`, like a Text card's editor. When
   `meta` has no table, the editor starts from `defaultSpec` of the
   notebook's first table card.
   - Fields: **Table** (the notebook's table cards by title), **Type**
     (from `chartTypes()`), one picker per input of the chosen type
     listing only columns whose type is in `accepts` (a `many` input is a
     checkbox list, max 8), and — when the type has `groupBy` — **Group
     rows** (on/off), **Summary** (Sum, Count, Average, Min, Max, Median)
     and, for a Date label, **Group dates by** (Day, Week, Month, Year).
   - Switching type keeps inputs whose key and column still fit, then
     fills the rest from the first fitting column.
   - Saving fills `spec.names` with the current name of every column the
     spec uses and `spec.tableTitle` with the table's title, then writes `JSON.stringify(spec)` through `updateCard` with
     `{ meta }` and `USER_SOURCE`, a second after the last change and on
     **Done** or Esc, as the Text card does. A conflict reloads and keeps
     the open form, like other cards.
   - The editor is only offered when `backend.can.meta` is true, so a
     peer's chart is view-only and its **Edit** is hidden.
6. **Read-only history previews** (`readonly` prop) draw the chart from
   the snapshot's `meta` against the table as it is now, with no editor.

## Build gate

```bash
npm run check
npm run lint
npm run test
npm run format:check
cd src-tauri && cargo test && cargo clippy && cargo fmt -- --check
./scripts/export-ipc-types.sh && git diff --exit-code src/lib/ipc/gen
```

## Test plan

- `cargo test`: adding a `chart` card succeeds; an unknown kind still
  fails.
- `tableRows.test.ts`: under 200 rows needs no read; 450 rows calls `read`
  once with `(id, 0, 450)`.
- `ChartSettings.test.ts` (`@testing-library/svelte`, store mocked as in
  `NotebookList.test.ts`): choosing Pie hides the multi-value list;
  choosing Scatter hides grouping; a Date label shows **Group dates by**;
  only Number/Currency columns appear for values.
- By hand in `GDK_BACKEND=x11 npm run tauri dev`: add a table of 300 rows
  and each of the five chart types; edit a cell, add a row, delete the
  value column, rename the table; check each redraws or explains within a
  second; switch light/dark; fill a table with 5,000 rows (paste from a
  spreadsheet) under a scatter and a grouped bar chart, type in cells and
  check typing doesn't lag; open a paired computer's notebook and see the
  chart without **Edit**.

## Commit

`feat(notebooks): chart card on the desktop`

## Rollback

Revert the commit. Chart cards already stored would then fail
`check_kind` on update and show as `UnavailableCard`, which is the
designed behaviour for an unknown kind; no data is lost. Reverting the
`allRows` refactor alone is safe.
