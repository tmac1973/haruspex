/**
 * Following a llama-toolchest job to its end: image and music jobs share the
 * lifecycle (`queued` → `running` → `succeeded` | `failed` | `cancelled`), a
 * `phase` while in flight and a `queue_position`, and both are cancelled with
 * `DELETE`. Each backend reads its own job shape and reports its own progress.
 *
 * Toolchest keeps jobs across its own restarts (one cut short comes back
 * `failed`) and for a day after they end, so a 404 means the job is gone for
 * good: deleted, or pruned.
 */

import { sleep } from '#lib/utils/async.ts';
import { pollJob } from '#lib/utils/pollJob.ts';
import { ToolchestError, toolchestJson, type ToolchestConfig } from '#lib/toolchest/client.ts';

/** What every job has. */
export interface JobLike {
	id: string;
	status: 'queued' | 'running' | 'succeeded' | 'failed' | 'cancelled';
}

export interface FollowOptions<J> {
	signal?: AbortSignal;
	/** Called before each wait with the job as last seen. */
	onJob?: (job: J) => void;
}

/**
 * What ends the wait on a failed poll: a cancel, or a job the server no longer
 * has. Anything else (a server restarting) is tried again.
 */
function fatalPollError(e: unknown): ToolchestError | null {
	if (!(e instanceof ToolchestError)) return null;
	if (e.kind === 'cancelled') return e;
	if (e.status !== 404) return null;
	return new ToolchestError(
		'rejected',
		'llama-toolchest no longer has this job: it was deleted, or ended over a day ago.',
		{ status: 404 }
	);
}

/**
 * Poll `path(job.id)` once a second until the job ends, and return it ended.
 * While this runs, aborting `signal` stops the job and deletes it once it has
 * stopped ({@link dropJob}), and throws a cancelled {@link ToolchestError}.
 */
export async function followJob<J extends JobLike>(
	cfg: ToolchestConfig,
	created: J,
	path: (id: string) => string,
	read: (v: unknown) => J | null,
	opts: FollowOptions<J> = {}
): Promise<J> {
	return pollJob({
		initial: created,
		ended: (job) => job.status !== 'queued' && job.status !== 'running',
		poll: async (job) => read(await toolchestJson(cfg, { path: path(job.id) }, opts.signal)) ?? job,
		onWait: opts.onJob,
		signal: opts.signal,
		onAbort: () => void dropJob(cfg, path(created.id)),
		cancelled: () => new ToolchestError('cancelled', 'Cancelled.'),
		fatal: fatalPollError
	});
}

/** How many times a stopped job is asked after before it is left for toolchest's daily clean-up. */
const DROP_TRIES = 60;

/**
 * Delete the job at `path` for good, as Rust's `toolchest_job::drop_job`
 * does. `DELETE` on a job in flight only cancels it, and the job stays
 * listed until a second `DELETE` once it has ended; so it is sent until the
 * job is gone, asking every `everyMs` while the job is still stopping. A
 * server that keeps an ended job after a second `DELETE` is left at that.
 * Never rejects.
 */
export async function dropJob(cfg: ToolchestConfig, path: string, everyMs = 1000): Promise<void> {
	let ended = false;
	for (let i = 0; i < DROP_TRIES; i++) {
		try {
			await toolchestJson(cfg, { method: 'DELETE', path });
		} catch {
			// Gone already, or the server isn't answering: nothing to do.
			return;
		}
		let job: unknown;
		try {
			job = await toolchestJson(cfg, { path });
		} catch {
			// Gone (404): deleted.
			return;
		}
		const status = (job as { status?: unknown } | null)?.status;
		if (status === 'queued' || status === 'running') await sleep(everyMs);
		else if (ended) return;
		else ended = true;
	}
}

/**
 * Delete an ended job and its files once Haruspex has kept what it made, so
 * the server doesn't hold them for its day. A build older than hard delete
 * refuses, which changes nothing.
 */
export function removeJob(cfg: ToolchestConfig, path: string): void {
	void toolchestJson(cfg, { method: 'DELETE', path }).catch(() => {});
}
