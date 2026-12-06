import { describe, expect, it } from 'vitest';
import { stepsState } from '#lib/engine/state.ts';

describe('stepsState', () => {
	it('passes a step on, with no diff unless it wrote a file', () => {
		const [out] = stepsState([{ id: 'c1', toolName: 'code_grep', query: 'foo', status: 'done' }]);
		expect(out).toMatchObject({ id: 'c1', toolName: 'code_grep', query: 'foo', diff: null });
	});
});
