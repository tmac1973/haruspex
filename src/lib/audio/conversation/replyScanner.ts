/**
 * Reads a reply's markdown while it streams, and gives its parts as soon as
 * each is whole: the sentences of a paragraph one by one, a heading, a list
 * item or a table once it has closed, and a code block as its length.
 *
 * It goes a character at a time and never looks ahead, so a reply gives the
 * same parts in whatever pieces it arrives.
 */
import {
	codeRemark,
	sentenceEnd,
	speakable,
	splitSentences,
	tableSentences
} from '#lib/audio/conversation/sentences.ts';
import { isOnlyLinks, isSourcesLabel, startsSources } from '#lib/audio/conversation/sources.ts';

/** What is meant for the screen more than for the ear. */
export type BlockKind = 'heading' | 'list' | 'table' | 'code' | 'sources';
/** A `title` is a line of bold text alone, right above a block. */
export type PartKind = 'text' | 'title' | BlockKind;

export interface ReplyScannerHandlers {
	/** A block starts. For a list, each of its items. */
	block(kind: BlockKind): void;
	/** A paragraph starts, outside a list. */
	paragraph(): void;
	/** Something to say is whole: a sentence, or a heading. */
	part(kind: PartKind, text: string): void;
}

/** What can be open: a paragraph, a list item, a heading or a table. */
type OpenKind = Exclude<PartKind, 'code' | 'title'>;

/** What a line starts, or goes on with. */
type LineStart = 'blank' | 'rule' | 'text' | 'fence' | 'indented' | 'heading' | 'list' | 'table';

interface Surroundings {
	/** A paragraph or list item is open, which the line may go on with. */
	open: boolean;
	inList: boolean;
	/** The line before may be a table's header. */
	header: boolean;
}

const QUOTE = /^ {0,3}>(?:[ \t]*>)*[ \t]?/;
const FENCE = /^\s*(`{3,}(?=[^`]*$)|~{3,})/;
const RULE = /^ {0,3}([-*_=])(?:[ \t]*\1)*[ \t]*$/;
const HEADING = /^ {0,3}#{1,6}[ \t]/;
const ITEM = /^\s*(?:[-*+]|(\d{1,9})[.)])[ \t]+(?=\S)/;
const CHECKBOX = /^\[[ xX]\]\s+/;
const INDENTED = /^(?: {4}| {0,3}\t)/;
/** A line that starts with bold text, and what follows it. */
const BOLD_START = /^\s*(\*{2,3}|__)(?=\S)(.*?\S)\1(?![*_])(.*)$/;
/** One that starts with bold text which is still open. */
const IN_BOLD = /^\s*(\*{2,3}|__)(?=\S)(?!.*\S\1).*$/;
/** Bold text that is longer than this is no title. */
const TITLE_LENGTH = 80;
/** The row of dashes under a table's header. */
const DELIMITER = /^[\s|:-]*$/;
/** Too little of a line to tell: a fence, heading or item may come of it. */
const UNDECIDED = /^\s*(?:`{1,2}|~{1,2}|#{1,6}|[-*+][ \t]*|\d{1,9}[.)]?[ \t]*)$/;

/** Whether a line can be a table's header: it has a "|" that isn't in a code span. */
function mayBeHeader(line: string): boolean {
	return line.includes('|') && line.replace(/`[^`]*(?:`|$)/g, '').includes('|');
}

/** Whether a paragraph is only a line of bold text, and no sentence: "**Weight**" or "**Weight:**". */
function isTitle(paragraph: string): boolean {
	const [, , bold, after] = BOLD_START.exec(paragraph.trimEnd()) ?? [];
	if (bold === undefined || bold.length > TITLE_LENGTH) return false;
	return /^\s*[:：]?$/.test(after) && !/[.!…。！]$/.test(bold);
}

/** What a line starts that only the whole of it shows. */
function wholeLineStart(line: string, afterHeader: boolean): LineStart {
	if (line.trim() === '') return 'blank';
	if (afterHeader && DELIMITER.test(line) && /\|/.test(line) && /-/.test(line)) return 'table';
	if (FENCE.test(line)) return 'fence';
	return RULE.test(line) && line.replace(/\s/g, '').length >= 3 ? 'rule' : 'text';
}

/** In the middle of a paragraph, "1984. " at the start of a line is a year and no list. */
function startsItem(line: string, around: Surroundings): boolean {
	const number = ITEM.exec(line)?.[1];
	return number === undefined || number === '1' || around.inList || !around.open;
}

