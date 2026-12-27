/**
 * A streaming reply into the sentences a voice says. It gives each one as soon
 * as it is whole, and keeps back what is meant for the screen, which
 * `readRest` gives when the user asks for it.
 *
 * One feed serves one reply, from its first word to its last model call.
 */
import {
	ReplyScanner,
	type BlockKind,
	type PartKind
} from '#lib/audio/conversation/replyScanner.ts';
import { splitThinkChannels, stripToolCallArtifacts } from '#lib/markdown.ts';

/**
 * How much of a reply is said:
 * - `opening`: up to the first table, code block, heading or list, or to the end
 *   of the paragraph in which the reply says that there is more on screen.
 * - `short`: three sentences of each model call, then that there is more.
 * - `all`: everything, but a code block only by its length.
 *
 * The first two leave out the names of sources, and a title of bold text unless
 * it is the first thing said: then it may be the answer.
 */
export type ReadAmount = 'opening' | 'short' | 'all';

export interface SpeechFeedOptions {
	read: ReadAmount;
	/** Given each sentence in order. */
	onSentence: (text: string) => void;
	/** Read a table column by column, or else row by row (Settings → Audio, `ttsReadTablesByColumn`). */
	tablesByColumn?: boolean;
}

/** A sentence shorter than this is said together with the next. */
const SHORT_SENTENCE = 12;
/** How many sentences `short` says of each model call. */
const SHORT_LIMIT = 3;

export const REST_ON_SCREEN = 'The rest is on screen.';
const ALL_ON_SCREEN = "It's on screen.";
const REMARKS: Partial<Record<BlockKind, string>> = {
	code: "There's code on screen.",
	table: "There's a table on screen."
};

/** How a reply says that the rest is to be read: core's hint for spoken replies asks for these words. */
const SAYS_ON_SCREEN = /\bon (?:the |your )?screen\b/i;

/** What a model may write among its words that is never said: each tag, and what ends it. */
const HIDDEN = [
	['<think>', '</think>'],
	['<tool_call>', '</tool_call>'],
	['<function=', '</function>']
] as const;
const TAGS = HIDDEN.flat();

/** How far `raw` is certain: up to a hidden stretch still open, or what may become its tag. */
function certainUpTo(raw: string): number {
	let from = 0;
	for (;;) {
		const next = HIDDEN.map(([tag, end]) => ({ at: raw.indexOf(tag, from), end }))
			.filter(({ at }) => at !== -1)
			.sort((a, b) => a.at - b.at)[0];
		if (!next) break;
		const end = raw.indexOf(next.end, next.at);
		if (end === -1) return next.at;
		from = end + next.end.length;
	}
	const last = raw.lastIndexOf('<');
	return last >= from && TAGS.some((tag) => tag.startsWith(raw.slice(last))) ? last : raw.length;
}

/** The text of one model call, and what has been said of it. */
interface Round {
	/** `roundEnd` came, so more text belongs to the next. */
	ended: boolean;
	/** It has a table, code block, heading or list, or names its sources. */
	hasBlock: boolean;
	/** How many sentences have been said. */
	said: number;
	/** `opening`: it has said that there is more on screen. */
	pointed: boolean;
	/** `opening` came to what is on screen: no more of this is said. */
	stopped: boolean;
	/** `short`'s remarks that have been said. */
	remarks: Set<string>;
}

function newRound(): Round {
	return {
		ended: false,
		hasBlock: false,
		said: 0,
		pointed: false,
		stopped: false,
		remarks: new Set()
	};
}

export class SpeechFeed {
	private read: ReadAmount;
	private onSentence: (text: string) => void;
	private readonly scanner: ReplyScanner;
	/** Text whose meaning isn't certain yet: hidden, or the start of a tag. */
	private raw = '';
	private round = newRound();
	/** A short sentence, which waits for the next. */
	private waiting = '';
	/** What the reply has kept back, as `all` would say it. */
	private held: string[] = [];
	private finished = false;

	constructor({ read, onSentence, tablesByColumn = true }: SpeechFeedOptions) {
		this.read = read;
		this.onSentence = onSentence;
		this.scanner = new ReplyScanner(
			{
				block: (kind) => this.block(kind),
				paragraph: () => this.paragraph(),
				part: (kind, text) => this.part(kind, text)
			},
			tablesByColumn
		);
	}

