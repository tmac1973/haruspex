# Phase 03 — Saved-server store, migration, and one source for Settings

**Depends on:** nothing in code; ships after 01 and 02 (one PR per phase, in
order) · **Enables:** 04, 05, 06, 07, 08

## Goal

Introduce `inferenceBackend.remoteServers: SavedServer[]` and make it the only
place Settings keeps a remote server's key, and each model's context size and
vision. Migrate old settings into it and remove `remoteServerUrls`,
`remoteApiKeyId`, `remoteContextSize` and `remoteVisionSupported` (from
`InferenceBackendConfig` and from `RemoteProfile`). Settings → Inference and
the OpenRouter form look the same after this phase; they read and write through
the new helpers. Jobs and sessions are untouched (phase 04).

## Files touched

- `src/lib/stores/settings.ts` — types, defaults, migration, removal of the four
  fields from `InferenceBackendConfig` and `RemoteProfile`.
- `src/lib/stores/savedServers.ts` — new: key normalization and all reads and
  writes.
- `src/lib/stores/savedServers.test.ts` — new.
- `src/lib/stores/settings.migration.test.ts` — new: migration cases.
- `src/lib/stores/remoteProfiles.ts` (+ test) — profiles carry only
  `remoteBaseUrl`, `remoteModelId`, `remoteBackendKind`, `remoteEngine`,
  `remoteSampling`, `remoteReasoning`, `remoteParallel`,
  `allowParallelInference`, `remoteApiKey` (legacy inline).
- `src/lib/inference/descriptor.ts` — `globalContextSize`, `globalVision` and
  the Settings remote key read the active server's saved entry.
- `src/lib/components/InferenceBackendForm.svelte` — URL list from
  `listServers()`; key picker, context and vision fields read and write the
  saved entry for (`remoteBaseUrl`, `remoteModelId`).
- `src/lib/components/settings/OpenRouterForm.svelte` — key and context through
  the hidden OpenRouter entry.
- Other readers of the removed fields: `src/lib/feedback.ts`,
  `src/lib/engine/models.ts`, `src/lib/stores/apiKeySecrets.ts`,
  `src/lib/inference/remoteModelCheck.ts`, `src/lib/image/openrouter/backend.ts`,
  `src/lib/toolchest/detect.ts`, `src/lib/components/settings/CamerasSection.svelte`,
  `src/lib/components/jobs/JobModelFields.svelte` (server list only),
  `src/lib/e2e/driveHooks.ts`.
- Scripts that write settings: `scripts/model-eval.mjs`, `scripts/drive/app.mjs`.

## Steps

1. Types in `settings.ts`:
   ```ts
   export interface SavedModelFacts {
   	contextSize: number | null;
   	contextSource: 'probe' | 'manual' | null;
   	vision: boolean | null;
   	visionSource: 'probe' | 'manual' | null;
   	updatedAt: number;
   }
   export interface SavedServer {
   	url: string; // normalized, see serverKey
   	name: string; // '' = show the host
   	apiKeyId: string | null;
   	hidden: boolean; // true only for OpenRouter's entry
   	models: Record<string, SavedModelFacts>;
   }
   ```
   `inferenceBackend.remoteServers: SavedServer[]`, default `[]`.
   `inferenceBackend.legacyRemote?: { remoteServerUrls, remoteApiKeyId,
   remoteContextSize, remoteVisionSupported, remoteProfiles }`: the removed
   values as they were on first migration, kept only for a manual rollback.
   Nothing reads it. Phase 08 removes it.
2. `savedServers.ts`, all pure over a config plus setters that go through
   `updateSettings` (snapshotted plain objects, never `$state` proxies):
   - `serverKey(url)`: trim, lowercase scheme and host, strip trailing `/` and
     a trailing `/v1`. Same rule as the Rust `normalize_base_url`.
   - `listServers(cfg, { includeHidden })`, `findServer(cfg, url)`,
     `serverLabel(s)` (name, else host).
   - `modelFacts(cfg, url, modelId)`.
   - `upsertServer(url, patch)`, `removeServer(url)`, `renameServer(url, name)`,
     `setServerKey(url, apiKeyId)`.
   - `recordFacts(url, modelId, facts, how)` with `how` one of `'auto-probe'`,
     `'pressed-probe'`, `'manual'`. Sources written: both probe kinds
     store `'probe'`, `'manual'` stores `'manual'`. Rule: `'auto-probe'` writes
     a field only when its source is not `'manual'`; `'pressed-probe'` and
     `'manual'` always write. A null value from a probe never clears a saved
     value.
   - `forgetModel(url, modelId)`.
