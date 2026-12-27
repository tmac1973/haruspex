import { beforeEach, describe, expect, it, vi } from 'vitest';

const h = vi.hoisted(() => ({
	speechModel: 'nano' as 'nano' | 'large-v3-turbo',
	speechLanguage: 'fr',
	calls: [] as { cmd: string; args?: Record<string, unknown> }[],
	/** Per-command answers; a function is called with the args, an Error is thrown. */
	answers: {} as Record<string, unknown>,
	/** The `voice://listen` handler the module registered. */
	onEvent: null as ((e: { payload: unknown }) => void) | null,
	/** The `download-progress` handler, while something may download. */
	onDownload: null as ((e: { payload: unknown }) => void) | null,
	failNextListen: false,
	toasts: [] as string[]
}));

vi.mock('@tauri-apps/api/core', () => ({
	invoke: async (cmd: string, args?: Record<string, unknown>) => {
		h.calls.push({ cmd, args });
		const a = h.answers[cmd];
		if (a instanceof Error) throw a;
		return typeof a === 'function' ? (a as (x: unknown) => unknown)(args) : a;
	}
}));
vi.mock('#lib/stores/settings.ts', () => ({
	getSettings: () => ({
		speechModel: h.speechModel,
		speechLanguage: h.speechLanguage,
		audioInputDevice: ''
	})
}));
vi.mock('@tauri-apps/api/event', () => ({
	listen: async (name: string, handler: (e: { payload: unknown }) => void) => {
		if (name === 'download-progress') {
			h.onDownload = handler;
			return () => {
				h.onDownload = null;
			};
		}
		if (h.failNextListen) {
			h.failNextListen = false;
			throw new Error('event bus busy');
		}
		h.onEvent = handler;
		return () => {};
	}
}));
vi.mock('#lib/stores/toasts.svelte.ts', () => ({
	showToast: (message: string) => h.toasts.push(message)
}));

import {
	cancelVoiceCapture,
	claimForConversation,
	ensureSpeechReady,
	getPendingPhrases,
	installMediaHold,
	isPagePlaying,
	releaseConversation,
	registerDictationTarget,
	sayInto,
	toggleListeningFor,
	getVoiceCaptureStatus,
	isListeningOwner,
	startListening,
	startVoiceCapture,
	stopAndTranscribe,
	stopListening,
	type DictationTarget
} from './voiceCapture.svelte.ts';

function called(cmd: string) {
	return h.calls.filter((c) => c.cmd === cmd);
}

beforeEach(() => {
	h.speechModel = 'nano';
	h.calls = [];
	h.toasts = [];
	h.answers = {
		speech_to_text_ready: null,
		speech_to_text_transcribe: { text: ' Bonjour. ', notice: null },
		start_recording: undefined,
		stop_recording: { wav: [1, 2, 3], silent: false },
		voice_listen_start: 7,
		voice_listen_stop: undefined
	};
});

const NO_SOUND = 'The microphone sends no sound. Is it muted?';
const STAND_IN = 'Cohere Nano couldn’t start, so voice input uses Whisper base.en.';

describe('ensureSpeechReady', () => {
	it('starts what Settings → Audio picks, and names the language', async () => {
		expect(await ensureSpeechReady()).toBe(true);
		h.speechModel = 'large-v3-turbo';
		expect(await ensureSpeechReady()).toBe(true);
		expect(called('speech_to_text_ready').map((c) => c.args)).toEqual([
			{ model: 'nano', language: 'fr' },
			{ model: 'large-v3-turbo', language: 'fr' }
		]);
		expect(h.toasts).toEqual([]);
	});

	it('says why once when it can’t be had', async () => {
		h.answers.speech_to_text_ready = new Error('Cohere Nano couldn’t be downloaded: offline');
		expect(await ensureSpeechReady()).toBe(false);
		expect(h.toasts).toEqual([
			'Speech recognition isn’t ready: Cohere Nano couldn’t be downloaded: offline'
		]);
	});

	it('tells of a stand-in once, and again only after Nano was back', async () => {
		h.answers.speech_to_text_ready = STAND_IN;
		await ensureSpeechReady();
		await ensureSpeechReady();
		expect(h.toasts).toEqual([STAND_IN]);
		h.answers.speech_to_text_ready = null;
		await ensureSpeechReady();
		h.answers.speech_to_text_ready = STAND_IN;
		await ensureSpeechReady();
		expect(h.toasts).toEqual([STAND_IN, STAND_IN]);
		h.answers.speech_to_text_ready = null;
		await ensureSpeechReady();
	});
});

