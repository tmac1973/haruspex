import { invoke } from '@tauri-apps/api/core';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, within } from '@testing-library/svelte';
import { invokeRouter } from '#lib/testing/invoke.ts';
import type { HomeCard } from '#lib/ipc/gen/HomeCard.ts';
import type { LatestRun } from '#lib/home/latestRun.svelte.ts';
import type { GitHubRequestRow } from '#lib/stores/githubRequests.ts';

const m = vi.hoisted(() => ({
	latest: { latest: null, latestSucceeded: null } as LatestRun,
	notice: null as string | null,
	selectJob: vi.fn(),
	setActiveTab: vi.fn(),
	openInBrowser: vi.fn(async () => {}),
	openCodeSessionAt: vi.fn(async () => {})
}));

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore()
);
vi.mock('#lib/home/latestRun.svelte.ts', () => ({ getLatestRun: () => m.latest }));
vi.mock('#lib/agent/jobs/runner.svelte.ts', () => ({
	getActiveRunForJob: () => null,
	getPendingQueue: () => []
}));
vi.mock('#lib/home/github.ts', async (orig) => ({
	...(await orig<object>()),
	serverNotice: () => m.notice
}));
vi.mock('#lib/stores/jobsTabSelection.svelte.ts', () => ({ selectJob: m.selectJob }));
vi.mock('#lib/stores/activeTab.svelte.ts', async (orig) => ({
	...(await orig<object>()),
	setActiveTab: m.setActiveTab
}));
vi.mock('#lib/utils/openInBrowser.ts', () => ({ openInBrowser: m.openInBrowser }));
vi.mock('#lib/stores/code.svelte.ts', () => ({ openCodeSessionAt: m.openCodeSessionAt }));

import GitHubRequestsCard from './GitHubRequestsCard.svelte';

const card = {
	id: 'c1',
	card_type: 'github_requests',
	job_id: 3,
	position: 0,
	size: 'normal',
	config: '{}',
	notify: false,
	last_result: null,
	updated_at: null,
	created_at: 0
} as HomeCard;

let n = 0;
function row(state: string, over: Partial<GitHubRequestRow> = {}): GitHubRequestRow {
	n++;
	return {
		id: n,
		jobId: 3,
		repo: 'o/r',
		issueNumber: n,
		commentId: 100 + n,
		commentUrl: `https://github.com/o/r/issues/${n}#issuecomment-${100 + n}`,
		verb: 'investigate',
		notes: '',
		state,
		reason: null,
		claimNonce: null,
		claimCommentId: null,
		postNonce: null,
		resultText: null,
		resultCommentUrl: null,
		prNumber: null,
		prUrl: null,
		branch: null,
		baseRef: null,
		worktree: null,
		runId: 11,
		chainedJobId: null,
		attempts: 0,
		createdAt: Date.now(),
		claimedAt: null,
		stateAt: Date.now(),
		updatedAt: Date.now(),
		...over
	};
}

function serve(rows: GitHubRequestRow[]) {
	vi.mocked(invoke).mockImplementation(
		invokeRouter({
			db_get_job: {
				id: 3,
				type_config: JSON.stringify({ repos: [{ repo: 'o/r', checkout: '/c' }], dailyLimit: 5 })
			},
			db_github_requests_list: () => rows
		})
	);
}

async function menu(name: string) {
	await fireEvent.click(await screen.findByRole('button', { name: `Actions for ${name}` }));
	return within(screen.getByRole('menu', { name: `Actions for ${name}` }));
}

beforeEach(() => {
	n = 0;
	m.notice = null;
	m.latest = { latest: null, latestSucceeded: null };
	for (const f of [m.selectJob, m.setActiveTab, m.openInBrowser, m.openCodeSessionAt]) {
		f.mockClear();
	}
	vi.mocked(invoke).mockReset();
});

describe('GitHubRequestsCard', () => {
	it('says how to start a request, and that there are none yet', async () => {
		serve([]);
		render(GitHubRequestsCard, { card });
		await screen.findByText('Comment /haruspex investigate or /haruspex fix on an issue in o/r.');
		await screen.findByText('No requests yet.');
	});

	it('lists rows in the order the store gives, with reasons only for ignored and failed', async () => {
		serve([
			row('posted'),
			row('investigating', { reason: 'run_failed' }),
			row('ignored', { reason: 'not_owner' }),
			row('failed', { reason: 'worktree_failed' })
		]);
		render(GitHubRequestsCard, { card });
		await screen.findByText('Posted');
		const items = screen.getAllByRole('listitem').map((li) => li.textContent ?? '');
		expect(items.map((t) => t.match(/o\/r#\d/)?.[0])).toEqual(['o/r#1', 'o/r#2', 'o/r#3', 'o/r#4']);
		screen.getByText('Investigating');
		expect(screen.queryByText('Run failed')).toBeNull();
		screen.getByText('Not from you');
		screen.getByText("Couldn't make a worktree");
	});

	it('opens the findings, else the trigger, on GitHub', async () => {
		serve([row('posted', { resultCommentUrl: 'https://github.com/o/r/issues/1#issuecomment-9' })]);
		render(GitHubRequestsCard, { card });
		await fireEvent.click(await screen.findByRole('button', { name: 'o/r#1 · investigate' }));
		expect(m.openInBrowser).toHaveBeenCalledWith('https://github.com/o/r/issues/1#issuecomment-9');
	});

	it('offers the fix run and the worktree only when there is one', async () => {
		serve([
			row('posted'),
			row('failed', { reason: 'verify_failed', chainedJobId: 8, worktree: '/wt/haruspex-r-2-2' })
		]);
		render(GitHubRequestsCard, { card });

		const plain = await menu('o/r#1');
		expect(plain.queryByRole('menuitem', { name: 'Open fix run' })).toBeNull();
		expect(plain.queryByRole('menuitem', { name: 'Open worktree in Code' })).toBeNull();
		await fireEvent.click(plain.getByRole('menuitem', { name: 'Open run' }));
		expect(m.selectJob).toHaveBeenCalledWith(3, 11);
		expect(m.setActiveTab).toHaveBeenCalledWith('jobs');

		const fix = await menu('o/r#2');
		await fireEvent.click(fix.getByRole('menuitem', { name: 'Open fix run' }));
		expect(m.selectJob).toHaveBeenLastCalledWith(8, null);
		const again = await menu('o/r#2');
		await fireEvent.click(again.getByRole('menuitem', { name: 'Open worktree in Code' }));
		expect(m.openCodeSessionAt).toHaveBeenCalledWith('/wt/haruspex-r-2-2');
	});

	it("is greyed out with the reason while GitHub isn't running", async () => {
		m.notice = 'Start GitHub in Settings → MCP servers.';
		serve([]);
		const { container } = render(GitHubRequestsCard, { card });
		await screen.findByText('No requests yet.');
		const body = container.querySelector('.body') as HTMLElement;
		expect(body.classList.contains('off')).toBe(true);
		expect(body.title).toBe('Start GitHub in Settings → MCP servers.');
	});
});
