import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { IoEvent } from '#lib/audio/conversation/io.ts';
import type { ConversationEvent } from '#lib/ipc/gen/ConversationEvent.ts';

type Handler = (e: { payload: unknown }) => void;

const h = vi.hoisted(() => ({
	calls: [] as string[],
	args: {} as Record<string, unknown>,
	/** What a command does instead of answering null. */
	answers: {} as Record<string, () => unknown>,
	toast: vi.fn(),
	handlers: new Map<string, Set<(e: { payload: unknown }) => void>>()
}));

vi.mock('@tauri-apps/api/core', () => ({
	isTauri: () => true,
	invoke: async (cmd: string, args?: unknown) => {
		h.calls.push(cmd);
		h.args[cmd] = args;
		return h.answers[cmd] ? h.answers[cmd]() : null;
	}
}));
vi.mock('@tauri-apps/api/event', () => ({
	listen: async (name: string, handler: Handler) => {
		const all = h.handlers.get(name) ?? new Set();
		h.handlers.set(name, all.add(handler));
		return () => all.delete(handler);
	}
}));
vi.mock('#lib/ipc/transport.ts', async (importOriginal) => ({
	...(await importOriginal<object>()),
	isTauriRuntime: () => true
}));
vi.mock('#lib/stores/toasts.svelte.ts', () => ({ showToast: h.toast }));
vi.mock('#lib/stores/settings.ts', () => ({
	DEFAULT_TTS_VOICE: 'af_heart',
	getSettings: () => ({
		audioInputDevice: 'Desk mic',
		audioOutputDevice: '',
		ttsVoice: '',
		conversationVoice: 'saved:me',
		speechModel: 'nano',
		speechLanguage: 'en'
	})
}));

import { desktopIo } from '#lib/audio/conversation/desktopIo.ts';

const settle = () => new Promise((r) => setTimeout(r));
const emit = (name: string, payload: unknown) =>
	h.handlers.get(name)?.forEach((on) => on({ payload }));
const engine = (event: ConversationEvent) => emit('voice://conversation', event);
/** A promise that the test settles. */
function gate<T>() {
	let open!: (value: T) => void;
	let refuse!: (why: unknown) => void;
	const wait = new Promise<T>((resolve, reject) => {
		open = resolve;
		refuse = reject;
	});
	return { wait, open, refuse };
}

let events: IoEvent[];
let downloading: boolean[];
const begin = (io = desktopIo()) => ({
	io,
	started: io.start(
		(e) => events.push(e),
		(on) => downloading.push(on)
	)
});

beforeEach(() => {
	h.calls = [];
	h.args = {};
	h.handlers.clear();
	h.answers = {
		voice_turn_model_path: () => '/models/turn.onnx',
		pocket_tts_download: () => true,
		voice_conversation_start: () => 7
	};
	h.toast.mockClear();
	events = [];
	downloading = [];
});

describe('starting on this computer', () => {
	it('gets everything ready first, and starts with what Settings → Audio says', async () => {
		await begin().started;
		expect(h.calls).toEqual([
			'speech_to_text_ready',
			'voice_turn_model_path',
			'pocket_tts_download',
			'voice_conversation_start'
		]);
		expect(h.args.pocket_tts_download).toEqual({ voice: 'saved:me' });
		expect(h.args.voice_conversation_start).toEqual({
			deviceName: 'Desk mic',
			outputDevice: null,
			voice: 'saved:me',
			ttsVoice: 'af_heart',
			speechModel: 'nano',
			speechLanguage: 'en',
			turnModelPath: '/models/turn.onnx'
		});
	});

	it('downloads the turn detector the first time, and says so meanwhile', async () => {
		const download = gate<string>();
		h.answers.voice_turn_model_path = () => null;
		h.answers.voice_turn_model_download = () => download.wait;
		const { started } = begin();
		await settle();
		emit('download-progress', { stage: 'Downloading a chat model' });
		expect(downloading).toEqual([]);
		emit('download-progress', { stage: 'Downloading the turn detector' });
		expect(downloading).toEqual([true]);
		download.open('/models/new.onnx');
		await started;
		expect(downloading).toEqual([true, false]);
		expect(h.args.voice_conversation_start).toMatchObject({ turnModelPath: '/models/new.onnx' });
	});

	it('speaks with Kokoro when that is chosen, or all that this computer can run', async () => {
		h.answers.pocket_tts_download = () => false;
		await begin().started;
		expect(h.calls.slice(-3)).toEqual([
			'pocket_tts_download',
			'tts_initialize',
			'voice_conversation_start'
		]);
		expect(h.args.voice_conversation_start).toMatchObject({
			voice: 'kokoro',
			ttsVoice: 'af_heart'
		});
		expect(h.toast).not.toHaveBeenCalled();
	});

	it('speaks with Kokoro when the voice can’t be downloaded, and says why', async () => {
		h.answers.pocket_tts_download = () => {
			emit('download-progress', { stage: 'Downloading the conversation voice (1 of 3)' });
			throw 'no network';
		};
		await begin().started;
		expect(downloading).toEqual([true, false]);
		expect(h.calls).toContain('tts_initialize');
		expect(h.args.voice_conversation_start).toMatchObject({ voice: 'kokoro' });
		expect(h.toast.mock.calls).toEqual([
			["Kokoro is speaking, because the conversation voice wasn't downloaded: no network"]
		]);
	});

	it('keeps events that come before the session has its id, and drops other windows’', async () => {
		const id = gate<number>();
		h.answers.voice_conversation_start = () => id.wait;
		const { started } = begin();
		await settle();
		engine({ type: 'Started', session: 7 });
		engine({ type: 'Started', session: 6 });
		expect(events).toEqual([]);
		id.open(7);
		await started;
		engine({ type: 'Held', session: 6, held: true });
		engine({ type: 'Held', session: 7, held: true });
		expect(events).toEqual([
			{ type: 'Started', session: 7 },
			{ type: 'Held', session: 7, held: true }
		]);
	});

	it.each([
		['speech_to_text_ready', 'no space left', 'Speech recognition isn’t ready: no space left'],
		['voice_conversation_start', 'No microphone found', 'No microphone found']
	])('rejects with the reason when %s fails', async (cmd, why, words) => {
		h.answers[cmd] = () => Promise.reject(why);
		const { io, started } = begin();
		const reason = await started.then(
			() => '',
			(e: unknown) => (e instanceof Error ? e.message : String(e))
		);
		expect(reason).toBe(words);
		io.stop();
		expect(h.handlers.get('voice://conversation')?.size).toBe(0);
		expect(h.handlers.get('download-progress')?.size).toBe(0);
	});
});

