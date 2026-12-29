# Phase 01 — Connect to a Server With Its Own Certificate

**Depends on:** nothing here; phase 04 of App Toolchest's `plan/network-mode/` must be merged · **Enables:** deploying from other machines (02–06)

## Goal
Haruspex connects to an App Toolchest whose certificate comes from its built-in authority, after a person compares the fingerprint. MCP, sign-in and git all trust that authority for this server only.

## Files touched
- `src-tauri/crates/haruspex-services/src/app_toolchest/{detect,mod}.rs`: read `tls`, `ca_pem` and `ca_sha256`.
- `src-tauri/crates/haruspex-services/src/mcp/{server_config,http,oauth,remote}.rs`: a remote server's own authority.
- `src-tauri/crates/haruspex-services/src/app_toolchest/{credentials,targets,provision,existing}.rs`: git's `sslCAInfo`, and a moved server.
- `src-tauri/crates/haruspex-services/src/owner/{host_rpc,mcp_rpc}.rs`, `src-tauri/src/{lib,rpc_manifest}.rs`.
- `src/lib/stores/appToolchest.svelte.ts`, `src/lib/components/settings/AppToolchestSection.svelte` and tests.
- `src-tauri/crates/haruspex-server/packaging/{compose.yaml,install-container.sh}`, `docs/server.md`, `docs/guide/app-toolchest.md`.

## Steps
1. An address typed without a scheme is tried as HTTPS first and then as HTTP. One redirect to the same host is followed, so `host`, `host:8080` and `host:8443` all find the server. A redirect to another host isn't followed. It is reported as `other_address`, and Settings offers **Use this address**. This is what the default `http://localhost:8080` gives once App Toolchest is in network mode. The probe first makes a normal checked request. Only if that fails on an unknown authority does it fetch `/api/info` once without checks. It sends no credential and uses nothing from that answer but `ca_pem`. It then repeats the request, trusting only `ca_pem`, and reports the server only if that succeeds. The fingerprint shown is computed from `ca_pem` itself, not copied from the answer.
2. Settings shows the fingerprint, says where App Toolchest shows its own (the end of the installer's output and its `/certificate` page), and offers **Trust and connect**. Nothing is saved before that.
3. The accepted certificate is stored with the connection as `caPem`. Only the App Toolchest entry may have one: `mcp_rpc` refuses it on any other server. The MCP client, the OAuth client and the probe add it as an extra root for that connection.
4. If the authority changes later, the state is **Certificate changed**. It shows the old and the new fingerprint, and nothing is sent until someone accepts it.
5. Provisioning, adopting and reconnecting write the certificate beside the git credentials and set `http.<server>.sslCAInfo` in the repository, for this address only. Disconnecting removes both. Haruspex's own git calls pass it as an argument. For WSL the file goes where the credential goes.
6. The connection keeps App Toolchest's `server_id`. One that doesn't report an id still works for the desktop and for admins.
7. When the connected server moves to a new address, as `localhost` to network mode does, **Reconnect** on a project updates the remote, credential and target, if the server has the same `server_id` and the app the same name. Without an id, the repositories must share history. Otherwise it stops and says why.
8. For a container on App Toolchest's own machine, `install-container.sh` asks for App Toolchest's host name and writes an `extra_hosts` entry that points it to `host-gateway`. Under rootless Podman the name can otherwise lead back into the container. The script checks the connection from inside the container afterwards. If `host-gateway` doesn't reach the host there, it uses Podman's `host.containers.internal` address. `docs/server.md` explains the same for a hand-written file.

## Build gate
`cargo fmt --manifest-path src-tauri/Cargo.toml --all -- --check`, `cargo clippy --locked --manifest-path src-tauri/Cargo.toml --workspace -- -D warnings`, `cargo test --locked --manifest-path src-tauri/Cargo.toml --workspace`, `./scripts/export-ipc-types.sh` with no further changes, `node scripts/check-rust-cycles.mjs`, `npm run lint`, `npm run format:check`, `npm run check`, `npm test`, `npm run e2e:ui`, `node --test scripts/*.test.mjs`

## Test plan
- Rust with a TLS mock server: public authority, private authority, a server whose `ca_pem` doesn't match its certificate, a changed authority, and an expired certificate. No credential is ever sent before the certificate is accepted.
- Rust: every form of a typed address, and a redirect to another host, which is offered and not followed.
- Rust: `caPem` on another MCP server is refused, and that authority is not trusted for any other address.
- Rust with real git over TLS: push works with the setting and fails without it, and no global git setting changes.
- Component: the trust question, the changed certificate, and Cancel saving nothing.
- Manual: a `haruspex-server` container under rootless Podman, on App Toolchest's machine and on another one.

## Commit
`feat(code): connect to an App Toolchest with its own certificate`

## Rollback
Revert the commit. Connections with a private certificate show as offline; `localhost` and publicly trusted ones keep working.
