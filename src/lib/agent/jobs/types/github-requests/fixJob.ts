/**
 * The autonomous-coding job a `/haruspex fix` chains: one per request,
 * working in the request's worktree on its `haruspex/issue-<N>` branch,
 * confined (project tools only, every command in the `NoNetwork` sandbox)
 * and never making a branch of its own.
 */
import { callRpc } from '#lib/ipc/transport.ts';
import { logDebug } from '#lib/debugLog.ts';
import { createJob, deleteJob, getJob, type JobWithSteps } from '#lib/stores/jobs.svelte.ts';
import type { JobRunSummary } from '#lib/stores/jobRuns.svelte.ts';
import { modelColumnsOf } from '#lib/agent/jobs/chainModel.ts';
import type { GitHubRequestRow } from '#lib/stores/githubRequests.ts';
import { FIX_PLAN_DIR } from '#lib/agent/jobs/types/github-requests/prompt.ts';

/** The coding job's `type_config`. Exported for the tests. */
export function fixJobConfig(): Record<string, unknown> {
	return {
		plan_dir: FIX_PLAN_DIR,
		create_branch: false,
		use_git: true,
		confined: true,
		web_research: false,
		mute_preflight: true,
		write_readme: false
	};
}

/** Make the coding job for `row` (which has its worktree). Its id. */
export async function createFixJob(
	parent: JobWithSteps,
	parentRunId: number,
	row: GitHubRequestRow
): Promise<number> {
	const id = await createJob({
		name: `GitHub request: ${row.repo}#${row.issueNumber}`,
		description: `A fix asked for in ${row.commentUrl}`,
		working_dir: row.worktree!,
		auto_approve_tools: true,
		job_type: 'autonomous_coding',
		schedule_kind: 'manual',
		schedule_config: null,
		next_due_at: null,
		parent_job_id: parent.id,
		parent_run_id: parentRunId,
		...modelColumnsOf(parent),
		type_config: JSON.stringify(fixJobConfig())
	});
	if (id === null) throw new Error("couldn't create the coding job");
	return id;
}

/** Whether the coding job still exists. */
export async function fixJobExists(jobId: number): Promise<boolean> {
	return (await getJob(jobId)) !== null;
}

/** The coding job's latest run, or null when it has none. Throws when it can't read. */
export async function latestFixRun(jobId: number): Promise<JobRunSummary | null> {
	const runs = await callRpc<JobRunSummary[]>('db_list_job_runs', { jobId });
	return runs[0] ?? null;
}

/** Delete a coding job, and so its runs. Logs rather than fails. */
export async function removeFixJob(jobId: number): Promise<void> {
	if (!(await deleteJob(jobId))) {
		logDebug('jobs', 'github_requests: fix job removal failed', { jobId });
	}
}
