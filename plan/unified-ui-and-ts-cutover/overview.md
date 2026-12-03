# Unified SvelteKit UI, Desktop Cutover & Host Python Sandbox — Project Overview

## Problem

Although `haruspex-core` (`0.3.0`) now implements the complete Rust agent loop, native tools, Chat/Shell/Code turn orchestrators, all 13 job pipelines, SQLite settings, `EventBus`, and a unified Owner/Guest/Peer Axum HTTP+SSE API, the Desktop SvelteKit frontend still executes turns and jobs through the legacy TypeScript agent loop (`src/lib/agent/loop.ts`), TS job pipelines (`src/lib/agent/jobs/types/*/pipeline.ts`), and the WebView-as-Server relay (`src/lib/engine/`, `src/lib/remote/driver.ts`, `src-tauri/src/engine/`, `src-tauri/src/remote/relay.rs`).

Maintaining two parallel execution paths creates drift, bloats the frontend bundle, and forces Haruspex to maintain three separate UIs: the Desktop SvelteKit app (`src/routes/`), the Owner remote web app (`src/web/`), and the vanilla HTML/JS Guest client (`src-tauri/src/remote/client/`). In addition, `run_python` still depends on a browser-only Pyodide WASM worker (`src/lib/sandbox/`, `static/pyodide/`), preventing Python execution in headless tray mode and remote browser sessions.

## Goals

- Cut over every Desktop SvelteKit feature (Chat, Code, Shell, Jobs, Home, Notebooks, Settings, Models, Peers) to call `haruspex-core` exclusively through a transport-abstracted typed `rpc.*` + `EventBus` layer.
- Replace Pyodide WASM everywhere with a host-side sandboxed Python runner powered by the already-bundled `haruspex-uv-{triple}` binary so `run_python` works identically in Desktop, headless tray, and remote browser turns, and delete Pyodide (`src/lib/sandbox/`, `static/pyodide/`, `make ensure-pyodide`).
- Serve the **single normal SvelteKit SPA** (`build/`) over `haruspex-core`'s HTTP/SSE server for Desktop, Remote Owner (full feature parity with responsive mobile layout and graceful fallbacks for desktop-only OS actions), and Remote Guest (single-conversation scoped Chat view enforced by Rust `403` and role-filtered SSE).
- Delete all now-obsolete legacy code: the TS agent loop (`src/lib/agent/loop*`, parser/budget/compaction/systemPrompt/memory execution), TS job pipelines, `src/lib/engine/`, `src/lib/remote/driver.ts`, `src/web/`, `src-tauri/src/engine/`, `src-tauri/src/remote/relay.rs`, and `src-tauri/src/remote/client/`.
- Keep CI 100% green on every PR by migrating unit tests to mock typed `rpc.*` + `EventBus`, pruning tests for deleted legacy internals, and adding Playwright browser E2E coverage for unified Owner and Guest remote modes.

## Non-goals

- Building a standalone `haruspex-server` headless binary or Docker deployment image (that becomes a straightforward follow-up milestone once this plan completes).
- Adding multi-conversation Guest workspaces or multi-tenant user accounts (Guests remain scoped to a single conversation per invite token).
- Porting desktop-only OS tools (`capture_screen`, client-side DOCX/PPTX/ODT/PDF builders) to headless Linux/remote servers (these remain Desktop-only and are omitted from the tool list on headless/remote turns).
- Changing the SQLite schema or `0.2.x` → `0.3.x` settings migration format.

## Users & primary flow

1. **Desktop Owner:** Opens the Tauri Desktop app. The SvelteKit UI uses the Tauri transport adapter (`invoke()` + `listen('core-event')`) under `rpc.ts`. Chat, Code, Shell, Jobs, and `run_python` (via host-side sandboxed `uv` Python) all execute in `haruspex-core`. Closing the window in tray mode destroys the WebView cleanly while `haruspex-core`, scheduled jobs, and remote access keep running.
2. **Remote Owner (phone or another computer):** Opens the host's LAN/tailnet URL in any modern browser and authenticates with their Owner token/session cookie. The host serves the **exact same SvelteKit SPA** (`build/`), which detects browser mode and selects the HTTP+SSE transport adapter (`fetch('/api/v1/...')` + `EventSource('/api/v1/events')`). The Owner has full feature parity across Chat, Code, Shell, Jobs, Home, Notebooks, Settings, and Models, with custom media URLs routed to `/api/v1/media/...` and desktop-only OS actions (native dialogs, multi-window popouts, tray settings) gracefully hidden or adapted.
3. **Remote Guest:** Opens a Guest invite link in a browser. The same SvelteKit SPA queries `GET /api/v1/session`, receives `Role::Guest { conversation_id, allowed_tools }`, hides all navigation/tabs/settings, and opens directly into the single scoped Chat conversation with live streaming, attachments, and `ask_user_question` prompt cards. Rust enforces `403 Forbidden` on every out-of-scope endpoint and filters SSE strictly to that conversation.

