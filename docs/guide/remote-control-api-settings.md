---
title: Settings and servers from a script
description: Read and change settings, start and stop the local model server and the image engine, and watch the debug log, the inference queue and background tasks through Remote control's HTTP API.
---

# Settings and servers from a script

These are operations for Remote control's HTTP API: send each one as JSON to `POST /api/v1/op`. To connect, and for sessions, chats and jobs, see the `remote-control-api` page. Each operation needs a permission, named below.

## Watch the app

All of these need **Read**.

- `debug.tail`: the debug log's newest lines (`lines`, default 200, at most 2000), or those after `since`, the `next` it answered. `contains` filters them. `window` picks a window's log (`main` by default). Secrets and URL queries are blanked.
- `inference.queue`: who holds a model slot and who waits, per lane.
- `tasks.list`: the background tasks, or one owner's (`chat:<id>`, `code:<id>`). `tasks.get` (`taskId`) reads one. `tasks.cancel` (`taskId`) stops one, with **Drive**.
- `home.cards`: Home's cards, each with `title`, `size` and `payload`.

Events from `GET /api/v1/events`: `task` when a background task changes; `home-card` (`cardId`) when a card changes.

## Start and stop the servers

- `inference.server` (**Read**): the local model server's `status` (`stopped`, `starting`, `ready` or `error`), its `model`, its last `error`, and Settings → Inference's `mode`.
- `inference.start` (**Drive**): **Start Server** in Settings → Inference, with the active model. Local mode only. It answers once the start is under way; read `inference.server` to see it ready.
- `inference.stop` (**Drive**): **Stop Server**, in any mode, answering whether it was running.
- `imageEngine.stop` (**Drive**): stops the bundled image engine and frees its memory. A picture it is drawing fails. The next picture starts it again.

Switching Settings → Inference to Remote with `settings.patch` stops the local model server, as Settings does. Switching to Local doesn't start it: send `inference.start`.

## Read and change settings

Both need **Settings**.

- `settings.get`: every setting, or `keys` for a few. Secrets and MCP args come back blank, URLs without login or query (`redacted` lists them).
- `settings.patch` with `patch`: objects merge key by key, so `{"patch":{"inferenceBackend":{"mode":"remote"}}}` keeps the rest of `inferenceBackend`. Lists are replaced whole. Misspelt names and wrong types are refused.

A patch can't set a secret, the API keys, Settings → Integrations (accounts), Settings → MCP servers, Settings → Remote control or Settings → Guest chat. It can add an image, video or music server or model (`generationServers`, `imageModels`, …) but can't pair one with an API key: a `keyId` only goes with a server it's already saved with. A patch probes an added image or video model. Most changes apply at the next turn.

A change made in Settings from a browser on Remote control shows in the window on this computer at once. A switch between local and remote inference starts or stops the local model server, and a new local model, context size or server option restarts it, after any reply in progress.

Settings → Inference in a browser also lists, downloads and deletes this computer's local models, with download progress, and its Start, Restart and Stop Server act on this computer's server. Settings → Image generation → Bundled engine does the same for the image engine: start and stop it, and download or delete its models and the upscaler. A test generation (image or music) is made on this computer with the model as saved, and ComfyUI model installs go through it too. A music test from a browser needs a llama-toolchest server; test an ace-server in the window. Downloads use Settings → Network's proxy as saved here, and a download keeps going if the browser closes.

OpenRouter's **Test key** and the OpenRouter image and video probes ask OpenRouter from this computer, with the key as saved here, and only for a key Settings pairs with OpenRouter. The key never reaches the browser.

## Lean mode

`app.mode` (**Read**) answers `{"lean":true}` in lean mode, when operations that open or drive a session are refused and only research jobs can be made (see the `lean-mode` page).

## What it doesn't do

- It can't add, change or remove MCP servers: use Settings → MCP servers.
- It can't start the bundled image engine on its own: the first picture that needs it does.
