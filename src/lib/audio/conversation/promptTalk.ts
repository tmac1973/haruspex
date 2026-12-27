/**
 * How a spoken conversation asks about its turn's prompts, one at a time and
 * oldest first, and which of the user's words answer them. A yes runs a real
 * action, so it counts only after the whole read-back was heard, and only when
 * it was said clearly and on its own.
 */
import {
	isAgreement,
	isFiller,
	promptPhrase,
	readPhrase
} from '#lib/audio/conversation/phrases.ts';
import type { Answer, Ask } from '#lib/audio/conversation/ask.ts';

const SAY_APPROVE = 'When I finish, say approve to go ahead.';
const ONLY_ONCE = 'I can only approve this once. Use the button for always.';
const ONCE_MORE = 'Say that once more.';
const WAIT_FIRST = 'Wait a second, then say it again.';
const LEFT = "I'll leave it on screen.";
const FAILED = "That didn't work. It's still on screen.";
const TRUST = 'I need you to trust this folder on screen.';

/** So many answers that mean nothing to an approval, and it is left on screen. */
const MOST_MISSES = 3;
/** So long must it have been quiet before a yes, or it may be an echo. */
const QUIET_MS = 250;
/** Sound that gave no words so shortly before a yes may have been a "don't". */
const LOST_MS = 3000;

/** Words that the user said, as the engine tells of them. */
export interface Heard {
	text: string;
	interrupted: boolean;
	quietMs: number;
	clean: boolean;
	/** The user has begun to say more, which isn't written down yet. */
	goesOn: boolean;
}

/** One time that a prompt is read out. */
interface Reading {
	/** The sentences that haven't been heard to their end. */
	unheard: Set<number>;
	/** It was everything that the dialog shows. */
	all: boolean;
	/** The one that asks for the answer. */
	last: string;
}

/** What has been said and heard of one prompt. */
interface Talk {
	readonly ask: Ask;
	/** The voice has its read-back, or had it. */
	given: boolean;
	/** The first sentence of its first read-back was heard: words that come later can answer. */
	begun: boolean;
	reading: Reading | null;
	/** The read-back that was heard to its end, until a word that is no answer. */
	heard: Reading | null;
	/** All that its dialog shows was heard once. */
	heardAll: boolean;
	/** "Repeat that" asks for all of it once more. */
	wantsAll: boolean;
	misses: number;
	/** How many answers in a row weren't said clearly on their own. */
	unclear: number;
	/** When each sound that gave no words began and ended, by the clock. */
	lost: { from: number; to: number }[];
	/** Said before the next read-back. */
	first: string[];
	/** Only a no and commands count, until it is read out again. */
	left: boolean;
	/** Words of the user's closed it, and no click. */
	answered: boolean;
}

function newTalk(ask: Ask): Talk {
	return {
		ask,
		given: false,
		begun: false,
		reading: null,
		heard: null,
		heardAll: false,
		wantsAll: false,
		misses: 0,
		unclear: 0,
		lost: [],
		first: [],
		left: false,
		answered: false
	};
}

/** How things stood when the user began to speak. */
export interface Before {
	talk: Talk | null;
	begun: boolean;
	heard: Reading | null;
	/** When that was, by the clock. */
	at: number;
}

/**
 * What the controller does with words:
 * - `done`: nothing more.
 * - `pass`: nothing, and speech that they interrupted goes on.
 * - `stop`, `pause`: the command.
 * - `message`: they are for the model, or a command without a prompt.
 */
export type Verdict = 'done' | 'pass' | 'stop' | 'pause' | 'message';

export interface PromptTalkHooks {
	/** The prompts of this conversation's turn that show now. */
	asks(): Ask[];
	/** The question that shows whether to trust a folder, by its id. */
	trust(): string | null;
	/** The user's words wait to open a turn. */
	starting(): boolean;
	/**
	 * Say something of the conversation's own, and name it. `passing`: it only
	 * leads to an answer, so it isn't said again after a lost connection.
	 */
	say(text: string, passing?: boolean): number;
	/** Drop everything that is being said, or waits to be. */
	hush(): void;
	/** Nothing is being said, nobody speaks, and it may speak now. */
	free(): boolean;
	/** Sound plays that isn't the conversation's. */
	held(): boolean;
	/** Whole replies are read, and so are whole prompts. */
	readsAll(): boolean;
	/** A prompt is about to be asked about. */
	opens(): void;
	/** Whether the user has heard of the prompt, or is hearing of it. */
	asking(on: boolean): void;
	/** It is gone, and `spoken` when words answered it. The next isn't asked about yet. */
	closes(spoken: boolean): void;
}

