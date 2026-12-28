# Phase 07 — Deploy an Existing Project

**Depends on:** 05, 06, and app-toolchest phase 09 · **Enables:** nothing further; it completes the plan

## Goal
An existing folder can deploy to App Toolchest, from the New session dialog or from the header of an open session. The agent adapts the project before its first push.

## Files touched
- `src/lib/components/code/NewSessionDialog.svelte`, `DeployFields.svelte`, `CodeSessionHeader.svelte` and tests.
- `src/lib/components/code/AddDeployDialog.svelte` and test (new).
- `src-tauri/crates/haruspex-services/src/app_toolchest/provision.rs`, `client.rs`.
- `src-tauri/crates/haruspex-core/src/prompts/code.rs` — the first-push state of `DeployNote`.
- `docs/guide/{code,app-toolchest}.md`, `docs/showcase/`.

## Steps
1. Show **Deploy to** in Existing folder mode, and **Deploy…** in the header of a session without a target. Offer only templates with `supports_empty: true`. When the server offers none, say that App Toolchest must be updated.
2. A folder that already has a target shows that target instead of the choice.
3. The folder must be a git repository. If it is not, offer **Create a git repository here**, which runs `git init -b main` and commits nothing.
4. If the repository already has a remote named `toolchest` that haruspex did not make and it points to the connected server, offer to use its app. Accepting replaces the URL, which often contains a token, with the clean one and stores a new credential through `deploy_reconnect`, which also updates other clones of that app. If haruspex has no grant for that app, explain how to give it on the Connections page and change nothing. If the remote points elsewhere, stop and ask the user to rename it. Never replace a remote silently.
5. Provisioning calls `apps_create` with `empty: true`, connects, adds the remote and credential settings, and saves the target. It changes no project file and pushes nothing.
6. While the app waits for its first push, `DeployNote` tells the agent to call `template_guide`, compare the project with it, explain the changes needed, make them, commit, and push `main`. When the local default branch has another name, ask in the dialog which local branch deploys, with the current branch preselected, and save it as the target's `branch`. The note and every later push instruction then use `git push toolchest <branch>:main`.
7. After provisioning, put this suggested message in the box without sending it: "Prepare this project for App Toolchest and push it to the preview."
8. The chip shows **Waiting for first push**, and Publish is disabled until the preview works.

## Build gate
`cargo fmt --manifest-path src-tauri/Cargo.toml --all -- --check`, `cargo clippy --locked --manifest-path src-tauri/Cargo.toml --workspace -- -D warnings`, `cargo test --locked --manifest-path src-tauri/Cargo.toml --workspace`, `./scripts/export-ipc-types.sh` with no further changes, `npm run lint`, `npm run format:check`, `npm run check`, `npm test`; `npm run e2e:ui`

## Test plan
- Rust: a repository with history, a non-repository, a conflicting remote, an adoptable remote with a token in its URL, an app without a grant, and a default branch named `master`. In each case the working tree is unchanged after provisioning.
- Component: old server, existing target, and both entry points.
- Manual: deploy an existing Vite project with history, a plain HTML project, and a project with its own Node server. The agent brings each one to a working preview and then publishes it.

## Commit
`feat(code): deploy an existing project to App Toolchest`

## Rollback
Revert the commit. Projects that were connected keep their targets. The note for a first push disappears, but the agent can still follow the project's `AGENTS.md`.
