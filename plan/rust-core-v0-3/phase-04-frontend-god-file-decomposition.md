# Phase 04 — Decompose Frontend God-Files & Expand Typed RPC Adoption (`A3` + `A4`)

**Depends on:** Phase 03 · **Enables:** Phases 08, 09

## Goal

Split the three remaining frontend God-files (`src/lib/agent/tools/registry.ts` at 1,185 LOC, `src/lib/stores/chat.svelte.ts` at 2,012 LOC, and `src/lib/stores/code.svelte.ts` at 1,928 LOC) into focused, single-responsibility modules that comply with ESLint's line and complexity budgets, and migrate their Tauri `invoke()` call sites onto `src/lib/ipc/rpc.ts`. Breaking these files apart before the Rust agent-loop cutover makes Phases 08 and 09 surgical swaps rather than surgery on 2,000-line monoliths.

## Files touched

- `src/lib/agent/tools/registry/{store,policy,schema,execute,index}.ts` (new) — split `registry.ts` into: tool registration map (`store.ts`), unified mode/tier/allowlist eligibility table replacing duplicated lists across `_families.ts`/`_codeTabProfile.ts`/`_leanProfile.ts` (`policy.ts`), JSON schema shaping (`schema.ts`), and execution + skill-gate dispatch (`execute.ts`).
- `src/lib/agent/tools/registry.ts` — thin barrel re-exporting from `registry/index.ts`.
- `src/lib/stores/chat/{state.svelte,conversations,messages,turnDriver,streaming,compactionBridge,index}.ts` (new) — split `chat.svelte.ts` into reactive conversation state, DB persistence, message assembly/rehydration, turn driver, streaming/step callbacks, and compaction triggers.
- `src/lib/stores/chat.svelte.ts` — thin barrel re-exporting public API so Svelte components require zero import churn.
- `src/lib/stores/code/{state.svelte,sessions,worktrees,turnDriver,subtasks,checkpoints,index}.ts` (new) — split `code.svelte.ts` along its clear domain seams.
- `src/lib/stores/code.svelte.ts` — thin barrel re-exporting public API.
- `src-tauri/src/rpc_manifest.rs`, `src/lib/ipc/rpc.ts` — add conversation, code-session, checkpoint, and message DB commands to the typed RPC manifest and switch `stores/chat/` and `stores/code/` to call `rpc.*`.
- `eslint.config.js` — add an error-level override (`max-lines: 400`, `max-lines-per-function: 80`, `complexity: 15`) for `src/lib/stores/{settings,chat,code}/**` and `src/lib/agent/tools/registry/**` so refactored modules cannot regrow into God-files.

## Steps

1. Split `src/lib/agent/tools/registry.ts` into `registry/{store,policy,schema,execute,index}.ts`, unifying per-tool metadata (`category`, `family`, `modes`, `leanIncluded`, `subtaskAllowed`) in `policy.ts` so adding or checking a tool touches one declaration instead of 4–5 files. Verify the `stores/chat.svelte` architecture import guard remains clean.
2. Split `src/lib/stores/chat.svelte.ts` into `stores/chat/{state.svelte,conversations,messages,turnDriver,streaming,compactionBridge,index}.ts`, keeping `turnDriver.ts` cleanly isolated as the single seam that Phase 08 will swap from TS `runAgentLoop` to `haruspex-core`.
3. Split `src/lib/stores/code.svelte.ts` into `stores/code/{state.svelte,sessions,worktrees,turnDriver,subtasks,checkpoints,index}.ts`, isolating `turnDriver.ts` and `subtasks.ts` as the seams Phase 09 will swap to `haruspex-core`.
4. Add conversation, message, code-session, PR, and checkpoint commands to `src-tauri/src/rpc_manifest.rs`, run `scripts/export-ipc-types.sh`, and replace raw `invoke<T>()` calls in `stores/chat/` and `stores/code/` with `rpc.*`.
5. Enable ESLint `'error'` enforcement for `max-lines`, `max-lines-per-function`, and `complexity` on the newly split directories (`stores/settings/`, `stores/chat/`, `stores/code/`, `agent/tools/registry/`).

## Build gate

- `scripts/export-ipc-types.sh` (zero drift)
- `! rg -n "stores/chat\.svelte" src/lib/sandbox/ src/lib/agent/tools/`
- `make check` (`lint` with zero errors on newly enforced directories, `format:check`, `svelte-check`, full Vitest, Rust fmt/clippy/test)

## Test plan

- Verify all existing tests pass unchanged: `chat.test.ts`, `chat.compaction.test.ts`, `chat.concurrent.test.ts`, `chat.recovery.test.ts`, `code.test.ts`, `registry*.test.ts`, `_deferred*.test.ts`, `_leanProfile.test.ts`.
- Add a focused unit test in `src/lib/agent/tools/registry/policy.test.ts` verifying every registered tool has valid family/mode/lean declarations with no orphaned names.

## Commit

`refactor(frontend): split registry, chat, and code God-files and adopt typed RPC`

## Rollback

Pure frontend modularization + typed IPC wrapper adoption with zero data or protocol changes. Safe to revert in one commit or split into three independent PRs (one per monolith).
