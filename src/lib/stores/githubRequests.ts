/**
 * GitHub requests' record: typed wrappers over the `db_github_requests_*` and
 * `db_github_request_cursor_*` commands. They throw on failure rather than
 * fall back, because the job must stop, not act on a trigger twice, when it
 * can't read what it has seen.
 */
import { callRpc } from '#lib/ipc/transport.ts';
import type { GitHubRequestPatch } from '#lib/ipc/gen/GitHubRequestPatch.ts';
import type { GitHubRequestPruned } from '#lib/ipc/gen/GitHubRequestPruned.ts';
import type { GitHubRequestRow } from '#lib/ipc/gen/GitHubRequestRow.ts';
import type { NewGitHubRequest } from '#lib/ipc/gen/NewGitHubRequest.ts';

export type { GitHubRequestPatch, GitHubRequestPruned, GitHubRequestRow, NewGitHubRequest };

export type GitHubRequestState =
	| 'queued'
	| 'claiming'
	| 'investigating'
	| 'planning_fix'
	| 'fixing'
	| 'verifying'
	| 'pushing'
	| 'posting'
	| 'posted'
	| 'pr_opened'
	| 'failed'
	| 'ignored';

export type GitHubRequestReason =
	| 'not_owner'
	| 'before_job'
	| 'repo_not_listed'
	| 'edited'
	| 'is_pull_request'
	| 'unknown_verb'
	| 'fix_unsupported'
	| 'issue_busy'
	| 'daily_limit'
	| 'claimed_elsewhere'
	| 'worktree_failed'
	| 'run_failed'
	| 'verify_failed'
	| 'push_failed'
	| 'pr_failed'
	| 'post_failed';

/** One row by id, or null. */
export function getGitHubRequest(id: number): Promise<GitHubRequestRow | null> {
	return callRpc<GitHubRequestRow | null>('db_github_requests_get', { id });
}

/** Record a trigger; the new row's id, or null when the job already had that comment. */
export function insertGitHubRequest(row: NewGitHubRequest): Promise<number | null> {
	return callRpc<number | null>('db_github_requests_insert', { row });
}

/** Change the fields given; `''` clears a text field. */
export function updateGitHubRequest(id: number, patch: GitHubRequestPatch): Promise<void> {
	return callRpc<void>('db_github_requests_update', { id, patch });
}

/** The job's latest rows, newest first. */
export function listGitHubRequests(jobId: number, limit: number): Promise<GitHubRequestRow[]> {
	return callRpc<GitHubRequestRow[]>('db_github_requests_list', { jobId, limit });
}

/** The job's unfinished rows, queued ones included, oldest first. */
export function openGitHubRequests(jobId: number): Promise<GitHubRequestRow[]> {
	return callRpc<GitHubRequestRow[]>('db_github_requests_open', { jobId });
}

/** Every row of one issue, oldest first. */
export function gitHubIssueRequests(
	jobId: number,
	repo: string,
	issueNumber: number
): Promise<GitHubRequestRow[]> {
	return callRpc<GitHubRequestRow[]>('db_github_requests_issue', { jobId, repo, issueNumber });
}

/** The job's row for one trigger comment, or null when it hasn't seen it. */
export function gitHubRequestByComment(
	jobId: number,
	commentId: number
): Promise<GitHubRequestRow | null> {
	return callRpc<GitHubRequestRow | null>('db_github_requests_by_comment', { jobId, commentId });
}

/** How many triggers since `sinceMs` the job acted on (queued ones count, ignored ones don't). */
export function countGitHubRequestsSince(jobId: number, sinceMs: number): Promise<number> {
	return callRpc<number>('db_github_requests_count_since', { jobId, sinceMs });
}

/** Whether the job is still working on a request for this issue. */
export function gitHubIssueBusy(
	jobId: number,
	repo: string,
	issueNumber: number
): Promise<boolean> {
	return callRpc<boolean>('db_github_requests_active_for_issue', { jobId, repo, issueNumber });
}

/** Drop the job's old finished rows; returns their chained jobs and kept worktrees. */
export function pruneGitHubRequests(jobId: number): Promise<GitHubRequestPruned> {
	return callRpc<GitHubRequestPruned>('db_github_requests_prune', { jobId });
}

/** When the job last finished a clean poll of this repo, or null. */
export function getGitHubRequestCursor(jobId: number, repo: string): Promise<number | null> {
	return callRpc<number | null>('db_github_request_cursor_get', { jobId, repo });
}

export function setGitHubRequestCursor(
	jobId: number,
	repo: string,
	polledAt: number
): Promise<void> {
	return callRpc<void>('db_github_request_cursor_set', { jobId, repo, polledAt });
}
