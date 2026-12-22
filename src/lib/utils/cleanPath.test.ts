import { describe, it, expect } from 'vitest';
import { cleanPath } from './cleanPath';

describe('cleanPath', () => {
	it('turns backslashes into slashes and drops trailing ones', () => {
		expect(cleanPath('C:\\proj\\src\\')).toBe('C:/proj/src');
		expect(cleanPath('/home/tim/proj//')).toBe('/home/tim/proj');
		expect(cleanPath('/')).toBe('');
		expect(cleanPath('')).toBe('');
	});
});
