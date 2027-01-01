# Haruspex

Private local AI desktop app — Tauri 2.x + SvelteKit 5 + llama.cpp sidecar.

## Tech Stack

- **Frontend**: SvelteKit 5 (Svelte 5 runes, TypeScript, static adapter for SPA)
- **Backend**: Tauri 2.x (Rust) + headless `haruspex-core` workspace crate (`src-tauri/crates/haruspex-core/`) owning SQLite (`db` + `app_settings`), `EventBus`, model catalog, inference client, agent loop, native tools, chat/shell/code turn orchestrators, the job runner and scheduler (it runs every job type; the window only shows runs, `src/lib/agent/jobs/runner.svelte.ts`), and unified Owner/Guest/Peer HTTP+SSE API. Services that implement core's traits on the operating system (the secret store, web search and page fetching, email (with Research by email's inbox watchers, `email::watch`, over an `EmailWatchHost`), the MCP supervisor, its tool bridge, installer and updates (`mcp::install`, over an `InstallEnv` the app builds with `install_env(app)`) and auto-start (`mcp::autostart`), terminals (`shell`, reporting through a `ShellIo` sink), the owner API's HTTPS server with its certificate, paired devices, pairing codes and trust list (`owner::{server, tls, clients, pairing, trust}`), the files it serves and keeps (`owner::media` over the image and audio caches, notebook files, saved voices and staged transfers), spawning sidecars so they die with the app and their shared lifecycle (`sidecar_process`, `sidecar_util`; no Tauri shell plugin), llama-server (`server`, reaching the app's window, folders and models through a `LlamaHost`), the bundled image engine and its model catalogue (`image_engine`, `image_models`), the file tools (`fs_tools`: reading and writing documents, PDFs and sheets in a working folder; the window's editor and the commands that take raw bodies stay in the app), the video tools (`video`: probing, cutting, projects, transcripts and their whisper lease, and what the video commands do in `video::ops`) and the background task registry (`tasks`), the clients for the image and music servers the user runs (`comfy`, `comfy_models`, `lemonade`, `toolchest`, `ace`) and the speech server (`speech_server`), the media caches' storing and reading (`audio_cache::store`, `image_cache::store`), the speech sidecars (`whisper`, koko as `tts::KokoServer`, and Pocket TTS, leased for a voice, as `pocket_tts::PocketTts`; playback on the speakers stays in the app), what hears voice input (`stt::SpeechToText`, leased for a model and a language over a `SpeechHost`), speech made into the audio cache and paced (`tts`), splitting speech into phrases, resampling, the echo canceller, the turn detector and the conversation engine (`voice`; try it in a room with the `echo_check` example; the app's `voice_conversation` runs it on this computer's microphone and speakers), saved voices (`voices`), saving cached pictures and sounds into the working folder and importing sounds (`media_files`), the generation and video host tools a turn with no window runs (`host_tools::media`, over a `MediaHost` the app builds with `host_tools::media::media_host(app)`), the office writers on the bundled Node (`host_tools::office`), PDF pages (`host_tools::pdf_pages`) and `check_3d` in a headless browser (`host_tools::check3d`; the main window's judge stays in the app), calendars and contacts (`dav`), and cameras (`camera`; the watchers run on a `camera::watcher::WatcherHost`), the model catalogue and downloads (`models`, a `ModelManager` built with `new_in(data_dir, bus)`), memory and its embedder (`memory`), the hardware probe (`hardware`), the app log (`app_log`), diagnostics and model feedback (`feedback`, `agent_feedback`), the inference probe (`inference`) and reranking (`rerank`), notebook backups (`notebook_files::backup`), what each start clears away for a user (`housekeeping`), and the owner API's host commands for a browser (`owner::host_rpc`, with skills and a repo's instructions in `owner::skills_rpc`, run over a `HostRpcEnv` the app builds from its managed state as `owner::host_rpc::AppEnv`), the owner API's state and its one server for Remote control and guest chat (`owner::api`: `OwnerApi` and `reconcile`, over an `OwnerHost` the app implements as `owner::AppOwnerHost`), browser speech (`owner::speech`) and spoken conversations over `/api/v1/voice` (`owner::voice`, core's `http_api::voice` with the engine behind it), a Code session's git, file checkpoints, folder leases and notices, job and subtask worktrees, and a session's pull request with its watcher (`code::github_pr`; the app's `AppSink` tells the window) (`code`, with `code::write_host::OsCodeWriteHost` for core's Code turns), `run_command` and its background processes (`command_run`, with `host_tools::command`'s `OsCommandHost`), the `HostToolBridge` core calls for all of these (`host_tools::bridge::HostTools`, with its schemas, calendar and camera tools, interactive shell tools and `command_output`/`command_stop`), the operating-system sandbox `run_command` and Python run in (`command_sandbox`, with `python_container` for Windows' AppContainers; a binary that uses it calls `command_sandbox::run_helper_if_asked()` first in `main`), the skills Haruspex ships (`skills::shipped`, seeded with `skills::seed_shipped_in(data_dir)`; services' `build.rs` compiles in `resources/skills/`), the media bundle's environment, which GPU WebKitGTK draws on when there are two (`webkit_gpu`, Linux), the orphan registry, bundled-runtime lookup, and the leaf `env_util`, `net_util`, `process_util`, `command_scope`, `links` and `loopback`) move into the Tauri-free `haruspex-services` crate (`src-tauri/crates/haruspex-services/`), with plain constructors; the app re-exports each under its old path. The `haruspex-server` binary (`src-tauri/crates/haruspex-server/`, see `docs/server.md`) builds the same core and services with no window and serves the browser client; the release workflow packs it with its sidecars and the web client into a Linux tarball (`scripts/package-server.sh`, with a systemd unit in the crate's `packaging/`).
- **LLM Inference**: llama-server sidecar (port 8765, OpenAI-compatible API)
- **Speech-to-Text**: voice input is heard by Cohere Transcribe 2.0 Nano on a second llama-server
  (port 8769, CPU, services' `stt.rs`), or by whisper large-v3-turbo when Settings → Audio picks it;
  whisper-server (whisper.cpp) also hears video, cameras and saved voices
- **Text-to-Speech**: koko sidecar (port 3001, Kokoros OpenAI-compatible API). Conversations
  speak with Kyutai's Pocket TTS (port 3002, CPU, services' `pocket_tts.rs`), in a preset voice or
  a copy of a saved one, and with Kokoro when it can't run (`voice::synth`)
- **Image generation**: ComfyUI (a server the user runs), the bundled
  sd-server sidecar (port 8767, stable-diffusion.cpp), a Lemonade server's
  sd-cpp recipe (the user runs it; `lemonade.rs`), or a llama-toolchest
  server's image instances (`toolchest.rs`). Off by default; nothing
  starts until Settings → Image generation selects one. See `docs/image-generation.md`.
- **Music generation**: a llama-toolchest server's ACE-Step instances
  (`src/lib/music/`). Off by default (Settings → Music generation). Songs are kept in
  the audio cache (`audio_cache/`, `haruspex-audio:`), since toolchest
  deletes them after a day.
- **Integrations**: MCP servers (stdio + streamable HTTP), IMAP email, CalDAV/CardDAV, screen capture
- **Default model**: Qwen 3.5 9B (Q4_K_M, ~5.7 GB)
- **Image models**: Ming-Image 0.2 Design (MIT; the default, ComfyUI) and
  Qwen-Image-2.1 (non-commercial), installed into the user's ComfyUI from
  Settings → Image generation (`comfy_models.rs`); the bundled engine runs the same two
  as GGUF (services' `image_models.rs`, Ming converted by us and hosted on Hugging Face),
  downloaded to `models/image/<id>/`, or installed on a Lemonade server.
  Licence and commercial use are first-class fields in both

## Dev Setup

```bash
# First time: builds all sidecars and downloads models
./scripts/dev-setup.sh

# Install git hooks (pre-commit formatting check)
./scripts/install-hooks.sh

# Run the app
GDK_BACKEND=x11 npm run tauri dev

# Rebuild sidecars only (skips models)
./scripts/dev-setup.sh --skip-models

# Re-download models only (skips builds)
./scripts/dev-setup.sh --skip-build
```

### Sidecar binaries (in src-tauri/binaries/)

Every one is named `haruspex-<tool>-{triple}`. The deb and rpm bundlers install
each `externalBin` into `/usr/bin` under its stem with the triple stripped, and
rpm fails the whole transaction when two packages claim one path — so an
unprefixed `node`, `uv`, `ruff`, `llama-server` or `koko` is an app that will
not install on a machine that has the distro's package of the same name. A test
in `runtimes.rs` guards the rule. The one thing it costs is covered by
`runtimes::node_shim_dir`: npm hands a lifecycle script a `PATH` and lets it
call plain `node`, so we link one into the app's data directory.

| Binary | Source | GPU | Purpose |
|---|---|---|---|
| `haruspex-llama-server-{triple}` | llama.cpp | Vulkan | LLM inference, voice input (on the CPU) |
| `haruspex-whisper-server-{triple}` | whisper.cpp | Vulkan | Speech-to-text for video, cameras and other languages |
| `haruspex-koko-{triple}` | Kokoros | CPU | Text-to-speech |
| `haruspex-pocket-tts-{triple}` | Kyutai's Pocket TTS | CPU | The voice of conversations |
| `haruspex-node-{triple}` | nodejs.org | — | Runs npm-packaged MCP servers |
| `haruspex-uv-{triple}` | astral-sh/uv | — | Runs PyPI-packaged MCP servers |
| `haruspex-sd-server-{triple}` | stable-diffusion.cpp | Vulkan / Metal | Local image generation |
| `haruspex-ffmpeg-{triple}` | FFmpeg (GPL, with x264) | — | Video tools, cameras |
| `haruspex-ffprobe-{triple}` | FFmpeg (GPL, with x264) | — | Video tools, cameras |
| `haruspex-melt-{triple}` | MLT, with Qt for qtblend | — | Renders Shotcut and Kdenlive projects |

`sd-server` is DOWNLOADED on macOS and Windows and BUILT on Linux, both by
`./scripts/fetch-sdcpp.sh`: upstream's Linux binary needs a newer glibc than
the one we build the app against. It is started with a per-run key in a file
(`--api-key-file`), and every request to it goes through Rust. Its shared
libraries live in `binaries/sd-libs/`, apart from `binaries/libs/`, because it
carries its own ggml whose sonames collide with llama.cpp's; see
`docs/image-generation.md`.

`ffmpeg`, `ffprobe` and `melt` are the media bundle, DOWNLOADED from this repo's
`media-<tag>` release by `./scripts/fetch-media.sh` (checked against its
`SHA256SUMS`). That release is built by the `Build media tools` workflow
(`scripts/build-media.sh`): shared libav* (a GPL build with x264, dav1d for
AV1, and libvpx and Opus for WebM; nothing nonfree), MLT with only the
modules Shotcut and Kdenlive projects use, and a cut-down Qt 6 for melt's
`qtblend`. The versions are in
`scripts/media-versions.sh`; run the workflow when one changes, before an app
release. The libraries, MLT's modules and Qt's plugins live in
`binaries/media/`, apart from `binaries/libs/`, and services' `media_env.rs`
gives every spawn of a bundled tool their paths (`video::prepare_child`); a
system ffmpeg never gets them. When the fetch is skipped, `dev-setup.sh` leaves
placeholders and the app uses ffmpeg and melt on PATH.

`pocket-tts` is DOWNLOADED by `./scripts/fetch-pocket-tts.sh`, which checks it
against the SHA-256 in that script: change them with `POCKET_TTS_VERSION`.

`node` and `uv` are bundled so a user never needs a terminal to install an MCP
server. They are fetched by `./scripts/fetch-node.sh` and `./scripts/fetch-uv.sh`;
npm ships alongside node under `src-tauri/binaries/node-modules/`. CI creates
stub files for all of them because `tauri-build` validates every `externalBin`
path at compile time.

Binaries and `.so` files are gitignored. Run `./scripts/link-sidecar-libs.sh` to symlink them to `target/debug/` for dev mode.

On KDE Plasma, run `./scripts/kwin-dev-desktop-entry.sh` once per checkout so the
camera button's Window… can click a window in a dev build: KWin only lets an
executable that a `.desktop` file vouches for use its screenshot interface (the
deb and rpm ship `src-tauri/linux/main.desktop`). Without it Window… falls back
to Region….

### Localhost ports

| Port | What |
|---|---|
| 1420 | SvelteKit dev server |
| 3001 | koko (TTS) |
| 3002 | Pocket TTS, while a conversation speaks with it |
| 8765 | llama-server |
| 8766 | whisper-server, when it hears this computer's microphone |
| 8767 | sd-server, when the bundled image engine is running |
| 8768 | whisper-server for the video tools, while they transcribe |
| 8769 | llama-server with Cohere's Nano, while voice input is used |
| 9876 | Blender, when its companion addon is running |
| 9080 | Godot's editor bridge, when its addon is enabled |

The last two are **not ours** — they belong to the third-party app an MCP
companion server bridges to. Haruspex only probes them (see
`integrations/mcp/companion.rs`), and the proxy config never applies to
loopback.

## Build Commands

```bash
npm run dev          # SvelteKit dev server (port 1420)
npm run build        # Build unified SvelteKit SPA (Desktop + Remote Control, served from build/)
npm run check        # TypeScript / Svelte type checking
npm run lint         # ESLint
npm run format       # Prettier format
npm run format:check # Prettier check
npm run test         # Vitest (run once)
npm run test:watch   # Vitest (watch mode)
npm run tauri dev    # Full Tauri dev (frontend + Rust)
npm run tauri build  # Production build

# Rust (from src-tauri/)
cargo test           # Rust unit tests
cargo clippy         # Rust lints
cargo fmt -- --check # Rust format check
```

## Conventions

- SvelteKit SPA mode (SSR disabled, static adapter with `fallback: 'index.html'`)
- Svelte 5 runes mode everywhere
- Imports from `src/lib` use `#lib/...` (package.json `imports`) with the file's
  extension: `#lib/stores/settings.ts`, `#lib/components/Foo.svelte`. Vite resolves
  an extensionless `#lib/stores/chat` to the `chat/` folder, not `chat.svelte.ts`.
  Lint enforces it in `src/lib` (tests may import a sibling as `./foo`).
- File names: camelCase (`coreDriver.ts`). Tool modules in `agent/tools/` are
  kebab-case after the tools they register (`fs-write.ts` → `fs_write_*`);
  every other module there is `_camelCase` (`_helpers.ts`), bar `index`,
  `registry` and `types`. Lint enforces it.
  A second test file for one source is `foo.<aspect>.test.ts`.
- A test for `foo.svelte.ts` is `foo.svelte.test.ts` only when the test itself
  uses runes (`$state`, `$effect.root`, …) and needs the Svelte compiler;
  otherwise `foo.test.ts`.
- Tabs for indentation, single quotes, no trailing commas (Prettier)
- Rust: 4-space indent, 100 char line width
- Tests co-located with source: `foo.ts` → `foo.test.ts`
- Logging: `console.warn` / `console.error` (both reach the debug log through
  `forwardConsoleToDebugLog`) or `logDebug`; lint refuses `console.log`. Pass a
  URL through `urlForReport` first. Fire-and-forget promises take `void`
  (and a `.catch` too when the callee can reject); lint enforces both.
- Sidecar pattern: long-running processes as HTTP servers on localhost
- UI copy: one short sentence per section, no exposition and no sales language.
  Extra detail belongs in a `title` tooltip. Always name the settings path
  ("Settings → Network") rather than describing where to look.
- Settings are plain JSON. Anything handed to a `stores/settings.ts` setter is
  snapshotted — never store a `$state` proxy, or `structuredClone` of the
  settings blob throws and wedges the panel.
- Changing a Tauri command or a `#[ts(export)]` struct means running
  `./scripts/export-ipc-types.sh`, or CI fails on drift.
- Call Rust through the typed `rpc.*` wrappers in `src/lib/ipc/rpc.ts`: add a
  new command to `typed_commands!` in `src-tauri/src/rpc_manifest.rs` and run
  `./scripts/export-ipc-types.sh`. Raw `invoke()` is legacy. `check-ipc.mjs`
  holds the count to `RAW_INVOKE_LIMIT`, which may only fall; lower it when
  you remove calls. Existing raw calls use a literal when the command is
  fixed and `IPC.command_name` when it's chosen at runtime. A typed wrapper
  works in a browser only for a command core's `http_api/rpc_dispatch.rs`
  handles.
- New commands are named domain-first (`image_engine_stop`, not
  `stop_image_engine`); some older ones (`get_*`, `clear_*`) predate that and
  stay.

## Outstanding work

Open work lives in GitHub issues, not in session notes. Before ending a
session, file anything left undone (follow-ups, hand tests, the user's own
pending steps) with `gh issue create`, grouping related items into one issue
with a checklist rather than one issue each, and add to an existing open issue
when it already covers the area. Check `gh issue list` at the start of a
session to see what's pending, and close an issue (or tick its box) in the PR
that finishes it.

## User guide

`docs/guide/` is the user guide: compiled into the app, where the model reads
it through `haruspex_docs` to answer questions about Haruspex, and published
on the website. It has to describe the app as it is on `main`. The website
carries two copies (`scripts/build-site.mjs`): `/guide/` from the latest
published release's tag, and `/next/guide/` from `main`. Publishing a
release moves `/guide/` to it.

- A change users can see (a setting, a tool, a job type, a slash command, a
  shortcut, a shipped skill, or different behaviour) updates its page in the
  same PR, and the PR body names the page. The `Guide` check
  (`scripts/guide-check.mjs`) fails a PR that touches those paths without
  touching `docs/guide/`; label it `no-docs` when nothing a user sees changed.
- Keyboard shortcuts live in `src/lib/shortcuts.ts`; the `shortcuts` page
  writes each key exactly as that list does, and a test holds them together.
- A new thing users can do (a feature, tool, job type, integration or
  shipped skill) also gets an example in `docs/showcase/` ("Things you can
  do" on the website), in the same PR: a card under its subject's page, or a
  new subject added to `ORDER` in `scripts/build-showcase.mjs`. A changed
  setting or flow updates the cards that name it. The card format is at the
  top of that script; `node scripts/build-showcase.mjs` checks it.
- A new page goes in one of the `GROUPS` in `scripts/build-guide.mjs`, which
  sort the pages on the website; a test fails until it does.
- Writing: headings say what the user wants to do; Settings paths in full
  ("Settings → Shell → Memory limit"); plain words, no marketing; say what it
  doesn't do as well. Each page stands alone, since the model reads one at a
  time: point at others by name ("see the `skills` page"). Every page has
  `title` and `description` frontmatter, and stays under 6 KB.
