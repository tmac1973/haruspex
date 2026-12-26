/**
 * The short phrases that a spoken conversation doesn't take for a message.
 * Each counts only when it is all that was said: "stop" is a command, and
 * "stop the server when the tests finish" is for the model. English only.
 */
import { normalise } from '#lib/audio/dictation.ts';

/** What an utterance means, or null when it is a message. */
export type Meaning = 'stop' | 'pause' | 'resume' | 'readOn' | 'ignore';

export interface PhraseContext {
	/** "Hold on" was said, so only a phrase that ends the pause counts. */
	paused: boolean;
	/** It was said over speech, or while a turn runs. */
	busy: boolean;
	/** The last sentence spoken was a question, so "yeah" is its answer. */
	asked: boolean;
}

const COMMANDS: [Meaning, string[]][] = [
	['stop', ['stop', 'stop it', 'please stop', 'cancel', 'cancel that']],
	['pause', ['hold on', 'hold on a second', 'pause']],
	['readOn', ['read the rest', 'read it all', 'read the whole thing']]
];
const RESUME = ["i'm back", 'im back', 'i am back', 'resume', 'carry on'];
const AGREEMENT = ['ok', 'o k', 'okay', 'right', 'yeah', 'yep', 'sure', 'got it', 'i see'];
/** "Mm", "mhm", "mm-hm", "mm-hmm", "uh-huh", "hmm", "um" and "uh", however long they are written. */
const FILLER = /^(?:m+|h+m+|m+ ?h+m+|u+h+ ?h+u+h+|u+m+|u+h+)$/;
/** "Uh-uh", which is a no. */
const NO = 'uh uh';

/** The words of `text`, once if they are only a phrase said again ("stop, stop"). */
function phraseOf(text: string): string {
	return normalise(text).replace(/^(.+?)(?: \1)+$/, '$1');
}

export function readPhrase(text: string, { paused, busy, asked }: PhraseContext): Meaning | null {
	const phrase = phraseOf(text);
	if (paused) return RESUME.includes(phrase) ? 'resume' : 'ignore';
	if (FILLER.test(phrase) && normalise(text) !== NO) return 'ignore';
	if (AGREEMENT.includes(phrase)) return busy && !asked ? 'ignore' : null;
	return COMMANDS.find(([, phrases]) => phrases.includes(phrase))?.[0] ?? null;
}