	/** More of the reply. After `finish` it is ignored. */
	push(delta: string): void {
		if (this.finished) return;
		this.raw += delta;
		const end = certainUpTo(this.raw);
		this.scan(this.raw.slice(0, end));
		this.raw = this.raw.slice(end);
	}

	/**
	 * The text so far is whole, whether or not it ends in a full stop: a tool
	 * starts, or another model call. Does nothing when no text came since the
	 * last time.
	 */
	roundEnd(): void {
		// A tag that never closed hides the rest; the start of one was only text.
		if (!HIDDEN.some(([tag]) => this.raw.startsWith(tag))) this.scan(this.raw);
		this.raw = '';
		this.scanner.end();
		this.sayWaiting();
		this.round.ended = true;
	}

	/** The reply is over. */
	finish(): void {
		if (this.finished) return;
		this.roundEnd();
		this.finished = true;
		const { hasBlock, said, remarks } = this.round;
		if (this.read !== 'all' && hasBlock && said === 0 && remarks.size === 0) {
			this.onSentence(ALL_ON_SCREEN);
		}
	}

	/** The reply has kept something back. */
	get holdsBack(): boolean {
		const reading = this.scanner.reading;
		return this.held.length > 0 || (reading !== null && !this.says(reading));
	}

	/**
	 * Say what this reply has kept back so far, and then all that still comes.
	 * False, and nothing changes, when it has kept nothing back.
	 */
	readRest(): boolean {
		if (!this.holdsBack) return false;
		this.read = 'all';
		for (const text of this.held.splice(0)) this.say(text);
		if (this.round.ended) this.sayWaiting();
		return true;
	}

	/** End the reply here, and give what it had still to say, with what it kept back. */
	takeRest(): string[] {
		const rest: string[] = [];
		this.onSentence = (text) => rest.push(text);
		this.readRest();
		this.finish();
		return rest;
	}

	private scan(markdown: string): void {
		this.scanner.push(stripToolCallArtifacts(splitThinkChannels(markdown).answer));
	}

	/** The round that text coming now belongs to. */
	private current(): Round {
		if (this.round.ended) this.round = newRound();
		return this.round;
	}

	/** Whether a part of this kind is said now, and not kept back. */
	private says(kind: PartKind): boolean {
		if (this.read === 'all') return true;
		const round = this.current();
		if (kind === 'title' && (round.said > 0 || this.waiting)) return false;
		const words = kind === 'text' || kind === 'title';
		if (this.read === 'opening') return words && !round.stopped;
		return (words || kind === 'list') && round.said < SHORT_LIMIT;
	}

	private block(kind: BlockKind): void {
		const round = this.current();
		round.hasBlock = true;
		// More of the answer may follow them, and nobody misses them.
		if (kind === 'sources') return;
		if (this.read === 'opening') {
			this.sayWaiting();
			if (round.said > 0) round.stopped = true;
		} else if (this.read === 'short') {
			const remark = round.said < SHORT_LIMIT ? REMARKS[kind] : REST_ON_SCREEN;
			if (remark) this.remark(remark);
		}
	}

	private paragraph(): void {
		const round = this.current();
		if (!round.pointed) return;
		this.sayWaiting();
		round.stopped = true;
	}

	private part(kind: PartKind, text: string): void {
		if (this.says(kind)) {
			if (this.read === 'opening' && SAYS_ON_SCREEN.test(text)) this.current().pointed = true;
			return this.say(text);
		}
		this.held.push(text);
		if (kind === 'sources') return;
		if (this.read === 'short' && this.round.said >= SHORT_LIMIT) this.remark(REST_ON_SCREEN);
	}

	private say(text: string): void {
		this.waiting = this.waiting ? `${this.waiting} ${text}` : text;
		if (this.waiting.length >= SHORT_SENTENCE) this.sayWaiting();
	}

	private sayWaiting(): void {
		if (!this.waiting) return;
		const text = this.waiting;
		this.waiting = '';
		this.round.said++;
		this.onSentence(text);
	}

	/** Say `text`, which isn't the reply's, once in a round. */
	private remark(text: string): void {
		this.sayWaiting();
		if (this.round.remarks.has(text)) return;
		this.round.remarks.add(text);
		this.onSentence(text);
	}
}