export class PromptTalk {
	private talk: Talk | null = null;
	/** The prompts that show, in the order that they came. */
	private open: Ask[] = [];
	/** The ones that are no longer asked about, though they may still show. */
	private readonly settled = new Set<string>();
	/** What was said of this prompt and hasn't been heard to its end. */
	private readonly saying = new Set<number>();
	/** The user has been told how to approve. */
	private explained = false;
	/** The question about a folder that the user has been told of. */
	private trustTold: string | null = null;
	/** How many turns have ended without an answer. */
	private turnsOver = 0;

	constructor(private readonly hooks: PromptTalkHooks) {}

	/** A prompt is asked about, or will be as soon as the voice is free. */
	get waiting(): boolean {
		return this.talk !== null;
	}

	/** Look at what shows now. A new prompt is read out by `next`. */
	refresh(): void {
		const asks = this.hooks.asks();
		const byId = new Map(asks.map((ask) => [ask.id, ask]));
		const known = this.open.filter(({ id }) => byId.has(id));
		const ids = new Set(known.map(({ id }) => id));
		this.open = [...known, ...asks.filter(({ id }) => !ids.has(id))];
		for (const id of [...this.settled]) if (!byId.has(id)) this.settled.delete(id);
		if (this.talk && !byId.has(this.talk.ask.id)) this.close();
		this.take();
	}

	/** The turn has ended without an answer, so what still shows of it is for the screen. */
	turnOver(): void {
		this.turnsOver++;
		for (const { id } of this.hooks.asks()) this.settled.add(id);
		if (this.talk) this.close();
	}

	/** "Stop": no to all that the turn asks, and it is over. */
	stopped(): void {
		// One that was just answered keeps that answer.
		for (const ask of this.hooks.asks()) if (!this.settled.has(ask.id)) ask.refuse();
		this.turnOver();
	}

	/** Read the prompt out, if it is time for that. */
	next(): void {
		if (!this.hooks.free()) return;
		if (this.talk) {
			if (!this.talk.given) this.read(this.talk);
			return;
		}
		// Trust in a folder lasts, so it is a click. Without it no turn begins.
		const trust = this.hooks.trust();
		if (!trust || trust === this.trustTold || !this.hooks.starting()) return;
		this.trustTold = trust;
		this.hooks.say(TRUST);
	}

	/** After a pause, or a sound that kept it from listening: what had begun is read again whole. */
	again(): void {
		const { talk } = this;
		if (!talk?.begun) return;
		if (this.saying.size > 0) this.hooks.hush();
		this.restart(talk);
	}

	/** The voice has lost all that it was given, so what is asked counts as not read yet. */
	afresh(): void {
		this.saying.clear();
		if (this.talk) this.talk = newTalk(this.talk.ask);
	}

	/** How things stand, for words that begin now. */
	now(): Before {
		const { talk } = this;
		return { talk, begun: talk?.begun ?? false, heard: talk?.heard ?? null, at: Date.now() };
	}

	// What the voice does.

	/** A sentence can be heard. */
	begins(id: number): void {
		const { talk } = this;
		if (!talk?.reading?.unheard.has(id)) return;
		talk.begun = true;
		if (talk.ask.kind === 'approval') this.explained = true;
	}

	/** A sentence was heard to its end. */
	spoken(id: number): void {
		this.saying.delete(id);
		const { talk } = this;
		const reading = talk?.reading;
		if (!talk || !reading?.unheard.delete(id) || reading.unheard.size > 0) return;
		talk.heard = reading;
		talk.heardAll ||= reading.all;
	}

	/** A sentence couldn't be said, so its read-back never was heard whole. */
	failed(id: number): void {
		this.saying.delete(id);
	}

