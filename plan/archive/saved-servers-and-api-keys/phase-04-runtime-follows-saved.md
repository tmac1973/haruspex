# Phase 04 — Jobs, chain stages and Code sessions follow the saved server

**Depends on:** 03 · **Enables:** 06 (forms can store blanks), 07

## Goal

At run time, a job, chain stage or Code session that names a remote server
and model but leaves context, vision or key blank takes them from that saved
server: context and vision from the model's saved facts, then the Settings
value as today; the key from the server (a job's key has never fallen back to
the Settings key, and still doesn't). Values a job stores itself still win.
Existing jobs with blanks do change: after phase 03's migration, a job with a
blank context or vision on a server and model that has saved facts gets those
instead of the Settings value, and a job with no key on a saved server gets
that server's key. That is the overview's decision for blanks.

## Files touched

- `src/lib/inference/descriptor.ts` — `resolveOverrideDescriptor`.
- `src/lib/inference/descriptor.test.ts` — new cases.
- `src/lib/agent/jobs/jobBackend.ts` — map a stored `0` or `''` context, key
  id or model id to `undefined`, so only real values reach the override.
- `src/lib/engine/sessions.ts` — `backendOf` accepts a model with no key id
  when the server is saved (it already does; update the error text that tells
  a peer to "send apiKeyId": a key id is now optional when the server has one).
- `src/lib/agent/jobs/runner.svelte.ts` — `describeModel` / environment report
  the resolved context (it reads the descriptor, so verify only).
- Guide: `docs/guide/jobs.md`, in the part on a job's own model — a blank
  context uses the saved size for that server and model, then Settings.

## Steps

1. In `resolveOverrideDescriptor`, after `base` is normalized, read
   `facts = modelFacts(settings.inferenceBackend, base, modelId)` and
   `server = findServer(settings.inferenceBackend, base)`.
2. Context: `override.contextSize > 0` → that; else `facts?.contextSize` →
   that; else `globalContextSize(settings)`.
3. Vision: `override.visionSupported` (boolean) → that; else `facts?.vision`
   (boolean) → that; else `globalVision(settings)`.
4. Key: `override.apiKeyId` → that; else the legacy inline `override.apiKey`
   (a job's own value still wins); else `server?.apiKeyId`. `apiKeyError`
   follows the same order, so a deleted server key reports the same
   missing-key error as today.
5. `calibrationKey` unchanged.
6. Guide sentence.

## Build gate

`npm run check`, `npm run lint`, `npm run test`, `npm run format:check`.

## Test plan

- `descriptor.test.ts`: override with blank context + saved facts → saved
  size; with a typed context → the typed size; no saved facts → Settings size;
  same three for vision; key from the server when the override has none; an
  override key id and a legacy inline key both beat the server's; a server key id pointing at a deleted key
  gives the missing-key error.
- Jobs runner tests that build descriptors still pass unchanged.
- Manual: a job on MiniMax with a blank context, with a saved size for that
  model, reports that size in its run stats.

## Commit

`feat(jobs): a blank context, vision or key follows the saved server`

## Rollback

Revert the PR. Jobs that store their own values are unaffected either way;
jobs saved with blanks fall back to the Settings size, as before this work.
Safe to revert while phase 03 stays.
