import { describe, it, expect } from 'vitest';
import type { CodeSessionPr } from '#lib/ipc/gen/CodeSessionPr.ts';
import { prEndedNotice } from './prNotice';

function row(state: 'open' | 'merged' | 'closed' | null): CodeSessionPr {
	return {
		repo: 'me/hangman',
		number: 4,
		head_branch: 'phase-04',
		snapshot: state ? { state, head_branch: 'phase-04', base_branch: 'main' } : null
	} as unknown as CodeSessionPr;
}

describe('prEndedNotice', () => {
	it('says nothing while the PR is open, unread or absent', () => {
		for (const r of [row('open'), row(null), null]) {
			expect(prEndedNotice(r, null)).toEqual({ text: null, told: null });
		}
	});

	it('tells the agent once that the PR was merged, and where new work goes', () => {
		const first = prEndedNotice(row('merged'), null);
		expect(first.text).toContain("pull request #4 was merged into 'main'");
		expect(first.text).toContain("start a new branch from an up-to-date 'main'");
		expect(first.text).toContain("rather than committing to 'phase-04'");
		expect(prEndedNotice(row('merged'), first.told)).toEqual({ text: null, told: first.told });
	});

	it('tells it about a close, and again if a closed PR is later merged', () => {
		const closed = prEndedNotice(row('closed'), null);
		expect(closed.text).toContain('closed without being merged');
		expect(prEndedNotice(row('merged'), closed.told).text).toContain('was merged');
	});
});
