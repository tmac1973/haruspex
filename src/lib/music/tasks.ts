/**
 * The request fields every ACE-Step server takes for a task on a song:
 * ace-server's `/synth` and llama-toolchest's music jobs name them alike.
 * Shared by both backends, which add their own fields around them.
 */

import {
	MUSIC_TASKS,
	type MusicInput,
	type MusicRequest,
	type MusicTask
} from '#lib/music/types.ts';
import type { UploadFile } from '#lib/ipc/gen/UploadFile.ts';

/** The task's fields; none for `text2music`, which is the default. */
export function taskFields(req: MusicRequest): Record<string, unknown> {
	const task = req.task ?? 'text2music';
	if (task === 'text2music') return {};
	const out: Record<string, unknown> = { task_type: task };
	if (req.tracks?.length) out.track = req.tracks.join(' | ');
	if (task === 'cover' && req.coverStrength !== undefined) {
		out.audio_cover_strength = req.coverStrength;
	}
	if (task === 'repaint' || task === 'lego') {
		if (req.repaintStart !== undefined) out.repainting_start = req.repaintStart;
		if (req.repaintEnd !== undefined) out.repainting_end = req.repaintEnd;
	}
	return out;
}

/** True for a task that works on a source song; a cover of a score has none. */
export function onSource(req: MusicRequest): boolean {
	return (req.task ?? 'text2music') !== 'text2music' && !req.score;
}

function upload(field: string, input: MusicInput): UploadFile {
	return {
		field,
		filename: input.name,
		hash: 'hash' in input ? input.hash : null,
		cache: 'hash' in input ? 'audio' : null,
		bytes: 'bytes' in input ? input.bytes : null
	};
}

/** The songs to send, as the parts both servers read: `audio` and `ref_audio`. */
export function uploadsOf(req: MusicRequest): UploadFile[] {
	const out: UploadFile[] = [];
	if (req.source) out.push(upload('audio', req.source));
	if (req.reference) out.push(upload('ref_audio', req.reference));
	return out;
}

/**
 * Whether a model takes a song sent with a request: what toolchest says
 * (`meta.uploads`), else the guess for a build that doesn't say: ACE Music,
 * the one that lists `retake`, refuses every upload. Rust's `takes_songs` is
 * the same rule.
 */
export function takesSongs(listed: string[], said: boolean | null = null): boolean {
	return said ?? !listed.includes('retake');
}

/**
 * Whether a model's covers take a score: what toolchest says (`meta.score`),
 * else the same guess as `takesSongs`: ACE Music, the one that lists
 * `retake`, writes scores. Rust's `writes_scores`.
 */
export function writesScores(listed: string[], said: boolean | null = null): boolean {
	return said ?? listed.includes('retake');
}

/** The longest new song a model makes when it doesn't say. */
export const DEFAULT_MAX_SECONDS = 240;

/** Why a song can't go with a request to such a model. Rust's `NO_SONGS`. */
export const NO_SONGS =
	"The music model in Settings → Music generation only makes new songs from a description; it can't take a song to work from.";

/** The tasks a server listed, in our order; `text2music` alone when it listed none. */
export function knownTasks(listed: string[]): MusicTask[] {
	const tasks = MUSIC_TASKS.filter((t) => listed.includes(t));
	return tasks.length ? tasks : ['text2music'];
}
