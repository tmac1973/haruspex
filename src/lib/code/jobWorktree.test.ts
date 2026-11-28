import { beforeEach, describe, expect, it, vi } from 'vitest';

const invoke = vi.fn();
vi.mock('@tauri-apps/api/core', () => ({ invoke: (...a: unknown[]) => invoke(...a) }));

const { branchJobWorktree, createJobWorktree, jobWorktreeKey, removeJobWorktree } =
	await import('./jobWorktree.ts');

beforeEach(() => invoke.mockReset());

describe('jobWorktreeKey', () => {
	it('joins the repo name, issue and request id', () => {
		expect(jobWorktreeKey('haruspex', 7, 12)).toBe('haruspex-7-12');
	});

	it('makes the repo name folder-safe', () => {
		expect(jobWorktreeKey('My Repo!', 1, 2)).toBe('my-repo-1-2');
		expect(jobWorktreeKey('.dotfiles', 1, 2)).toBe('dotfiles-1-2');
		expect(jobWorktreeKey('../..', 1, 2)).toBe('repo-1-2');
		expect(jobWorktreeKey('a'.repeat(80), 1, 2)).toBe(`${'a'.repeat(60)}-1-2`);
	});
});

describe('job worktree commands', () => {
	it('passes its arguments by name', async () => {
		invoke.mockResolvedValue(undefined);
		await createJobWorktree('/repo', 'haruspex-7-12');
		await branchJobWorktree('/wt', 'haruspex/issue-7', 'origin/main');
		await removeJobWorktree('/wt', 'Ubuntu');
		expect(invoke.mock.calls).toEqual([
			['job_worktree_create', { checkout: '/repo', key: 'haruspex-7-12', wslDistro: null }],
			[
				'job_worktree_branch',
				{ path: '/wt', branch: 'haruspex/issue-7', from: 'origin/main', wslDistro: null }
			],
			['job_worktree_remove', { path: '/wt', wslDistro: 'Ubuntu' }]
		]);
	});
});