describe('push-to-talk', () => {
	beforeEach(async () => {
		await stopListening();
	});

	it('starts the model as the key goes down, and gives back what was said', async () => {
		await startVoiceCapture();
		await vi.waitFor(() => expect(called('speech_to_text_ready')).toHaveLength(1));
		expect(getVoiceCaptureStatus()).toBe('recording');
		expect(await stopAndTranscribe()).toBe('Bonjour.');
		expect(called('speech_to_text_ready')).toHaveLength(1);
		expect(called('speech_to_text_transcribe')[0].args).toEqual({
			audio: [1, 2, 3],
			model: 'nano',
			language: 'fr'
		});
		expect(getVoiceCaptureStatus()).toBe('idle');
	});

	it('shows a download once the key is up, and waits for it', async () => {
		let arrived: (v: null) => void = () => {};
		h.answers.speech_to_text_ready = () => new Promise<null>((resolve) => (arrived = resolve));
		await startVoiceCapture();
		await vi.waitFor(() => expect(called('speech_to_text_ready')).toHaveLength(1));
		h.onDownload?.({ payload: { stage: 'Downloading Qwen' } });
		const text = stopAndTranscribe();
		expect(getVoiceCaptureStatus()).toBe('processing');
		h.onDownload?.({ payload: { stage: 'Downloading the speech model (1 of 2)' } });
		expect(getVoiceCaptureStatus()).toBe('downloading');
		arrived(null);
		expect(await text).toBe('Bonjour.');
		expect(getVoiceCaptureStatus()).toBe('idle');
		expect(h.onDownload).toBeNull();
	});

	it('drops the recording when there is no speech model, with one toast', async () => {
		h.answers.speech_to_text_ready = new Error('offline');
		await startVoiceCapture();
		expect(await stopAndTranscribe()).toBeNull();
		expect(called('speech_to_text_transcribe')).toHaveLength(0);
		expect(h.toasts).toEqual(['Speech recognition isn’t ready: offline']);
		expect(getVoiceCaptureStatus()).toBe('idle');
	});

	it('says so when nothing was said, and transcribes nothing after Esc', async () => {
		h.answers.speech_to_text_transcribe = { text: '', notice: null };
		await startVoiceCapture();
		expect(await stopAndTranscribe()).toBeNull();
		expect(h.toasts).toEqual(['No speech detected']);
		await startVoiceCapture();
		await cancelVoiceCapture();
		expect(await stopAndTranscribe()).toBeNull();
		expect(called('speech_to_text_transcribe')).toHaveLength(1);
	});

	it('asks whether the microphone is muted when it sent no sound, each time and at once', async () => {
		h.answers.stop_recording = { wav: [0, 0], silent: true };
		// The first start may download for minutes: there is nothing to write down.
		let arrived: (v: null) => void = () => {};
		h.answers.speech_to_text_ready = () => new Promise<null>((resolve) => (arrived = resolve));
		for (const toasts of [[NO_SOUND], [NO_SOUND, NO_SOUND]]) {
			await startVoiceCapture();
			expect(await stopAndTranscribe()).toBeNull();
			expect(h.toasts).toEqual(toasts);
			expect(getVoiceCaptureStatus()).toBe('idle');
		}
		expect(called('speech_to_text_transcribe')).toHaveLength(0);
		arrived(null);
		await ensureSpeechReady();
	});
});

