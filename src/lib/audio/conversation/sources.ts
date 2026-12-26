/**
 * Finds what a reply gives only to say where it comes from, such as
 * "Sources: [NASA](…), [ESA](…)". The names are for the screen: read aloud
 * they are noise at the end of an answer.
 */

/** "Sources" and the like, in the languages that Cohere's Nano hears. */
const LABEL = [
	'sources?|references?|citations?|further reading|read more',
	'quellen?|quellenangaben?|références?|fuentes?|referencias?|font[ei]|riferimenti',
	'fontes|referências?|bron(?:nen)?|źródł[ao]|πηγ(?:ές|ή)|nguồn(?: tham khảo)?',
	'المصادر|المصدر|مصادر|مصدر|(?:资料|資料)?(?:来源|來源)|参考资料|參考資料',
	'出典|参考(?:資料|文献)?|情報源|출처|참고(?: ?자료)?'
].join('|');
/** What stands before the label, and what may close its emphasis. */
const START = String.raw`^[\s*_(]*`;
const COLON = String.raw`[*_]*\s*[:：]`;

/** "Sources: …", "**Sources**" on a line of its own, or "Source for the first column: [NASA](…)". */
const SOURCES = new RegExp(
	`${START}(?:${LABEL})(?:${COLON}|[*_]+[ \\t]*\\n|(?=[ \\t])[^.!?:：\\n]{0,60}${COLON}[*_\\s]*(?:\\[|<?https?:))`,
	'iu'
);
/** The label alone, as a heading or a title has it. */
const ONLY_LABEL = new RegExp(`^(?:${LABEL})[.:：\\s]*$`, 'iu');

const LINK =
	/!?\[[^\]\n]*\]\([^()\s]*(?:\([^()\s]*\)[^()\s]*)*(?:\s+"[^"]*")?\)|<?https?:\/\/[^\s<>)\]]+>?/g;

/** Whether a paragraph that starts with `markdown` names sources. */
export function startsSources(markdown: string): boolean {
	return SOURCES.test(markdown);
}

/** Whether `text`, a heading as it is said, is the one over a list of sources. */
export function isSourcesLabel(text: string): boolean {
	return ONLY_LABEL.test(text);
}

/** Whether `markdown` is nothing but links: several, or one in brackets after the words it backs up. */
export function isOnlyLinks(markdown: string): boolean {
	const links = markdown.match(LINK)?.length ?? 0;
	const rest = markdown.replace(LINK, '').trim();
	return (links > 1 || (links === 1 && /^\(.*\)[.]?$/s.test(rest))) && !/[\p{L}\p{N}]/u.test(rest);
}
