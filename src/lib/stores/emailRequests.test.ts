import { invoke } from '@tauri-apps/api/core';
import { beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore()
);

import { listEmailRequests } from './emailRequests';

const call = vi.mocked(invoke);

describe('emailRequests', () => {
	beforeEach(() => call.mockClear());

	it('calls the list command with its argument names', async () => {
		await listEmailRequests(3, 20);
		expect(call.mock.calls).toEqual([['db_email_requests_list', { jobId: 3, limit: 20 }]]);
	});

	it('passes a failure on instead of hiding it', async () => {
		call.mockRejectedValueOnce(new Error('database is locked'));
		await expect(listEmailRequests(3, 20)).rejects.toThrow('database is locked');
	});
});
