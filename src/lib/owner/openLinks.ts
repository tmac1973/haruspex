/**
 * Pairing links this page made that may still work, so Settings → Remote
 * control can show one again after it was closed. A link works once, for
 * ten minutes (the server's `CODE_LIFETIME`); it is kept only in this page's
 * memory, and dropped once it expires or its device has been used since.
 */

/** How long a pairing code works: `owner::pairing::CODE_LIFETIME`. */
export const PAIR_LINK_LIFETIME_MS = 10 * 60 * 1000;

interface Kept {
	value: unknown;
	expires: number;
	/** The device's last use when the link was made: a change means it paired. */
	lastSeen: number | null;
}

const kept = new Map<string, Kept>();

/** Keep `value`, the link made for device `id` whose last use is `lastSeen`. */
export function keepLink(
	id: string,
	value: unknown,
	lastSeen: number | null,
	now = Date.now()
): void {
	kept.set(id, { value, expires: now + PAIR_LINK_LIFETIME_MS, lastSeen });
}

/** Device `id`'s kept link while it may still work, else `null` (and forgotten). */
export function openLink<T>(id: string, lastSeen: number | null, now = Date.now()): T | null {
	const link = kept.get(id);
	if (!link) return null;
	if (now >= link.expires || link.lastSeen !== lastSeen) {
		kept.delete(id);
		return null;
	}
	return link.value as T;
}

export function forgetLink(id: string): void {
	kept.delete(id);
}
