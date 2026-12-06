/**
 * Sprites and icons, several to an image.
 *
 * Subjects drawn in one image share a style by construction — the thing
 * IP-Adapter was trying, and failing, to impose one image at a time. It is
 * also cheaper: a nine-sprite Ming-Image sheet costs about as much as two SDXL
 * singles. The cost is that a sheet can come back laid out wrong (a subject
 * missing, two drawn touching, one in the wrong place), so core's runner
 * checks every cut against what was asked for, cell by cell.
 *
 * Measured in phase 17 (`plan/archive/local-image-generation/measurements-phase-17.md`):
 * nine per sheet at 1024, with each subject's position spelled out, cut
 * exactly 8 of 8 times with every subject right and in place. 2048 is worse,
 * not better — the model draws sprites no larger and fills the space with
 * duplicates — so a sheet is always 1024.
 */

import type { AssetEntry, AssetSpec } from '#lib/assets/spec/types.ts';
import { joinNegativePrompts } from '#lib/assets/spec/types.ts';
import type { ImageRequest } from '#lib/image/types.ts';

/** Every sheet is generated at this edge. */
export const SHEET_EDGE = 1024;

/** Columns and rows for `n` subjects: as square as possible, rows filled first. */
export function gridFor(n: number): { cols: number; rows: number } {
	const cols = Math.max(1, Math.ceil(Math.sqrt(n)));
	return { cols, rows: Math.max(1, Math.ceil(n / cols)) };
}

const NUMBER_WORDS = [
	'zero',
	'one',
	'two',
	'three',
	'four',
	'five',
	'six',
	'seven',
	'eight',
	'nine'
];

function word(n: number): string {
	return NUMBER_WORDS[n] ?? String(n);
}

/** Subject text from an entry: its prompt without a trailing full stop. */
function subject(e: AssetEntry): string {
	return e.prompt.trim().replace(/[.\s]+$/, '');
}

/**
 * The prompt for one sheet.
 *
 * Positions are spelled out row by row. Without them the same sheets cut
 * exactly 6 of 8 times rather than 8 of 8 — one seed's difference, but it
 * costs nothing. The style leads, because it is what the whole set shares.
 * One subject is not a sheet of one: it is asked for as a single centred
 * sprite, which is how a failed cell is retried alone.
 */
export function sheetPrompt(entries: AssetEntry[], style: string): string {
	const lead = style.trim().replace(/[.\s]+$/, '');
	if (entries.length === 1) {
		return (
			`${lead}. A single game sprite of ${subject(entries[0])}. ` +
			'One subject only, centred, fully visible. No text, no labels, no frame.'
		);
	}
	const { cols, rows } = gridFor(entries.length);
	const lines: string[] = [];
	for (let r = 0; r < rows; r++) {
		const row = entries.slice(r * cols, (r + 1) * cols).map(subject);
		if (row.length > 0) lines.push(`Row ${r + 1}, left to right: ${row.join('; ')}.`);
	}
	// One row is said as one row. "A two by one grid" was read as two by
	// two: the model drew a second potion under the first, which made the
	// layout inexact and both sprites suspect. Measured on two subjects at
	// seeds 1-4: "side by side in a single row" cut exactly 3 times of 4,
	// "a two by one grid" once.
	const layout =
		rows === 1 ? `side by side in a single row` : `in a ${word(cols)} by ${word(rows)} grid`;
	return (
		`${lead}. A sprite sheet of ${word(entries.length)} separate game sprites ${layout} ` +
		`with wide empty gaps between them, all drawn at the same scale and in the same style. ` +
		`${lines.join(' ')} No text, no labels, no frames.`
	);
}

/** The request for one sheet. */
export function sheetRequest(entries: AssetEntry[], spec: AssetSpec): ImageRequest {
	return {
		prompt: sheetPrompt(entries, spec.style.prompt),
		negativePrompt: joinNegativePrompts(undefined, spec.style.negativePrompt) || undefined,
		width: SHEET_EDGE,
		height: SHEET_EDGE,
		// A sheet's subjects share one seed, so no entry's pin can apply to
		// the others; the backend resolves a real one and reports it.
		seed: null,
		model: spec.style.model,
		transparent: true
	};
}
