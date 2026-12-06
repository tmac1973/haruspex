# Phase 12 — Delete Obsolete TS Loop & WebView Bridges, Remove Hidden Window & Finalize `0.3.0`

**Depends on:** Phase 11 · **Enables:** Future standalone `haruspex-server` binary ("Server Mode") milestone

## Goal

Delete all now-unused TypeScript agent-loop, TS job-pipeline, and "WebView-as-Server" bridge code (safe now that Desktop, all 13 Jobs, Owner/Guest `src/web/`, and Peers all execute directly in `Arc<HaruspexCore>`), remove the hidden immortal main-window lifecycle and Chromium background-throttling workarounds so closing the Desktop window truly frees the WebView while `HaruspexCore` keeps running in the tray/background, finish migrating any remaining Desktop `invoke()` calls to typed `rpc.*`, and update maintainer & user documentation for `0.3.0`.

## Files touched

- **Deleted obsolete TS execution modules** (retaining `src/lib/components/searchStepLabels.ts`, `src/lib/agent/steps.ts`, `src/lib/agent/memory/stepName.ts`, Svelte job `Editor.svelte` / config forms, `src/lib/sandbox/`, `src/lib/slides/`, `src/lib/documents/`, `src/lib/delegates/webviewExecutor.ts`, and `src/lib/ipc/gen/*.ts` `ts-rs` DTOs):
  - `src/lib/agent/loop.ts`, `src/lib/agent/loop/*`, `src/lib/agent/runEphemeralTurn.ts`, `src/lib/agent/parser*.ts`, `src/lib/agent/contextBudget*.ts`, `src/lib/agent/compaction*.ts`, `src/lib/agent/systemPrompt*.ts`, `src/lib/agent/memory/{recall,extraction,dedupe,scheduler}*.ts`
  - `src/lib/agent/tools/*` execution and policy files (UI step labels come from `searchStepLabels.ts` and tool/step DTOs come from `src/lib/ipc/gen/*.ts`)
  - `src/lib/agent/jobs/types/*/pipeline*.ts` TS execution files
  - `src/lib/code/{runCodeTurn,runSubtask,compaction,systemPrompt}*.ts` and `src/lib/shell/systemPrompt*.ts`.
- **Deleted WebView-as-Server bridges & legacy vanilla Guest UI:**
  - `src-tauri/src/remote/client/` (entire vanilla JS Guest app)
  - `src-tauri/src/remote/relay.rs` and `src/lib/remote/driver.ts`
  - `src-tauri/src/engine/` (`EngineHub`) and `src/lib/engine/`
  - `src/lib/peers/` WebView relay glue (keeping only thin UI store calls to typed `rpc.peers_*`)
  - `src/lib/persist.ts` write paths and `src-tauri/src/webview_store.rs` write commands (retaining only the read-only `0.2.x` migration reader inside `haruspex-core::settings::migrate`).
- `src-tauri/tauri.conf.json` — remove Chromium background-throttling workarounds (`--disable-background-timer-throttling`, `--disable-renderer-backgrounding`, `--disable-backgrounding-occluded-windows`) that existed solely to keep a hidden JS server alive.
- `src-tauri/src/background.rs`, `src-tauri/src/lib.rs` — when background/tray mode is enabled and the user closes the main window, destroy the WebView cleanly (recreating it from the tray icon on click) while `Arc<HaruspexCore>`, `EventBus`, scheduled jobs, Owner/Guest HTTP server, and peers stay alive in Rust.
- `scripts/check-ipc.mjs` — a ratchet on raw `invoke()` calls (`RAW_INVOKE_LIMIT`): the count may only fall, and new commands go through typed `rpc.*`. Decided in #1545 instead of a sweep of every call: most commands are desktop-only, so a wrapper alone buys type checks but not browser support. An area moves to `rpc.*` when the browser UI needs it, together with its handler in core's `http_api/rpc_dispatch.rs`.
- `src-tauri/acl/{editor,preview,print}-commands.txt`, `src-tauri/capabilities/*.json`, `src-tauri/src/capabilities_test.rs` — prune deleted bridge/relay commands and verify least-privilege ACLs.
- `eslint.config.js` — remove obsolete overrides for deleted TS loop files.
- `docs/guide/{remote-access,peers,settings,models,troubleshooting}.md`, `maintenance.md`, `AGENTS.md`, `CLAUDE.md` — update architecture, background-mode, unified web UI, and typed RPC documentation for `0.3.x`.

