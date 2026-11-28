import { describe, expect, it } from 'vitest';
import { decide, EDIT_GRACE_MS, type TriageInput } from './triage';

const base: TriageInput = {
	comment: { author: 'Octo', createdAt: 2_000, updatedAt: 2_000 },
	inStore: false,
	ownerLogin: 'octo',
	jobCreatedAt: 1_000,
	repo: 'octo/widgets',
	listedRepos: ['Octo/Widgets'],
	isPullRequest: false,
	verb: 'investigate',
	supportedVerbs: ['investigate'],
	fixAvailable: false,
	issueBusy: false,
	claimedToday: 0,
	dailyLimit: 5
};

function reason(over: Partial<TriageInput>) {
	const d = decide({ ...base, ...over });
	return d.act ? 'act' : d.reason;
}

describe('decide', () => {
	it("acts on the owner's trigger, whatever the login's case", () => {
		expect(decide(base)).toEqual({ act: true });
	});

	it('gives each reason', () => {
		expect(reason({ comment: { ...base.comment, author: 'someone' } })).toBe('not_owner');
		expect(reason({ jobCreatedAt: 3_000 })).toBe('before_job');
		expect(reason({ comment: { ...base.comment, updatedAt: 2_000 + EDIT_GRACE_MS + 1 } })).toBe(
			'edited'
		);
		expect(reason({ listedRepos: ['octo/other'] })).toBe('repo_not_listed');
		expect(reason({ isPullRequest: true })).toBe('is_pull_request');
		expect(reason({ verb: 'fix' })).toBe('unknown_verb');
		expect(reason({ verb: '' })).toBe('unknown_verb');
		expect(reason({ verb: 'fix', supportedVerbs: ['investigate', 'fix'] })).toBe('fix_unsupported');
		expect(reason({ issueBusy: true })).toBe('issue_busy');
		expect(reason({ claimedToday: 5 })).toBe('daily_limit');
	});

	it('lets a quick edit and a stored edited comment through', () => {
		expect(reason({ comment: { ...base.comment, updatedAt: 2_000 + EDIT_GRACE_MS } })).toBe('act');
		expect(
			reason({ comment: { ...base.comment, updatedAt: 2_000 + EDIT_GRACE_MS + 1 }, inStore: true })
		).toBe('act');
	});

	it('acts on fix when the sandbox works', () => {
		expect(
			reason({ verb: 'fix', supportedVerbs: ['investigate', 'fix'], fixAvailable: true })
		).toBe('act');
	});

	it('has no limit when the daily limit is null', () => {
		expect(reason({ dailyLimit: null, claimedToday: 999 })).toBe('act');
	});

	it('reports the first reason that applies', () => {
		expect(reason({ comment: { ...base.comment, author: 'someone' }, claimedToday: 99 })).toBe(
			'not_owner'
		);
		expect(reason({ isPullRequest: true, verb: 'fix', issueBusy: true })).toBe('is_pull_request');
	});
});
