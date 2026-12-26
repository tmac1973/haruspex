/**
 * Something that a turn asks its user, as a spoken conversation sees it: what
 * is read out, and which words answer it. Whether an answer counts is for
 * `promptTalk`.
 */
import { promptPhrase, type PromptPhrase } from '#lib/audio/conversation/phrases.ts';
import { REST_ON_SCREEN } from '#lib/audio/conversation/speechFeed.ts';

/**
 * How much of a prompt is read out:
 * - `short`: what it is about, and that there is more on screen.
 * - `all`: everything that the dialog shows.
 * - `again`: the short one, for ears that have heard it all.
 */
export type ReadAmount = 'short' | 'all' | 'again';

/** An answer in the user's words, which hasn't been given yet. */
export interface Answer {
	/**
	 * What must be true of the words, each adding to the one before:
	 * - `nothing`: a refusal, which is always safe;
	 * - `clear`: none of them can be missing;
	 * - `alone`: they weren't said over speech or just after it, and nothing just before them was lost;
	 * - `whole`: the whole read-back was heard before them, and nothing more is being said.
	 */
	needs: 'nothing' | 'clear' | 'alone' | 'whole';
	/** What is said back of it. */
	echo?: string;
	/** Why only the screen can take it now, for the user. */
	refused?: string;
	/** Give it. Rejects when it had no effect. */
	give(): Promise<void>;
	/** What is said then, if the prompt is still open and there is more to say than that. */
	failed?: string;
}

/** Something that a turn asks its user. */
export interface Ask {
	/** Stays the same while it is open. */
	readonly id: string;
	/** `approval`: something happens at a yes. The others name their choices. */
	readonly kind: 'approval' | 'conflict' | 'limit' | 'question';
	/** Its read-back lists what can be picked, so "okay" over it only shows that the user listens. */
	readonly lists?: boolean;
	/** What is said, sentence by sentence. The last one asks for the answer. */
	readBack(amount: ReadAmount): string[];
	/** The answer that comes before any command: an option's label, or "cancel" where that is a choice. */
	named(text: string): Answer | null;
	/** The answer that one of its own phrases gives, or a no. */
	phrase(text: string): Answer | null;
	/** The answer that any other words are. Null when they are none. */
	words(text: string): Answer | null;
	/** Say no to it, because the turn is to stop. */
	refuse(): void;
}

/** So many characters of a text are read out, unless whole replies are. */
export const MOST_READ = 160;
export const SHALL_I = 'Shall I?';
export const WHICH_ONE = 'Which one?';

/** The first part of `text`, and whether there is more. */
export function cut(text: string): { start: string; more: boolean } {
	const whole = text.trim();
	if (whole.length <= MOST_READ) return { start: whole, more: false };
	const space = whole.lastIndexOf(' ', MOST_READ);
	return { start: whole.slice(0, space > MOST_READ / 2 ? space : MOST_READ), more: true };
}

export const closed = (sentence: string): string =>
	/[.!?…:]["'”’)]*$/.test(sentence) ? sentence : `${sentence}.`;

/** `before` with the first part of `text`, as `aloud` says it. */
export function opening(
	before: string,
	text: string,
	aloud: (text: string) => string,
	amount: ReadAmount
) {
	const { start, more } = cut(text);
	const said = [closed(`${before} ${start.split('\n').map(aloud).filter(Boolean).join('. ')}`)];
	return more && amount !== 'again' ? [...said, REST_ON_SCREEN] : said;
}

/** Answers by the phrase that gives each. */
export type Phrases = Partial<Record<PromptPhrase, Answer>>;

export function answerIn(phrases: Phrases, text: string): Answer | null {
	const said = promptPhrase(text);
	return (said && phrases[said]) ?? null;
}

/** Give an answer that nobody waits for. The prompt may be gone by now. */
export async function give(answer: () => Promise<void>): Promise<void> {
	await answer().catch(() => {});
}
