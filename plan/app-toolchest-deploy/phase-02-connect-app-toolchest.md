# Phase 02 — Connect to App Toolchest

**Depends on:** app-toolchest phase 02 · **Enables:** 03, 04

## Goal
The user connects haruspex to one App Toolchest server in Settings with one browser sign-in, and haruspex can call it directly.

## Files touched
- `src-tauri/crates/haruspex-services/src/app_toolchest/{mod,detect,client,types}.rs` (new), `src/lib.rs` of that crate.
- `src-tauri/crates/haruspex-services/src/mcp/catalog.rs` and the bundled catalog — a kind for a server the user hosts, and the App Toolchest entry.
- `src-tauri/crates/haruspex-services/src/owner/mcp_rpc.rs`, `src-tauri/src/rpc_manifest.rs`, `src-tauri/src/lib.rs` — commands.
- `src/lib/components/settings/AppToolchestSection.svelte` and test (new), `CodeSection.svelte`, `McpCatalogBrowser.svelte`.
- `src/lib/stores/appToolchest.svelte.ts` and test (new).
- `docs/guide/app-toolchest.md` (new), `docs/guide/mcp-servers.md`, `docs/showcase/`.

## Steps
1. Add `Acquisition::SelfHosted { default_url }` to the catalog. It allows plain HTTP and has no fixed address. The `app-toolchest` entry uses it with `http://localhost:8080`. The MCP catalog browser shows the entry, and its button opens Settings → Code → App Toolchest.
2. The connection is an ordinary `McpServerSource::Remote` server with `entry_id: "app-toolchest"`, so the supervisor, secret store, token refresh and auto-start all work unchanged. At most one server may have this entry id. Its access defaults are Code on, Chat off and Shell off.
3. `app_toolchest_probe {url}` requests `<url>/api/info` with a 3-second limit, checks `name == "app-toolchest"` and returns version and MCP address. Opening the settings section probes the default address when nothing is configured.
4. If the reported `mcp_url` has a different host from the address entered, stop and explain that the server is set up for the other address, with a link to the App Toolchest LAN guide. Its access tokens are valid only for the address it reports.
5. If a hand-added remote server already has this MCP address, offer to use it. Accepting sets the `entry_id` on that server and keeps its id, sign-in and app grants.
6. Sign in through the existing OAuth flows: `sign_in` on the desktop, `start_from_browser` in the browser client. The text before sign-in tells the user to allow **Create new apps**. The guide says that, after signing in again, the old haruspex connection can be removed on App Toolchest's Connections page, which also revokes its git tokens.
7. `client.rs` calls tools through `McpSupervisor::call_tool` and decodes them into typed results: `templates_list`, `apps_list`, `apps_create`, `app_connect`, `app_status`, `app_sync_status`, `app_promote`, `job_status` and `job_cancel`. A job wait repeats `job_status` with `wait_sec: 20`. The types accept unknown job types, steps and statuses, so a newer server does not break this release. It never logs results, because `app_connect` returns a token.
8. The store exposes one state: `not_configured`, `offline`, `sign_in`, `too_old` (no `job_status` tool), `cannot_create` or `ready`. `cannot_create` comes from `canCreateApps` in `apps_list` and links to the Connections page of App Toolchest.
9. The section shows the address, the state, **Sign in**, **Open App Toolchest** and **Disconnect**. For an address that is not loopback it says "Traffic to this server is not encrypted." On `haruspex-server`, all commands in this phase require an admin, and the option to share a server with other users is refused for this entry.

## Build gate
`cargo fmt --manifest-path src-tauri/Cargo.toml --all -- --check`, `cargo clippy --locked --manifest-path src-tauri/Cargo.toml --workspace -- -D warnings`, `cargo test --locked --manifest-path src-tauri/Cargo.toml --workspace`, `./scripts/export-ipc-types.sh` with no further changes, `npm run lint`, `npm run format:check`, `npm run check`, `npm test`

## Test plan
- Rust with a mock server: probe success, wrong product, timeout and a different reported address; each state; adopting an existing server keeps its id and secrets; a second entry is refused.
- Rust: a non-admin user is refused, and the server cannot be shared.
- Rust: a result with an unknown status decodes.
- Component: every state shows its text and action.
- Manual: a local server, a LAN server, a stopped server, and signing in again after sign-out. App Toolchest offers the earlier grants again.

## Commit
`feat(mcp): connect to an App Toolchest server from Settings`

## Rollback
Revert the commit. The saved server stays as a hand-usable remote server without its catalog entry.
