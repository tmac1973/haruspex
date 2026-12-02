# Phase 01 — Break Rust & Frontend Module Cycles and Restore `db` Leaf

**Depends on:** nothing · **Enables:** Phases 02–12 (workspace extraction of `haruspex-core`)

## Goal

Disentangle the 28-module Rust strongly connected component (SCC) and the 3-module `owner ↔ peers ↔ remote` SCC so `db` becomes a pure leaf layer with zero domain imports, break the 4 frontend value-import cycles, and lock both invariants with a CI cycle-detection script. Every behavioral contract stays identical; this phase creates the clean module boundaries required to extract `haruspex-core` in Phase 02.

## Files touched

- `src-tauri/src/db/types.rs` (new) — pure persistence DTOs previously imported from domain modules (`PrSnapshot`, `PrVia`, `PrEvent`, `CodeLocation`, `CodeForkMode`, `BackgroundTaskRecord`, `EngineStatDelta`, `SearchFailureKind`, `AuthResults`).
- `src-tauri/src/db/vector.rs` (new) — pure `cosine_similarity`, `encode_embedding`, `decode_embedding`, and `recency_factor` math helpers moved inside `db/` so `db/memories.rs` has zero dependency on `crate::memory`.
- `src-tauri/src/db/{code_session_prs,code_sessions,commands,email_requests,memories,memory_commands,notebook_commands,notebooks,stats,tasks}.rs` — remove all imports from `crate::code_tools`, `crate::fs_tools`, `crate::notebook_files`, `crate::notebook_links`, `crate::tasks`, `crate::proxy`, `crate::integrations`, and `crate::memory`; use `db::types` and `db::vector` exclusively.
- `src-tauri/src/{code_tools,notebook_files,memory}/commands.rs` (new/edited) — host the Tauri commands that orchestrate across `db` + domain logic (moved out of `db/{commands,notebook_commands,memory_commands}.rs`).
- `src-tauri/src/code_tools/{checkpoints,git,github_pr,wsl}.rs`, `src-tauri/src/fs_tools/bytes.rs`, `src-tauri/src/notebook_files/backup.rs`, `src-tauri/src/notebook_links.rs`, `src-tauri/src/tasks/mod.rs`, `src-tauri/src/proxy/stats.rs`, `src-tauri/src/memory/mod.rs` — re-export and use shared DTOs from `crate::db::types` and vector math from `crate::db::vector`.
- `src-tauri/src/model_fit.rs` (new) — shared VRAM/context fit math, `FitOptions`, and `HardwareSnapshot` DTO extracted out of `hardware.rs` and `models.rs` to break `hardware ↔ models ↔ server`.
- `src-tauri/src/{hardware,models}.rs`, `src-tauri/src/server/mod.rs` — depend strictly downward on `model_fit` and `gguf`, eliminating mutual imports.
- `src-tauri/src/net_auth.rs` (new) — shared token/client/TLS identity types extracted to break `owner ↔ peers ↔ remote`.
- `src-tauri/src/owner/{clients,commands}.rs`, `src-tauri/src/peers/commands.rs`, `src-tauri/src/remote/auth.rs` — depend strictly downward on `net_auth`.
- `src/lib/tasks/noticeTypes.ts` (new), `src/lib/agent/tools/{_musicJob,_videoJob}.ts`, `src/lib/tasks/{noticeText,notices,store.svelte}.ts` — break the tasks ↔ media-tools value cycle.
- `src/lib/home/{cardTypes,fetchedCards.svelte,github}.ts`, `src/lib/github/{issues,requests}.ts`, `src/lib/components/home/cards/{GitHub,Meetings,Weather}Card.svelte` — break the home cards and GitHub value cycles.
- `src/lib/toolchest/{detect,kind}.ts` — break the toolchest detect ↔ kind cycle.
- `scripts/check-rust-cycles.mjs` (new) & `scripts/check-rust-cycles.test.mjs` (new) — static `use crate::` module-graph Tarjan SCC checker for `src-tauri/src/` plus Node built-in test runner unit tests.
- `Makefile`, `.github/workflows/ci.yml` — wire `node scripts/check-rust-cycles.mjs` into `make check` and the `backend` CI job.

## Steps

1. Extract pure persistence DTOs into `src-tauri/src/db/types.rs` (`#[derive(Clone, Debug, Serialize, Deserialize, ts_rs::TS)]`, preserving exact JSON field names so generated `src/lib/ipc/gen/*.ts` stays wire-compatible) and move pure vector math (`cosine_similarity`, `encode_embedding`, `decode_embedding`, `recency_factor`) into `src-tauri/src/db/vector.rs`.
2. Move all multi-domain Tauri command orchestration out of `src-tauri/src/db/{commands,notebook_commands,memory_commands}.rs` into `src-tauri/src/{code_tools,notebook_files,memory}/commands.rs`, leaving `db/` strictly responsible for SQLite reads/writes using `db::types` and `db::vector`. Update `src-tauri/src/lib.rs` `generate_handler![]` paths while keeping every IPC command name identical.
3. Extract shared VRAM/context fit math, `FitOptions`, and `HardwareSnapshot` into `src-tauri/src/model_fit.rs` so `hardware` → `model_fit` ← `models` ← `server` is strictly acyclic.
4. Extract shared client-auth and trust DTOs into `src-tauri/src/net_auth.rs` so `owner`, `peers`, and `remote` depend only downward on `net_auth` and `db`.
5. Break every remaining cycle in the 28-module SCC (`audio_cache`, `image_cache`, `sidecar_process`, `sidecar_util`, `process_util`, `runtimes`, `media_env`, `orphans`, `video`, `voices`, `whisper`, `speech_server`, `comfy`, `image_engine`, `image_models`, `shell`, `skills`, `command_scope`) by keeping `sidecar_util`, `process_util`, `media_env`, and `db` as zero-upward-import leaf modules.
6. Break the 4 frontend value-import cycles by extracting `src/lib/tasks/noticeTypes.ts`, moving shared GitHub request types into `src/lib/github/issues.ts`, making `src/lib/toolchest/kind.ts` a pure leaf, and using `import type` where runtime imports are unnecessary.
7. Implement `scripts/check-rust-cycles.mjs` (Tarjan's SCC over non-test `use crate::` edges, failing on any SCC > 1 or any `db` → non-leaf import) and `scripts/check-rust-cycles.test.mjs`; wire `node scripts/check-rust-cycles.mjs` into `Makefile` and `.github/workflows/ci.yml`.
8. Run `scripts/export-ipc-types.sh` and confirm zero unintended `ts-rs` drift.

## Build gate

- `node --test scripts/check-rust-cycles.test.mjs && node scripts/check-rust-cycles.mjs`
- `make check` (`npm run lint`, `npm run format:check`, `npm run check`, `npm run test`, `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`)
- `node scripts/check-ipc.mjs && node scripts/check-constants.mjs`

## Test plan

- Run `node --test scripts/check-rust-cycles.test.mjs` verifying detection of a synthetic 2-module cycle and a `db -> server` upward import.
- Verify all existing Rust `db::tests`, `hardware::tests`, `models::tests`, `server::tests`, `owner::server::tests`, `peers`, and `remote` tests pass with zero JSON serialization regressions.
- Verify frontend unit tests for `tasks/`, `home/`, `github/`, and `toolchest/` pass.

## Commit

`refactor(rust): break 28-module backend cycles, restore db leaf, and add CI cycle guard`

## Rollback

Pure structural refactor with no schema or wire-format changes. Safe to revert in a single commit or split into sequential PRs (`db` leaf → `hardware/models/server` → `owner/peers/remote` → CI cycle guard).
