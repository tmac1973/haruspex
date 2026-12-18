/**
 * Another computer's pictures in its messages, pointed at copies read from
 * it. A message there names a picture by its own cache's URL (`haruspex-img:`),
 * as an `image_url` part or as markdown in the answer's text; neither means
 * anything in this computer's cache, so each is looked up there
 * (`peerImage`) and swapped for the blob URL it is read into.
 */
import type { ChatMessage, MessageContentPart } from '#lib/api.ts';
import { rememberImages } from '#lib/images/resolve.svelte.ts';
import { imageHashFromUrl } from '#lib/images/url.ts';
import { peerImage } from '#lib/peers/images.ts';

/** A markdown image, as `markdown.ts` reads one: `![alt](src)`. */
const MARKDOWN_IMAGE_RE = /!\[([^\]]*)\]\(([^)]+)\)/g;

/** Whether `url` names a picture in the cache of the computer that wrote it. */
export function isCachedPictureUrl(url: string): boolean {
	return url.startsWith('haruspex-img:') || imageHashFromUrl(url) !== null;
}

/**
 * Where a picture is here: its copy's URL once read (`local`), or nothing
 * yet, in which case `ask` is called to read it and it is left as written.
 */
export interface PictureLookup {
	local: (url: string) => string | undefined;
	ask: (url: string) => void;
}

/** `text` with the cached pictures its markdown shows pointed at their copies. */
export function pointMarkdownPictures(text: string, { local, ask }: PictureLookup): string {
	if (!text.includes('![')) return text;
	return text.replace(MARKDOWN_IMAGE_RE, (match, alt: string, src: string) => {
		const url = src.trim();
		if (!isCachedPictureUrl(url)) return match;
		const here = local(url);
		if (!here) {
			ask(url);
			return match;
		}
		return `![${alt}](${here})`;
	});
}

/**
 * A message with its cached pictures, as parts and as markdown, pointed at
 * their copies. The same message comes back when nothing changed.
 */
export function pointPictures(m: ChatMessage, lookup: PictureLookup): ChatMessage {
	if (typeof m.content === 'string') {
		const content = pointMarkdownPictures(m.content, lookup);
		return content === m.content ? m : { ...m, content };
	}
	let changed = false;
	const content = m.content.map((p): MessageContentPart => {
		if (p.type === 'text') {
			const text = pointMarkdownPictures(p.text, lookup);
			if (text === p.text) return p;
			changed = true;
			return { ...p, text };
		}
		const url = p.image_url.url;
		if (!isCachedPictureUrl(url)) return p;
		const here = lookup.local(url);
		if (!here) {
			lookup.ask(url);
			return p;
		}
		changed = true;
		return { ...p, image_url: { ...p.image_url, url: here } };
	});
	return changed ? { ...m, content } : m;
}

/** One computer's pictures as its messages show them, read as they're asked for. */
export class PeerPictures {
	/** Copies read so far, by the URL that computer wrote. */
	private found = $state.raw<Record<string, string>>({});
	// Asked once each; never rendered.
	// eslint-disable-next-line svelte/prefer-svelte-reactivity
	private asked = new Set<string>();

	private readonly lookup: PictureLookup = {
		local: (url) => this.found[url],
		ask: (url) => this.fetch(url)
	};

	constructor(private readonly peerId: string) {}

	/** A message with its pictures pointed at copies read from that computer. */
	message = (m: ChatMessage): ChatMessage => pointPictures(m, this.lookup);

	/** Markdown text (an answer still streaming) with its pictures pointed the same way. */
	text = (text: string): string => pointMarkdownPictures(text, this.lookup);

	private fetch(url: string): void {
		if (this.asked.has(url)) return;
		this.asked.add(url);
		void peerImage(this.peerId, url).then((pic) => {
			if (!pic) {
				// Not there yet: ask again with the next render.
				this.asked.delete(url);
				return;
			}
			// The renderer draws a markdown picture from its row (size,
			// credit), found by the URL the text now names.
			rememberImages({ [pic.src]: { ...pic.row, source_url: pic.src } });
			this.found = { ...this.found, [url]: pic.src };
		});
	}
}
