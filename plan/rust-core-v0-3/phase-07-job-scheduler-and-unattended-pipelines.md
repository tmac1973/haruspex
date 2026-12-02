# Phase 07 — Rust Background Job Scheduler & Unattended Job Pipelines (8 Pipelines)

**Depends on:** Phase 06 · **Enables:** Phases 10–12

## Goal

Move GitHub PR/request fetching into `haruspex-core`, build the background job scheduler and run lifecycle inside `haruspex-core::jobs` (using `Arc<HaruspexCore>`), port the first 8 unattended/scheduled job pipelines (`research`, `email-digest`, `email-research`, `news-digest`, `camera-digest`, `github-requests`, `notebook-refresh`, `audit`) to Rust (each explicitly injecting `HeadlessInteractionDelegate`), and cut Desktop's Jobs UI over to run and monitor those 8 job types directly from Rust. This validates `haruspex-core::agent` in real production runs while keeping the 5 heavy multi-stage pipelines on the TS runner until Phase 10.

## Files touched

- `src-tauri/crates/haruspex-core/src/services/github_pr/` (moved from `src-tauri/src/code_tools/github_pr/`) — pure Rust GitHub CLI/API request and PR fetching used by `github_requests`; thin Tauri wrappers remain in `src-tauri/src/code_tools/`.
- `src-tauri/crates/haruspex-core/src/keep_awake.rs` (new) — `KeepAwakeGuard` trait injected into `HaruspexCore`, implemented in `src-tauri/src/power.rs`.
- `src-tauri/crates/haruspex-core/src/jobs/{mod.rs,scheduler.rs,runner.rs,output.rs}` (new) — cron/interval scheduler, per-job run queue respecting `InferenceQueue` slots, working-dir / same-job exclusivity, `1×` benchmark / Lean Mode serialization, notebook & home-card output writers, and `CoreEvent::JobProgress` emissions.
- `src-tauri/crates/haruspex-core/src/jobs/pipelines/{mod.rs,research.rs,email_digest.rs,email_research.rs,news_digest.rs,camera_digest.rs,github_requests.rs,notebook_refresh.rs,audit.rs}` (new) — Rust ports of the 8 unattended pipelines using `run_ephemeral_turn`, native Rust tools (including `code_grep`/`code_glob` and `notebook_files`/`notebook_links` moved in Phase 06), and an explicit per-run `HeadlessInteractionDelegate`.
- `src-tauri/src/jobs_commands.rs` (new) — typed Tauri commands (`jobs_run_now`, `jobs_cancel_run`, `jobs_list_active`, `jobs_scheduler_sync`) registered in `generate_handler!` and `src-tauri/src/rpc_manifest.rs`.
- `src-tauri/src/lib.rs`, `src-tauri/src/power.rs` — inject `OsKeepAwakeGuard` into `HaruspexCore` and start `haruspex_core::jobs::Scheduler` during app setup.
- `src/lib/agent/jobs/runner.svelte.ts` — route the 8 migrated job types to `rpc.jobs_run_now` / `rpc.jobs_cancel_run` / `rpc.jobs_scheduler_sync` and subscribe to `CoreEvent::JobProgress`, while temporarily retaining TS dispatch for the 5 heavy pipelines (`autonomous-coding`, `guided-planning`, `asset-generation`, `model-generation`, `video-sequence`).
- `src/lib/ipc/commands.ts`, `src/lib/ipc/gen/*.ts`, `src/lib/ipc/rpc.ts` — regenerated via `scripts/export-ipc-types.sh`.

## Steps

1. Move `src-tauri/src/code_tools/github_pr/` into `haruspex-core::services::github_pr` (leaving thin Tauri command wrappers in `src-tauri/src/code_tools/`).
2. Define `KeepAwakeGuard` in `haruspex-core::keep_awake`, implement it in `src-tauri/src/power.rs`, and wire it into `HaruspexCore`.
3. Implement `haruspex-core::jobs::{runner,scheduler,output}` owning run creation/completion in `haruspex_core::db::runs`, per-job model/backend overrides (`resolveBackendDescriptor`), `InferenceQueue` acquisition, `KeepAwakeGuard` acquisition, and `CoreEvent::JobProgress` emissions.
4. Port the 8 unattended pipelines to `haruspex-core::jobs::pipelines/` (passing `Arc::new(HeadlessInteractionDelegate)` per run so unattended jobs never touch the Desktop window's delegate):
   - `research` (web search + fetch + notebook/report output)
   - `email_digest` & `email_research` (IMAP read + summary/research + email request triage)
   - `news_digest` (topic searches + home-card digest output)
   - `camera_digest` (camera events + image review + digest)
   - `github_requests` (GitHub CLI / API triage via `haruspex_core::services::github_pr` + home card)
   - `notebook_refresh` (notebook source refresh via `haruspex_core::services::{notebook_files,notebook_links}` + revision save)
   - `audit` (multi-pass read-only repo audit using `code_grep`/`code_glob` + finding verification + report).
5. Wire `haruspex_core::jobs::Scheduler` into `src-tauri/src/lib.rs` setup (scheduling only the 8 Rust-owned job types initially so the TS scheduler never double-fires a job).
6. Expose typed `jobs_run_now`, `jobs_cancel_run`, `jobs_list_active`, and `jobs_scheduler_sync` (called whenever a job schedule is edited or toggled) in `src-tauri/src/jobs_commands.rs` and `src-tauri/src/rpc_manifest.rs`; run `scripts/export-ipc-types.sh`.
7. Update `src/lib/agent/jobs/runner.svelte.ts` so Run, Cancel, schedule edits, and live progress for the 8 migrated types use `rpc.jobs_*` + `CoreEvent::JobProgress`, and disable TS timer scheduling for those 8 types.

## Build gate

- `cargo check --manifest-path src-tauri/Cargo.toml -p haruspex-core`
- `cargo test --manifest-path src-tauri/Cargo.toml --workspace jobs`
- `scripts/export-ipc-types.sh` (zero drift)
- `make check`

## Test plan

- Add Rust integration tests for each of the 8 pipelines against a mock `axum` LLM server + in-memory SQLite verifying run persistence, `CoreEvent::JobProgress` transitions, `CancellationToken` cancellation mid-run, `1×` / Lean Mode serialization, `jobs_scheduler_sync` schedule updates, and per-job backend override isolation.
- Verify existing frontend job UI tests (`runner.audit.test.ts`, `runner.guards.test.ts`, `news-digest/pipeline.test.ts`, `notebookOutput.test.ts`) pass with the Rust-backed bridge.
- Manual smoke test in Desktop dev build: trigger `research`, `news-digest`, and `audit` jobs, confirm live progress cards, cancel mid-run, and verify scheduled triggers fire cleanly.

## Commit

`feat(jobs): move scheduler and 8 unattended job pipelines to haruspex-core`

## Rollback

Toggle the 8 job types in `src/lib/agent/jobs/runner.svelte.ts` back to the TS runner and disable the Rust scheduler tick in `src-tauri/src/lib.rs`; SQLite `runs` schema is unchanged so rollback is clean and zero-data-loss.
