import { describe, it, expect, vi, beforeEach } from 'vitest';
import { listen } from '@tauri-apps/api/event';
import { invoke } from '@tauri-apps/api/core';
import type { EmailAccount } from '#lib/stores/settings.ts';
import type { JobSummary } from '#lib/stores/jobs.svelte.ts';
import type { EmailResearchConfig } from './config';

const mocks = vi.hoisted(() => ({
	getJob: vi.fn()
}));

vi.mock('@tauri-apps/api/event', async () =>
	(await import('#lib/testing/event.ts')).mockTauriEvent()
);
vi.mock('#lib/stores/jobs.svelte.ts', () => ({
	getJob: mocks.getJob,
	isJobsLoaded: () => true,
	loadJobs: vi.fn()
}));

import {
	_resetEmailWatchForTests,
	emailWatchState,
	syncEmailWatch,
	watchEntries
} from './watch.svelte.ts';

function account(over: Partial<EmailAccount> = {}): EmailAccount {
	return {
		id: 'a1',
		label: 'Me',
		enabled: true,
		sendEnabled: true,
		emailAddress: 'me@example.com',
		...over
	} as EmailAccount;
}

function config(over: Partial<EmailResearchConfig> = {}): EmailResearchConfig {
	return { accountId: 'a1', phrase: 'ask haruspex', dailyLimit: 10, pickup: 'arrival', ...over };
}

function summary(id: number, updatedAt = 1): JobSummary {
	return { id, job_type: 'email_research', updated_at: updatedAt } as JobSummary;
}

beforeEach(() => {
	_resetEmailWatchForTests();
	vi.mocked(invoke).mockReset().mockResolvedValue([]);
	mocks.getJob.mockReset();
});

describe('watchEntries', () => {
	it('watches arrival jobs on accounts that are on and may send, one per account', () => {
		const accounts = [
			account(),
			account({ id: 'off', enabled: false }),
			account({ id: 'nosend', sendEnabled: false })
		];
		const jobs = [
			{ id: 3, config: config() },
			{ id: 2, config: config({ phrase: '  ask haruspex  ' }) },
			{ id: 4, config: config({ accountId: 'off' }) },
			{ id: 5, config: config({ accountId: 'nosend' }) },
			{ id: 6, config: config({ accountId: 'gone' }) },
			{ id: 7, config: config({ accountId: 'a1', pickup: 'schedule' }) }
		];
		const entries = watchEntries(jobs, accounts);
		expect(entries).toEqual([{ jobId: 2, account: accounts[0], phrase: 'ask haruspex' }]);
	});
});

describe('syncEmailWatch', () => {
	it('pushes only a change, and reads a job again only after it is saved', async () => {
		mocks.getJob.mockResolvedValue({ id: 1, type_config: JSON.stringify(config()) });
		vi.mocked(invoke).mockResolvedValue([{ jobId: 1, state: { state: 'idle' } }]);
		await syncEmailWatch([summary(1)], [account()]);
		await syncEmailWatch([summary(1)], [account()]);
		expect(vi.mocked(invoke)).toHaveBeenCalledTimes(1);
		expect(vi.mocked(invoke)).toHaveBeenCalledWith('email_watch_set', {
			entries: [{ jobId: 1, account: account(), phrase: 'ask haruspex' }]
		});
		expect(mocks.getJob).toHaveBeenCalledTimes(1);
		expect(emailWatchState(1)).toEqual({ state: 'idle' });

		// Saved with pickup off: the watcher is stopped.
		mocks.getJob.mockResolvedValue({
			id: 1,
			type_config: JSON.stringify(config({ pickup: 'schedule' }))
		});
		vi.mocked(invoke).mockResolvedValue([]);
		await syncEmailWatch([summary(1, 2)], [account()]);
		expect(vi.mocked(invoke)).toHaveBeenLastCalledWith('email_watch_set', { entries: [] });
		expect(emailWatchState(1)).toBeNull();
	});

	it('pushes nothing while there was never anything to watch', async () => {
		await syncEmailWatch([], [account()]);
		expect(vi.mocked(invoke)).not.toHaveBeenCalled();
	});

	it('tries again on the next change after a failed push', async () => {
		mocks.getJob.mockResolvedValue({ id: 1, type_config: JSON.stringify(config()) });
		const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
		vi.mocked(invoke).mockRejectedValueOnce(new Error('no'));
		await syncEmailWatch([summary(1)], [account()]);
		await syncEmailWatch([summary(1)], [account()]);
		expect(vi.mocked(invoke)).toHaveBeenCalledTimes(2);
		warn.mockRestore();
	});
});
