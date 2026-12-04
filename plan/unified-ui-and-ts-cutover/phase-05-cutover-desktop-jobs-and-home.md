# Phase 05 — Cut Over Desktop Jobs, Home & Remaining Active Stores to `rpc.*` + HTTP RPC Dispatch

**Depends on:** Phases 01, 02 · **Enables:** Phases 06, 07, 08

## Goal

Switch the Desktop SvelteKit Jobs store (`src/lib/stores/jobs.svelte.ts`) and Home dashboard (`src/lib/stores/home*.svelte.ts`) from the TS job scheduler/runner to `haruspex-core` (`rpc.jobs_*`, `rpc.home_snapshot`, `EventBus`), and sweep all remaining active non-legacy frontend stores (Settings, Models, Peers, Media, Editors, Background, Integrations) from raw `invoke()` onto typed `rpc.*` while registering their handlers in `haruspex-core::http_api::rpc_dispatch.rs`. After this phase, 100% of active SvelteKit views talk exclusively through `src/lib/ipc/transport.ts`, making them immediately ready to run over HTTP+SSE in Phase 06.

## Files touched

- `src-tauri/src/rpc_manifest.rs` — add `home_snapshot`, remaining job CRUD/run-history commands, and all remaining active Desktop/Browser commands (Settings, Models, Peers, Media, Editors, Background, Integrations); regenerate `src/lib/ipc/{commands.ts,rpc.ts,gen/*.ts}` via `scripts/export-ipc-types.sh`.
- `src-tauri/src/lib.rs` — expose `home_snapshot` Tauri command delegating to `haruspex_core::services::home::build_home_snapshot`.
- `src-tauri/crates/haruspex-core/src/http_api/rpc_dispatch.rs` — wire `home_snapshot` and all active Owner-scoped commands (Settings, Models, Peers, Jobs CRUD, Notebooks, Media metadata, Integrations) into `POST /api/v1/rpc/{cmd}` with `Role::Owner` authorization.
- `src/lib/stores/jobs.svelte.ts` — replace TS scheduler ticks and TS `runner.svelte.ts` execution with `rpc.jobs_run_now`, `rpc.jobs_cancel_run`, `rpc.jobs_active_runs`, and `subscribeCoreEvents()` handling `JobProgress` and interactive job prompts (`core_interaction_reply`).
- `src/lib/stores/home*.svelte.ts` — fetch consolidated Home dashboard data from `rpc.home_snapshot()` and refresh reactively on `JobProgress` / `TurnComplete` / `ResyncRequired` events.
- `src/lib/stores/{settings,models,peers,media}*.ts` & `src/routes/**` — migrate remaining active raw `invoke(...)` call sites (excluding the soon-to-be-deleted legacy `src/lib/engine/`, `src/lib/remote/driver.ts`, and `src/lib/agent/loop*`) to typed `rpc.*`.
- `src/lib/stores/jobs*.test.ts`, `src/lib/stores/home*.test.ts` — migrate tests to mock `rpc.*` + `subscribeCoreEvents()`.

## Steps

1. Expose `home_snapshot` in `src-tauri/src/lib.rs` and add `home_snapshot` plus all remaining active Desktop/Browser commands (Jobs CRUD, Settings, Models, Peers, Media, Editors, Background, Integrations) to `src-tauri/src/rpc_manifest.rs`, then run `scripts/export-ipc-types.sh`.
2. Register `home_snapshot` and all active Owner-scoped commands in `haruspex-core::http_api::rpc_dispatch.rs` so `POST /api/v1/rpc/{cmd}` supports full Remote Owner parity in Phase 06.
3. Refactor `src/lib/stores/jobs.svelte.ts` to remove the client-side scheduler interval and TS pipeline dispatch, delegating all 13 job types to `haruspex-core::jobs::JobRunner` via `rpc.jobs_*` and resolving interactive job prompts via `rpc.core_interaction_reply`.
4. Refactor Home dashboard stores to load from `rpc.home_snapshot()` and refresh on `CoreEvent` notifications.
5. Migrate remaining active raw `invoke(...)` call sites in Settings, Models, Peers, Media, Editors, Background, and Integrations to typed `rpc.*`.
6. Migrate Jobs and Home Vitest suites to mock `rpc.*` and `subscribeCoreEvents()`.

## Build gate

- `cargo check --manifest-path src-tauri/Cargo.toml -p haruspex-core`
- `scripts/export-ipc-types.sh` (zero drift)
- `node scripts/check-ipc.mjs`
- `cargo clippy --manifest-path src-tauri/Cargo.toml --workspace --all-targets -- -D warnings`
- `cargo test --manifest-path src-tauri/Cargo.toml -p haruspex-core --test jobs_integration --test heavy_jobs_integration --test http_api_integration`
- `npx vitest run src/lib/stores/jobs*.test.ts src/lib/stores/home*.test.ts`
- `make check`

## Test plan

- Vitest verifies job run trigger, live `JobProgress` updates, cancellation, interactive prompt resolution, and Home dashboard refresh on `JobProgress` / `ResyncRequired`.
- Rust `http_api_integration.rs` verifies `POST /api/v1/rpc/home_snapshot`, Settings, Models, and Peers RPC dispatch return `200` for Owner and `403` for Guest.
- Rust `jobs_integration.rs` and `heavy_jobs_integration.rs` pass with all 13 job types executing in `haruspex-core`.

## Commit

`feat(jobs,home,rpc): cut over Desktop Jobs, Home, and remaining active stores to typed rpc.* and HTTP RPC dispatch`

## Rollback

Revert the single commit; TS job pipelines are not deleted until Phase 07, so reverting cleanly restores the previous JS runner.
