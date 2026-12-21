/**
 * Back up now: runs a Back up job straight away and says how it ended, in a
 * toast, wherever the window is by then. It lives here, not in Settings →
 * General → Backups, so closing Settings during the run doesn't lose the
 * message.
 */
import { enqueue } from '#lib/agent/jobs/runner.svelte.ts';
import { describeRunEnd } from '#lib/backup/jobs.ts';
import { getJobRun } from '#lib/stores/jobRuns.svelte.ts';
import type { JobSummary } from '#lib/stores/jobs.svelte.ts';
import { showToast } from '#lib/stores/toasts.svelte.ts';

/** How often a Back up now run is checked until it ends. */
export const RUN_POLL_MS = 1500;

/** The Back up now run started for each job, until it ends. */
const started = $state<Record<number, number>>({});
const timers: Record<number, ReturnType<typeof setInterval>> = {};
const listeners: Array<(jobId: number) => void> = [];

/** Whether a Back up now run started for `jobId` hasn't ended yet. */
export function backingUp(jobId: number): boolean {
	return jobId in started;
}

/** Call `listener` with the job's id each time a Back up now run ends. Returns its removal. */
export function onBackUpEnd(listener: (jobId: number) => void): () => void {
	listeners.push(listener);
	return () => {
		const at = listeners.indexOf(listener);
		if (at >= 0) listeners.splice(at, 1);
	};
}

/** Run `job` now, and say how it ended once it does. */
export async function backUpNow(job: JobSummary): Promise<void> {
	if (backingUp(job.id)) return;
	const runId = await enqueue(job.id);
	if (runId === null) {
		showToast(`${job.name}: the backup didn't start.`, { kind: 'error' });
		return;
	}
	started[job.id] = runId;
	timers[job.id] = setInterval(() => void check(job, runId), RUN_POLL_MS);
}

async function check(job: JobSummary, runId: number): Promise<void> {
	const run = await getJobRun(runId);
	const said = run && describeRunEnd(run, job.name);
	// A slower check of the same run may land after the one that said it.
	if (!said || started[job.id] !== runId) return;
	clearInterval(timers[job.id]);
	delete timers[job.id];
	delete started[job.id];
	showToast(said.text, { kind: said.ok ? 'success' : 'error' });
	for (const listener of listeners) listener(job.id);
}
