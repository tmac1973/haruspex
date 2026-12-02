/**
 * Formatting helpers for finished music tasks, shared by `_musicJob.ts` and
 * `#lib/tasks/noticeText.ts` without pulling the task store into the cycle.
 */
import { audioSrc } from '#lib/audio/url.ts';
import type { MusicResult } from '#lib/music/types.ts';
import { NOT_SAVED_LINE } from '#lib/agent/tools/_imageAnswer.ts';

/** A `music` task's result, from which its notice and its card are made. */
export interface MusicTaskResult {
	hash: string;
	mime: string;
	title: string;
	durationSec: number;
	seed: number;
	model: string;
	/** Which backend made it; absent from a task finished before it was kept. */
	servedBy?: string;
	bpm?: number;
	key?: string;
	notes: string[];
	/** How saving went, as the answer says it; null when nothing was saved. */
	saved: string | null;
}

/** What a song's answer says about it. */
export type SongFacts = Pick<MusicResult, 'durationSec' | 'bpm' | 'key' | 'seed'> & {
	servedBy?: string;
};

/** What a song's answer says about it: its length, tempo, key, seed and backend. */
function summary(made: SongFacts, title: string) {
	const facts = [
		`${Math.round(made.durationSec)} s`,
		made.bpm ? `${made.bpm} bpm` : '',
		made.key ?? '',
		`seed ${made.seed}`,
		made.servedBy ? `backend: ${made.servedBy}` : ''
	].filter(Boolean);
	return `Made "${title}" (${facts.join(', ')}).`;
}

/**
 * The answer for a finished song, the same from the tool and from a
 * background task's notice: what was made, the player line to place, how
 * saving went, and what was changed on the way.
 */
export function musicAnswerText(o: {
	made: SongFacts & Pick<MusicResult, 'url'>;
	title: string;
	saved: string | null;
	notes: string[];
}): string {
	const lines = [summary(o.made, o.title), `Put ![${o.title}](${o.made.url}) in your answer.`];
	lines.push(o.saved ?? NOT_SAVED_LINE);
	return [...lines, ...o.notes].join(' ');
}

/** The URL a finished task's song plays from. */
export function songUrl(r: MusicTaskResult): string {
	return audioSrc(r.hash) ?? '';
}
