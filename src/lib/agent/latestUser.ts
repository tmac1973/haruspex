/** What the newest user message carries: its audio files and its pictures. */
import type { ChatMessage } from '#lib/api.ts';
import { splitAttachedAudio } from '#lib/audio/attached.ts';

/** The audio-cache hashes of the files attached to the newest user message that has any. */
export function latestUserAudio(messages: ChatMessage[]): string[] {
	for (let i = messages.length - 1; i >= 0; i--) {
		const m = messages[i];
		if (m.role !== 'user') continue;
		const text =
			typeof m.content === 'string'
				? m.content
				: m.content.flatMap((p) => (p.type === 'text' ? [p.text] : [])).join('\n');
		const hashes = splitAttachedAudio(text).audio.map((a) => a.hash);
		if (hashes.length) return hashes;
	}
	return [];
}

/** The data URLs of the pictures in the newest user message that has any. */
export function latestUserImages(messages: ChatMessage[]): string[] {
	for (let i = messages.length - 1; i >= 0; i--) {
		const m = messages[i];
		if (m.role !== 'user' || typeof m.content === 'string') continue;
		const urls = m.content.flatMap((p) => (p.type === 'image_url' ? [p.image_url.url] : []));
		if (urls.length) return urls;
	}
	return [];
}
