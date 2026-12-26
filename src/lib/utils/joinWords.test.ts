import { expect, it } from 'vitest';
import { joinWords } from './joinWords.ts';

it('joins words as a sentence does', () => {
	expect(['', 'a', 'a b', 'a b c'].map((s) => joinWords(s.split(' ').filter(Boolean)))).toEqual([
		'',
		'a',
		'a and b',
		'a, b and c'
	]);
});