/** What `line` starts, or null while its end is still to come and it isn't certain. */
function lineStart(line: string, ended: boolean, around: Surroundings): LineStart | null {
	const needsAll =
		[/^\s*$/, FENCE, RULE].some((start) => start.test(line)) ||
		(around.header && DELIMITER.test(line));
	if (needsAll) return ended ? wholeLineStart(line, around.header) : null;
	if (HEADING.test(line)) return 'heading';
	if (ITEM.test(line)) return startsItem(line, around) ? 'list' : 'text';
	if (!ended && UNDECIDED.test(line)) return null;
	return INDENTED.test(line) && !around.open && !around.inList ? 'indented' : 'text';
}

export class ReplyScanner {
	private readonly on: ReplyScannerHandlers;
	private readonly tablesByColumn: boolean;
	/** The line so far. */
	private line = '';
	/** What it starts, once that is certain. */
	private start: LineStart | null = null;
	/** The paragraph, item, heading or table that is open: its markdown that hasn't been given. */
	private open: { kind: OpenKind; raw: string } | null = null;
	/** A line of bold text, which what comes next makes a title or not. */
	private bold = '';
	/** The last heading or title was "Sources", so what follows it names them. */
	private underSources = false;
	/** The code block that is open: its fence, null when it is an indented one, and its length. */
	private code: { fence: string | null; lines: number; blanks: number } | null = null;
	private inList = false;
	/** Where the last line starts in the markdown that is open. */
	private lineAt = 0;
	/** The last line may be a table's header, which the next one tells. */
	private header = false;

	constructor(handlers: ReplyScannerHandlers, tablesByColumn: boolean) {
		this.on = handlers;
		this.tablesByColumn = tablesByColumn;
	}

	/** What is open and has something in it that hasn't been given yet. */
	get reading(): PartKind | null {
		if (this.code) return 'code';
		if (this.open?.raw.trim()) return this.open.kind;
		return this.bold ? 'text' : null;
	}

	push(text: string): void {
		for (const ch of text) {
			if (ch === '\n') this.endLine();
			else {
				this.line += ch;
				// Code and tables are read by the line.
				if (!this.code && this.open?.kind !== 'table') this.read(ch);
			}
		}
	}

	/** Nothing more comes: what is open is whole as it is. */
	end(): void {
		if (this.line) this.endLine();
		this.close();
		this.giveBold('text');
		this.inList = false;
		this.underSources = false;
	}

	private read(ch: string): void {
		if (this.start === null) {
			const body = this.line.replace(QUOTE, '');
			const start = lineStart(body, false, this.surroundings());
			if (start) this.begin(start, body);
		} else if (this.open) {
			this.open.raw += ch;
			if (/\s/.test(ch)) this.release();
		}
	}

	private surroundings(): Surroundings {
		return { open: this.open !== null, inList: this.inList, header: this.header };
	}

	/** Take up a line as soon as what it starts is certain. */
	private begin(start: LineStart, body: string): void {
		this.start = start;
		if (start === 'text') return this.beginText(body);
		if (start === 'table') return this.beginTable(body);
		this.close();
		if (start === 'list') this.inList = true;
		else if (start !== 'blank' && !/^\s/.test(body)) this.inList = false;
		if (start === 'list') this.openAs('list', body.replace(ITEM, ''));
		else if (start === 'heading') this.openAs('heading', body);
		else if (start === 'fence' || start === 'indented') {
			this.code = { fence: FENCE.exec(body)?.[1] ?? null, lines: 0, blanks: 0 };
			this.underSources = false;
			this.startBlock('code');
		}
	}

	private beginText(body: string): void {
		this.header = false;
		if (this.open) {
			this.lineAt = this.open.raw.length + 1;
			this.open.raw += `\n${body}`;
		} else {
			// Indented after a blank line, it is another paragraph of the item.
			if (!/^\s/.test(body)) this.inList = false;
			this.openAs(this.inList ? 'list' : 'text', body);
		}
		this.release();
	}

	/** The line before was a table's header, and not the end of a paragraph. */
	private beginTable(delimiter: string): void {
		const before = this.open;
		const header = before?.raw.slice(this.lineAt) ?? '';
		if (before) before.raw = before.raw.slice(0, this.lineAt);
		this.close();
		this.openAs('table', `${header}\n${delimiter}`);
	}