/** A composer: its text, and the sends it took. */
function fakeTarget(text = '', canSend = true) {
	const t = {
		text,
		sent: [] as string[],
		getText: () => t.text,
		setText: (x: string) => {
			t.text = x;
		},
		send: async () => {
			if (!canSend) return false;
			t.sent.push(t.text);
			t.text = '';
			return true;
		}
	};
	return t satisfies DictationTarget;
}

/** Fire a listener event and let the module's queue run it. */
async function fire(payload: Record<string, unknown>) {
	h.onEvent?.({ payload: { session: 7, ...payload } });
	for (let i = 0; i < 5; i++) await Promise.resolve();
	await new Promise((r) => setTimeout(r, 0));
}

describe('constant listening', () => {
	const token = Symbol('mic');

	beforeEach(async () => {
		await stopListening();
	});

	it('adds each phrase to the composer, in order', async () => {
		const t = fakeTarget('Draft:');
		await startListening(token, t);
		expect(getVoiceCaptureStatus()).toBe('listening');
		expect(isListeningOwner(token)).toBe(true);
		await fire({ type: 'PhraseQueued', seq: 1 });
		expect(getPendingPhrases()).toBe(1);
		await fire({ type: 'Phrase', seq: 1, text: ' First idea.' });
		await fire({ type: 'Phrase', seq: 2, text: 'Second idea.' });
		expect(t.text).toBe('Draft: First idea. Second idea.');
		expect(getPendingPhrases()).toBe(0);
	});

	it('says each time that the microphone went silent, and goes on listening', async () => {
		const t = fakeTarget();
		await startListening(token, t);
		await fire({ type: 'NoSound' });
		await fire({ type: 'Phrase', seq: 1, text: 'It was muted.' });
		await fire({ type: 'NoSound' });
		expect(h.toasts).toEqual([NO_SOUND, NO_SOUND]);
		expect(t.text).toBe('It was muted.');
		expect(getVoiceCaptureStatus()).toBe('listening');
	});

	it('delete that takes back exactly the last phrase', async () => {
		const t = fakeTarget('Typed.');
		await startListening(token, t);
		await fire({ type: 'Phrase', seq: 1, text: 'Keep this.' });
		await fire({ type: 'Phrase', seq: 2, text: 'Not this.' });
		await fire({ type: 'Phrase', seq: 3, text: 'Delete that.' });
		expect(t.text).toBe('Typed. Keep this.');
		await fire({ type: 'Phrase', seq: 4, text: 'Scratch that.' });
		expect(t.text).toBe('Typed. Keep this.');
		expect(h.toasts).toContain('Nothing to delete');
	});

	it('send it sends the composer without the trigger, and keeps listening', async () => {
		const t = fakeTarget();
		await startListening(token, t);
		await fire({ type: 'Phrase', seq: 1, text: 'One thing.' });
		await fire({ type: 'Phrase', seq: 2, text: 'And another, send it.' });
		expect(t.sent).toEqual(['One thing. And another']);
		expect(getVoiceCaptureStatus()).toBe('listening');
	});

	it('says so when the composer can’t send yet', async () => {
		const t = fakeTarget('', false);
		await startListening(token, t);
		await fire({ type: 'Phrase', seq: 1, text: 'Hello, send it.' });
		expect(t.text).toBe('Hello');
		expect(h.toasts.some((m) => m.startsWith('Couldn’t send yet'))).toBe(true);
	});

	it('ignores another window’s session', async () => {
		const t = fakeTarget();
		await startListening(token, t);
		h.onEvent?.({ payload: { type: 'Phrase', session: 99, seq: 1, text: 'Not mine.' } });
		await fire({ type: 'Paused', paused: true });
		expect(t.text).toBe('');
		expect(getVoiceCaptureStatus()).toBe('paused');
	});

	it('resets and tells the user when it stops for silence', async () => {
		await startListening(token, fakeTarget());
		await fire({ type: 'Stopped', reason: 'Idle' });
		expect(getVoiceCaptureStatus()).toBe('idle');
		expect(isListeningOwner(token)).toBe(false);
		expect(h.toasts.some((m) => m.includes('5 minutes of silence'))).toBe(true);
	});

	it('stopListening releases the mic, and does nothing when not listening', async () => {
		const before = called('voice_listen_stop').length;
		await startListening(token, fakeTarget());
		await stopListening();
		expect(called('voice_listen_stop')).toHaveLength(before + 1);
		await stopListening();
		expect(called('voice_listen_stop')).toHaveLength(before + 1);
	});

	it('listens in the language Settings → Audio names, and tells of a stand-in', async () => {
		await startListening(token, fakeTarget());
		expect(called('voice_listen_start').at(-1)?.args).toEqual({
			deviceName: undefined,
			model: 'nano',
			language: 'fr'
		});
		await fire({ type: 'Notice', message: STAND_IN });
		await fire({ type: 'Notice', message: STAND_IN });
		expect(h.toasts).toEqual([STAND_IN]);
	});

	it('does not open the mic without a speech model', async () => {
		h.answers.speech_to_text_ready = new Error('no');
		await startListening(token, fakeTarget());
		expect(called('voice_listen_start')).toHaveLength(0);
		expect(getVoiceCaptureStatus()).toBe('idle');
	});

	it('resets status and retries listen after a transient listen failure', async () => {
		const savedOnEvent = h.onEvent;
		try {
			vi.resetModules();
			const fresh = await import('./voiceCapture.svelte.ts');
			h.failNextListen = true;
			await fresh.startListening(token, fakeTarget());
			expect(fresh.getVoiceCaptureStatus()).toBe('idle');
			expect(h.toasts.some((m) => m.includes('event bus busy'))).toBe(true);
			await fresh.startListening(token, fakeTarget());
			expect(fresh.getVoiceCaptureStatus()).toBe('listening');
			await fresh.stopListening();
		} finally {
			h.onEvent = savedOnEvent;
		}
	});
});

