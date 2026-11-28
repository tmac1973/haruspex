/**
 * Replies of the GitHub MCP server's tools that `requests.ts` calls, in the
 * shapes its source at v1.12.0 writes them (`pkg/github/minimal_types.go`,
 * `issues.go`, `pullrequests.go`): one text content holding compact JSON.
 * Written from that source, not recorded, so they hold no one's real data.
 * Notes from the source:
 * - comment bodies pass through `sanitize.Content`, which drops only
 *   invisible characters, so `<!-- haruspex -->` markers come back intact;
 * - `add_issue_comment` and `create_pull_request` give `id` as a string, and
 *   a pull request's is its database id, not its number;
 * - `list_issues` is GraphQL `repository.issues`, which has no pull requests.
 */
import { MARKER, postMarker } from '#lib/agent/jobs/types/github-requests/trigger.ts';

export const GET_ME = { login: 'octocat', id: 583231, profile_url: 'https://github.com/octocat' };

/** `list_issues`, page 1 of 2: newest first. */
export const LIST_ISSUES_PAGE_1 = {
	issues: [
		{
			number: 42,
			title: 'Parser drops the last line',
			body: 'Steps…',
			state: 'OPEN',
			user: { login: 'alice' },
			labels: ['bug'],
			assignees: [],
			comments: 3,
			created_at: '2026-11-01T09:00:00Z',
			updated_at: '2026-11-02T11:00:00Z'
		},
		{
			number: 40,
			title: 'Docs typo',
			state: 'OPEN',
			user: { login: 'bob' },
			assignees: [],
			created_at: '2026-10-30T09:00:00Z',
			updated_at: '2026-11-02T10:00:00Z'
		}
	],
	totalCount: 4,
	pageInfo: { hasNextPage: true, hasPreviousPage: false, startCursor: 'c1', endCursor: 'c2' }
};

/** `list_issues`, page 2: the second issue is older than the poll's `since`. */
export const LIST_ISSUES_PAGE_2 = {
	issues: [
		{
			number: 37,
			title: 'Crash on start',
			state: 'OPEN',
			user: { login: 'carol' },
			assignees: [],
			created_at: '2026-10-20T09:00:00Z',
			updated_at: '2026-11-02T09:30:00Z'
		},
		{
			number: 12,
			title: 'Old idea',
			state: 'OPEN',
			user: { login: 'dave' },
			assignees: [],
			created_at: '2026-01-01T09:00:00Z',
			updated_at: '2026-10-01T09:00:00Z'
		}
	],
	totalCount: 4,
	pageInfo: { hasNextPage: true, hasPreviousPage: true, startCursor: 'c3', endCursor: 'c4' }
};

/** `issue_read` `get`: a MinimalIssue. */
export const ISSUE_GET = {
	number: 42,
	title: 'Parser drops the last line',
	body: 'When the file has no trailing newline, the last line is lost.',
	state: 'open',
	html_url: 'https://github.com/octocat/app/issues/42',
	user: { login: 'alice', id: 1, profile_url: 'https://github.com/alice', avatar_url: 'x' },
	author_association: 'NONE',
	labels: ['bug'],
	assignees: [],
	comments: 3,
	created_at: '2026-11-01T09:00:00Z',
	updated_at: '2026-11-02T11:00:00Z'
};

export const POST_NONCE = '5f0c1c9e-3f53-4c43-9f6b-0d8f3f0a2b11';

/** `issue_read` `get_comments`: MinimalIssueComments, oldest first. */
export const ISSUE_COMMENTS = [
	{
		id: 3001,
		body: 'Same here on 0.2.25.',
		html_url: 'https://github.com/octocat/app/issues/42#issuecomment-3001',
		user: { login: 'bob', id: 2, profile_url: 'https://github.com/bob', avatar_url: 'x' },
		author_association: 'NONE',
		created_at: '2026-11-01T10:00:00Z',
		updated_at: '2026-11-01T10:00:00Z'
	},
	{
		id: 3002,
		body: '/haruspex investigate\nStart with the line reader.',
		html_url: 'https://github.com/octocat/app/issues/42#issuecomment-3002',
		user: { login: 'octocat', id: 583231, profile_url: 'https://github.com/octocat' },
		author_association: 'OWNER',
		created_at: '2026-11-02T10:00:00Z',
		updated_at: '2026-11-02T10:00:00Z'
	},
	{
		id: 3003,
		body: `${MARKER}\n${postMarker(POST_NONCE)}\n**Haruspex**\n\nFindings…`,
		html_url: 'https://github.com/octocat/app/issues/42#issuecomment-3003',
		user: { login: 'octocat', id: 583231, profile_url: 'https://github.com/octocat' },
		author_association: 'OWNER',
		created_at: '2026-11-02T11:00:00Z',
		updated_at: '2026-11-02T11:00:00Z'
	}
];

/** `add_issue_comment` with a body: a MinimalResponse, `id` a string. */
export const ADD_ISSUE_COMMENT = {
	id: '3004',
	url: 'https://github.com/octocat/app/issues/42#issuecomment-3004'
};

/** `create_pull_request`: a MinimalResponse whose `id` is the PR's database id. */
export const CREATE_PULL_REQUEST = {
	id: '2147483999',
	url: 'https://github.com/octocat/app/pull/57'
};

/** `create_pull_request` when the branch already has an open one (a 422). */
export const PR_EXISTS_ERROR =
	'failed to create pull request: 422 Validation Failed [{Resource:PullRequest Field: Code:custom Message:A pull request already exists for octocat:haruspex/issue-42.}]';

/** `pull_request_read` `get`: a MinimalPullRequest. */
export const PULL_REQUEST_GET = {
	number: 57,
	title: 'Fix #42: Parser drops the last line',
	body: 'Fixes #42',
	state: 'open',
	draft: true,
	merged: false,
	html_url: 'https://github.com/octocat/app/pull/57',
	user: { login: 'octocat' },
	head: { ref: 'haruspex/issue-42', sha: 'abc', repo: { full_name: 'octocat/app' } },
	base: { ref: 'main', sha: 'def', repo: { full_name: 'octocat/app' } },
	created_at: '2026-11-02T12:00:00Z',
	updated_at: '2026-11-02T12:00:00Z'
};

/** `list_pull_requests`: an array of MinimalPullRequests. */
export const LIST_PULL_REQUESTS = [PULL_REQUEST_GET];
