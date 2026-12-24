import { describe, expect, it, vi, beforeEach } from 'vitest';
import { fireEvent, render, screen } from '@testing-library/svelte';
import { tick } from 'svelte';

const mocks = vi.hoisted(() => ({
	openInBrowser: vi.fn(async () => {}),
	showToast: vi.fn()
}));
vi.mock('@tauri-apps/api/event', async () =>
	(await import('#lib/testing/event.ts')).mockTauriEvent()
);
vi.mock('#lib/home/github.ts', () => ({ githubServer: () => null }));
vi.mock('#lib/utils/openInBrowser.ts', () => ({ openInBrowser: mocks.openInBrowser }));
vi.mock('#lib/stores/toasts.svelte.ts', () => ({ showToast: mocks.showToast }));

import PrBadge from './PrBadge.svelte';
import type { SessionPr } from '#lib/code/pr.svelte.ts';
import type { CodeSessionPr } from '#lib/ipc/gen/CodeSessionPr.ts';
import type { PrSnapshot } from '#lib/ipc/gen/PrSnapshot.ts';

function row(over: Partial<PrSnapshot> = {}): CodeSessionPr {
	return {
		session_id: 's1',
		repo: 'o/n',
		number: 214,
		url: 'https://github.com/o/n/pull/214',
		head_branch: 'fix',
		via: 'gh',
		mcp_server_id: null,
		login: 'me',
		can_push: true,
		auto_fix: false,
		auto_merge: false,
		snapshot: {
			pr: { repo: 'o/n', number: 214 },
			node_id: 'PR_x',
			url: 'https://github.com/o/n/pull/214',
			title: 'Fix date parsing',
			state: 'open',
			head_branch: 'fix',
			head_sha: 'abc',
			base_branch: 'main',
			mergeable: 'clean',
			checks: [],
			comments: [],
			auto_merge_enabled: false,
			is_merge_queue: false,
			merge_queue_base: false,
			author: 'me',
			fetched_at: '2026-11-28T12:00:00Z',
			...over
		},
		seen: {},
		pending: [],
		tries: {},
		quiet_since: null,
		next_poll_at: null,
		bound_at: '2026-11-28T12:00:00Z'
	};
}

function pr(r: CodeSessionPr | null, error: string | null = null) {
	return {
		row: r,
		error,
		link: vi.fn(async () => {}),
		unlink: vi.fn(async () => {}),
		setAutoMerge: vi.fn(async () => {}),
		setAutoFix: vi.fn(async () => {}),
		pollNow: vi.fn(async () => {})
	} as unknown as SessionPr & {
		setAutoFix: ReturnType<typeof vi.fn>;
		link: ReturnType<typeof vi.fn>;
		unlink: ReturnType<typeof vi.fn>;
		setAutoMerge: ReturnType<typeof vi.fn>;
		pollNow: ReturnType<typeof vi.fn>;
	};
}

beforeEach(() => vi.clearAllMocks());

