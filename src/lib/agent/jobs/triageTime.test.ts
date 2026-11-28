import { describe, expect, it } from 'vitest';
import { localMidnight } from './triageTime';

describe('localMidnight', () => {
	it('counts the day from local midnight', () => {
		const t = new Date(2026, 10, 21, 15, 30).getTime();
		expect(localMidnight(t)).toBe(new Date(2026, 10, 21).getTime());
	});
});
