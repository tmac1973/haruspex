# Phase 01 — Projects Folder and New Project Mode

**Depends on:** nothing · **Enables:** creating deployed projects (05)

## Goal
The user sets a projects folder once, then starts a session in a new project by typing its name. This phase has no connection to App Toolchest and ships by itself.

## Files touched
- `src-tauri/crates/haruspex-services/src/code/project.rs` (new), `code/mod.rs` — create a project folder and repository.
- `src-tauri/crates/haruspex-core/src/services/host_folders.rs` — share `check_folder_name`.
- `src-tauri/crates/haruspex-services/src/owner/host_rpc.rs`, `src-tauri/src/db_commands.rs`, `src-tauri/src/lib.rs`, `src-tauri/src/rpc_manifest.rs` — command `code_project_create`.
- `src-tauri/crates/haruspex-core/src/settings/{personal,sections}.rs`, `src/lib/stores/settings/{types,defaults,loader}.ts` — new keys.
- `src/lib/components/settings/CodeSection.svelte`, `src/lib/components/code/NewSessionDialog.svelte` and its test, `src/lib/code/db.ts`.
- `docs/guide/{code,settings,settings-tools,code-windows}.md`, `docs/showcase/`.

## Steps
1. Add three personal settings in the Code section: `codeProjectsFolder` (default empty), `codeProjectsWslDistro` (default empty, meaning this PC) and `codeNewSessionMode` (`new` or `existing`, default `existing`). None is a house default, because folders belong to one person.
2. Add **Projects folder** to Settings → Code, outside `InstanceOnly`, with the folder picker and, on Windows, the location list that the dialog already uses. Choosing a folder checks that it exists.
3. `code_project_create {parent, wsl_distro, name}` returns the new folder's location. It validates the name with `check_folder_name`, creates the directory exclusively so an existing one is never reused, and runs `git init -b main` through `git::Place`, which covers WSL. If `git init` fails, it removes the folder it made. When git is not installed, it keeps the folder and returns a notice.
4. In the browser client the parent must pass the user's folder check, as in `code_session_create`. The command needs the `Drive` access level.
5. The dialog gets a **New project** / **Existing folder** switch below **Where**. New project shows a name field, the resulting path, and the projects folder. When no folder is set, it shows a **Choose projects folder…** button that saves the setting. Enter starts the session.
6. Existing folder keeps the present controls and behaviour. The worktree option appears only there, because a new repository has no commit. Selecting another computer in **Where** hides the switch and shows today's fields.
7. Remember the mode after a successful start. A new project also updates `codeLastRoot`.

## Build gate
`cargo fmt --manifest-path src-tauri/Cargo.toml --all -- --check`, `cargo clippy --locked --manifest-path src-tauri/Cargo.toml --workspace -- -D warnings`, `cargo test --locked --manifest-path src-tauri/Cargo.toml --workspace`, `./scripts/export-ipc-types.sh` with no further changes, `npm run lint`, `npm run format:check`, `npm run check`, `npm test`

## Test plan
- Rust: creation, an existing name, path separators and `..` in names, a missing parent, a parent outside a user's folders, and removal after a failed `git init`.
- Component: switching modes, no folder set, the error for a taken name, and an unchanged **Where** flow. All present dialog tests still pass.
- Manual: Linux desktop, Windows with a WSL projects folder, and the browser client of `haruspex-server`.

## Commit
`feat(code): start a session in a new project by name`

## Rollback
Revert the commit. Unknown settings keys are ignored, and created projects are ordinary folders.
