import { describe, it, expect } from 'vitest';
import { roundTenth } from './seconds';

describe('roundTenth', () => {
	it('rounds seconds to a tenth', () => {
		expect(roundTenth(12.34)).toBe(12.3);
		expect(roundTenth(12.35)).toBe(12.4);
		expect(roundTenth(30)).toBe(30);
	});
});
