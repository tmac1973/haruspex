import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const m = vi.hoisted(() => ({
	enqueue: vi.fn(async () => 9),
	active: null as unknown,
	codingActive: null as unknown,
	pending: [] as { jobId: number }[],
	open: [] as unknown[],
	cursor: null as number | null,
	changed: [] as unknown[],
	notice: null as string | null,
	job: { id: 1, type_config: JSON.stringify({ repos: [{ repo: 'o/r', checkout: '/c' }] }) }
}));

vi.mock('#lib/agent/jobs/runner.svelte.ts', () => ({
	enqueue: m.enqueue,
	getActiveRunForJob: (jobId: number) => (jobId === 1 ? m.active : m.codingActive),
	getPendingQueue: () => m.pending
}));
vi.mock('#lib/stores/jobs.svelte.ts', () => ({ getJob: async () => m.job }));
vi.mock('#lib/stores/githubRequests.ts', () => ({
	openGitHubRequests: async () => m.open,
	getGitHubRequestCursor: async () => m.cursor
}));
vi.mock('#lib/github/requests.ts', () => ({ changedIssues: vi.fn(async () => m.changed) }));
vi.mock('#lib/home/github.ts', () => ({ serverNotice: () => m.notice }));

const { _resetGitHubRequestsWatchForTests, POLL_MS, syncGitHubRequestsWatch, tick } =
	await import('./watch.svelte.ts');

const summary = (id: number, extra: object = {}) =>
	({ id, job_type: 'github_requests', archived_at: null, ...extra }) as never;

beforeEach(() => {
	m.enqueue.mockClear();
	m.active = null;
	m.codingActive = null;
	m.pending = [];
	m.open = [];
	m.cursor = 1000;
	m.changed = [];
	m.notice = null;
});
afterEach(() => {
	_resetGitHubRequestsWatchForTests();
	vi.useRealTimers();
});

describe('GitHub requests watch', () => {
	it("doesn't run the job for a fix whose coding run is still going", async () => {
		m.open = [{ state: 'fixing', chainedJobId: 30 }];
		m.codingActive = { id: 99 };
		await tick(1);
		expect(m.enqueue).not.toHaveBeenCalled();

		m.codingActive = null;
		await tick(1);
		expect(m.enqueue).toHaveBeenCalledWith(1, 'github');
	});

	it('runs the job when an issue changed since the last poll', async () => {
		m.changed = [{ number: 7 }];
		await tick(1);
		expect(m.enqueue).toHaveBeenCalledWith(1, 'github');
	});

	it('runs the job for an unfinished request or a repo never polled', async () => {
		m.open = [{ id: 3 }];
		await tick(1);
		m.open = [];
		m.cursor = null;
		await tick(1);
		expect(m.enqueue).toHaveBeenCalledTimes(2);
	});

	it('leaves a quiet job alone', async () => {
		await tick(1);
		expect(m.enqueue).not.toHaveBeenCalled();
	});

	it('skips a tick while GitHub is not running or the job is busy', async () => {
		m.changed = [{ number: 7 }];
		m.notice = 'Start GitHub in Settings → MCP servers.';
		await tick(1);
		m.notice = null;
		m.active = { id: 5 };
		await tick(1);
		m.active = null;
		m.pending = [{ jobId: 1 }];
		await tick(1);
		expect(m.enqueue).not.toHaveBeenCalled();
	});

	it('keeps a timer per job that is not archived', async () => {
		vi.useFakeTimers();
		m.changed = [{ number: 7 }];
		syncGitHubRequestsWatch([
			summary(1),
			summary(2, { archived_at: 5 }),
			summary(3, { job_type: 'research' })
		]);
		await vi.advanceTimersByTimeAsync(POLL_MS);
		expect(m.enqueue.mock.calls).toEqual([[1, 'github']]);
		syncGitHubRequestsWatch([]);
		await vi.advanceTimersByTimeAsync(POLL_MS);
		expect(m.enqueue).toHaveBeenCalledTimes(1);
	});
});
