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
