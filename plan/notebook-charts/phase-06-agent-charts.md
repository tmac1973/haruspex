# Phase 06 — Agents make, change and read charts

**Depends on:** 01, 02, 03 · **Enables:** 07 (docs and showcase describe
agent charts)

## Goal

Agents in Chat, Shell, Code and a notebook's chat can add a Chart card,
change it, and read what it shows. The tool schema's chart types and inputs
come from the registry, so a chart type added later appears to agents with
no tool change.

## Files touched

- `src/lib/agent/tools/_notebookChart.ts` — new: `chartArgSchema()`,
  `specFromArg()`, `chartOutline()`.
- `src/lib/agent/tools/notebook.ts` — `chart` in the kind enum; a `chart`
  argument on `notebook_add_card` and `notebook_edit_card`.
- `src/lib/agent/tools/_notebookFormat.ts` — `chart` branches in
  `cardOutline` and `cardFull`.
- `src/lib/agent/tools/_notebookChart.test.ts`, additions to
  `src/lib/agent/tools/notebook.test.ts`.

## Steps

1. **Schema.** `chartArgSchema()` returns a JSON-schema object:
   - `table` (string): the table card's id, or its exact title.
   - `type`: enum of `chartTypes().map((t) => t.id)`.
   - `inputs`: an object whose properties are the union of every type's
     input keys; each description lists which types use it and which column
     types it accepts, built from the registry. Values are column names or
     ids, as one string (comma-separated for `many` inputs). Every schema
     field has a single JSON type, since local backends' tool grammars
     handle unions unevenly.
   - `group`: one of the summaries, or `none`; `dates`: one of the date
     units. `none` turns grouping off, a summary turns it on; leaving
     either out on an edit keeps the stored setting (off and `month` on an
     add).
   The tool's description gains one sentence: "kind 'chart' draws a table
   card of this notebook; it redraws when the table changes."
2. **Resolve.** `specFromArg(arg, cards)` finds the table by id, then by
   exact title (error naming the notebook's tables when neither matches),
   maps column names to ids case-insensitively (error naming the table's
   columns and the types the input accepts), checks each column's type
   against the input's `accepts`, and checks required inputs. Errors are
   returned to the model as the tool result, not thrown past the tool.
3. **Add.** In `notebook_add_card`, `kind: 'chart'` requires `chart`; the
   card is `{ kind: 'chart', title, body: '', meta:
   JSON.stringify(spec), rows: null }`. The result includes
   `chartOutline` so the model sees what it drew.
4. **Edit.** `notebook_edit_card` accepts `chart` for a chart card. Given
   fields replace the stored ones; omitted fields keep theirs (so "make it
   a line chart" passes only `type`). The merged spec is checked again
   with `specFromArg`, and `meta` is written through `updateCard` with the
   agent's source, so the card shows "From Chat: …" and History can undo
   it.
5. **Read.** `chartOutline(card, cards)` loads the table's rows with
   `allRows(table, api.getRows)` (phase 03), the reader the table tools
   already use, and writes the type, the table
   title, each input as `key: Column name`, the grouping, then the
   summarised numbers as CSV (the `ChartData` records from `buildChart`,
   first 20 in `cardOutline` with "… N more", all of them in `cardFull`),
   then "N rows skipped" when any, or `problemText(problem)`.

## Build gate

```bash
npm run check
npm run lint
npm run test
npm run format:check
```

## Test plan

- `_notebookChart.test.ts`: the schema's `type` enum equals the registry's
  ids; names resolve case-insensitively; a Text column for `values` is
  refused with the accepted types named; a missing table lists the
  notebook's tables.
- `notebook.test.ts`: add a bar chart of a named table; edit it with only
  `type: 'line'` and keep the inputs; read it back with grouped numbers.
- By hand with a real model: in a notebook's chat, "chart total spend by
  month from the Budget table", then "make it a line chart".

## Commit

`feat(agent): notebook tools make, change and read chart cards`

## Rollback

Revert the commit. Agents lose the `chart` kind; existing chart cards stay
and show as before, and agents see them through the outline's default
(file) branch until the revert is undone.
