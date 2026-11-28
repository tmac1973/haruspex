# Phase 07 — Code sessions on another computer offer its saved servers

**Depends on:** 03, 04, 06 · **Enables:** nothing later

## Goal

`models.list` sends the computer's saved servers (non-hidden), with each
model's saved context and vision and the server's key id. The peer picker
(`RemoteModelPicker`) lists them, so a session running elsewhere can switch to
any of that computer's saved models. A peer that predates this phase sends no
`servers`, and the picker shows what it shows today.

## Files touched

- `src/lib/engine/models.ts` — add `servers` to the `models.list` result.
- `src/lib/engine/models.test.ts` — new cases.
- `src/lib/engine/types.ts` — document the `servers` field on the
  `models.list` result type (where `ModelsOp` is described).
- `src/lib/components/code/RemoteModelPicker.svelte` — options from `servers`
  when present.
- `src/lib/components/code/RemoteModelPicker.test.ts` — new.
- `docs/guide/remote-control-api.md` — `models.list` returns `servers`.
- `docs/guide/code.md` — a session on another computer offers its saved
  servers.

## Steps

1. In `dispatchModels('models.list')`, add
   `servers: listServers(inf).map(s => ({ url, name: serverLabel(s), apiKeyId,
   models: Object.entries(s.models).map(([id, f]) => ({ id, contextSize:
   f.contextSize, vision: f.vision })) }))`. Keep `settings`, `profiles` and
   `apiKeys` as they are for older clients.
2. `RemoteModelPicker`: if `list.servers` exists, options are "Its Settings
   model" then one per saved model (`label: modelId`, `detail: name · host`);
   `asModel` sends `{ baseUrl, modelId }` only, because phase 04 resolves key,
   context and vision on the peer from its own saved server. If `servers` is
   absent, keep today's profile-based options.
3. Guide pages.

## Build gate

`npm run check`, `npm run lint`, `npm run test`, `npm run format:check`.

## Test plan

- `models.test.ts`: `models.list` includes saved servers and their models;
  hidden OpenRouter entry excluded; no key values appear, only ids.
- `RemoteModelPicker` test: with `servers` → one option per saved model and the
  chosen model sends only base URL and model id; without `servers` → today's
  options.
- Manual: two dev builds paired over Settings → Remote control; a session on
  the other computer switches to one of its saved MiniMax models and runs.

## Commit

`feat(code): a session on another computer offers that computer's saved servers`

## Rollback

Revert the PR. Clients ignore the extra field; the picker falls back to
profiles.
