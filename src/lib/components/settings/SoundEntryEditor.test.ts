import { describe, it, expect, vi, beforeEach } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/svelte';
import { invoke } from '@tauri-apps/api/core';
import { invokeRouter } from '#lib/testing/invoke.ts';
import type { SoundModelEntry } from '#lib/sound/types.ts';

vi.mock('@tauri-apps/api/event', async () =>
	(await import('#lib/testing/event.ts')).mockTauriEvent()
);
vi.mock('#lib/stores/apiKeySecrets.ts', () => ({ apiKeysReady: () => Promise.resolve() }));

const settings = vi.hoisted(() => ({
	soundModels: [] as SoundModelEntry[],
	generationServers: [] as { kind: string; url: string; keyId: string | null }[]
}));
vi.mock('#lib/stores/settings.ts', async (importOriginal) =>
	(await import('#lib/testing/settings.ts')).mockSettingsModule(importOriginal, {
		settings: () => settings,
		updateSettings: vi.fn((patch: object) => Object.assign(settings, patch))
	})
);

import SoundEntryEditor from './SoundEntryEditor.svelte';

const HASH = 'e'.repeat(64);

function entry(patch: Partial<SoundModelEntry> = {}): SoundModelEntry {
	return {
		id: 's1',
		name: 'moss',
		renamed: false,
		backend: 'llama-toolchest',
		url: 'http://box:3000',
		keyId: null,
		model: 'moss',
		options: {},
		caps: null,
		capsAt: null,
		...patch
	} as SoundModelEntry;
}

beforeEach(() => {
	settings.soundModels = [entry()];
	URL.createObjectURL = vi.fn(() => 'blob:test-sound');
});

describe('SoundEntryEditor: Make a test sound', () => {
	it('makes one take on this model in Rust and plays it', async () => {
		vi.mocked(invoke).mockImplementation(
			invokeRouter({
				sound_test_generation: HASH,
				audio_read_bytes: () => new Uint8Array([0x52, 0x49, 0x46, 0x46]).buffer
			})
		);
		render(SoundEntryEditor, { entry: entry(), onChange: () => {} });
		await fireEvent.click(screen.getByRole('button', { name: 'Make a test sound' }));
		await waitFor(() => {
			expect(document.querySelector('audio')?.getAttribute('src')).toBe('blob:test-sound');
		});
		const [, args] = vi.mocked(invoke).mock.calls.find(([c]) => c === 'sound_test_generation')!;
		expect(args).toEqual({ id: 's1' });
	});

	it('stops it, and says nothing went wrong', async () => {
		let fail: (e: unknown) => void = () => {};
		vi.mocked(invoke).mockImplementation(
			invokeRouter({
				sound_test_generation: () => new Promise((_, reject) => (fail = reject)),
				sound_test_stop: () => {
					fail('Cancelled.');
					return true;
				}
			})
		);
		render(SoundEntryEditor, { entry: entry(), onChange: () => {} });
		await fireEvent.click(screen.getByRole('button', { name: 'Make a test sound' }));
		await fireEvent.click(await screen.findByRole('button', { name: 'Stop' }));
		await screen.findByRole('button', { name: 'Make a test sound' });
		expect(screen.queryByText('Cancelled.')).toBeNull();
		expect(vi.mocked(invoke).mock.calls.some(([c]) => c === 'sound_test_stop')).toBe(true);
	});

	it('shows why a test failed', async () => {
		vi.mocked(invoke).mockImplementation(
			invokeRouter({
				sound_test_generation: () => {
					throw 'llama-toolchest is not answering';
				}
			})
		);
		render(SoundEntryEditor, { entry: entry(), onChange: () => {} });
		await fireEvent.click(screen.getByRole('button', { name: 'Make a test sound' }));
		expect(await screen.findByText('llama-toolchest is not answering')).toBeTruthy();
	});

	it('waits for a model to be chosen', () => {
		settings.soundModels = [entry({ model: '' })];
		render(SoundEntryEditor, { entry: entry({ model: '' }), onChange: () => {} });
		const button = screen.getByRole('button', { name: 'Make a test sound' }) as HTMLButtonElement;
		expect(button.disabled).toBe(true);
	});
});

describe('SoundEntryEditor: credit', () => {
	it('shows the credit its licence asks for, as Stable Audio does', async () => {
		settings.soundModels = [entry({ model: 'stable-audio' })];
		vi.mocked(invoke).mockImplementation(
			invokeRouter({
				toolchest_json: () => ({
					data: [
						{
							id: 'stable-audio',
							owned_by: 'llama-toolchest',
							meta: {
								kind: 'sound',
								api: ['sound.jobs'],
								model_set: 'stable-audio-3-small-sfx',
								attribution: { text: 'Powered by Stability AI', url: 'https://stability.ai/' },
								duration: { min: 0.1, max: 30 },
								max_takes: 8,
								state: 'stopped'
							}
						}
					]
				})
			})
		);
		render(SoundEntryEditor, { entry: entry({ model: 'stable-audio' }), onChange: () => {} });
		// The editor probes its server when it opens.
		const link = await screen.findByRole('link', { name: 'Powered by Stability AI' });
		expect(link.getAttribute('href')).toBe('https://stability.ai/');
	});
});
