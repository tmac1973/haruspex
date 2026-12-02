# Haruspex 0.3.x Rust Core & Architecture Modernization — Project Overview

## Problem

Haruspex began as a desktop chat app with its agent loop, settings, and job pipelines in TypeScript inside the Tauri WebView. As Owner web access, Guest chat, peer-to-peer sync, MCP servers, and scheduled jobs were added, keeping the engine inside the WebView forced a "WebView-as-Server" design: a hidden, immortal browser window with Chromium background throttling disabled (`tauri.conf.json`), ~9,400 lines of JSON-RPC bridging (`EngineHub` and `remote::relay`), 6-hop peer routing across two WebViews and two Rust processes, WebView CORS/TLS workarounds (`proxy/`, `--cors-origins`), and three separate frontends (`src/routes/`, `src/web/`, and vanilla JS `src-tauri/src/remote/client/`).

At the same time, rapid feature growth left structural debt across both layers: 28 top-level Rust modules have collapsed into a circular dependency cluster (with `db` importing 12 domain modules), frontend state is split across 6 persistence stores (`localStorage`/`webview-store.json`, 5 ad-hoc Rust JSON files, SQLite, OS keyring, blob caches, and OS autostart) with no monotonic settings schema version, four frontend God-files (`settings.ts`, `chat.svelte.ts`, `code.svelte.ts`, `registry.ts`) exceed 1,100–2,700 lines, and 640 Tauri IPC commands rely on unchecked manual TypeScript `invoke<T>()` casts. Together, these bottlenecks slow iteration, invite silent runtime drift, and block a future headless Server Mode.

## Goals

- **A2 — Acyclic Rust backend & pure `db` leaf:** Break the 28-module Rust dependency cycle (`db` → domain modules, `hardware ↔ models ↔ server`, `owner ↔ peers ↔ remote`), restore `db` as a pure leaf layer, and add a CI dependency-graph guard so cycles cannot return.
- **A3 — Unified versioned persistence & modular frontend:** Consolidate settings and legacy Rust JSON stores into a single schema-versioned SQLite settings store with automatic, backed-up one-way migration from `0.2.x`; split the four frontend God-files (`settings.ts`, `chat.svelte.ts`, `code.svelte.ts`, `registry.ts`) into focused modules under ESLint's line/complexity budgets.
- **A4 — End-to-end typed IPC/RPC:** Replace unchecked manual `invoke<T>()` argument/return casts with compile-time typed RPC bindings across the frontend↔backend boundary.
- **A1 — Headless-ready `haruspex-core` Rust crate & desktop cutover:**
  - Extract a GUI-independent `haruspex-core` Rust crate owning Settings, Model Catalog, LLM HTTP/SSE inference client (eliminating WebView CORS for inference), the core agent loop (`runAgentLoop` / `runEphemeralTurn`), native Rust tools, background job scheduler, and all 13 job pipelines (the 8 unattended/digest/research pipelines first, followed by the 5 multi-stage creative/coding pipelines).
  - Define clean pluggable Rust traits for JS/WebView-hosted tools (`run_python` Pyodide, `.pptx`/`.docx`/`.odt` builders) and interactive user prompts (`ask_user_question`, approvals, review editors, file-conflict modals) so Desktop delegates them to the active WebView while headless deployments can swap or disable them without changing the loop.
  - Keep Desktop (`src/routes/`) talking to `haruspex-core` via typed Tauri IPC, unify Owner and Guest web access onto `src/web/` talking directly to the Rust core HTTP/SSE API, and delete `src-tauri/src/remote/client/`, `EngineHub`, `remote::relay`, and the hidden immortal WebView requirement.

## Non-goals

- **No standalone `haruspex-server` binary yet:** Shipping a headless CLI/daemon package ("Server Mode") is explicitly the follow-up milestone once `haruspex-core` is proven on Desktop.
- **No on-demand heavy runtime downloads (`A5`):** Moving MLT/Qt6, `sd-server`, `node`/`uv`, or Pyodide to first-use downloads will be planned separately.
- **No Rust rewrite of Pyodide or JS document builders:** `run_python` (Pyodide) and `.pptx`/`.docx`/`.odt` builders remain behind the pluggable tool-executor trait rather than being rewritten in Rust.
- **No replacement of the Desktop UI:** `src/routes/` remains the Desktop frontend; only Owner and Guest web UIs are unified onto `src/web/`.
- **No dropping small-model / Lean Mode support:** `small-lean` tier (8 GB cards, Qwen 3.5 9B / upcoming Qwen 4) remains first-class alongside medium local models and OpenRouter.
- **No manual version bumping:** `release-please` continues to manage versions, cutting `0.3.0` when the core cutover and unified web UI land.

## Users & primary flow

- **Desktop user (`src/routes/`):** Launches Haruspex Desktop. Existing `0.2.x` settings (`webview-store.json` and legacy JSON files) migrate automatically into versioned SQLite on first launch with a timestamped backup. Chat, Code, Shell, Notebooks, and Jobs drive `haruspex-core` through typed Tauri IPC; when a turn invokes a JS-hosted tool (Pyodide, `.pptx`/`.docx`/`.odt`) or an interactive prompt, `haruspex-core` dispatches it through its pluggable trait to the active WebView. Closing the Desktop window leaves Rust-hosted scheduled jobs, Owner/Guest HTTP serving, and peer sync running cleanly with no hidden WebView alive.
- **Owner & Guest web/mobile users (`src/web/`):** Connect over HTTPS to the Rust Axum server using a unified Svelte web client (scoped by Owner vs Guest permissions). Turns, streaming tokens, tool steps, and interactive prompts run directly against `haruspex-core` over HTTP/SSE without touching any desktop WebView.
- **Peer instances & background schedules:** Peer requests and scheduled triggers execute directly in `haruspex-core` (2-hop Rust↔Rust for peers instead of 6-hop WebView relays), using the process-wide `InferenceQueue` and direct Rust HTTP inference calls.

