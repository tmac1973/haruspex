/**
 * GitHub reads and writes for the GitHub requests job: who the token owner
 * is, which open issues changed, an issue's thread, posting a comment, and
 * opening and reading a draft pull request. Model-free: it calls the
 * catalog's GitHub MCP server directly, as Home's GitHub card does
 * (`home/github.ts`). Tool names, arguments and reply shapes are
 * github-mcp-server v1.12.0's; `requests.fixtures.ts` holds them.
 *
 * Every function throws on a tool error. Callers map errors to request
 * reasons.
 */
import { callGitHubTool, commentsOf, githubServer, issueOf } from '#lib/home/github.ts';
import { errMessage } from '#lib/utils/error.ts';
import { MAX_BODY_CHARS } from '#lib/github/issues.ts';
import { mcpState } from '#lib/stores/mcpServers.svelte.ts';
import {
	isHaruspexComment,
	MARKER,
	parsePost,
	postMarker
} from '#lib/agent/jobs/types/github-requests/trigger.ts';

// ── Replies (v1.12.0) ───────────────────────────────────────────────────

interface MinimalUser {
	login?: string;
}

/** `list_issues`: GraphQL, so issues only (never pull requests), paged by cursor. */
interface ListIssuesReply {
	issues?: { number: number; title: string; updated_at?: string }[];
	pageInfo?: { hasNextPage?: boolean; endCursor?: string };
}

/** `issue_read` `get`. */
interface IssueReply {
	number: number;
	title: string;
	body?: string;
	state?: string;
	html_url?: string;
	user?: MinimalUser;
	labels?: string[];
}

/** `issue_read` `get_comments`, oldest first, once `commentsOf` unwraps it. */
type CommentsReply = {
	id?: number;
	body?: string;
	html_url?: string;
	user?: MinimalUser;
	created_at?: string;
	updated_at?: string;
}[];

/** `add_issue_comment` and `create_pull_request`: `id` is a string; a PR's is its database id. */
interface CreatedReply {
	id?: string;
	url?: string;
}

/** `list_pull_requests` (an array) and `pull_request_read` `get`. */
interface PullReply {
	number: number;
	html_url?: string;
	state?: string;
	merged?: boolean;
}

async function call<T>(name: string, args: Record<string, unknown>): Promise<T> {
	return JSON.parse(await callGitHubTool(name, args)) as T;
}

function split(repo: string): { owner: string; repo: string } {
	const [owner, name] = repo.split('/');
	return { owner, repo: name };
}

/** ms since the epoch from an RFC 3339 time; 0 when it is missing. */
function ms(time: string | undefined): number {
	const t = Date.parse(time ?? '');
	return Number.isNaN(t) ? 0 : t;
}

// ── The token owner ─────────────────────────────────────────────────────

// Bookkeeping, never rendered: kept while the server stays in the same Ready
// state, so a restart (perhaps with another token) reads it again.
let owner: { login: string; status: unknown } | null = null;

/** The GitHub token owner's login. */
export async function ownerLogin(): Promise<string> {
	const server = githubServer();
	const status = server ? mcpState(server.id).status : null;
	if (status?.type !== 'Ready') owner = null;
	else if (owner && owner.status === status) return owner.login;
	const { login } = await call<{ login?: string }>('get_me', {});
	if (!login) throw new Error('GitHub did not say who the token belongs to.');
	owner = status?.type === 'Ready' ? { login, status } : null;
	return login;
}

// ── Issues and comments ─────────────────────────────────────────────────

export interface ChangedIssue {
	number: number;
	title: string;
	updatedAt: number;
	/** Always false: `list_issues` returns issues only. Kept for triage. */
	isPullRequest: boolean;
}

const ISSUE_PAGE = 50;
const ISSUE_PAGES = 20;

/** The repo's open issues updated at or after `since` (ms), newest first. */
export async function changedIssues(repo: string, since: number): Promise<ChangedIssue[]> {
	const out: ChangedIssue[] = [];
	let after: string | undefined;
	for (let page = 0; page < ISSUE_PAGES; page++) {
		const reply = await call<ListIssuesReply>('list_issues', {
			...split(repo),
			state: 'OPEN',
			since: new Date(since).toISOString(),
			orderBy: 'UPDATED_AT',
			direction: 'DESC',
			perPage: ISSUE_PAGE,
			...(after ? { after } : {})
		});
		let older = false;
		for (const i of reply.issues ?? []) {
			const updatedAt = ms(i.updated_at);
			if (updatedAt < since) {
				older = true;
				break;
			}
			out.push({ number: i.number, title: i.title, updatedAt, isPullRequest: false });
		}
		after = reply.pageInfo?.endCursor;
		if (older || !reply.pageInfo?.hasNextPage || !after) break;
	}
	return out;
}

export interface ThreadComment {
	id: number;
	author: string;
	body: string;
	createdAt: number;
	updatedAt: number;
	url: string;
	/** One of Haruspex's own comments (it carries a `<!-- haruspex` marker). */
	isHaruspex: boolean;
}

export interface IssueThread {
	issue: {
		number: number;
		title: string;
		body: string;
		author: string;
		labels: string[];
		url: string;
		state: string;
	};
	/** Oldest first. */
	comments: ThreadComment[];
}

/** A comment's numeric id: `id`, or the `#issuecomment-<id>` in its URL. Exported for the tests. */
export function commentId(c: { id?: number; html_url?: string }): number | null {
	if (typeof c.id === 'number' && c.id > 0) return c.id;
	const m = /#issuecomment-(\d+)$/.exec(c.html_url ?? '');
	return m ? Number(m[1]) : null;
}

