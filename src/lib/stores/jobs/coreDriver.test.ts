import { beforeEach, describe, expect, it, vi } from 'vitest';

const mocks = vi.hoisted(() => ({
	jobs_run_now: vi.fn(),
	jobs_cancel_run: vi.fn(),
	jobs_list_active: vi.fn(),
	home_snapshot: vi.fn()
}));

vi.mock('#lib/ipc/rpc.ts', () => ({
	rpc: {
		jobs_run_now: mocks.jobs_run_now,
		jobs_cancel_run: mocks.jobs_cancel_run,
		jobs_list_active: mocks.jobs_list_active,
		home_snapshot: mocks.home_snapshot
	}
}));

import { __emitCoreEventForTest } from '#lib/stores/coreEventBridge.svelte.ts';
import { CoreJobsHomeDriver } from '#lib/stores/jobs/coreDriver.ts';

describe('CoreJobsHomeDriver', () => {
	beforeEach(() => {
		for (const fn of Object.values(mocks)) fn.mockReset();
	});

	it('triggers jobs, cancels runs, and refreshes Home on jobProgress completion and resync', async () => {
		mocks.jobs_run_now.mockResolvedValueOnce(42);
		mocks.jobs_cancel_run.mockResolvedValueOnce(true);
		mocks.jobs_list_active.mockResolvedValue([]);
		mocks.home_snapshot.mockResolvedValue({
			conversations: [],
			jobs: [],
			codeSessions: [],
			memoryCount: 3
		});

		const snapshots: number[] = [];
		const progressStatuses: string[] = [];
		const driver = new CoreJobsHomeDriver({
			onSnapshot: (s) => snapshots.push(s.memoryCount),
			onJobProgress: (e) => progressStatuses.push(e.status)
		});
		driver.start();

		expect(await driver.runJobNow(7)).toBe(42);
		expect(await driver.cancelRun(42)).toBe(true);

		__emitCoreEventForTest({
			type: 'jobProgress',
			job_id: 7,
			run_id: 42,
			status: 'completed',
			detail: 'done'
		});
		await Promise.resolve();
		await Promise.resolve();

		expect(progressStatuses).toEqual(['completed']);
		expect(snapshots).toEqual([3]);

		__emitCoreEventForTest({ type: 'resyncRequired', last_seq: 50 });
		await Promise.resolve();
		await Promise.resolve();
		expect(snapshots).toEqual([3, 3]);

		driver.stop();
	});
});
