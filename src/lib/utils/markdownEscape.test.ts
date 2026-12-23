import { describe, expect, it } from 'vitest';
import { Marked } from 'marked';
import { escapeMarkdown, escapeMarkdownLine, unescapeMarkdown } from './markdownEscape';

const shown = (markdown: string) =>
	new DOMParser()
		.parseFromString(new Marked({ gfm: true }).parse(markdown) as string, 'text/html')
		.body.textContent!.trim();

const TEXTS = [
	'Vec<String>',
	'2*3*4',
	'__init__.py',
	'_a_ and b_c',
	'`x` ~~y~~',
	'[a](https://b.com)',
	'&lt; & &copy',
	'C:\\Users\\_me\\',
	'https://x.com/a_b_c?d=*e* *f*',
	'5 < 6',
	'\\*'
];

describe('escapeMarkdown', () => {
	it('renders as the text it was given, and reads back', () => {
		for (const t of TEXTS) {
			expect(shown(`x ${escapeMarkdown(t)} x`), t).toBe(`x ${t} x`);
			expect(unescapeMarkdown(escapeMarkdown(t)), t).toBe(t);
		}
	});

	it('leaves ordinary text alone', () => {
		const plain = 'snake_case, 5 < 6 & 7 at https://x.com/a_b (C:\\Users)';
		expect(escapeMarkdown(plain)).toBe(plain);
	});
});

describe('escapeMarkdownLine', () => {
	it('is no heading, list item, quote or rule', () => {
		for (const t of ['# a', '1. a', '2) b', '- a', '+ a', '---', '> a', '-5', '#tag']) {
			expect(shown(escapeMarkdownLine(t)), t).toBe(t);
			expect(unescapeMarkdown(escapeMarkdownLine(t)), t).toBe(t);
		}
		expect(escapeMarkdownLine('-5')).toBe('-5');
	});
});

describe('unescapeMarkdown', () => {
	it('leaves code as written', () => {
		expect(unescapeMarkdown('\\*a\\* `\\*` \n```\n\\_\n```')).toBe('*a* `\\*` \n```\n\\_\n```');
	});
});
