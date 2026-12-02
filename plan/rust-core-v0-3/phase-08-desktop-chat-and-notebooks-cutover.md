# Phase 08 — Desktop Chat & Notebooks Cutover to `haruspex-core` (WebView Delegates)

**Depends on:** Phases 04, 06 · **Enables:** Phases 09–12

## Goal

Implement the Desktop Tauri adapters for `ExternalToolDelegate` (delegating `run_python`/`reset_python` Pyodide and `.pptx`/`.docx`/`.odt` JS builders to the active WebView) and `InteractionDelegate` (delegating `ask_user_question`, `show_preview`, `create_skill` review editor, `propose_job`, and file-conflict prompts), register them on `Arc<HaruspexCore>`, port memory recall/extraction/dedupe orchestration into `haruspex-core::memory_pipeline`, and cut Desktop **Chat** and **Notebooks** over from the TypeScript agent loop to `haruspex-core`.

## Files touched

- `src-tauri/src/webview_delegates.rs` (new) — Tauri implementations of `ExternalToolDelegate` and `InteractionDelegate`: emits typed `core://external-tool-request` / `core://interaction-request` events to the active Desktop window and awaits a `tokio::sync::oneshot` reply resolved via `rpc.core_external_tool_reply` / `rpc.core_interaction_reply` (with timeout, `CancellationToken` abort, and `WindowEvent::Destroyed` cleanup).
- `src-tauri/src/lib.rs` — register `WebViewExternalToolDelegate` and `WebViewInteractionDelegate` in `Arc<HaruspexCore>`'s Desktop-default delegate slots when the Desktop main window initializes, and clear them when the window is destroyed (Desktop-initiated turns pass that Desktop delegate per turn; background jobs and web turns pass their own delegates).
- `src-tauri/crates/haruspex-core/src/memory_pipeline/{mod.rs,recall.rs,extraction.rs,dedupe.rs,scheduler.rs}` (new) — Rust port of per-turn memory recall (scaling 500→1,000 tokens / 6→8 hits on ≥ 64K contexts), idle post-turn extraction (`thinkingEnabled: false`), and duplicate review/grouping.
- `src-tauri/crates/haruspex-core/src/chat/{mod.rs,turn.rs,steering.rs,citations.rs,images.rs}` (new) — Rust Chat & Notebook turn orchestrator on `HaruspexCore`: builds system prompt + memory recall + active skills + `lastTurnTools` / compaction, queues mid-turn steering messages, runs `run_agent_loop`, commits assistant messages + steps + stats to SQLite, resolves eligible reply images, and schedules background memory extraction.
- `src-tauri/src/chat_commands.rs` (new) — typed Tauri commands (`chat_send_turn`, `chat_steer_turn`, `chat_cancel_turn`, `chat_retry_turn`, `chat_compact`, `notebook_chat_send`, `core_external_tool_reply`, `core_interaction_reply`) registered in `generate_handler!` and `src-tauri/src/rpc_manifest.rs`.
- `src/lib/delegates/webviewExecutor.ts` (new) — Desktop WebView listener initialized in `src/routes/+layout.svelte` handling `core://external-tool-request` (`run_python`, `reset_python`, `build_pptx`, `build_docx`, `build_odt`) and `core://interaction-request` (`ask_user_question`, `show_preview`, `open_review_editor`, `resolve_file_conflict`, `propose_job`, `request_approval`).
- `src/routes/+layout.svelte` — initialize `initWebviewExecutor()` on mount.
- `src/lib/stores/chat/{turnDriver,streaming,compactionBridge}.ts` — swap `turnDriver.ts` from TS `runAgentLoop` to `rpc.chat_send_turn` / `rpc.chat_steer_turn` / `rpc.chat_cancel_turn` and drive reactive streaming/steps/nudges (`AGENT_CHECK_STEP`) from `CoreEvent`.
- `src/lib/notebooks/notebookChat.svelte.ts` — swap Notebook chat turns from TS `runEphemeralTurn`/`runAgentLoop` to `rpc.notebook_chat_send` + `CoreEvent`.
- `src/lib/ipc/commands.ts`, `src/lib/ipc/gen/*.ts`, `src/lib/ipc/rpc.ts` — regenerated via `scripts/export-ipc-types.sh`.

## Steps

1. Implement `WebViewExternalToolDelegate` and `WebViewInteractionDelegate` in `src-tauri/src/webview_delegates.rs` using per-request UUID correlation IDs and `tokio::sync::oneshot` channels registered on `Arc<HaruspexCore>`, cleaning up pending channels on `WindowEvent::Destroyed` or `CancellationToken::cancel()`.
2. Create `src/lib/delegates/webviewExecutor.ts` and call `initWebviewExecutor()` in `src/routes/+layout.svelte` so the active Desktop WebView executes `run_python`, `reset_python`, `build_pptx`, `build_docx`, `build_odt`, and interactive UI prompts (`ask_user_question`, `show_preview`, `create_skill` review editor, `propose_job`, file-conflict modal, command approval dialog) on demand from `haruspex-core`.
3. Port memory recall, background extraction (`thinkingEnabled: false`), and duplicate grouping into `haruspex-core::memory_pipeline`, wiring idle turn-finished scheduling inside `HaruspexCore`.
4. Implement `haruspex-core::chat` covering Chat and Notebook turns: history assembly, compaction trigger, steering queue, `run_agent_loop` execution with live `CoreEvent` streaming (`TokenDelta`, `ToolRoundStart`, `ToolStep`, `Nudge`, `UsageUpdate`, `TurnComplete`, `TurnError`), citation processing, generated image/audio placement, and post-commit `resolve_reply_images`.
5. Register `chat_*`, `notebook_chat_send`, and `core_*_reply` in `src-tauri/src/chat_commands.rs` and `src-tauri/src/rpc_manifest.rs`; run `scripts/export-ipc-types.sh`.
6. Update `src/lib/stores/chat/{turnDriver,streaming,compactionBridge}.ts` and `src/lib/notebooks/notebookChat.svelte.ts` to call `rpc.*` and consume `CoreEvent`, keeping all reactive Svelte UI state, concurrent multi-chat tabs, and message persistence identical.

## Build gate

- `cargo check --manifest-path src-tauri/Cargo.toml -p haruspex-core`
- `cargo test --manifest-path src-tauri/Cargo.toml --workspace chat memory_pipeline`
- `scripts/export-ipc-types.sh` (zero drift)
- `make check`

## Test plan

- Add Rust integration tests for `haruspex-core::chat` covering: multi-turn Chat with streaming, mid-turn steering, abort/partial commit, compaction trigger, memory recall + background extraction, `ExternalToolDelegate` round-trip for `run_python` and `.pptx` generation, and `InteractionDelegate` round-trip for `ask_user_question` and `show_preview`.
- Run `chat.test.ts`, `chat.compaction.test.ts`, `chat.concurrent.test.ts`, `chat.recovery.test.ts`, and `src/lib/notebooks/notebookChat.test.ts` against mocked `rpc.*` + `CoreEvent` streams.
- Manual desktop smoke test: run Chat web research (verify hero images render with zero false nudge + live streaming), run a `run_python` matplotlib chart, generate a `.pptx` deck, trigger `ask_user_question`, and chat inside a Notebook.

## Commit

`feat(chat): cut over Desktop Chat, Notebooks, and memory pipeline to haruspex-core`

## Rollback

Revert `src/lib/stores/chat/turnDriver.ts` and `src/lib/notebooks/notebookChat.svelte.ts` to invoke the still-present TS `runAgentLoop`; SQLite conversation and memory tables are completely unchanged.
