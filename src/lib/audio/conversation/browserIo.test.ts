/** A conversation in a browser page: its socket, its microphone, and what happens when either goes. */
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { ToWorklet } from '#lib/audio/conversation/browserSound.ts';
import type { ConversationIo, IoEvent } from '#lib/audio/conversation/io.ts';
import type { ConversationEvent } from '#lib/ipc/gen/ConversationEvent.ts';
import type { VoiceMessage } from '#lib/ipc/gen/VoiceMessage.ts';
import type { VoiceOrder } from '#lib/ipc/gen/VoiceOrder.ts';

const h = vi.hoisted(() => ({ progress: [] as ((p: { stage: string }) => void)[] }));

vi.mock('#lib/models/progress.ts', () => ({
	listenDownloadProgress: async (on: (p: { stage: string }) => void) => {
		h.progress.push(on);
		return () => void h.progress.splice(h.progress.indexOf(on), 1);
	}
}));

import { browserCanTalk, browserIo } from '#lib/audio/conversation/browserIo.ts';

const LOST = 'The connection to Haruspex was lost.';
const IN_BACKGROUND = 'The conversation stopped: it needs this page open and the screen on.';

/** Haruspex's end of a socket. */
class FakeSocket {
	static all: FakeSocket[] = [];
	onopen!: () => void;
	onmessage!: (e: { data: unknown }) => void;
	onclose!: (e: { code: number }) => void;
	orders: VoiceOrder[] = [];
	frames: ArrayBuffer[] = [];
	left = false;
	constructor(readonly url: URL) {
		FakeSocket.all.push(this);
	}
	send(data: string | ArrayBuffer) {
		if (typeof data === 'string') this.orders.push(JSON.parse(data) as VoiceOrder);
		else this.frames.push(data);
	}
	close() {
		this.left = true;
		// It comes later, and is about a socket that nobody uses any more.
		setTimeout(() => this.onclose({ code: 1005 }));
	}
	tell(message: ConversationEvent | VoiceMessage) {
		this.onmessage({ data: JSON.stringify(message) });
	}
	starts() {
		this.onopen();
		this.tell({ type: 'Started', session: 3 });
	}
}

class FakeTrack extends EventTarget {
	readyState = 'live';
	stop = () => (this.readyState = 'ended');
	getSettings = () => ({ echoCancellation: device.takesEchoOut });
}

const device = {
	takesEchoOut: true as unknown,
	/** Why the browser refuses the microphone. */
	refuses: null as Error | null,
	/** The browser asks the user first. */
	asks: null as Promise<void> | null,
	tracks: [] as FakeTrack[],
	contexts: [] as { state: string; outputLatency?: number; resume: () => void }[],
	/** What the audio thread was told. */
	told: [] as ToWorklet[],
	thread: null as unknown as { onmessage: (e: { data: unknown }) => void },
	screens: [] as { on: boolean }[]
};

let ready: () => Promise<unknown>;
let touch: boolean;
let events: IoEvent[];
let downloading: boolean[];
let io: ConversationIo;
/** How the start ended. */
let outcome: string | null;

const settle = () => vi.advanceTimersByTimeAsync(0);
const seconds = (s: number) => vi.advanceTimersByTimeAsync(s * 1000);
const socket = () => FakeSocket.all.at(-1)!;
const orders = () => socket().orders.filter((o) => o.type !== 'start');
const answers = (answer: object, status = 200) => {
	ready = async () => new Response(JSON.stringify(answer), { status });
};

async function begin() {
	io = browserIo();
	outcome = null;
	void io
		.start(
			(e) => events.push(e),
			(on) => downloading.push(on)
		)
		.then(
			() => (outcome = 'started'),
			(e: Error) => (outcome = e.message)
		);
	await settle();
}
/** A conversation that is on. */
async function talks() {
	await begin();
	socket().starts();
	await settle();
	expect(outcome).toBe('started');
	events = [];
}
/** The network breaks off. */
async function drops(code = 1006) {
	socket().onclose({ code });
	await settle();
}
function hide(hidden: boolean) {
	vi.spyOn(document, 'hidden', 'get').mockReturnValue(hidden);
	document.dispatchEvent(new Event('visibilitychange'));
}
/** Everything that a conversation holds was given back. */
function expectAllOff() {
	expect(device.tracks.every((t) => t.readyState === 'ended')).toBe(true);
	expect(device.contexts.every((c) => c.state === 'closed')).toBe(true);
	expect(device.screens.every((s) => !s.on)).toBe(true);
	expect(socket()?.left ?? true).toBe(true);
}