describe('PrBadge', () => {
	it('offers Link PR… with no PR, and links one', async () => {
		const p = pr(null);
		render(PrBadge, { pr: p });
		await fireEvent.click(screen.getByTestId('pr-link'));
		const input = screen.getByLabelText('Pull request link');
		await fireEvent.input(input, { target: { value: 'https://github.com/o/n/pull/214' } });
		await fireEvent.click(screen.getByRole('button', { name: 'Link' }));
		expect(p.link).toHaveBeenCalledWith('https://github.com/o/n/pull/214');
	});

	it('shows why a link was refused', async () => {
		const p = pr(null);
		p.link.mockRejectedValue('That PR is in another repository.');
		render(PrBadge, { pr: p });
		await fireEvent.click(screen.getByTestId('pr-link'));
		await fireEvent.input(screen.getByLabelText('Pull request link'), {
			target: { value: 'https://github.com/x/y/pull/1' }
		});
		await fireEvent.click(screen.getByRole('button', { name: 'Link' }));
		await tick();
		expect(screen.getByRole('alert').textContent).toBe('That PR is in another repository.');
	});

	it('shows the number, its state and a tooltip', () => {
		render(PrBadge, {
			pr: pr(
				row({
					checks: [
						{
							name: 'e2e-ui',
							state: 'failure',
							required: true,
							run_id: 1,
							job_id: 2,
							url: 'https://ci/e2e'
						}
					]
				})
			)
		});
		const badge = screen.getByTestId('pr-badge');
		expect(badge.textContent).toContain('#214');
		expect(badge.dataset.state).toBe('failed');
		expect(badge.title).toContain('Fix date parsing');
		expect(badge.title).toContain('Checks failed');
	});

	it('marks each state', () => {
		for (const [over, state] of [
			[{ checks: [] }, 'pending'],
			[
				{
					checks: [
						{ name: 'a', state: 'success', required: false, run_id: null, job_id: null, url: null }
					]
				},
				'passed'
			],
			[{ mergeable: 'conflicting' }, 'conflict'],
			[{ state: 'merged' }, 'merged'],
			[{ state: 'closed' }, 'closed']
		] as [Partial<PrSnapshot>, string][]) {
			const { unmount } = render(PrBadge, { pr: pr(row(over)) });
			expect(screen.getByTestId('pr-badge').dataset.state).toBe(state);
			unmount();
		}
	});

	it('fades the dot and says why when GitHub couldn’t be read', () => {
		render(PrBadge, { pr: pr(row(), 'gh took too long and was stopped.') });
		const badge = screen.getByTestId('pr-badge');
		expect(badge.title).toContain('gh took too long and was stopped.');
		expect(badge.querySelector('.dot.stale')).not.toBeNull();
	});

	it('opens the PR and failing checks, and unlinks', async () => {
		const p = pr(
			row({
				checks: [
					{
						name: 'e2e-ui',
						state: 'failure',
						required: true,
						run_id: 1,
						job_id: 2,
						url: 'https://ci/e2e'
					}
				]
			})
		);
		render(PrBadge, { pr: p });
		await fireEvent.click(screen.getByTestId('pr-badge'));
		await fireEvent.click(screen.getByRole('menuitem', { name: 'Open on GitHub' }));
		expect(mocks.openInBrowser).toHaveBeenCalledWith('https://github.com/o/n/pull/214');

		await fireEvent.click(screen.getByTestId('pr-badge'));
		await fireEvent.click(screen.getByRole('menuitem', { name: 'e2e-ui' }));
		expect(mocks.openInBrowser).toHaveBeenCalledWith('https://ci/e2e');

		await fireEvent.click(screen.getByTestId('pr-badge'));
		await fireEvent.click(screen.getByRole('menuitem', { name: 'Unlink' }));
		expect(p.unlink).toHaveBeenCalled();
	});

	it('lists failing checks of the same name from two workflows', async () => {
		const check = (url: string) => ({
			name: 'test',
			state: 'failure' as const,
			required: true,
			run_id: null,
			job_id: null,
			url
		});
		render(PrBadge, { pr: pr(row({ checks: [check('https://ci/1'), check('https://ci/2')] })) });
		await fireEvent.click(screen.getByTestId('pr-badge'));
		const items = screen.getAllByRole('menuitem', { name: 'test' });
		expect(items).toHaveLength(2);
		await fireEvent.click(items[1]);
		expect(mocks.openInBrowser).toHaveBeenLastCalledWith('https://ci/2');
	});

	it('switches auto-merge, and marks the badge while it is on', async () => {
		const off = pr(row());
		const { unmount } = render(PrBadge, { pr: off });
		expect(screen.queryByTestId('pr-auto-merge-mark')).toBeNull();
		await fireEvent.click(screen.getByTestId('pr-badge'));
		const item = screen.getByRole('menuitemcheckbox', { name: /Auto-merge/ });
		expect(item.getAttribute('aria-checked')).toBe('false');
		await fireEvent.click(item);
		expect(off.setAutoMerge).toHaveBeenCalledWith(true);
		unmount();

		const on = pr(row({ auto_merge_enabled: true }));
		render(PrBadge, { pr: on });
		expect(screen.getByTestId('pr-auto-merge-mark')).not.toBeNull();
		await fireEvent.click(screen.getByTestId('pr-badge'));
		await fireEvent.click(screen.getByRole('menuitemcheckbox', { name: /Auto-merge/ }));
		expect(on.setAutoMerge).toHaveBeenCalledWith(false);
	});

	it('greys auto-merge out over MCP, names a merge queue, and hides it once merged', async () => {
		const viaMcp = pr({ ...row(), via: 'mcp' });
		const first = render(PrBadge, { pr: viaMcp });
		await fireEvent.click(screen.getByTestId('pr-badge'));
		const item = screen.getByRole('menuitemcheckbox', { name: /Auto-merge/ }) as HTMLButtonElement;
		expect(item.disabled).toBe(true);
		expect(item.title).toBe('Auto-merge needs gh signed in.');
		first.unmount();

		const queued = render(PrBadge, { pr: pr(row({ merge_queue_base: true })) });
		await fireEvent.click(screen.getByTestId('pr-badge'));
		expect(screen.getByRole('menuitemcheckbox', { name: /Merge queue/ })).not.toBeNull();
		queued.unmount();

		render(PrBadge, { pr: pr(row({ state: 'merged' })) });
		await fireEvent.click(screen.getByTestId('pr-badge'));
		expect(screen.queryByRole('menuitemcheckbox')).toBeNull();
	});

	it('says why GitHub refused', async () => {
		const p = pr(row());
		p.setAutoMerge.mockRejectedValue(
			'It can be merged now, so there is nothing to wait for: merge it on GitHub.'
		);
		render(PrBadge, { pr: p });
		await fireEvent.click(screen.getByTestId('pr-badge'));
		await fireEvent.click(screen.getByRole('menuitemcheckbox', { name: /Auto-merge/ }));
		await tick();
		expect(mocks.showToast).toHaveBeenCalledWith(
			"Couldn't change auto-merge: It can be merged now, so there is nothing to wait for: merge it on GitHub.",
			{ kind: 'error' }
		);
	});

	it('asks for a fresh look on window focus, while the PR is open', async () => {
		const open = pr(row());
		const { unmount } = render(PrBadge, { pr: open });
		window.dispatchEvent(new Event('focus'));
		expect(open.pollNow).toHaveBeenCalledTimes(1);
		unmount();

		const merged = pr(row({ state: 'merged' }));
		render(PrBadge, { pr: merged });
		window.dispatchEvent(new Event('focus'));
		expect(merged.pollNow).not.toHaveBeenCalled();
	});

	it('switches Auto-fix, and blocks it without push access', async () => {
		const p = pr(row());
		render(PrBadge, { pr: p });
		await fireEvent.click(screen.getByTestId('pr-badge'));
		const sw = screen.getByTestId('pr-auto-fix');
		expect(sw.getAttribute('aria-checked')).toBe('false');
		expect(sw.title).toBe('Wakes this session to fix failed checks, conflicts and comments.');
		await fireEvent.click(sw);
		expect(p.setAutoFix).toHaveBeenCalledWith(true);
	});

	it('greys Auto-fix out when it can’t push', async () => {
		render(PrBadge, { pr: pr({ ...row(), can_push: false }) });
		await fireEvent.click(screen.getByTestId('pr-badge'));
		const sw = screen.getByTestId('pr-auto-fix') as HTMLButtonElement;
		expect(sw.disabled).toBe(true);
		expect(sw.title).toBe('Auto-fix needs push access to this PR.');
	});

	it('lists what Auto-fix left waiting', async () => {
		const held: CodeSessionPr = {
			...row(),
			pending: [{ kind: 'conflict', head_sha: 'abc' }]
		};
		render(PrBadge, { pr: pr(held) });
		await fireEvent.click(screen.getByTestId('pr-badge'));
		screen.getByText('Waiting');
		await fireEvent.click(screen.getByText('Merge conflict'));
		expect(mocks.openInBrowser).toHaveBeenCalledWith(held.url);
		await tick();
	});
});
