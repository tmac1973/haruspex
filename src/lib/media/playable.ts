/**
 * Shared blob-URL cache and safe filename builder for cached audio/video media.
 *
 * The desktop webview cannot play media directly from custom URI schemes
 * (WebKitGTK answers with MEDIA_ERR_SRC_NOT_SUPPORTED), so desktop callers
 * read bytes over IPC and wrap them in a `blob:` URL; the web client fetches
 * from Settings → Remote control's HTTP route.
 */

import { invoke } from '@tauri-apps/api/core';
import { isWebClient } from '#lib/buildFlags.ts';
import { isTauriRuntime } from '#lib/ipc/transport.ts';

export interface PlayableMedia {
	url: string;
	mime: string;
}

export interface PlayableCacheOptions {
	/** Human label used in HTTP fetch errors (e.g. `'Audio'`, `'Video'`). */
	label: string;
	/** Web client URL for a hash. */
	webSrc: (hash: string) => string | null;
	/** Sniff the MIME type from the file's leading bytes. */
	sniffMime: (bytes: Uint8Array) => string;
}

/**
 * Build a per-window `blob:` URL cache keyed by media hash. Failed loads are
 * evicted so subsequent attempts retry.
 */
export function createPlayableCache(
	options: PlayableCacheOptions
): (hash: string) => Promise<PlayableMedia> {
	const cache = new Map<string, Promise<PlayableMedia>>();

	async function readBytes(hash: string): Promise<ArrayBuffer> {
		if (!isWebClient && isTauriRuntime()) return invoke<ArrayBuffer>('audio_read_bytes', { hash });
		const r = await fetch(options.webSrc(hash) ?? '', { credentials: 'same-origin' });
		if (!r.ok) throw new Error(`${options.label} not found (${r.status})`);
		return r.arrayBuffer();
	}

	return function load(hash: string): Promise<PlayableMedia> {
		let entry = cache.get(hash);
		if (!entry) {
			entry = readBytes(hash).then((buf) => {
				const bytes = new Uint8Array(buf);
				const mime = options.sniffMime(bytes);
				return { url: URL.createObjectURL(new Blob([bytes], { type: mime })), mime };
			});
			// A failure isn't kept: the next player asks again.
			void entry.catch(() => cache.delete(hash));
			cache.set(hash, entry);
		}
		return entry;
	};
}

/** A slugified file name from a media title: Unicode letters, digits and dashes. */
export function mediaFileName(title: string, fallback: string, ext: string): string {
	const base =
		title
			.toLowerCase()
			.replace(/[^\p{L}\p{N}]+/gu, '-')
			.replace(/^-+|-+$/g, '')
			.slice(0, 60) || fallback;
	return `${base}.${ext}`;
}