3. Migration in the settings load path (after the existing inline-key
   migration, so `remoteApiKeyId` is already set). It runs whenever any legacy
   field is present, so older scripts that write them keep working:
   - Each URL in `remoteServerUrls` (and `remoteBaseUrl` if missing) → a server.
   - The active server gets `apiKeyId = remoteApiKeyId` and, when
     `remoteModelId` is set, `models[remoteModelId] = { contextSize:
     remoteContextSize, contextSource: remoteContextSize ? 'manual' : null,
     vision: remoteVisionSupported, visionSource: typeof
     remoteVisionSupported === 'boolean' ? 'manual' : null }`.
   - Every migrated size and vision value is marked `'manual'`, even one a
     probe filled originally: the old settings don't record which, and
     `'manual'` keeps exactly the value the user had. A pressed Probe
     replaces it.
   - The same for `remoteProfiles.generic` and `remoteProfiles.openrouter`; the
     OpenRouter one (`OPENROUTER_BASE_URL`) gets `hidden: true`.
   - Merge by `serverKey`; an existing entry's manual values win over legacy
     ones. On the first migration (no `legacyRemote` yet) copy the four
     fields and both profiles' copies into `legacyRemote`. Then delete the
     four fields from the config and both profiles.
4. `descriptor.ts`: `globalContextSize` = active server's saved context for
   `remoteModelId` when in remote mode, else `settings.contextSize`;
   `globalVision` likewise; the Settings remote key = the active server's
   `apiKeyId` (legacy inline `remoteApiKey` still the fallback).
5. `InferenceBackendForm.svelte`: the Server URL list comes from
   `listServers(cfg)`; Add/remove call `upsertServer`/`removeServer`; the key
   picker calls `setServerKey`; a typed context or vision calls
   `recordFacts(…, 'manual')`; the form-open probe records `'auto-probe'`, the
   Probe button `'pressed-probe'`.
6. `OpenRouterForm.svelte`: the same against the hidden OpenRouter entry; the
   catalog's context records `'auto-probe'`.
7. `remoteProfiles.ts`: drop the four fields from `profileOf`/`freshProfile`;
   `freshProfile` for generic picks the first `listServers` URL.
8. Update the remaining readers listed above to `findServer`/`modelFacts`/
   `listServers`. `engine/models.ts`'s `profileOut` reads key and context from
   the saved entry (its wire shape doesn't change in this phase).
9. `scripts/model-eval.mjs`, `scripts/drive/app.mjs`: write `remoteServers`
   directly (the migration still accepts the old fields).
10. No Rust types change in this phase, so `export-ipc-types.sh` is not run.

## Build gate

`npm run check`, `npm run lint`, `npm run test`, `npm run format:check`.

## Test plan

- `savedServers.test.ts`: `serverKey` cases (`/v1`, trailing slash, case);
  `recordFacts` precedence table (auto-probe vs manual vs pressed-probe; null
  probe values); forget, rename, remove.
- Migration tests: old config with URLs, active key, context and vision →
  servers with the right entries and the four fields gone; generic and
  OpenRouter profiles migrate, OpenRouter hidden; a second load is a no-op;
  a config that has both `remoteServers` and legacy fields merges with manual
  values kept.
- `descriptor` tests: remote-mode context and vision come from the saved entry;
  falls back to `contextSize` when none.
- Existing `remoteProfiles`, `InferenceBackendForm`, `OpenRouterForm`,
  `remoteModelCheck` tests updated and passing.
- Manual: upgrade a dev profile that has a remote server with a typed context;
  Settings → Inference shows the same URL, key and context; chat uses it.

## Commit

`refactor(inference): keep each remote server's key, context and vision in one saved-server list`

## Rollback

Revert the PR. The migration removes the legacy fields, so a reverted build
sees no remote key, context or vision for the active server. Restore by
copying the values in `inferenceBackend.legacyRemote` back into place in the
settings file (`webview-store.json`); the reverted build ignores the unknown
`remoteServers` and `legacyRemote` fields. `legacyRemote` stays until phase
08, which ships in a later app release than phase 03.