	private openAs(kind: OpenKind, raw: string): void {
		this.lineAt = 0;
		const named = this.underSources && (kind === 'text' || kind === 'list');
		// One paragraph names them, or every item of a list.
		this.underSources = named && kind === 'list';
		this.open = { kind: named ? 'sources' : kind, raw };
		if (this.open.kind === 'text') this.on.paragraph();
		else this.startBlock(this.open.kind);
	}

	private startBlock(kind: BlockKind): void {
		this.giveBold(kind === 'sources' ? 'text' : 'title');
		this.on.block(kind);
	}

	private endLine(): void {
		const line = this.line;
		if (this.code) {
			if (!this.codeLine(line)) return this.readAgain(line);
		} else if (this.open?.kind === 'table') {
			if (!line.includes('|')) return this.readAgain(line);
			this.open.raw += `\n${line.replace(QUOTE, '')}`;
		} else {
			this.endTextLine();
		}
		this.line = '';
		this.start = null;
	}

	private endTextLine(): void {
		if (this.start === null) {
			const body = this.line.replace(QUOTE, '');
			this.begin(lineStart(body, true, this.surroundings()) ?? 'text', body);
		}
		if (this.open?.kind === 'heading') this.close();
		else if (this.start === 'text' || this.start === 'list') {
			// Not when a sentence of the line has been given: it wasn't a table's.
			this.header = this.lineAt >= 0 && mayBeHeader(this.line);
			this.release(true);
		}
	}

	/** The line isn't part of the code or table before it. */
	private readAgain(line: string): void {
		this.close();
		this.line = '';
		this.start = null;
		this.push(`${line}\n`);
	}

	/** Count a line of the code block that is open. False when it isn't one of its lines. */
	private codeLine(line: string): boolean {
		const code = this.code!;
		const blank = line.trim() === '';
		if (code.fence === null) {
			if (!blank && !INDENTED.test(line)) return false;
		} else {
			const closing = line.replace(QUOTE, '').trim();
			if (closing.startsWith(code.fence) && closing === code.fence[0].repeat(closing.length)) {
				this.close();
				return true;
			}
		}
		// Blank lines count only between lines of code.
		if (!blank) {
			code.lines += code.blanks + 1;
			code.blanks = 0;
		} else if (code.lines > 0) code.blanks++;
		return true;
	}

	/** Give the sentences of the open paragraph that are whole. */
	private release(lineEnded = false): void {
		const open = this.open;
		if (open?.kind !== 'text' || mayBeHeader(this.line)) return;
		if (startsSources(lineEnded ? `${open.raw}\n` : open.raw)) {
			open.kind = 'sources';
			return this.startBlock('sources');
		}
		// Until the bold text closes, it may be a title.
		if (lineEnded ? isTitle(open.raw) : IN_BOLD.test(open.raw)) return;
		// A line break is white space, so the sentence before it is whole.
		const text = () => (lineEnded ? `${open.raw}\n` : open.raw);
		for (let end = sentenceEnd(text()); end !== -1; end = sentenceEnd(text())) {
			this.give('text', open.raw.slice(0, end));
			open.raw = open.raw.slice(end);
			this.lineAt -= end;
		}
	}

	/** Close what is open, and give what is left of it. */
	private close(): void {
		const open = this.open;
		const code = this.code;
		this.open = null;
		this.code = null;
		this.header = false;
		if (code && code.lines > 0) this.on.part('code', codeRemark(code.lines));
		if (!open) return;
		if (open.kind === 'table') {
			for (const s of tableSentences(open.raw, this.tablesByColumn)) this.on.part('table', s);
		} else if (open.kind === 'text' && isTitle(open.raw)) {
			this.giveBold('text');
			this.bold = open.raw;
		} else if (open.kind === 'heading') this.give('heading', open.raw);
		else for (const s of splitSentences(open.raw.replace(CHECKBOX, ''))) this.give(open.kind, s);
		if (
			(open.kind === 'heading' || open.kind === 'sources') &&
			isSourcesLabel(speakable(open.raw))
		) {
			this.underSources = true;
		}
	}

	private give(kind: PartKind, markdown: string): void {
		const text = speakable(markdown);
		if (!text) return;
		this.giveBold('text');
		if (kind === 'text' && isOnlyLinks(markdown)) {
			this.on.block('sources');
			kind = 'sources';
		}
		this.on.part(kind, text);
	}

	/** Give the line of bold text that waited for what comes after it. */
	private giveBold(kind: 'text' | 'title'): void {
		const text = this.bold && speakable(this.bold);
		this.bold = '';
		if (text) this.on.part(kind, text);
	}
}
