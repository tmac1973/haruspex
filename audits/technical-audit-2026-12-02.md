# Haruspex Technical Architecture Audit (2026-12-02)

Companion technical reference to `audits/review-2026-12-02.md`. Captures exact file paths, line numbers, constants, dependency cycles, runtime invariants, and concrete implementation checklists gathered during the December 2026 review so future sessions can act on items directly without re-auditing the entire codebase.

---

## 0. Codebase Scale Snapshot (vs. June 2026 Audit)

| Metric                             | June 2026 (`audits/archive/architecture-2026-06-09.md`) | December 2026                                                                                                     |
| ---------------------------------- | ------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------- |
| Total LOC (incl. tests)            | ~48k                                                    | **546,325** (382,561 TS/Svelte across 2,518 files; 163,764 Rust across 347 files)                                 |
| Non-test LOC                       | ~40k                                                    | **~384k** (228,224 TS/Svelte prod; ~156,166 Rust incl. inline `#[cfg(test)]`)                                     |
| Vitest test files                  | 35                                                      | **907** (154,337 LOC)                                                                                             |
| Registered `#[tauri::command]`     | 135                                                     | **640** (368 `ts-rs` files in `src/lib/ipc/gen/`, 787 literal `invoke()` calls)                                   |
| SQLite tables                      | ~6                                                      | **38** (`src-tauri/src/db/`, single `Arc<Mutex<Connection>>`)                                                     |
| Registered LLM tools               | ~20                                                     | **119 built-in** across 30 categories (+ dynamic `mcp`)                                                           |
| Job types                          | 1                                                       | **13** (`src/lib/agent/jobs/types/`)                                                                              |
| Bundled `externalBin` sidecars     | 3                                                       | **10** (`llama-server`, `whisper-server`, `koko`, `ruff`, `node`, `uv`, `sd-server`, `ffmpeg`, `ffprobe`, `melt`) |
| Backend top-level dependency graph | Acyclic (depth 2)                                       | **28-module SCC + 3-module SCC**                                                                                  |

### Largest God-Files (Non-Test)

- `src/lib/stores/settings.ts` — 2,719 LOC (128 exports, 87 functions, `AppSettings` L521–1165 has 142 top-level fields)
- `src-tauri/src/models.rs` — 2,625 LOC
- `src/lib/agent/jobs/types/guided-planning/pipeline.ts` — 2,437 LOC
- `src-tauri/src/video/project.rs` / `commands.rs` — 2,312 / 1,931 LOC
- `src/lib/stores/chat.svelte.ts` — 2,012 LOC (doubled from 1,033 LOC; 43 imports, 54 exports)
- `src/lib/stores/code.svelte.ts` — 1,928 LOC (`CodeSession` class L182–1569)
- `src-tauri/src/owner/server.rs` / `remote/server.rs` — 1,837 / 1,746 LOC
- `src/lib/sandbox/python.worker.ts` — 1,827 LOC
- `src-tauri/src/server/mod.rs` — 1,803 LOC
- `src/lib/agent/jobs/types/autonomous-coding/pipeline.ts` — 1,685 LOC
- `src-tauri/src/inference_queue.rs` — 1,504 LOC (~684 impl + ~820 tests)
- `src/lib/agent/jobs/runner.svelte.ts` — 1,251 LOC
- `src/lib/stores/shell.svelte.ts` — 1,232 LOC
- `src/lib/agent/tools/registry.ts` — 1,185 LOC
- `src-tauri/src/lib.rs` — 1,164 LOC (84 `mod`s, 30+ `app.manage`, 6 custom URI schemes, 640 commands)

Note: `eslint.config.js:57-60` sets `max-lines` (400) and `max-lines-per-function` (80) to `'warn'` and `package.json:27` runs `eslint src/` without `--max-warnings=0`, so size limits are advisory only.

---

## 1. Detailed Findings: Bugs, Fix Now (`B1`–`B7`)

### `B1` — Local Sampling & Coding-Context Misclassification

