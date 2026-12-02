# Phase 06 — `HaruspexCore` Facade, Core Rust Agent Loop, Native Tools & Pluggable Delegates

**Depends on:** Phase 05 · **Enables:** Phases 07–12

## Goal

Introduce the top-level `HaruspexCore` facade struct (mounted as `Arc<HaruspexCore>` in Tauri state), move the pure Rust leaf helpers and native domain services required by the agent loop (including media engines, blob caches, and notebook file/link services) into `haruspex-core`, port the core agent loop (`run_agent_loop` and `run_ephemeral_turn`), tool-call parser, context-budget manager, compaction engine, recovery/nudge heuristics, and native Rust tool adapters into `haruspex-core`, and define the two pluggable traits (`ExternalToolDelegate` for WebView-hosted Pyodide, JS `.pptx`/`.docx`/`.odt` builders, and Three.js 3D checks; per-turn `InteractionDelegate` for interactive user prompts, previews, approvals, and review editors). This delivers a complete, GUI-free agent engine proven by unit and mock-LLM integration tests before cutting over live workloads in Phase 07.

## Files touched

- `src-tauri/crates/haruspex-core/Cargo.toml` — add pure Rust dependencies used by moved native services (`grep`, `ignore`, `globset`, `scraper`, `async-imap`, `mail-parser`, `lettre`, `serde_norway`, `rmcp`, `pdf-extract`, `pdfium-render`, `calamine`, `zip`, `image`, `base64`, `rust_xlsxwriter`, `unicode-normalization`, `ipnet`, `urlencoding`, `tokio-tungstenite`, `shared_child`, `hound`).
- `src-tauri/crates/haruspex-core/build.rs` (new) & `src-tauri/crates/haruspex-core/src/guide.rs` (new) — `build.rs` scans `../../../docs/guide/*.md` and generates `include_str!` entries compiled into `haruspex_core::guide` so new guide pages are bundled automatically with zero Tauri asset-resolver dependency.
- `src-tauri/crates/haruspex-core/src/core.rs` (new, re-exported in `lib.rs`) — `pub struct HaruspexCore` owning `Db`, `SettingsStore`, `ModelCatalog`, `EventBus`, `InferenceQueue`, `InferenceClient`, `ToolRegistry`, `SecretStore`, `SecretRedactor`, `ScreenCaptureService`, and Desktop-default `Arc<RwLock<Option<Arc<dyn ExternalToolDelegate>>>>` / `Arc<RwLock<Option<Arc<dyn InteractionDelegate>>>>` slots (with every turn/job entrypoint accepting an explicit per-turn `Arc<dyn InteractionDelegate>` so concurrent Desktop turns, unattended jobs, and Owner/Guest web turns never hijack one another).
- `src-tauri/src/lib.rs`, `src-tauri/src/screen_service.rs` (new) — construct and manage `Arc<HaruspexCore>` in Tauri state during setup, injecting `TauriScreenCaptureService` (the OS/window-dependent screen capture implementation).
- `src-tauri/crates/haruspex-core/src/services/` (moved pure Rust modules from `src-tauri/src/`) — move non-Tauri leaf helpers and domain services into `haruspex-core`:
  - Leaf process/env utilities: `sidecar_util.rs`, `process_util.rs`, `media_env.rs`, `sidecar_process.rs`
  - Blob/media caches: `blobs/` (`blob_cache.rs`, `image_cache/`, `audio_cache/`)
  - Media generation engines & registries: `media/` (`comfy.rs`, `comfy_models.rs`, `image_engine.rs`, `image_models.rs`, `lemonade.rs`, `toolchest.rs`, `ace.rs`, `image_gen/`, `speech_server.rs`, `video/`)
  - Core tool services: `fs_tools/`, `proxy/`, `integrations/{email,dav,mcp}`, `memory/`, `skills/` (discovery, parse, write, `agents_md.rs`), `tasks/`, `camera/`, `agent_feedback.rs`, `notebook_files/`, `notebook_links.rs`, and read-only `code_search/` (`src-tauri/src/code_tools/{search,rank}` for `code_grep` and `code_glob`).
  - Thin Tauri command wrappers remain in `src-tauri/src/` delegating to `HaruspexCore`.