## Constraints

- **Headless `haruspex-core` invariant:** `src-tauri/crates/haruspex-core/` must maintain zero `tauri` dependency (`cargo check -p haruspex-core`) and zero Rust module cycles (`node scripts/check-rust-cycles.mjs`, `db` pure leaf).
- **IPC contract discipline:** Never hand-edit `src/lib/ipc/commands.ts`, `src/lib/ipc/rpc.ts`, or `src/lib/ipc/gen/*.ts`; regenerate via `scripts/export-ipc-types.sh`.
- **Cross-platform support:** Linux (Wayland/X11), macOS, and Windows (`#[cfg(windows)]` verified via `windows-ci` label).
- **Security & sandboxing:** Host-side `uv` Python execution must run inside the existing OS command sandbox (`command_sandbox` / isolated working directory, environment scrubbing, secret redaction, timeout/output caps, and network policy enforcement) — never unsandboxed arbitrary host execution.
- **Per-PR green CI:** Every phase PR must pass `make check`, `check-rust-cycles.mjs`, `check-ipc.mjs`, `check-constants.mjs`, `build-guide.mjs`, and Playwright E2E tests.
- **Guide page limit:** Every `docs/guide/*.md` page must stay under 6,000 bytes (`src/lib/guide/pages.test.ts`).

## Success criteria

- Desktop Chat, Code, Shell, Home, Notebooks, Settings, Models, Peers, and all 13 Job types run 100% through `haruspex-core` with zero calls to a TS agent loop or TS job pipeline.
- `run_python` executes via host-side sandboxed `uv` Python in Desktop, headless tray, and remote browser turns; `src/lib/sandbox/`, `static/pyodide/`, and `make ensure-pyodide` are completely deleted.
- The single SvelteKit SPA (`build/`) serves Desktop, Remote Owner (full feature parity), and Remote Guest (single-conversation scoped chat), with `src/web/` and `src-tauri/src/remote/client/` completely deleted.
- Legacy WebView-as-Server bridges (`src/lib/engine/`, `src/lib/remote/driver.ts`, `src-tauri/src/engine/`, `src-tauri/src/remote/relay.rs`) and legacy TS execution modules (`src/lib/agent/loop*`, TS job pipelines) are completely deleted.
- `scripts/check-ipc.mjs` enforces zero raw untyped `invoke()` calls outside `src/lib/ipc/rpc.ts` (and the Tauri transport adapter).
- Full CI passes: `make check`, `cargo check -p haruspex-core`, `check-rust-cycles.mjs`, `check-ipc.mjs`, `e2e-app`, `e2e-ui`, new browser E2E tests for Remote Owner + Remote Guest, `guide`, and `windows-ci`.

## Decisions

- **Overall scope** → Desktop cutover + single unified SvelteKit UI for Desktop, Owner remote, and Guest remote (deletes TS loop, TS job pipelines, EngineHub/relay, `src/web/`, and `remote/client/`).
- **Remote Owner capabilities** → Full feature parity (Chat, Code, Shell, Jobs, Home, Notebooks, Settings, Models) with responsive mobile layout and graceful fallbacks for desktop-only OS dialogs/popouts/tray.
- **Guest experience** → Single-conversation scoped Chat view in the same SvelteKit SPA (hides nav/tabs/settings, supports streaming, attachments, and `ask_user_question` prompts; Rust enforces `403` and SSE filtering).
- **Pyodide & WebView-only tools** → Replace Pyodide everywhere with host-side sandboxed Python via bundled `uv` (deleting Pyodide completely); omit only truly desktop-only tools (screen capture, client-side slide/doc builders) on headless/remote turns.
- **Test strategy during cutover** → Keep CI green on every PR: migrate store/UI unit tests to mock typed `rpc.*` + `EventBus`, prune tests for deleted TS-loop/engine/web internals, and add browser E2E coverage for unified Owner + Guest remote mode.