- **Root cause:**
  - `src/lib/inference/descriptor.ts:212-234`: `MODEL_TRAITS` only matches `qwen3827b`, `qwen3627b`, `qwen38`, `qwen36`, `qwen35`. `LOCAL_DEFAULT_FAMILY = 'qwen3.5'`.
  - `src/lib/inference/descriptor.ts:321-349` (`resolveLocalDescriptor`): Unconditionally sets `qwenTuning: true`, `samplingFamily: traits?.family ?? LOCAL_DEFAULT_FAMILY`, `reasoningMode: { kind: 'template-kwarg', kwarg: 'enable_thinking' }`, `reasoningSupported: true`.
  - `src-tauri/src/models.rs:340`: 16 GB default `gemma-4-12b-it-UD-Q6_K_XL` therefore receives `presence_penalty: 1.5, top_k: 20, min_p: 0.0` (wrong for Gemma 4) and `enable_thinking`. Any new non-Qwen model (e.g., Ternary Bonsai 27B Q2) will hit the same bug.
  - `src/lib/inference/descriptor.ts:215`: `qwen38` (matching `qwen3.8-flash`) maps to `'qwen3.5'` (`presence_penalty: 1.5` in thinking/general and non-thinking — `src/lib/stores/settings.ts:2393-2439`). Verify Qwen 3.8 Flash's recommended sampling card.
  - `src/lib/agent/loop/heuristics.ts:120-133`: `isCodeContext` only triggers coding sampling (`temp: 0.6, presence_penalty: 0.0`) when a tool message has `<diagnostics file="...py">` or assistant calls touch Python (`run_python` / `.py`). Writing TS, JS, Rust, SQL, JSON, shell scripts in Chat stays on `temp: 1.0, presence_penalty: 1.5`.
- **Fix checklist:**
  1. Do not set `qwenTuning: true` or `LOCAL_DEFAULT_FAMILY = 'qwen3.5'` for unrecognized or non-Qwen local models; only enable Qwen sampling/kwargs when the model's family is explicitly Qwen (and add explicit Gemma 4 / generic profiles until `I1` unifies metadata in Rust).
  2. Audit `qwen3.8-flash` sampling card (`presence_penalty`, `temperature`, `top_p`, `top_k`) and add an explicit `qwen38flash` entry if distinct from `qwen3.5`.
  3. Broaden `isCodeContext` (or pass `codeMode` / file-extension detection) beyond `.py` to cover common code/config extensions and `codeMode` turns.

### `B2` — `<think>` & Code-Fence Leaks in Text Tool-Call Parsing / Recovery

- **Root cause:**
  - `src/lib/api.ts:1037-1042` merges `reasoning_content ?? reasoning` and `content` into a single `response.content` string (`<think>…</think>\n\n<answer>`).
  - `src/lib/agent/parser.ts:388-434` (`resolveRawToolCalls`): When `structured` calls are absent, runs `hasToolCalls` / `extractToolCalls` (`<tool_call>`) and `hasFunctionStyleToolCalls` / `parseFunctionStyleToolCalls` (`<function=...>`) directly against raw `response.content` **without stripping `<think>...</think>` or fenced code blocks**.
  - `src/lib/agent/loop/recovery.ts:161-197` (`tryMalformedToolCall`): Tests raw `response.content` for `<tool_call>` / `<function=`, hijacking up to 3 retries (`MAX_MALFORMED_TOOL_CALL_RETRIES = 3`) then `forced_stop` if prose/thinking/code mentions those literals after a tool round.
  - `src/lib/agent/loop/recovery.ts:205-225` (`tryDegradedOutput`): Runs `.trim()` on raw `response.content` without stripping `<think>`.
  - `src/lib/agent/loop/heuristics.ts:71-90` (`findPhantomImageUrls`): Also scans raw `response.content` including `<think>`.
  - `src/lib/agent/parser.ts:39`: `if (parsed.name && parsed.arguments)` drops valid zero-arg text calls if `arguments` is omitted.
  - `src/lib/agent/parser.ts:258-272`: `missingRequiredArg` validates `call.name` against `tools` _before_ `unwrapUseTool` runs, so truncated `use_tool` calls only validate `{ name, arguments }` rather than the deferred tool's required schema fields.
  - `src/lib/agent/textToolCalls.ts:113`: `splitRoundForDisplay` uses `lastIndexOf('</think>')`, which breaks if prose quotes `</think>`.
- **Fix checklist:**
  1. Immediate: strip `<think>` blocks (including unclosed) and fenced code blocks before running text tool-call fallbacks in `parser.ts`, `tryMalformedToolCall`, `tryDegradedOutput`, and `findPhantomImageUrls`.
  2. Validate deferred tool required args after `unwrapUseTool` when `wasTruncated(response)`.
  3. Follow-up cleanup: store `reasoning?: string` separately from `content: string` on `ChatCompletionResponse` instead of folding/re-splitting with `<think>` regexes across 6 modules.

