# Phase 08 — Strict Zero-Raw-`invoke()` Guard, Docs & Final Cross-Platform Gate

**Depends on:** Phase 07 · **Enables:** Future standalone `haruspex-server` binary milestone

## Goal

Tighten `scripts/check-ipc.mjs` to enforce zero raw untyped `invoke()` calls anywhere outside `src/lib/ipc/transport.ts` and `src/lib/ipc/rpc.ts` (safe now that all active stores migrated in Phases 03–05 and all legacy TS/engine/web code was deleted in Phase 07), update user guide & maintainer documentation for the unified SvelteKit UI and host-side `uv` Python sandbox, and pass the full cross-platform CI matrix (Linux, macOS, Windows).

## Files touched

- `scripts/check-ipc.mjs` — enforce strict mode: fail CI if any file outside `src/lib/ipc/transport.ts` and `src/lib/ipc/rpc.ts` calls raw `invoke(...)`.
- `docs/guide/{remote-control,guest-chat,other-computers,settings,tray,troubleshooting}.md` — update user guide for the unified remote UI, single server, and host-side `uv` Python sandbox (keeping every page strictly under 6,000 bytes for `pages.test.ts`).
- `AGENTS.md`, `CLAUDE.md`, `maintenance.md` — remove references to Pyodide (`make ensure-pyodide`, `static/pyodide/`), `src/web/`, `build:web`, and `EngineHub`; document dual-transport `rpc.ts`, host-side `uv` Python sandbox, strict zero-raw-`invoke()`, and unified Axum server.

## Steps

1. Tighten `scripts/check-ipc.mjs` so raw `invoke(...)` calls outside `src/lib/ipc/transport.ts` and `src/lib/ipc/rpc.ts` fail CI, and verify `node scripts/check-ipc.mjs` passes with 0 violations.
2. Update `docs/guide/` pages (verifying every page is under 6,000 bytes via `npx vitest run src/lib/guide/pages.test.ts` and `node scripts/build-guide.mjs /tmp/guide-check`).
3. Update `AGENTS.md`, `CLAUDE.md`, and `maintenance.md` to document the final unified architecture.
4. Run the full verification matrix (`make check`, `cargo check -p haruspex-core`, `check-rust-cycles.mjs`, `check-ipc.mjs`, `check-constants.mjs`, `capabilities_test`, Playwright `e2e-ui`, `e2e-app`, `e2e/remote-unified.spec.ts`, and `windows-ci` + macOS + Linux CI jobs).

## Build gate

- `cargo check --manifest-path src-tauri/Cargo.toml -p haruspex-core` (zero `tauri` dependency)
- `node scripts/check-rust-cycles.mjs` (0 cycles, `db` pure leaf)
- `scripts/export-ipc-types.sh` (zero drift)
- `node scripts/check-ipc.mjs` (strict: 0 raw `invoke()` outside `transport.ts`/`rpc.ts`)
- `node scripts/check-constants.mjs && node scripts/build-guide.mjs /tmp/guide-check && rm -rf /tmp/guide-check`
- `npx vitest run src/lib/guide/pages.test.ts`
- `cargo test --manifest-path src-tauri/Cargo.toml -p haruspex capabilities_test`
- `make check` + Playwright E2E (`e2e-ui`, `e2e-app`, `e2e/remote-unified.spec.ts`) + `windows-ci` / macOS / Linux CI

## Test plan

- `node scripts/check-ipc.mjs` proves zero raw untyped `invoke()` calls remain outside `transport.ts` / `rpc.ts`.
- `capabilities_test` proves least-privilege ACLs for Editor, Preview, and Print windows with no stale commands.
- `src/lib/guide/pages.test.ts` proves all guide pages exist, link cleanly, and remain under 6,000 bytes.
- Full CI matrix passes on Linux, macOS, and Windows.

## Commit

`feat(ipc,docs): enforce strict zero-raw-invoke guard and finalize unified UI documentation`

## Rollback

Revert the single commit to relax `check-ipc.mjs` or restore prior docs; no runtime architecture or persistent data changes occur in this phase.
