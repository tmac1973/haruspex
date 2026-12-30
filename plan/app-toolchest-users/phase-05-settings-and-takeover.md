# Phase 05 — Permission, Limit and Taking Over Apps

**Depends on:** 02, 03, 04 · **Enables:** the full run and the docs (06)

## Goal
Admins turn deploying on for people, set the limit and look after apps. Permitted users see everything they need in Code.

## Files touched
- `src/lib/components/settings/{UsersSection,AppToolchestSection}.svelte`, `DeployedApps.svelte` (new) and tests.
- `src/lib/owner/users.ts`, `src/lib/stores/{appToolchest,sessionRole}.svelte.ts`.
- `src/lib/components/code/{NewSessionDialog,CodeSessionHeader,DeployFields}.svelte` and tests, `src-tauri/crates/haruspex-services/src/app_toolchest/provision.rs`: open an app one owns.
- `src-tauri/crates/haruspex-services/src/app_toolchest/takeover.rs` (new), `owner/{host_rpc,users}.rs`, `src-tauri/crates/haruspex-server/src/{admin,main}.rs`.
- `docs/guide/{server-users,app-toolchest}.md`.

## Steps
1. Settings → Users gets **May deploy** for each person who isn't an admin. It is shown when App Toolchest is connected. `haruspex-server` gets `allow-deploy NAME` and `deny-deploy NAME`.
2. Settings → Code → App Toolchest gets **Apps per person** and, for admins on a server with users, a list of apps with owner, state and links. **Give to…** picks a new owner: the admins, or a person who may deploy. The limit doesn't stop an admin from giving someone an app.
3. Rename `mayConnectAppToolchest()` to what its two uses mean: `mayConnectAppToolchest()` for the setting and `mayDeploy()` for Code. The server reports the second in the session's role, and an open browser learns of a change without a new sign-in.
4. A permitted user sees **Deploy to**, **Deploy…**, the chip, **Push** and **Publish**. If App Toolchest isn't connected or needs a sign-in, they read "Ask an admin", not a link to a setting they can't open. The form says when the limit is reached, and how many apps count.
5. Withdrawing the permission, removing a user or giving an app away ends the old owner's access with one change to `deploy_owners` in the instance's database. Every check reads that table, so access is gone at that moment. Clean-up follows and is repeated until it succeeds: stop running work on the app, drop the target from the person's own database, delete the credential, and replace the app's git token on App Toolchest. App Toolchest can only revoke all of the connection's tokens for an app at once, so haruspex asks for a new token, which ends the old ones, and gives it to the projects that still use the app. The two databases can't share a transaction, and nothing depends on that.
6. A token haruspex can't replace because App Toolchest is offline is kept in a list and replaced when it answers again. **Open one of your apps** and a push finish that first, so a late clean-up never ends the new owner's token. The user can't use it meanwhile, since only haruspex holds it. The apps list shows that it is pending.
7. After withdrawal the apps belong to the admins. Turning the permission on again doesn't give them back; the admin does that with **Give to…**.
8. The new owner has the app but no project for it. **Deploy to** in New session gets **Open one of your apps**, which clones the app's code into the projects folder and sets its target. It is offered to everyone for the apps they own, and to admins for all. The clone works as it does for a new project in phase 02.
9. **Remove** in Settings → Users says how many apps stay online. **Delete their data too** doesn't delete apps, and says so.

## As built
- A row in the instance table `deploy_cleanups` is written in the same transaction as the ownership change. It is what is still to do, and the admins' list shows it as **Replacing its git token…**.
- The clean-up asks App Toolchest to cancel the jobs that the old owner's agent started. Haruspex remembers those in memory, so a job from before a restart runs to its end.
- An app that is still being created has no git token yet, so there is nothing to replace.
- `deny-deploy` works on the stopped server's database: access ends at once, and the rest is done at the next start.
- An `accessChanged` event tells open pages to ask for their role again. It carries nothing about the user.
- The third choice under **Deploy to** is called **Open your app**, because three choices share one row of the dialog. It is not remembered as the last choice.
- **Give to…** offers only people who may deploy, and the admins. An app without an id, from an App Toolchest too old to send one, can't be given.
- Apps deleted on App Toolchest's own pages are dropped before the limit is applied in the form.

## Build gate
`cargo fmt --manifest-path src-tauri/Cargo.toml --all -- --check`, `cargo clippy --locked --manifest-path src-tauri/Cargo.toml --workspace -- -D warnings`, `cargo test --locked --manifest-path src-tauri/Cargo.toml --workspace`, `./scripts/export-ipc-types.sh` with no further changes, `node scripts/check-rust-cycles.mjs`, `npm run lint`, `npm run format:check`, `npm run check`, `npm test`, `npm run e2e:ui`

## Test plan
- Rust: withdraw, remove and give away, each while idle, during a push, during a publish and with App Toolchest offline; pending replacements happen once and survive a restart, and the new owner's token works after them.
- Rust: access is refused right after the ownership change even when every clean-up step fails, and the clean-up finishes after a restart.
- Rust: a new owner opens the app as a project, pushes and publishes; someone else can't open it.
- Component: the switch, the limit, the list, both refusals and the wording for users who can't open the setting.
- Playwright: an admin turns the permission on, and the user's open page offers **Deploy to**; the admin turns it off, and the page stops offering it.
- The New session dialog keeps one size.

## Commit
`feat(server): let admins choose who may deploy to App Toolchest`

## Rollback
Turn **May deploy** off for everyone, then revert the commit. Apps stay online and belong to the admins.
