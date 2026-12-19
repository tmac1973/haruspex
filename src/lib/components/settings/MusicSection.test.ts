import { describe, it, expect, vi, beforeEach } from 'vitest';
import { fireEvent, render, screen, waitFor, within } from '@testing-library/svelte';
import { invoke } from '@tauri-apps/api/core';
import { invokeRouter } from '#lib/testing/invoke.ts';
import { __setTransportRuntimeForTest } from '#lib/ipc/transport.ts';
import asmodean from '#lib/toolchest/fixtures/models-asmodean.json';
import aceProps from '#lib/music/ace/fixtures/props-asmodean.json';
import type { MusicModelEntry } from '#lib/music/types.ts';
import { musicCaps, musicModel } from '#lib/testing/musicModels.ts';

vi.mock('#lib/utils/async.ts', () => ({ sleep: () => Promise.resolve() }));
vi.mock('@tauri-apps/api/event', async () =>
	(await import('#lib/testing/event.ts')).mockTauriEvent()
);
vi.mock('#lib/stores/apiKeySecrets.ts', () => ({ apiKeysReady: () => Promise.resolve() }));

const settings = vi.hoisted(() => ({
	musicModels: [] as MusicModelEntry[],
	musicDefaultDurationSec: 30,
	generationServers: [] as { kind: string; url: string; keyId: string | null }[],
	inferenceBackend: {
		mode: 'remote',
		remoteBaseUrl: 'http://box:3000',
		remoteBackendKind: 'llama-toolchest',
		remoteServers: [{ url: 'http://box:3000', name: '', apiKeyId: 'k1', hidden: false, models: {} }]
	}
}));
vi.mock('#lib/stores/settings.ts', async (importOriginal) =>
	(await import('#lib/testing/settings.ts')).mockSettingsModule(importOriginal, {
		settings: () => settings,
		updateSettings: vi.fn((patch: object) => Object.assign(settings, patch))
	})
);

import MusicSection from './MusicSection.svelte';

/** asmodean's answer with its ACE instance running. */
function running() {
	const models = structuredClone(asmodean);
	for (const m of models.data) if (m.meta?.kind === 'music') m.meta.state = 'running';
	return models;
}

const HASH = 'd'.repeat(64);
const JOB = '/v1/music/jobs/j1';

beforeEach(() => {
	Object.assign(settings, {
		musicModels: [],
		musicDefaultDurationSec: 30,
		generationServers: []
	});
	vi.mocked(invoke).mockImplementation(
		invokeRouter({
			audio_cache_size: 3 * 1024 * 1024,
			audio_cache_clear: null,
			audio_store_url: { hash: HASH, mime: 'audio/mpeg', bytes: 10 },
			audio_read_bytes: () => new Uint8Array([0xff, 0xfb]).buffer,
			toolchest_json: (args) => {
				const { method, path } = (args as { call: { method: string; path: string } }).call;
				if (path === '/v1/models') return running();
				if (method === 'POST' && path === '/v1/music/jobs') {
					return { id: 'j1', status: 'queued', phase: 'queued' };
				}
				if (path === JOB) return { id: 'j1', status: 'succeeded', audio_url: `${JOB}/audio` };
				throw { kind: 'rejected', status: 404, body: '{}' };
			},
			ace_json: (args) => {
				const { path } = (args as { call: { path: string } }).call;
				if (path === '/props') return aceProps;
				throw { kind: 'rejected', status: 404, body: '{}' };
			}
		})
	);
});

/** A toolchest model on box:3000, its instance chosen. */
const onBox = (fill: Partial<MusicModelEntry> = {}) =>
	musicModel('llama-toolchest', { url: 'http://box:3000', keyId: 'k1', model: 'ace-xl', ...fill });

/** Open the editor of the model called `name`. */
async function open(name: string) {
	await fireEvent.click(screen.getByRole('button', { name: new RegExp(`^${name} `) }));
}