- `src-tauri/crates/haruspex-core/src/agent/{mod.rs,types.rs,loop_driver.rs,iteration.rs,model_call.rs,ephemeral.rs,parser.rs,heuristics.rs,nudges.rs,recovery.rs,final_answer.rs,forced_final.rs,stuckness.rs,token_estimate.rs,context_budget.rs,compaction.rs,deferred.rs,skill_gate.rs}` (new) — complete Rust port of the agent loop (taking an explicit per-turn `Arc<dyn InteractionDelegate>` and `Option<Arc<dyn ExternalToolDelegate>>`), parser (`strip_non_tool_text` fence handling + truncated `use_tool` validation), `NudgeState` (with fetched `hero_image` whitelisting and `CoreEvent::Nudge`), `force_final_tool_call` (preserving `tools`), token estimation (1,024/image + `reasoning_details`), self-calibrating budget (`DROPPED_TURNS_NOTE` post-system), scaled compaction (`min(25% ctx, 35% total)`, 4-turn floor), deferred tools (`load_tools` inlining covering skills + `use_tool`), `recall_result`, and `SecretRedactor` scrubbing on tool outputs, persisted steps, and `CoreEvent` payloads.
- `src-tauri/crates/haruspex-core/src/tools/{mod.rs,registry.rs,delegates.rs,native/}` (new) —
  - `ToolRegistry` + unified policy (`small-lean` vs `medium` tiers, deferred families, allowlists, mode profiles).
  - `#[async_trait] pub trait ExternalToolDelegate: Send + Sync` (`supports`, `execute` covering `run_python`, `reset_python`, `build_pptx`, `build_docx`, `build_odt`, `render_3d_preview`).
  - `#[async_trait] pub trait InteractionDelegate: Send + Sync` (`ask_user`, `request_approval`, `show_preview`, `open_review_editor`, `resolve_file_conflict`, `propose_job`) plus `HeadlessInteractionDelegate` default for unattended runs.
  - Native tool adapters in `tools/native/` for `fs_*`, `web_search`/`fetch_url`/`research_url`/`image_search`, `email`, `calendar`, `contacts`, `mcp`, `memory`/`remember`, `skills`, `tasks`, `camera`, `video`, `screen` (via `ScreenCaptureService`), `media_gen` (image/video/music/speech via `services::media` + `services::blobs`), `haruspex_docs` (via `haruspex_core::guide`), `haruspex_feedback`, `load_tools`, `recall_result`, `code_grep`, and `code_glob`.
- `src-tauri/crates/haruspex-core/src/prompts/{mod.rs,chat.rs,shell.rs,code.rs}` (new) — tier-aware system prompt builders matching `src/lib/agent/systemPrompt.ts`, `src/lib/shell/systemPrompt.ts`, and `src/lib/code/systemPrompt.ts`.
- `src-tauri/crates/haruspex-core/tests/agent_loop_integration.rs` (new) — mock-LLM integration tests exercising multi-round tool calls, streaming, nudges, overflow recalibration, deferred tools with inline skills, forced final tool, steering, secret redaction, concurrent per-turn `InteractionDelegate` isolation, and `CancellationToken` cancellation.

## Steps

