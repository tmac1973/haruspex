/**
 * One GitHub requests run's state, and the small steps every stage shares:
 * writing a row, failing it, and dropping its worktree.
 */
import type { JobRunContext } from '#lib/agent/jobs/types/types.ts';
import { errMessage } from '#lib/utils/error.ts';
import { postComment } from '#lib/github/requests.ts';
import { removeJobWorktree } from '#lib/code/jobWorktree.ts';
import {
	updateGitHubRequest,
	type GitHubRequestPatch,
	type GitHubRequestReason,
	type GitHubRequestRow,
	type GitHubRequestState
} from '#lib/stores/githubRequests.ts';
import type { GitHubRequestsConfig } from '#lib/agent/jobs/types/github-requests/config.ts';

/** The run's steps. */
export const CHECK = 0;
export const WORK = 1;
/** The longest error text a "Couldn't finish" comment quotes. */
const FAILURE_CHARS = 200;

/** One posted request, for the Home card's "notify on new items". */
export interface PostedItem {
	id: string;
	title: string;
	url: string;
}

export interface RunCounts {
	posted: number;
	failed: number;
	ignored: number;
}

/** One run's state, passed to each part of it. */
export interface Run {
	ctx: JobRunContext;
	config: GitHubRequestsConfig;
	owner: string;
	host: string;
	counts: RunCounts;
	items: PostedItem[];
	checkLog: string[];
	workLog: string[];
}

export function throwIfAborted(run: Run): void {
	if (run.ctx.abort.signal.aborted) throw new DOMException('Run cancelled', 'AbortError');
}

export function nonce(): string {
	return crypto.randomUUID();
}

export function label(row: { repo: string; issueNumber: number }): string {
	return `${row.repo}#${row.issueNumber}`;
}

/** The first line of an error, cut short, for a comment. */
export function shortError(message: string): string {
	const line = message.split('\n')[0].trim() || 'unknown error';
	return line.length > FAILURE_CHARS ? `${line.slice(0, FAILURE_CHARS - 1)}…` : line;
}

/** Write `patch` and return the row as it now is. */
export async function patch(
	row: GitHubRequestRow,
	p: GitHubRequestPatch
): Promise<GitHubRequestRow> {
	await updateGitHubRequest(row.id, p);
	const next = { ...row } as Record<string, unknown>;
	for (const [k, v] of Object.entries(p)) next[k] = v === '' ? null : v;
	return next as unknown as GitHubRequestRow;
}

export async function setState(
	row: GitHubRequestRow,
	state: GitHubRequestState,
	extra: GitHubRequestPatch = {}
): Promise<GitHubRequestRow> {
	return patch(row, { ...extra, state });
}

/** A failed row, counted and logged. */
export async function fail(
	run: Run,
	row: GitHubRequestRow,
	reason: GitHubRequestReason,
	why: string
) {
	await setState(row, 'failed', { reason });
	run.counts.failed++;
	run.workLog.push(`- ${label(row)}: failed (${why}).`);
}

/** Remove a request's worktree, logging rather than failing. */
export async function dropWorktree(row: GitHubRequestRow): Promise<GitHubRequestRow> {
	if (!row.worktree) return row;
	try {
		await removeJobWorktree(row.worktree);
	} catch (e) {
		console.warn('github_requests: worktree removal failed', errMessage(e));
	}
	return patch(row, { worktree: '' });
}

/** Tell the issue the request couldn't be finished. Best effort: the row fails either way. */
export async function postFailure(run: Run, row: GitHubRequestRow, message: string): Promise<void> {
	try {
		await postComment(
			row.repo,
			row.issueNumber,
			`Couldn't finish: ${shortError(message)}`,
			nonce()
		);
	} catch (e) {
		run.workLog.push(`- ${label(row)}: couldn't post the failure note (${errMessage(e)}).`);
	}
}
