import { describe, it, expect } from 'vitest';
import { problemText } from './problems';
import type { Problem } from './types';

describe('problemText', () => {
	it('has a sentence for every problem', () => {
		const all: Problem[] = [
			'no-table',
			'table-deleted',
			'missing-column',
			'needs-input',
			'no-rows',
			'unknown-type'
		];
		for (const p of all) expect(problemText({ problem: p })).toMatch(/\.$/);
	});

	it('names the missing column and table', () => {
		expect(problemText({ problem: 'missing-column', name: 'Price' })).toBe(
			'Column “Price” was deleted.'
		);
		expect(problemText({ problem: 'table-deleted', name: 'Budget' })).toBe(
			'Its table “Budget” was deleted.'
		);
		expect(problemText({ problem: 'table-deleted' })).toBe('Its table was deleted.');
	});
});
