import { describe, expect, it } from 'vitest';
import { backupJobs, describeRunEnd } from './jobs';
import type { JobSummary } from '#lib/stores/jobs.svelte.ts';

function job(id: number, job_type: string, archived_at: number | null = null): JobSummary {
	return {
		id,
		name: `Job ${id}`,
		description: null,
		working_dir: `/b/${id}`,
		auto_approve_tools: false,
		job_type,
		schedule_kind: 'manual',
		schedule_config: null,
		next_due_at: null,
		parent_job_id: null,
		parent_run_id: null,
		created_at: 0,
		updated_at: 0,
		step_count: 0,
		archived_at
	} as JobSummary;
}

describe('backupJobs', () => {
	it('keeps the Back up jobs that are not archived', () => {
		const jobs = [job(1, 'backup'), job(2, 'research'), job(3, 'backup', 5), job(4, 'backup')];
		expect(backupJobs(jobs).map((j) => j.id)).toEqual([1, 4]);
	});
});

describe('describeRunEnd', () => {
	it('says nothing while the run is going', () => {
		expect(describeRunEnd({ status: 'running', error: null }, 'Nightly')).toBeNull();
		expect(describeRunEnd({ status: 'queued', error: null }, 'Nightly')).toBeNull();
	});

	it('says how it ended', () => {
		expect(describeRunEnd({ status: 'succeeded', error: null }, 'Nightly')).toEqual({
			text: 'Nightly: backed up.',
			ok: true
		});
		expect(describeRunEnd({ status: 'failed', error: 'Disk full' }, 'Nightly')).toEqual({
			text: 'Nightly: the backup failed: Disk full',
			ok: false
		});
		expect(describeRunEnd({ status: 'interrupted', error: null }, 'Nightly')).toEqual({
			text: 'Nightly: the backup failed.',
			ok: false
		});
		expect(describeRunEnd({ status: 'cancelled', error: null }, 'Nightly')?.ok).toBe(false);
	});
});
