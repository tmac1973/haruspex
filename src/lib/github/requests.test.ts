import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { McpServerConfig } from '#lib/ipc/gen/McpServerConfig.ts';
import { reply, toolError } from '#lib/home/github.fixtures.ts';
import {
	claimMarker,
	MARKER,
	parsePost,
	postMarker
} from '#lib/agent/jobs/types/github-requests/trigger.ts';
import {
	ADD_ISSUE_COMMENT,
	CREATE_PULL_REQUEST,
	GET_ME,
	ISSUE_COMMENTS,
	ISSUE_GET,
	LIST_ISSUES_PAGE_1,
	LIST_ISSUES_PAGE_2,
	LIST_PULL_REQUESTS,
	POST_NONCE,
	PR_EXISTS_ERROR,
	PULL_REQUEST_GET
} from './requests.fixtures';

const m = vi.hoisted(() => ({
	servers: [] as Partial<McpServerConfig>[],
	status: { type: 'Ready' } as { type: string },
	calls: [] as { name: string; arguments: Record<string, unknown> }[],
	answer: (() => null) as (name: string, args: Record<string, unknown>) => unknown
}));
vi.mock('@tauri-apps/api/core', () => ({
	invoke: async (_cmd: string, a: { name: string; arguments: Record<string, unknown> }) => {
		m.calls.push({ name: a.name, arguments: a.arguments });
		return m.answer(a.name, a.arguments);
	}
}));
vi.mock('#lib/stores/settings.ts', async (importOriginal) =>
	(await import('#lib/testing/settings.ts')).mockSettingsModule(importOriginal, {
		settings: () => ({ integrations: { mcp: { servers: m.servers } } })
	})
);
vi.mock('#lib/stores/mcpServers.svelte.ts', () => ({
	mcpState: () => ({ status: m.status })
}));

import {
	_resetForTests,
	changedIssues,
	commentId,
	commentsFrom,
	findPost,
	findPrForBranch,
	issueThread,
	openDraftPr,
	ownerLogin,
	postBody,
	postComment,
	pullNumberOf,
	pullRequestState
} from './requests';

const github = { id: 'gh', enabled: true, source: { kind: 'catalog', entryId: 'github' } };
const names = () => m.calls.map((c) => c.name);

beforeEach(() => {
	_resetForTests();
	m.servers = [github as Partial<McpServerConfig>];
	m.status = { type: 'Ready' };
	m.calls = [];
	m.answer = () => {
		throw new Error('unexpected call');
	};
});

describe('ownerLogin', () => {
	it('asks once while the server stays ready', async () => {
		m.answer = () => reply(GET_ME);
		expect(await ownerLogin()).toBe('octocat');
		expect(await ownerLogin()).toBe('octocat');
		expect(names()).toEqual(['get_me']);
	});

	it('asks again after the server restarts', async () => {
		m.answer = () => reply(GET_ME);
		await ownerLogin();
		m.status = { type: 'Stopped' };
		m.answer = () => toolError('server not running');
		await expect(ownerLogin()).rejects.toThrow('server not running');
		m.status = { type: 'Ready' };
		m.answer = () => reply({ ...GET_ME, login: 'other' });
		expect(await ownerLogin()).toBe('other');
	});
});

describe('changedIssues', () => {
	it('pages by cursor and stops at the first issue older than since', async () => {
		m.answer = (_n, args) => reply(args.after === 'c2' ? LIST_ISSUES_PAGE_2 : LIST_ISSUES_PAGE_1);
		const since = Date.parse('2026-11-02T09:00:00Z');
		const issues = await changedIssues('octocat/app', since);
		expect(issues.map((i) => i.number)).toEqual([42, 40, 37]);
		expect(issues[0]).toEqual({
			number: 42,
			title: 'Parser drops the last line',
			updatedAt: Date.parse('2026-11-02T11:00:00Z'),
			isPullRequest: false
		});
		expect(m.calls).toHaveLength(2);
		expect(m.calls[0].arguments).toMatchObject({
			owner: 'octocat',
			repo: 'app',
			state: 'OPEN',
			since: '2026-11-02T09:00:00.000Z',
			orderBy: 'UPDATED_AT',
			direction: 'DESC',
			perPage: 50
		});
		expect(m.calls[0].arguments).not.toHaveProperty('after');
		expect(m.calls[1].arguments.after).toBe('c2');
	});

	it('stops when there is no next page', async () => {
		m.answer = () =>
			reply({ ...LIST_ISSUES_PAGE_1, pageInfo: { hasNextPage: false, endCursor: 'c2' } });
		expect(await changedIssues('octocat/app', 0)).toHaveLength(2);
		expect(m.calls).toHaveLength(1);
	});
});

