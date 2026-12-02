# Phase 05 — Rust Inference HTTP/SSE Client, Model Catalog & Unified `CoreEvent` Bus

**Depends on:** Phase 03 · **Enables:** Phases 06–12

## Goal

Move the local Model Catalog (`models.rs`), OpenAI-compatible inference HTTP/SSE client, backend descriptor / sampling / reasoning resolution, and a unified `CoreEvent` broadcast bus into `haruspex-core`, and route Desktop's `src/lib/api.ts` through Rust. This eliminates WebView CORS and self-signed TLS restrictions for LLM requests (local `llama-server`, LAN remote servers, and OpenRouter) and establishes the single sequenced event stream that both Desktop Tauri and `src/web/` SSE will consume.

## Files touched

- `src-tauri/crates/haruspex-core/Cargo.toml` — add `reqwest` (`cookies`, `http2`, `json`, `multipart`, `query`, `rustls`, `stream`), `tokio-util` (`sync` for `CancellationToken`), `futures-util`, and `axum` under `[dev-dependencies]` for mock HTTP server tests.
- `src-tauri/crates/haruspex-core/src/secrets.rs` (new) — `SecretStore` trait (`get_secret`, `set_secret`, `delete_secret`, `known_secret_values`) plus `SecretRedactor` scrubbing bearer tokens, API keys, and basic-auth URLs from inference logs and error messages (preserving Haruspex's existing secret-redaction invariant).
- `src-tauri/crates/haruspex-core/src/models.rs` (moved from `src-tauri/src/models.rs`) — local Model Catalog, registry, imported GGUF discovery (via `haruspex_core::gguf`), VRAM/KV context fit ceilings (via `haruspex_core::model_fit`), and download/delete lifecycle using `EventBus` progress notifications instead of `tauri::AppHandle`.
- `src-tauri/src/models.rs` — thin Tauri command wrapper delegating to `haruspex_core::models` and forwarding progress events.
- `src-tauri/crates/haruspex-core/src/events/{mod.rs,types.rs}` (new) — `EventBus` backed by a bounded `tokio::sync::broadcast` channel (capacity 2,048) assigning monotonic `seq: u64` to typed `CoreEvent` enums (`TokenDelta`, `ReasoningDelta`, `ToolRoundStart`, `ToolStep`, `Nudge`, `PromptRequest`, `PromptResolved`, `TurnComplete`, `TurnError`, `UsageUpdate`, `ContextManaged`, `JobProgress`, `DownloadProgress`, `SettingsChanged`, `ResyncRequired`).
- `src-tauri/crates/haruspex-core/src/inference/{mod.rs,descriptor.rs,sampling.rs,client.rs,sse.rs,errors.rs}` (new) —
  - `descriptor.rs`: Rust port of `resolveBackendDescriptor` (`BackendKind`, `ModelCapabilityTier::SmallLean | Medium`, `ReasoningMode`, `EffortCaps`, OpenRouter catalog/effort rules, keyring API key resolution via `SecretStore`).
  - `sampling.rs`: Rust port of model sampling profiles (`qwen35`, `gemma4`, unrecognized-local empty defaults, code-context detection, custom/server/profile modes).
  - `client.rs` & `sse.rs`: direct `reqwest` HTTP/SSE streaming client (`chat_completion`, `chat_completion_stream` yielding full `StreamChunk` items including `delta.content`, `delta.reasoning_content`, `delta.reasoning_details`, `delta.tool_calls`, `finish_reason`, `usage`, `timings`, and in-band `error`) with `CancellationToken` abort support, TLS mode support (system / custom CA / LAN self-signed), OpenRouter 429 rate-limit backoff, 400 context-overflow `ContextOverflowError` parsing, and `SecretRedactor` applied to every logged error/URL.
- `src-tauri/src/inference_commands.rs` (new) — Tauri commands (`inference_complete`, `inference_stream_start` taking a `tauri::ipc::Channel<StreamChunk>` for lossless raw chunk streaming to `src/lib/api.ts`, `inference_stream_cancel`, `inference_resolve_descriptor`) plus Tauri event bridge forwarding `EventBus` items to the active window; registered in `generate_handler!` and `src-tauri/src/rpc_manifest.rs`.
- `src-tauri/src/server/mod.rs` — drop `--cors-origins` WebView pinning requirement for Rust-originated inference calls (keep loopback binding + bearer API key auth).
- `src/lib/api.ts` — switch `chatCompletion` and `chatCompletionStream` to call `rpc.inference_complete` / `rpc.inference_stream_start` (receiving full `StreamChunk` payloads over Tauri `Channel<StreamChunk>`) while preserving exact `ChatCompletionResponse`, `StreamChunk`, `ApiError`, and `AbortSignal` semantics.
- `src/lib/ipc/commands.ts`, `src/lib/ipc/gen/*.ts`, `src/lib/ipc/rpc.ts` — regenerated via `scripts/export-ipc-types.sh`.

## Steps

1. Update `src-tauri/crates/haruspex-core/Cargo.toml` to add `reqwest`, `tokio-util`, `futures-util`, and dev-dependency `axum`.
2. Implement `haruspex-core::events::EventBus` with `publish(CoreEvent) -> u64`, `subscribe() -> EventReceiver` (translating `RecvError::Lagged` into `CoreEvent::ResyncRequired { last_seq }`), and `ts-rs` exports on `CoreEvent`.
3. Define `SecretStore` and `SecretRedactor` in `haruspex-core::secrets` and implement `SecretStore` in `src-tauri/src/secrets.rs` (wrapping OS keyring + `ring` AEAD fallback and feeding registered secret values into `SecretRedactor`).
4. Move `src-tauri/src/models.rs` into `haruspex-core::models`, replacing `AppHandle::emit("download-progress", ...)` with `EventBus::publish(CoreEvent::DownloadProgress { ... })`, and leave thin Tauri commands in `src-tauri/src/models.rs`.
5. Port `descriptor.rs` and `sampling.rs` into `haruspex-core::inference`, consuming `haruspex_core::settings`, `haruspex_core::models`, and `SecretStore`. Mirror every rule tested in `src/lib/inference/descriptor.test.ts` and `src/lib/stores/settings.test.ts` (Gemma 4 sampling, Qwen 3.5/3.6/3.8 effort levels, unrecognized local GGUF defaults, and `small-lean` vs `medium` tiers).
6. Implement `haruspex-core::inference::{client,sse}` using `reqwest` and `tokio_util::sync::CancellationToken`, yielding typed `StreamChunk` structs (`delta.content`, `delta.reasoning_content`, `delta.reasoning`, `delta.reasoning_details`, `delta.tool_calls`, `finish_reason`, `usage`, `timings`, `error`), handling OpenRouter 429 retry with progress events, 400 context-overflow error parsing (`actual_tokens`, `limit_tokens`), and scrubbing all error/log text through `SecretRedactor`.
7. Expose `inference_complete`, `inference_stream_start` (streaming `StreamChunk` via `tauri::ipc::Channel<StreamChunk>`), `inference_stream_cancel`, and `inference_resolve_descriptor` in `src-tauri/src/inference_commands.rs` and `src-tauri/src/rpc_manifest.rs`; attach the Tauri `EventBus` forwarder in `src-tauri/src/lib.rs` setup.
8. Update `src/lib/api.ts` to route completions and streams through `rpc.inference_*` (`Channel<StreamChunk>`) while keeping Vitest mockability (`api.test.ts`). Run `scripts/export-ipc-types.sh`.

## Build gate

- `cargo check --manifest-path src-tauri/Cargo.toml -p haruspex-core`
- `cargo test --manifest-path src-tauri/Cargo.toml --workspace models inference events`
- `scripts/export-ipc-types.sh` (zero drift)
- `make check`

## Test plan

- Write Rust integration tests using a local mock `axum` HTTP server verifying: normal SSE streaming, tool-call delta assembly, `reasoning_content` / `reasoning_details`, in-band `chunk.error`, 400 context overflow parsing, OpenRouter 429 retry + `CancellationToken` abort, `SecretRedactor` scrubbing of API keys from HTTP/error logs, and `EventBus` lag → `ResyncRequired`.
- Port `descriptor.test.ts` (54 cases) into `haruspex-core::inference::descriptor::tests` and verify all moved `models::tests` pass inside `haruspex-core`.
- Manual desktop smoke test against both local `llama-server` and a remote OpenAI-compatible server / OpenRouter.

## Commit

`feat(core): move Model Catalog to haruspex-core and add Rust inference client and EventBus`

## Rollback

Revert `src/lib/api.ts` to direct `fetch()` to restore the previous transport while keeping `haruspex-core::inference`, `models`, and `EventBus` cleanly revertible. No DB schema changes.
