/**
 * GitHub requests' poll: every [`POLL_MS`] the main window looks at each
 * GitHub requests job and runs it when there may be something to do. The
 * job's schedule stays the backup check.
 *
 * A tick runs the job only when it has an unfinished request (bar a fix
 * whose coding run is still going), a repo it has never polled, or a repo with an issue updated since its last clean poll
 * (one `list_issues` call each), so a quiet hour doesn't fill the run
 * history. A tick is skipped while GitHub isn't running, or while the job
 * is already running or queued.
 *
 * The main window calls `syncGitHubRequestsWatch` on every jobs change.
 */
import { getJob, type JobSummary } from '#lib/stores/jobs.svelte.ts';
import { enqueue, getActiveRunForJob, getPendingQueue } from '#lib/agent/jobs/runner.svelte.ts';
import { jobRunnerFor } from '#lib/agent/jobs/rustBridge.ts';
import { getGitHubRequestCursor, openGitHubRequests } from '#lib/stores/githubRequests.ts';
import { changedIssues } from '#lib/github/requests.ts';
import { serverNotice } from '#lib/home/github.ts';
import {
	listedRepos,
	parseGitHubRequestsConfig
} from '#lib/agent/jobs/types/github-requests/config.ts';
import { logDebug } from '#lib/debugLog.ts';
import { errMessage } from '#lib/utils/error.ts';

export const POLL_MS = 5 * 60 * 1000;

/** Job id → its poll timer. Timers, not UI state. */
// eslint-disable-next-line svelte/prefer-svelte-reactivity
const timers = new Map<number, ReturnType<typeof setInterval>>();
/** Jobs whose tick is still looking, so a slow one isn't run twice. */
// eslint-disable-next-line svelte/prefer-svelte-reactivity
const ticking = new Set<number>();

function busy(jobId: number): boolean {
	return getActiveRunForJob(jobId) !== null || getPendingQueue().some((q) => q.jobId === jobId);
}

/** Whether the job may have something to do. Exported for the tests. */
export async function worthRunning(jobId: number): Promise<boolean> {
	const open = await openGitHubRequests(jobId);
	// A fix's coding run takes hours; its row is looked at once the run ends.
	if (open.some((r) => !(r.state === 'fixing' && r.chainedJobId && busy(r.chainedJobId)))) {
		return true;
	}
	const job = await getJob(jobId);
	if (!job) return false;
	for (const { repo } of listedRepos(parseGitHubRequestsConfig(job.type_config))) {
		const cursor = await getGitHubRequestCursor(jobId, repo);
		if (cursor === null || (await changedIssues(repo, cursor)).length > 0) return true;
	}
	return false;
}

/** One tick for one job. Exported for the tests. */
export async function tick(jobId: number): Promise<void> {
	if (ticking.has(jobId) || serverNotice() !== null || busy(jobId)) return;
	ticking.add(jobId);
	try {
		if (!(await worthRunning(jobId))) return;
		const runId = await enqueue(jobId, 'github');
		logDebug('jobs', 'github requests: polling', { jobId, runId });
	} finally {
		ticking.delete(jobId);
	}
}

/**
 * Keep one timer per GitHub requests job that isn't archived. Only where this
 * window runs the job: a browser can't, so it doesn't poll for one either.
 */
export function syncGitHubRequestsWatch(jobs: JobSummary[]): void {
	const wanted =
		jobRunnerFor('github_requests') === 'window'
			? jobs
					.filter((j) => j.job_type === 'github_requests' && j.archived_at === null)
					.map((j) => j.id)
			: [];
	for (const [id, timer] of timers) {
		if (wanted.includes(id)) continue;
		clearInterval(timer);
		timers.delete(id);
	}
	for (const id of wanted) {
		if (timers.has(id)) continue;
		timers.set(
			id,
			setInterval(() => {
				void tick(id).catch((e: unknown) => console.warn('GitHub requests:', errMessage(e)));
			}, POLL_MS)
		);
	}
}

/** For tests. */
export function _resetGitHubRequestsWatchForTests(): void {
	for (const timer of timers.values()) clearInterval(timer);
	timers.clear();
	ticking.clear();
}
