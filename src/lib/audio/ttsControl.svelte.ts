/**
 * Shared TTS playback state.
 *
 * Both the on-screen SpeakerButton (per-message) and the global F3
 * read-aloud hotkey go through this module so a button-start +
 * hotkey-stop (or vice versa) work cleanly.
 *
 * The window plays on the computer's speakers through Rust. A browser has
 * no Tauri: it asks the owner API for the audio (`/api/v1/speak`) and plays
 * it itself.
 */

import { rpc } from '#lib/ipc/rpc.ts';
import { invoke } from '@tauri-apps/api/core';
import { isTauriRuntime } from '#lib/ipc/transport.ts';
import { getSettings, DEFAULT_TTS_VOICE } from '#lib/stores/settings.ts';
import { showToast } from '#lib/stores/toasts.svelte.ts';
import { errMessage } from '#lib/utils/error.ts';

/** The most `/api/v1/speak` reads in one go (core's `MAX_SPEECH_CHARS`). */
const MAX_SPEECH_CHARS = 4000;

let playing = $state(false);
let initializing = $state(false);

/** The browser's player while it reads, and a count that retires a stale one. */
let player: HTMLAudioElement | null = null;
let browserRun = 0;

export function isTtsPlaying(): boolean {
	return playing;
}

export function isTtsInitializing(): boolean {
	return initializing;
}

/**
 * Toggle TTS playback. When called while playing, stops. Otherwise
 * initializes (if needed) and plays the given text. Polls the Rust
 * side every 500 ms so `isTtsPlaying()` flips back to false when the
 * audio finishes naturally.
 */
export async function toggleTts(text: string): Promise<void> {
	const trimmed = text?.trim() ?? '';
	if (!trimmed) return;

	if (!isTauriRuntime()) return toggleInBrowser(trimmed);

	if (playing) {
		await invoke('tts_stop_playback');
		playing = false;
		return;
	}

	const initialized = await invoke<boolean>('tts_is_initialized');
	if (!initialized) {
		initializing = true;
		try {
			await rpc.tts_initialize();
		} catch (e) {
			console.error('TTS init failed:', e);
			initializing = false;
			return;
		}
		initializing = false;
	}

	playing = true;
	try {
		const settings = getSettings();
		await invoke('tts_synthesize_and_play', {
			text: trimmed,
			voice: settings.ttsVoice || DEFAULT_TTS_VOICE,
			outputDevice: settings.audioOutputDevice || undefined
		});
		const interval = setInterval(async () => {
			const still = await invoke<boolean>('tts_is_playing');
			if (!still) {
				playing = false;
				clearInterval(interval);
			}
		}, 500);
	} catch (e) {
		console.error('TTS failed:', e);
		playing = false;
	}
}

export async function stopTts(): Promise<void> {
	if (!isTauriRuntime()) return stopInBrowser();
	if (!playing) return;
	await invoke('tts_stop_playback');
	playing = false;
}

function stopInBrowser(): void {
	browserRun++;
	player?.pause();
	player = null;
	playing = false;
	initializing = false;
}

/** Fetch `text` read aloud from the owner API and play it here. */
async function toggleInBrowser(text: string): Promise<void> {
	if (playing || initializing) return stopInBrowser();
	const run = ++browserRun;
	initializing = true;
	try {
		const res = await fetch('/api/v1/speak', {
			method: 'POST',
			credentials: 'same-origin',
			headers: { 'Content-Type': 'application/json', 'X-Haruspex': '1' },
			body: JSON.stringify({
				text: text.slice(0, MAX_SPEECH_CHARS),
				voice: getSettings().ttsVoice || DEFAULT_TTS_VOICE
			})
		});
		if (!res.ok) {
			const body = (await res.json().catch(() => ({}))) as { error?: string };
			throw new Error(body.error || `Speech failed (${res.status}).`);
		}
		const url = URL.createObjectURL(await res.blob());
		if (run !== browserRun) {
			URL.revokeObjectURL(url);
			return;
		}
		const audio = new Audio(url);
		const done = () => {
			URL.revokeObjectURL(url);
			if (player === audio) stopInBrowser();
		};
		audio.onended = done;
		audio.onerror = done;
		player = audio;
		initializing = false;
		playing = true;
		await audio.play();
	} catch (e) {
		if (run !== browserRun) return;
		stopInBrowser();
		showToast(errMessage(e), { kind: 'error' });
	}
}