describe('Shift+F2 and in-page audio', () => {
	beforeEach(async () => {
		await stopListening();
	});

	it('starts into the active session’s composer, and stops on the second press', async () => {
		const a = fakeTarget();
		const b = fakeTarget();
		const offA = registerDictationTarget(Symbol('a'), {
			surface: 'code',
			key: () => 's1',
			target: a,
			say: () => {}
		});
		const tokenB = Symbol('b');
		const offB = registerDictationTarget(tokenB, {
			surface: 'code',
			key: () => 's2',
			target: b,
			say: () => {}
		});
		await toggleListeningFor('code', 's2');
		expect(isListeningOwner(tokenB)).toBe(true);
		await fire({ type: 'Phrase', seq: 1, text: 'For s2.' });
		expect(b.text).toBe('For s2.');
		expect(a.text).toBe('');
		const stops = called('voice_listen_stop').length;
		await toggleListeningFor('code', 's2');
		expect(called('voice_listen_stop')).toHaveLength(stops + 1);
		expect(getVoiceCaptureStatus()).toBe('idle');
		offA();
		offB();
	});

	it('says so when the tab has no composer', async () => {
		await toggleListeningFor('shell', 'nope');
		expect(called('voice_listen_start')).toHaveLength(0);
		expect(h.toasts).toContain('No composer to dictate into here');
	});

	it('a composer that unregistered is no longer offered', async () => {
		const off = registerDictationTarget(Symbol('c'), {
			surface: 'chat',
			key: () => undefined,
			target: fakeTarget(),
			say: () => {}
		});
		off();
		await toggleListeningFor('chat');
		expect(called('voice_listen_start')).toHaveLength(0);
	});

	it('gives what F2 heard to the shown notebook’s composer, and says when it has none', () => {
		const said: string[] = [];
		const off = registerDictationTarget(Symbol('n'), {
			surface: 'notebook',
			key: () => 'n1',
			target: fakeTarget(),
			say: (text) => said.push(text)
		});
		expect(sayInto('notebook', 'n1', 'Add a card.')).toBe(true);
		expect(sayInto('notebook', 'n2', 'Not here.')).toBe(false);
		expect(sayInto('code', 'n1', 'Nor here.')).toBe(false);
		off();
		expect(sayInto('notebook', 'n1', 'Gone.')).toBe(false);
		expect(said).toEqual(['Add a card.']);
	});

	it('holds listening while page audio plays, and lets go when it ends', async () => {
		const remove = installMediaHold(document);
		await startListening(Symbol('m'), fakeTarget());
		const el = document.createElement('audio');
		document.body.append(el);
		// jsdom players never really play; say this one is.
		let paused = false;
		Object.defineProperty(el, 'paused', { configurable: true, get: () => paused });
		el.dispatchEvent(new Event('play'));
		expect(called('voice_listen_hold').map((c) => c.args)).toEqual([{ hold: true }]);
		paused = true;
		el.dispatchEvent(new Event('ended'));
		expect(called('voice_listen_hold').map((c) => c.args)).toEqual([
			{ hold: true },
			{ hold: false }
		]);
		remove();
		el.remove();
	});

	it('does not hold for muted audio, or when not listening', async () => {
		const remove = installMediaHold(document);
		const el = document.createElement('audio');
		document.body.append(el);
		let paused = false;
		Object.defineProperty(el, 'paused', { configurable: true, get: () => paused });
		// Not listening: nothing to hold.
		el.dispatchEvent(new Event('play'));
		paused = true;
		el.dispatchEvent(new Event('pause'));
		expect(called('voice_listen_hold')).toHaveLength(0);
		// Listening, but the player is muted.
		await startListening(Symbol('m'), fakeTarget());
		el.muted = true;
		paused = false;
		el.dispatchEvent(new Event('play'));
		expect(called('voice_listen_hold')).toHaveLength(0);
		remove();
		el.remove();
	});
});

