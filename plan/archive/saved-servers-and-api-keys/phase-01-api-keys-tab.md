# Phase 01 — API keys get their own Settings tab

**Depends on:** nothing · **Enables:** phase 02 (pickers link here), phase 08
(usage shown here)

## Goal

Move the key list out of Settings → Inference into a new Settings → API keys
tab in the Core group, right after Inference. Behaviour of the list does not
change. Every string, error message and guide page that says "Settings →
Inference → API Keys" now says "Settings → API keys". Ships as its own PR.

## Files touched

- `src/lib/components/settings/categories.ts` — add `'apiKeys'` to `Category`.
- `src/lib/components/settings/SettingsPanel.svelte` — rail item
  `{ id: 'apiKeys', label: 'API keys' }` in the Core group after Inference;
  render `ApiKeysSection` when `activeCategory === 'apiKeys'`.
- `src/lib/components/settings/InferenceSection.svelte` — remove both
  `<ApiKeysSection />` uses (remote branch near line 410, local branch near
  line 581) and the import.
- `src/lib/components/settings/ApiKeysSection.svelte` — header comment and the
  section's one-line description: "Keys for remote servers and cloud services;
  each section picks one by name."
- `src/lib/components/settings/ApiKeysSection.test.ts` — unchanged; it tests
  the section on its own, not where it is mounted.
- `src/lib/components/settings/SettingsPanel.test.ts` — the rail lists API keys
  after Inference and opens the section.
- Path strings: `src/lib/openrouterCalls.ts`, `src/lib/engine/sessions.ts`,
  `src/lib/engine/jobs.svelte.ts`, `src/lib/engine/settings.ts` (+ its test),
  `src/lib/image/keys.ts`, `src/lib/generation/entry.ts`,
  `src/lib/inference/descriptor.ts`, `src/lib/stores/apiKeySecrets.missing.test.ts`,
  `MusicSection.svelte`, `UpscalerEntryEditor.svelte`, `ImageEntryEditor.svelte`,
  `SpeechEngineSection.svelte`, `VideoEntryEditor.svelte`,
  `src/lib/components/settings/ApiKeyPicker.svelte` (header comment).
- Guide: new `docs/guide/api-keys.md` (title, description, adding / renaming /
  changing / deleting a key, where keys are kept, what it doesn't do: keys never
  leave this computer). Update the path in `docs/guide/images.md`,
  `music.md`, `video-generation.md`, `search-and-network.md`,
  `troubleshooting.md`, `models.md`; and `docs/image-generation.md`.

## Steps

1. Add `'apiKeys'` to `Category` and the rail entry; render the section.
2. Remove the two `ApiKeysSection` mounts from `InferenceSection.svelte`.
3. `grep -rn "Inference → API Keys\|Inference → API keys" src docs` and replace
   every hit with "Settings → API keys" (keep the leading "Settings → " where
   the string already has it; error messages keep their sentence shape).
4. Write `docs/guide/api-keys.md` (under 6 KB, frontmatter `title` and
   `description`), and update the other guide pages.
5. Showcase: no new card (not a new capability); update any card in
   `docs/showcase/` that names the old path (`grep -rn "API Keys" docs/showcase`),
   then run `node scripts/build-showcase.mjs`.

## Build gate

`npm run check`, `npm run lint`, `npm run test`, `npm run format:check`,
`node scripts/build-showcase.mjs`.

## Test plan

- Unit: `SettingsPanel.test.ts` finds "API keys" right after "Inference" and
  opening it renders the key list.
- Unit: `engine/settings.test.ts` expectations use the new path.
- Manual (`npm run tauri dev`): Settings → Inference (local and remote mode)
  shows no key list; Settings → API keys adds, renames, changes and deletes a
  key; a remote inference backend using that key still answers.

## Commit

`feat(settings): move API keys to their own Settings tab`

## Rollback

Revert the PR. Keys are stored the same way before and after, so nothing needs
migrating back.
