# Phase 05 — Deploy to App Toolchest from the New Session Dialog

**Depends on:** 01, 02, 03, 04 · **Enables:** the main user flow; 07

## Goal
Choosing App Toolchest in the New session dialog creates the app, puts its starter project in the projects folder and opens a session that can push at once.

## Files touched
- `src/lib/components/code/NewSessionDialog.svelte` and test.
- `src/lib/components/code/DeployFields.svelte`, `DeployProgress.svelte` and tests (new).
- `src/lib/stores/deploy.svelte.ts` and test (new), `src/lib/code/appName.ts` and test (new).
- `src-tauri/crates/haruspex-core/src/settings/{personal,sections}.rs`, `src/lib/stores/settings/{types,defaults,loader}.ts` — `codeLastDeploy`, `codeLastTemplate`.
- `e2e/ui/code.spec.ts`, `docs/guide/{code,app-toolchest}.md`, `docs/showcase/`.

## Steps
1. In New project mode, add **Deploy to** with **Nowhere** and **App Toolchest**. The last choice is remembered. If the server is not connected, the second choice is followed by the reason and a link to Settings → Code → App Toolchest. On `haruspex-server` only admins see the field.
2. With App Toolchest selected, show **Template**, filled from `templates_list` with title and description. A new server-side template appears without a haruspex release. With a single template, show its name as text.
3. Show **App name**, derived from the project name: lowercase, other characters turned into dashes, 3–32 characters, starting with a letter. The user can edit it. Validate it with the same rules as App Toolchest and show the server's error when the name is taken.
4. Start runs the provisioning operation from phase 03. The dialog shows its steps and a **Cancel** button. Provisioning clones into the projects folder, so `code_project_create` is not called.
5. On success, open the session in the clone. Its `main` branch has the starter commit.
6. On failure, show the error with **Retry** and, when the app exists already, the sentence "The app <name> was created in App Toolchest." Closing the dialog leaves nothing half-made in the projects folder.
7. Closing the dialog during provisioning asks whether to cancel.

## Build gate
`cargo fmt --manifest-path src-tauri/Cargo.toml --all -- --check`, `cargo clippy --locked --manifest-path src-tauri/Cargo.toml --workspace -- -D warnings`, `cargo test --locked --manifest-path src-tauri/Cargo.toml --workspace`, `./scripts/export-ipc-types.sh` with no further changes, `npm run lint`, `npm run format:check`, `npm run check`, `npm test`; `npm run e2e:ui`

## Test plan
- Component: every connection state, template list, name derivation and validation, progress, failure, retry and cancel.
- UI test: the complete flow against a mocked backend.
- Manual against a real server: new project, first push, preview; server stopped before and during creation; the browser client.
- Check that cancelling during app creation leaves the name free.
- Check that a session with **Nowhere** starts when App Toolchest is offline, with no delay from probing.

## Commit
`feat(code): create and deploy a new project to App Toolchest`

## Rollback
Revert the commit. Projects that were already created keep their target and agent rules from phases 03 and 04.
