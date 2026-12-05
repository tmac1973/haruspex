import { invoke } from '@tauri-apps/api/core';
import { describe, expect, it, vi } from 'vitest';
import type { JobWithSteps } from '#lib/stores/jobs.svelte.ts';
import type { GitHubRequestRow } from '#lib/stores/githubRequests.ts';

const m = vi.hoisted(() => ({
	created: [] as Array<Record<string, unknown>>,
	deleted: [] as number[]
}));
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));
vi.mock('#lib/stores/jobs.svelte.ts', () => ({
	createJob: async (input: Record<string, unknown>) => {
		m.created.push(input);
		return 41;
	},
	getJob: async () => null,
	deleteJob: async (id: number) => {
		m.deleted.push(id);
		return true;
	}
}));

import { createFixJob, latestFixRun, removeFixJob } from './fixJob';

const parent = {
	id: 3,
	model_remote_base_url: 'http://compute:3000',
	model_remote_api_key: null,
	model_remote_api_key_id: 'k',
	model_remote_model_id: 'big',
	model_remote_context_size: 65536,
	model_remote_vision_supported: false,
	model_advanced: null
} as unknown as JobWithSteps;

const row = {
	repo: 'o/r',
	issueNumber: 7,
	commentUrl: 'https://github.com/o/r/issues/7#issuecomment-1',
	worktree: '/home/me/r-worktrees/haruspex-r-7-1'
} as GitHubRequestRow;

describe('the fix coding job', () => {
	it('is a confined coding job in the worktree, on its branch, with the parent model', async () => {
		expect(await createFixJob(parent, 9, row)).toBe(41);
		const job = m.created[0];
		expect(job).toMatchObject({
			name: 'GitHub request: o/r#7',
			working_dir: row.worktree,
			job_type: 'autonomous_coding',
			auto_approve_tools: true,
			schedule_kind: 'manual',
			parent_job_id: 3,
			parent_run_id: 9,
			model_remote_model_id: 'big',
			model_remote_api_key_id: 'k'
		});
		expect(JSON.parse(job.type_config as string)).toEqual({
			plan_dir: '.haruspex-request',
			create_branch: false,
			use_git: true,
			confined: true,
			web_research: false,
			mute_preflight: true,
			write_readme: false
		});
	});

	it('reads its latest run, and deletes it', async () => {
		vi.mocked(invoke).mockResolvedValueOnce([{ id: 5 }, { id: 4 }]);
		expect(await latestFixRun(41)).toEqual({ id: 5 });
		expect(invoke).toHaveBeenCalledWith('db_list_job_runs', { jobId: 41 });
		vi.mocked(invoke).mockResolvedValueOnce([]);
		expect(await latestFixRun(41)).toBeNull();
		await removeFixJob(41);
		expect(m.deleted).toEqual([41]);
	});
});
