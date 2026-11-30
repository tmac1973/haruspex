# Phase 05 — Charts on the phone's Remote control page

**Depends on:** 01, 02, 03 · **Enables:** 07 (docs describe the phone)

## Goal

The phone's **Notebooks** tab draws Chart cards from every row of their
table and redraws when the notebook changes. The web client already imports
`#lib/...` and already reloads the notebook on `notebook-changed`, so this
reuses `buildChart` and `allRows` as they are. Settings stay desktop-only,
as for Python cards.

## Files touched

- `src/web/components/notebooks/WebCard.svelte` — a `chart` branch.
- `src/web/components/notebooks/WebChart.svelte` — new: draws one chart.
- `src/web/notebooks.svelte.ts` — a `rows(cardId, offset, limit)` helper
  over the existing `notebooks.rows` op.
- `src/web/web.test.ts` — chart branch tests.

## Steps

1. Add `rows()` in `src/web/notebooks.svelte.ts`, sending the
   `notebooks.rows` op (already routed in `src/lib/engine/notebooks.ts` and
   allowed with the Read scope in `src-tauri/src/owner/clients.rs`).
2. `WebChart.svelte` takes the chart card and the notebook's cards. It
   finds the table, loads rows with `allRows(table, rows)` in an
   `$effect` keyed on the table's `id` and `version`, measures its width
   with a `ResizeObserver` (height 240), and renders `{@html svg}` from
   `buildChart(..., themeFromCss(host))`. The web client already imports
   `#lib/styles/app.css` (`src/web/main.ts:7`), so phase 02's `--chart-*`
   variables are there with no change.
3. Tooltip: a `pointerdown` (tap) and `pointermove` listener shows the
   `data-tip` text in a small box; tapping elsewhere hides it.
4. Under the chart, "N rows skipped" when there are any, and the line
   "Open on the desktop to change this.", matching the Python card.
5. In `WebCard.svelte`, add `{:else if card.kind === 'chart'}` before the
   📎 file fallback.

## Build gate

```bash
npm run check
npm run lint
npm run test
npm run build:web
npm run format:check
```

## Test plan

- `web.test.ts`: a chart card renders an `<svg>`; a chart whose table is
  missing renders the problem line; a 450-row table triggers one
  `notebooks.rows` call.
- By hand: turn on Settings → Remote control, open the page on a phone,
  open a notebook with a chart, change a table cell on the desktop and see
  the phone redraw; tap a bar to see its value; check dark mode.

## Commit

`feat(web): show notebook charts on the Remote control page`

## Rollback

Revert the commit. The phone goes back to showing a chart card as a file
row; nothing is stored.
