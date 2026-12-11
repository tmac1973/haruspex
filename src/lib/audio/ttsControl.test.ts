import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore()
);

import { DEFAULT_TTS_VOICE, getSettings, updateSettings } from '#lib/stores/settings.ts';
import {
	isTtsInitializing,
	isTtsPlaying,
	stopTts,
	toggleTts
} from '#lib/audio/ttsControl.svelte.ts';

const initialSettings = {
	ttsVoice: getSettings().ttsVoice,
	audioOutputDevice: getSettings().audioOutputDevice
};

beforeEach(async () => {
	vi.useFakeTimers();
	vi.mocked(invoke).mockReset();
	if (isTtsPlaying()) {
		vi.mocked(invoke).mockResolvedValueOnce(undefined);
		await stopTts();
		vi.mocked(invoke).mockReset();
	}
	updateSettings(initialSettings);
});

afterEach(async () => {
	if (isTtsPlaying()) {
		vi.mocked(invoke).mockResolvedValue(undefined);
		await stopTts();
	}
	vi.clearAllTimers();
	vi.useRealTimers();
	updateSettings(initialSettings);
});

describe('ttsControl', () => {
	it('ignores blank text without invoking Tauri', async () => {
		await toggleTts('   ');
		expect(invoke).not.toHaveBeenCalled();
		expect(isTtsPlaying()).toBe(false);
	});

	it('initializes when needed, synthesizes with settings, and stops polling when playback finishes', async () => {
		updateSettings({ ttsVoice: 'af_bella', audioOutputDevice: 'speakers' });
		let stillPlaying = true;
		vi.mocked(invoke).mockImplementation(async (cmd: string) => {
			if (cmd === 'tts_is_initialized') return false;
			if (cmd === 'tts_initialize') return undefined;
			if (cmd === 'tts_synthesize_and_play') return undefined;
			if (cmd === 'tts_is_playing') return stillPlaying;
			return undefined;
		});

		await toggleTts('  Hello world  ');
		expect(isTtsInitializing()).toBe(false);
		expect(isTtsPlaying()).toBe(true);
		expect(invoke).toHaveBeenCalledWith('tts_initialize');
		expect(invoke).toHaveBeenCalledWith('tts_synthesize_and_play', {
			text: 'Hello world',
			voice: 'af_bella',
			outputDevice: 'speakers'
		});

		await vi.advanceTimersByTimeAsync(500);
		expect(isTtsPlaying()).toBe(true);

		stillPlaying = false;
		await vi.advanceTimersByTimeAsync(500);
		expect(isTtsPlaying()).toBe(false);
	});

	it('uses DEFAULT_TTS_VOICE when ttsVoice is empty and stops when toggled while playing', async () => {
		updateSettings({ ttsVoice: '', audioOutputDevice: '' });
		vi.mocked(invoke).mockImplementation(async (cmd: string) => {
			if (cmd === 'tts_is_initialized') return true;
			if (cmd === 'tts_is_playing') return true;
			return undefined;
		});

		await toggleTts('Read this');
		expect(invoke).toHaveBeenCalledWith('tts_synthesize_and_play', {
			text: 'Read this',
			voice: DEFAULT_TTS_VOICE,
			outputDevice: undefined
		});
		expect(isTtsPlaying()).toBe(true);

		await toggleTts('Read this');
		expect(invoke).toHaveBeenCalledWith('tts_stop_playback');
		expect(isTtsPlaying()).toBe(false);
	});

	it('resets state cleanly when initialization or playback fails', async () => {
		vi.spyOn(console, 'error').mockImplementation(() => {});

		vi.mocked(invoke).mockImplementation(async (cmd: string) => {
			if (cmd === 'tts_is_initialized') return false;
			if (cmd === 'tts_initialize') throw new Error('missing model');
			return undefined;
		});
		await toggleTts('Hello');
		expect(isTtsInitializing()).toBe(false);
		expect(isTtsPlaying()).toBe(false);
		expect(invoke).not.toHaveBeenCalledWith('tts_synthesize_and_play', expect.anything());

		vi.mocked(invoke).mockReset();
		vi.mocked(invoke).mockImplementation(async (cmd: string) => {
			if (cmd === 'tts_is_initialized') return true;
			if (cmd === 'tts_synthesize_and_play') throw new Error('device busy');
			return undefined;
		});
		await toggleTts('Hello');
		expect(isTtsPlaying()).toBe(false);
	});

	it('stopTts is a no-op when idle and invokes tts_stop_playback when playing', async () => {
		await stopTts();
		expect(invoke).not.toHaveBeenCalled();

		vi.mocked(invoke).mockImplementation(async (cmd: string) => {
			if (cmd === 'tts_is_initialized') return true;
			if (cmd === 'tts_is_playing') return true;
			return undefined;
		});
		await toggleTts('Hello');
		await stopTts();
		expect(invoke).toHaveBeenCalledWith('tts_stop_playback');
		expect(isTtsPlaying()).toBe(false);
	});
});