1. Update `src-tauri/crates/haruspex-core/Cargo.toml` with the pure Rust crates needed by the moved services, and add `src-tauri/crates/haruspex-core/build.rs` + `src/guide.rs` to generate `include_str!` bindings for every `docs/guide/*.md` file.
2. Move leaf helpers (`sidecar_util`, `process_util`, `media_env`, `sidecar_process`), blob caches (`blob_cache`, `image_cache`, `audio_cache`), media engines (`comfy`, `comfy_models`, `image_engine`, `image_models`, `lemonade`, `toolchest`, `ace`, `image_gen`, `speech_server`, `video`), and pure tool services (`fs_tools`, `proxy`, `integrations/{email,dav,mcp}`, `memory`, `skills`, `tasks`, `camera`, `agent_feedback`, `notebook_files`, `notebook_links`, read-only `code_tools/{search,rank}`) into `haruspex-core::services`, replacing any Tauri event emits with `EventBus::publish`. Define `ScreenCaptureService` trait implemented in `src-tauri/src/screen_service.rs`, and keep thin Tauri command wrappers in `src-tauri/src/`.
3. Define `ExternalToolDelegate`, `InteractionDelegate` (including `show_preview`), `HeadlessInteractionDelegate`, and `ToolRegistry` in `haruspex-core::tools`.
4. Port `parser.rs`, `token_estimate.rs`, `context_budget.rs`, `compaction.rs`, `nudges.rs`, `heuristics.rs`, `stuckness.rs`, `deferred.rs`, `skill_gate.rs`, `model_call.rs`, `recovery.rs`, `final_answer.rs`, `forced_final.rs`, `iteration.rs`, `loop_driver.rs`, and `ephemeral.rs` into `haruspex-core::agent`, plus `prompts/{chat,shell,code}.rs`. Require callers of `run_agent_loop` and `run_ephemeral_turn` to pass an explicit per-turn `Arc<dyn InteractionDelegate>` and apply `SecretRedactor` to every logged/emitted/persisted tool output and error string.
5. Implement native tool adapters in `haruspex-core::tools::native/` and construct `HaruspexCore` in `haruspex-core/src/core.rs`; mount `Arc<HaruspexCore>` in Tauri managed state inside `src-tauri/src/lib.rs`.
6. Write `agent_loop_integration.rs` against a local mock `axum` SSE server covering streaming answers, parallel tool batches with `InferenceQueue` slot release, `load_tools` inline skill preload + `use_tool`, fetched `hero_image` skipping phantom-image nudge, hallucinated image triggering `CoreEvent::Nudge` + `image_search`, context-overflow retry during final synthesis, `force_final_tool` preserving `tools`, `SecretRedactor` scrubbing secrets from tool outputs and `CoreEvent` payloads, concurrent turns with distinct `InteractionDelegate`s, and `ExternalToolDelegate` invocation for `run_python`.

## Build gate

- `cargo check --manifest-path src-tauri/Cargo.toml -p haruspex-core` (zero `tauri` dependency)
- `cargo clippy --manifest-path src-tauri/Cargo.toml --workspace --all-targets -- -D warnings`
- `cargo test --manifest-path src-tauri/Cargo.toml --workspace`
- `node scripts/check-rust-cycles.mjs`

## Test plan

- Port and pass unit test coverage matching `parser.test.ts`, `parser.useTool.test.ts`, `heuristics.test.ts`, `nudges.test.ts`, `finalAnswer.test.ts`, `forcedFinal.test.ts`, `recovery.test.ts`, `contextBudget.test.ts`, `compaction.test.ts`, `_skillGate.test.ts`, and `loop.test.ts`, plus all moved `comfy_models::tests`, `image_models::tests`, `audio_cache`, `image_cache`, and `blob_cache` tests inside `haruspex-core`.
- Run `agent_loop_integration.rs` against a local mock `axum` SSE server verifying exact `CoreEvent` sequences, secret redaction guarantees, per-turn delegate isolation, and `CancellationToken` aborts.

## Commit

`feat(core): add HaruspexCore facade, Rust agent loop, native services/tools, and pluggable delegates`

## Rollback

No live Desktop/Web callers switch to `HaruspexCore::agent` yet; existing Tauri commands delegate transparently to moved services with identical behavior. Safe to revert cleanly with zero data impact.
