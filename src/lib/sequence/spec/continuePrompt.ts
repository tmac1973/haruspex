/**
 * The prompt for a clip that continues another from its last second.
 *
 * The server holds the source's last second, picture and sound, and the
 * model plans the whole new clip from its prompt, held second included. So a
 * spoken line in that prompt has to start with exactly the words said in the
 * held second: quote fewer and the speech starts mid-sentence, quote more and
 * the words are said twice (llama-toolchest's "Continue prompts" guide).
 *
 * A section's prompt is used for each of its clips, and its quoted words
 * belong to its first clip. A continuation drops them and says what the held
 * second has instead, from `HeldSpeech`: known words, silence, or unknown.
 * Today that is a guess from the source's prompt and sound (`guessHeld`);
 * when llama-toolchest returns the held second's words (#751), the backend
 * puts them on the result and they are used as they are.
 */
import type { HeldSpeech } from '#lib/videogen/types.ts';

/** A quoted span: straight or curly double quotes. */
const QUOTED = /["“][^"”]*["”]/g;
/** Marks a quoted span while sentences are split. */
const MARK = '\u0000';

export function hasQuotedSpeech(prompt: string): boolean {
	return prompt.match(QUOTED) !== null;
}

/**
 * Words that put speech in a scene. LTX makes someone talk from "after
 * speaking, he walks on" as readily as from a quote (live run, #1173).
 */
const SPEAKING =
	/\b(say|says|said|saying|speak|speaks|speaking|spoke|talk|talks|talking|tell|tells|telling|ask|asks|asking|whisper|whispers|whispering|shout|shouts|shouting|reply|replies|replying|mutter|mutters|muttering|voice|line|words)\b/i;

/**
 * `prompt` without what quotes speech or speaks of it: each clause that
 * does is dropped, so "He walks on, saying: …" keeps "He walks on."
 */
export function withoutSpeech(prompt: string): string {
	// A quote that ends a sentence ends the sentence it is in.
	const masked = prompt.replace(QUOTED, (q) => (/[.!?…]["”]$/.test(q) ? `${MARK}.` : MARK));
	return masked
		.split(/(?<=[.!?])\s+/)
		.map(clean)
		.filter(Boolean)
		.join(' ');
}

/** One sentence without its speaking clauses, or '' when none is left. */
function clean(sentence: string): string {
	const body = sentence.trim().replace(/[.!?]+$/, '');
	const kept = body.split(/\s*[,;:]\s*/).filter((c) => c && !c.includes(MARK) && !SPEAKING.test(c));
	if (!kept.length) return '';
	const text = kept.join(', ');
	return `${text.charAt(0).toUpperCase()}${text.slice(1)}.`;
}

/**
 * What the clip sounds like once no one talks, said as what is heard: a
 * prompt that only says "no more words" still gets a mumble.
 */
const QUIET = 'Nobody talks; the only sound is the place itself.';

/** What a continuation leaves out, with the section's own negative prompt. */
export function continuationNegative(prompt: string, negative?: string): string | undefined {
	if (!hasQuotedSpeech(prompt)) return negative;
	return [negative?.trim(), 'talking, speech, voices, mumbling'].filter(Boolean).join(', ');
}

/**
 * What the held second of `source` most likely says, without hearing it: a
 * clip with no sound, or one whose prompt quotes no speech, ends in silence.
 */
export function guessHeld(source: { prompt: string; hasAudio: boolean }): HeldSpeech {
	if (!source.hasAudio || !hasQuotedSpeech(source.prompt)) return { kind: 'silent' };
	return { kind: 'unknown' };
}

/** The prompt for a clip continuing one whose held second has `held`. */
export function continuationPrompt(prompt: string, held: HeldSpeech): string {
	const quoted = hasQuotedSpeech(prompt);
	const scene = quoted ? withoutSpeech(prompt) : prompt.trim();
	const parts = ['The shot carries on without a cut.', scene];
	if (held.kind === 'words' && held.text.trim()) {
		const words = held.text.trim().replace(/^[.…\s]+/, '');
		parts.push(`The speaker finishes the line: "…${words}" Then ${lower(QUIET)}`);
	} else if (held.kind === 'unknown') {
		parts.push(`The speaker finishes the sentence already under way. Then ${lower(QUIET)}`);
	} else if (quoted) {
		parts.push(QUIET);
	}
	return parts.filter(Boolean).join(' ');
}

const lower = (s: string) => s.charAt(0).toLowerCase() + s.slice(1);
