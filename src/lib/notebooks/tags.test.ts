import { describe, it, expect } from 'vitest';
import { matchTags, visibleTags, type TagCount } from './tags';

const tags = (n: number): TagCount[] =>
	Array.from({ length: n }, (_, i) => ({ tag: `t${i}`, count: n - i }));

describe('visibleTags', () => {
	it('shows every tag when there are only a couple over the cap', () => {
		expect(visibleTags(tags(10), null, 8)).toEqual({ shown: tags(10), hidden: 0 });
	});

	it('shows the first few and counts the rest', () => {
		const { shown, hidden } = visibleTags(tags(100), null, 8);
		expect(shown.map((t) => t.tag)).toEqual(['t0', 't1', 't2', 't3', 't4', 't5', 't6', 't7']);
		expect(hidden).toBe(92);
	});

	it('adds the active tag when it falls past the cap', () => {
		const { shown, hidden } = visibleTags(tags(100), 't50', 8);
		expect(shown.at(-1)).toEqual({ tag: 't50', count: 50 });
		expect(shown).toHaveLength(9);
		expect(hidden).toBe(91);
	});

	it('does not repeat an active tag already shown', () => {
		expect(visibleTags(tags(100), 't3', 8).shown).toHaveLength(8);
	});
});

describe('matchTags', () => {
	const all = [
		{ tag: 'Self-hosting', count: 2 },
		{ tag: 'github', count: 1 }
	];

	it('matches part of a name, ignoring case', () => {
		expect(matchTags(all, ' HOST ')).toEqual([all[0]]);
	});

	it('gives every tag for an empty query', () => {
		expect(matchTags(all, '')).toEqual(all);
	});
});