	/** Everything that was being said is dropped: a read-back among it is due again. */
	hushed(): void {
		const { talk } = this;
		if (talk && [...(talk.reading?.unheard ?? [])].some((id) => this.saying.has(id))) {
			talk.reading = null;
			talk.given = false;
		}
		this.saying.clear();
	}

	/** A click silenced it as it asked. It isn't said again by itself. */
	silenced(): void {
		if (this.talk) this.talk.given = true;
	}

	/**
	 * Sound that began when things stood as `before` gave no words, though there
	 * may have been some. `own`: it was this conversation's own voice.
	 */
	dismissed(own: boolean, before: Before): void {
		const { talk } = this;
		if (!talk) return;
		talk.lost.push({ from: before.at, to: Date.now() });
		if (!own || !talk.heard || talk.left || !this.hooks.free()) return;
		// Asked once more, so what comes after that is a new answer.
		this.tell(talk.heard.last);
		talk.lost = [];
	}

	// What the user says.

	/** What to do with words that began when things stood as `before`. */
	hears(words: Heard, before: Before): Verdict {
		const { talk } = this;
		const gone = before.talk !== talk ? before.talk : null;
		// Said along with the click that closed that prompt.
		if (gone && !gone.answered && this.isOwn(gone.ask, words.text)) return 'pass';
		if (!talk) return 'message';
		if (gone || !before.begun) return this.early(talk, words.text);
		if (this.hooks.held()) return this.whileHeld(talk, words.text);
		return this.reply(talk, words, before);
	}

	/** One of the prompt's own phrases, or a no. */
	private isOwn({ kind, named, phrase }: Ask, text: string): boolean {
		const said = promptPhrase(text);
		if (said === 'no' || said === 'repeat') return true;
		if (said === 'always' && kind === 'approval') return true;
		return named(text) !== null || phrase(text) !== null;
	}

	private stops({ kind, named }: Ask, text: string): boolean {
		if (kind === 'conflict' && named(text)) return false;
		return this.command(text) === 'stop';
	}

	private command(text: string) {
		return readPhrase(text, { paused: false, busy: true, asked: false });
	}

	/** The user hadn't heard what is asked, so no words are an answer. */
	private early(talk: Talk, text: string): Verdict {
		if (this.stops(talk.ask, text)) return 'stop';
		if (!this.isOwn(talk.ask, text)) return 'message';
		this.hooks.hush();
		this.restart(talk);
		return 'done';
	}

	/** Nothing is answered while other sound plays. After it, the read-back comes again. */
	private whileHeld(talk: Talk, text: string): Verdict {
		if (this.stops(talk.ask, text)) return 'stop';
		return this.command(text) === 'pause' ? 'pause' : 'pass';
	}

	private reply(talk: Talk, words: Heard, before: Before): Verdict {
		const { ask } = talk;
		const { text, interrupted } = words;
		const named = ask.named(text);
		if (named) return this.answer(talk, named, words, before);
		const command = this.command(text);
		if (command === 'stop' || command === 'pause') return command;
		const said = promptPhrase(text);
		if (said === 'repeat') return this.repeat(talk);
		const phrase = ask.phrase(text);
		if (phrase) return this.answer(talk, phrase, words, before);
		if (isFiller(text) || (interrupted && ask.lists && isAgreement(text))) return 'pass';
		const answer = ask.words(text);
		if (answer) return this.answer(talk, answer, words, before);
		if (ask.kind === 'limit') {
			// They end the wait, so it isn't asked about again.
			if (interrupted) this.hooks.hush();
			talk.given = true;
			return 'message';
		}
		return this.miss(talk, said === 'always' && ask.kind === 'approval' ? [ONLY_ONCE] : []);
	}

	private repeat(talk: Talk): Verdict {
		this.hooks.hush();
		this.restart(talk);
		talk.wantsAll = true;
		return 'done';
	}

	/** Read it again from its start, with nothing held against the user. */
	private restart(talk: Talk): void {
		talk.misses = 0;
		talk.unclear = 0;
		talk.left = false;
		talk.heard = null;
		talk.given = false;
	}

