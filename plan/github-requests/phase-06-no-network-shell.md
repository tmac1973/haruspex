# Phase 06 — No-network shell sandbox

**Depends on:** nothing · **Enables:** 07 (confined coding runs use it), 09
(fix is offered only where the probe passes)

## Goal

A way to run a shell command with no network and a scrubbed environment, on
Linux and macOS, plus a probe that says whether it works on this machine. Today
`run_command_capture` (`src-tauri/src/code_tools/mod.rs:244`) runs commands on
the host with only a memory limit.

## Files touched

- `src-tauri/src/command_sandbox.rs` (new) — the sandbox, the env allowlist,
  the probe.
- `src-tauri/src/code_tools/mod.rs` — the `run_command_capture` Tauri command
  takes an optional `sandbox: Option<CommandSandbox>` argument and applies it.
  TS callers that leave it out get `None`, so behaviour is unchanged.
- Rust callers of `run_command_capture` — pass `None`.
- `src-tauri/src/lib.rs` — register `command_sandbox_probe`.
- `src-tauri/Cargo.toml` — `libc` for Linux if not already a direct
  dependency.
- Tests in `command_sandbox.rs`.

## Steps

1. `enum CommandSandbox { NoNetwork }`, ts-rs exported.
2. Env: start from an empty env and copy only `PATH`, `HOME`, `USER`,
   `LOGNAME`, `SHELL`, `TERM`, `LANG`, `LC_*`, `TZ`, `TMPDIR`, `CARGO_HOME`,
   `RUSTUP_HOME`, `NVM_DIR`, `GOPATH`, `GOROOT` and `JAVA_HOME`; then
   `appimage_env_fixes` is applied. Nothing named `*TOKEN*`,
   `*KEY*`, `*SECRET*`, `*PASSWORD*`, `SSH_AUTH_SOCK`, `GPG_AGENT_INFO` or
   `GITHUB_*` survives, even if a later list adds it (a test holds this).
3. Linux: in `pre_exec`, `unshare(CLONE_NEWUSER | CLONE_NEWNET)`, write
   `/proc/self/uid_map`, write `deny` to `/proc/self/setgroups`, then write
   `/proc/self/gid_map` (map the current ids), then bring up
   `lo` with `ioctl(SIOCSIFFLAGS)` so tests that bind localhost still work.
   Any failure aborts the spawn with an error naming the step. The memory
   scope from `command_scope.rs` wraps outside the sandbox as today.
4. macOS: run the command under `/usr/bin/sandbox-exec -p '(version 1)(allow
   default)(deny network*)(allow network* (local ip "localhost:*"))(allow
   network* (remote unix-socket))'`.
5. Windows and WSL: `NoNetwork` returns an error without running anything.
6. `command_sandbox_probe()` makes two runs, both under `NoNetwork`: `true`,
   and a network check. On Linux the check is `cat /proc/net/dev`: it passes
   when the only interface listed is `lo`, so no network tool is needed. On
   macOS it is `/usr/bin/nc -z -w 3 1.1.1.1 443` (part of the OS), which must
   fail. It returns `{ available: bool, reason: string | null }`: available
   only when `true` succeeds and the network check passes. The result is cached for the life
   of the app. Ubuntu's AppArmor user-namespace restriction makes `unshare`
   fail; the probe reports that as "This system blocks the network sandbox".
7. Run `./scripts/export-ipc-types.sh`.

## Build gate

```bash
(cd src-tauri && cargo fmt -- --check && cargo clippy)
(cd src-tauri && cargo test command_sandbox)
(cd src-tauri && cargo test code_tools)
./scripts/export-ipc-types.sh && git diff --exit-code src/lib/ipc/gen
```

## Test plan

- Linux (CI and local): a sandboxed `curl https://example.com` fails; a
  sandboxed `python3 -c` that binds and connects to `127.0.0.1` succeeds; `env`
  output has no `SSH_AUTH_SOCK` and no variable set to a fake
  `GITHUB_TOKEN`; an unsandboxed command still sees the network.
- macOS (`ssh haruspex-mac`): the same three checks.
- Windows (`ssh haruspex-win`): the probe returns unavailable; no command runs.
- The probe test skips (not fails) on a CI runner that blocks user
  namespaces, and says so in its output.

## Commit

`feat(shell): a no-network, scrubbed-env command sandbox and its probe`

## Rollback

Revert the commit. Callers pass `None` until phase 07, so behaviour is
unchanged while it is in.
