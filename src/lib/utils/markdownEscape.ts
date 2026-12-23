/**
 * Plain text in Markdown and back: a table cell, a checklist item or a
 * title that says `Vec<String>` or `__init__.py` must read the same once
 * the Markdown is rendered.
 */

/** A web address (left alone: it links itself), or a character that may be markup. */
const SPECIAL = /(?:https?:\/\/|www\.)[^\s<|]*|[\\`*_~[\]<|&]/gi;
const WORD = /[\p{L}\p{N}]/u;

/** Whether the character at `at` would be read as markup where it stands. */
function isMarkup(text: string, at: number): boolean {
	const rest = text.slice(at);
	switch (text[at]) {
		case '\\':
			return /^\\(?:[!-/:-@[-`{-~]|$)/.test(rest);
		case '_':
			// Inside a word (snake_case) it is only itself.
			return !(WORD.test(text[at - 1] ?? '') && WORD.test(text[at + 1] ?? ''));
		case '<':
			return /^<[a-z/!?]/i.test(rest);
		case '&':
			return /^&(?:#x?[0-9a-f]+|[a-z][a-z0-9]*);/i.test(rest);
		default:
			return true;
	}
}

/** `text` so that Markdown shows it as it is, inside a line. */
export function escapeMarkdown(text: string): string {
	return text.replace(SPECIAL, (m, at: number) =>
		m.length === 1 && isMarkup(text, at) ? `\\${m}` : m
	);
}

/** `text` as a line of its own: also not a heading, a list item, a quote or a rule. */
export function escapeMarkdownLine(text: string): string {
	return escapeMarkdown(text.trim())
		.replace(/^(#{1,6}(?=\s|$)|[-+](?=\s|$)|-(?=-)|>)/, '\\$1')
		.replace(/^(\d+)([.)])(?=\s|$)/, '$1\\$2');
}

/** Markdown with its backslash escapes undone, except in code, where they are text. */
export function unescapeMarkdown(markdown: string): string {
	return markdown.replace(
		/\\([!-/:-@[-`{-~])|(`+)(?!`)[\s\S]*?[^`]\2(?!`)/g,
		(whole, escaped: string | undefined) => escaped ?? whole
	);
}
