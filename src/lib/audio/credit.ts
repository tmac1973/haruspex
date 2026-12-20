/**
 * The credit a song's model asks to show where the song plays (ACE Music's
 * link to acemusic.ai), as the audio cache keeps it (`audio_credit`). Read
 * once per song: a credit is kept when the song is, and never changes.
 */
import { rpc } from '#lib/ipc/rpc.ts';
import type { AudioCredit } from '#lib/ipc/gen/AudioCredit.ts';

export type { AudioCredit };

const known = new Map<string, Promise<AudioCredit | null>>();

/** A credit with text and an `https` link, or null. */
export function validCredit(v: unknown): AudioCredit | null {
	if (!v || typeof v !== 'object') return null;
	const { text, url } = v as Record<string, unknown>;
	if (typeof text !== 'string' || typeof url !== 'string') return null;
	return text.trim() && url.startsWith('https://') ? { text: text.trim(), url } : null;
}

/**
 * The words before a credit's link: "Made with " for a name ("ACE Music"),
 * none for a credit that is already a phrase ("Powered by Stability AI").
 */
export function creditLead(text: string): string {
	return /^(powered|made|created|generated)\s/i.test(text) ? '' : 'Made with ';
}

/** The credit for the cached song `hash`; null when its model asked for none. */
export function songCredit(hash: string): Promise<AudioCredit | null> {
	let found = known.get(hash);
	if (!found) {
		found = rpc.audio_credit({ hash }).then(validCredit, () => {
			// Asked again next time: the read failed, not the song.
			known.delete(hash);
			return null;
		});
		known.set(hash, found);
	}
	return found;
}