describe('comments', () => {
	it('reads the id, or takes it from the URL', () => {
		expect(commentId({ id: 7, html_url: 'x#issuecomment-8' })).toBe(7);
		expect(commentId({ html_url: 'https://github.com/o/r/issues/1#issuecomment-8' })).toBe(8);
		expect(commentId({ html_url: 'https://github.com/o/r/issues/1' })).toBeNull();
	});

	it('sorts oldest first and marks Haruspex comments', () => {
		const comments = commentsFrom([...ISSUE_COMMENTS].reverse());
		expect(comments.map((c) => c.id)).toEqual([3001, 3002, 3003]);
		expect(comments.map((c) => c.isHaruspex)).toEqual([false, false, true]);
		expect(comments[1]).toMatchObject({
			author: 'octocat',
			body: '/haruspex investigate\nStart with the line reader.',
			createdAt: Date.parse('2026-11-02T10:00:00Z'),
			url: 'https://github.com/octocat/app/issues/42#issuecomment-3002'
		});
	});

	it('reads a whole thread, paging the comments', async () => {
		const page1 = Array.from({ length: 100 }, (_, i) => ({
			...ISSUE_COMMENTS[0],
			id: 1000 + i,
			created_at: new Date(Date.UTC(2026, 9, 1, 0, i)).toISOString()
		}));
		m.answer = (_n, args) =>
			reply(args.method === 'get' ? ISSUE_GET : args.page === 1 ? page1 : ISSUE_COMMENTS);
		const thread = await issueThread('octocat/app', 42);
		expect(thread.issue).toEqual({
			number: 42,
			title: 'Parser drops the last line',
			body: 'When the file has no trailing newline, the last line is lost.',
			author: 'alice',
			labels: ['bug'],
			url: 'https://github.com/octocat/app/issues/42',
			state: 'open'
		});
		expect(thread.comments).toHaveLength(103);
		expect(m.calls.map((c) => c.arguments.page ?? c.arguments.method)).toEqual(['get', 1, 2]);
		expect(m.calls[1].arguments).toMatchObject({ issue_number: 42, perPage: 100 });
	});

	it('reads a thread from GitHub (sign in), which wraps the issue and the comments', async () => {
		m.answer = (_n, args) =>
			reply(
				args.method === 'get'
					? { issue: ISSUE_GET, method: 'get' }
					: { comments: ISSUE_COMMENTS, method: 'get_comments' }
			);
		const thread = await issueThread('octocat/app', 42);
		expect(thread.issue.title).toBe('Parser drops the last line');
		expect(thread.comments.map((c) => c.id)).toEqual([3001, 3002, 3003]);
	});
});

describe('postComment', () => {
	it('adds the markers and the header once', async () => {
		m.answer = () => reply(ADD_ISSUE_COMMENT);
		const posted = await postComment('octocat/app', 42, 'Findings…', POST_NONCE);
		expect(posted).toEqual({
			id: 3004,
			url: 'https://github.com/octocat/app/issues/42#issuecomment-3004'
		});
		const body = m.calls[0].arguments.body as string;
		expect(body).toBe(`${MARKER}\n${postMarker(POST_NONCE)}\n**Haruspex**\n\nFindings…`);
		expect(body.split(MARKER)).toHaveLength(2);
		expect(parsePost(body)).toBe(POST_NONCE);
		expect(m.calls[0].arguments).toMatchObject({ owner: 'octocat', repo: 'app', issue_number: 42 });
	});

	it('keeps a claim marker the caller passes', () => {
		const body = postBody(`${claimMarker(3002, 'n1')}\nPicked up.`, 'n1');
		expect(body.startsWith(`${MARKER}\n${postMarker('n1')}\n**Haruspex**\n\n`)).toBe(true);
		expect(body).toContain(claimMarker(3002, 'n1'));
	});

	it('finds its comment by nonce when the reply has no id', async () => {
		m.answer = (name) => reply(name === 'add_issue_comment' ? {} : ISSUE_COMMENTS);
		expect(await postComment('octocat/app', 42, 'Findings…', POST_NONCE)).toEqual({
			id: 3003,
			url: 'https://github.com/octocat/app/issues/42#issuecomment-3003'
		});
	});

	it('refuses a body GitHub would refuse', async () => {
		await expect(postComment('octocat/app', 42, 'x'.repeat(70_000), POST_NONCE)).rejects.toThrow(
			'GitHub takes'
		);
		expect(m.calls).toHaveLength(0);
	});

	it("throws with the server's text on a tool error", async () => {
		m.answer = () => toolError('failed to create comment: 403 Resource not accessible');
		await expect(postComment('octocat/app', 42, 'x', POST_NONCE)).rejects.toThrow(
			'failed to create comment: 403 Resource not accessible'
		);
	});
});

