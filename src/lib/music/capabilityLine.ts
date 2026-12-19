/**
 * What a music model can do, as one line: for its row in Settings → Music
 * generation and for the music tools' `model` argument, in the words of
 * `edit_music`'s actions.
 */

import type { MusicCaps, MusicTask } from '#lib/music/types.ts';

/** The edit actions each task gives, in the order the line says them. */
const EDITS: [MusicTask, string][] = [
	['cover', 'restyle'],
	['repaint', 'redo and extend'],
	['lego', 'add instruments'],
	['extract', 'pull out instruments'],
	['complete', 'complete instruments']
];

/** ", up to 10 min" for a model that says how long its songs can be. */
function longest(caps: MusicCaps): string {
	const s = caps.maxSeconds;
	if (!s) return '';
	return s % 60 === 0 ? `, up to ${s / 60} min` : `, up to ${s} s`;
}

export function musicCapabilityLine(caps: MusicCaps): { text: string; title?: string } {
	const scores = [
		...(caps.score ? ['covers from a score'] : []),
		...(caps.tasks.includes('retake') ? ['retakes'] : [])
	];
	if (!caps.uploads) {
		return {
			text:
				(scores.length ? ['new songs', ...scores].join(', ') : 'new songs only') + longest(caps),
			title: "It takes no song to work from, so it can't edit one or borrow its style."
		};
	}
	const edits = EDITS.filter(([t]) => caps.tasks.includes(t)).map(([, say]) => say);
	return {
		text: ['new songs', ...edits, ...scores, 'style references'].join(', ') + longest(caps)
	};
}