## Constraints

- **Stack & platforms:** Tauri 2 + SvelteKit 5 (runes mode) + `llama.cpp` sidecar; must build and pass CI on Linux (`ubuntu:25.10`), macOS, and Windows (including `#[cfg(windows)]` branches via `windows-ci`).
- **Ship phase-by-phase on `main`:** Every phase must leave the desktop app shippable and passing the full `make check` gate (`npm run lint`, `format:check`, `svelte-check`, `vitest`, `cargo fmt --check`, `cargo clippy -- -D warnings`, `cargo test`, `check-ipc`, `check-constants`, `build-guide`). Early prep phases can ship cleanly on `0.2.x` before `0.3.0`.
- **Seamless `0.2.x` → `0.3.x` upgrade:** Zero user reconfiguration; automatic one-way migration of `webview-store.json` and legacy Rust JSON files into SQLite with timestamped backups; existing SQLite conversations, memories, jobs, downloaded models, and OS keyring secrets preserved intact.
- **Architecture & security invariants:** `haruspex-core` must compile with zero `tauri` crate dependency; per-window Tauri ACL allowlists (`src-tauri/acl/{editor,preview,print}-commands.txt`) and secret-redaction guarantees remain enforced; no `stores/chat.svelte` imports from `sandbox/` or `agent/tools/`.
- **Behavioral parity:** Preserve hard-won local-model recovery heuristics (sampling profiles, thinking/effort handling, `<tool_call>` parsing, context-budget calibration, KV-cache prefix stability, Lean Mode guardrails, and user-guide accuracy).

## Success criteria

- `cargo check -p haruspex-core` compiles cleanly with zero `tauri` / WebView dependency.
- Rust module dependency graph is acyclic (`db` has zero imports from domain modules) and enforced by a CI check.
- All persistent app settings live in schema-versioned SQLite (`schema_version >= 1`); `webview-store.json` and the 5 legacy ad-hoc JSON files are automatically migrated with backups and no longer written by `0.3.x`.
- `settings.ts`, `chat.svelte.ts`, and `code.svelte.ts` are split into modules complying with ESLint's line/complexity thresholds (`registry.ts` is modularized during prep and then superseded by Rust's `ToolRegistry` at final cutover), and typed RPC bindings eliminate unchecked `invoke<T>()` casts across the desktop boundary.
- Desktop Chat, Code, Shell, Notebooks, Peers, and all 13 background job types run on `haruspex-core` with full Vitest/Cargo/E2E parity.
- Owner and Guest web access both run on the unified `src/web/` client directly over the Rust core HTTP/SSE API; `src-tauri/src/remote/client/`, `EngineHub`, `remote::relay`, and Chromium background-throttling workarounds for a hidden WebView are deleted.
- Existing `0.2.x` fixtures migrate cleanly in automated upgrade tests with zero lost settings, conversations, memories, jobs, or API keys.

## Decisions

- **0.3.x architectural scope** → Core foundation + Rust migration (`A1–A4`): break Rust cycles, unify settings/persistence, add typed RPC, and move the agent loop/jobs into a Rust core; defer on-demand runtime downloads (`A5`) to its own plan.
- **Definition of "done" for 0.3.x** → Headless-ready Rust core + desktop cutover: Desktop Tauri app and unified web UI run directly against `haruspex-core` with zero hidden-WebView bridging; standalone `haruspex-server` binary is the next milestone once proven on desktop.
- **Frontend strategy** → Keep Desktop (`src/routes/`) and unify Owner + Guest onto `src/web/` talking directly to the Rust core API; delete the vanilla JS `remote/client/` app and all `EngineHub`/`remote::relay` WebView bridges.
- **JS/WebView-hosted tools & interactive prompts** → Pluggable tool-executor and interaction traits in `haruspex-core`: core tools run natively in Rust, while JS-only tools (Pyodide `run_python`, `.pptx`/`.docx`/`.odt` builders) and interactive UI prompts delegate through clean Rust traits to the active WebView on Desktop (swappable/optional for headless Server Mode).
- **0.2.x → 0.3.x upgrade compatibility** → Seamless automatic one-way migration with timestamped backups of `webview-store.json` and legacy JSON files into versioned SQLite; preserve all conversations, memories, jobs, models, and OS keyring secrets untouched.
- **Integration & release cadence** → Ship phase-by-phase on `main`: every phase keeps the desktop app working and passing CI (prep phases ship on `0.2.x`, cutting `0.3.0` once the Rust core cutover and unified web UI land).
- **Background job pipeline migration scope** → Migrate the job scheduler and all 13 job pipelines to `haruspex-core`: start with the 8 unattended/digest/research pipelines, then port the 5 heavy multi-stage pipelines (`autonomous-coding`, `guided-planning`, `asset-generation`, `model-generation`, `video-sequence`) so zero background jobs depend on a hidden WebView.
