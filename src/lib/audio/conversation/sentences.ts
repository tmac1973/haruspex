/**
 * Markdown into sentences as a voice says them. `replyScanner.ts` finds the
 * paragraphs, list items and tables; this cuts them up and cleans them.
 */
import { stripMarkdownForTTS } from '#lib/markdown.ts';

/** The end of a sentence, with emphasis that closes on it, before white space. */
const SENTENCE_END = /([.!?…]+)[*_~]*(?=\s)/g;

/** A short form whose full stop ends no sentence. */
const SHORT_FORM = /(?:^|[^\p{L}\p{N}])(?:e\.g|i\.e|etc|vs|mr|mrs|ms|dr|st)\.$/iu;

/** The longest short form, its full stop and the character before it. */
const SHORT_FORM_LENGTH = 5;

/** What would close the code span or the link text that `text` stops inside; null when it is in neither. */
function closerOf(text: string): string | null {
	if (text.split('`').length % 2 === 0) return '`';
	return text.lastIndexOf('[') > text.lastIndexOf(']') ? ']' : null;
}

/**
 * Where the first sentence of `text` ends, or -1 while none has. `whole` when
 * nothing more will come: a code span or link still open then never closes.
 */
export function sentenceEnd(text: string, whole = false): number {
	for (const match of text.matchAll(SENTENCE_END)) {
		const stop = match.index + match[1].length;
		if (SHORT_FORM.test(text.slice(Math.max(0, stop - SHORT_FORM_LENGTH), stop))) continue;
		const end = match.index + match[0].length;
		const closer = closerOf(text.slice(0, end));
		if (closer !== null && text.includes(closer, end)) continue;
		return closer === null || whole ? end : -1;
	}
	return -1;
}

/** Every sentence of `text`, which is whole; the last needs no full stop. */
export function splitSentences(text: string): string[] {
	const sentences: string[] = [];
	let rest = text;
	for (let end = sentenceEnd(rest, true); end !== -1; end = sentenceEnd(rest, true)) {
		sentences.push(rest.slice(0, end));
		rest = rest.slice(end);
	}
	return [...sentences, rest].filter((s) => s.trim() !== '');
}

/** Mend what `stripMarkdownForTTS` leaves in a piece of a paragraph. */
function tidy(text: string): string {
	return (
		text
			// Emphasis that spans two sentences has lost its other half.
			.replace(/(^|[\s("“])(?:\*{1,3}|_{1,3}|~~)(?=\S)/g, '$1')
			.replace(/(\S)(?:\*{1,3}|_{1,3}|~~)(?=[\s.,;:!?…)"”]|$)/g, '$1')
			// A tag that went left a space: "bold ." and "( code )".
			.replace(/\s+([.,;:!?…)]+)(?=\s|$)/g, '$1')
			.replace(/\(\s+/g, '(')
			// It ends each paragraph in a full stop, also after a "?".
			.replace(/([.!?…:;,]["'”’)]*)\.$/, '$1')
			.trim()
	);
}

/** One sentence, item or heading as it is said; empty when it has no words, such as a picture. */
export function speakable(markdown: string): string {
	const line = markdown
		.trim()
		// On one line it can only be a paragraph. A break the author made is still a pause.
		.replace(/(?: {2,}|\\)\n/g, '<br>')
		.replace(/\s*\n\s*/g, ' ')
		// "2." alone, or before the words it numbers, would be a list's marker.
		.replace(/^(\d{1,9})([.)])(?=\s|$)/, '$1\\$2');
	const text = tidy(stripMarkdownForTTS(line));
	return /[\p{L}\p{N}]/u.test(text) ? text : '';
}

/** A table's cells as sentences, in the order that reading an answer aloud (F3) says them. */
export function tableSentences(markdown: string, byColumn: boolean): string[] {
	// Indented under a list item, it would be code.
	const lines = markdown.split('\n').map((line) => line.trim());
	const text = tidy(stripMarkdownForTTS(lines.join('\n'), byColumn));
	return splitSentences(text).map((s) => s.trim());
}

/** What is said in place of a code block. */
export function codeRemark(lines: number): string {
	return lines === 1 ? 'There is 1 line of code here.' : `There are ${lines} lines of code here.`;
}