### `B3` — Unclosed `<think>` Breaks `hasNonThinkingContent`

- **Root cause:** `src/lib/agent/loop/heuristics.ts:158-161`:
  ```ts
  return content.replace(/<think>[\s\S]*?<\/think>/g, '').trim().length > 0;
  ```
  When `finish_reason === 'length'` cuts off an unclosed `<think>` block, the regex fails to match, `hasNonThinkingContent` returns `true`, `tryContinueOnLength` (`src/lib/agent/loop/recovery.ts:105-154`) calls `pushNudge(..., stripThinking = true)` which strips it to `""`, sending `{ role: 'assistant', content: '' }` + `{ role: 'user', content: 'Continue.' }`.
- **Fix:** Use `stripThinkBlocks(content).trim().length > 0` (which strips both closed and unclosed `<think>` blocks) and add a regression unit test in `heuristics.test.ts` / `loop.test.ts`.

### `B4` — `streamFinalSynthesis` Missing In-Band `chunk.error` & Overflow-400 Retry

- **Root cause:** `src/lib/agent/loop/modelCall.ts:333-388` (`streamSynthesisOnce`):
  1. Does not check `chunk.error` on SSE chunks (unlike `src/lib/agent/loop/toolRoundStream.ts:26-27,82-100`). An in-band provider error looks like empty output and triggers pointless fallback retries (first `thinking=false`, then dropping `tools` and busting 100% of KV cache).
  2. Does not catch `parseContextOverflow` 400 errors to recalibrate `calibration` and refit/retry once (unlike `sendGuardedCompletion`).
- **Fix:** Check `chunk.error` inside `streamSynthesisOnce` (throwing retryable error matching `toolRoundStream.ts`) and wrap the call in the same overflow recalibrate+refit retry helper used by `sendGuardedCompletion`.

### `B5` — `getRunningCount()` Is Global Across All Lanes

- **Root cause:**
  - `src-tauri/src/inference_queue.rs:171-177`: `TicketDto` omits `lane`.
  - `src/lib/agent/inferenceQueue.svelte.ts:270-272`: `getRunningCount()` counts all active tickets across local and remote lanes.
  - `src/lib/stores/llamaServer.svelte.ts:316,338`: `restartServerWhenIdle` defers local `llama-server` restart whenever `getRunningCount() > 0`.
- **Fix:** Add `lane: String` to `TicketDto`, regenerate IPC types via `./scripts/export-ipc-types.sh`, add `getLaneRunningCount(lane: string)` (or `isLocalLaneBusy()`), and use it in `llamaServer.svelte.ts`.

### `B6` — Local `llama-server` Lifecycle, MTP Fit & `delete_model` Orphans

- **Root causes:**
  1. `src/lib/components/settings/InferenceSection.svelte:70-79`: invokes `context_fit_ceiling` without passing `mtp`, so `src-tauri/src/models.rs:1604` defaults `mtp` to `true`. Toggling MTP in `ModelsSection.svelte:226-229` neither restarts the server nor refreshes `ctxCeiling`.
  2. `src-tauri/src/server/mod.rs:936-967` (`respawn_cpu_fallback`): unlike `respawn_ctx_backoff` and `respawn_without_mtp`, does not increment `generation` or spawn a new health poller task.
  3. `src-tauri/src/server/mod.rs:700-707,980-1016` (`respawn_auto_restart`): restarts on `Ready`-state crashes with no retry limit or cooldown/backoff.
  4. `src-tauri/src/server/mod.rs:101`: `ServerConfig::default().ctx_size = 16384` (below `MIN_CONTEXT = 32768`).
  5. `src-tauri/src/models.rs:1500-1509` (`delete_model`): deletes only the main `.gguf`; leaves `mmproj` (~900 MB) and sibling MTP drafter (~465 MB) on disk.
- **Fix checklist:**
  1. Pass `mtp: settings.mtpEnabled` from `InferenceSection.svelte` to `context_fit_ceiling` and re-evaluate when `mtpEnabled` changes.
  2. Have `respawn_cpu_fallback` bump `generation` and spawn a fresh health poller; add bounded retry counter + backoff (e.g., max 3 restarts in 5 min) to `respawn_auto_restart`; align `ServerConfig::default().ctx_size` to `MIN_CONTEXT`.
  3. In `delete_model`, delete the sibling MTP drafter and ref-count/delete `mmproj` if no other downloaded model in the directory references it.