beforeEach(() => {
	vi.useFakeTimers();
	FakeSocket.all = [];
	h.progress = [];
	events = [];
	downloading = [];
	touch = false;
	Object.assign(device, { takesEchoOut: true, refuses: null, asks: null });
	Object.assign(device, { tracks: [], contexts: [], told: [], screens: [] });
	answers({ ready: true, reason: null });

	vi.stubGlobal('isSecureContext', true);
	vi.stubGlobal('WebSocket', FakeSocket);
	vi.stubGlobal('fetch', async (url: string) => {
		expect(url).toBe('/api/v1/voice/ready');
		return ready();
	});
	vi.stubGlobal('matchMedia', (query: string) => ({
		matches: query === '(pointer: coarse)' && touch
	}));
	vi.stubGlobal(
		'AudioContext',
		class {
			state = 'suspended';
			destination = {};
			audioWorklet = { addModule: async () => {} };
			constructor() {
				device.contexts.push(this);
			}
			resume = async () => void (this.state = 'running');
			close = async () => void (this.state = 'closed');
			createMediaStreamSource = () => ({ connect: () => {} });
		}
	);
	vi.stubGlobal(
		'AudioWorkletNode',
		class {
			port = { postMessage: (m: ToWorklet) => device.told.push(m), onmessage: () => {} };
			constructor() {
				device.thread = this.port;
			}
			connect() {}
		}
	);
	vi.stubGlobal('navigator', {
		mediaDevices: {
			getUserMedia: async () => {
				await device.asks;
				if (device.refuses) throw device.refuses;
				const track = new FakeTrack();
				device.tracks.push(track);
				return { getAudioTracks: () => [track], getTracks: () => [track] };
			}
		},
		wakeLock: {
			request: async () => {
				const screen = { on: true, release: async () => void (screen.on = false) };
				device.screens.push(screen);
				return screen;
			}
		}
	});
	return async () => {
		io?.stop();
		await settle();
		expectAllOff();
		expect(vi.getTimerCount()).toBe(0);
		vi.useRealTimers();
		vi.unstubAllGlobals();
		vi.restoreAllMocks();
	};
});

