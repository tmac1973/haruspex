# Phase 04 — Charts in exports, print and email

**Depends on:** 01, 02, 03 · **Enables:** 07 (docs describe exports)

## Goal

Every way a notebook leaves the app shows its charts as pictures drawn from
the table's current data. All exports start from `notebookToMarkdown`,
which skips unknown kinds today, and PDF, Word and ODT accept only PNG,
JPEG and GIF. So a chart is rasterised to a PNG and travels as an
`ExportFile` with a `dataUrl`, the same path a Python plot already takes.

## Files touched

- `src/lib/notebooks/charts/png.ts` — new: `svgToPng(svg, width, height)`.
- `src/lib/notebooks/chartExport.ts` — new: `chartImages(detail, rowsOf)`.
- `src/lib/notebooks/toMarkdown.ts` — a `chart` branch in `cardMarkdown`;
  a `chartImage` option on `MarkdownOptions`.
- `src/lib/notebooks/export.ts` — pass chart images into
  `notebookToMarkdown`; a `chart` branch in `markdownCell` for Jupyter.
- `src/lib/notebooks/share.ts` (`printNotebook`, `emailNotebook`,
  `githubBody`) — build chart images and pass them on. `mailParts.ts`
  needs no change: it stages whatever files `notebookToMarkdown` returns,
  and **Attach as PDF** goes through `buildDocument`.
- Tests: `png.test.ts`, `chartExport.test.ts`, additions to
  `toMarkdown.test.ts` and `export.test.ts`.

## Steps

1. **Rasterise.** `svgToPng` loads `data:image/svg+xml;charset=utf-8,…`
   into an `Image`, draws it on a canvas at 2× (1440 × 720 for the default
   box), and returns `canvas.toDataURL('image/png')`. It follows the
   pattern of `gifToPng` in `src/lib/documents/images.ts`. The scene uses
   literal colours and no external references, so the canvas is never
   tainted.
2. **Build images once per export.** `chartImages(detail, rowsOf)` runs
   `buildChart` for each chart card with `LIGHT_THEME` and the 720 × 360
   box, using `rowsOf` (which already holds every row via `fullNotebook`)
   for its table, then `svgToPng`. It returns `Map<cardId, ExportFile |
   string>`: a file `{ name: '<card title or Chart>.png', dataUrl,
   mime: 'image/png' }`, or `problemText(problem)` (phase 01) when the
   chart can't draw.
3. **Markdown.** `cardMarkdown` already writes `## <title>` above every
   card with a title, which gives every export its visible title; an
   untitled chart gets `## Chart` so the picture is never unlabelled.
   `notebookToMarkdown` stays synchronous. Callers build the
   map first and pass `chartImage: (card) => ...` in `MarkdownOptions`. The
   `chart` branch pushes the file into `ctx.files` and writes
   `![<title>](ref)` (or `placeholder(...)` when `ctx.placeholders` names
   it), or the problem sentence in italics. With no `chartImage` option it
   writes `_Chart of “<table title>”._` so a caller that forgot still
   says something.
4. **Callers.** `buildHtml`, `buildDocument` (PDF, Word, ODT),
   `buildMarkdown`, `printNotebook`, `emailNotebook` (pictures go as `cid:`
   parts through `prepareNotebookMail`) and `githubBody` all call
   `chartImages` after `fullNotebook` and before `notebookToMarkdown`.
   Single-card print and email (`scoped()`) still find the chart's table
   because `chartImages` reads from the full notebook, not the scoped one.
5. **Jupyter.** `markdownCell` gets a `chart` branch: a markdown cell with
   the title heading and the image as an attachment (`attachments` with
   `image/png`), so the notebook opens with the picture in Jupyter.

## Build gate

```bash
npm run check
npm run lint
npm run test
npm run format:check
```

## Test plan

- `png.test.ts` (jsdom has no canvas, so mock `Image` and
  `HTMLCanvasElement.prototype.getContext`/`toDataURL`): returns a PNG
  data URL; uses 2× size.
- `chartExport.test.ts`: a chart over a 300-row table builds from all rows
  (`rowsOf` mocked); a deleted table yields the problem sentence.
- `toMarkdown.test.ts`: chart card with an image writes `![title](files/…)`
  and adds one file; with a problem writes the italic line; without the
  option writes the fallback line.
- `export.test.ts`: ipynb has an attachment cell for a chart.
- By hand: export a notebook with all five chart types to PDF, Word, a web
  page, Markdown and Jupyter, print it, and email it to yourself; each
  shows the pictures. Print one chart card alone.

## Commit

`feat(notebooks): charts in exports, print and email`

## Rollback

Revert the commit. Exports go back to leaving chart cards out; nothing is
stored, so no data is affected.
