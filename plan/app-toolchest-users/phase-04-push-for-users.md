# Phase 04 — Haruspex Pushes

**Depends on:** 02, 03 · **Enables:** deploying without Shell access (05)

## Goal
Haruspex commits and pushes a project to its own app. The agent has a tool for it and the header has **Push**, so nobody needs a shell or sees the token.

## Files touched
- `src-tauri/crates/haruspex-services/src/app_toolchest/upload.rs` and test (new).
- `src-tauri/crates/haruspex-core/src/tools/deploy.rs`, `tools/registry.rs`, `prompts/code.rs`: the `deploy_push` tool and the note.
- `src-tauri/crates/haruspex-services/src/app_toolchest/{credentials,provision,existing}.rs`, `owner/host_rpc.rs`, `src-tauri/src/code_tools/deploy.rs`, `src-tauri/src/{lib,rpc_manifest}.rs`.
- `src/lib/components/code/{DeployChip,PushDialog}.svelte` and tests, `src/lib/code/sessionDeploy.svelte.ts`.
- `docs/guide/app-toolchest.md`.

## Steps
1. `deploy_push` takes a commit message and an optional list of files; without the list it commits every change git doesn't ignore. It has no argument for an app, a branch or a remote: those come from the project's target. With nothing to commit it pushes what is there.
2. Before committing, refuse files that look like secrets (`.env*`, private keys) and single files over 50 MB, and name them. The commit uses the name and email from the repository or the user's git settings, or else the user's haruspex name with `<user id>@haruspex.invalid`.
3. Git never runs on a user's repository as the server's plain account. Its config can start programs (hooks, filters, `core.fsmonitor`), and a redirected `.git`, `core.worktree` or alternates can pull in another person's files. For users who aren't admins, committing and exporting run in the command sandbox from phase 02, with only that user's folders visible and no network. Hooks, `core.fsmonitor` and signing are turned off there as well, and a repository whose config defines a filter is refused with its name. Otherwise a user without Shell access could run any program this way. This is haruspex's own fixed command, so it doesn't need or grant Shell access. If the sandbox isn't available, pushing is refused and says why.
4. The sandboxed step writes a git bundle of the branch to its standard output, never to a file in the user's folder, which could be swapped. Outside the sandbox, haruspex imports only the expected branch into a bare repository of its own in the data folder, with object checks and a size limit, and pushes from there to the stored address. The credential reaches git only as the path of the existing owner-only file, never as an argument, because arguments are visible to other accounts on the machine. No config comes from the project.
5. The push is never forced. If the server has commits the project lacks, the answer says so and changes nothing.
6. The same check that guards an agent's `git push` runs on the imported copy, before the push: when preview and live share a database and the push may change live data, the user is asked.
7. The tool waits for the sync, up to the usual tool limit, and returns the state with the error if the preview failed. No output contains the token.
8. The agent of a user who isn't an admin gets `deploy_push` in sessions whose project has a target. The prompt note names it instead of `git push`. Admins and the desktop keep `git push`.
9. For users who aren't admins, provisioning doesn't put credential settings in the repository. The remote is still added, without a token.
10. The chip's menu gets **Push** for everyone when there is something to push. Its dialog lists the files, asks for a message, and shows the result. It keeps one size.

## As built
- Names such as `.env.example` are not refused: they are meant to be committed. A private key is found by its first line, in any file.
- `core.hooksPath` doesn't turn off hooks that git's settings define (`hook.<name>.command`), so each of those is turned off by name.
- A filter from the computer's own git settings is an admin's, so it doesn't refuse a push.
- A file that isn't a bundle is never handed to git: git would follow one that names another repository.
- An admin's and the desktop's projects are pushed with their own git access and their own hooks, not through the copy.
- The push waits up to 2 minutes for the preview. After that the answer says it is still updating.
- The live-data question comes after the commit. A no leaves the commit in the project.

## Build gate
`cargo fmt --manifest-path src-tauri/Cargo.toml --all -- --check`, `cargo clippy --locked --manifest-path src-tauri/Cargo.toml --workspace -- -D warnings`, `cargo test --locked --manifest-path src-tauri/Cargo.toml --workspace`, `./scripts/export-ipc-types.sh` with no further changes, `node scripts/check-rust-cycles.mjs`, `npm run lint`, `npm run format:check`, `npm run check`, `npm test`, `npm run e2e:ui`

## Test plan
- Rust with real git and the mock server: new changes, nothing to commit, chosen files, a new repository with no commit, a branch called `master`, a linked worktree, a diverged app, a failed sync.
- Rust, hostile repositories: hooks, a clean filter, `url.insteadOf`, `http.proxy`, a changed `toolchest` remote, `core.fsmonitor`, a credential helper that records its input, and `core.worktree`, alternates and `.git` as a file, each pointing at another user's folder. None of these programs runs at all, a repository with a filter is refused, no foreign file reaches the app, and the token reaches only the stored address.
- Rust: the token is in no process's arguments during a push.
- Rust: the token is absent from the repository, tool output, logs and errors.
- Component and Playwright: Push with and without changes, a refused secret file, and a failed sync.

## Commit
`feat(code): push a project to its App Toolchest app without a shell`

## Rollback
Revert the commit. Admins and the desktop still push with git.
