/**
 * What the model is told about a picture it made: the tools' answers, and the
 * notice turn a background task's picture arrives in, word for word the same.
 * No tool registers here, so the notice text can import it.
 */

import { keptBothNote } from '#lib/agent/tools/_keptBoth.ts';
import { formatUsd } from '#lib/utils/format.ts';

/**
 * The line telling the model where the picture goes. It also says the picture
 * is the answer: one of a fox otherwise reads as an answer about foxes, and
 * the model goes off to search for photos to put beside it.
 */
export function placeLine(markdown: string): string {
	return `Put ${markdown} in your answer where it belongs; it needs no other images.`;
}

/**
 * Said when nothing was written to a file. Without it the model once told
 * the user a background picture and song were "in the working folder" when
 * they were only in the caches.
 */
export const NOT_SAVED_LINE = 'It is only in the chat: no file was saved.';

/** The line saying a file was saved (and under which name, when the user kept both), or why it wasn't. */
export function savedLineOf(
	target: { path: string; keptBoth?: string },
	failed: string | null
): string {
	if (failed) return `It is in the chat, but ${failed}`;
	const kept = target.keptBoth ? ` ${keptBothNote(target.keptBoth, target.path)}` : '';
	return `Wrote ${target.path}.${kept}`;
}

/** ", backend: ComfyUI at asmodean", or nothing when it isn't known. */
function backendPart(servedBy: string | undefined): string {
	return servedBy ? `, backend: ${servedBy}` : '';
}

/** ", cost $0.04", or nothing when it cost nothing or wasn't said. */
export function costPart(costUsd: number | undefined): string {
	return costUsd === undefined ? '' : `, cost ${formatUsd(costUsd)}`;
}

/** A drawn or edited picture's answer. */
export function imageAnswerText(a: {
	verb: string;
	width: number;
	height: number;
	model: string;
	seed: number;
	/** Which backend made it; absent from a task recorded before it was kept. */
	servedBy?: string;
	/** What it cost, from a backend that charges. */
	costUsd?: number;
	markdown: string;
	/** The model can see it: it is attached. */
	sees: boolean;
	saved: string | null;
	notes: string[];
}): string {
	return [
		`${a.verb} (${a.width}×${a.height}, ${a.model}, seed ${a.seed}${backendPart(a.servedBy)}${costPart(a.costUsd)}).`,
		placeLine(a.markdown),
		...(a.sees
			? [
					'The picture is attached: look at it before you answer, and describe what it ' +
						'shows, not what was asked for.'
				]
			: []),
		a.saved ?? NOT_SAVED_LINE,
		...a.notes
	].join(' ');
}

/** An upscaled picture's answer. */
export function upscaleAnswerText(a: {
	width: number;
	height: number;
	url: string;
	servedBy?: string;
	saved: string | null;
	note?: string;
}): string {
	return [
		a.servedBy
			? `Upscaled to ${a.width}×${a.height} (backend: ${a.servedBy}).`
			: `Upscaled to ${a.width}×${a.height}.`,
		placeLine(`![upscaled picture](${a.url})`),
		a.saved ?? NOT_SAVED_LINE,
		...(a.note ? [a.note] : [])
	].join(' ');
}
