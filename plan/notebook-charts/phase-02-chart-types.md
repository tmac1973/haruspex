# Phase 02 — Scenes, SVG and the five chart types

**Depends on:** 01 · **Enables:** 03 (the card draws scenes), 04 (exports
rasterise the same SVG), 05 (the phone draws the same SVG), 06 (the agent
schema lists registered types)

## Goal

Draw charts. Each chart type is one module that turns `ChartData` into a
`Scene` — a plain list of marks with concrete colours and tooltip text. One
serializer turns any scene into an SVG string. Because the scene is data,
the same output serves the desktop card, the phone page and PNG exports,
and a new chart type needs no Svelte, export or agent changes: only a
module and one line in the registry. This phase ships bar, line, pie,
scatter and bubble, plus `buildChart`, the single entry point every later
phase calls.

## Files touched

- `src/lib/notebooks/charts/svg.ts` — new: `sceneToSvg(scene): string`.
- `src/lib/notebooks/charts/theme.ts` — new: `LIGHT_THEME` and
  `themeFromCss(el)`, values of phase 01's `ChartTheme` type.
- `src/lib/notebooks/charts/axes.ts` — new: shared axis, grid and legend
  mark builders.
- `src/lib/notebooks/charts/types/bar.ts`, `line.ts`, `pie.ts`,
  `scatter.ts`, `bubble.ts` — new: one `ChartTypeDef` each.
- `src/lib/notebooks/charts/registry.ts` — list the five types.
- `src/lib/notebooks/charts/model.ts` — new: `buildChart`.
- `src/lib/styles/app.css` — add `--chart-1` … `--chart-8` (light, the
  `prefers-color-scheme: dark` block and `[data-theme='dark']`).
- Tests beside each new file.

## Steps

1. **Palette.** Add eight categorical colours as `--chart-1` … `--chart-8`
   in `app.css`, with dark-mode values in both dark blocks. Pick them with
   the `dataviz` skill's palette method and run its validator for both
   themes against `--bg-primary`. `LIGHT_THEME` in `theme.ts` holds the
   light values as literals (exports always use it, since documents are
   white). `themeFromCss(el)` reads `--chart-1..8`, `--text-primary`,
   `--text-muted`, `--border` and `--bg-primary` from `getComputedStyle`.
2. **Serializer.** `sceneToSvg` writes `<svg viewBox width height
   xmlns role="img">` and one element per mark. Every text value and
   attribute is XML-escaped. A mark with a tip gets `data-tip="<index>"`.
   It emits no scripts, no `style` with `url()`, and no external
   references, so the string is safe for `{@html}`.
3. **Axes and legend** (`axes.ts`): a band axis (category labels, rotated
   45° when the widest label's estimated width — 0.6 × font size ×
   characters, no DOM needed — exceeds the band width, cut to 18 characters with "…"), a linear
   axis with `d3-scale` `nice()` ticks formatted with the column's own
   formatting (`formatCell`, so Currency shows its symbol), a time axis for
   Date columns, light grid lines, and a legend row shown with two or more
   series, with a colour-by input, and always for pie (one entry per
   slice, label and value).
4. **Type modules.** Each exports a `ChartTypeDef`:
   - `bar`: inputs `label` (Text, Status, Date, Checkbox) and `values`
     (Number, Currency; `many`, `optionalWith: ['count']`). With `count`
     it draws the single `count` series.
     Grouped bars side by side for several series; `groupBy: 'label'`.
   - `line`: inputs `label` (Text, Status, Date, Number) and `values`
     (Number, Currency; `many`). Date and Number labels use a continuous
     axis, sorted; Text and Status labels are categories in record order.
     A `null` value breaks the line. `groupBy: 'label'`.
   - `pie`: inputs `label` (Text, Status, Date, Checkbox) and `value`
     (Number, Currency; `optionalWith: ['count']`, `min: 'nonnegative'`).
     Uses `d3-shape` `pie` and `arc`. More than 8 slices become the 7
     largest plus "Other". `groupBy: 'label'`.
   - `scatter`: inputs `x` (Number, Currency, Date), `y` (Number,
     Currency) and `colour` (Text, Status; optional). `groupBy: null`.
   - `bubble`: as scatter plus `size` (Number, Currency; `min:
     'positive'`, so the data layer skips and counts zero or negative
     sizes); radius from a `d3-scale` `scaleSqrt` so area tracks the
     value, 3–24 px. `groupBy: null`.
   Colour-by maps distinct values to the palette in first-seen order; past
   8 distinct values the rest share `--text-muted` and read "Other" in the
   legend. Each mark's tip is formatted per column: for bar, line and pie
   `label · series: value` (with `count`, `label · Count: n`); for
   scatter and bubble `x name: x · y name: y`, then `· size name: size`
   for bubble and `· colour value` when colour-by is set.
5. **Registry.** `TYPES = [bar, line, pie, scatter, bubble]`, in that
   order (the settings editor and agent schema list them this way).
6. **`buildChart(table, rows, spec, box, theme)`** in `model.ts`: finds the
   table (`null` with an empty `spec.table` → `'no-table'`; `null`
   otherwise, or deleted → `'table-deleted'`), then the type (unknown →
   `'unknown-type'`), calls `chartRecords`
   and `groupRecords` from phase 01, then `def.build`. Returns `{ svg:
   string | null; scene: Scene | null; data: ChartData | null; skipped:
   number; problem: Problem | null }`. `table` is the table card or `null`.
   Default box for exports and the agent: 720 × 360.

## Build gate

```bash
npm run check
npm run lint
npm run test
npm run format:check
```

## Test plan

- `svg.test.ts`: a label with `<&">` is escaped; output parses with
  `DOMParser` as `image/svg+xml` with no `parsererror`; marks with tips
  carry `data-tip`.
- One test file per type: a three-row table builds the expected number of
  marks (bars, slices, points, one path per line series); tips read as
  specified; bubble radii grow with size; pie with 10 groups shows 8
  slices including "Other".
- `model.test.ts`: unknown type, missing table and missing column each give
  a problem and `svg: null`; 5,000 random rows build a scatter in under
  200 ms in the test run.
- `registry.test.ts`: every registered type has a unique id, at least one
  input, and only valid `ColumnType`s in `accepts`.

## Commit

`feat(notebooks): chart scenes and bar, line, pie, scatter and bubble types`

## Rollback

Revert the commit. Nothing outside `charts/` uses the types yet; the CSS
variables are read only by `themeFromCss`, which nothing calls until
phase 03, so removing them is safe.
