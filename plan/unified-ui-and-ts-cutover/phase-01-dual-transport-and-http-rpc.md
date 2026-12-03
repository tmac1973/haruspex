# Phase 01 — Dual Transport Layer (`rpc.ts`, `EventBus`) & Unified HTTP RPC/Media Gateway

**Depends on:** nothing · **Enables:** Phases 02, 03, 04, 05, 06, 07, 08

## Goal

Introduce a single transport abstraction underneath the generated `src/lib/ipc/rpc.ts` and a unified `EventBus` subscriber (`src/lib/ipc/events.ts`) so the SvelteKit frontend can execute typed RPC calls and receive live `CoreEvent` updates identically over Tauri IPC (on Desktop) or HTTP+SSE (in a Remote Browser). Simultaneously extend `haruspex-core::http_api` with `POST /api/v1/rpc/{cmd}` (with per-command `Role::Owner` / `Role::Guest` RBAC), `POST /api/v1/auth/session` (setting an `HttpOnly; SameSite=Strict` `haruspex_session` cookie), and `/api/v1/media/{images,audio,video,artifacts}/{id}` endpoints so media tags work without tokens in URLs.

## Files touched

- `src/lib/ipc/transport.ts` (new) — runtime environment detector (`isTauriRuntime()`), `callRpc<T>(cmd, args)` dispatching to Tauri `invoke()` on Desktop or `fetch('/api/v1/rpc/' + cmd)` with `credentials: 'same-origin'` in Browser, and `mediaUrl(kind, id)` returning Tauri custom-scheme URLs on Desktop or `/api/v1/media/{kind}/{id}` in Browser.
- `src/lib/ipc/events.ts` (new) — unified `subscribeCoreEvents(handler)` using Tauri `listen('core-event')` on Desktop and `EventSource('/api/v1/events')` (with automatic `Last-Event-ID` resync callback) in Browser.
- `scripts/gen-ipc-rpc.mjs` — update generator so every generated wrapper in `src/lib/ipc/rpc.ts` routes through `callRpc(...)` instead of calling `@tauri-apps/api/core`'s `invoke()` directly. For Tauri `Channel` commands (`inference_stream_start`, used only by the legacy TS loop until Phase 07 deletes it), throw `UnsupportedInBrowserError` when `!isTauriRuntime()` since all Rust-core turns stream via `EventBus` (`/api/v1/events`).
- `src/lib/ipc/rpc.ts` — regenerated via `scripts/export-ipc-types.sh`.
- `src-tauri/crates/haruspex-core/src/http_api/auth.rs` — add `POST /api/v1/auth/session` cookie exchange (`Set-Cookie: haruspex_session=...; HttpOnly; SameSite=Strict; Path=/`; `Secure` when TLS) for Owner pairing codes/tokens and Guest invite tokens, plus `POST /api/v1/auth/logout`.
- `src-tauri/crates/haruspex-core/src/http_api/rpc_dispatch.rs` (new) — typed HTTP RPC dispatcher for `POST /api/v1/rpc/{cmd}` with explicit `Role::Guest` command allowlist (`chat_send_turn`, `chat_cancel_turn`, `db_get_conversation`, `core_interaction_reply` scoped strictly to the Guest's `conversation_id`) and `Role::Owner` authorization for all other commands.
- `src-tauri/crates/haruspex-core/src/http_api/media.rs` (new) — authenticated `/api/v1/media/{images,audio,video,artifacts}/{id}` routes with `Role::Guest` ownership checks (only media attached to the Guest's `conversation_id`).
- `src-tauri/crates/haruspex-core/src/http_api/routes.rs` — mount `/api/v1/auth/session`, `/api/v1/auth/logout`, `/api/v1/rpc/{cmd}`, and `/api/v1/media/*`.
- `src-tauri/crates/haruspex-core/tests/http_api_integration.rs` — add tests for cookie auth exchange, `POST /api/v1/rpc/{cmd}` Owner vs Guest RBAC (`200` vs `403`), and `/api/v1/media/*` isolation.
- `src/lib/ipc/transport.test.ts` (new) — unit tests covering Tauri vs Browser transport routing, `mediaUrl()`, and `EventSource` resync handling.

## Steps

1. Implement `src/lib/ipc/transport.ts` with `isTauriRuntime()`, `callRpc<T>(cmd, args)`, and `mediaUrl(kind, id)` (supporting `img`, `audio`, `video`, `artifact`).
2. Implement `src/lib/ipc/events.ts` with `subscribeCoreEvents(onEvent, onResync)` supporting Tauri `listen('core-event')` on Desktop and `EventSource('/api/v1/events')` in Browser.
3. Update `scripts/gen-ipc-rpc.mjs` so generated non-channel wrappers call `callRpc` from `#lib/ipc/transport.ts`, and run `scripts/export-ipc-types.sh` to regenerate `src/lib/ipc/rpc.ts`.
4. Add `POST /api/v1/auth/session` and `POST /api/v1/auth/logout` in `haruspex-core::http_api::auth` issuing `HttpOnly; SameSite=Strict; Path=/` session cookies.
5. Implement `haruspex-core::http_api::rpc_dispatch` (`POST /api/v1/rpc/{cmd}`) dispatching into `Arc<HaruspexCore>`, `ChatTurnService`, `ShellTurnService`, `CodeTurnService`, and `JobRunner`, enforcing `Role::Owner` vs `Role::Guest` scope checks on every call.
6. Implement `haruspex-core::http_api::media` serving cached images, audio, video, and artifacts over authenticated HTTP endpoints with Guest conversation-scope checks.
7. Mount the new routes in `haruspex-core::http_api::routes::build_router` and add Rust + Vitest unit/integration tests.

## Build gate

- `cargo check --manifest-path src-tauri/Cargo.toml -p haruspex-core`
- `node scripts/check-rust-cycles.mjs`
- `scripts/export-ipc-types.sh` (zero drift)
- `node scripts/check-ipc.mjs`
- `cargo clippy --manifest-path src-tauri/Cargo.toml --workspace --all-targets -- -D warnings`
- `cargo test --manifest-path src-tauri/Cargo.toml -p haruspex-core --test http_api_integration`
- `npx vitest run src/lib/ipc/transport.test.ts`
- `make check`

## Test plan

- Rust integration test verifies `POST /api/v1/auth/session` sets `HttpOnly; SameSite=Strict` cookie for Owner and Guest tokens, `POST /api/v1/rpc/chat_send_turn` succeeds for Owner and scoped Guest, returns `403` when Guest targets another conversation or calls Owner-only commands (`settings_update_section`, `jobs_run_now`), and `/api/v1/media/*` enforces Guest scope.
- Vitest verifies `callRpc()` uses Tauri `invoke()` when `__TAURI_INTERNALS__` is present and `fetch('/api/v1/rpc/...')` otherwise, and `subscribeCoreEvents()` handles `resync` events cleanly.

## Commit

`feat(ipc,http-api): add dual Tauri/HTTP transport under rpc.ts, cookie auth, and /api/v1/rpc + media endpoints`

## Rollback

Revert the single commit; existing Desktop stores continue using `rpc.*` over Tauri IPC without any schema or API breakage.