describe('ttsControl in a browser', () => {
	class FakeAudio {
		static made: FakeAudio[] = [];
		paused = true;
		onended: (() => void) | null = null;
		onerror: (() => void) | null = null;
		constructor(public src: string) {
			FakeAudio.made.push(this);
		}
		play() {
			this.paused = false;
			return Promise.resolve();
		}
		pause() {
			this.paused = true;
		}
	}

	let sent: { url: string; body: Record<string, unknown> }[];

	beforeEach(async () => {
		const { __setTransportRuntimeForTest } = await import('#lib/ipc/transport.ts');
		__setTransportRuntimeForTest('browser');
		FakeAudio.made = [];
		sent = [];
		vi.stubGlobal('Audio', FakeAudio);
		// Only the two calls jsdom lacks: Response and Blob need the real URL.
		Object.assign(URL, { createObjectURL: () => 'blob:x', revokeObjectURL: () => {} });
		vi.stubGlobal(
			'fetch',
			vi.fn(async (url: string, init: RequestInit) => {
				const body = JSON.parse(String(init.body)) as Record<string, unknown>;
				sent.push({ url, body });
				if (body.text === 'fail') {
					return new Response(JSON.stringify({ error: 'Speech isn’t available.' }), {
						status: 503
					});
				}
				return new Response('RIFF', { status: 200 });
			})
		);
	});

	afterEach(async () => {
		await stopTts();
		const { __setTransportRuntimeForTest } = await import('#lib/ipc/transport.ts');
		__setTransportRuntimeForTest(null);
		vi.unstubAllGlobals();
	});

	it('plays the owner API’s speech in the chosen voice, and stops on a second press', async () => {
		updateSettings({ ttsVoice: 'af_bella' });
		await toggleTts('Hello there');

		expect(invoke).not.toHaveBeenCalled();
		expect(sent).toEqual([
			{ url: '/api/v1/speak', body: { text: 'Hello there', voice: 'af_bella' } }
		]);
		expect(isTtsPlaying()).toBe(true);
		const audio = FakeAudio.made[0];
		expect(audio.paused).toBe(false);

		await toggleTts('Hello there');
		expect(audio.paused).toBe(true);
		expect(isTtsPlaying()).toBe(false);
	});

	it('is done when the audio ends', async () => {
		await toggleTts('Hi');
		FakeAudio.made[0].onended?.();
		expect(isTtsPlaying()).toBe(false);
	});

	it('says why when there is no speech', async () => {
		const { getToasts } = await import('#lib/stores/toasts.svelte.ts');
		await toggleTts('fail');
		expect(isTtsPlaying()).toBe(false);
		expect(isTtsInitializing()).toBe(false);
		expect(FakeAudio.made).toHaveLength(0);
		expect(getToasts().some((t) => t.message === 'Speech isn’t available.')).toBe(true);
	});
});