describe('Settings → Music generation', () => {
	it('is off with no models, and says when the inference toolchest has music models', async () => {
		render(MusicSection);
		screen.getByText('Music generation uses the first model in this list that can make the song.');
		screen.getByText('None yet; music generation is off until you add one.');
		expect(screen.queryByLabelText('Default length:')).toBeNull();
		await screen.findByText('llama-toolchest on box:3000 has music models.');
		await screen.findByText('Songs kept: 3 MB');
	});

	it('adds a model from the inference toolchest, then lists its music instances', async () => {
		render(MusicSection);
		await fireEvent.click(screen.getByRole('button', { name: 'Add model' }));
		expect(settings.musicModels[0]).toMatchObject({
			backend: 'llama-toolchest',
			url: 'http://box:3000',
			keyId: 'k1'
		});
		const select = (await screen.findByLabelText(/^Model:/, {
			selector: 'select'
		})) as HTMLSelectElement;
		await waitFor(() => expect([...select.options].map((o) => o.value)).toContain('ace-xl'));
		const heading = await screen.findByRole('heading', { name: /Instances on the server/ });
		within(heading.closest('section')!).getByText('ace-xl');
	});

	it('shows each model with where it runs and what it can do, and reorders and removes', async () => {
		settings.musicModels = [
			onBox({ id: 'a', name: 'ace-xl', caps: musicCaps() }),
			onBox({
				id: 'b',
				name: 'acemusic',
				url: 'http://other:3000',
				caps: musicCaps({ uploads: false })
			})
		];
		render(MusicSection);
		screen.getByText('llama-toolchest on box:3000');
		screen.getByText('new songs, restyle, redo and extend, style references');
		screen.getByText('new songs only');
		await fireEvent.click(screen.getByRole('button', { name: 'Move acemusic up' }));
		expect(settings.musicModels.map((e) => e.id)).toEqual(['b', 'a']);
		await fireEvent.click(screen.getByRole('button', { name: 'Remove ace-xl' }));
		await fireEvent.click(screen.getByRole('button', { name: 'Remove acemusic' }));
		expect(settings.musicModels).toEqual([]);
		screen.getByText('None yet; music generation is off until you add one.');
	});

	it('saves a server it reached, and switches to another saved one with its key', async () => {
		settings.generationServers = [
			{ kind: 'llama-toolchest', url: 'http://other:3000', keyId: 'k2' },
			{ kind: 'ace-server', url: 'http://ace:8083', keyId: null }
		];
		settings.musicModels = [onBox()];
		render(MusicSection);
		await open('ace-xl');
		await waitFor(() =>
			expect(settings.generationServers).toContainEqual({
				kind: 'llama-toolchest',
				url: 'http://box:3000',
				keyId: 'k1'
			})
		);
		const saved = screen.getByLabelText('Saved servers:') as HTMLSelectElement;
		// Only the toolchests: an ace-server is not one.
		await waitFor(() =>
			expect([...saved.options].map((o) => o.value)).toEqual([
				'http://other:3000',
				'http://box:3000'
			])
		);
		await fireEvent.change(saved, { target: { value: 'http://other:3000' } });
		expect(settings.musicModels[0]).toMatchObject({ url: 'http://other:3000', keyId: 'k2' });
		expect((screen.getByLabelText('Server address:') as HTMLInputElement).value).toBe(
			'http://other:3000'
		);
	});

	it('does not send the last server’s key to a saved one that has none', async () => {
		settings.generationServers = [
			{ kind: 'llama-toolchest', url: 'http://open:3000', keyId: null }
		];
		settings.musicModels = [onBox()];
		render(MusicSection);
		await open('ace-xl');
		const saved = screen.getByLabelText('Saved servers:') as HTMLSelectElement;
		await waitFor(() =>
			expect([...saved.options].map((o) => o.value)).toContain('http://open:3000')
		);
		await fireEvent.change(saved, { target: { value: 'http://open:3000' } });
		expect(settings.musicModels[0]).toMatchObject({ url: 'http://open:3000', keyId: null });
	});

	it('keeps the default length between 5 and 600 seconds', async () => {
		settings.musicModels = [onBox()];
		render(MusicSection);
		const input = screen.getByLabelText('Default length:') as HTMLInputElement;
		await fireEvent.input(input, { target: { value: '900' } });
		await fireEvent.blur(input);
		expect(settings.musicDefaultDurationSec).toBe(600);
		await fireEvent.input(input, { target: { value: '1' } });
		await fireEvent.blur(input);
		expect(settings.musicDefaultDurationSec).toBe(5);
	});

	it('makes a test clip on the first model and plays it', async () => {
		settings.musicModels = [onBox()];
		URL.createObjectURL = vi.fn(() => 'blob:test-clip');
		render(MusicSection);
		await fireEvent.click(screen.getByRole('button', { name: 'Make a test clip' }));
		await waitFor(() => {
			const audio = document.querySelector('audio');
			expect(audio?.getAttribute('src')).toBe('blob:test-clip');
		});
		const [, stored] = vi.mocked(invoke).mock.calls.find(([c]) => c === 'audio_store_url')!;
		expect(stored).toMatchObject({ title: 'Test clip', conversationId: null });
	});

	it('stops a test clip a browser started on the computer Haruspex runs on', async () => {
		settings.musicModels = [onBox()];
		__setTransportRuntimeForTest('browser');
		const calls: string[] = [];
		let finish: (r: Response) => void = () => {};
		const fetch = vi.fn((url: string) => {
			calls.push(url);
			if (url.endsWith('/music_test_generation')) {
				return new Promise<Response>((resolve) => (finish = resolve));
			}
			if (url.endsWith('/music_test_stop')) {
				finish(new Response(JSON.stringify({ error: 'stopped' }), { status: 500 }));
			}
			return Promise.resolve(new Response('true'));
		});
		vi.stubGlobal('fetch', fetch);
		try {
			render(MusicSection);
			await fireEvent.click(screen.getByRole('button', { name: 'Make a test clip' }));
			await fireEvent.click(await screen.findByRole('button', { name: 'Stop' }));
			await screen.findByRole('button', { name: 'Make a test clip' });
			expect(calls).toContain('/api/v1/rpc/music_test_stop');
			// A stopped test isn't an error.
			expect(screen.queryByText(/stopped/)).toBeNull();
		} finally {
			vi.unstubAllGlobals();
			__setTransportRuntimeForTest(null);
		}
	});

	it('clears unused audio', async () => {
		render(MusicSection);
		await fireEvent.click(screen.getByRole('button', { name: 'Clear unused audio' }));
		expect(vi.mocked(invoke).mock.calls.some(([c]) => c === 'audio_cache_clear')).toBe(true);
	});

	it('connects to an ace-server by address and lists its synthesis models', async () => {
		settings.musicModels = [musicModel('ace-server', { id: 'ace' })];
		render(MusicSection);
		await open('ace-server');
		const url = screen.getByLabelText('Server address:') as HTMLInputElement;
		await fireEvent.input(url, { target: { value: 'http://box:8083' } });
		await fireEvent.blur(url);
		expect(settings.musicModels[0].url).toBe('http://box:8083');
		await screen.findByText('Connected — acestep-v15-xl-sft-Q8_0.gguf on box:8083.');
		expect(screen.queryByLabelText('API key:')).toBeNull();
		const model = document.getElementById('music-model-ace') as HTMLSelectElement;
		expect([...model.options].map((o) => o.value)).toEqual(['', 'acestep-v15-xl-sft-Q8_0.gguf']);
		await fireEvent.change(model, { target: { value: 'acestep-v15-xl-sft-Q8_0.gguf' } });
		expect(settings.musicModels[0].model).toBe('acestep-v15-xl-sft-Q8_0.gguf');
		await waitFor(() =>
			expect(settings.musicModels[0].caps).toEqual({
				tasks: ['text2music', 'cover', 'repaint'],
				uploads: true
			})
		);
	});
});