### `B7` — Security, Shutdown & Prompt Hygiene

- **Root causes:**
  1. `src-tauri/build.rs:12-19` + `src-tauri/acl/withheld-from-agentless-windows.txt`: generates `agentless-commands` by subtracting ~70 withheld commands from all 640 commands (denylist). Newly added sensitive commands (`fs_write_*`, `fs_delete`, `db_*`, `video_render_start`, etc.) default to granted in `editor-*`, `preview-*`, `print-*`.
  2. `src-tauri/Cargo.toml:23`: `tauri = { version = "2.10.3", features = ["devtools", "tray-icon"] }` enables devtools in release builds.
  3. `src-tauri/src/lib.rs:1137-1161`: `RunEvent::Exit` stops `RemoteServer`, MCP servers, sidecars, browser, and calls `mdns.unadvertise()`, but never stops `OwnerApi`.
  4. `src/lib/code/systemPrompt.ts:33` vs `352-356`: `HOW_TO_WORK` tells the model to write `NOTES.md / PLAN.md` in the repo root, contradicting the `Scratch folder` section immediately above.
- **Fix checklist:**
  1. Flip `agentless-commands` to explicit per-window allowlists (`editor-commands`, `preview-commands`, `print-commands`).
  2. Gate `devtools` behind `#[cfg(debug_assertions)]` / a Cargo feature enabled only for dev builds.
  3. Shut down `OwnerApi` explicitly in `RunEvent::Exit`.
  4. Update `code/systemPrompt.ts:33` to point scratch notes to the scratch directory rather than `NOTES.md / PLAN.md` in the user's repo.

---

## 2. Detailed Findings: Improvements in Current Architecture (`I1`–`I6`)

### `I1` — Unified Model Metadata, GGUF Header Inspection & Capability Tiers

- **Current fragmentation:**
  - `src-tauri/src/models.rs:75-136` (`ModelInfo`): stores download/VRAM/KV/expert/MTP fields; omits max native context, sampling profile, reasoning toggle/effort vocabulary, active/total params, capability tier.
  - `src-tauri/src/models.rs:1013-1020` (`list_models`): returns only `full_registry()`, hiding user-imported GGUFs (`import_model`, L1454).
  - `src-tauri/src/hardware.rs:49`: hardcodes single `OFFLOAD_CANDIDATE = "Qwen3.6-35B-A3B-UD-IQ4_NL"`.
  - `src/lib/skills/client.ts:185-195` (`skillsAutonomous`): `auto` disables autonomous skills for _all_ `kind === 'local'` models.
  - `src/lib/agent/mcpBudget.ts:51-57` (`parseParamsB`): extracts first `(\d+)b` token; returns `null` for `Qwen3.8-Flash` and treats `35B-A3B` as 35B. Drives `LEAN_MAX_PARAMS_B = 9` (`lean/recommend.ts:12`), `AUTO_MIN_PARAMS_B = 12` (`tools/_deferred.ts:32`), and MCP caps (`<=5B: 8`, `<=12B: 16`, `<=40B: 32`, else `48`).
- **Design direction:**
  - Add a declarative `ModelCapabilities` struct exported via `ts-rs`: `tier: 'small-lean' | 'medium' | 'large'`, `sampling_profile`, `reasoning_mode`, `effort_levels`, `max_context`, `kv_bytes_per_token_q8`, `kv_quant_default`, `expert_bytes`, `active_params_b`, `total_params_b`, `supports_offload_tier`.
  - Add a lightweight Rust GGUF header reader (metadata KV section only — no tensor loading) to inspect `general.architecture`, `*.block_count`, `*.attention.head_count_kv`, `*.attention.key_length`, `*.attention.value_length`, `*.context_length`, `*.expert_count`, `*.expert_used_count`, and `blk.*.nextn.*` for MTP detection. Use registry overrides for hybrid linear-attention (Qwen 3.5/3.6/3.8 = 1/4 full-attention layers) and sliding-window attention (Gemma 4 = 8/48 full-attention layers).
  - Surface user-imported GGUFs in `list_models()` using GGUF header metadata.
  - **Catalog note (Ternary Bonsai 27B Q2 for 16 GB & future Qwen 4 for 8 GB):**
    - Verify `LLAMA_CPP_VERSION` (`v0.8.0` currently) supports Bonsai 27B Q2's exact tensor quantization format (e.g., `TQ1_0`/`TQ2_0`/`IQ2_*`) and chat template.
    - Replace `kind !== 'local'` in `skillsAutonomous` with `tier !== 'small-lean'`. Keep Lean Mode (`_leanProfile.ts`: 14–16 tools, 9.8–12k schema chars) explicitly tied to `small-lean` so 8 GB cards remain fast and reliable.

