/**
 * Which runner a job runs in: `haruspex-core`'s (Rust, no window needed) or
 * this window's (the TypeScript runner in `runner.svelte.ts`).
 */
import { isCoreCutoverActive } from '#lib/ipc/coreCutover.ts';
import { isTauriRuntime } from '#lib/ipc/transport.ts';

/**
 * The job types `haruspex-core` runs: the ones whose Rust pipeline does what
 * the TypeScript one does. Every other type runs in the desktop window.
 *
 * The same list as `RUST_OWNED_JOB_TYPES` in
 * `src-tauri/crates/haruspex-core/src/jobs/pipelines/mod.rs`;
 * `scripts/check-constants.mjs` fails when the two differ.
 */
export const RUST_OWNED_JOB_TYPES: ReadonlySet<string> = new Set([
	'research',
	'email_digest',
	'news_digest',
	'email_research',
	'audit',
	'notebook_refresh',
	'camera_digest',
	'autonomous_coding',
	'github_requests',
	'guided_planning',
	'asset_generation',
	'model_generation',
	'video_sequence'
]);

export function isRustOwnedJobType(jobType: string): boolean {
	return RUST_OWNED_JOB_TYPES.has(jobType);
}

/**
 * Where a job of this type runs:
 * - `core`: in `haruspex-core`, started with `jobs_run_now`.
 * - `window`: in this desktop window's own runner.
 * - `none`: nowhere from here. The type runs in the desktop window, and this
 *   is a browser (Settings → Remote control).
 */
export type JobRunnerKind = 'core' | 'window' | 'none';

export function jobRunnerFor(jobType: string): JobRunnerKind {
	// Unit tests and the e2e build run every type in the window's runner.
	if (!isCoreCutoverActive()) return 'window';
	if (isRustOwnedJobType(jobType)) return 'core';
	return isTauriRuntime() ? 'window' : 'none';
}

/** Whether `haruspex-core` runs, and schedules, jobs of this type. */
export function shouldUseRustJobRunner(jobType: string): boolean {
	return jobRunnerFor(jobType) === 'core';
}

/** The run statuses after which nothing more happens. */
const SETTLED: ReadonlySet<string> = new Set(['succeeded', 'failed', 'cancelled', 'interrupted']);

/** Whether a stored run's status, or a progress event's, says the run is over. */
export function isSettledStatus(status: string): boolean {
	return SETTLED.has(status);
}

/** What a browser shows for a job that only the desktop window can run. */
export const RUNS_IN_APP_ONLY = 'This job type runs in the Haruspex app, not in a browser.';
