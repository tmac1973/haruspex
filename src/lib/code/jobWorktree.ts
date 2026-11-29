/**
 * Worktrees for job requests: typed wrappers over `code_tools/job_worktree.rs`.
 * A request works in a fresh detached worktree of the job's checkout, at the
 * tip of origin's default branch, and removes it when it is done.
 *
 * Every wrapper rejects when the command fails, with git's own message where
 * there is one.
 */
import { invoke } from '@tauri-apps/api/core';
import type { JobWorktree } from '#lib/ipc/gen/JobWorktree.ts';
import type { JobWorktreePush } from '#lib/ipc/gen/JobWorktreePush.ts';
import { errMessage } from '#lib/utils/error.ts';

export type { JobWorktree, JobWorktreePush };

/**
 * The worktree key for one request: `<repo-name>-<issue>-<request id>`,
 * folder-safe. The worktree is `<repo>-worktrees/haruspex-<key>`.
 */
export function jobWorktreeKey(repoName: string, issue: number, requestId: number): string {
	const name =
		repoName
			.toLowerCase()
			.replace(/[^a-z0-9._-]+/g, '-')
			.replace(/^[-.]+|-+$/g, '')
			.slice(0, 60) || 'repo';
	return `${name}-${issue}-${requestId}`;
}

/**
 * Fetch origin in `checkout`, then make the worktree for `key` at origin's
 * default branch. A left-over worktree of the same name is replaced. When the
 * fetch fails it still starts from the last fetched tip, with `warning` set.
 */
export function createJobWorktree(
	checkout: string,
	key: string,
	wslDistro: string | null = null
): Promise<JobWorktree> {
	return invoke<JobWorktree>('job_worktree_create', { checkout, key, wslDistro });
}

/**
 * Check out the request branch `branch` (`haruspex/issue-<n>[-<m>]`) in the
 * worktree, starting at `from` (`origin/<default>`, or `origin/<branch>` for
 * a follow-up). The branch has no upstream.
 */
export function branchJobWorktree(
	path: string,
	branch: string,
	from: string,
	wslDistro: string | null = null
): Promise<void> {
	return invoke<void>('job_worktree_branch', { path, branch, from, wslDistro });
}

/**
 * Push the worktree's request branch to origin: `branch` must be checked out
 * there and be `haruspex/issue-<issue>[-<m>]`, origin must be `repo`
 * (`owner/name`) on GitHub, and only the commits since `baseRef` go, as a
 * fast-forward. A commit touching `.haruspex-request/` stops it. Runs as the
 * user, with their git credentials; never from a model's tool call.
 */
export function pushJobWorktree(
	path: string,
	branch: string,
	issue: number,
	baseRef: string,
	repo: string,
	wslDistro: string | null = null
): Promise<JobWorktreePush> {
	return invoke<JobWorktreePush>('job_worktree_push', {
		path,
		branch,
		issue,
		baseRef,
		repo,
		wslDistro
	});
}

/** Whether a push failed because origin's branch had moved on (not a fast-forward). */
export function isPushRejected(e: unknown): boolean {
	return errMessage(e).startsWith('push_rejected');
}

/** Remove a job worktree, its dependency links first. Fine when it is already gone. */
export function removeJobWorktree(path: string, wslDistro: string | null = null): Promise<void> {
	return invoke<void>('job_worktree_remove', { path, wslDistro });
}
