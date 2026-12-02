# Phase 11 — Unified Web UI (`src/web/` for Owner & Guest) & Direct Rust Peer Routing

**Depends on:** Phases 08, 09, 10 · **Enables:** Phase 12

## Goal

Add the home-dashboard aggregation service and unified Rust HTTPS/Axum API (`haruspex-core::http_api`) directly on `Arc<HaruspexCore>` (streaming `CoreEvent`s over SSE with `Last-Event-ID` resync and zero `EngineHub` / `remote::relay` WebView hops), extend `src/web/` to support Guest-scoped sessions alongside Owner sessions (replacing `src-tauri/src/remote/client/`), and rewire peer-to-peer requests (`peers/`) to execute directly against `haruspex-core` in 2 Rust↔Rust hops instead of 6 WebView-bridged hops.

## Files touched

- `src-tauri/crates/haruspex-core/Cargo.toml` — promote `axum` from `[dev-dependencies]` to `[dependencies]` and add `rcgen`, `rustls`, `tokio-rustls`, and `qrcode` for `http_api`.
- `src-tauri/crates/haruspex-core/src/services/home.rs` (new) — aggregates Home dashboard cards from `db::home_cards`, `db::jobs`, `db::code_sessions`, `db::email_requests`, and `db::github_requests`.
- `src-tauri/crates/haruspex-core/src/http_api/{mod.rs,auth.rs,routes.rs,sse.rs,guest_scope.rs,web_interaction.rs}` (new) — unified Axum router operating directly on `Arc<HaruspexCore>`:
  - Token/cookie/trusted-host auth distinguishing `Role::Owner` (full Home, Chat, Code, Notebooks, Jobs, Settings — interactive Desktop Shell PTYs remain Desktop-only) and `Role::Guest { scopes, allowed_tools, conversation_id }` (scoped chat + allowed tools + interactive prompts).
  - REST/JSON endpoints covering `home`, `chat`, `code`, `notebooks`, `jobs`, `settings`, `blobs` (images + range audio via `haruspex_core::services::blobs` moved in Phase 06), and `prompts/reply`, scrubbing all HTTP error bodies through `SecretRedactor`.
  - `/api/v1/events` SSE endpoint subscribing to `EventBus`, filtering events by `Role`/scope, and emitting `resync` on `CoreEvent::ResyncRequired`.
  - Per-turn `WebInteractionDelegate` passed to every web-originated turn so `ask_user_question` and approvals emit `CoreEvent::PromptRequest` over SSE and resolve via `/api/v1/prompts/reply` without touching the Desktop window. Web turns unconditionally pass `None` for `ExternalToolDelegate` (never touching any Desktop WebView even when Desktop is open), returning a clear unavailable message for Desktop-only JS tools (`run_python`, `.pptx`/`.docx`/`.odt` builders, `render_3d_preview`).
- `src-tauri/src/owner/server.rs`, `src-tauri/src/remote/server.rs` — mount `haruspex_core::http_api` directly onto `Arc<HaruspexCore>`, bypassing all `EngineHub::call()` and `remote::relay` calls to the main WebView.
- `src-tauri/src/peers/{client.rs,manager.rs,commands.rs}` — call remote peers' `haruspex_core::http_api` directly from Rust and serve incoming peer requests directly from local `Arc<HaruspexCore>` (2-hop Rust↔Rust).
- `src/web/{App.svelte,api.ts,store.svelte.ts,components/GuestView.svelte}` — add Guest-role session handling to `src/web/` (reads role/scopes from `/api/v1/session`, renders scoped Chat + prompt cards + QR pairing view for Guest links while keeping full Home/Chat/Code/Notebooks/Jobs/Settings for Owner sessions), wired to `/api/v1/events` SSE and direct core endpoints.
- `vite.web.config.ts`, `src-tauri/build.rs` — bundle the unified `src/web/` assets for both Owner and Guest routes.

## Steps

1. Update `src-tauri/crates/haruspex-core/Cargo.toml` (`axum`, `rcgen`, `rustls`, `tokio-rustls`, `qrcode`) and implement `haruspex-core::services::home`.
2. Implement `haruspex-core::http_api` directly over `Arc<HaruspexCore>` with strict `Role::Owner` vs `Role::Guest` scope checks, rate-limited token auth, CSRF origin/header guards, cached image & range-request audio serving (via `haruspex_core::services::blobs`), per-turn `WebInteractionDelegate` (`/api/v1/prompts/reply`), `SecretRedactor` scrubbing on error responses, and `/api/v1/events` SSE with `Last-Event-ID` / `resync`.
3. Update `src-tauri/src/owner/server.rs` and `src-tauri/src/remote/server.rs` to mount `haruspex_core::http_api` directly, bypassing `EngineHub` and `remote::relay`.
4. Update `src-tauri/src/peers/` so outgoing peer calls originate from Rust and incoming peer requests execute directly on local `Arc<HaruspexCore>` with zero WebView hops.
5. Update `src/web/` (`App.svelte`, `api.ts`, `store.svelte.ts`, `components/GuestView.svelte`) and `vite.web.config.ts` / `src-tauri/build.rs` so Owner and Guest routes both serve the unified `src/web/` Svelte bundle.
6. Port and expand `owner::server::tests`, `remote::server::tests`, and `src/web/web.test.ts` to verify both Owner and Guest flows end-to-end against `haruspex_core::http_api`.

## Build gate

- `cargo check --manifest-path src-tauri/Cargo.toml -p haruspex-core`
- `cargo test --manifest-path src-tauri/Cargo.toml --workspace http_api home owner remote peers`
- `npm run build` (both Desktop and unified `src/web/` via `vite.web.config.ts` build cleanly)
- `make check`

## Test plan

- Run Rust HTTP integration tests verifying: Owner token/cookie/trusted-host auth, Guest link scope isolation (Guest cannot access Owner settings, home, jobs, or other conversations), SSE `Last-Event-ID` resync after lag, web `ask_user_question` round-trip isolated from any concurrent Desktop turn, `SecretRedactor` scrubbing on HTTP error responses, cached image + range audio streaming, and 2-hop peer-to-peer turn execution between two in-process `HaruspexCore` instances.
- Run `src/web/web.test.ts` covering both Owner and Guest UI modes.
- Manual LAN test: open both an Owner session and a Guest QR link from a phone browser while the Desktop window is minimized/backgrounded, run a streaming chat turn, and verify zero WebView errors.

## Commit

`feat(web-peers): unify Owner and Guest on src/web/ over haruspex-core HTTP/SSE and direct peer routing`

## Rollback

Because the legacy TS agent loop, `EngineHub`, `remote::relay`, and `remote/client/` are not deleted until Phase 12, reverting `owner/server.rs`, `remote/server.rs`, `peers/`, and `src/web/` cleanly restores the previous bridge if a regression appears in LAN testing.