### `I2` — Configurable KV Cache Quantization, `/props` Reconciliation & VRAM Math

- **Current state:**
  - `src-tauri/src/server/mod.rs:126-129`: hardcoded `--cache-type-k q8_0 --cache-type-v q8_0`.
  - `src-tauri/src/models.rs:247-268,735-769`: KV math hardcoded to `q8_0` (`34/32 = 1.0625` B/elem).
  - `src-tauri/src/models.rs:697,712,799-815`: flat `COMPUTE_OVERHEAD_BYTES = 512 MiB` and `MTP_OVERHEAD_BYTES = 512 MiB` (commented `UNCALIBRATED`), and hybrid linear-attention recurrent state is not scaled by `parallel`.
  - `src-tauri/src/server/mod.rs:153-156,1018-1064`: when `ram_offload` is on, `--n-gpu-layers` is omitted so llama.cpp `--fit` runs, which can silently lower `n_ctx`; `/props` is never queried after `Ready`.
  - `src-tauri/src/hardware.rs:202-205`: macOS `recommend()` caps `memory_mb` by instantaneous `available_ram_mb` rather than total Metal working set.
- **Design direction:**
  - Support `KvCacheQuant = 'q4_0' | 'q8_0' | 'f16'` (bytes/elem: `0.5625` / `1.0625` / `2.0`), per-model default + Settings override. Essential for 27B Q2 models on 16 GB cards where weight size is small (~8–10 GB) but 27B-scale KV cache at `q8_0` (~34.8 KB/tok) quickly caps context unless `q4_0` (~18.4 KB/tok) is available.
  - After `poll_health` succeeds, fetch `GET /props` from `llama-server`, read `default_generation_settings.n_ctx` (per-slot effective context), and emit the reconciled `n_ctx` to the frontend so `contextBudget.ts` matches reality.
  - Scale recurrent-state overhead with `parallel` in `fixed_vram_bytes`, and base macOS tier recommendation on `metal_working_set_mb` (with a soft warning if current `available_ram_mb` is low).

### `I3` — Chat Streaming, Output Cap & Compaction Parity with Code Mode

- **Current gaps:**
  - `src/lib/stores/settings.ts:1225`: `DEFAULT_MAX_RESPONSE_TOKENS = 8192`. `src/lib/stores/chat.svelte.ts:1887` does not pass `scaleResponseToContext: true` (only `jobs/runner.svelte.ts:94` does), starving reasoning models in Chat on 64K–256K windows.
  - `src/lib/stores/chat.svelte.ts:1887` does not enable `streamToolRounds: true` (only `code/runCodeTurn.ts:397` and `code/runSubtask.ts:475` do), causing `finalAnswer.ts:71-84` to dump the whole answer at once after generation finishes.
  - `src/lib/agent/compaction.ts:8-9`: fixed `PROTECTED_TURNS = 4` pairs, strips all tool calls before summarizing. Compare `src/lib/code/compaction.ts:31-35,60-159`: `COMPACT_AT = 0.75`, `KEEP_RECENT = 0.25`, `RESULT_CLIP_BYTES = 1200`, `MAX_ACTIONS = 80` deterministic `actionLines`.
