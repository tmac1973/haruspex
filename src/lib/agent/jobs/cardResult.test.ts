import { describe, expect, it } from 'vitest';
import { parseModelJson } from './cardResult.ts';

describe('parseModelJson', () => {
	it('reads JSON in a code fence, with prose around it', () => {
		const text = 'Here you go:\n```json\n{"items":[{"id":"a","why":"from {boss}"}]}\n```\nDone.';
		expect(parseModelJson(text)).toEqual({ items: [{ id: 'a', why: 'from {boss}' }] });
	});

	it('says what is wrong with a reply that has no usable JSON', () => {
		expect(() => parseModelJson('Nothing important today.')).toThrow(/no JSON object/);
		expect(() => parseModelJson('{"items": [')).toThrow(/not closed/);
		expect(() => parseModelJson('{"items": [,]}')).toThrow(/doesn't parse/);
	});
});
