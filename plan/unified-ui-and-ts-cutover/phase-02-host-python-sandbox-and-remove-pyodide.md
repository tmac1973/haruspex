# Phase 02 — Host-Side Sandboxed `uv` Python Runner & Complete Pyodide Removal

**Depends on:** Phase 01 · **Enables:** Phases 03, 05, 06, 07, 08

## Goal

Replace the browser-only Pyodide WASM Python sandbox everywhere with a native host-side sandboxed Python runner in `haruspex-core` backed by the already-bundled `haruspex-uv-{triple}` binary and OS command sandboxing (`command_sandbox`). Once `run_python` executes natively inside `haruspex-core`, it works identically across Desktop, headless tray, and Remote Browser turns, allowing complete deletion of `src/lib/sandbox/`, `static/pyodide/`, `make ensure-pyodide`, and the `sandbox_*.rs` Tauri proxy glue.

## Files touched

- `src-tauri/crates/haruspex-core/src/tools/native/python.rs` (new) — native `RunPythonTool` implementing `CoreTool`: lazily bootstraps a managed virtual environment at `<app_data>/python-sandbox/` via `uv venv` + `uv pip install` of the pinned core scientific set (`numpy`, `pandas`, `matplotlib`, `scipy`, `pillow`, `openpyxl`, `python-docx`), runs user scripts in an isolated per-session scratch directory with scrubbed environment, `SecretRedactor` output scrubbing, configurable timeout/stdout/stderr caps, and explicit network-policy enforcement (disabled by default unless enabled in settings).
- `src-tauri/crates/haruspex-core/src/tools/native/mod.rs` — register `RunPythonTool` in the native tool registry (no longer routed through `ExternalToolDelegate`).
- `src-tauri/src/command_sandbox.rs` — expose a reusable sandboxed child-process runner trait implementation (`OsPythonSandboxRunner`) wired into `HaruspexCore` in `src-tauri/src/lib.rs` (using `bwrap`/namespaces on Linux, Seatbelt on macOS, restricted Job Object on Windows) so `uv` Python runs inside the OS sandbox.
- `src-tauri/src/runtimes.rs` — pass resolved `uv_path()` into `HaruspexCore` at startup.
- `src-tauri/src/lib.rs` — wire `OsPythonSandboxRunner` + `uv_path()` into `HaruspexCore`, expose `core_run_python` Tauri command (registered in `rpc_manifest.rs`), and remove `haruspexfetch` URI scheme protocol and `sandbox_fetch`, `sandbox_save`, `sandbox_sync` Tauri commands from `generate_handler![]`.
- `src-tauri/src/sandbox_fetch.rs`, `src-tauri/src/sandbox_save.rs`, `src-tauri/src/sandbox_sync.rs` — delete obsolete Pyodide proxy modules.
- `src/lib/sandbox/` — delete entire Pyodide worker and sandbox directory.
- `src/lib/agent/tools/python.ts`, `src/lib/agent/tools/python.test.ts` — replace Pyodide worker calls with a thin shim delegating to `rpc.core_run_python` so the still-active TS agent loop (until Phases 03–05 cut over and Phase 07 deletes `src/lib/agent/tools/*`) immediately executes Python on the host `uv` sandbox with zero broken imports.
- `Makefile`, `scripts/fetch-pyodide.sh`, `.gitignore` — remove `ensure-pyodide` target and Pyodide download script.
- `src-tauri/acl/*.txt`, `src-tauri/capabilities/*.json` — prune removed `sandbox_*` commands.
- `src-tauri/crates/haruspex-core/tests/python_sandbox_integration.rs` (new) — integration tests verifying lazy venv bootstrap, script execution, file output in scratch dir, timeout kill, secret redaction, and network-blocked enforcement.

## Steps

1. Define a headless `PythonSandboxRunner` trait in `haruspex-core::tools::native::python` (with a default subprocess implementation for tests/headless and an OS-sandboxed implementation injected by `src-tauri` using `command_sandbox.rs` + `runtimes::uv_path()`).
2. Implement lazy venv initialization in `<app_data>/python-sandbox/` (`uv venv` + pinned requirements lockfile with `numpy`, `pandas`, `matplotlib`, `scipy`, `pillow`, `openpyxl`, `python-docx`), guarded by an async `OnceCell`/mutex so concurrent turns wait cleanly rather than racing.
3. Implement `RunPythonTool` in `haruspex-core` executing scripts with a per-session scratch directory, returning stdout, stderr, exit code, and newly created output files (images/CSVs/etc.) registered into the session's image/artifact cache.
4. Register `RunPythonTool` as a native tool in `haruspex-core` so Desktop, headless tray, and Remote Owner/Guest turns all share identical Python execution; expose `core_run_python` in `src-tauri/src/lib.rs` + `rpc_manifest.rs` and remove `run_python` from `ExternalToolDelegate` in `webview_delegates.rs` and `webviewExecutor.ts`.
5. Rewire `src/lib/agent/tools/python.ts` to delegate to `rpc.core_run_python` (keeping the TS tool registry green until Phase 07 deletes it), and delete `src/lib/sandbox/`, `src-tauri/src/sandbox_{fetch,save,sync}.rs`, the `haruspexfetch` URI scheme handler in `src-tauri/src/lib.rs`, and `ensure-pyodide` / `scripts/fetch-pyodide.sh`.
6. Regenerate IPC bindings (`scripts/export-ipc-types.sh`), prune `sandbox_*` from `src-tauri/acl/*.txt`, and update any Desktop components referencing Pyodide status/preload.
7. Run Rust integration tests (`python_sandbox_integration.rs`), `capabilities_test`, and `make check`.

## Build gate

- `cargo check --manifest-path src-tauri/Cargo.toml -p haruspex-core`
- `node scripts/check-rust-cycles.mjs`
- `scripts/export-ipc-types.sh` (zero drift)
- `node scripts/check-ipc.mjs`
- `cargo clippy --manifest-path src-tauri/Cargo.toml --workspace --all-targets -- -D warnings`
- `cargo test --manifest-path src-tauri/Cargo.toml -p haruspex-core --test python_sandbox_integration`
- `cargo test --manifest-path src-tauri/Cargo.toml -p haruspex capabilities_test`
- `make check` + `windows-ci` label on PR to verify Windows `command_sandbox` compilation

## Test plan

- Integration test runs a Python script computing a result and writing a PNG/CSV to the scratch directory, verifies stdout/artifact capture, verifies timeout enforcement kills runaway loops, verifies secret values in stdout/stderr are redacted, and verifies network access is blocked when sandbox networking is off.
- Verify `make dev` and `npm run build` succeed without `static/pyodide/`.

## Commit

`feat(python): replace Pyodide WASM with host-side sandboxed uv Python runner in haruspex-core`

## Rollback

Revert the commit to restore Pyodide; `<app_data>/python-sandbox/` is an isolated cache directory that can be safely ignored or removed without affecting user databases.
