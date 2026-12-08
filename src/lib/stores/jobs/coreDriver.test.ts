import { beforeEach, describe, expect, it, vi } from 'vitest';

const mocks = vi.hoisted(() => ({ jobs_list_active: vi.fn() }));

vi.mock('#lib/ipc/rpc.ts', () => ({ rpc: { jobs_list_active: mocks.jobs_list_active } }));

import type { ActiveJobRun } from '#lib/ipc/gen/ActiveJobRun.ts';
import { __emitCoreEventForTest } from '#lib/stores/coreEventBridge.svelte.ts';
import { CoreJobRunsDriver } from '#lib/stores/jobs/coreDriver.ts';

const RUN: ActiveJobRun = {
	jobId: 7,
	runId: 42,
	jobType: 'research',
	status: 'queued',
	trigger: 'manual',
	startedAt: 1
};

function progress(status: string, detail: string | null = null): void {
	__emitCoreEventForTest({ type: 'jobProgress', job_id: 7, run_id: 42, status, detail });
}

/** Let the list read a refresh started settle. */
async function settled(): Promise<void> {
	await Promise.resolve();
	await Promise.resolve();
}

describe('CoreJobRunsDriver', () => {
	const lists: ActiveJobRun[][] = [];
	const statuses: string[] = [];
	const ended: string[] = [];
	let driver: CoreJobRunsDriver;

	beforeEach(() => {
		mocks.jobs_list_active.mockReset().mockResolvedValue([RUN]);
		lists.length = statuses.length = ended.length = 0;
		driver = new CoreJobRunsDriver({
			onActiveRuns: (runs) => lists.push(runs),
			onJobProgress: (e) => statuses.push(e.status),
			onRunSettled: (e) => ended.push(e.status)
		});
	});

	it('reads the list on start', async () => {
		driver.start();
		await settled();
		expect(lists).toEqual([[RUN]]);
		driver.stop();
	});

	it('passes every event on, and reads the list again only when it changed', async () => {
		driver.start();
		await settled();
		mocks.jobs_list_active.mockClear();

		progress('queued');
		progress('running');
		progress('running', 'Research step 1/2');
		await settled();
		expect(statuses).toEqual(['queued', 'running', 'running']);
		expect(mocks.jobs_list_active).toHaveBeenCalledTimes(1);
		expect(ended).toEqual([]);

		progress('failed', 'the model fell over');
		await settled();
		expect(ended).toEqual(['failed']);
		expect(mocks.jobs_list_active).toHaveBeenCalledTimes(2);
		driver.stop();
	});

	it('reads the list again after a gap in the events', async () => {
		driver.start();
		await settled();
		mocks.jobs_list_active.mockClear();

		__emitCoreEventForTest({ type: 'resyncRequired', last_seq: 50 });
		await settled();
		expect(mocks.jobs_list_active).toHaveBeenCalledTimes(1);
		driver.stop();
	});

	it("passes a job turn's events on, and leaves a chat's", async () => {
		const turns: string[] = [];
		driver = new CoreJobRunsDriver({
			onActiveRuns: () => {},
			onJobProgress: (e) => statuses.push(e.status),
			onJobTurn: (e) => turns.push(e.type)
		});
		driver.start();
		await settled();
		const delta = { type: 'tokenDelta' as const, turn_id: 't', delta: 'a', provisional: false };
		__emitCoreEventForTest({ ...delta, session_id: 'job-7-run-42' });
		__emitCoreEventForTest({ ...delta, session_id: 'conv-1' });
		__emitCoreEventForTest({
			type: 'turnComplete',
			session_id: 'job-7-run-42',
			turn_id: 't',
			stop_reason: 'stop'
		});
		expect(turns).toEqual(['tokenDelta', 'turnComplete']);
		expect(statuses).toEqual([]);
		driver.stop();
	});

	it('hears nothing once stopped', async () => {
		driver.start();
		await settled();
		driver.stop();
		progress('succeeded');
		expect(statuses).toEqual([]);
	});

	it('keeps going when the list cannot be read', async () => {
		const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
		mocks.jobs_list_active.mockRejectedValue(new Error('offline'));
		driver.start();
		await settled();
		progress('running');
		expect(statuses).toEqual(['running']);
		expect(warn).toHaveBeenCalled();
		warn.mockRestore();
		driver.stop();
	});
});
