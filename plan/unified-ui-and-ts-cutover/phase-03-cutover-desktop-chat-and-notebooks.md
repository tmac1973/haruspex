# Phase 03 — Cut Over Desktop Chat & Notebooks to `haruspex-core`

**Depends on:** Phases 01, 02 · **Enables:** Phases 06, 07, 08

## Goal

Switch the Desktop SvelteKit Chat (`src/lib/stores/chat*.svelte.ts`) and Notebook Chat (`src/lib/stores/notebooks.svelte.ts`) stores from invoking the TypeScript `runAgentLoop()` to calling `rpc.chat_send_turn`, `rpc.chat_cancel_turn`, `rpc.chat_steer_turn`, `rpc.chat_compact`, and `rpc.notebook_chat_send`, subscribing to `subscribeCoreEvents()` (`src/lib/ipc/events.ts`) for live streaming tokens, reasoning deltas, tool steps, prompt cards, compaction updates, and turn completion. Keep Desktop-only tools (`capture_screen`, client-side DOCX/PPTX/ODT/PDF builders) wired through `webviewExecutor.ts` on Desktop and omitted on headless/remote turns.

## Files touched

- `src/lib/stores/chatRun.svelte.ts` — replace `runAgentLoop()` invocation with `rpc.chat_send_turn` / `rpc.chat_steer_turn` / `rpc.chat_cancel_turn` / `rpc.chat_compact` and `subscribeCoreEvents()` reducer handling `TokenDelta`, `ReasoningDelta`, `ToolRoundStart`, `ToolStep`, `Nudge`, `PromptRequest`, `PromptResolved`, `UsageUpdate`, `ContextManaged`, `TurnComplete`, `TurnError`, and `ResyncRequired`.
- `src/lib/stores/chat.svelte.ts` — remove TS compaction/memory-extraction triggers (now owned by `haruspex-core::chat::ChatTurnService` and `memory_pipeline`); reload conversation state from `rpc.db_get_conversation` on `ResyncRequired`.
- `src/lib/stores/notebooks.svelte.ts` — switch notebook chat sends to `rpc.notebook_chat_send` and `subscribeCoreEvents()`.
- `src/lib/delegates/webviewExecutor.ts` — keep only Desktop-only delegates (`capture_screen`, client-side slide/document builders) and `ask_user_question` / approval prompt forwarding via `rpc.core_interaction_reply` & `rpc.core_external_tool_reply`; remove `run_python` delegation (now native in Phase 02).
- `src/routes/+layout.svelte` — mount `webviewExecutor.ts` only when `isTauriRuntime()` is true; mount `subscribeCoreEvents()` unconditionally.
- `src/lib/stores/chat.test.ts`, `src/lib/stores/chat.concurrent.test.ts`, `src/lib/stores/chat.compaction.test.ts`, `src/lib/stores/chat.recovery.test.ts`, `src/lib/stores/notebooks.test.ts` — migrate mocks from `#lib/agent/loop.ts` to `#lib/ipc/rpc.ts` + `#lib/ipc/events.ts`.

## Steps

1. Refactor `src/lib/stores/chatRun.svelte.ts` to dispatch turns via `rpc.chat_send_turn`, steering via `rpc.chat_steer_turn`, cancellation via `rpc.chat_cancel_turn`, and manual compaction via `rpc.chat_compact`.
2. Wire `subscribeCoreEvents()` into the Chat store so concurrent conversations update independently by `sessionId`, prompt cards (`ask_user_question`, command/MCP approvals) resolve via `rpc.core_interaction_reply`, and `ResyncRequired` reloads messages cleanly from `rpc.db_get_conversation`.
3. Remove TS-side post-turn memory extraction and summarization calls from `chat.svelte.ts` (already executed inside `haruspex-core::chat`).
4. Cut over `src/lib/stores/notebooks.svelte.ts` to `rpc.notebook_chat_send` + `subscribeCoreEvents()`.
5. Update `src/routes/+layout.svelte` to initialize `subscribeCoreEvents()` for all runtimes and `webviewExecutor` only when `isTauriRuntime()` is true.
6. Migrate Chat and Notebook Vitest suites to mock `rpc.*` and emit synthetic `CoreEvent` envelopes through `subscribeCoreEvents()`.

## Build gate

- `npx vitest run src/lib/stores/chat*.test.ts src/lib/stores/notebooks.test.ts`
- `npm run lint && npm run check`
- `cargo clippy --manifest-path src-tauri/Cargo.toml --workspace --all-targets -- -D warnings`
- `make check`

## Test plan

- Vitest verifies streaming token/reasoning updates, concurrent multi-conversation isolation, prompt card reply round-trip, mid-turn steering, cancellation, and `ResyncRequired` recovery.
- Playwright `e2e-ui` / `e2e-app` smoke tests confirm Chat and Notebook conversations render and stream cleanly.

## Commit

`feat(chat,notebooks): cut over Desktop Chat and Notebooks stores to haruspex-core RPC and EventBus`

## Rollback

Revert the single commit; legacy TS loop files are not deleted until Phase 07, so reverting restores the previous TS execution path cleanly.
