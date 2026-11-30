# Notebook Chart cards — Project Overview

## Problem

A notebook table holds numbers, but the only way to see them as a chart is a
Python card. That needs the Python sandbox, makes a fixed picture, and goes
"stale" the moment a cell changes: someone has to click **▶ Run** again. The
phone's Remote control page and a paired computer's notebooks can show the
plot, but never redraw it.

People who track things in tables (spending, scores, battery tests, task
status) want a chart that stays true to the table without any code or
re-running.

## Goals

- A new **Chart** card kind ("+ Add card → Chart") that draws one table card
  from the same notebook and redraws by itself whenever that table changes.
- Five chart types in the first release: **bar, line, pie, scatter, bubble**.
- Chart types are **one module each**: a type declares its inputs (such as
  label, values, x, y, size, colour) and which column types each accepts, and
  draws itself. Adding a type later (area, stacked bar, heatmap, histogram…)
  means adding one module and registering it. The card, the settings editor,
  exports and the agent tool do not change.
- Several value series: bar and line take several Number or Currency columns,
  one series each. Pie takes one value column. Scatter and bubble can colour
  points by a Text or Status column.
- Grouping: a chart can group rows by its label column and summarise each
  value with **sum, count, average, min, max or median**. With grouping off,
  each row is one bar, slice or point.
- Hover tooltips show a mark's label and exact value.
- Charts are drawn on the desktop app, on the phone's Remote control page and
  in a paired computer's notebooks. Chart settings are edited only in the
  desktop app, for local notebooks.
- Agents can add, change and read Chart cards through the notebook tool. A
  read gives the chart's settings and the summarised numbers it shows.
- Every export (PDF, Word, web page, Markdown, Jupyter, print, email) shows
  the chart as a PNG drawn from the table's current data, under the card's
  title.
- Bad data never breaks a chart: values that don't fit are skipped and
  counted ("2 rows skipped"); a missing table or column is named on the card.
- The `notebooks` guide page and the showcase describe the Chart card.

## Non-goals

- No row filter on a chart in this release; a chart plots every row of its
  table.
- No charts of a table in another notebook, and none of a Python card's output.
- No formulas or computed columns.
- No zoom, pan, click-through to rows or other interaction beyond tooltips.
- No editing of chart settings on the phone page or a paired computer.
- No custom spec type (Vega-Lite or similar) and no third-party chart plug-ins.
- No area, stacked, histogram, heatmap or other types beyond the five; the
  design must make them easy, but they are later work.
- Importing an exported notebook does not turn a chart picture back into a
  Chart card.
- Python cards are unchanged.

## Users & primary flow

Someone keeping a table of numbers in a notebook:

1. In a notebook with a table card, they click **+ Add card → Chart** (or the
   **+** between two cards).
2. The new card opens its settings. It picks the notebook's first table and a
   sensible type and columns (the first Text/Status/Date column as the label,
   the first Number/Currency column as the value).
3. They pick a type. The settings show only that type's inputs, and each
   input lists only the columns it accepts.
4. They optionally turn on grouping and pick sum, count, average, min, max or
   median.
5. They click **Done**. The chart draws in the card.
6. They edit the table. The chart redraws as soon as the change is saved.
7. They export or email the notebook; the chart goes out as a picture.

An agent follows the same model: "chart monthly spend from the Budget table
as a bar chart" adds a Chart card pointing at that table and columns.

## Constraints

- Tauri 2 + SvelteKit 5 (runes) desktop app; the phone page is the separate
  web client in `src/web/`.
- Card kinds are registered in `src/lib/notebooks/cardKinds.ts`, and the Rust
  schema only accepts the kinds in `CARD_KINDS`
  (`src-tauri/src/db/notebooks.rs`). An older app shows an unknown kind as
  `UnavailableCard`, so a chart made in a newer version is safe there.
- A card's settings live in its `meta` JSON, like other kinds; card history
  and rollback then work with no new storage.
- A table sends its first 200 rows inline (`ROWS_INLINE`); a chart must use
  all of a table's rows, up to the 5,000-row limit.
- Column types come from `src/lib/notebooks/columns.ts` (Text, Number,
  Currency, Link, Date, Checkbox, Status); values are parsed the same way the
  table parses them.
- Charts follow the app's light and dark themes and stay legible at a
  notebook card's width.
- UI copy follows the project rule: one short sentence per section, detail in
  tooltips, Settings paths in full.
- A change users can see updates `docs/guide/` and `docs/showcase/` in the
  same PR.

## Success criteria

- A user can add a Chart card to a notebook with a table and see each of bar,
  line, pie, scatter and bubble drawn from it, without Python on.
- Changing, adding or deleting a row or column in the table redraws the chart
  within a second, with no button.
- A table of 5,000 rows charts completely, and the notebook stays responsive
  while editing it.
- Grouping by a Status column with "count" shows one bar per status with the
  right counts; sum, average, min, max and median give the right numbers in
  unit tests.
- A non-number in a value column is skipped and counted on the card; deleting
  the table or a used column shows a clear message, not an error.
- The same chart draws on the phone's Remote control page and in a paired
  computer's notebook.
- PDF, Word, web page, Markdown, Jupyter, print and email exports each contain
  the chart as a picture.
- An agent can add a bar chart of a named table and columns, change it to a
  line chart, and read back its summarised numbers.
- Adding a new chart type in a test needs only a new module and one
  registration line; a test proves the settings editor, export and agent
  schema pick it up.
- `npm run check`, `npm run lint`, `npm run test`, `cargo test` and the Guide
  check pass.

## Decisions

- **Where a chart lives** → its own Chart card that points at a table card,
  so several charts can show one table.
- **Chart types in the first release** → bar, line, pie, scatter and bubble.
- **Grouping** → group by the label column, with sum, count, average, min,
  max and median.
- **Row filter** → none in this release; a chart plots every row.
- **Surfaces** → drawn on desktop, the phone page and paired computers;
  settings edited only on desktop.
- **Agents** → can add, change and read Chart cards.
- **Exports** → a PNG of the chart from current data, under the card title.
- **Interaction** → hover tooltips only.
- **What "expandable" means** → one module per chart type in the code, each
  declaring its inputs and drawing itself; no custom spec type or third-party
  plug-ins.
- **Series** → several value columns for bar and line, one for pie, and
  colour-by a Text or Status column for scatter and bubble.
- **Renderer** → our own SVG, built from plain "scene" data by each type
  module, with d3-array, d3-scale, d3-shape and d3-time for the maths; one
  serializer serves the card, the phone and PNG exports.
- **How it lands** → one PR, one commit per phase.
- **Grouping by a Date column** → pick day, week, month or year.
- **Agent tool shape** → a `chart` argument on `notebook_add_card` and
  `notebook_edit_card`, its types and inputs built from the chart registry.
