# Phase 06 — Deploy Chip and Publish Button

**Depends on:** 02, 03, 04 · **Enables:** adding existing projects from the header (07)

## Goal
A session shows where its project deploys. The user can open both sites and publish from the header.

## Files touched
- `src/lib/components/code/DeployChip.svelte`, `PublishDialog.svelte` and tests (new).
- `src/lib/components/code/CodeSessionHeader.svelte`, `src/lib/code/sessionView.ts`, `src/lib/peers/remoteCodeSession.svelte.ts` — a `deploy` capability, off for sessions on other computers.
- `src/lib/stores/deploy.svelte.ts`, `src/lib/components/McpApprovalModal.svelte`.
- `src-tauri/crates/haruspex-services/src/app_toolchest/publish.rs` (new), `owner/host_rpc.rs`, `src-tauri/src/rpc_manifest.rs`, `src-tauri/src/lib.rs`.
- `docs/guide/{code,app-toolchest}.md`.

## Steps
1. Show the chip after the branch and pull request when the folder has a target. Its menu has **Open preview**, **Open live**, **Open in App Toolchest**, **Reconnect** and **Disconnect project**. Disconnect says that the app itself stays.
2. Refresh the status with `app_status` and `app_sync_status` when the session opens, after a turn ends and after publishing. Do not poll while idle. The states are: up to date, preview ahead of live, never published, and unreachable.
3. **Publish** opens a dialog that names the commit on the preview, the commit on live, and any local commits on the target's branch or uncommitted changes that will not be included. It publishes exactly the preview commit shown.
4. Confirming starts `app_promote` with that commit and follows its job. The dialog shows the step and has **Cancel**. The job continues if the dialog closes, and a toast reports the result.
5. A failure shows the error and log tail, with **Ask the agent to fix it**, which puts the error in the message box and does not send it.
6. When the agent asks to promote, the approval from phase 04 names the app, the exact commit and the live address in `McpApprovalModal.svelte`.
7. Disable Publish while the preview is still syncing, when the preview commit is already live, and in read-only sessions. On `haruspex-server` only admins see it.
8. **Reconnect** calls `deploy_reconnect`. If the server says that haruspex has no grant for the app, explain how to grant it on the Connections page.

## Build gate
`cargo fmt --manifest-path src-tauri/Cargo.toml --all -- --check`, `cargo clippy --locked --manifest-path src-tauri/Cargo.toml --workspace -- -D warnings`, `cargo test --locked --manifest-path src-tauri/Cargo.toml --workspace`, `./scripts/export-ipc-types.sh` with no further changes, `npm run lint`, `npm run format:check`, `npm run check`, `npm test`

## Test plan
- Rust with a mock server: publish success, build failure, cancel, and a preview commit that changed after the dialog opened. The commit shown is the one promoted.
- Component: each chip state and each reason for disabling Publish; a session on another computer has no chip.
- Manual: publish, break the build, publish again, use the fix button, and publish the fix.

## Commit
`feat(code): show the deploy target and publish from the session header`

## Rollback
Revert the commit. The agent can still promote with approval, and App Toolchest's own UI can publish.
