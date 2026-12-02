# Phase 10 — Port Remaining 5 Heavy Multi-Stage Job Pipelines to `haruspex-core`

**Depends on:** Phases 07, 09 · **Enables:** Phases 11–12

## Goal

Port the remaining 5 multi-stage job pipelines (`autonomous-coding`, `guided-planning`, `asset-generation`, `model-generation`, `video-sequence`) into `haruspex-core::jobs::pipelines` (building on `haruspex_core::services::media` from Phase 06, `haruspex_core::code` and `render_3d_preview` from Phase 09, and `haruspex_core::jobs` from Phase 07), and switch all 13 job types exclusively onto the Rust scheduler and runner. Keep the legacy TypeScript agent loop files untouched until Phase 12 so Phase 11's Owner/Guest/Peer cutover stays cleanly reversible.

## Files touched

- `src-tauri/crates/haruspex-core/src/jobs/pipelines/{autonomous_coding.rs,guided_planning.rs,asset_generation.rs,model_generation.rs,video_sequence.rs}` (new) — Rust ports of the 5 heavy multi-stage pipelines built on `haruspex_core::{agent,code,tools,services::media,services::blobs}`.
- `src-tauri/crates/haruspex-core/src/jobs/{scheduler.rs,runner.rs}` — enable all 13 job types in the Rust scheduler and runner (removing the Phase 07 8-job filter); `runner::run_now` takes an explicit `Arc<dyn InteractionDelegate>`, while `scheduler.rs` always passes `Arc::new(HeadlessInteractionDelegate)` for scheduled runs.
- `src-tauri/src/jobs_commands.rs` — update `jobs_run_now` to read `HaruspexCore`'s Desktop-default `InteractionDelegate` slot (falling back to `HeadlessInteractionDelegate` when unset) and pass it into `haruspex_core::jobs::runner::run_now`.
- `src/lib/agent/jobs/runner.svelte.ts` — reduce to a thin reactive Jobs UI store (≤ 350 lines) subscribing to `CoreEvent::JobProgress` and invoking typed `rpc.jobs_*` commands for all 13 job types.
- `eslint.config.js` — add `src/lib/agent/jobs/runner.svelte.ts` to the error-level `max-lines` / `complexity` override.
- `src/lib/ipc/commands.ts`, `src/lib/ipc/gen/*.ts`, `src/lib/ipc/rpc.ts` — regenerated via `scripts/export-ipc-types.sh`.

## Steps

1. Port `autonomous_coding.rs` using `haruspex_core::code` (`CodeWriteGuard`, worktrees, checkpoints, phase-context turns, build-gate verification) and the run's explicit `Arc<dyn InteractionDelegate>` (`HeadlessInteractionDelegate` on scheduled runs, Desktop `WebViewInteractionDelegate` on interactive runs).
2. Port `guided_planning.rs` using `run_ephemeral_turn`, tier-appropriate verification bounds (`MAX_VERIFY_ROUNDS = 2` on `medium` tier, `5` on `small-lean` tier), and the run's `InteractionDelegate` for the one-question-at-a-time interview and stage review checkpoints.
3. Port `asset_generation.rs`, `model_generation.rs`, and `video_sequence.rs` using `haruspex_core::services::{media,blobs}` (moved in Phase 06) and `ExternalToolDelegate` (`render_3d_preview`, wired in Phase 09) for Three.js 3D checks.
4. Remove the 8-job filter in `haruspex-core::jobs::{scheduler,runner}` so all 13 job types schedule and execute exclusively in Rust, and update `src-tauri/src/jobs_commands.rs` (`jobs_run_now`) to pass `HaruspexCore`'s Desktop-default `InteractionDelegate` (or `HeadlessInteractionDelegate` if unset) into `runner::run_now`, while `scheduler.rs` always passes `HeadlessInteractionDelegate`.
5. Refactor `src/lib/agent/jobs/runner.svelte.ts` into a thin reactive Jobs UI store (≤ 350 lines) backed purely by `rpc.jobs_*` and `CoreEvent::JobProgress`, and add it to the strict ESLint override. Leave legacy TS agent-loop files intact for Phase 11's rollback safety until deletion in Phase 12.

## Build gate

- `cargo check --manifest-path src-tauri/Cargo.toml -p haruspex-core`
- `cargo clippy --manifest-path src-tauri/Cargo.toml --workspace --all-targets -- -D warnings`
- `cargo test --manifest-path src-tauri/Cargo.toml --workspace`
- `scripts/export-ipc-types.sh` (zero drift)
- `make check`

## Test plan

- Port pipeline test scenarios into `haruspex-core` Rust tests for all 5 heavy pipelines (`autonomous_coding`, `guided_planning`, `asset_generation`, `model_generation`, `video_sequence`), covering stage progression, retry bounds, cancellation, `ExternalToolDelegate` 3D check calls, and concurrent `HeadlessInteractionDelegate` vs `WebViewInteractionDelegate` isolation.
- Manual desktop smoke test: run a `guided-planning` job through Q&A + plan write, trigger an `autonomous-coding` phase on a scratch repo, and verify Jobs list/cancel/resume.

## Commit

`feat(jobs): port remaining 5 heavy multi-stage pipelines to haruspex-core`

## Rollback

Revert `src/lib/agent/jobs/runner.svelte.ts` and restore the 8-job filter in `haruspex-core::jobs::scheduler` to fall back to the still-present TS pipelines for these 5 types; SQLite `jobs`/`runs` tables are unchanged.