	private miss(talk: Talk, first: string[]): Verdict {
		if (talk.left) return 'pass';
		this.hooks.hush();
		talk.heard = null;
		talk.unclear = 0;
		talk.misses++;
		if (talk.misses < MOST_MISSES) {
			talk.first = first;
			talk.given = false;
		} else {
			this.leave(talk, [...first, LEFT]);
		}
		return 'done';
	}

	/** Leave it for the screen, and say why. */
	private leave(talk: Talk, why: string[]): void {
		talk.given = talk.left = true;
		talk.heard = null;
		for (const text of why) this.tell(text);
	}

	/** Words that are an answer, if they may be. */
	private answer(talk: Talk, answer: Answer, words: Heard, before: Before): Verdict {
		const { needs } = answer;
		if (talk.left && needs !== 'nothing') return 'pass';
		if (answer.refused) {
			this.hooks.hush();
			talk.given = true;
			this.tell(answer.refused);
			return 'done';
		}
		const whole = before.heard !== null && before.heard === talk.heard;
		// What the user says next may take a yes back. If it doesn't, all is read again.
		if (needs === 'whole' && (!whole || words.goesOn)) {
			this.hooks.hush();
			talk.unclear = 0;
			talk.given = false;
			return 'done';
		}
		const missing = talk.lost.some((l) => l.from <= before.at && before.at - l.to < LOST_MS);
		const alone = !words.interrupted && words.quietMs >= QUIET_MS && !missing;
		const clear = needs === 'nothing' || (words.clean && (needs === 'clear' || alone));
		if (clear) void this.accept(talk, answer);
		else {
			this.hooks.hush();
			talk.given = true;
			talk.lost = [];
			this.tell(talk.unclear++ === 0 ? ONCE_MORE : WAIT_FIRST);
		}
		return 'done';
	}

	private async accept(talk: Talk, answer: Answer): Promise<void> {
		const { id } = talk.ask;
		const { turnsOver } = this;
		talk.answered = true;
		// It may show for a while yet, and is answered all the same.
		this.settled.add(id);
		this.hooks.hush();
		this.close(answer.echo);
		this.take();
		try {
			await answer.give();
		} catch {
			if (turnsOver === this.turnsOver) this.didntWork(id, answer.failed);
		}
	}

	/** An answer had no effect. Its prompt is on screen still, unless a click was faster. */
	private didntWork(id: string, why = FAILED): void {
		const ask = this.hooks.asks().find((a) => a.id === id);
		if (!ask) return;
		if (this.talk) return void this.hooks.say(why);
		this.settled.delete(id);
		this.hooks.opens();
		this.talk = { ...newTalk(ask), begun: true };
		this.hooks.asking(true);
		this.leave(this.talk, [why]);
	}

	// One prompt after another.

	/** Take up the oldest prompt, if none is. */
	private take(): void {
		if (this.talk) return;
		const ask = this.open.find(({ id }) => !this.settled.has(id));
		if (!ask) return;
		this.hooks.opens();
		this.talk = newTalk(ask);
	}

	/** The prompt is gone, or answered with words that are said back. */
	private close(echo?: string): void {
		const spoken = this.talk?.answered ?? false;
		if (this.saying.size > 0) this.hooks.hush();
		this.talk = null;
		this.hooks.asking(false);
		if (echo) this.hooks.say(echo);
		this.hooks.closes(spoken);
	}

	private read(talk: Talk): void {
		const { ask } = talk;
		const all = this.hooks.readsAll() && (talk.wantsAll || !talk.heardAll);
		const amount = all ? 'all' : talk.heardAll ? 'again' : 'short';
		const sentences = ask.readBack(amount);
		const explain = ask.kind === 'approval' && (talk.begun || !this.explained);
		const said = [...talk.first, ...(explain ? [SAY_APPROVE] : []), ...sentences];
		talk.given = true;
		talk.first = [];
		talk.wantsAll = false;
		talk.heard = null;
		this.hooks.asking(true);
		talk.reading = {
			unheard: new Set(said.map((text) => this.tell(text))),
			all,
			last: sentences.at(-1) ?? ''
		};
	}

	private tell(text: string): number {
		const id = this.hooks.say(text, true);
		this.saying.add(id);
		return id;
	}
}