describe('orders', () => {
	it('go one at a time, so a hush never passes a sentence', async () => {
		const { io, started } = begin();
		await started;
		h.calls = [];
		const first = gate<null>();
		h.answers.voice_conversation_say = () => first.wait;
		io.say(1, 'One.');
		io.hush();
		io.resume();
		io.hold(true);
		await settle();
		expect(h.calls).toEqual(['voice_conversation_say']);
		first.open(null);
		await settle();
		expect(h.calls).toEqual([
			'voice_conversation_say',
			'voice_conversation_hush',
			'voice_conversation_resume',
			'voice_conversation_hold'
		]);
		expect(h.args.voice_conversation_hold).toEqual({ hold: true });
	});

	it('tell of a sentence that could not be given to the voice', async () => {
		const { io, started } = begin();
		await started;
		h.answers.voice_conversation_say = () => Promise.reject('gone');
		io.say(3, 'One.');
		await settle();
		expect(events).toEqual([{ type: 'Error', session: 7, message: 'gone', id: 3 }]);
	});
});

describe('stopping', () => {
	it('ends it in Rust, and hears and orders nothing more', async () => {
		const { io, started } = begin();
		await started;
		h.calls = [];
		io.stop();
		io.stop();
		io.say(1, 'One.');
		engine({ type: 'Stopped', session: 7, reason: 'User' });
		await settle();
		expect(new Set(h.calls)).toEqual(new Set(['voice_conversation_stop']));
		expect(events).toEqual([]);
	});

	it('while a model is on its way never opens the microphone', async () => {
		const ready = gate<null>();
		h.answers.speech_to_text_ready = () => ready.wait;
		const { io, started } = begin();
		const failed = expect(started).rejects.toThrow('turned off before it started');
		await settle();
		io.stop();
		ready.open(null);
		await failed;
		expect(h.calls).toEqual(['speech_to_text_ready']);
	});

	it('while the voice is on its way says nothing about it', async () => {
		const voice = gate<boolean>();
		h.answers.pocket_tts_download = () => voice.wait;
		const { io, started } = begin();
		const failed = expect(started).rejects.toThrow('turned off before it started');
		await settle();
		io.stop();
		voice.refuse('no network');
		await failed;
		expect(h.calls.at(-1)).toBe('pocket_tts_download');
		expect(h.toast).not.toHaveBeenCalled();
	});

	it('ends one that gets going just after, before the next one starts', async () => {
		const id = gate<number>();
		h.answers.voice_conversation_start = () => id.wait;
		const { io, started } = begin();
		const failed = expect(started).rejects.toThrow('turned off');
		await settle();
		io.stop();

		h.answers.voice_conversation_start = () => 8;
		const next = begin();
		await settle();
		expect(h.calls.filter((c) => c === 'voice_conversation_start')).toHaveLength(1);
		id.open(7);
		await failed;
		await next.started;
		expect(h.calls.slice(-2)).toEqual(['voice_conversation_stop', 'voice_conversation_start']);
		next.io.stop();
	});
});
