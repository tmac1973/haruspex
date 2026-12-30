# Phase 03 — App Toolchest's Tools for Permitted Users

**Depends on:** 02 · **Enables:** the agent's part of pushing (04) and the settings (05)

## Goal
The agent of a permitted user can use App Toolchest's tools for that user's apps, and for nothing else.

## Files touched
- `src-tauri/crates/haruspex-core/src/tools/mcp/access.rs`: offer the connection to permitted users.
- `src-tauri/crates/haruspex-core/src/tools/{mcp,deploy}.rs`, `prompts/code.rs`: a check before every call.
- `src-tauri/crates/haruspex-services/src/app_toolchest/{rules,access,rules_tests}.rs`.
- `src-tauri/crates/haruspex-services/src/owner/mcp_rpc.rs`: what such a user reads about the server.

## Steps
1. `servers_json_for` includes the App Toolchest entry for a user who may deploy. It carries the name and the tool switches, without address, certificate or sign-in state. The entry still can't be marked **Everyone**.
2. Being on that list also opens `mcp_server_logs`, `mcp_server_status`, `mcp_connection_info` and `mcp_list_tools`, which check only `server_usable`. For this entry and a user who isn't an admin, the first is refused, the second returns only whether it runs, the third returns nothing (a refusal would show as an error in Settings), and the last lists only the tools of steps 4 and 5.
3. Every call to an App Toolchest tool by a user who isn't an admin goes through `DeployHost::check`, including read-only tools that run without a question today. It works from a list of allowed tools. A tool that isn't on the list, such as one a later server adds, is refused.
4. Allowed with an `app` that is theirs, by `access::may_use` with its check of the `app_id`: `app_status`, `app_sync_status`, `app_logs`, `app_restart`, `app_promote`, `app_rollback`, `app_promotions`, `app_backup`, `app_backups`, `preview_url`, `preview_screenshot`, `preview_console`, `pb_collections`, `pb_records`, `pb_migrations` and `db_query`.
5. Allowed without an app: `templates_list`, `template_guide` and `pb_migration_example`. `apps_list` is allowed, and haruspex removes other people's apps from its answer before the agent sees it. `job_status` and `job_cancel` work for jobs haruspex started for that user; jobs are recorded with their user.
6. Never offered: `app_exec`, `apps_create`, `apps_lookup` and `app_connect`. Haruspex doesn't read MCP resources, so App Toolchest's need no rule.
7. The questions stay the same: publishing and rolling back always ask, and a background job is refused.
8. The deploy note in the prompt names only the session's own app. Until phase 04 it says that this user's projects can't be pushed, instead of naming a `git push` that would fail.

## Build gate
`cargo fmt --manifest-path src-tauri/Cargo.toml --all -- --check`, `cargo clippy --locked --manifest-path src-tauri/Cargo.toml --workspace -- -D warnings`, `cargo test --locked --manifest-path src-tauri/Cargo.toml --workspace`, `./scripts/export-ipc-types.sh` with no further changes, `node scripts/check-rust-cycles.mjs`, `npm run lint`, `npm run format:check`, `npm run check`, `npm test`, `npm run e2e:ui`

## Test plan
- Rust: read App Toolchest's tool list, as recorded in `docs/reference/mcp-tools.md` there and copied to a fixture, and check that every tool is either allowed or refused by name.
- Rust: each allowed tool with the user's app, another user's app, an admin's app, an unknown app, a missing `app` and one that isn't a string.
- Rust: `apps_list` and error messages reveal no other app; a job of another user is refused; permission withdrawn between two calls of one turn.
- Rust: the four `mcp_*` commands show such a user no log, address, certificate or other tool.
- Rust: an admin and the desktop see no change.

## Commit
`feat(server): let permitted users' agents use App Toolchest for their own apps`

## Rollback
Revert the commit. Permitted users then have no App Toolchest tools.
