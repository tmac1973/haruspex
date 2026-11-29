import { beforeEach, describe, expect, it, vi } from 'vitest';

const mocks = vi.hoisted(() => ({
	invoke: vi.fn(),
	listen: vi.fn(),
	server: null as { id: string; enabled: boolean } | null
}));
vi.mock('@tauri-apps/api/core', () => ({ invoke: mocks.invoke }));
vi.mock('@tauri-apps/api/event', () => ({ listen: mocks.listen }));
vi.mock('#lib/home/github.ts', () => ({ githubServer: () => mocks.server }));

import {
	SessionPr,
	autoMergeBlocked,
	autoMergeOn,
	badgeState,
	badgeTitle,
	failingChecks,
	isOpen,
	mcpServerId,
	resetPrListener,
	touchesPr,
	autoFixBlocked,
	waitingItems
} from './pr.svelte.ts';
import type { CodeSessionPr } from '#lib/ipc/gen/CodeSessionPr.ts';
import type { GitStatus } from '#lib/ipc/gen/GitStatus.ts';
import type { PrCheck } from '#lib/ipc/gen/PrCheck.ts';
import type { PrSnapshot } from '#lib/ipc/gen/PrSnapshot.ts';

function check(name: string, state: PrCheck['state']): PrCheck {
	return { name, state, required: false, run_id: 1, job_id: 2, url: `https://ci/${name}` };
}

function snapshot(over: Partial<PrSnapshot> = {}): PrSnapshot {
	return {
		pr: { repo: 'o/n', number: 7 },
		node_id: 'PR_x',
		url: 'https://github.com/o/n/pull/7',
		title: 'Fix date parsing',
		state: 'open',
		head_branch: 'feature',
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
	};
}

function row(snap: Partial<PrSnapshot> | null = {}): CodeSessionPr {
	return {
		session_id: 's1',
		repo: 'o/n',
		number: 7,
		url: 'https://github.com/o/n/pull/7',
		head_branch: 'feature',
		via: 'gh',
		mcp_server_id: null,
		login: 'me',
		can_push: true,
		auto_fix: false,
		auto_merge: false,
		snapshot: snap === null ? null : snapshot(snap),
		seen: {},
		pending: [],
		tries: {},
		quiet_since: null,
		next_poll_at: null,
		bound_at: '2026-11-28T12:00:00Z'
	};
}

function git(branch: string | null, defaultBranch = 'main'): GitStatus {
	return {
		repo_root: '/p',
		branch,
		head: 'abc',
		changed: 0,
		untracked: 0,
		linked_worktree: false,
		default_branch: defaultBranch
	};
}

/** Answers code_pr_* by name, recording calls. */
function route(answers: Record<string, unknown>) {
	mocks.invoke.mockImplementation(async (cmd: string) => answers[cmd] ?? null);
}

beforeEach(() => {
	mocks.invoke.mockReset();
	mocks.listen.mockReset();
	mocks.listen.mockResolvedValue(() => {});
	mocks.server = null;
	resetPrListener();
});

describe('touchesPr', () => {
	it('spots a push or a gh pr command', () => {
		expect(touchesPr('run_command', { command: 'git push -u origin feature' })).toBe(true);
		expect(touchesPr('run_command', { command: 'gh pr create --fill' })).toBe(true);
		expect(touchesPr('run_command', { command: 'cd x && git  push' })).toBe(true);
	});

	it('ignores anything else', () => {
		expect(touchesPr('run_command', { command: 'git status' })).toBe(false);
		expect(touchesPr('run_command', { command: 'git pushd' })).toBe(false);
		expect(touchesPr('run_command', {})).toBe(false);
		expect(touchesPr('fs_write', { command: 'git push' })).toBe(false);
	});
});

describe('badgeState', () => {
	it('puts the worst state first', () => {
		expect(badgeState(row(null))).toBe('pending');
		expect(badgeState(row({ checks: [] }))).toBe('pending');
		expect(badgeState(row({ checks: [check('a', 'pending')] }))).toBe('pending');
		expect(badgeState(row({ checks: [check('a', 'success')] }))).toBe('passed');
		expect(badgeState(row({ checks: [check('a', 'success'), check('b', 'pending')] }))).toBe(
			'pending'
		);
		expect(badgeState(row({ checks: [check('a', 'failure'), check('b', 'pending')] }))).toBe(
			'failed'
		);
		expect(badgeState(row({ mergeable: 'conflicting', checks: [check('a', 'failure')] }))).toBe(
			'conflict'
		);
		expect(badgeState(row({ state: 'merged', mergeable: 'conflicting' }))).toBe('merged');
		expect(badgeState(row({ state: 'closed' }))).toBe('closed');
	});

	it('lists failing checks', () => {
		const r = row({ checks: [check('a', 'failure'), check('b', 'success')] });
		expect(failingChecks(r).map((c) => c.name)).toEqual(['a']);
		expect(failingChecks(row(null))).toEqual([]);
	});
});

