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

export function musicCapabilityLine(caps: MusicCaps): { text: string; title?: string } {
	if (!caps.uploads) {
		return {
			text: 'new songs only',
			title: "It takes no song to work from, so it can't edit one or borrow its style."
		};
	}
	const edits = EDITS.filter(([t]) => caps.tasks.includes(t)).map(([, say]) => say);
	return { text: ['new songs', ...edits, 'style references'].join(', ') };
}
