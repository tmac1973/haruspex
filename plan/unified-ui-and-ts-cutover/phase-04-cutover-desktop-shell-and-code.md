# Phase 04 — Cut Over Desktop Shell & Code to `haruspex-core`

**Depends on:** Phase 01 · **Enables:** Phases 06, 07, 08

## Goal

Switch the Desktop SvelteKit Shell (`src/lib/stores/shell/`) and Code (`src/lib/stores/code/`) stores from running TS turn loops (`runCodeTurn`, `runSubtask`, TS shell prompt builders) to calling `rpc.shell_send_turn`, `rpc.shell_cancel_turn`, `rpc.code_send_turn`, `rpc.code_steer_turn`, `rpc.code_cancel_turn`, and `rpc.code_cancel_subtask`, consuming live updates from `subscribeCoreEvents()`.

## Files touched

- `src/lib/stores/shell/` — cut over shell turn execution and cancellation to `rpc.shell_send_turn` and `rpc.shell_cancel_turn`, passing live terminal state (`ShellTerminalState`) and consuming `CoreEvent` stream updates + command approval prompts via `rpc.core_interaction_reply`.
- `src/lib/stores/code/` — cut over Code turn execution, steering, cancellation, subtask cancellation, checkpoints, and background process management to `rpc.code_*` wrappers and `subscribeCoreEvents()`.
- `src/lib/stores/code/*.test.ts`, `src/lib/stores/shell/*.test.ts` — migrate mocks from `#lib/code/runCodeTurn.ts` / `#lib/agent/loop.ts` to `#lib/ipc/rpc.ts` + `#lib/ipc/events.ts`.

## Steps

1. Update Shell store turn dispatch to call `rpc.shell_send_turn` with the active session ID, prompt, and current `ShellTerminalState`, and wire Stop to `rpc.shell_cancel_turn`.
2. Update Shell event handling to subscribe to `subscribeCoreEvents()` filtered by `sessionId`, displaying shell command approval prompts and resolving them via `rpc.core_interaction_reply`.
3. Update Code store turn dispatch to call `rpc.code_send_turn`, steering to `rpc.code_steer_turn`, cancellation to `rpc.code_cancel_turn`, and subtask stop to `rpc.code_cancel_subtask`.
4. Update Code event handling to consume `CoreEvent` deltas, tool steps, subtask progress, checkpoint updates, and `ResyncRequired` reloads from `rpc.code_session_get`.
5. Migrate Shell and Code Vitest test suites to mock `rpc.*` and emit synthetic `CoreEvent` envelopes.

## Build gate

- `npx vitest run src/lib/stores/code/ src/lib/stores/shell/`
- `npm run lint && npm run check`
- `cargo clippy --manifest-path src-tauri/Cargo.toml --workspace --all-targets -- -D warnings`
- `make check`

## Test plan

- Vitest verifies Shell command approval round-trip, cancellation, and terminal-note payload passing.
- Vitest verifies Code streaming, steering, subtask cancellation, and `ResyncRequired` reload.
- Rust `shell_code_integration.rs` continues passing with zero regressions.

## Commit

`feat(shell,code): cut over Desktop Shell and Code stores to haruspex-core RPC and EventBus`

## Rollback

Revert the single commit; legacy TS `runCodeTurn` / `shell` prompt modules remain intact until Phase 07.
