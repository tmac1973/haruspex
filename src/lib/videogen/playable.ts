/**
 * A clip a `<video>` element can play. Delegates blob-URL caching and filename
 * slugification to `media/playable.ts`.
 */

import { createPlayableCache, mediaFileName, type PlayableMedia } from '#lib/media/playable.ts';
import { videoSrc } from '#lib/videogen/url.ts';

export type PlayableClip = PlayableMedia;

/** A video file's type from its first bytes: MP4 has `ftyp` at 4, WebM is anything else here. */
export function sniffVideoMime(b: Uint8Array): string {
	return String.fromCharCode(...b.subarray(4, 8)) === 'ftyp' ? 'video/mp4' : 'video/webm';
}

/** A cached clip as a blob the player can load, by hash. */
export const playableClip = createPlayableCache({
	label: 'Video',
	webSrc: videoSrc,
	sniffMime: sniffVideoMime
});

/** A file name from a clip's title: letters, digits and dashes. */
export function clipFileName(title: string, mime: string): string {
	return mediaFileName(title, 'clip', mime === 'video/mp4' ? 'mp4' : 'webm');
}
