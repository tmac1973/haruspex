/**
 * Formatting helpers for finished video tasks, shared by `_videoJob.ts` and
 * `#lib/tasks/noticeText.ts` without pulling the task store into the cycle.
 */
import { videoSrc } from '#lib/videogen/url.ts';
import type { VideoResult } from '#lib/videogen/types.ts';
import { clipSeconds } from '#lib/videogen/fit.ts';
import { costPart, NOT_SAVED_LINE } from '#lib/agent/tools/_imageAnswer.ts';

/** A `video` task's result, from which its notice and its card are made. */
export interface VideoTaskResult {
	hash: string;
	mime: string;
	title: string;
	width: number;
	height: number;
	frames: number;
	fps: number;
	seed: number;
	model: string;
	/** Which backend made it; absent from a task finished before it was kept. */
	servedBy?: string;
	/** What it cost, from a backend that charges. */
	costUsd?: number;
	/** Missing in results saved before clips were probed for sound. */
	hasAudio?: boolean;
	notes: string[];
	/** How saving went, as the answer says it; null when nothing was saved. */
	saved: string | null;
	/** The size it was before, for an upscaled clip. */
	upscaledFrom?: { width: number; height: number };
}

/**
 * The answer for a finished clip, in the notice its task sends: what was
 * made, the player line to place, how saving went, and what was changed on
 * the way.
 */
export function videoAnswerText(o: {
	made: Pick<VideoResult, 'width' | 'height' | 'frames' | 'fps' | 'model' | 'seed' | 'url'> & {
		hasAudio?: boolean;
		servedBy?: string;
		costUsd?: number;
	};
	title: string;
	saved: string | null;
	notes: string[];
	upscaledFrom?: { width: number; height: number };
}): string {
	const m = o.made;
	const sound = m.hasAudio === undefined ? '' : m.hasAudio ? ', with sound' : ', no sound';
	const from = o.upscaledFrom;
	const backend = (m.servedBy ? `, backend: ${m.servedBy}` : '') + costPart(m.costUsd);
	const lines = [
		from
			? `Upscaled clip ready (${from.width}×${from.height} → ${m.width}×${m.height}, ${clipSeconds(m.frames, m.fps)} s, ${m.model}${sound}${backend}).`
			: `Video ready (${m.width}×${m.height}, ${clipSeconds(m.frames, m.fps)} s, ${m.model}, seed ${m.seed}${sound}${backend}).`,
		`Put ![${o.title}](${m.url}) in your answer.`
	];
	lines.push(o.saved ?? NOT_SAVED_LINE);
	return [...lines, ...o.notes].join(' ');
}

/** The URL a finished task's clip plays from. */
export function clipUrl(r: VideoTaskResult): string {
	return videoSrc(r.hash) ?? '';
}
