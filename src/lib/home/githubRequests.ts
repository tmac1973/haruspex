/**
 * What Home's GitHub requests card shows for one request: its state and
 * reason in plain words, where clicking it goes, and the line that says how
 * to start one.
 */
import type { GitHubRequestRow } from '#lib/stores/githubRequests.ts';
import { SUPPORTED_VERBS } from '#lib/agent/jobs/types/github-requests/verbs.ts';

/** One row of the card as the engine sends it (Remote control's page), in plain words. */
export interface HomeGitHubRequest {
	id: number;
	repo: string;
	issue: number;
	verb: string;
	/** "Queued", "Investigating", "Posted", … */
	state: string;
	/** Why it was ignored or failed ("Not from you"); null otherwise. */
	reason: string | null;
	/** When its state last changed, ms since the epoch. */
	at: number;
	commentUrl: string;
	resultUrl: string | null;
	prUrl: string | null;
	worktree: string | null;
	runId: number | null;
	chainedJobId: number | null;
}

export const STATE_LABELS: Record<string, string> = {
	queued: 'Queued',
	claiming: 'Picking up',
	investigating: 'Investigating',
	planning_fix: 'Planning fix',
	fixing: 'Fixing',
	verifying: 'Checking',
	pushing: 'Pushing',
	posting: 'Posting',
	posted: 'Posted',
	pr_opened: 'PR opened',
	failed: 'Failed',
	ignored: 'Ignored'
};

export const REASON_LABELS: Record<string, string> = {
	not_owner: 'Not from you',
	before_job: 'Before the job',
	repo_not_listed: 'Repo not listed',
	edited: 'Edited',
	is_pull_request: 'Pull request',
	unknown_verb: 'Unknown command',
	fix_unsupported: 'Fix needs a network sandbox',
	issue_busy: 'Already working on it',
	daily_limit: 'Daily limit',
	claimed_elsewhere: 'Another computer took it',
	worktree_failed: "Couldn't make a worktree",
	run_failed: 'Run failed',
	verify_failed: "Checks didn't pass",
	push_failed: "Couldn't push",
	pr_failed: "Couldn't open PR",
	post_failed: "Couldn't post"
};

export function stateLabel(state: string): string {
	return STATE_LABELS[state] ?? state;
}

/** The reason, for an ignored or failed request; null otherwise. */
export function reasonLabel(state: string, reason: string | null): string | null {
	if ((state !== 'ignored' && state !== 'failed') || !reason) return null;
	return REASON_LABELS[reason] ?? reason;
}

/** "o/r, o/s and o/t". */
function joinRepos(repos: string[]): string {
	if (repos.length <= 1) return repos[0] ?? '';
	return `${repos.slice(0, -1).join(', ')} and ${repos[repos.length - 1]}`;
}

/** "Comment /haruspex investigate or /haruspex fix on an issue in o/r." */
export function triggerHint(repos: string[]): string {
	const verbs = SUPPORTED_VERBS.map((v) => `/haruspex ${v}`).join(' or ');
	const where = repos.length > 0 ? ` in ${joinRepos(repos)}` : '';
	return `Comment ${verbs} on an issue${where}.`;
}

/** A row as the card and the engine show it. */
export function homeGitHubRequest(r: GitHubRequestRow): HomeGitHubRequest {
	return {
		id: r.id,
		repo: r.repo,
		issue: r.issueNumber,
		verb: r.verb,
		state: stateLabel(r.state),
		reason: reasonLabel(r.state, r.reason),
		at: r.stateAt,
		commentUrl: r.commentUrl,
		resultUrl: r.resultCommentUrl,
		prUrl: r.prUrl,
		worktree: r.worktree,
		runId: r.runId,
		chainedJobId: r.chainedJobId
	};
}

/** Where clicking a row goes: its pull request, else its result, else the trigger. */
export function rowLink(r: Pick<HomeGitHubRequest, 'prUrl' | 'resultUrl' | 'commentUrl'>): string {
	return r.prUrl || r.resultUrl || r.commentUrl;
}