describe('badgeTitle', () => {
	it('names the PR, its state, the backend and any error', () => {
		const title = badgeTitle(row({ checks: [check('a', 'failure')] }), 'gh took too long.');
		const lines = title.split('\n');
		expect(lines[0]).toBe('Fix date parsing');
		expect(lines[1]).toBe('Checks failed');
		expect(lines[2]).toBe('Checked via gh');
		expect(lines[3]).toMatch(/^Last checked /);
		expect(lines[4]).toBe('gh took too long.');
		const viaMcp = { ...row(), via: 'mcp' as const };
		expect(badgeTitle(viaMcp, null)).toContain('Checked via the GitHub MCP server');
	});
});

describe('auto-merge', () => {
	it('reads what GitHub says', () => {
		expect(autoMergeOn(row({ auto_merge_enabled: true }))).toBe(true);
		expect(autoMergeOn(row())).toBe(false);
		expect(autoMergeOn({ ...row(null), auto_merge: true })).toBe(true);
		expect(autoMergeOn(row({ merge_queue_base: true, is_merge_queue: true }))).toBe(true);
		expect(autoMergeOn(row({ merge_queue_base: true }))).toBe(false);
	});

	it('needs gh', () => {
		expect(autoMergeBlocked(row())).toBe(null);
		expect(autoMergeBlocked({ ...row(), via: 'mcp' })).toBe('Auto-merge needs gh signed in.');
	});

	it('switches through Rust', async () => {
		route({ code_pr_set_auto_merge: row({ auto_merge_enabled: true }) });
		const pr = new SessionPr('s1');
		await pr.setAutoMerge(true);
		expect(mocks.invoke).toHaveBeenCalledWith('code_pr_set_auto_merge', {
			sessionId: 's1',
			enabled: true
		});
		expect(pr.row && autoMergeOn(pr.row)).toBe(true);
	});
});

describe('Auto-fix', () => {
	it('needs push access', () => {
		expect(autoFixBlocked(row())).toBe(null);
		expect(autoFixBlocked({ ...row(), can_push: false })).toBe(
			'Auto-fix needs push access to this PR.'
		);
	});

	it('lists what it left waiting once it is off', () => {
		const held: CodeSessionPr = {
			...row(),
			pending: [
				{
					kind: 'checks_failed',
					head_sha: 'a',
					checks: [
						{ name: 'ci', state: 'failure', required: true, run_id: 1, job_id: 2, url: 'u-ci' }
					]
				},
				{ kind: 'conflict', head_sha: 'a' }
			]
		};
		expect(waitingItems(held)).toEqual([
			{ label: 'ci', url: 'u-ci' },
			{ label: 'Merge conflict', url: held.url }
		]);
		expect(waitingItems({ ...held, auto_fix: true })).toEqual([]);
	});

	it('switches, takes and reads logs through Rust', async () => {
		route({
			code_pr_set_auto_fix: { ...row(), auto_fix: true },
			code_pr_take_pending: { kind: 'nothing' },
			code_pr_failed_logs: []
		});
		const pr = new SessionPr('s1');
		await pr.setAutoFix(true);
		expect(pr.row?.auto_fix).toBe(true);
		expect(await pr.takePending(4)).toEqual({ kind: 'nothing' });
		expect(mocks.invoke).toHaveBeenCalledWith('code_pr_take_pending', {
			sessionId: 's1',
			maxTries: 4
		});
		await pr.failedLogs([]);
		expect(mocks.invoke).toHaveBeenCalledWith('code_pr_failed_logs', {
			sessionId: 's1',
			checks: []
		});
	});
});

describe('isOpen', () => {
	it('is open or unread', () => {
		expect(isOpen(null)).toBe(false);
		expect(isOpen(row(null))).toBe(true);
		expect(isOpen(row())).toBe(true);
		expect(isOpen(row({ state: 'merged' }))).toBe(false);
	});
});