- **Design direction:**
  - Enable `streamToolRounds: true` in Chat (reusing Code's streamed-round commit/reset handling when a nudge fires).
  - Enable `scaleResponseToContext: true` (or raise Chat default to `min(32768, ctx / 4)` when thinking is enabled).
  - Port `KEEP_RECENT` scaling and compact `actionLines` into `agent/compaction.ts`.

### `I4` — KV-Cache Preservation & Large-Window Budgeting

- **Inventory of current KV-cache busters:**
  1. `src/lib/stores/chat.svelte.ts:1296-1308`: splices turn `N-1`'s `lastTurnTools` before `asst_{N-1}` on turn `N`, then removes them on turn `N+1`.
  2. `src/lib/stores/chat.svelte.ts:1316-1324` + `src/lib/agent/systemPrompt.ts:365-462`: transient `injectMessageHints` and `memorySection` appended to `user_N` at send time, not persisted, so `user_N` reverts to bare text on turn `N+1`.
  3. `src/lib/agent/loop/forcedFinal.ts:88,167`: replaces `ctx.tools` with `[tool]` or `writeTools`, altering the system tool-schema prefix at token 0 right at peak context.
  4. `src/lib/agent/contextBudget.ts:547-554`: `dropOldestTurns` appends `DROPPED_TURNS_NOTE` into `kept[0]` (the system prompt!).
  5. `src/lib/agent/contextBudget.ts:200` / `loop/responseRoom.ts:71`: `trimOldToolMessages` / `trimAhead` mutates earlier tool messages in place (`IN_LOOP_TRIM_THRESHOLD = 0.70 → 0.55`, `PRESERVE_RECENT_TOOL_MESSAGES = 3`).
  6. `src/lib/api.ts`: sends no `id_slot` on multi-slot local `llama-server` and no `cache_control` breakpoints for OpenRouter/Anthropic.
- **Estimator & scaling gaps:**
  - `src/lib/agent/tokenEstimate.ts:28-32`: `messageTokens` skips `image_url` parts (0 tokens) and `reasoning_details` (0 tokens). Add conservative per-image estimate (e.g., ~1,024–1,600 tokens or resolution-based) and `reasoning_details` length.
  - `DEFAULT_CALIBRATION = 1.5` × `TOKEN_BYTES_RATIO = 3.5` = 2.33 B/tok cold-start conservatism (~30% pessimistic until first response).
  - Scale `PRESERVE_RECENT_TOOL_MESSAGES` and trim thresholds with `contextSize` (e.g., on 128K–256K windows, trigger later — 80%→70% — and preserve 6–10 recent tool results).
  - Keep `ctx.tools` unchanged in `forceFinalToolCall` (rely on `tool_choice`), inject `DROPPED_TURNS_NOTE` as a message after `kept[0]` instead of mutating `kept[0]`, and keep Chat's prior-turn prefix immutable on `contextSize >= 65536`.

### `I5` — Medium-Model Prompts, Nudges, Deferred Tools, Memory & Pipelines

- **Specific locations to tune (gating strictness on `small-lean` tier):**
  - `src/lib/shell/systemPrompt.ts:116`: remove hardcoded `"you are a small model"` for `medium`/`large` tiers; soften default-to-search mandate for standard CLI flags.
  - `src/lib/agent/systemPrompt.ts:308-314` + `src/lib/agent/loop/finalAnswer.ts:151-158` (`diversityNudgePrompt`): relax mandatory 2–4 URL fetching on single-source lookups or stable knowledge for `medium`/`large` tiers (keep strict in `deepResearch` and `small-lean`).
  - `src/lib/agent/tools/_deferred.ts` + `load-tools.ts` + `_skillGate.ts` (`registry.ts:806,1015`): have `load_tools` inline any `haruspex-tools` skill instructions for that family directly inside `<tools_loaded>` so the subsequent tool call isn't intercepted and bounced for a 3rd round-trip. Re-evaluate whether `use_tool` double-nesting is net positive vs. direct native schemas for common tool families on medium models (see `parser.useTool.test.ts:64`, `load-tools.ts:60-61`).
  - `src/lib/agent/jobs/types/guided-planning/pipeline.ts` (2,437 LOC): reduce per-phase fresh-turn fragmentation and `MAX_VERIFY_ROUNDS = 5` tail-grinding on `medium`/`large` models (mirroring `autonomous-coding/pipeline.ts:973-988`'s move to `runPhaseContextTurn`).
  - `src/lib/agent/memory/extraction.ts:174` & `dedupe.ts:134`: force thinking OFF (like `tools/_helpers.ts:238-267` `runSubAgent`) to stop background memory extraction from burning heavy reasoning tokens. Scale `recall.ts:39-43` budget (`MAX_MEMORIES = 6`, 500-token cap) with context size and consider adding an optional `search_memory` tool + wiring `src-tauri/src/rerank.rs` (currently only used by Code's `search_code`) to memory/notebook recall.
  - `src-tauri/src/skills/agents_md.rs:18`: raise or context-scale `MAX_BYTES = 8 * 1024` for `AGENTS.md` on `medium`/`large` tiers.

### `I6` — Hardware Detection Polish

- `src-tauri/src/hardware.rs:602-629` (Linux `nvidia-smi` reads line 0 only), `L632-647` (DRM takes single-card max), `L353-371` (`with_vulkan_devices` picks first non-UMA device): aggregate multi-GPU VRAM for discrete multi-card rigs (minus split margin).
- `src-tauri/src/hardware.rs:452-456`: `is_fast_apu` hardcodes only `8060s | 8050s | 8040s`; replace with a broader bandwidth/VRAM heuristic or extensible list.

---

## 3. Detailed Findings: Architectural Changes (`A1`–`A5`, Target `0.3.x`)

### `A1` — Headless Rust Core (`haruspex-core`) & Path to Server Mode

- **Current "WebView-as-Server" coupling:**
  - `src-tauri/src/remote/mod.rs:4-8`, `relay.rs:3-7` + `src/lib/remote/driver.ts` (~3.7k Rust + 2.1k TS): relays Guest HTTP chat over `remote://prompt` into the main WebView and pumps full text back over `remote_turn_delta` to SSE for a vanilla JS client (`src-tauri/src/remote/client/`).
  - `src-tauri/src/owner/` (4.2k LOC) + `src-tauri/src/engine/mod.rs` (0.5k) + `src/lib/engine/` (8.9k) + `src/web/` (6.1k): routes `/api/v1/op` through `EngineHub` (`engine://op`, 10s oneshot timeout, fanout JSON merge across `main` + `code-*` WebViews) to a second Svelte SPA.
  - `src-tauri/src/peers/` (1.8k) + `src/lib/peers/` (2.9k): 6-hop path (Desktop A WebView → Rust `peers/client.rs` → HTTPS → Desktop B Rust `owner/server.rs` → `EngineHub` → Desktop B WebView → back).
  - `src-tauri/src/background.rs:18-20`, `src-tauri/src/lib.rs:371-380`, `src-tauri/tauri.conf.json:21`: hides `main` window on close and disables Chromium background throttling so hidden JS timers/loops stay alive.
  - `src-tauri/src/inference_queue.rs` (1,504 LOC): cross-window leases, 60s heartbeats, 5-min sweeper, and `WindowEvent::Destroyed` cleanup exist specifically because detached WebViews have separate JS heaps.
- **Incremental extraction roadmap:**
  1. **Settings + Model Catalog in Rust/SQLite** (shared between desktop and future headless server; removes `webview-store.json` + 5 ad-hoc JSON files).
  2. **Inference HTTP Client + Streaming + SSE** in Rust (`reqwest` directly to `llama-server` / OpenRouter / remote servers — eliminates browser CORS + `llama-server` CORS pinning + WebView cert-pinning limits).
  3. **Core Agent Loop + Tool Dispatcher + Job Scheduler** in a `haruspex-core` crate (no `tauri` dependency). Browser-only tools (e.g. Pyodide, or replace Pyodide with sandboxed `uv`/Python sidecar in server mode) plug in as optional tool providers.
  4. **Unified HTTP/WebSocket API + Single Web Client**: consolidate `remote/server.rs` + `owner/server.rs` and `remote/client/` + `src/web/`. Tauri desktop UI and headless `haruspex-server` become thin frontends over the exact same `haruspex-core`.

### `A2` — Rust Backend Module Cycles (28-Module SCC + 3-Module SCC)

- **SCC #1 (28 top-level Rust modules in one cycle):**
  `audio_cache`, `code_tools`, `comfy`, `command_scope`, `db`, `fs_tools`, `hardware`, `image_cache`, `image_engine`, `image_models`, `integrations`, `media_env`, `models`, `notebook_files`, `notebook_links`, `orphans`, `process_util`, `runtimes`, `server`, `shell`, `sidecar_process`, `sidecar_util`, `skills`, `speech_server`, `tasks`, `video`, `voices`, `whisper`.
- **Key `db` leaks to invert first (12 outgoing non-test edges):**
  - `db ↔ code_tools` (`db/code_session_prs.rs:6` | `code_tools/checkpoints.rs:20`)
  - `db ↔ fs_tools` (`db/code_sessions.rs:282` | `fs_tools/bytes.rs:64`)
  - `db ↔ notebook_files` (`db/notebook_commands.rs:363` | `notebook_files/backup.rs:13`)
  - `db ↔ notebook_links` (`db/notebooks.rs:855` | `notebook_links.rs:10`)
  - `db ↔ tasks` (`db/commands.rs:140` | `tasks/mod.rs:19`)
- **Other direct cycles to break:**
  - `hardware ↔ models ↔ server` (`hardware.rs:78` | `models.rs:1607`; `models.rs:778` | `server/mod.rs:389`)
  - **SCC #2:** `owner ↔ peers ↔ remote` (`owner/commands.rs:119` | `peers/commands.rs:39`; `owner/clients.rs:18` | `remote/auth.rs:91`)
- **Frontend value-import cycles (4 non-test SCCs):**
  - `agent/tools/{_musicJob,_videoJob}` ↔ `tasks/{noticeText,notices,store.svelte}`
  - `components/home/cards/{GitHub,Meetings,Weather}Card.svelte` ↔ `home/{cardTypes,fetchedCards.svelte}`
  - `github/{issues,requests}` ↔ `home/github`
  - `toolchest/detect` ↔ `toolchest/kind`
- **Guardrail:** Add a CI module-graph cycle check for `src-tauri/src/` (analogous to the existing `chat ↔ sandbox` grep guard) once `db` and `hardware ↔ models` are disentangled.

### `A3` — Frontend God-Files & Persistence Consolidation

- **6 current persistence stores:**
  1. `localStorage` ↔ `webview-store.json` (`src/lib/persist.ts`, `src-tauri/src/webview_store.rs`) — rewrites the entire 142-field `haruspex-settings` blob on every toggle.
  2. 5 standalone Rust JSON files: `background.json`, `owner-clients.json`, `owner-tls.json`, `instance-id`, `created_files.json`.
  3. SQLite (38 tables behind one `Arc<Mutex<Connection>>` in `db/mod.rs:468-469`).
  4. OS Keychain + `ring` AEAD fallback (`secrets.rs`).
  5. Disk blob caches (`image_cache/`, `audio_cache/`, `notebook_files/`, `scratch/`).
  6. OS autostart registry/plist/XDG entry.
- **Cleanup plan:**
  - Split `settings.ts` (2,719 LOC) into per-domain slices (`inference`, `ui`, `integrations`, `media`, `cameras`, `remote`, `code`, `shell`) backed by versioned SQLite/Rust settings with a monotonic `schemaVersion: number` replacing permanent `*Defaulted`/`*Migrated` sentinel booleans.
  - Decompose `tools/registry.ts` (1,185 LOC) into separate registration, mode-policy, schema-shaping, and execution/guard modules so adding a tool doesn't require editing 4–5 tables (`registry.ts`, `_families.ts`, `_codeTabProfile.ts`, `_leanProfile.ts`, `subtaskExcludes`).
  - Ratchet ESLint `max-lines` / `max-lines-per-function` on touched/new files so `chat.svelte.ts` / `code.svelte.ts` / `shell.svelte.ts` shrink instead of growing.

### `A4` — End-to-End Typed IPC

- **Current state:** `scripts/check-ipc.mjs` validates literal command names against `generate_handler![]` (640 commands), and `scripts/export-ipc-types.sh` exports 368 `ts-rs` structs to `src/lib/ipc/gen/`. However, all 787 `invoke<T>('cmd', { ... })` calls cast args and return values manually (0 calls use `IPC.*`).
- **Direction:** Adopt `tauri-specta` (or generate typed command wrappers directly from Rust signatures) incrementally per domain, starting with refactored `settings`, `models`, and `engine` commands.

### `A5` — On-Demand Heavy Runtimes & Packaging Slimdown

- **Current mandatory bundled payload:** 10 `externalBin` sidecars + custom-built GPL FFmpeg + MLT + cut-down Qt 6 (`scripts/build-media.sh`, 802 LOC, custom rpath patching) + vendored Pyodide + wheels (`static/pyodide/`) + PDFium + Node + npm + `uv` + statically linked ONNX Runtime (`+30.3 MB` in `Cargo.toml:127`) + `espeak-ng-data`. Plus macOS currently ships ad-hoc signed (`"signingIdentity": "-"`, `"hardenedRuntime": false` in `tauri.conf.json:73-74`) and `AccessMode::Lan` (`owner/trust.rs:44-45`) trusts any non-browser LAN client without a token.
- **Direction:** Move optional heavy toolchains (`melt` + Qt 6, `sd-server`, `node`/`uv`, optionally dynamic `libonnxruntime`) to verified SHA-256 on-demand downloads managed like LLM/embedding weights. Keep the base installer lean for chat + coding + voice.
