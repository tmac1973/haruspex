import { describe, expect, it } from 'vitest';
import {
	claimMarker,
	isHaruspexComment,
	MARKER,
	parseClaim,
	parsePost,
	parseTrigger,
	postMarker
} from './trigger';

describe('parseTrigger', () => {
	it('reads a trigger on the first line', () => {
		expect(parseTrigger('/haruspex investigate')).toEqual({ verb: 'investigate', notes: '' });
	});

	it('reads a trigger in the middle of a comment, in any case', () => {
		expect(
			parseTrigger('Thanks for the report.\n  /HARUSPEX Fix the parser first\nCheers')
		).toEqual({
			verb: 'fix',
			notes: 'the parser first\n\nThanks for the report.\nCheers'
		});
	});

	it('takes the first trigger only', () => {
		expect(parseTrigger('/haruspex investigate\n/haruspex fix')?.verb).toBe('investigate');
	});

	it('gives an empty verb for a bare /haruspex', () => {
		expect(parseTrigger('/haruspex')).toEqual({ verb: '', notes: '' });
	});

	it('needs /haruspex as a word of its own at the start of the line', () => {
		expect(parseTrigger('/haruspexfix')).toBeNull();
		expect(parseTrigger('please /haruspex fix')).toBeNull();
		expect(parseTrigger('`/haruspex fix`')).toBeNull();
	});

	it('ignores a trigger inside a code fence', () => {
		expect(parseTrigger('Try:\n```\n/haruspex fix\n```')).toBeNull();
		expect(parseTrigger('~~~~sh\n/haruspex fix\n~~~\n~~~~')).toBeNull();
		expect(parseTrigger('```\nx\n```\n/haruspex fix')?.verb).toBe('fix');
	});

	it('ignores a trigger inside a quote', () => {
		expect(parseTrigger('> /haruspex fix\nI agree')).toBeNull();
		expect(parseTrigger('  >/haruspex fix')).toBeNull();
	});

	it("never triggers on one of Haruspex's own comments", () => {
		expect(parseTrigger(`${MARKER}\n/haruspex fix`)).toBeNull();
		expect(parseTrigger(`${postMarker('abc')}\n/haruspex investigate`)).toBeNull();
	});
});

describe('markers', () => {
	it('round-trips a claim', () => {
		const nonce = crypto.randomUUID();
		const body = `${MARKER}\n${claimMarker(123456789012, nonce)}\nPicked up.`;
		expect(parseClaim(body)).toEqual({ commentId: 123456789012, nonce });
		expect(isHaruspexComment(body)).toBe(true);
	});

	it('round-trips a post', () => {
		const nonce = crypto.randomUUID();
		expect(parsePost(`${MARKER}\n${postMarker(nonce)}\n**Haruspex**`)).toBe(nonce);
	});

	it('finds no marker in an ordinary comment', () => {
		expect(parseClaim('/haruspex fix')).toBeNull();
		expect(parsePost('/haruspex fix')).toBeNull();
		expect(isHaruspexComment('/haruspex fix')).toBe(false);
	});
});
