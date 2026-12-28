# Phase 03 — Deploy Targets and Git Access

**Depends on:** 02 · **Enables:** 04, 05, 06, 07

## Goal
Haruspex remembers which App Toolchest app a project deploys to, and gives git access to it without putting the token in the repository or the model's context. This phase adds the services and commands; later phases add the interface.

## Files touched
- `src-tauri/crates/haruspex-core/src/db/deploy_targets.rs` (new), `db/mod.rs`, `db/tests.rs`.
- `src-tauri/crates/haruspex-services/src/app_toolchest/{targets,credentials,provision}.rs` (new).
- `src-tauri/crates/haruspex-services/src/code/git.rs` — a clone helper.
- `src-tauri/crates/haruspex-services/src/host_tools/command.rs`, `src-tauri/crates/haruspex-core/src/tools/native/boundary.rs` — protected targets, including the home folder of a WSL distro.
- `src-tauri/crates/haruspex-core/src/tools/native/interaction.rs`, `src/lib/shell/riskyCommands.ts` — commands that read git credentials.
- `src-tauri/crates/haruspex-services/src/owner/host_rpc.rs`, `src-tauri/src/rpc_manifest.rs`, `src-tauri/src/lib.rs`.

## Steps
1. Add the table `deploy_targets` to the user database: `repo_dir` (the canonical shared `.git` directory from `git::locate`), `wsl_distro`, `server_id`, `app`, `template`, `preview_url`, `live_url`, `branch` (the local branch that deploys, default `main`), `created_at`. The key is `repo_dir` plus `wsl_distro`. All worktrees of a repository therefore share one target.
2. Looking up a target locates the repository of the session folder. A folder outside a repository has no target. Moving a repository loses the entry; connecting again (phase 06) restores it.
3. Write the credential to `<data dir>/app-toolchest/git/<target id>`, mode 0600, as one line in git's credential-store format. For a WSL project, write it inside the distro at `~/.config/haruspex/app-toolchest/<target id>`, also 0600.
4. Configure only the App Toolchest address in the repository: an empty `credential.<server url>.helper` that clears inherited helpers, followed by `store --file=<path>` with the path quoted for spaces and using forward slashes. The remote `toolchest` has the clean URL. Other remotes keep the user's own helpers.
5. Add the WSL credentials directory to the protected targets. `wsl_targets` must receive the distro's home folder, so that the absolute path, `~` and `$HOME` all match. The haruspex data directory is already protected, so a command that names either one asks the user every time. `git credential` and any `git-credential-*` command also always ask, because `git credential fill` prints the token without naming the file. Register every stored token with `SecretRedactor`, which already filters command output, so the token is hidden from the model even after an approval.
6. `git::clone_with_config` clones into a directory that does not exist, with the remote name `toolchest` and the settings from step 4 passed as `-c` options. Afterwards those settings are in the new repository.
7. `provision.rs` is one resumable operation with the steps *create app*, *wait*, *connect*, *clone or add remote*, *save target*. It reports the step name and job progress as events, can be cancelled, and returns which step failed. Cancelling during *wait* calls `job_cancel`, and the server then removes the unfinished app. Retrying continues after the last completed step. After a failed or cancelled create it starts again at *create app*, because the server has removed the unfinished app. If the app was created but a later step failed, the app stays, and the error names it, because clients cannot delete apps.
8. Commands: `deploy_target_get`, `deploy_provision_start`, `deploy_provision_retry`, `deploy_provision_cancel`, `deploy_reconnect` (a new token for the same app, using `replace: true` so the old one is revoked; the new token is written to the credential file of every target that uses this app, so a second clone keeps working) and `deploy_target_forget` (removes the row, credential, git settings and remote; the app stays). Before forgetting the last target that uses an app, call `app_connect` with `replace: true` and discard the result, which revokes the token in use; while another target uses the app, revoke nothing. If the server is offline, say that the token stays valid until it is revoked in App Toolchest. On `haruspex-server` they need an admin.
9. Pass every error from git or the server through a filter that removes the token.

## Build gate
`cargo fmt --manifest-path src-tauri/Cargo.toml --all -- --check`, `cargo clippy --locked --manifest-path src-tauri/Cargo.toml --workspace -- -D warnings`, `cargo test --locked --manifest-path src-tauri/Cargo.toml --workspace`, `./scripts/export-ipc-types.sh` with no further changes, `npm run lint`, `npm run format:check`, `npm run check`, `npm test`

## Test plan
- Rust with a local HTTP git server: clone, push and fetch with the stored credential; `git remote -v`, `.git/config` and all events contain no token.
- Rust: a path with spaces; another remote on the same host name keeps its own helper; two worktrees share one target.
- Rust: two clones of one app; reconnecting or forgetting one leaves the other able to push.
- Rust: failure and retry at each step, including a create job that failed; an existing destination folder is untouched.
- Rust: commands that print the credential file, and `git credential fill` on its own or in a pipe, need approval, also with **Auto-approve commands** on. Their output has the token redacted. Test the absolute, `~` and `$HOME` spellings for WSL.
- Manual: Windows and WSL.

## Commit
`feat(code): keep deploy targets and git access for App Toolchest projects`

## Rollback
Revert the commit. The extra table is ignored. Projects connected by a test build keep working in git until the credential file is deleted.
