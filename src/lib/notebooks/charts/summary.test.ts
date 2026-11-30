import { describe, it, expect } from 'vitest';
import { summarise, SUMMARIES } from './summary';

describe('summarise', () => {
	it('sums up [3, 1, 2] each way', () => {
		const v = [3, 1, 2];
		expect(summarise('sum', v, 3)).toBe(6);
		expect(summarise('count', v, 3)).toBe(3);
		expect(summarise('average', v, 3)).toBe(2);
		expect(summarise('min', v, 3)).toBe(1);
		expect(summarise('max', v, 3)).toBe(3);
		expect(summarise('median', v, 3)).toBe(2);
	});

	it('counts rows, numbers or not', () => {
		expect(summarise('count', [5], 4)).toBe(4);
	});

	it('gives 0 for an empty sum and count, null otherwise', () => {
		for (const s of SUMMARIES) {
			const want = s === 'sum' || s === 'count' ? 0 : null;
			expect(summarise(s, [], 0)).toBe(want);
		}
	});

	it('takes the middle two for an even median', () => {
		expect(summarise('median', [1, 2, 3, 10], 4)).toBe(2.5);
	});
});
