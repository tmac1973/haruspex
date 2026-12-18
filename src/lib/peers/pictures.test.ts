import { describe, it, expect, vi, beforeEach } from 'vitest';

import { invoke } from '@tauri-apps/api/core';
import type { ChatMessage } from '#lib/api.ts';
import { clearResolvedImages, resolvedImage } from '#lib/images/resolve.svelte.ts';
import { invokeCalls, invokeRouter } from '#lib/testing/invoke.ts';
import { releasePeerImages } from './images.ts';
import {
	PeerPictures,
	isCachedPictureUrl,
	pointMarkdownPictures,
	pointPictures,
	type PictureLookup
} from './pictures.svelte.ts';

const HASH = 'a'.repeat(64);
const THERE = `haruspex-img://localhost/${HASH}`;
const WINDOWS = `http://haruspex-img.localhost/${HASH}`;
const HERE = 'blob:http://x/1';

/** A lookup that has `THERE` read already, and notes what it was asked for. */
function lookup(have: Record<string, string> = { [THERE]: HERE }): PictureLookup & {
	asked: string[];
} {
	const asked: string[] = [];
	return { asked, local: (url) => have[url], ask: (url) => void asked.push(url) };
}

describe('isCachedPictureUrl', () => {
	it("knows either platform's cache URL, and nothing else", () => {
		expect(isCachedPictureUrl(THERE)).toBe(true);
		expect(isCachedPictureUrl(WINDOWS)).toBe(true);
		expect(isCachedPictureUrl('https://example.com/a.png')).toBe(false);
		expect(isCachedPictureUrl('data:image/png;base64,AA==')).toBe(false);
	});
});

describe('pointMarkdownPictures', () => {
	it('points a cached picture at its copy, alt text kept', () => {
		expect(pointMarkdownPictures(`Here:\n\n![a fox](${THERE})\n`, lookup())).toBe(
			`Here:\n\n![a fox](${HERE})\n`
		);
	});

	it('asks for one it has no copy of yet, and leaves it as written', () => {
		const l = lookup({});
		const text = `![](${WINDOWS}) and ![](${THERE})`;
		expect(pointMarkdownPictures(text, l)).toBe(text);
		expect(l.asked).toEqual([WINDOWS, THERE]);
	});

	it('leaves other pictures and links alone', () => {
		const l = lookup();
		const text = `![web](https://example.com/a.png) [link](${THERE}) ![plot](data:image/png;base64,AA==)`;
		expect(pointMarkdownPictures(text, l)).toBe(text);
		expect(l.asked).toEqual([]);
	});
});

describe('pointPictures', () => {
	it("points an answer's markdown and an image part the same way", () => {
		const text: ChatMessage = { role: 'assistant', content: `![](${THERE})` };
		expect(pointPictures(text, lookup()).content).toBe(`![](${HERE})`);

		const parts: ChatMessage = {
			role: 'user',
			content: [
				{ type: 'text', text: `see ![](${THERE})` },
				{ type: 'image_url', image_url: { url: THERE } }
			]
		};
		expect(pointPictures(parts, lookup()).content).toEqual([
			{ type: 'text', text: `see ![](${HERE})` },
			{ type: 'image_url', image_url: { url: HERE } }
		]);
	});

	it('gives back the same message when there is nothing to point', () => {
		const m: ChatMessage = { role: 'assistant', content: `![](${THERE})` };
		expect(pointPictures(m, lookup({}))).toBe(m);
	});
});

describe('PeerPictures', () => {
	beforeEach(() => {
		releasePeerImages('desk');
		clearResolvedImages();
		vi.mocked(invoke).mockReset();
		vi.mocked(invoke).mockImplementation(
			invokeRouter({
				peer_images_lookup: (args) => ({
					images: Object.fromEntries(
						(args as { urls: string[] }).urls.map((u) => [
							u,
							{ hash: HASH, mime: 'image/png', source_url: u, width: 640, height: 480 }
						])
					)
				}),
				peer_image: () => new Uint8Array([1, 2, 3]).buffer
			})
		);
		URL.createObjectURL = vi.fn(() => HERE);
		URL.revokeObjectURL = vi.fn();
	});

	it("reads an answer's picture from that computer and points the answer at it", async () => {
		const pictures = new PeerPictures('desk');
		const m: ChatMessage = { role: 'assistant', content: `![a fox](${THERE})` };
		expect(pictures.message(m)).toBe(m);
		await vi.waitFor(() => expect(pictures.message(m).content).toBe(`![a fox](${HERE})`));
		expect(invokeCalls(vi.mocked(invoke), 'peer_images_lookup')[0]).toMatchObject({
			peerId: 'desk',
			urls: [THERE]
		});
		// The renderer finds its row (size, credit) by the copy's URL.
		expect(resolvedImage(HERE)).toMatchObject({ hash: HASH, width: 640, source_url: HERE });
		// Asked for once, however often it renders.
		pictures.message(m);
		expect(invokeCalls(vi.mocked(invoke), 'peer_images_lookup')).toHaveLength(1);
	});

	it('asks again later for one that computer has not got', async () => {
		vi.mocked(invoke).mockImplementationOnce(invokeRouter({ peer_images_lookup: { images: {} } }));
		const pictures = new PeerPictures('desk');
		pictures.text(`![](${THERE})`);
		await vi.waitFor(() =>
			expect(invokeCalls(vi.mocked(invoke), 'peer_images_lookup')).toHaveLength(1)
		);
		await new Promise((r) => setTimeout(r, 0));
		pictures.text(`![](${THERE})`);
		expect(invokeCalls(vi.mocked(invoke), 'peer_images_lookup')).toHaveLength(2);
	});
});
