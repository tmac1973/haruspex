/** What a turn asks its user to choose: an answer to a question, or a way to go on. */
import type { CheckpointEvent } from '#lib/agent/turnTypes.ts';
import {
	answerIn,
	closed,
	cut,
	give,
	MOST_READ,
	WHICH_ONE,
	type Answer,
	type Ask,
	type Phrases,
	type ReadAmount
} from '#lib/audio/conversation/ask.ts';
import { promptPhrase } from '#lib/audio/conversation/phrases.ts';
import { splitSentences } from '#lib/audio/conversation/sentences.ts';
import { REST_ON_SCREEN } from '#lib/audio/conversation/speechFeed.ts';
import { proseAloud, proseLines, spellOut } from '#lib/audio/conversation/spelledOut.ts';
import type { ConversationTarget } from '#lib/audio/conversation/target.ts';
import { normalise } from '#lib/audio/dictation.ts';
import type { PromptAnswer } from '#lib/engine/types.ts';
import type { UserQuestionOption } from '#lib/stores/userQuestion.svelte.ts';
import { basename } from '#lib/utils/basename.ts';
import { joinWords } from '#lib/utils/joinWords.ts';

/** An ask whose answers each have a phrase of their own. */
function choices(
	ask: Pick<Ask, 'id' | 'kind' | 'lists' | 'readBack' | 'refuse'>,
	answers: Phrases
): Ask {
	return {
		...ask,
		named: (text) => (promptPhrase(text) === 'cancel' ? answerIn(answers, text) : null),
		phrase: (text) => answerIn(answers, text),
		words: () => null
	};
}

export function askConflict(
	id: string,
	path: string,
	answer: (a: PromptAnswer) => Promise<void>
): Ask {
	const choose = (choice: 'overwrite' | 'counter' | 'cancel') => () =>
		answer({ kind: 'file-conflict', choice });
	const cancel: Answer = { needs: 'nothing', give: choose('cancel') };
	return choices(
		{
			id,
			kind: 'conflict',
			readBack: (amount) => [
				`${spellOut(amount === 'all' ? path : basename(path))} already exists.`,
				'I can overwrite it, keep both, or cancel.',
				WHICH_ONE
			],
			refuse: () => void give(cancel.give)
		},
		{
			overwrite: { needs: 'whole', give: choose('overwrite') },
			keepBoth: { needs: 'alone', give: choose('counter') },
			cancel,
			no: cancel
		}
	);
}

export function askLimit(id: string, event: CheckpointEvent, target: ConversationTarget): Ask {
	const decide = (action: 'continue' | 'wrap_up'): Answer => ({
		needs: 'alone',
		give: async () => target.resolveCheckpoint({ action })
	});
	const why =
		event.kind === 'step_limit'
			? `It has taken ${event.stepsTaken} steps.`
			: `It may be stuck: ${event.detail.replace(/_/g, ' ')}.`;
	const wrapUp = decide('wrap_up');
	return choices(
		{
			id,
			kind: 'limit',
			lists: true,
			readBack: () => [why, 'I can keep going or wrap up.', WHICH_ONE],
			// Stopping the turn ends the pause.
			refuse: () => {}
		},
		{ keepGoing: decide('continue'), wrapUp, no: wrapUp }
	);
}

const NUMBERS = 'one two three four five six seven eight nine ten eleven twelve'.split(' ');
const ORDINALS =
	'first second third fourth fifth sixth seventh eighth ninth tenth eleventh twelfth'.split(' ');
/** What a speech model may write for a number that is said alone. */
const HEARD_AS: Record<string, number> = { won: 0, to: 1, too: 1, for: 3 };

/** "two", "number two", "option two". */
const NUMBERED = /^(?:option )?(?:number )?(\S+)$/;
/** "second", "the second one". */
const PLACED = /^(?:the )?(\S+)(?: (?:one|option))?$/;

/** Which option `words` counts to, from 0, or -1. */
function optionAt(words: string): number {
	const number = NUMBERED.exec(words)?.[1] ?? '';
	if (NUMBERS.includes(number)) return NUMBERS.indexOf(number);
	if (/^\d{1,2}$/.test(number)) return Number(number) - 1;
	const place = ORDINALS.indexOf(PLACED.exec(words)?.[1] ?? '');
	return place >= 0 ? place : (HEARD_AS[words] ?? -1);
}

