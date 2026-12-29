# Phase 02 — Who Owns Which App

**Depends on:** 01 · **Enables:** agent tools (03), pushing (04), the settings (05)

## Goal
The server records each app's owner and who may deploy, and checks both in every deploy command. No setting in the interface turns it on yet, so nothing changes for anyone.

## Files touched
- `src-tauri/crates/haruspex-core/src/db/{mod,users,schema,split}.rs`, `db/deploy_owners.rs` (new), `db/schema/v12.sql` (new).
- `src-tauri/crates/haruspex-services/src/app_toolchest/access.rs` (new): the one place that decides.
- `src-tauri/crates/haruspex-services/src/app_toolchest/{provision,existing,targets,publish}.rs`, `app_toolchest/sandboxed_git.rs` (new).
- `src-tauri/crates/haruspex-services/src/owner/{host_rpc,users,access_tests}.rs`.

## Steps
1. Schema 12 adds `users.may_deploy` (off) and an instance table `deploy_owners(request_id, server_id, app_id, app, user_id, state, created_at)`. `request_id` is the key, and `(server_id, app_id)` is unique. `app_id` is the id App Toolchest gives each app, so a new app with an old name is a different app. `server_id` is the id App Toolchest reports about itself, not the id of the MCP connection, which is new after every reconnect. A server that reports none can't be opened to users, and the setting says to update it. An app without a row belongs to the admins. Existing targets need no rows, because only admins could make them.
2. `access::may_deploy(user)` is true with no user, for an admin, and for a user with the permission. `access::may_use(user, app)` also needs the app to be theirs, unless they are an admin. Both read the database on every call, so a change applies at once. For a user who isn't an admin, `may_use` also asks App Toolchest for the current `app_id` behind the name and compares it with the row. Another id or no answer is a refusal. So a new app that reuses a deleted app's name never opens to the old owner.
3. The project-level `deploy_*` commands leave `INSTANCE_CHANGES` and call `access` instead. `app_toolchest_probe` stays with admins. `app_toolchest_status` gives other permitted users only the state, never the address of the connection or its certificate.
4. Before `apps_create` is called, one transaction counts the user's apps and writes a row in state `pending`. It counts toward the limit and gives no access to anything. Haruspex sends the row's `request_id` with the creation. The row becomes `owned` when App Toolchest accepts and returns the `app_id`. If it refuses, the row goes. If the answer is lost, `apps_lookup` with the `request_id` settles it: a match gives the `app_id`, and no match removes the row. A name alone never makes anyone an owner. Two requests at once can't pass the limit together.
5. The limit is `deployMaxAppsPerUser` in the instance's settings, 5 by default, at least 1. Admins, the desktop and servers without users have none.
6. A name that is taken is reported as taken, without saying whose it is. Adopting an existing remote works only for an app that is the user's own.
7. A target whose app is no longer the caller's is treated as no target. Reconnecting rotates the token only among the owner's projects.
8. Apps can be deleted on App Toolchest's own pages. A row goes only when `apps_lookup` answers `gone` for its `app_id`. Haruspex asks when it reads the app's state, when the list of apps is opened, and before it refuses someone for the limit. `no_access`, an error or no answer leaves the row alone, and `no_access` is shown to admins as **App Toolchest gives no access**, with the way to grant it.
9. For users who aren't admins, every git command that a deploy command runs on their folder goes through the command sandbox, with only their folders visible: the state, the folder check and the branch as well as later the push. `git::status_in` as the server's account would start a program named in the repository's `core.fsmonitor`. Without a sandbox these commands are refused.
10. A clone needs the credential, which the sandbox hides. For these users haruspex fetches the app into a bare repository of its own in the data folder, passes a bundle on standard input to a clone in the sandbox, and adds the `toolchest` remote without a token.
11. Give each refusal one sentence: "An admin hasn't given you permission to deploy." or "This app belongs to someone else."

## Build gate
`cargo fmt --manifest-path src-tauri/Cargo.toml --all -- --check`, `cargo clippy --locked --manifest-path src-tauri/Cargo.toml --workspace -- -D warnings`, `cargo test --locked --manifest-path src-tauri/Cargo.toml --workspace`, `./scripts/export-ipc-types.sh` with no further changes, `node scripts/check-rust-cycles.mjs`, `npm run lint`, `npm run format:check`, `npm run check`, `npm test`, `npm run e2e:ui`

## Test plan
- Rust: a table of every `deploy_*` command against an admin, the owner, another permitted user, a user without the permission, and the desktop. A new command that isn't in the table fails the test.
- Rust: asking for a name that an admin's app has gives no access to it at any moment, also while the answer is delayed or lost.
- Rust: an app deleted on the server frees its place in the limit, and a new app with that name belongs to whoever made it.
- Rust: an app is deleted and an admin makes a new one with its name. The old owner is refused by every command, before anything has cleaned up the row.
- Rust: a permitted user's new project has the starter code, a remote without a token, and no credential in its config.
- Rust: a withdrawn grant, an error and an offline server never remove an owner.
- Rust: a repository whose `core.fsmonitor` writes a file outside the user's folders can't do so through any deploy command.
- Rust: disconnecting and connecting again, at the same and at a new address, keeps the owners.
- Rust: the limit with parallel requests, a failed creation, a cancelled one, and an app that exists although creation reported a failure.
- Rust: upgrading a version 11 database with targets, and permission withdrawn while an app is being made.

## Commit
`feat(server): record who owns each App Toolchest app and who may deploy`

## Rollback
Revert the commit and restore the database backup that the upgrade makes. Apps and projects are not affected.
