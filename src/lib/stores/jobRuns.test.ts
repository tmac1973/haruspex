import { describe, it, expect, vi, beforeEach } from 'vitest';

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore()
);

import { invoke } from '@tauri-apps/api/core';
import type { JobRunSummary, JobRunWithSteps } from '#lib/stores/jobRuns.svelte.ts';

const summary = (id: number, jobId = 1, overrides: Partial<JobRunSummary> = {}): JobRunSummary => ({
	id,
	job_id: jobId,
	status: 'succeeded',
	trigger: 'manual',
	queued_at: 1000 + id,
	started_at: 2000 + id,
	finished_at: 3000 + id,
	error: null,
	planning_state: null,
	model_id: 'Qwen3.6-35B-A3B',
	model_thinking: true,
	model_effort: null,
	context_size: 32768,
	result_json: null,
	...overrides
});

beforeEach(() => {
	vi.clearAllMocks();
	vi.resetModules();
});

describe('jobRuns store', () => {
	it('loadRunsForJob fetches and caches per-job rows', async () => {
		const rows = [summary(2), summary(1)];
		vi.mocked(invoke).mockResolvedValueOnce(rows);

		const { loadRunsForJob, getRunsForJob } = await import('#lib/stores/jobRuns.svelte.ts');
		await loadRunsForJob(1);

		expect(invoke).toHaveBeenCalledWith('db_list_job_runs', { jobId: 1 });
		expect(getRunsForJob(1)).toEqual(rows);
	});

	it('loadRunsForJob falls back to empty on error', async () => {
		vi.mocked(invoke).mockRejectedValueOnce(new Error('db down'));

		const { loadRunsForJob, getRunsForJob } = await import('#lib/stores/jobRuns.svelte.ts');
		await loadRunsForJob(9);
		expect(getRunsForJob(9)).toEqual([]);
	});

	it('getRunsForJob returns [] for an unloaded job', async () => {
		const { getRunsForJob } = await import('#lib/stores/jobRuns.svelte.ts');
		expect(getRunsForJob(42)).toEqual([]);
	});

	it('markRunFinished invokes the finish command and refreshes the job list', async () => {
		vi.mocked(invoke)
			.mockResolvedValueOnce(undefined) // db_mark_run_finished
			.mockResolvedValueOnce([summary(5)]); // db_list_job_runs

		const { markRunFinished } = await import('#lib/stores/jobRuns.svelte.ts');
		await markRunFinished(5, 1, 'failed', 12345, 'oops');

		expect(invoke).toHaveBeenNthCalledWith(1, 'db_mark_run_finished', {
			runId: 5,
			status: 'failed',
			finishedAt: 12345,
			error: 'oops'
		});
		expect(invoke).toHaveBeenNthCalledWith(2, 'db_list_job_runs', { jobId: 1 });
	});

	it('getJobRun returns the full payload', async () => {
		const full: JobRunWithSteps = {
			id: 10,
			job_id: 1,
			status: 'succeeded',
			trigger: 'manual',
			queued_at: 1,
			started_at: 2,
			finished_at: 3,
			error: null,
			planning_state: null,
			model_id: null,
			model_thinking: null,
			model_effort: null,
			context_size: null,
			result_json: null,
			steps: [
				{
					id: 100,
					run_id: 10,
					ordering: 0,
					prompt_authored: 'a',
					prompt_rendered: 'a',
					status: 'succeeded',
					output: 'done',
					started_at: 2,
					finished_at: 3,
					error: null,
					stats: null
				}
			]
		};
		vi.mocked(invoke).mockResolvedValueOnce(full);

		const { getJobRun } = await import('#lib/stores/jobRuns.svelte.ts');
		const result = await getJobRun(10);
		expect(invoke).toHaveBeenCalledWith('db_get_job_run', { runId: 10 });
		expect(result).toEqual(full);
	});

	it('getJobRun returns null on failure', async () => {
		vi.mocked(invoke).mockRejectedValueOnce(new Error('not found'));
		const { getJobRun } = await import('#lib/stores/jobRuns.svelte.ts');
		expect(await getJobRun(999)).toBeNull();
	});

	it('recoverOrphanRuns invokes the command and returns the swept count', async () => {
		vi.mocked(invoke).mockResolvedValueOnce(3);
		const { recoverOrphanRuns } = await import('#lib/stores/jobRuns.svelte.ts');
		const swept = await recoverOrphanRuns();
		expect(invoke).toHaveBeenCalledWith('db_recover_orphan_runs');
		expect(swept).toBe(3);
	});

	it('recoverOrphanRuns returns 0 and swallows errors', async () => {
		vi.mocked(invoke).mockRejectedValueOnce(new Error('db down'));
		const { recoverOrphanRuns } = await import('#lib/stores/jobRuns.svelte.ts');
		const swept = await recoverOrphanRuns();
		expect(swept).toBe(0);
	});
});
