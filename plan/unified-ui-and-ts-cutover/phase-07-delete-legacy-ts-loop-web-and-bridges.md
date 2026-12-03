# Phase 07 — Delete Legacy TS Loop, TS Job Pipelines, `src/web/`, `EngineHub`, & `remote/` Bridges

**Depends on:** Phases 02, 03, 04, 05, 06 · **Enables:** Phase 08

## Goal

Now that Desktop Chat, Notebooks, Shell, Code, Jobs, Home, Remote Owner, Remote Guest, and `run_python` all execute 100% through `haruspex-core` and the single SvelteKit SPA, delete all now-unreferenced legacy TypeScript execution modules, TS job pipelines, separate `src/web/` client, and WebView-as-Server bridges (`EngineHub`, `remote/driver.ts`, `remote/relay.rs`, `remote/server.rs`, `remote/client/`, `webview_store.rs` write commands, and the legacy `inference_stream_start` Tauri `Channel` command).

## Files touched

- **Deleted legacy TS execution modules & their unit tests:**
  - `src/lib/agent/loop.ts`, `src/lib/agent/loop/*`, `src/lib/agent/loop.test.ts`
  - `src/lib/agent/runEphemeralTurn*.ts`, `src/lib/agent/runTurn*.ts`, `src/lib/agent/parser*.ts`, `src/lib/agent/textToolCalls*.ts`, `src/lib/agent/thinkStream*.ts`
  - `src/lib/agent/contextBudget*.ts`, `src/lib/agent/compaction*.ts`, `src/lib/agent/forceFit.ts`, `src/lib/agent/mcpBudget*.ts`, `src/lib/agent/summarize*.ts`, `src/lib/agent/systemPrompt*.ts`, `src/lib/agent/tokenEstimate.ts`, `src/lib/agent/toolRounds*.ts`
  - `src/lib/agent/memory/{recall,extraction,dedupe,scheduler}*.ts` (retaining `src/lib/agent/memory/stepName.ts`)
  - `src/lib/agent/tools/*` execution/policy files including the Phase 02 `python.ts` shim (retaining UI step labels in `src/lib/components/searchStepLabels.ts` and `src/lib/agent/steps.ts`)
  - `src/lib/agent/jobs/runner.svelte.ts` and `src/lib/agent/jobs/types/*/pipeline*.ts` (retaining Svelte `Editor.svelte` forms, config schemas, and review UIs)
  - `src/lib/code/{runCodeTurn,runSubtask,compaction,systemPrompt}*.ts` and `src/lib/shell/systemPrompt*.ts`
- **Deleted legacy web client & WebView-as-Server bridges:**
  - `src/web/` (entire separate Owner/Guest web app + `src/web/web.test.ts`, replaced by unified SvelteKit SPA + `e2e/remote-unified.spec.ts`)
  - `vite.web.config.ts`, `package.json` (`build:web` script removed)
  - `src/lib/engine/` (entire TS EngineHub dispatcher + tests)
  - `src/lib/remote/driver.ts`, `src/lib/remote/driver.test.ts`
  - `src/lib/peers/` WebView relay glue (keeping only thin UI store calls to typed `rpc.peers_*`)
  - `src-tauri/src/engine/` (`EngineHub` Rust bridge)
  - `src-tauri/src/remote/client/` (vanilla JS Guest app)
  - `src-tauri/src/remote/relay.rs`, `src-tauri/src/remote/server.rs` (superseded by single unified Axum server in Phase 06)
  - Obsolete `src-tauri/src/webview_store.rs` write commands (retaining only the read-only `0.2.x` migration reader in `haruspex-core::settings::migrate`)
- `src-tauri/src/lib.rs`, `src-tauri/src/rpc_manifest.rs` — remove deleted `engine_*`, `remote_relay_*`, `webview_store_*`, `core_run_python` shim, and legacy `inference_stream_start` `Channel` commands from `generate_handler![]` and `rpc_manifest.rs`; regenerate `src/lib/ipc/{commands.ts,rpc.ts,gen/*.ts}` via `scripts/export-ipc-types.sh`.
- `src-tauri/acl/{editor,preview,print}-commands.txt`, `src-tauri/capabilities/*.json` — prune deleted `engine_*`, `remote_relay_*`, `webview_store_*`, `core_run_python`, and `inference_stream_start` commands in lockstep with `generate_handler![]` so `capabilities_test` remains green.
- `eslint.config.js` — remove obsolete overrides for deleted TS loop/pipeline/web files.

## Steps

1. Verify with grep that zero active files in `src/` or `src-tauri/` reference the legacy TS loop, TS job pipelines, `src/web/`, `src/lib/engine/`, `src/lib/remote/driver.ts`, `src-tauri/src/engine/`, or `src-tauri/src/remote/{client,relay,server}`.
2. Delete all listed legacy TS execution modules, `src/web/`, `vite.web.config.ts`, `src/lib/engine/`, `src/lib/remote/driver*.ts`, `src-tauri/src/engine/`, `src-tauri/src/remote/{client,relay.rs,server.rs}`, and obsolete `webview_store.rs` write commands; remove `build:web` from `package.json`.
3. Remove deleted command registrations (including `inference_stream_start` and the Phase 02 `core_run_python` shim) from `src-tauri/src/lib.rs`, `src-tauri/src/rpc_manifest.rs`, `src-tauri/acl/{editor,preview,print}-commands.txt`, and `src-tauri/capabilities/*.json`, then regenerate `src/lib/ipc/` via `scripts/export-ipc-types.sh`.
4. Clean up obsolete rules/overrides in `eslint.config.js` and run the full `make check` gate (including `capabilities_test`).

## Build gate

- `cargo check --manifest-path src-tauri/Cargo.toml -p haruspex-core` (zero `tauri` dependency)
- `node scripts/check-rust-cycles.mjs` (0 cycles, `db` pure leaf)
- `scripts/export-ipc-types.sh` (zero drift)
- `node scripts/check-ipc.mjs`
- `npm run lint && npm run format:check && npm run check && npm run test`
- `cargo clippy --manifest-path src-tauri/Cargo.toml --workspace --all-targets -- -D warnings`
- `make check`

## Test plan

- `npm run check` (`svelte-check`) and `npm run build` confirm zero broken imports across the entire SvelteKit app after mass deletion.
- Full Rust workspace test suite and Vitest suite pass with zero failures.
- Playwright `e2e-ui`, `e2e-app`, and `e2e/remote-unified.spec.ts` confirm Desktop, Remote Owner, and Remote Guest continue working identically.

## Commit

`refactor!: delete legacy TS agent loop, TS job pipelines, src/web/, EngineHub, and remote relay bridges`

## Rollback

Revert the single commit; all deleted files are pure dead code after Phase 06, so reverting has no effect on persistent data or active runtime paths.
