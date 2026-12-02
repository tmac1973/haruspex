# Phase 09 — Desktop Shell & Code Tab Cutover to `haruspex-core`

**Depends on:** Phases 04, 08 · **Enables:** Phases 10–12

## Goal

Move the remaining pure Rust Shell PTY and Code git/checkpoint/WSL/background services into `haruspex-core`, port Shell and Code tab turn orchestration (live terminal state notes, `AGENTS.md` / project skills trust gates, nested `ssh`/container session guards, PTY command execution with interactive approval prompts, Code worktrees/checkpoints/subtasks/`delegate_3d`, and Code compaction) into `haruspex-core::{shell,code}`, wire the `render_3d_preview` handler into `webviewExecutor.ts`, split `src/lib/stores/shell.svelte.ts` into modular files, and cut Desktop's Shell and Code tabs over to `haruspex-core`. After this phase, zero interactive Desktop tabs run the TypeScript agent loop.

## Files touched

- `src-tauri/crates/haruspex-core/Cargo.toml` — add `portable-pty` and `notify` for moved Shell/Code services.
- `src-tauri/crates/haruspex-core/src/services/{shell_pty/,code_git/,command_scope.rs}` (moved from `src-tauri/src/shell/`, `src-tauri/src/code_tools/{git,checkpoints,wsl,background}`, and `src-tauri/src/command_scope.rs`) — pure Rust PTY session management, command approval scoping, Git worktree/checkpoint operations, WSL path mapping, and background process supervision (preserving all `#[cfg(windows)]` branches); thin Tauri command wrappers remain in `src-tauri/src/`.
- `src-tauri/crates/haruspex-core/src/shell/{mod.rs,turn.rs,terminal_note.rs,compaction.rs}` (new) — Shell troubleshooting & Full-access turn orchestrator (`shellTerminalNote` on newest message for KV-cache stability, read-only vs full-access tool filtering, nested `ssh`/container write refusal, PTY tool binding through `InteractionDelegate::request_approval`).
- `src-tauri/crates/haruspex-core/src/code/{mod.rs,turn.rs,subtasks.rs,delegate_3d.rs,helpers.rs,compaction.rs,write_guard.rs}` (new) — Code session turn orchestrator: `CodeWriteGuard` (one writer per folder), `AGENTS.md` (16 KB cap) + project skills injection, parallel `delegate` and `delegate_3d` subtasks over `InferenceQueue` (`check_3d` delegating Three.js browser renders to `ExternalToolDelegate::execute("render_3d_preview", ...)`), deterministic `actionLines` compaction, and Git checkpoint/worktree integration.
- `src-tauri/src/{shell_commands.rs,code_commands.rs}` (new) — typed Tauri commands (`shell_send_turn`, `shell_cancel_turn`, `code_send_turn`, `code_steer_turn`, `code_cancel_turn`, `code_cancel_subtask`) registered in `generate_handler!` and `src-tauri/src/rpc_manifest.rs`.
- `src/lib/delegates/webviewExecutor.ts` — add the `render_3d_preview` handler invoking the Three.js check renderer for `check_3d` / `delegate_3d`.
- `src/lib/stores/shell/{state.svelte,sessions,turnDriver,terminalBridge,index}.ts` (new) & `src/lib/stores/shell.svelte.ts` (thin barrel) — split `shell.svelte.ts` into modules ≤ 350 lines each and drive Shell turns via `rpc.shell_send_turn` / `rpc.shell_cancel_turn` + `CoreEvent`.
- `src/lib/stores/code/{turnDriver,subtasks}.ts` — swap Code turn and subtask execution from TS `runCodeTurn` / `runSubtask` to `rpc.code_send_turn` / `rpc.code_cancel_turn` / `rpc.code_cancel_subtask` + `CoreEvent`.
- `eslint.config.js` — add `src/lib/stores/shell/**` to the error-level `max-lines` / `complexity` override.
- `src/lib/ipc/commands.ts`, `src/lib/ipc/gen/*.ts`, `src/lib/ipc/rpc.ts` — regenerated via `scripts/export-ipc-types.sh`.

## Steps

1. Update `src-tauri/crates/haruspex-core/Cargo.toml` (`portable-pty`, `notify`) and move pure non-Tauri PTY, command-scope, and Code services from `src-tauri/src/shell/`, `src-tauri/src/command_scope.rs`, and `src-tauri/src/code_tools/{git,checkpoints,wsl,background}` into `haruspex-core::services`, keeping OS/Tauri window-opening helpers in `src-tauri/src/` and preserving every `#[cfg(windows)]` PowerShell/WSL branch.
2. Implement `haruspex-core::shell` porting `shellTerminalNote`, nested-session file-write guards, Read-only vs Full-access tool sets, command approval gating via `InteractionDelegate::request_approval`, and tier-aware Shell prompts (`small-lean` vs `medium`).
3. Implement `haruspex-core::code` porting `CodeWriteGuard`, `run_code_turn`, parallel `delegate` and `delegate_3d` subtasks (`check_3d` invoking `ExternalToolDelegate` with `"render_3d_preview"`), `code/compaction.rs` (`COMPACT_AT = 0.75`, `KEEP_RECENT = 0.25`, deterministic `actionLines`), and OpenRouter/local subtask routing.
4. Add the `render_3d_preview` handler to `src/lib/delegates/webviewExecutor.ts` so `check_3d` and `delegate_3d` work seamlessly on Desktop.
5. Register `shell_*` and `code_*` turn commands in `src-tauri/src/lib.rs` and `src-tauri/src/rpc_manifest.rs`; run `scripts/export-ipc-types.sh`.
6. Split `src/lib/stores/shell.svelte.ts` into `src/lib/stores/shell/{state.svelte,sessions,turnDriver,terminalBridge,index}.ts` (each ≤ 350 lines, enforced in `eslint.config.js`) and switch both `src/lib/stores/shell/turnDriver.ts` and `src/lib/stores/code/{turnDriver,subtasks}.ts` to drive turns through `rpc.*` and render streaming output, command approvals, diffs, and subtask cards from `CoreEvent`.

## Build gate

- `cargo check --manifest-path src-tauri/Cargo.toml -p haruspex-core`
- `cargo test --manifest-path src-tauri/Cargo.toml --workspace shell code`
- `scripts/export-ipc-types.sh` (zero drift)
- `make check`
- Add `windows-ci` PR label so `#[cfg(windows)]` Shell/PTY/WSL branches compile and pass CI.

## Test plan

- Add Rust unit & integration tests for `haruspex-core::shell` (fish vs bash vs PowerShell prompt formatting, nested `ssh` write refusal, Read-only vs Full-access tool sets, command approval accept/reject via mock `InteractionDelegate`) and `haruspex-core::code` (folder write guard serialization, parallel `delegate` / `delegate_3d` subtasks, compaction `actionLines`, `AGENTS.md` injection).
- Verify frontend `shell.test.ts`, `code.test.ts`, and `code/subtask` tests pass against mocked `rpc.*` + `CoreEvent`.
- Manual desktop smoke test: run Read-only Shell troubleshooting, switch to Full access and run an approved command, open a Code session, edit a file with diff preview, and spawn a read-only subtask.

## Commit

`feat(code-shell): cut over Desktop Shell and Code tabs to haruspex-core`

## Rollback

Revert `src/lib/stores/shell/turnDriver.ts` and `src/lib/stores/code/{turnDriver,subtasks}.ts` to call the still-present TS loop drivers; SQLite `code_sessions` and checkpoint tables are unchanged.