describe('while a spoken conversation has the microphone', () => {
	beforeEach(async () => {
		await stopListening();
	});

	it('is given only when nothing uses it, and opens nothing else until released', async () => {
		const hold = vi.fn();
		expect(claimForConversation(hold)).toBe(true);
		expect(claimForConversation(hold)).toBe(false);
		expect(getVoiceCaptureStatus()).toBe('conversation');

		h.calls = [];
		h.toasts = [];
		const target = fakeTarget();
		const unregister = registerDictationTarget(Symbol('mic'), {
			surface: 'chat',
			key: () => 'c',
			target,
			say: () => {}
		});
		await startVoiceCapture();
		expect(await stopAndTranscribe()).toBeNull();
		await toggleListeningFor('chat');
		await startListening(Symbol('mic'), target);
		expect(h.calls).toEqual([]);
		expect(h.toasts).toEqual([]);

		releaseConversation();
		unregister();
		expect(getVoiceCaptureStatus()).toBe('idle');
	});

	it('is told when the page starts and stops playing sound', () => {
		const remove = installMediaHold(document);
		const audio = document.createElement('audio');
		document.body.append(audio);
		const hold = vi.fn();
		claimForConversation(hold);
		Object.defineProperty(audio, 'paused', { value: false, configurable: true });
		audio.dispatchEvent(new Event('play'));
		expect(isPagePlaying()).toBe(true);
		Object.defineProperty(audio, 'paused', { value: true, configurable: true });
		audio.dispatchEvent(new Event('pause'));
		expect(hold.mock.calls).toEqual([[true], [false]]);
		expect(isPagePlaying()).toBe(false);

		releaseConversation();
		Object.defineProperty(audio, 'paused', { value: false, configurable: true });
		audio.dispatchEvent(new Event('play'));
		expect(hold).toHaveBeenCalledTimes(2);
		audio.remove();
		remove();
	});
});
