# Phase 02 — Add a key from any key picker

**Depends on:** 01 · **Enables:** nothing later depends on it; finishes the
key-picker side of the overview.

## Goal

Every `ApiKeyPicker` gets a last option, "New key…", that opens a small dialog
(name, key). Saving adds the key to the store and selects it in that picker. A
"Manage in Settings → API keys" link under the picker opens the tab from phase
01. All nine places that use the picker get this at once, because they share
the component.

## Files touched

- `src/lib/components/settings/ApiKeyPicker.svelte` — "New key…" option
  (value `__new__`), dialog, link; reload `keys` after an add; header comment
  no longer says "selection-only".
- `src/lib/components/settings/NewApiKeyDialog.svelte` — new: `Modal` with
  name and value fields, the `apiKeyValueWarning` line, Save / Cancel; calls
  `addStoredApiKey(name || 'Untitled', value)` and returns the new id.
- `src/lib/stores/apiKeySecrets.ts` — `addStoredApiKey` returns the new key's
  id (`Promise<string>`).
- `src/lib/components/settings/ApiKeyPicker.test.ts` — new.
- `docs/guide/api-keys.md` — a line on adding a key from any key picker.

## Steps

1. Make `addStoredApiKey` return the id it created; update its callers' types.
2. Build `NewApiKeyDialog.svelte` with the same validation and warning as
   `ApiKeysSection`'s add row (empty value: Save stays enabled and shows
   "Enter a key" under the field).
3. In `ApiKeyPicker`, when the select changes to `__new__`, reset the select to
   the previous value and open the dialog; on save, refresh `keys` and call
   `onSelect(newId)`; on cancel, nothing changes.
4. Under the select, a small link "Manage in Settings → API keys" calling
   `openSettings('apiKeys')` from `stores/settingsNav.svelte.ts`. Inside the
   Settings panel itself this switches tab; elsewhere (job editor, session
   model dialog) it opens the panel on that tab.
5. Guide line in `api-keys.md`.

## Build gate

`npm run check`, `npm run lint`, `npm run test`, `npm run format:check`.

## Test plan

- Unit (`ApiKeyPicker.test.ts`): choosing "New key…" opens the dialog; saving
  calls `addStoredApiKey` and `onSelect` with the new id; cancelling leaves the
  previous selection and calls nothing; the link calls `openSettings('apiKeys')`.
- Manual: from Settings → Image generation and from a job's model fields, add a
  key without leaving the form; it is selected and appears in Settings → API
  keys.

## Commit

`feat(settings): add an API key from any key picker`

## Rollback

Revert the PR. Keys added through the dialog stay in the store and remain
usable from Settings → API keys.
