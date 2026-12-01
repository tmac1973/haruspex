/**
 * A source an `<audio>` element can actually play.
 *
 * Delegates blob-URL caching and filename slugification to `media/playable.ts`.
 * `AudioPlayer` loads every player's song through here.
 */

import { audioSrc } from '#lib/audio/url.ts';
import { createPlayableCache, mediaFileName, type PlayableMedia } from '#lib/media/playable.ts';

/** A song ready for a player: its blob URL and its type. */
export type PlayableSong = PlayableMedia;

/** The type of an audio file from its first bytes, as the cache stores them. */
export function sniffAudioMime(b: Uint8Array): string {
	const ascii = (from: number, n: number) => String.fromCharCode(...b.subarray(from, from + n));
	if (ascii(0, 4) === 'RIFF' && ascii(8, 4) === 'WAVE') return 'audio/wav';
	if (ascii(0, 4) === 'OggS') return 'audio/ogg';
	if (ascii(0, 4) === 'fLaC') return 'audio/flac';
	return 'audio/mpeg';
}

/**
 * A cached song as a blob the player can load, by hash. The web client could
 * play its route directly, but a blob gives Save as a file to hand over, and
 * its type, there as on the desktop.
 */
export const playableSong = createPlayableCache({
	label: 'Audio',
	webSrc: audioSrc,
	sniffMime: sniffAudioMime
});

/** A URL the player can load for a cached song, by hash. */
export async function playableUrl(hash: string): Promise<string> {
	return (await playableSong(hash)).url;
}

/** The file extension for a song's type. */
export function audioExtension(mime: string): string {
	return { 'audio/wav': 'wav', 'audio/ogg': 'ogg', 'audio/flac': 'flac' }[mime] ?? 'mp3';
}

/** A file name from a song's title: letters, digits and dashes. */
export function songFileName(title: string, mime: string): string {
	return mediaFileName(title, 'song', audioExtension(mime));
}
