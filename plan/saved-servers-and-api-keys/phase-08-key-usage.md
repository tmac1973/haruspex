# Phase 08 — Show where each API key is used

**Depends on:** 01, 03, 06 · **Enables:** nothing later; closes #1409 with
the cleanup step

## Goal

Settings → API keys shows, under each key, where it is used: Settings sections,
saved servers, jobs and chain stages, and Code sessions. Deleting a used key
warns with that list first. Comes last because saved servers (03) and jobs
that follow a server's key (06) change what "used" means.

## Files touched

- `src/lib/stores/apiKeyUsage.ts` — new: `keyUsages(id)` and
  `allKeyUsages()`.
- `src/lib/stores/apiKeyUsage.test.ts` — new.
- `src/lib/components/settings/ApiKeysSection.svelte` (+ test) — "Used by"
  line, delete warning.
- `src-tauri/src/db/jobs.rs`, `src-tauri/src/db/code_sessions.rs`,
  `src-tauri/src/db/commands.rs` — new command `api_key_references` returning
  `Vec<ApiKeyReference { kind: "job" | "code_session", id, name, base_url,
  api_key_id }>` (`#[ts(export)]`): jobs from `model_remote_base_url` /
  `model_remote_api_key_id` (chain stages are jobs, so they are covered), Code
  sessions by parsing the `backend` JSON column's `baseUrl` / `apiKeyId`.
  Neither `JobSummary` nor `CodeSessionSummary` carries these today.
- `src-tauri/src/db/tests.rs` — tests for the command.
- `src/lib/stores/apiKeyUsage.ts` calls `invoke('api_key_references')`; run
  `./scripts/export-ipc-types.sh`.
- `src/lib/stores/settings.ts` — drop the `legacyRemote` copy added in phase 03.
- `docs/guide/api-keys.md` — "Used by" and the delete warning.

## Steps

1. `allKeyUsages()` returns `Map<keyId, string[]>` of labels:
   - Settings: each section that holds a key id — image entries, video entries,
     music, upscaler entries, speech engine, search — labelled with its Settings
     path ("Image generation", "Search").
   - Saved servers: the server Settings → Inference has active is labelled
     "Inference"; every other saved server "Server: <serverLabel>";
     OpenRouter's hidden entry "OpenRouter".
   - Jobs and chain stages: a job counts when its own key id matches, or when
     it has no key id and its `model_remote_base_url` is a saved server with
     that key. From `api_key_references`. Collapsed to "N jobs".
   - Code sessions: the same rule over the `code_session` rows. Collapsed to
     "N Code sessions".
2. `ApiKeysSection`: under each key a muted line "Used by: …" (or "Not used");
   computed on mount and after any key change.
3. Delete: if the key has uses, `ConfirmDialog` lists them and says those will
   stop working until another key is picked; otherwise the plain confirm as
   today.
4. Remove `legacyRemote` from settings (and its write in the load path).
5. Guide.

## Build gate

`npm run check`, `npm run lint`, `npm run test`, `npm run format:check`;
from `src-tauri/`: `cargo test`, `cargo clippy -- -D warnings`,
`cargo fmt -- --check`.

## Test plan

- `apiKeyUsage.test.ts`: fixture settings + jobs + sessions → expected labels;
  a job with no key id on a saved server counts toward the server's key; a key
  nothing names → empty.
- `ApiKeysSection` test: "Used by" text; deleting a used key shows the list;
  deleting an unused one shows the plain confirm.
- Manual: a key used by image generation and a saved server shows both;
  deleting it warns.

## Commit

`feat(settings): show where each API key is used and warn before deleting one`

## Rollback

Revert the PR. The usage list is read-only. The only lasting effect is that
the `legacyRemote` copy is gone, so phase 03 can no longer be rolled back by
hand after this phase ships; by then phase 03 has been in use for at least
one release.