/** The symbols that tell "C#" from "C", and "-1" from "+1". */
const signs = (text: string): string =>
	(text.replace(/−/g, '-').match(/[+#]|(?<![\p{L}\p{N}])-(?=\d)/gu) ?? []).join('');

/** The option whose label `text` is. Null when none is, or it could be several. */
function labelled(text: string, options: UserQuestionOption[]): UserQuestionOption | null {
	const said = signs(text);
	const all = options.filter(
		(o) => normalise(o.label) === normalise(text) && ['', signs(o.label)].includes(said)
	);
	const exact = all.filter((o) => signs(o.label) === said);
	const [only, other] = exact.length > 0 ? exact : all;
	return only && !other ? only : null;
}

export interface Question {
	question: string;
	body: string | null;
	options: UserQuestionOption[];
	allowMultiple: boolean;
	/** The MCP server that asks. */
	askedBy?: string;
	/** The answer that turns it down. */
	decline?: string;
}

/** The labels that `text` picks: one, or several joined with "and" where that is allowed. */
function picked(text: string, { options, allowMultiple }: Question): string[] | null {
	const one = (words: string): string | null => {
		const named = labelled(words, options);
		if (named || /[-+−]\s*\d/.test(words)) return named?.label ?? null;
		return options[optionAt(normalise(words))]?.label ?? null;
	};
	const whole = one(text);
	if (whole !== null) return [whole];
	if (!allowMultiple) return null;
	const parts = text.split(/,|\band\b/i).filter((part) => normalise(part) !== '');
	const labels = parts.map(one);
	if (parts.length === 0 || labels.includes(null)) return null;
	return options.map((o) => o.label).filter((label) => labels.includes(label));
}

/** So much of the user's own words is said back. */
const MOST_ECHOED = 60;

/** The first of `sentences`, as many as are read out. Only a long first one is cut itself. */
function opened(sentences: string[]): string[] {
	const [first, ...others] = sentences;
	const read = first === undefined ? [] : [cut(first).start];
	let length = first?.length ?? 0;
	for (const sentence of others) {
		length += sentence.length;
		if (length > MOST_READ) break;
		read.push(sentence);
	}
	return read;
}

function readQuestion(q: Question, amount: ReadAmount): string[] {
	const all = amount === 'all';
	const text = splitSentences(q.question).map((s) => s.trim());
	if (q.askedBy) text.unshift(`${q.askedBy} asks:`);
	// Its last sentence is what the user answers, so nothing comes after it.
	if (q.options.length === 0) {
		return [...(all ? proseLines(q.body ?? '') : []), ...text.map((s) => proseAloud(s))];
	}
	const read = all ? text : opened(text);
	const left = !all && (q.body !== null || read.join('') !== text.join(''));
	const best = q.options.filter((o) => o.recommended).map((o) => proseAloud(o.label));
	return [
		...read.map((s) => closed(proseAloud(s))),
		...(all ? proseLines(q.body ?? '') : []),
		...(left && amount !== 'again' ? [REST_ON_SCREEN] : []),
		...(q.allowMultiple ? ['You can pick several.'] : []),
		...q.options.flatMap((o, i) => {
			const number = NUMBERS[i] ?? String(i + 1);
			const label = `${number[0].toUpperCase()}${number.slice(1)}: ${proseAloud(o.label)}`;
			return [closed(label), ...(all && o.description ? proseLines(o.description) : [])];
		}),
		...(best.length > 0 ? [`I'd pick ${joinWords(best)}.`] : []),
		q.allowMultiple ? 'Which ones?' : WHICH_ONE
	];
}

export function askQuestion(
	id: string,
	q: Question,
	answer: (a: PromptAnswer) => Promise<void>
): Ask {
	const pick = (labels: string[]): Answer => ({
		needs: 'clear',
		echo: `Okay, ${joinWords(labels.map(proseAloud))}.`,
		give: () => answer({ kind: 'question', answer: { kind: 'selected', labels } })
	});
	return {
		id,
		kind: 'question',
		lists: q.options.length > 0,
		readBack: (amount) => readQuestion(q, amount),
		named: (text) => {
			const option = labelled(text, q.options);
			return option ? pick([option.label]) : null;
		},
		phrase: (text) => {
			const labels = picked(text, q);
			if (!labels && q.decline && normalise(text) === normalise(q.decline)) {
				return pick([q.decline]);
			}
			return labels && pick(labels);
		},
		words: (said) => {
			// A server keeps the words as a value, without the speech model's full stop.
			const text = q.askedBy ? said.replace(/\.$/, '') : said;
			return {
				needs: 'clear',
				echo: text.length < MOST_ECHOED ? closed(`Okay, ${text}`) : 'Okay.',
				give: () => answer({ kind: 'question', answer: { kind: 'freeText', text } })
			};
		},
		// Stopping the turn takes the question away.
		refuse: () => {}
	};
}