describe('mcpServerId', () => {
	it('is the GitHub server only while it is on', () => {
		expect(mcpServerId()).toBe(null);
		mocks.server = { id: 'gh-1', enabled: false };
		expect(mcpServerId()).toBe(null);
		mocks.server = { id: 'gh-1', enabled: true };
		expect(mcpServerId()).toBe('gh-1');
	});
});

describe('SessionPr.afterTurn', () => {
	it('skips the default branch and a detached head', async () => {
		const pr = new SessionPr('s1');
		await pr.afterTurn(git('main'), false);
		await pr.afterTurn(git(null), false);
		await pr.afterTurn(null, false);
		expect(mocks.invoke).not.toHaveBeenCalled();
	});

	it('looks up the branch when no PR is bound', async () => {
		mocks.server = { id: 'gh-1', enabled: true };
		route({ code_pr_find: row() });
		const pr = new SessionPr('s1');
		await pr.afterTurn(git('feature'), false);
		expect(mocks.invoke).toHaveBeenCalledWith('code_pr_find', {
			sessionId: 's1',
			branch: 'feature',
			mcpServerId: 'gh-1'
		});
		expect(pr.row?.number).toBe(7);
	});

	it('keeps a bound open PR, even on another branch', async () => {
		const pr = new SessionPr('s1');
		pr.row = row();
		await pr.afterTurn(git('another'), false);
		expect(mocks.invoke).not.toHaveBeenCalled();
	});

	it('looks again once the bound PR merged', async () => {
		route({ code_pr_find: null });
		const pr = new SessionPr('s1');
		pr.row = row({ state: 'merged' });
		await pr.afterTurn(git('next'), false);
		expect(mocks.invoke).toHaveBeenCalledWith('code_pr_find', expect.anything());
	});

	it('asks the watcher to look after a push', async () => {
		const pr = new SessionPr('s1');
		pr.row = row();
		await pr.afterTurn(git('feature'), true);
		expect(mocks.invoke).toHaveBeenCalledWith('code_pr_poll_now', { sessionId: 's1' });
	});

	it('keeps quiet when the lookup fails', async () => {
		mocks.invoke.mockRejectedValue('gh is not signed in');
		const pr = new SessionPr('s1');
		await expect(pr.afterTurn(git('feature'), true)).resolves.toBeUndefined();
		expect(pr.row).toBe(null);
	});
});

describe('SessionPr', () => {
	it('loads its row', async () => {
		route({ code_pr_get: row() });
		const pr = new SessionPr('s1');
		await pr.load();
		expect(mocks.invoke).toHaveBeenCalledWith('code_pr_get', { sessionId: 's1' });
		expect(pr.row?.number).toBe(7);
	});

	it('links a trimmed URL, and unlinks', async () => {
		route({ code_pr_link: row() });
		const pr = new SessionPr('s1');
		pr.error = 'old';
		await pr.link('  https://github.com/o/n/pull/7 ');
		expect(mocks.invoke).toHaveBeenCalledWith('code_pr_link', {
			sessionId: 's1',
			url: 'https://github.com/o/n/pull/7',
			mcpServerId: null
		});
		expect(pr.row?.number).toBe(7);
		expect(pr.error).toBe(null);
		await pr.unlink();
		expect(mocks.invoke).toHaveBeenCalledWith('code_pr_unlink', { sessionId: 's1' });
		expect(pr.row).toBe(null);
	});

	it('passes a refusal on to Link PR…', async () => {
		mocks.invoke.mockRejectedValue('That PR is in another repository.');
		const pr = new SessionPr('s1');
		await expect(pr.link('https://github.com/x/y/pull/1')).rejects.toBe(
			'That PR is in another repository.'
		);
	});

	it('takes the watcher’s changes for its own session only', async () => {
		const a = new SessionPr('s1');
		const b = new SessionPr('s2');
		expect(mocks.listen).toHaveBeenCalledTimes(1);
		const [event, handler] = mocks.listen.mock.calls[0];
		expect(event).toBe('code-pr-changed');
		const changed = { ...row({ checks: [check('a', 'failure')] }) };
		handler({ payload: { sessionId: 's1', row: changed, error: 'gh took too long.' } });
		expect(a.row).toEqual(changed);
		expect(a.error).toBe('gh took too long.');
		expect(b.row).toBe(null);

		a.dispose();
		handler({ payload: { sessionId: 's1', row: row(), error: null } });
		expect(a.error).toBe('gh took too long.');
	});
});
