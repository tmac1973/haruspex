import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const enqueue = vi.fn();
const getJobRun = vi.fn();
const showToast = vi.fn();
vi.mock('#lib/agent/jobs/runner.svelte.ts', () => ({ enqueue: (id: number) => enqueue(id) }));
vi.mock('#lib/stores/jobRuns.svelte.ts', () => ({ getJobRun: (id: number) => getJobRun(id) }));
vi.mock('#lib/stores/toasts.svelte.ts', () => ({
	showToast: (text: string, opts: unknown) => showToast(text, opts)
}));

import { backingUp, backUpNow, onBackUpEnd, RUN_POLL_MS } from './backUpNow.svelte';
import type { JobSummary } from '#lib/stores/jobs.svelte.ts';

const job = { id: 7, name: 'sftp backup' } as JobSummary;

describe('backUpNow', () => {
	beforeEach(() => {
		vi.useFakeTimers();
		enqueue.mockReset().mockResolvedValue(41);
		getJobRun.mockReset().mockResolvedValue({ status: 'running', error: null });
		showToast.mockReset();
	});
	afterEach(() => vi.useRealTimers());

	it('says the run ended with nothing listening, as when Settings was closed', async () => {
		await backUpNow(job);
		expect(backingUp(7)).toBe(true);
		await vi.advanceTimersByTimeAsync(RUN_POLL_MS);
		expect(showToast).not.toHaveBeenCalled();
		getJobRun.mockResolvedValue({ status: 'succeeded', error: null });
		await vi.advanceTimersByTimeAsync(RUN_POLL_MS);
		expect(showToast).toHaveBeenCalledWith('sftp backup: backed up.', { kind: 'success' });
		expect(backingUp(7)).toBe(false);
		// Once said, it stops checking.
		await vi.advanceTimersByTimeAsync(RUN_POLL_MS * 3);
		expect(showToast).toHaveBeenCalledTimes(1);
	});

	it('tells a listener, and a removed one no more', async () => {
		const heard: number[] = [];
		const stop = onBackUpEnd((id) => heard.push(id));
		await backUpNow(job);
		getJobRun.mockResolvedValue({ status: 'failed', error: "Can't read the key" });
		await vi.advanceTimersByTimeAsync(RUN_POLL_MS);
		expect(heard).toEqual([7]);
		expect(showToast).toHaveBeenCalledWith("sftp backup: the backup failed: Can't read the key", {
			kind: 'error'
		});
		stop();
		await backUpNow(job);
		await vi.advanceTimersByTimeAsync(RUN_POLL_MS);
		expect(heard).toEqual([7]);
	});

	it('starts one run for a job however often it is clicked', async () => {
		await backUpNow(job);
		await backUpNow(job);
		expect(enqueue).toHaveBeenCalledTimes(1);
		getJobRun.mockResolvedValue({ status: 'succeeded', error: null });
		await vi.advanceTimersByTimeAsync(RUN_POLL_MS);
	});

	it("says when the run didn't start", async () => {
		enqueue.mockResolvedValue(null);
		await backUpNow(job);
		expect(showToast).toHaveBeenCalledWith("sftp backup: the backup didn't start.", {
			kind: 'error'
		});
		expect(backingUp(7)).toBe(false);
	});
});
