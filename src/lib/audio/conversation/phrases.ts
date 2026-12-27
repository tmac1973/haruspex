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
	['pause', ['hold on', 'hold on a second', 'pause']]
];
/** "Read the rest", "keep reading", "can you start reading again". */
const READ_ON =
	/^(?:(?:can|could|would) you )?(?:please )?(?:read (?:on|the rest|it all|the whole thing)|(?:keep|continue|resume|start|go on|carry on) (?:reading|talking|speaking)(?: again)?)(?: please)?$/;
/** What a phrase says while a prompt waits for an answer. */
export type PromptPhrase =
	'yes' | 'always' | 'no' | 'repeat' | 'overwrite' | 'keepBoth' | 'cancel' | 'keepGoing' | 'wrapUp';

const PROMPT_PHRASES: [PromptPhrase, string[]][] = [
	['yes', ['approve', 'approved', 'yes approve', 'yes do it', 'yes run it', 'yes send it']],
	['always', ['always', 'always allow', 'always allow it', 'allow always', 'always approve']],
	['no', ['no', "no don't", "don't", 'deny', 'discard']],
	['repeat', ['say that again', 'repeat that', 'ask again']],
	// Speech models often write "override" for "overwrite".
	['overwrite', ['overwrite', 'overwrite it', 'override', 'override it']],
	['keepBoth', ['keep both']],
	['cancel', ['cancel']],
	['keepGoing', ['keep going', 'continue', 'carry on']],
	['wrapUp', ['wrap up', 'finish']]
];
const RESUME = ["i'm back", 'im back', 'i am back', 'resume', 'carry on'];
const AGREEMENT = ['ok', 'o k', 'okay', 'right', 'yeah', 'yep', 'sure', 'got it', 'i see'];
/**
 * A word that is only a sound: "mm", "mhm", "hmm", "uhhuh", "um" and "uh", however
 * long they are written, and "oh", "ah", "oof", "ugh", "oops" and "ha", which
 * the speech models also write for a cough.
 */
const SOUND = /^(?:m+|m*h+m+|u+h+(?:u+h+)?|u+m+|o+h+|a+h+|o{2,}f+|u+g+h+|o+ps|h+a+h*)$/;
const UH_HUH = /\bu+h+ h+u+h+\b/g;
/** What the speech models write for a breath or a cough, too sure of it to be told by that. */
const THANKS = 'thank you';
/** They write this for a noise too, but it can be an answer. */
const UNSURE = "i don't know";
/** "Uh-uh", which is a no. */
const NO = 'uh uh';

/** The words of `text`, once if they are only a phrase said again ("stop, stop"). */
function phraseOf(text: string): string {
	return normalise(text).replace(/^(.+?)(?: \1)+$/, '$1');
}

const saysNo = (text: string): boolean => normalise(text) === NO;

/** "Mm", "oh", "thank you" and the like, which never are an answer. */
export function isFiller(text: string): boolean {
	const phrase = phraseOf(text);
	if (phrase === THANKS) return true;
	if (saysNo(text) || phrase.includes(NO)) return false;
	return phrase
		.replace(UH_HUH, 'uhhuh')
		.split(' ')
		.every((word) => SOUND.test(word));
}

/** "Okay", "yeah" and the like. */
export function isAgreement(text: string): boolean {
	return AGREEMENT.includes(phraseOf(text));
}

/** What all of `text` says as an answer to a prompt, or null. */
export function promptPhrase(text: string): PromptPhrase | null {
	if (saysNo(text)) return 'no';
	const phrase = phraseOf(text);
	return PROMPT_PHRASES.find(([, phrases]) => phrases.includes(phrase))?.[0] ?? null;
}

export function readPhrase(text: string, { paused, busy, asked }: PhraseContext): Meaning | null {
	const phrase = phraseOf(text);
	if (paused) return RESUME.includes(phrase) ? 'resume' : 'ignore';
	if (isFiller(text)) return 'ignore';
	if (isAgreement(text)) return busy && !asked ? 'ignore' : null;
	if (phrase === UNSURE) return asked ? null : 'ignore';
	if (READ_ON.test(phrase)) return 'readOn';
	return COMMANDS.find(([, phrases]) => phrases.includes(phrase))?.[0] ?? null;
}
