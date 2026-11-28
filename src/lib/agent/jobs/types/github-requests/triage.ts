/**
 * Whether to act on one trigger comment. Pure: the pipeline gathers the
 * facts and acts on the decision. The checks run in a fixed order, so a
 * comment that fails several reports the first: a stranger's comment over
 * the daily limit is `not_owner`, not `daily_limit`.
 */
import type { GitHubRequestReason } from '#lib/stores/githubRequests.ts';

/** A comment edited more than this long after it was made is not acted on. */
export const EDIT_GRACE_MS = 60 * 1000;

export type TriageReason = Extract<
	GitHubRequestReason,
	| 'not_owner'
	| 'before_job'
	| 'edited'
	| 'repo_not_listed'
	| 'is_pull_request'
	| 'unknown_verb'
	| 'fix_unsupported'
	| 'issue_busy'
	| 'daily_limit'
>;

export interface TriageInput {
	/** Times in ms since the epoch. */
	comment: { author: string; createdAt: number; updatedAt: number };
	/** The job already has a row for this comment. */
	inStore: boolean;
	/** The GitHub token's owner. */
	ownerLogin: string;
	jobCreatedAt: number;
	/** `owner/name`. */
	repo: string;
	listedRepos: string[];
	isPullRequest: boolean;
	verb: string;
	supportedVerbs: readonly string[];
	/** This machine has a working network sandbox. */
	fixAvailable: boolean;
	/** The job is still working on another request for this issue. */
	issueBusy: boolean;
	/** Triggers acted on since local midnight, this poll's earlier ones included. */
	claimedToday: number;
	/** Null is no limit. */
	dailyLimit: number | null;
}

export type TriageDecision = { act: true } | { act: false; reason: TriageReason };

function sameLogin(a: string, b: string): boolean {
	return a.toLowerCase() === b.toLowerCase();
}

export function decide(input: TriageInput): TriageDecision {
	const ignore = (reason: TriageReason): TriageDecision => ({ act: false, reason });
	const { comment } = input;
	if (!sameLogin(comment.author, input.ownerLogin)) return ignore('not_owner');
	if (comment.createdAt < input.jobCreatedAt) return ignore('before_job');
	if (comment.updatedAt - comment.createdAt > EDIT_GRACE_MS && !input.inStore) {
		return ignore('edited');
	}
	if (!input.listedRepos.some((r) => sameLogin(r, input.repo))) return ignore('repo_not_listed');
	if (input.isPullRequest) return ignore('is_pull_request');
	if (!input.supportedVerbs.includes(input.verb)) return ignore('unknown_verb');
	if (input.verb === 'fix' && !input.fixAvailable) return ignore('fix_unsupported');
	if (input.issueBusy) return ignore('issue_busy');
	if (input.dailyLimit !== null && input.claimedToday >= input.dailyLimit) {
		return ignore('daily_limit');
	}
	return { act: true };
}
