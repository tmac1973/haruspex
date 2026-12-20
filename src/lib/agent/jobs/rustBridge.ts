/**
 * What the window knows about `haruspex-core`'s job runner, which runs every
 * job type.
 */

/**
 * The job types `haruspex-core` runs: all of them.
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
	'video_sequence',
	'backup'
]);

/** The run statuses after which nothing more happens. */
const SETTLED: ReadonlySet<string> = new Set(['succeeded', 'failed', 'cancelled', 'interrupted']);

/** Whether a stored run's status, or a progress event's, says the run is over. */
export function isSettledStatus(status: string): boolean {
	return SETTLED.has(status);
}
