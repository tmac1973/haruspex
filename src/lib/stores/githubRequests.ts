/**
 * GitHub requests' record, as Home's card reads it: a typed wrapper over
 * `db_github_requests_list`. Core's job writes the rows.
 */
import { callRpc } from '#lib/ipc/transport.ts';
import type { GitHubRequestRow } from '#lib/ipc/gen/GitHubRequestRow.ts';

export type { GitHubRequestRow };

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

/** The job's latest rows, newest first. */
export function listGitHubRequests(jobId: number, limit: number): Promise<GitHubRequestRow[]> {
	return callRpc<GitHubRequestRow[]>('db_github_requests_list', { jobId, limit });
}
