# Phase 07 — Guide, showcase, extension test and e2e

**Depends on:** 01, 02, 03, 04, 05, 06 · **Enables:** the PR (the Guide check
needs `docs/guide/` changed)

## Goal

Describe the Chart card for users and for the model (`haruspex_docs`),
add a showcase example, prove that a new chart type needs only a module and
one registry line, and cover the main flow end to end. This is the last
commit before the single PR.

## Files touched

- `docs/guide/notebook-charts.md` — new guide page.
- `docs/guide/notebooks.md` — one line pointing at `notebook-charts`
  (the page is at 5,998 bytes of its 6 KB budget, so trim a sentence to
  make room).
- `docs/guide/notebook-agents.md` — one sentence: agents can add and
  change chart cards.
- `docs/showcase/notebooks.md` — a new card "Chart a table that keeps up".
- `src/lib/notebooks/charts/extend.test.ts` — new: the extension test.
- `e2e/ui/notebooks.spec.ts` — a chart test.
- `src/lib/guide/guide.ts` and `src/lib/guide/pages.test.ts` — add
  `'notebook-charts'` after `'notebook-files'` in both page order lists.

## Steps

1. **Guide page** `notebook-charts.md`, under 6 KB, with `title` and
   `description` frontmatter and task headings:
   - "Chart a table" — **+ Add card → Chart**, pick table, type, columns.
   - "Pick a chart type" — what bar, line, pie, scatter and bubble each
     take, in one short list.
   - "Group rows" — **Group rows**, the six summaries, **Group dates by**.
   - "When the table changes" — redraws by itself; skipped rows; deleted
     table or column messages.
   - "On your phone and other computers" — drawn there, changed only here.
   - "In exports" — a picture in PDF, Word, web page, Markdown, Jupyter,
     print and email.
   - "What charts don't do" — no filter, no other notebook's tables, no
     formulas, no zoom, no editing on the phone, area/stacked/heatmap not
     yet.
   Add `'notebook-charts'` after `'notebook-files'` in the order lists in
   `src/lib/guide/guide.ts` and `src/lib/guide/pages.test.ts`.
2. **Showcase card** in `docs/showcase/notebooks.md`, in the format at the
   top of `scripts/build-showcase.mjs`: Tab: Notebooks (chat), Required
   settings: None, a prompt such as "Make a bar chart of total spend by
   month from the Budget table", example output describing the card, and
   "Read more: notebook-charts, notebook-agents". Run
   `node scripts/build-showcase.mjs`.
3. **Extension test** `extend.test.ts`: register a throwaway `ChartTypeDef`
   (`id: 'dots'`, one input) by pushing onto the registry in the test, then
   assert that `ChartSettings` lists it and its input, that
   `chartArgSchema()` includes it, that `buildChart` draws it, and that
   `chartImages` exports it — with no other code change. Remove it in
   `afterEach`.
4. **E2E** in `e2e/ui/notebooks.spec.ts`: make a table with a Status column
   and a Number column by hand (as the existing test at line 12 does), add
   a Chart card, pick Bar with grouping on and **Count**, check that the
   SVG has one bar per status, change one row's status, and check that the
   bars change without any click.
5. Open the PR with the `notebook-charts` page named in its body. Label it
   in a second step after `gh pr create`, never with `--label` on create.
   Add the hand tests from phases 03–06 that are still undone as a
   checklist comment on the open "Hand tests owed" issue (#745), per
   `CLAUDE.md`. The fake e2e DB (`src/lib/e2e/notebooksDb.ts`) already
   stores any kind, so it needs no change.

## Build gate

```bash
npm run check
npm run lint
npm run test
npm run format:check
node scripts/build-showcase.mjs
node scripts/guide-check.mjs
npm run e2e:ui -- notebooks
cd src-tauri && cargo test
```

## Test plan

- The guide tests (`src/lib/guide/*.test.ts`) pass with the new page:
  frontmatter, size, and showcase "Read more" names that exist.
- `extend.test.ts` passes, proving the plug-in design.
- The new e2e test passes in the Playwright container.
- Ask the app "how do I make a chart in a notebook?" and check the answer
  quotes the `notebook-charts` page.

## Commit

`docs(notebooks): chart card guide page, showcase and e2e`

## Rollback

Revert the commit. Only docs and tests change; the feature keeps working,
but the Guide check would then fail the PR, so revert this only together
with the feature commits.
