# Phase 05 — Saved servers list in Settings → Inference

**Depends on:** 03 · **Enables:** 06 (the "Saved" tag's tooltip points here)

## Goal

Replace the bare Server URL management in Settings → Inference with a "Saved
servers" list: each server with its name, URL and key, and under it each model
with a saved context size and where it came from (Probed / Typed). You can
rename a server, change its key, edit or forget a model's size, and remove a
server. The hidden OpenRouter entry is not listed.

## Files touched

- `src/lib/components/settings/SavedServersSection.svelte` — new.
- `src/lib/components/settings/SavedServersSection.test.ts` — new.
- `src/lib/components/settings/InferenceSection.svelte` — mount
  `SavedServersSection` under the remote form in remote mode.
- `src/lib/components/InferenceBackendForm.svelte` — remove its own add/remove
  URL controls (lines ~140–210 today); the Server URL field stays a picker plus
  "Another server…" free entry, which `upsertServer`s on a successful probe.
- Guide: new page `docs/guide/saved-servers.md` — saved servers, what is
  remembered, editing and forgetting, and that it doesn't cover image, video
  or music servers. `docs/guide/models.md` is at the 6000-byte page limit, so
  it gets only a pointer ("see the `saved-servers` page"), paid for by
  trimming a sentence elsewhere on that page.
- Showcase: a card under `docs/showcase/` for the models subject: "Switch
  between your own servers without re-entering sizes". Check it with
  `node scripts/build-showcase.mjs`.

## Steps

1. `SavedServersSection.svelte`, one short sentence under the heading:
   "Servers you have used, with what each model reported or you entered."
   For each non-hidden server (`listServers(cfg)`):
   - Header row: label (`serverLabel`), URL, key name; Edit opens an inline row
     with name field and `ApiKeyPicker` (calls `renameServer` /
     `setServerKey`); Remove opens `ConfirmDialog` then `removeServer`.
   - Model rows: model id, context size (editable number field: Enter or blur
     calls `recordFacts(…, { contextSize }, 'manual')`), source label
     "Probed" / "Typed" / "Not set", a Forget button (`forgetModel`).
   - Vision is shown as a small "Vision" tag where `vision === true`; edited in
     the model forms, not here.
2. Removing the active server: allowed; the form then shows an empty Server
   URL, as when a URL is removed today.
3. Mount it in `InferenceSection.svelte` in remote mode, below the form.
4. Strip the URL add/remove buttons from `InferenceBackendForm.svelte`.
5. Guide page, the pointer in `models.md`, and the showcase card.

## Build gate

`npm run check`, `npm run lint`, `npm run test`, `npm run format:check`,
`node scripts/build-showcase.mjs`.

## Test plan

- `SavedServersSection.test.ts`: lists servers and models from a fixture
  config; hidden OpenRouter entry not shown; rename, key change, size edit,
  forget and remove call the right helpers; Remove asks first.
- Manual: with two servers saved, edit a size, switch the active server back
  and forth in Settings → Inference; the edited size is what the form shows.

## Commit

`feat(settings): manage saved inference servers in Settings → Inference`

## Rollback

Revert the PR. The data stays in `remoteServers` and is still used by phases
03–04; only the management UI goes away.