## Steps

1. Delete all obsolete TypeScript agent-loop, TS job-pipeline execution, and TS tool-execution modules listed above (verifying all UI step/tool types import from `src/lib/ipc/gen/*.ts`, `src/lib/agent/steps.ts`, and `src/lib/components/searchStepLabels.ts`).
2. Delete `src-tauri/src/remote/client/`, `src-tauri/src/remote/relay.rs`, `src/lib/remote/driver.ts`, `src-tauri/src/engine/`, `src/lib/engine/`, and obsolete `webview_store.rs` write commands; remove their entries from `src-tauri/src/lib.rs` (`generate_handler!`) and `src-tauri/acl/*.txt`.
3. Update `src-tauri/tauri.conf.json`, `src-tauri/src/background.rs`, and `src-tauri/src/lib.rs` so closing the main window in background/tray mode destroys the WebView rather than hiding an immortal browser process, and clicking the tray icon (or single-instance relaunch) opens a fresh main window synced immediately from `Arc<HaruspexCore>` SQLite + `EventBus`.
4. Hold raw `invoke()` calls to `RAW_INVOKE_LIMIT` in `scripts/check-ipc.mjs` so the count can only fall; move an area to typed `rpc.*` when the browser UI needs it.
5. Update `docs/guide/` pages (staying under `pages.test.ts` 6,000-byte per-page limits), `maintenance.md`, `AGENTS.md`, and `CLAUDE.md` to document `haruspex-core`, typed `rpc.*`, versioned SQLite settings, and true headless tray mode.
6. Run the full verification matrix (`make check`, `cargo check -p haruspex-core`, `scripts/check-rust-cycles.mjs`, `scripts/check-ipc.mjs`, `scripts/check-constants.mjs`, `scripts/build-guide.mjs`, E2E UI & App tests, and `windows-ci` + macOS + Linux platform CI jobs).

## Build gate

- `cargo check --manifest-path src-tauri/Cargo.toml -p haruspex-core` (zero `tauri` dependency)
- `node scripts/check-rust-cycles.mjs` (0 cycles, pure `db` leaf)
- `scripts/export-ipc-types.sh` (zero drift)
- `node scripts/check-ipc.mjs && node scripts/check-constants.mjs && node scripts/build-guide.mjs /tmp/guide-check && rm -rf /tmp/guide-check`
- `make check` + full CI (`backend`, `frontend-checks`, `frontend-test`, `e2e-app`, `e2e-ui`, `guide`, plus `Platforms/windows` and `Platforms/macos`)

## Test plan

- Verify tray/background lifecycle manually on Linux (and Windows/macOS CI): enable background mode, close the main window, confirm zero WebKitGTK/WebView2 renderer process remains while scheduled jobs and phone Owner/Guest web chat continue running normally, then reopen the window from the tray and confirm live state syncs cleanly.
- Run `capabilities_test` and `src/lib/guide/pages.test.ts` to verify ACLs and guide limits.
- Run end-to-end upgrade test from a real `0.2.x` data directory to verify zero regressions across settings, conversations, memories, jobs, and keyring secrets.

## Commit

`feat!: remove obsolete TS loop, WebView bridges, and hidden window for haruspex-core 0.3.0`

## Rollback

Land Phase 12 as two commits (1: delete obsolete TS loop & WebView bridges + strict typed RPC; 2: switch tray close from hide-window to destroy-WebView) so either commit can be reverted cleanly via `git revert` if an OS-specific WebView recreation quirk surfaces; no persistent data schema changes occur in Phase 12.
