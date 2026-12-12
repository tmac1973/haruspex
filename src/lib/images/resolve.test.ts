import { invoke } from '@tauri-apps/api/core';
import { describe, it, expect, vi, beforeEach } from 'vitest';

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore()
);

import {
	clearResolvedImages,
	getResolvedImages,
	rehydrateImages,
	resolvedImage
} from './resolve.svelte';
import { __setTransportRuntimeForTest } from '#lib/ipc/transport.ts';
import { imageSrc } from './url';
import { invokeRouter } from '#lib/testing/invoke.ts';

const H = 'c'.repeat(64);
const row = {
	hash: H,
	source_url: `haruspex-generated:${H}`,
	source: 'generated',
	mime: 'image/png',
	width: 1024,
	height: 768,
	bytes: 10,
	license: null,
	attribution: null,
	description_url: null,
	embeddable: true,
	created_at: 0,
	last_used_at: 0
};

beforeEach(() => {
	clearResolvedImages();
	vi.mocked(invoke)
		.mockReset()
		.mockImplementation(invokeRouter({ image_rehydrate_local: () => [row] }, () => []));
});

describe('rehydrating a chat', () => {
	it('looks generated pictures up by hash, so they show after a reload', async () => {
		const url = imageSrc(H)!;
		await rehydrateImages('chat-1', [`Here: ![a lighthouse](${url})`], [[]], () => true);
		expect(invoke).toHaveBeenCalledWith('image_rehydrate_local', {
			conversationId: 'chat-1',
			hashes: [H]
		});
		expect(getResolvedImages().get(url)?.height).toBe(768);
	});

	it('asks for nothing when no generated picture is shown', async () => {
		await rehydrateImages('chat-1', ['just text'], [[]], () => true);
		expect(invoke).not.toHaveBeenCalledWith('image_rehydrate_local', expect.anything());
	});

	it('drops the answer when the user has moved to another chat', async () => {
		await rehydrateImages('chat-1', [`![x](${imageSrc(H)})`], [[]], () => false);
		expect(getResolvedImages().size).toBe(0);
	});

	/**
	 * A browser reached the window's command with a raw invoke, which failed,
	 * and kept the picture under its web route while the message names the
	 * scheme's URL: a picture a turn made in a browser never showed.
	 */
	it('shows a generated picture in a browser, asked through the host', async () => {
		const fetch = vi.fn(async () => Response.json([row]));
		vi.stubGlobal('fetch', fetch);
		__setTransportRuntimeForTest('browser');
		try {
			const written = `haruspex-img://localhost/${H}`;
			await rehydrateImages('chat-1', [`![apple](${written})`], [[]], () => true);
			expect(fetch).toHaveBeenCalledWith(
				'/api/v1/rpc/image_rehydrate_local',
				expect.objectContaining({ body: JSON.stringify({ conversationId: 'chat-1', hashes: [H] }) })
			);
			expect(resolvedImage(written)?.hash).toBe(H);
		} finally {
			__setTransportRuntimeForTest(null);
			vi.unstubAllGlobals();
		}
	});
});
