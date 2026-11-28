# Saved remote servers and an API keys tab — Project Overview

Tracks issue #1409.

## Problem

Some OpenAI-compatible servers don't report a context window. MiniMax's
`/v1/models`, for example, lists only `id`, `object`, `created` and `owned_by`.
For those you type the context size by hand, and you type it again every time
you come back to that server. The value is stored separately in each place that
names a model: Settings → Inference, each job, each chain stage, each Code
session. `remoteServerUrls` keeps only URLs, so picking a saved server brings
back neither its key, its model nor its context.

API keys have outgrown their home. The key list sits inside Settings →
Inference (shown in both local and remote mode), but nine sections now pick a
key: inference, OpenRouter, jobs, image, video, music, upscaler, speech and
search. Someone setting up image generation has to know to look under
Inference to add one, and the picker itself can only select, not add.

## Goals

- Remember, per inference server, its name, its API key, and for each model its
  context size and vision support, so a value is entered once.
- Fill the key, context and vision from that memory wherever an inference
  server and model are picked: Settings → Inference, jobs, chain stages, Code
  sessions, and Code sessions on another computer.
- A blank context on a job or Code session means "the saved size for this
  server and model, then the Settings size".
- Manage saved servers in Settings → Inference, replacing the bare Server URL
  list.
- Give API keys their own Settings tab, Core group, right after Inference.
- Show under each key where it is used, and warn with that list before deleting
  a used key.
- Let every key picker add a key inline and link to Settings → API keys.

## Non-goals

- Saved servers for image, video, music or upscaler backends (ComfyUI,
  Lemonade, toolchest instances). Those sections keep their own server entries.
- OpenRouter in the saved-server list. Its catalog already reports context and
  vision, and it keeps its own source in the model pickers.
- A table of known context sizes for cloud models shipped with the app.
- Syncing saved servers or keys between computers. A peer's saved servers are
  read from the peer; nothing is copied.
- Changing how keys are stored (keychain / inline fallback stays as it is).
- Rewriting existing jobs. A job with a typed context keeps it.

## Users & primary flow

The user is anyone running Haruspex against a remote OpenAI-compatible server,
often several of them (a local vLLM box, a cloud API, a Lemonade server).

1. In the Session model dialog, they pick Remote server and choose "MiniMax"
   from the server list. The MiniMax key is filled in.
2. They pick MiniMax-M3.1-Flash. No context is saved yet, so the field is empty.
3. They type the context size and press Save. The size is stored for MiniMax /
   MiniMax-M3.1-Flash.
4. Later, in a job's model fields, they pick MiniMax and the same model. The
   context and key fill in, with a "Saved" tag on the context.
5. Jobs and sessions that leave the context blank use that saved size at run
   time.
6. In Settings → Inference → Saved servers they can rename MiniMax, change its
   key, edit or forget a model's size, or remove the server.
7. In Settings → API keys they see the MiniMax key is used by "Inference, 2
   jobs". Deleting it warns with that list first.

## Constraints

- Tauri 2 + SvelteKit 5 (runes); settings are plain JSON snapshotted by the
  `stores/settings.ts` setters (never a `$state` proxy).
- Settings migrate on load in `stores/settings.ts`; old settings with
  `remoteServerUrls`, `remoteContextSize` and `remoteModelId` must load cleanly.
- Code sessions on other computers speak the `models.list` op in
  `engine/types.ts`; an older peer that doesn't send saved servers must still
  work.
- Keys stay referenced by id (`apiKeyId`); values never leave the computer that
  holds them.
- An automatic probe never overwrites a hand-entered size; only a Probe the user
  presses does.
- UI copy rules: one short sentence per section, detail in tooltips, Settings
  paths named in full.
- User guide pages change in the same PR as what users see (`Guide` check).
- Changed Tauri commands or `#[ts(export)]` structs need
  `./scripts/export-ipc-types.sh`.

## Success criteria

- Typing MiniMax's context once makes it appear, tagged "Saved", in the Session
  model dialog, a job's model fields, a chain stage and Settings → Inference.
- A job saved with a blank context runs with the saved size; changing the saved
  size changes what that job uses on its next run.
- A server that reports its context (vLLM, llama-server, toolchest) fills it
  without typing; an automatic re-probe leaves a hand-entered size alone; a
  pressed Probe replaces it.
- Upgrading keeps every previously saved URL, and the active model keeps its
  context size.
- Settings → API keys exists after Inference; Settings → Inference no longer
  shows the key list.
- Each key shows where it is used; deleting a used key warns with the list.
- Every key picker can add a key without leaving its form.
- A Code session on another computer offers that computer's saved servers and
  models with their sizes; a peer without saved servers still offers its
  Settings model and remote options.
- `npm run check`, `npm run lint`, `npm run test`, `cargo test` pass; the guide
  pages describe the new tab and saved servers.

## Decisions

- **Blank context on a job or session** → the saved size for that server and
  model, then the Settings size.
- **Which servers are saved** → inference servers only; generation backends
  keep their own entries.
- **Where the API keys tab sits** → Core group, right after Inference.
- **Show where a key is used** → yes; deleting a used key warns with the list.
- **Key pickers elsewhere** → keep selection, add a key inline, and link to
  Settings → API keys.
- **Where Saved servers are managed** → Settings → Inference, replacing the
  bare Server URL list.
- **Writing a typed context back** → always, silently; edit or forget it in
  Saved servers.
- **Hand-entered vs probed size** → the hand-entered size wins, unless the user
  presses Probe, which replaces it.
- **Peer Code sessions** → in scope: `models.list` sends the peer's saved
  servers.

Implementation decisions (plan interview):

- **Shipping** → one PR per phase; the API keys tab lands first.
- **A size filled from saved and left as is** → the job or session stores a
  blank, so it follows later edits.
- **A size typed in a job or session form** → written to the saved server;
  the job stores a blank, not its own copy. Vision follows the same rule.
- **"Used by" counts** → Settings sections, saved servers, jobs and chain
  stages, and Code sessions.
- **Adding a key from a picker** → a "New key…" last option opening a small
  dialog; the new key is selected.
- **Picking a different key for a saved server in a form** → updates the
  server's key; one server has one key.
- **A job or session's key** → follows the saved server (new saves store no
  key id); old jobs keep their stored id.
- **Settings → Inference's own key, context and vision fields** → removed
  after migration; read from the active server's saved entry.
- **OpenRouter's key and context** → a hidden saved-server entry, left out of
  the Saved servers list and server pickers.
- **What a form writes back** → only fields the user changed in that edit;
  an existing job's own context, vision and key stay on the job when it is
  re-saved untouched.
- **Migrated sizes and vision** → marked as typed by hand, so automatic
  probes keep them; a pressed Probe replaces them.
- **An old job's inline key vs the server's key** → the job's own key wins.
- **Rollback of the migration** → the removed values are kept untouched in
  `legacyRemote` until the last phase, which ships in a later release.
- **Saved-server storage** → `inferenceBackend.remoteServers` in the settings
  JSON, one entry per normalized URL.
