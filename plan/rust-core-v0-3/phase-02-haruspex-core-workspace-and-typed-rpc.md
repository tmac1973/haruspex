# Phase 02 — Create `haruspex-core` Cargo Workspace & Typed IPC Generator (`A4`)

**Depends on:** Phase 01 · **Enables:** Phases 03–12

## Goal

Establish `src-tauri/crates/haruspex-core` inside a Cargo workspace rooted at `src-tauri/Cargo.toml` (with zero `tauri` dependency), move the newly acyclic `db` (including `db::types` and `db::vector`), `gguf`, `model_fit`, `net_auth`, and `inference_queue` (decoupled from Tauri window handles) into `haruspex-core`, and extend `scripts/export-ipc-types.sh` so Haruspex generates end-to-end typed TypeScript RPC wrappers (`src/lib/ipc/rpc.ts`) directly from Rust `ts-rs` definitions.

## Files touched

- `src-tauri/Cargo.toml` — add `[workspace] members = ["crates/haruspex-core"]`, depend on `haruspex-core = { path = "crates/haruspex-core" }`, keep `[package]` untouched for `tauri build` and `release-please`.
- `src-tauri/crates/haruspex-core/Cargo.toml` (new) — pure Rust library crate (`rusqlite`, `serde`, `serde_json`, `tokio`, `ts-rs`, `uuid`, `sha2`, `url`, `time`, `log`, `async-trait`) with **no `tauri` dependency**.
- `src-tauri/crates/haruspex-core/src/{lib.rs,db/,gguf.rs,model_fit.rs,net_auth.rs,inference_queue.rs}` (new/moved) — core library modules; `db` keeps single WAL `Arc<Mutex<Connection>>` plus an async `Db::run` helper using `tokio::task::spawn_blocking`; `inference_queue` uses opaque `OwnerId(String)` instead of `tauri::Window`.
- `src-tauri/src/{lib.rs,db.rs,gguf.rs,model_fit.rs,net_auth.rs,inference_queue.rs}` — thin Tauri wrappers re-exporting from `haruspex_core` and bridging `WindowEvent::Destroyed` to `InferenceQueue::release_owner(&owner_id)`.
- `src-tauri/src/rpc_manifest.rs` (new) — declarative `typed_commands!` manifest registering each typed Tauri command's argument, optional `Channel<ItemType>` stream parameter, and return `ts-rs` types, exporting `rpc-manifest.json` during `export_bindings`.
- `scripts/gen-ipc-rpc.mjs` (new) & `scripts/gen-ipc-rpc.test.mjs` (new) — reads `rpc-manifest.json` and generates `src/lib/ipc/rpc.ts` with typed `rpc.<cmd>(args: Args): Promise<Ret>` and channel-streaming `rpc.<cmd>(args: Args, onEvent: (item: Item) => void): Promise<Ret>` wrappers (using `@tauri-apps/api/core`'s `Channel<Item>` and `src/lib/ipc/gen/*.ts`), plus Node test runner unit tests.
- `scripts/export-ipc-types.sh` — run `cargo test --manifest-path src-tauri/Cargo.toml --workspace export_bindings` and invoke `node scripts/gen-ipc-rpc.mjs`.
- `scripts/check-ipc.mjs` — verify `src/lib/ipc/rpc.ts` is up to date (no drift) and fail CI if any command listed in `rpc_manifest.rs` is called via raw untyped `invoke(...)`.
- `src/lib/ipc/rpc.ts` (generated) — initial typed RPC bindings covering all `inference_queue` commands (`inference_queue_acquire`, `inference_queue_release`, `inference_queue_heartbeat`, `inference_queue_snapshot`, `inference_queue_set_slots`).
- `src/lib/agent/inferenceQueue.svelte.ts` — migrate all existing raw `invoke('inference_queue_*')` calls onto typed `rpc.inference_queue_*` wrappers so `node scripts/check-ipc.mjs` passes immediately.
- `scripts/check-rust-cycles.mjs` — extend scanner to validate both `src-tauri/src/` and `src-tauri/crates/haruspex-core/src/`.
- `Makefile`, `.github/workflows/ci.yml` — add `cargo check --manifest-path src-tauri/Cargo.toml -p haruspex-core` and `--workspace` clippy/test to `make check` and CI.

## Steps

1. Add `[workspace]` with `members = ["crates/haruspex-core"]` to `src-tauri/Cargo.toml` and create `src-tauri/crates/haruspex-core/Cargo.toml` with zero `tauri` or `tauri-plugin-*` dependencies.
2. Move `db/` (including `db/types.rs` and `db/vector.rs`, keeping single WAL `Arc<Mutex<Connection>>` and adding `pub async fn run<F, T>(&self, f: F) -> Result<T, String>` via `tokio::task::spawn_blocking`), `gguf.rs`, `model_fit.rs`, and `net_auth.rs` into `haruspex-core`; re-export them from `src-tauri/src/lib.rs` so existing Rust callers compile unchanged.
3. Move `inference_queue.rs` into `haruspex-core` by replacing Tauri window references with opaque `owner_id: String` leases; keep the Tauri command bindings and `WindowEvent::Destroyed` hook in `src-tauri/src/inference_queue.rs`.
4. Add `src-tauri/src/rpc_manifest.rs` with a `typed_commands!` macro supporting both plain commands (`cmd_name(ArgsType) -> ReturnType`) and Tauri `Channel` streaming commands (`cmd_name(ArgsType, channel: Channel<ItemType>) -> ReturnType`), whose `#[test]` writes `rpc-manifest.json` alongside `ts-rs` bindings. Register all five `inference_queue_*` commands (`inference_queue_acquire`, `inference_queue_release`, `inference_queue_heartbeat`, `inference_queue_snapshot`, `inference_queue_set_slots`) as the initial typed RPC cohort.
5. Add `scripts/gen-ipc-rpc.mjs` and `scripts/gen-ipc-rpc.test.mjs`, and update `scripts/export-ipc-types.sh` to generate `src/lib/ipc/rpc.ts` importing argument/return/channel-item types from `src/lib/ipc/gen/*.ts`, `Channel` from `@tauri-apps/api/core`, and command names from `src/lib/ipc/commands.ts`. Add `src/lib/ipc/rpc.ts` to ESLint's generated-file ignore list alongside `src/lib/ipc/gen/`.
6. Update `src/lib/agent/inferenceQueue.svelte.ts` to call `rpc.inference_queue_*` instead of raw `invoke(...)`, and update `scripts/check-ipc.mjs` to check `src/lib/ipc/rpc.ts` freshness and reject raw `invoke('...')` calls for manifest-covered commands.
7. Update `scripts/check-rust-cycles.mjs` to scan both crates, and add `cargo check --manifest-path src-tauri/Cargo.toml -p haruspex-core` and `--workspace` flags to `Makefile` and `.github/workflows/ci.yml`.

## Build gate

- `cargo check --manifest-path src-tauri/Cargo.toml -p haruspex-core` (proves zero `tauri` coupling)
- `cargo clippy --manifest-path src-tauri/Cargo.toml --workspace --all-targets -- -D warnings`
- `cargo test --manifest-path src-tauri/Cargo.toml --workspace`
- `node --test scripts/gen-ipc-rpc.test.mjs && node scripts/check-rust-cycles.mjs`
- `scripts/export-ipc-types.sh` (clean `git diff` after regeneration)
- `make check` and `node scripts/check-ipc.mjs`

## Test plan

- Verify `cargo test --manifest-path src-tauri/Cargo.toml -p haruspex-core` passes all moved `db`, `gguf`, `model_fit`, and `inference_queue` tests in isolation.
- Run `node --test scripts/gen-ipc-rpc.test.mjs` verifying generated `rpc.*` functions serialize exact argument keys and return typed promises.
- Verify `scripts/check-ipc.mjs` fails on a deliberate manifest drift or raw `invoke()` call to a migrated command.

## Commit

`feat(core): create haruspex-core workspace crate and typed ts-rs RPC generator`

## Rollback

No persistent data format changes. Reverting restores modules to `src-tauri/src/` and removes `crates/haruspex-core`, `src-tauri/src/rpc_manifest.rs`, and `src/lib/ipc/rpc.ts`. Safe to roll back cleanly.
