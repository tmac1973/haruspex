import { describe, expect, it } from 'vitest';
import type { GitHubRequestReason, GitHubRequestState } from '#lib/stores/githubRequests.ts';
import {
	homeGitHubRequest,
	REASON_LABELS,
	reasonLabel,
	rowLink,
	STATE_LABELS,
	stateLabel,
	triggerHint
} from './githubRequests';

// Every state and reason the store can hold, so a new one fails here until it has a label.
const STATES: Record<GitHubRequestState, true> = {
	queued: true,
	claiming: true,
	investigating: true,
	planning_fix: true,
	fixing: true,
	verifying: true,
	pushing: true,
	posting: true,
	posted: true,
	pr_opened: true,
	failed: true,
	ignored: true
};
const REASONS: Record<GitHubRequestReason, true> = {
	not_owner: true,
	before_job: true,
	repo_not_listed: true,
	edited: true,
	is_pull_request: true,
	unknown_verb: true,
	fix_unsupported: true,
	issue_busy: true,
	daily_limit: true,
	claimed_elsewhere: true,
	worktree_failed: true,
	run_failed: true,
	verify_failed: true,
	push_failed: true,
	pr_failed: true,
	post_failed: true
};

describe('GitHub requests labels', () => {
	it('has a label for every state and reason', () => {
		expect(Object.keys(STATE_LABELS).sort()).toEqual(Object.keys(STATES).sort());
		expect(Object.keys(REASON_LABELS).sort()).toEqual(Object.keys(REASONS).sort());
	});

	it('shows an unknown one as itself', () => {
		expect(stateLabel('mystery')).toBe('mystery');
		expect(reasonLabel('failed', 'mystery')).toBe('mystery');
	});

	it('gives a reason only for ignored and failed requests', () => {
		expect(reasonLabel('ignored', 'not_owner')).toBe('Not from you');
		expect(reasonLabel('failed', 'run_failed')).toBe('Run failed');
		expect(reasonLabel('posting', 'post_failed')).toBeNull();
		expect(reasonLabel('failed', null)).toBeNull();
	});

	it('says how to start a request', () => {
		expect(triggerHint(['o/r'])).toBe(
			'Comment /haruspex investigate or /haruspex fix on an issue in o/r.'
		);
		expect(triggerHint(['a/b', 'c/d', 'e/f'])).toBe(
			'Comment /haruspex investigate or /haruspex fix on an issue in a/b, c/d and e/f.'
		);
		expect(triggerHint([])).toBe('Comment /haruspex investigate or /haruspex fix on an issue.');
	});

	it('links a row to its pull request, else its result, else the trigger', () => {
		const c = 'https://github.com/o/r/issues/7#issuecomment-1';
		expect(rowLink({ prUrl: 'p', resultUrl: 'r', commentUrl: c })).toBe('p');
		expect(rowLink({ prUrl: null, resultUrl: 'r', commentUrl: c })).toBe('r');
		expect(rowLink({ prUrl: null, resultUrl: null, commentUrl: c })).toBe(c);
	});

	it('maps a stored row', () => {
		const row = homeGitHubRequest({
			id: 4,
			jobId: 1,
			repo: 'o/r',
			issueNumber: 7,
			commentId: 1,
			commentUrl: 'c',
			verb: 'investigate',
			notes: '',
			state: 'ignored',
			reason: 'daily_limit',
			claimNonce: null,
			claimCommentId: null,
			postNonce: null,
			resultText: null,
			resultCommentUrl: null,
			prNumber: null,
			prUrl: null,
			branch: null,
			baseRef: null,
			worktree: null,
			runId: 9,
			chainedJobId: null,
			attempts: 0,
			createdAt: 1,
			claimedAt: null,
			stateAt: 2,
			updatedAt: 3
		});
		expect(row).toMatchObject({
			issue: 7,
			state: 'Ignored',
			reason: 'Daily limit',
			at: 2,
			runId: 9
		});
	});
});