describe('starting in a browser', () => {
	it('asks whether it may, opens the microphone, and is on when the engine has started', async () => {
		await begin();
		expect(socket().url.href).toBe('ws://localhost:3000/api/v1/voice');
		socket().onopen();
		expect(socket().orders).toEqual([{ type: 'start', takeTurns: false }]);
		expect(outcome).toBeNull();
		socket().tell({ type: 'Started', session: 3 });
		await settle();
		expect(outcome).toBe('started');
		expect(events).toEqual([{ type: 'Started', session: 3 }]);
	});

	it('makes its AudioContext before it waits for anything: it has to be in the click', () => {
		io = browserIo();
		void io.start(
			() => {},
			() => {}
		);
		expect(device.contexts.map((c) => c.state)).toEqual(['running']);
	});

	it('waits for the microphone with it on Android, where only then it has the call’s volume', async () => {
		vi.stubGlobal('navigator', { ...navigator, userAgent: 'Mozilla/5.0 (Linux; Android 10; K)' });
		let allow = () => {};
		device.asks = new Promise<void>((r) => (allow = r));
		await begin();
		expect(device.contexts).toEqual([]);
		allow();
		await settle();
		expect(device.tracks).toHaveLength(1);
		expect(device.contexts.map((c) => c.state)).toEqual(['running']);
	});

	it('takes turns when the browser doesn’t take the echo out', async () => {
		device.takesEchoOut = false;
		await begin();
		socket().onopen();
		expect(socket().orders).toEqual([{ type: 'start', takeTurns: true }]);
	});

	it('gives the reason when Haruspex can’t, and opens no microphone for it', async () => {
		answers({ ready: false, reason: 'Guests can’t talk with Haruspex.' }, 403);
		await begin();
		expect(outcome).toBe('Guests can’t talk with Haruspex.');
		expect(device.tracks).toEqual([]);
		expect(FakeSocket.all).toEqual([]);
	});

	it('says that the browser refused the microphone', async () => {
		device.refuses = new DOMException('Permission denied', 'NotAllowedError');
		await begin();
		expect(outcome).toMatch(/^Mic error: the browser wasn't allowed to use the microphone/);
	});

	it('says why the speech models couldn’t be started, and doesn’t try again', async () => {
		await begin();
		socket().onopen();
		const message = 'The speech model couldn’t be downloaded.';
		socket().tell({ type: 'Error', session: 0, message, id: null });
		await drops(4006);
		expect(outcome).toBe(message);
		expect(events).toEqual([]);
		await seconds(20);
		expect(FakeSocket.all).toHaveLength(1);
	});

	it('shows a download of its own meanwhile', async () => {
		await begin();
		for (const on of h.progress) on({ stage: 'Downloading a chat model' });
		expect(downloading).toEqual([]);
		for (const on of h.progress) on({ stage: 'Downloading speech model' });
		expect(downloading).toEqual([true]);
		socket().starts();
		await settle();
		expect(downloading).toEqual([true, false]);
		expect(h.progress).toEqual([]);
	});

	it('gives everything back when it is turned off at any time of the start', async () => {
		let answer: (response: Response) => void = () => {};
		ready = () => new Promise<Response>((r) => (answer = r));
		await begin();
		io.stop();
		answer(new Response('{"ready":true}'));
		await seconds(20);
		expect(FakeSocket.all).toEqual([]);
		expectAllOff();
	});

	it('gives back a microphone that the user allows only after turning it off', async () => {
		let allow = () => {};
		device.asks = new Promise<void>((r) => (allow = r));
		await begin();
		expect(device.tracks).toEqual([]);
		io.stop();
		allow();
		await settle();
		expect(device.tracks).toHaveLength(1);
		expectAllOff();
	});

	it('is there only on a secure page of a browser that can record', () => {
		expect(browserCanTalk()).toBe(true);
		vi.stubGlobal('isSecureContext', false);
		expect(browserCanTalk()).toBe(false);
		vi.stubGlobal('isSecureContext', true);
		vi.stubGlobal('AudioWorkletNode', undefined);
		expect(browserCanTalk()).toBe(false);
	});
});

describe('talking', () => {
	it('sends the microphone and its orders only while the engine is on', async () => {
		await begin();
		socket().onopen();
		io.say(1, 'Too early.');
		device.thread.onmessage({ data: new ArrayBuffer(640) });
		expect(socket().frames).toEqual([]);
		socket().tell({ type: 'Started', session: 3 });
		device.thread.onmessage({ data: new ArrayBuffer(640) });
		io.say(2, 'Hello.');
		io.resume();
		io.hush();
		io.hold(true);
		expect(socket().frames).toHaveLength(1);
		expect(orders()).toEqual([
			{ type: 'say', id: 2, text: 'Hello.' },
			{ type: 'resume' },
			{ type: 'hush' },
			{ type: 'hold', on: true }
		]);
	});

	it('hands speech and what to do with it to the speakers, in order', async () => {
		await talks();
		const speech = new Uint8Array([7, 1, 0, 0, 10, 20, 30, 40]);
		socket().onmessage({ data: speech.buffer });
		socket().tell({ type: 'output', action: 'end', id: 263 });
		socket().tell({ type: 'output', action: 'pause', id: null });
		expect(device.told).toEqual([
			{ action: 'speech', id: 263, pcm: new Uint8Array([10, 20, 30, 40]).buffer },
			{ action: 'end', id: 263 },
			{ action: 'pause' }
		]);
		expect(events).toEqual([]);
	});

	it('says what has sounded, and when the microphone stops hearing it', async () => {
		await talks();
		const says = (data: unknown) => device.thread.onmessage({ data });
		says({ type: 'played', id: 4, done: false });
		says({ type: 'silent', quietMs: 50 });
		device.contexts[0].outputLatency = 0.03;
		says({ type: 'silent', quietMs: 250 });
		expect(orders()).toEqual([
			{ type: 'played', id: 4, done: false },
			// This browser doesn't say how long its speakers take.
			{ type: 'silent', latencyMs: 150 },
			{ type: 'silent', latencyMs: -220 }
		]);
	});

	it('passes the engine’s events on, and ends when the controller hears of its end', async () => {
		await talks();
		socket().tell({ type: 'alive' });
		socket().tell({ type: 'Error', session: 3, message: 'No sound.', id: 5 });
		socket().tell({ type: 'Stopped', session: 3, reason: 'Speech' });
		expect(events.map((e) => e.type)).toEqual(['Error', 'Stopped']);
		// Which is what the controller does then.
		io.stop();
		await seconds(60);
		expect(FakeSocket.all).toHaveLength(1);
		expect(events).toHaveLength(2);
	});

	it('ends when another page of the same user starts one, and doesn’t take it back', async () => {
		await talks();
		const message = 'You started a conversation on another page.';
		socket().tell({ type: 'Error', session: 0, message, id: null });
		await drops(4001);
		expect(events).toEqual([{ type: 'Ended', why: message }]);
		expectAllOff();
		await seconds(60);
		expect(FakeSocket.all).toHaveLength(1);
	});

	it('ends when the microphone is gone', async () => {
		await talks();
		device.tracks[0].dispatchEvent(new Event('ended'));
		expect(events).toEqual([
			{ type: 'Ended', why: 'The microphone or speakers were disconnected.' }
		]);
		expectAllOff();
	});

	it('goes on when the browser stopped its sound for a while', async () => {
		await talks();
		const [context] = device.contexts as unknown as { state: string; onstatechange(): void }[];
		context.state = 'interrupted';
		context.onstatechange();
		expect(context.state).toBe('running');
	});
});

describe('a lost connection', () => {
	it('is taken up again after a second, with another engine', async () => {
		await talks();
		await drops();
		expect(events).toEqual([{ type: 'Lost', late: false }]);
		expect(device.told.at(-1)).toEqual({ action: 'reset' });
		io.say(1, 'Nobody hears this.');
		await seconds(0.9);
		expect(FakeSocket.all).toHaveLength(1);
		await seconds(0.1);
		expect(FakeSocket.all).toHaveLength(2);
		socket().starts();
		expect(events.at(-1)).toEqual({ type: 'Started', session: 3 });
		expect(socket().orders).toEqual([{ type: 'start', takeTurns: false }]);
		// The microphone stayed on.
		expect(device.tracks).toHaveLength(1);
	});

	it('goes on taking turns', async () => {
		await talks();
		socket().tell({ type: 'TakingTurns', session: 3 });
		await drops();
		await seconds(1);
		socket().onopen();
		expect(socket().orders).toEqual([{ type: 'start', takeTurns: true }]);
	});

	it('is given up after three tries, which count again from a start', async () => {
		await talks();
		await drops();
		await seconds(1);
		await drops();
		await seconds(2);
		socket().starts();
		await drops();
		events = [];
		for (const after of [1, 2, 5]) {
			await seconds(after);
			await drops();
		}
		expect(FakeSocket.all).toHaveLength(6);
		expect(events).toEqual([{ type: 'Ended', why: LOST }]);
		expectAllOff();
	});

	it('counts a Haruspex that doesn’t answer as a try', async () => {
		await talks();
		ready = () => Promise.reject(new TypeError('Failed to fetch'));
		await drops();
		await seconds(3);
		// A proxy answers in its place.
		ready = async () => new Response('<h1>Bad gateway</h1>', { status: 502 });
		await seconds(5);
		expect(events.at(-1)).toEqual({ type: 'Ended', why: LOST });
		expect(FakeSocket.all).toHaveLength(1);
	});

	it('is given up at once when Haruspex says that it can’t hold one any more', async () => {
		await talks();
		answers({ ready: false, reason: 'Sign in to talk with Haruspex.' }, 401);
		await drops();
		await seconds(1);
		expect(events.at(-1)).toEqual({ type: 'Ended', why: 'Sign in to talk with Haruspex.' });
	});

	it('is noticed when nothing has come for 45 seconds', async () => {
		await talks();
		await seconds(40);
		socket().tell({ type: 'alive' });
		await seconds(44);
		expect(events).toEqual([]);
		await seconds(1);
		expect(events).toEqual([{ type: 'Lost', late: true }]);
		await seconds(1);
		expect(FakeSocket.all).toHaveLength(2);
		// What the old one still brings is nobody's.
		FakeSocket.all[0].tell({ type: 'SpeechIdle', session: 3 });
		expect(events).toHaveLength(1);
	});

	it('is noticed too while the engine is still starting', async () => {
		await begin();
		socket().onopen();
		await seconds(46);
		expect(events).toEqual([]);
		expect(FakeSocket.all).toHaveLength(2);
		socket().starts();
		await settle();
		expect(outcome).toBe('started');
	});
});

describe('the page', () => {
	it('keeps the screen on, also after it was away', async () => {
		await talks();
		expect(device.screens).toHaveLength(1);
		hide(true);
		hide(false);
		await settle();
		expect(device.screens).toHaveLength(2);
		device.screens[0].on = false;
		expect(events).toEqual([]);
	});

	it('goes on behind another tab of a computer, but not on a phone', async () => {
		await talks();
		hide(true);
		expect(events).toEqual([]);
		hide(false);
		touch = true;
		hide(true);
		expect(events).toEqual([{ type: 'Ended', why: IN_BACKGROUND }]);
		await settle();
		device.screens[0].on = false;
		expectAllOff();
	});
});