/** Comments from a `get_comments` reply; ones with no id are dropped. Exported for the tests. */
export function commentsFrom(reply: CommentsReply): ThreadComment[] {
	const out: ThreadComment[] = [];
	for (const c of reply) {
		const id = commentId(c);
		if (id === null) continue;
		const body = c.body ?? '';
		const createdAt = ms(c.created_at);
		out.push({
			id,
			author: c.user?.login ?? '',
			body,
			createdAt,
			updatedAt: ms(c.updated_at) || createdAt,
			url: c.html_url ?? '',
			isHaruspex: isHaruspexComment(body)
		});
	}
	return out.sort((a, b) => a.createdAt - b.createdAt || a.id - b.id);
}

const COMMENT_PAGE = 100;
const COMMENT_PAGES = 30;

async function allComments(repo: string, number: number): Promise<ThreadComment[]> {
	const raw: CommentsReply = [];
	for (let page = 1; page <= COMMENT_PAGES; page++) {
		const reply = commentsOf<CommentsReply[number]>(
			await call<unknown>('issue_read', {
				method: 'get_comments',
				...split(repo),
				issue_number: number,
				page,
				perPage: COMMENT_PAGE
			})
		);
		raw.push(...reply);
		if (reply.length < COMMENT_PAGE) break;
	}
	return commentsFrom(raw);
}

/** An issue and every comment on it. */
export async function issueThread(repo: string, number: number): Promise<IssueThread> {
	const issue = issueOf<IssueReply>(
		await call<unknown>('issue_read', {
			method: 'get',
			...split(repo),
			issue_number: number
		})
	);
	return {
		issue: {
			number: issue.number,
			title: issue.title,
			body: issue.body ?? '',
			author: issue.user?.login ?? '',
			labels: issue.labels ?? [],
			url: issue.html_url ?? `https://github.com/${repo}/issues/${number}`,
			state: issue.state ?? ''
		},
		comments: await allComments(repo, number)
	};
}

// ── Posting ─────────────────────────────────────────────────────────────

/** What every Haruspex comment starts with. Exported for the tests. */
export function postBody(body: string, nonce: string): string {
	return `${MARKER}\n${postMarker(nonce)}\n**Haruspex**\n\n${body}`;
}

/**
 * Post a comment. The caller makes and stores `nonce` first, so a retry can
 * ask `findPost` whether this one landed. Claim comments pass their own
 * `claimMarker` in `body`.
 */
export async function postComment(
	repo: string,
	number: number,
	body: string,
	nonce: string
): Promise<{ id: number; url: string }> {
	const full = postBody(body, nonce);
	if (full.length > MAX_BODY_CHARS) {
		throw new Error(`The comment is ${full.length} characters; GitHub takes ${MAX_BODY_CHARS}.`);
	}
	const reply = await call<CreatedReply>('add_issue_comment', {
		...split(repo),
		issue_number: number,
		body: full
	});
	const id = Number(reply.id);
	if (Number.isSafeInteger(id) && id > 0 && reply.url) return { id, url: reply.url };
	const found = await findPost(repo, number, nonce);
	if (!found) throw new Error('GitHub took the comment but did not say where it is.');
	return { id: found.id, url: found.url };
}

/** The comment on the issue that carries this post nonce, or null. */
export async function findPost(
	repo: string,
	number: number,
	nonce: string
): Promise<ThreadComment | null> {
	return (await allComments(repo, number)).find((c) => parsePost(c.body) === nonce) ?? null;
}

// ── Pull requests ───────────────────────────────────────────────────────

export interface PullRef {
	number: number;
	url: string;
}

/** A PR's number from its URL. Exported for the tests. */
export function pullNumberOf(url: string): number | null {
	const m = /\/pull\/(\d+)(?:[/?#]|$)/.exec(url);
	return m ? Number(m[1]) : null;
}

/**
 * Open a draft pull request from `head` (a branch in `repo`) into `base`.
 * When one for that branch is already open, returns that one.
 */
export async function openDraftPr(
	repo: string,
	pr: { head: string; base: string; title: string; body: string }
): Promise<PullRef> {
	let reply: CreatedReply;
	try {
		reply = await call<CreatedReply>('create_pull_request', {
			...split(repo),
			title: pr.title,
			body: pr.body,
			head: pr.head,
			base: pr.base,
			draft: true,
			maintainer_can_modify: false
		});
	} catch (e) {
		if (!/already exists/i.test(errMessage(e))) throw e;
		const open = await findPrForBranch(repo, pr.head);
		if (!open) throw e;
		return open;
	}
	const number = pullNumberOf(reply.url ?? '');
	if (number === null || !reply.url) {
		// A server whose reply is shaped differently (GitHub's hosted one is
		// newer than the pinned v1.12.0) still opened it: find it by branch.
		const opened = await findPrForBranch(repo, pr.head);
		if (opened) return opened;
		throw new Error('GitHub opened the pull request but did not say where it is.');
	}
	return { number, url: reply.url };
}

/** The open pull request whose head is `branch` in `repo`, or null. */
export async function findPrForBranch(repo: string, branch: string): Promise<PullRef | null> {
	const { owner, repo: name } = split(repo);
	const pulls = await call<PullReply[]>('list_pull_requests', {
		owner,
		repo: name,
		head: `${owner}:${branch}`,
		state: 'open',
		perPage: 10
	});
	const first = pulls.find((p) => p.html_url);
	return first?.html_url ? { number: first.number, url: first.html_url } : null;
}

export type PullState = 'open' | 'closed' | 'merged';

export async function pullRequestState(repo: string, number: number): Promise<PullState> {
	const pr = await call<PullReply>('pull_request_read', {
		method: 'get',
		...split(repo),
		pullNumber: number
	});
	if (pr.merged) return 'merged';
	return pr.state === 'closed' ? 'closed' : 'open';
}

export function _resetForTests(): void {
	owner = null;
}
