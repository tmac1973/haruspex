# Phase 06 — Full Run and Documentation

**Depends on:** 01, 02, 03, 04, 05, and phase 05 of App Toolchest's `plan/network-mode/` · **Enables:** nothing further

## Goal

The whole path is proven with real servers on two machines, and someone who runs both programs can set them up from the docs alone.

## Files touched

- `scripts/app-toolchest-e2e.mjs` (new) and `docs/testing.md`.
- `docs/app-toolchest-server.md` (new), `docs/server.md`, `README.md`, `docs/guide/{app-toolchest,server-users}.md`, `docs/showcase/{code,remote}.md`.
- Whatever the run finds, with a test for each fault.

## Steps

1. `app-toolchest-e2e.mjs` starts a private App Toolchest in network mode and a private `haruspex-server` with an admin and two users, on ports of their own and with a scripted model. It refuses to touch an existing install and removes everything it made.
2. The script connects with the fingerprint, allows one user, creates an app, pushes, publishes, and then tries every way into it as the other user. It gives the app away, removes the first user and checks that the site is still up.
3. Write `docs/app-toolchest-server.md`: both programs on one machine and on two, names and DNS, the container's host entry, the certificate, permissions, the limit, and what users can and can't see of each other. A small pull request in the App Toolchest repository adds the link to its `docs/network.md`, after this page is published.
4. Bring the guide pages up to date and trim them to stay under the size limit. Add showcase cards for a user's first deployed app and for an admin's setup.
5. With the owner's go-ahead at that time, set up the `haruspex-server` container on `toolbox` beside App Toolchest, by following the new page word for word. Correct the page wherever it falls short.

## As built

- The script runs on one machine. App Toolchest is `toolchest.test`, a name only the script's programs can look up: haruspex-server gets its own `/etc/hosts` from Bubblewrap. It isn't part of CI, which has neither App Toolchest nor its images. A run takes about 85 seconds, of which 60 are the server's own pause between two tries at a clean-up.
- The app goes from Bob to Eve, and Eve is the one who is removed with her data. Bob loses the permission while App Toolchest is off and haruspex-server restarts, so both ways of losing an app run for real.
- The run found four faults, each fixed with a test:
  - After the first sign-in, the admin's list of apps kept saying that App Toolchest doesn't answer.
  - With App Toolchest's manager off and its Caddy still running, Haruspex blamed the certificate.
  - An app that went to the admins while App Toolchest was off wasn't in the list, so nobody saw that its git token was still to be replaced.
  - Once App Toolchest answered again, the clean-up waited a minute longer than it had to.
- Step 5 waits for the owner's go-ahead.

## Build gate

`cargo fmt --manifest-path src-tauri/Cargo.toml --all -- --check`, `cargo clippy --locked --manifest-path src-tauri/Cargo.toml --workspace -- -D warnings`, `cargo test --locked --manifest-path src-tauri/Cargo.toml --workspace`, `./scripts/export-ipc-types.sh` with no further changes, `node scripts/check-rust-cycles.mjs`, `npm run lint`, `npm run format:check`, `npm run check`, `npm test`, `npm run e2e:ui`, and `node scripts/app-toolchest-e2e.mjs`

## Test plan

- The script passes three times in a row.
- Manual, with a real model: a user without Shell access takes a new project and an existing Vite project to live sites on `toolbox`, from another computer and a phone.
- Manual: the desktop app on another computer connects to the same App Toolchest.

## Commit

`docs: set up App Toolchest for the people on a server`

## Rollback

Revert the commit. Nothing else depends on it.
