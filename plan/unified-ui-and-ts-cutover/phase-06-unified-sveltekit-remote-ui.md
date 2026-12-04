# Phase 06 — Unified SvelteKit SPA for Remote Owner & Guest on Single Axum Server

**Depends on:** Phases 01, 02, 03, 04, 05 · **Enables:** Phases 07, 08

## Goal

Serve the single normal SvelteKit SPA (`build/`) directly from one unified Axum HTTP/TLS server (combining Owner LAN/TLS access, Guest invite links, and Peer routing onto `haruspex_core::http_api::build_router`) so Remote Owner gets full feature parity and Remote Guest gets the single-conversation scoped Chat view in the exact same UI. Add browser authentication/pairing UI (`HttpOnly; SameSite=Strict` cookie exchange), route all media URLs through `mediaUrl()`, gracefully adapt desktop-only OS actions when `!isTauriRuntime()`, and add Playwright browser E2E tests covering both Remote Owner and Remote Guest flows.

## Files touched

- `src-tauri/crates/haruspex-core/src/http_api/static_spa.rs` (new) — serves static files from a configured `PathBuf` pointing to the SvelteKit `build/` directory on disk, with `index.html` SPA fallback and proper `Content-Type` / `Cache-Control` headers.
- `src-tauri/crates/haruspex-core/src/http_api/routes.rs` — mount `static_spa` fallback alongside `/api/v1/*` and add Owner pairing-code exchange support to `POST /api/v1/auth/session`.
- `src-tauri/src/owner/mod.rs`, `src-tauri/src/owner/server.rs` — replace `EngineHub` dispatch and `web-client/` static serving with `haruspex_core::http_api::build_router(...)` serving the unified SvelteKit `build/` directory from `app.path().resource_dir()/build` (falling back to `../build` in dev builds), handling Owner tokens/pairing, Guest invite tokens, and Peer `/api/v1/peer/turn` on one listener.
- `src-tauri/src/remote/commands.rs`, `src-tauri/src/remote/mod.rs` — register/revoke Guest invite tokens directly in the unified `AuthConfig` instead of spawning a second `remote::server` listener.
- `src/lib/stores/sessionRole.svelte.ts` (new) — resolves `GET /api/v1/session` in browser mode (`unauthenticated` | `owner` | `guest { conversationId, allowedTools }`), bypassing auth check on Desktop (`isTauriRuntime() === true` → always `owner`).
- `src/lib/components/RemoteAuthGate.svelte` (new) — browser login/pairing/guest-invite exchange screen calling `POST /api/v1/auth/session` (sets `HttpOnly; SameSite=Strict` cookie) and handling `?invite=` query links automatically.
- `src/routes/+layout.svelte` — remove `startEngine()` (`EngineHub`) startup; gate rendering on `sessionRole`: in browser mode show `RemoteAuthGate` when unauthenticated, full responsive SvelteKit app when `owner`, and scoped single-conversation Chat view (hiding nav/tabs/settings/sidebar) when `guest`.
- `src/lib/components/**` & `src/routes/**` — switch all `haruspex-img:` / `haruspex-audio:` / `haruspex-video:` / `haruspex-artifact:` URL builders to `mediaUrl(kind, id)`; replace native Tauri file pickers with `<input type="file">` fallback when `!isTauriRuntime()`; hide desktop-only UI (popout windows, tray/autostart toggles) when `!isTauriRuntime()`; ensure responsive mobile layout for phone browsers.
- `src-tauri/tauri.conf.json` — add `"../build/"` to `bundle.resources` (so packaged apps serve `build/` directly from `resource_dir()` with zero binary bloat), remove `"web-client/"` from `bundle.resources`, and simplify `beforeBuildCommand` to `"npm run build"`.
- `e2e/remote-unified.spec.ts` (new) — Playwright browser E2E tests verifying: (1) unauthenticated browser sees `RemoteAuthGate`, (2) Owner logs in via cookie auth and uses full Chat/Jobs/Settings/Home over HTTP+SSE, (3) Guest opens invite link, sees only their single scoped conversation, streams a reply + answers an `ask_user_question` prompt, and receives `403` on Owner RPC/media routes.

## Steps

1. Add `static_spa.rs` to `haruspex-core::http_api` serving the SvelteKit `build/` directory from disk with SPA fallback to `index.html`.
2. Rewire `src-tauri/src/owner/server.rs` and `src-tauri/src/remote/commands.rs` onto the single unified Axum server backed by `haruspex_core::http_api::build_router(...)`, resolving the SPA directory from `resource_dir()/build` (or `../build` in dev mode) and registering both Owner tokens/pairing codes and Guest invite tokens in the shared `AuthConfig`.
3. Implement `src/lib/stores/sessionRole.svelte.ts` and `src/lib/components/RemoteAuthGate.svelte` using `POST /api/v1/auth/session` (`HttpOnly; SameSite=Strict` cookie).
4. Update `src/routes/+layout.svelte` to remove `startEngine()` and render `RemoteAuthGate` when unauthenticated in browser, single-conversation scoped Chat when `Role::Guest`, and full responsive UI when `Role::Owner` (Desktop or Remote).
5. Audit and switch all custom-scheme media URLs to `mediaUrl()` and guard desktop-only OS actions (native file dialog, multi-window popouts, tray/autostart controls) with `isTauriRuntime()`.
6. Update `src-tauri/tauri.conf.json` to bundle `../build/` in `bundle.resources`, remove `web-client/`, and set `beforeBuildCommand` to `"npm run build"`.
7. Add and run `e2e/remote-unified.spec.ts` Playwright tests against the live unified Axum server for both Owner and Guest flows.

## Build gate

- `cargo check --manifest-path src-tauri/Cargo.toml -p haruspex-core`
- `node scripts/check-rust-cycles.mjs`
- `cargo clippy --manifest-path src-tauri/Cargo.toml --workspace --all-targets -- -D warnings`
- `cargo test --manifest-path src-tauri/Cargo.toml -p haruspex-core --test http_api_integration`
- `npm run build` (single SvelteKit build)
- `npx playwright test e2e/remote-unified.spec.ts`
- `make check`

## Test plan

- Playwright E2E verifies full Remote Owner flow (pairing/login → cookie auth → Chat streaming, Jobs, Home, Settings, media rendering via `/api/v1/media/*`).
- Playwright E2E verifies Remote Guest flow (invite link → cookie auth → nav/tabs hidden → single-conversation Chat streaming + `ask_user_question` prompt reply → `403` enforced on Owner RPCs and other conversations).
- Manual mobile viewport test (390×844) confirms usable responsive layout for Owner and Guest.

## Commit

`feat(web): serve unified SvelteKit SPA for Remote Owner and Guest over single haruspex-core Axum server`

## Rollback

Revert the commit; legacy `src/web/`, `src/lib/engine/`, and `src-tauri/src/remote/` files are not deleted until Phase 07.
