/**
 * Parsing and nearest-match helpers for `"W:H"` aspect-ratio strings (used by
 * image and video OpenRouter adapters).
 */

/** `"16:9"` as 16/9; null for `"auto"` or anything invalid. */
export function parseAspectRatio(s: string): number | null {
	const m = /^(\d+(?:\.\d+)?):(\d+(?:\.\d+)?)$/.exec(s);
	if (!m) return null;
	const [w, h] = [Number(m[1]), Number(m[2])];
	return w > 0 && h > 0 ? w / h : null;
}

/**
 * The listed aspect ratio nearest `width` × `height` by log-ratio distance,
 * or null when no valid ratio is listed.
 */
export function nearestAspectRatio(values: string[], width: number, height: number): string | null {
	const want = Math.log(width / height);
	let best: string | null = null;
	let gap = Infinity;
	for (const v of values) {
		const r = parseAspectRatio(v);
		if (r === null) continue;
		const d = Math.abs(Math.log(r) - want);
		if (d < gap) [best, gap] = [v, d];
	}
	return best;
}
