# Phase 04 — Agent Rules for Deploys

**Depends on:** 02, 03 · **Enables:** 05, 06, 07; no deploy interface ships before these rules

## Goal
In a project with a deploy target, the agent knows how to use the preview, works on it without prompts, and cannot change the live site or its data without a yes from the user. This also holds for apps where preview and live still share one database, which is every app until app-toolchest phase 06.

## Files touched
- `src-tauri/crates/haruspex-services/src/mcp/catalog.rs` and the bundled catalog — tool policy fields.
- `src-tauri/crates/haruspex-services/src/mcp/core_bridge.rs`, `src-tauri/crates/haruspex-core/src/tools/mcp.rs`, `tools/mcp/access.rs`, `tools/mcp/tests.rs`.
- `src/lib/delegates/hostedTools.ts`, `src/lib/agent/tools/mcp.ts`, `src/lib/agent/tools/_mcpNames.ts`, `src/lib/stores/mcpApproval.svelte.ts`, `src/lib/components/McpApprovalModal.svelte`.
- `src-tauri/crates/haruspex-core/src/code/turn.rs`, `src-tauri/crates/haruspex-core/src/prompts/code.rs` — `DeployNote`.
- `src-tauri/crates/haruspex-core/src/tools/native/interaction.rs`, `src/lib/shell/riskyCommands.ts` — pushes that need a question.
- `src-tauri/crates/haruspex-core/src/tools/registry.rs`, `src-tauri/crates/haruspex-services/src/host_tools/command.rs` — `CommandHost` tells core the project's target, its shared-data state and what a push contains.
- `docs/guide/app-toolchest.md`.

## Steps
1. Add three optional lists to a catalog entry: `hiddenTools`, `alwaysAskTools` and `projectTools`. The bridge exposes them for a server through its `entry_id`.
2. For App Toolchest:
   - `hiddenTools`: `apps_create`, `app_connect`. Haruspex calls them itself; the model is never offered them, and a call by name is refused.
   - `alwaysAskTools`: `app_promote`, `app_rollback`, `app_exec`.
   - `projectTools`: `app_restart`, `app_backup`, `job_cancel`.
   - Default on: every tool the server marks read-only, by a new entry flag `readOnlyToolsOn`, so tools that later servers add (`template_guide`, `db_query`) work without a haruspex release. The project tools, `app_promote` and `app_rollback` are also on. `app_exec` is off.
3. `approved()` handles always-ask tools first. Neither **Always allow** nor an approval for the session skips the question, and the dialog does not offer those choices. The payload carries `alwaysAsk: true`, as commands already do. If nobody can answer, as in a background job or a subtask, the call is refused.
4. A project tool runs without asking only when its `app` argument is the deploy target of the session's folder. `job_cancel` runs without asking only for a job id that a tool call in this session returned, so the agent cannot cancel the user's own Publish. In every other case it asks.
5. Apply the same rules in the window's tool path and in core, with the same test cases for both.
6. When the session folder has a target, make the App Toolchest server available to that session even if the session has its own server list. Read-only sessions still get only read-only tools.
7. Add `DeployNote {app, template, preview_url, live_url, branch, split_data, linked_worktree}` to the Code prompt. It says: read the project's `AGENTS.md`; push `main` to `toolchest` to update the preview; then check `app_sync_status` and `preview_console`; publishing asks the user. In a linked worktree it adds that only the target's branch deploys, so the work must be merged into it before it is pushed. When the target's `branch` is not `main`, the command is `git push toolchest <branch>:main`.
8. A plain `git push toolchest main` already runs without a prompt. Add a test that keeps this true for apps with separate data.
9. Shared data. When `app_status` has no `split_data: true` and the app has a live commit, a push can change live data. In that state, a `git push` to `toolchest` asks first when the commits to be pushed touch `pb_migrations/` or `pb_hooks/`, or when haruspex cannot tell; `app_restart` also asks. A push counts when its remote, named or default, has the App Toolchest address; a cloned project pushes there with a bare `git push`. A command that also commits or merges, or whose push cannot be parsed, is a case where haruspex cannot tell. The question says that the change reaches the live database. Neither auto-approve nor a session approval skips it. `DeployNote` explains this to the agent. An app that was never published works without these questions.
10. Forced pushes do not ask today. Add `git push` with `--force`, `--force-with-lease`, `-f` or a `+` refspec to the risky commands in both lists, for every remote.
11. Approve exactly what runs. Before asking about `app_promote`, settle the exact commit. With no `ref` or with `main`, use `mainHead` from `app_sync_status`. Accept a full commit id as it is. Refuse any other value and tell the agent to pass a full commit id, because a branch or short id can mean something else on the server. Before asking about `app_rollback` without an id, read the target from `app_promotions`. Show that value and send it in the call.

## Build gate
`cargo fmt --manifest-path src-tauri/Cargo.toml --all -- --check`, `cargo clippy --locked --manifest-path src-tauri/Cargo.toml --workspace -- -D warnings`, `cargo test --locked --manifest-path src-tauri/Cargo.toml --workspace`, `./scripts/export-ipc-types.sh` with no further changes, `npm run lint`, `npm run format:check`, `npm run check`, `npm test`

## Test plan
- Rust and TypeScript, same table: each tool class with the right app, another app, no target, **Always allow** stored, auto-approve on, a read-only session and an unattended turn.
- Rust and TypeScript: a push with and without migrations, for shared data, separate data and a never-published app; each spelling of a forced push.
- Rust: bare `git push`, a push by URL, and `git commit … && git push` with shared data; a branch name as `ref` is refused.
- Rust: a push to `main` while the promote question is open does not change the promoted commit.
- Rust: a new read-only tool from the server is on without a catalog change.
- Rust: hidden tools are absent from the offered list and refused by name.
- Rust: snapshot of the prompt with and without a target, and in a linked worktree.
- Manual: a session pushes and takes a screenshot with no prompt, then asks before it promotes.

## Commit
`feat(code): let the agent use the preview freely and ask before publishing`

## Rollback
Revert the commit before any later phase ships. If later phases have shipped, revert those first, because this phase protects the live site.
