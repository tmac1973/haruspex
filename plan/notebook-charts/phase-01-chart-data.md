# Phase 01 — Chart settings and data layer

**Depends on:** nothing · **Enables:** phase 02 (type modules build scenes
from this data), and every later phase through `ChartSpec`

## Goal

Define what a chart *is*, apart from how it looks: the settings stored in a
Chart card's `meta` (`ChartSpec`), the contract every chart type implements
(`ChartTypeDef`), and the pure functions that turn a table's columns and rows
into the records a chart draws — including skipping bad values, grouping,
date buckets and the six summaries. No UI, no Rust, nothing user-visible.
Everything here is plain TypeScript with unit tests.

## Files touched

- `package.json`, `package-lock.json` — add `d3-array`, `d3-scale`,
  `d3-shape`, `d3-time` and their `@types/*` (`^` ranges, as the repo's
  other dependencies use).
- `src/lib/notebooks/charts/spec.ts` — new: `ChartSpec`, `parseSpec`,
  `defaultSpec`.
- `src/lib/notebooks/charts/summary.ts` — new: `SUMMARIES`, `summarise`.
- `src/lib/notebooks/charts/dates.ts` — new: `DATE_UNITS`, `dateBucket`.
- `src/lib/notebooks/charts/data.ts` — new: `chartRecords`, `groupRecords`.
- `src/lib/notebooks/charts/types.ts` — new: `ChartInput`, `ChartTypeDef`,
  `ChartData`, `Problem`, and the `Scene`, `Mark` and `ChartTheme` types
  that phase 02 builds values of.
- `src/lib/notebooks/charts/problems.ts` — new: `problemText(problem)`, the
  one place the user-facing problem sentences live.
- `src/lib/notebooks/charts/registry.ts` — new: `chartTypes()`,
  `chartType(id)`, backed by a `TYPES` array that starts empty.
- `src/lib/notebooks/charts/*.test.ts` — new tests beside each file.

## Steps