describe('findPost', () => {
	it('finds the comment with the nonce, or null', async () => {
		m.answer = () => reply(ISSUE_COMMENTS);
		expect((await findPost('octocat/app', 42, POST_NONCE))?.id).toBe(3003);
		expect(await findPost('octocat/app', 42, 'other')).toBeNull();
	});
});

describe('pull requests', () => {
	const pr = { head: 'haruspex/issue-42', base: 'main', title: 'Fix #42', body: 'Fixes #42' };

	it('opens a draft and reads its number from the URL', async () => {
		m.answer = () => reply(CREATE_PULL_REQUEST);
		expect(await openDraftPr('octocat/app', pr)).toEqual({
			number: 57,
			url: 'https://github.com/octocat/app/pull/57'
		});
		expect(m.calls[0].arguments).toEqual({
			owner: 'octocat',
			repo: 'app',
			...pr,
			draft: true,
			maintainer_can_modify: false
		});
	});

	it('returns the open one when the branch already has a PR', async () => {
		m.answer = (name) =>
			name === 'create_pull_request' ? toolError(PR_EXISTS_ERROR) : reply(LIST_PULL_REQUESTS);
		expect(await openDraftPr('octocat/app', pr)).toEqual({
			number: 57,
			url: 'https://github.com/octocat/app/pull/57'
		});
		expect(m.calls[1]).toEqual({
			name: 'list_pull_requests',
			arguments: {
				owner: 'octocat',
				repo: 'app',
				head: 'octocat:haruspex/issue-42',
				state: 'open',
				perPage: 10
			}
		});
	});

	it('finds a PR it opened by branch when the reply has no link', async () => {
		m.answer = (name) =>
			name === 'create_pull_request'
				? reply({ pull_request: { number: 57 } })
				: reply(LIST_PULL_REQUESTS);
		expect(await openDraftPr('octocat/app', pr)).toEqual({
			number: 57,
			url: 'https://github.com/octocat/app/pull/57'
		});
		expect(names()).toEqual(['create_pull_request', 'list_pull_requests']);

		m.answer = (name) => (name === 'create_pull_request' ? reply({}) : reply([]));
		await expect(openDraftPr('octocat/app', pr)).rejects.toThrow('did not say where it is');
	});

	it('throws other errors', async () => {
		m.answer = () => toolError('failed to create pull request: 422 No commits between');
		await expect(openDraftPr('octocat/app', pr)).rejects.toThrow('No commits between');
		expect(names()).toEqual(['create_pull_request']);
	});

	it('finds no PR for a branch with none', async () => {
		m.answer = () => reply([]);
		expect(await findPrForBranch('octocat/app', 'haruspex/issue-1')).toBeNull();
	});

	it('reads open, closed and merged', async () => {
		for (const [over, want] of [
			[{}, 'open'],
			[{ state: 'closed' }, 'closed'],
			[{ state: 'closed', merged: true }, 'merged']
		] as const) {
			m.answer = () => reply({ ...PULL_REQUEST_GET, ...over });
			expect(await pullRequestState('octocat/app', 57)).toBe(want);
		}
		expect(m.calls[0].arguments).toEqual({
			method: 'get',
			owner: 'octocat',
			repo: 'app',
			pullNumber: 57
		});
	});

	it('reads a number from a pull request URL', () => {
		expect(pullNumberOf('https://github.com/o/r/pull/57')).toBe(57);
		expect(pullNumberOf('https://github.com/o/r/pull/57/files')).toBe(57);
		expect(pullNumberOf('https://github.com/o/r/issues/57')).toBeNull();
	});
});
