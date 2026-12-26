import { describe, it, expect, vi, afterEach } from 'vitest';
import { handleError } from './hooks.client.ts';

type Input = Parameters<typeof handleError>[0];

afterEach(() => vi.restoreAllMocks());

describe('handleError', () => {
	it("logs an error and keeps its message, which Kit would make 'Internal Error'", () => {
		const log = vi.spyOn(console, 'error').mockImplementation(() => {});
		const error = new Error('each_key_duplicate');
		expect(handleError({ kind: 'unknown', error } as Input)).toEqual({
			message: 'each_key_duplicate'
		});
		expect(log).toHaveBeenCalledWith(error);
	});

	it("leaves Kit's own errors as they are", () => {
		vi.spyOn(console, 'error').mockImplementation(() => {});
		const error = { status: 404, message: 'Not Found' };
		expect(handleError({ kind: 'framework', error } as Input)).toBeUndefined();
	});
});