1. Add the d3 modules. Only these four; no `d3` umbrella package.
2. In `types.ts` define:
   - `ChartInput { key: string; label: string; accepts: ColumnType[];
     many?: boolean; optional?: boolean; optionalWith?: Summary[];
     min?: 'nonnegative' | 'positive' }` — `ColumnType` from
     `#lib/notebooks/columns.ts`. `many` inputs hold up to 8 column ids.
     `optionalWith` makes the input optional when grouping is on with one
     of those summaries (bar's and pie's values with `count`). `min` makes
     `chartRecords` skip and count a row whose value is below zero
     (`nonnegative`) or not above zero (`positive`).
   - `ChartTypeDef { id: string; label: string; inputs: ChartInput[];
     groupBy: string | null; build(data: ChartData, box: { width: number;
     height: number }, theme: ChartTheme): Scene }`. `groupBy` names the
     input whose values form groups (`'label'` for bar, line and pie; `null`
     for scatter and bubble, which never group).
   - `ChartData { inputs: Record<string, Column | Column[]>; records:
     ChartRecord[]; grouped: boolean; summary: Summary }`, where a
     `ChartRecord` is `{ key: string; label: string; values: Record<string,
     number | string | (number | null)[]> }` — one per row, or one per group
     when grouped. A Date value is stored as epoch milliseconds (local
     midnight, or the bucket's start when grouped); `label` holds its
     formatted text.
   - `Scene`, `Mark` and `ChartTheme` as types; they stay in `types.ts`
     and phase 02 only creates values of them: `Scene { width; height;
     marks: Mark[]; tips: string[] }`; `Mark` is a union of `rect`,
     `circle`, `path`, `line` and `text`, each with concrete colour strings
     and an optional `tip` index into `tips`; `ChartTheme { series:
     string[] (8); text; muted; grid; background }`.
   - `Problem = 'no-table' | 'table-deleted' | 'missing-column' |
     'no-rows' | 'unknown-type'`, with an optional column name.
3. In `spec.ts` define `ChartSpec`:
   ```ts
   interface ChartSpec {
   	table: string;               // table card id, same notebook
   	type: string;                // ChartTypeDef id
   	inputs: Record<string, string | string[]>; // input key → column id(s)
   	group: { on: boolean; summary: Summary; dates: DateUnit };
   	names: Record<string, string>; // column id → name when last saved
   	tableTitle: string;            // the table's title when last saved
   }
   ```
   Columns are referenced by **column id**, so renaming a column or the
   table keeps the chart working. `parseSpec(metaJson)` never throws: it
   fills missing fields with defaults (`group.on false`, `summary 'sum'`,
   `dates 'month'`) and drops values of the wrong shape. `defaultSpec(table)`
   picks `type 'bar'`, the first Text/Status/Date/Checkbox column as
   `label`, and the first Number/Currency column as `values`; with no
   number column it turns grouping on with `count`.
4. In `summary.ts`: `SUMMARIES = ['sum','count','average','min','max',
   'median'] as const`. `summarise(kind, values: number[], rows: number)` uses
   `d3-array` (`sum`, `mean`, `min`, `max`, `median`); `count` returns
   `rows`, the number of rows in the group, numbers or not;
   `groupRecords` passes it. An empty list gives `null`
   for everything but `sum` (0) and `count` (0).
5. In `dates.ts`: `DATE_UNITS = ['day','week','month','year']`.
   `dateBucket(iso, unit)` returns `{ key, label, at: Date }` using
   `d3-time` (`timeDay`, `timeMonday`, `timeMonth`, `timeYear`) in local
   time. Weeks start on Monday. Labels: `2026-11-29`, `Week of 2026-11-23`,
   `Nov 2026`, `2026`.
6. In `data.ts`:
   - `chartRecords(columns, rows, spec, def)` resolves each input's column
     ids against `columns` (a missing column is reported, not thrown),
     reads each cell with the same parse/validity rules as the table
     (`parseCell`/`isValid` from `columns.ts`), and returns `{ data,
     skipped, problem }`. A row is skipped when a required input's value is
     invalid or empty; a `many` input keeps the row and stores `null` for
     that series. An input is required unless `optional`, or unless
     grouping is on with a summary in its `optionalWith`. A value that
     breaks the input's `min` rule skips the row (or that series' value,
     for a `many` input) and counts it. Checkbox labels read "Yes"/"No".
   - `groupRecords(records, def, spec)` runs when `def.groupBy` is set and
     `spec.group.on`: groups on the label value (Date labels through
     `dateBucket`), then applies `summarise` per value column. With `count`,
     each group gets one series, `count`, the number of its rows, and any
     value columns are ignored. Group order:
     Date and Number labels sorted ascending, Status labels in the column's
     option order, Text and Checkbox labels in first-seen order.
   - `problem` from `chartRecords` covers columns and rows only (the
     table problems `'no-table'` and `'table-deleted'` are found by phase
     02's `buildChart`, which gets the table card or `null`):
     `'missing-column'` (with the column's last known name,
     kept in the spec as `names: Record<columnId, string>`) when a
     required input's column is gone; `'no-rows'` when no row survives.
     An optional input whose column is gone counts as unset (scatter
     draws without colour-by) and is not a problem.
7. In `registry.ts`: `TYPES: ChartTypeDef[] = []`, `chartTypes()` returns
   it, `chartType(id)` finds one. Phase 02 fills it.

8. In `problems.ts`, `problemText(p)` gives: "Add a table card first.",
   "Its table “<tableTitle>” was deleted." ("Its table was deleted." when
   the title was empty), "Column “<name>” was deleted.", "No rows to
   chart yet.", "This chart type needs a newer Haruspex." Phases 03–06 all
   use it.

## Build gate

```bash
npm run check
npm run lint
npm run test
npm run format:check
```

## Test plan

- `spec.test.ts`: `parseSpec` on `'{}'`, broken JSON and wrong-shaped
  fields gives a valid spec; `defaultSpec` on tables with and without a
  number column.
- `summary.test.ts`: each summary on `[3, 1, 2]`, on `[]`, and median of an
  even-length list.
- `dates.test.ts`: each unit, including a Sunday (week of the previous
  Monday) and a year boundary.
- `data.test.ts`: a value column with `"abc"` counts one skipped row; a
  deleted column gives `missing-column`; grouping by Status with `count`
  follows option order; grouping by Date by month sums daily rows; a
  two-series input with one blank cell keeps the row with `null`; a
  `positive` input skips and counts a zero; `count` makes a values input
  optional and yields one `count` series; a Date value is epoch ms.
- `problems.test.ts`: each problem has a sentence; `missing-column` names
  the column.

## Commit

`feat(notebooks): chart settings and data layer`

## Rollback

Revert the commit. Nothing outside `src/lib/notebooks/charts/` and the
package files uses these modules yet, so a partial revert is safe.
