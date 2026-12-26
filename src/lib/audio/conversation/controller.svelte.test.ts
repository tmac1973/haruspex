import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { ConversationIo } from '#lib/audio/conversation/io.ts';
import type { ConversationTarget } from '#lib/audio/conversation/target.ts';
import type { ConversationEvent } from '#lib/ipc/gen/ConversationEvent.ts';
import type { CoreEvent } from '#lib/ipc/gen/CoreEvent.ts';
import { __emitCoreEventForTest } from '#lib/stores/coreEventBridge.svelte.ts';

const h = vi.hoisted(() => ({
	settings: {
		conversationReadAll: false,
		ttsReadTablesByColumn: true,
		voiceConversationPreview: false
	},
	toasts: [] as { message: string; onAction?: () => void }[],
	copied: [] as string[],
	io: null as unknown,
	tauri: true
}));

vi.mock('#lib/stores/settings.ts', () => ({
	getSettings: () => h.settings,
	getLiveSettings: () => h.settings
}));
vi.mock('#lib/stores/toasts.svelte.ts', () => ({
	showToast: (message: string, options: { onAction?: () => void } = {}) =>
		h.toasts.push({ message, onAction: options.onAction })
}));
vi.mock('#lib/utils/copyText.ts', () => ({
	copyText: async (text: string) => void h.copied.push(text)
}));
vi.mock('#lib/audio/conversation/io.ts', () => ({
	conversationIo: () => (h.tauri ? h.io : null),
	conversationAvailable: () => h.tauri
}));

import {
	Conversation,
	conversationOffered,
	getConversation,
	startConversation,
	stopConversation
} from '#lib/audio/conversation/controller.svelte.ts';
import {
	claimForConversation,
	getVoiceCaptureStatus,
	releaseConversation,
	startVoiceCapture,
	toggleListeningFor
} from '#lib/audio/voiceCapture.svelte.ts';

const loseEvents = () =>
	__emitCoreEventForTest({ type: 'resyncRequired', last_seq: 9 } as unknown as CoreEvent);
const settle = () => new Promise((r) => setTimeout(r));

/** The engine, as far as the controller sees it. */
class FakeIo implements ConversationIo {
	/** Everything that was asked of it, in order. */
	orders: string[] = [];
	said: { id: number; text: string }[] = [];
	emit!: (event: ConversationEvent) => void;
	downloading!: (on: boolean) => void;
	begin!: () => void;
	refuse!: (why: unknown) => void;

	start(onEvent: (e: ConversationEvent) => void, onDownloading: (on: boolean) => void) {
		this.emit = onEvent;
		this.downloading = onDownloading;
		return new Promise<void>((resolve, reject) => {
			this.begin = resolve;
			this.refuse = reject;
		});
	}
	say(id: number, text: string) {
		this.said.push({ id, text });
		this.orders.push(`say ${text}`);
	}
	hush = () => void this.orders.push('hush');
	resume = () => void this.orders.push('resume');
	hold = (on: boolean) => void this.orders.push(`hold ${on}`);
	stop = () => void this.orders.push('stop');

	/** The voice has said everything it was given. */
	finishSpeaking() {
		for (const { id } of this.said) {
			this.emit({ type: 'Speaking', session: 1, id });
			this.emit({ type: 'Spoken', session: 1, id });
		}
		this.emit({ type: 'SpeechIdle', session: 1 });
	}
}

/** A chat whose turns the test runs by hand. */
class FakeChat implements ConversationTarget {
	readonly surface = 'chat';
	readonly key = 'c';
	running = $state(false);
	gone = $state(false);
	/** The last message was said aloud. */
	said = false;
	/** One that was opened the turn. */
	opened = false;
	reason: string | null = null;
	sent: string[] = [];
	/** Those of them said over the reply. */
	interrupting: string[] = [];
	accepts = true;
	private turn = 0;
	private round = 0;
	private turnOver: () => void = () => {};
	sessionId = () => 'c';
	label = () => 'Tides';
	busy = () => this.running;
	spoken = () => this.said;
	aloud = () => this.opened;
	blocked = () => this.reason;
	cancel = vi.fn();
	show = vi.fn();
	closed = () => this.gone;

	send = async (text: string, interrupts = false): Promise<boolean> => {
		if (!this.accepts) return false;
		this.sent.push(text);
		if (interrupts) this.interrupting.push(text);
		this.said = true;
		// Steering a turn that runs resolves at once; a new turn, when it has ended.
		if (this.running) return true;
		this.running = this.opened = true;
		await new Promise<void>((r) => (this.turnOver = r));
		return true;
	};

	/** The user types: a new turn, or steering. */
	type() {
		this.said = false;
		if (!this.running) this.opened = false;
		this.running = true;
	}

	/** The session starts a turn itself, when a background command has finished. */
	startsItself(...texts: string[]) {
		this.running = true;
		this.opened = false;
		this.starts(...texts);
	}

	emit(event: object) {
		const ids = { session_id: 'c', turn_id: `t${this.turn}` };
		__emitCoreEventForTest({ ...ids, ...event } as unknown as CoreEvent);
	}
	/** Core starts the turn: its first model call. */
	starts(...texts: string[]) {
		this.turn++;
		this.round = 0;
		this.calls(...texts);
	}
	/** A model call that writes `texts`. */
	calls(...texts: string[]) {
		this.emit({ type: 'toolRoundStart', round: ++this.round });
		this.writes(...texts);
	}
	writes(...texts: string[]) {
		for (const delta of texts) this.emit({ type: 'tokenDelta', delta, provisional: false });
	}
	takesSteering(count = 1) {
		this.emit({ type: 'steeringTaken', count });
	}
	private over() {
		this.running = false;
		this.turnOver();
	}
	/** The event comes first; the window has the turn's end a little later. */
	async ends() {
		this.emit({ type: 'turnComplete', stop_reason: null });
		await settle();
		this.over();
		await settle();
	}
	async fails(cancelled: boolean) {
		this.emit({ type: 'turnError', message: 'no', cancelled });
		await settle();
		this.over();
		await settle();
	}
}

let io: FakeIo;
let chat: FakeChat;
let conversation: Conversation;
let seq: number;

const said = () => io.said.map((s) => s.text);
const toasts = () => h.toasts.map((t) => t.message);

async function begin() {
	io = new FakeIo();
	chat = new FakeChat();
	conversation = new Conversation(chat, io);
	void conversation.start();
	io.begin();
	await settle();
}

/** The user says `text`, and it is written down. */
async function say(text: string, interrupted = false) {
	io.emit({ type: 'UserSpeaking', session: 1, seq: ++seq, speaking: true });
	io.emit({ type: 'UserSpeaking', session: 1, seq, speaking: false });
	io.emit({
		type: 'Utterance',
		session: 1,
		seq,
		text,
		interrupted,
		quiet_ms: interrupted ? 0 : 900,
		clean: true
	});
	await settle();
}

async function mumble(message = 'no words') {
	io.emit({ type: 'UserSpeaking', session: 1, seq: ++seq, speaking: true });
	io.emit({ type: 'UserSpeaking', session: 1, seq, speaking: false });
	io.emit({ type: 'Error', session: 1, message, id: null });
	io.emit({ type: 'Dismissed', session: 1, seq, own: false, failed: true });
	await settle();
}

beforeEach(async () => {
	seq = 0;
	h.toasts = [];
	h.copied = [];
	h.tauri = true;
	h.settings.conversationReadAll = false;
	h.settings.voiceConversationPreview = false;
	await begin();
	return () => conversation.stop();
});

describe('a question and its answer', () => {
	it('sends what was said and speaks the answer, sentence by sentence', async () => {
		expect(conversation.activity).toBe('listening');
		io.emit({ type: 'UserSpeaking', session: 1, seq: 1, speaking: true });
		expect(conversation.activity).toBe('hearing');
		io.emit({ type: 'UserSpeaking', session: 1, seq: 1, speaking: false });
		expect(conversation.transcribing).toBe(true);
		await say('why are there tides');
		expect(conversation.transcribing).toBe(false);
		expect(chat.sent).toEqual(['why are there tides']);
		expect(conversation.activity).toBe('working');

		chat.starts('The moon pulls', ' on the sea. It turns');
		expect(said()).toEqual(['The moon pulls on the sea.']);
		expect(conversation.activity).toBe('speaking');
		chat.writes(' once a day.');
		await chat.ends();
		expect(said()).toEqual(['The moon pulls on the sea.', 'It turns once a day.']);

		io.finishSpeaking();
		expect(conversation.activity).toBe('listening');
		expect(io.orders).not.toContain('hush');
	});

	it('speaks the words before a tool without waiting for it', async () => {
		await say('what is the weather');
		chat.starts("I'll look that up");
		expect(said()).toEqual([]);
		chat.emit({ type: 'toolStep', status: 'running', tool: 'web', tool_name: 'web', step_id: '1' });
		expect(said()).toEqual(["I'll look that up."]);
	});

	it('leaves a table for the screen, and reads it out when whole replies are read', async () => {
		const reply = 'Here are both laptops.\n\n| Name | Price |\n| - | - |\n| Air | 900 |\n\n';
		await say('compare them');
		chat.starts(reply, '- light\n- quiet\n\nDone.');
		await chat.ends();
		expect(said()).toEqual(['Here are both laptops.']);

		h.settings.conversationReadAll = true;
		io.said = [];
		await say('again');
		chat.starts(reply, '- light and thin\n- quiet at night\n\nThat is all of it.');
		await chat.ends();
		const all = said().join(' ');
		expect(all).toContain('Air');
		expect(all).toContain('900');
		expect(all).toContain('quiet at night');
		expect(all).toContain('That is all of it.');
	});
});

describe('talking over an answer', () => {
	it('stops the old answer for good and speaks the new one, in the same turn', async () => {
		await say('tell me about whales');
		chat.starts('Whales are mammals. They are big. ');
		io.orders = [];
		await say('only the blue one', true);
		expect(io.orders).toEqual(['hush']);
		expect(chat.sent).toEqual(['tell me about whales', 'only the blue one']);

		// The old answer still streams, and none of it is spoken.
		chat.writes('They sing to each other. They eat krill. ');
		chat.emit({ type: 'toolStep', status: 'running', tool: 'web', tool_name: 'web', step_id: '1' });
		chat.calls();
		chat.takesSteering();
		chat.writes('The blue whale is the biggest. ');
		await chat.ends();
		expect(said()).toEqual([
			'Whales are mammals.',
			'They are big.',
			'The blue whale is the biggest.'
		]);
	});

	it('hears the model take the words before `send` returns', async () => {
		await say('tell me about whales');
		chat.starts('Whales are mammals. ');
		const send = chat.send;
		let accepted = () => {};
		chat.send = async (text) => {
			const sent = await send(text);
			await new Promise<void>((r) => (accepted = r));
			return sent;
		};
		await say('only the blue one', true);
		chat.calls();
		chat.takesSteering();
		chat.writes('The blue whale is the biggest. ');
		accepted();
		await settle();
		chat.writes('It weighs as much as 30 elephants. ');
		expect(said().slice(1)).toEqual([
			'The blue whale is the biggest.',
			'It weighs as much as 30 elephants.'
		]);
	});

	it('ends an answer that is being written, unlike words said while nothing is', async () => {
		await say('tell me about whales');
		chat.starts('Whales are mammals. ');
		await say('and sharks', true);
		io.finishSpeaking();
		await say('and rays');
		expect(chat.sent).toHaveLength(3);
		expect(chat.interrupting).toEqual(['and sharks']);
	});

	it('speaks the next turn when the words came too late for this one', async () => {
		await say('tell me about whales');
		chat.starts('Whales are mammals. ');
		await say('and sharks', true);
		chat.writes('They sing to each other. ');
		chat.emit({ type: 'turnComplete', stop_reason: null });
		// Chat sends them as the next message.
		chat.starts('Sharks are fish. ');
		await chat.ends();
		expect(said()).toEqual(['Whales are mammals.', 'Sharks are fish.']);
	});

	it('speaks what follows an answer to a checkpoint, which core never reports as taken', async () => {
		await say('research whales');
		chat.starts('I have read ten pages so far. ');
		await say('keep going', true);
		chat.calls('There is much more to say. ');
		expect(said()).toEqual(['I have read ten pages so far.', 'There is much more to say.']);
	});

	it('hushes what is still being said of a turn that has ended', async () => {
		await say('tell me about whales');
		chat.starts('Whales are mammals. They are big. ');
		await chat.ends();
		await say('and sharks', true);
		expect(io.orders.at(-1)).toBe('hush');
		chat.starts('Sharks are fish. ');
		expect(said().at(-1)).toBe('Sharks are fish.');
	});

	it('goes on speaking the answer when the words could not be sent', async () => {
		await say('tell me about whales');
		chat.starts('Whales are mammals. ');
		chat.accepts = false;
		await say('and sharks', true);
		chat.writes('They sing to each other. ');
		expect(said()).toEqual([
			'Whales are mammals.',
			"I couldn't send that.",
			'They sing to each other.'
		]);
		expect(toasts()).toEqual(['Not sent: and sharks']);
		h.toasts[0].onAction?.();
		expect(h.copied).toEqual(['and sharks']);
	});
});

describe('a second message while it works', () => {
	it('steers, and an answer in plain text is spoken', async () => {
		await say('find a hotel');
		chat.starts();
		await say('with a pool');
		expect(chat.sent).toEqual(['find a hotel', 'with a pool']);
		chat.calls();
		chat.takesSteering();
		chat.writes('The Grand has a pool. ');
		await chat.ends();
		expect(said()).toEqual(['The Grand has a pool.']);
		expect(io.orders).not.toContain('hush');
	});

	it('joins a typed turn, whose reply is spoken from then on in short', async () => {
		chat.type();
		chat.starts('Typed questions get silent answers. ');
		await say('shorter please');
		chat.writes('This is still the old answer. ');
		chat.calls();
		chat.takesSteering();
		// Written without the wording for speech, so it is cut after three sentences.
		chat.writes('One is here. Two is here. Three is here. Four is here. ');
		await chat.ends();
		expect(said()).toEqual([
			'One is here.',
			'Two is here.',
			'Three is here.',
			'The rest is on screen.'
		]);
	});
});

describe('a turn that the session starts itself', () => {
	const NEWS = 'The tests passed. All of them. It took a minute. Two were skipped. ';

	it('is spoken in short after words said aloud', async () => {
		await say('run the tests');
		chat.starts('I started them. ');
		await chat.ends();
		chat.startsItself(NEWS);
		await chat.ends();
		expect(said()).toEqual([
			'I started them.',
			'The tests passed.',
			'All of them.',
			'It took a minute.',
			'The rest is on screen.'
		]);
		// The next message said aloud gets its reply as before.
		await say('which were skipped');
		chat.starts('One is here. Two is here. Three is here. Four is here. ');
		expect(said().slice(5)).toHaveLength(4);
	});

	it('is read out whole when whole replies are', async () => {
		h.settings.conversationReadAll = true;
		await say('run the tests');
		chat.starts('I started them. ');
		await chat.ends();
		chat.startsItself(NEWS);
		await chat.ends();
		h.settings.conversationReadAll = false;
		expect(said()).toContain('Two were skipped.');
	});

	it('is spoken in short from the next model call when speech steers it', async () => {
		await say('run the tests');
		chat.starts('I started them. ');
		await chat.ends();
		chat.startsItself('The tests');
		await say('only the failures', true);
		chat.writes(' passed. ');
		chat.calls();
		chat.takesSteering();
		chat.writes('One is here. Two is here. Three is here. Four is here. ');
		await chat.ends();
		expect(said().slice(1)).toEqual([
			'One is here.',
			'Two is here.',
			'Three is here.',
			'The rest is on screen.'
		]);
	});

	it('is silent after a typed message', async () => {
		await say('run the tests');
		chat.starts('I started them. ');
		await chat.ends();
		chat.type();
		chat.starts('Typed. ');
		await chat.ends();
		chat.startsItself(NEWS);
		await chat.ends();
		expect(said()).toEqual(['I started them.']);
	});
});

describe('a typed message in the same chat', () => {
	it('gets a silent answer', async () => {
		chat.type();
		chat.starts('Nobody hears this. ');
		await chat.ends();
		expect(said()).toEqual([]);
		await say('and now aloud');
		chat.starts('Everyone hears this. ');
		expect(said()).toEqual(['Everyone hears this.']);
	});

	it('silences the rest of a spoken answer that it steers', async () => {
		await say('tell me about whales');
		chat.starts('Whales are mammals. ');
		chat.type();
		chat.calls();
		chat.takesSteering();
		chat.writes('Here is the typed answer. ');
		await chat.ends();
		expect(said()).toEqual(['Whales are mammals.']);
	});

	it('does not speak an answer to what an earlier conversation said', async () => {
		chat.said = true;
		chat.running = true;
		chat.starts('This was asked before. ');
		await chat.ends();
		expect(said()).toEqual([]);
	});
});

describe('a turn that is stopped', () => {
	it('is silent at once when it is stopped on screen, with nothing said for its end', async () => {
		await say('tell me about whales');
		chat.starts('Whales are mammals. They are', ' big');
		await chat.fails(true);
		expect(io.orders.at(-1)).toBe('hush');
		expect(said()).toEqual(['Whales are mammals.']);
	});

	it('ends late, before the next one has called the model: the wait goes on', async () => {
		await say('tell me about whales');
		chat.starts('Whales are mammals. ');
		chat.running = false;
		await say('and sharks', true);
		io.orders = [];
		chat.emit({ type: 'turnError', message: 'stopped', cancelled: true });
		expect(io.orders).toEqual([]);
		chat.starts('Sharks are fish. ');
		expect(said().at(-1)).toBe('Sharks are fish.');
	});

	it('ends late, after the next one has ended: its last words are not cut off', async () => {
		await say('and sharks');
		chat.starts('Sharks are fish. ');
		await chat.ends();
		io.orders = [];
		chat.emit({ type: 'turnError', turn_id: 'old', message: 'stopped', cancelled: true });
		expect(io.orders).toEqual([]);
	});

	it('lets what was said be heard when it failed by itself', async () => {
		await say('tell me about whales');
		chat.starts('Whales are mammals. They are');
		await chat.fails(false);
		expect(io.orders).not.toContain('hush');
		expect(said()).toEqual(['Whales are mammals.']);
	});
});

describe('events that were lost', () => {
	it('drops the rest and says once where the answer is, when it has ended', async () => {
		await say('tell me about whales');
		chat.starts('Whales are mammals. ');
		loseEvents();
		expect(io.orders.at(-1)).toBe('hush');
		chat.writes('They sing to each other. ');
		loseEvents();
		expect(said()).toEqual(['Whales are mammals.']);
		await chat.ends();
		expect(said()).toEqual(['Whales are mammals.', 'The answer is on screen.']);
	});

	it('says it at once when the turn has ended meanwhile', async () => {
		await say('tell me about whales');
		chat.starts('Whales are mammals. ');
		chat.running = false;
		chat.said = false;
		loseEvents();
		await settle();
		expect(said()).toEqual(['Whales are mammals.', 'The answer is on screen.']);
	});

	it('says nothing when no reply was awaited, or it was to a typed message', async () => {
		loseEvents();
		await settle();
		await say('tell me about whales');
		chat.starts('Whales are mammals. ');
		await chat.ends();
		loseEvents();
		chat.type();
		chat.starts('Nobody hears this. ');
		loseEvents();
		await chat.ends();
		expect(said()).toEqual(['Whales are mammals.']);
		expect(io.orders).not.toContain('hush');
	});

	it('speaks the reply to what is said next, and no longer says where the old one is', async () => {
		await say('tell me about whales');
		chat.starts('Whales are mammals. ');
		loseEvents();
		await say('and sharks');
		chat.calls();
		chat.takesSteering();
		chat.writes('Sharks are fish. ');
		await chat.ends();
		expect(said()).toEqual(['Whales are mammals.', 'Sharks are fish.']);
	});

	it('says nothing of an answer when the turn was stopped', async () => {
		await say('tell me about whales');
		chat.starts('Whales are mammals. ');
		loseEvents();
		await chat.fails(true);
		expect(said()).toEqual(['Whales are mammals.']);
	});
});

describe('words that could not be written down', () => {
	it('asks for them again, and turns off after three with the reason on screen', async () => {
		await mumble();
		expect(said()).toEqual(["I didn't get that. Please say it again."]);
		io.finishSpeaking();
		await mumble();
		io.finishSpeaking();
		await mumble('the speech model stopped');
		expect(said().at(-1)).toBe("I can't hear you now. The reason is on screen.");
		expect(conversation.activity).toBe('speaking');
		h.toasts = [];
		io.finishSpeaking();
		expect(conversation.activity).toBe('off');
		expect(io.orders.at(-1)).toBe('stop');
		expect(toasts()).toEqual(['the speech model stopped']);
	});

	it.each([
		[
			'fails',
			() => io.emit({ type: 'Error', session: 1, message: 'no voice', id: io.said.at(-1)!.id })
		],
		['is hushed', () => conversation.silence()]
	])('turns off when that last sentence %s', async (_, end) => {
		for (let i = 0; i < 3; i++) await mumble();
		expect(conversation.activity).toBe('speaking');
		end();
		expect(conversation.activity).toBe('off');
	});

	it('turns off at once when nothing can be said', async () => {
		await mumble();
		io.finishSpeaking();
		await mumble();
		io.emit({ type: 'Held', session: 1, held: true });
		await mumble();
		expect(conversation.activity).toBe('off');
		expect(said()).toHaveLength(2);
	});

	it('counts again after words that were heard', async () => {
		await mumble();
		await mumble();
		await say('hello');
		await mumble();
		await mumble();
		expect(conversation.activity).not.toBe('off');
		expect(said()).not.toContain("I can't hear you now. The reason is on screen.");
	});

	it('says nothing over speech, which carries on', async () => {
		await say('tell me about whales');
		chat.starts('Whales are mammals. ');
		io.orders = [];
		await mumble();
		chat.writes('They sing to each other. ');
		expect(io.orders).toEqual(['say They sing to each other.']);
	});

	it('says nothing when speech began while they were said', async () => {
		await say('tell me about whales');
		io.emit({ type: 'UserSpeaking', session: 1, seq: ++seq, speaking: true });
		chat.starts('Whales are mammals. ');
		io.finishSpeaking();
		io.emit({ type: 'UserSpeaking', session: 1, seq, speaking: false });
		io.emit({ type: 'Dismissed', session: 1, seq, own: false, failed: true });
		expect(said()).toEqual(['Whales are mammals.']);
	});

	it('says nothing of a noise or its own voice', async () => {
		io.emit({ type: 'UserSpeaking', session: 1, seq: 1, speaking: true });
		io.emit({ type: 'UserSpeaking', session: 1, seq: 1, speaking: false });
		io.emit({ type: 'Dismissed', session: 1, seq: 1, own: true, failed: false });
		expect(said()).toEqual([]);
		expect(conversation.activity).toBe('listening');
	});
});

describe('what the engine tells', () => {
	it('shows errors and notices, and keeps listening', () => {
		io.emit({ type: 'Error', session: 1, message: 'a hiccup', id: null });
		io.emit({ type: 'Notice', session: 1, message: 'Whisper hears now.' });
		expect(toasts()).toEqual(['a hiccup', 'Whisper hears now.']);
		expect(conversation.activity).toBe('listening');
	});

	it('is held apart from what it does', async () => {
		await say('tell me about whales');
		io.emit({ type: 'Held', session: 1, held: true });
		expect(conversation.held).toBe(true);
		expect(conversation.activity).toBe('working');
		chat.starts('Whales are mammals. ');
		expect(conversation.held).toBe(true);
		io.emit({ type: 'Held', session: 1, held: false });
		expect(conversation.held).toBe(false);
	});

	it('says once that it takes turns, and a click silences the rest of the reply', async () => {
		io.emit({ type: 'TakingTurns', session: 1 });
		io.emit({ type: 'TakingTurns', session: 1 });
		expect(toasts()).toEqual(['Your speakers echo, so Haruspex listens after it speaks.']);
		expect(conversation.takingTurns).toBe(true);

		await say('tell me about whales');
		chat.starts('Whales are mammals. ');
		conversation.silence();
		expect(io.orders.at(-1)).toBe('hush');
		expect(conversation.activity).toBe('working');
		chat.writes('They sing to each other. ');
		chat.calls('They eat krill. ');
		await chat.ends();
		expect(said()).toEqual(['Whales are mammals.']);
		await say('and sharks');
		chat.starts('Sharks are fish. ');
		expect(said().at(-1)).toBe('Sharks are fish.');
	});

	it('turns off when a device is lost', () => {
		io.emit({ type: 'Stopped', session: 1, reason: 'Device' });
		expect(conversation.activity).toBe('off');
		expect(toasts()).toEqual(['The microphone or speakers were disconnected.']);
	});
});

describe('turning it off', () => {
	const states: Record<string, () => Promise<void>> = {
		listening: async () => {},
		hearing: async () => io.emit({ type: 'UserSpeaking', session: 1, seq: 1, speaking: true }),
		working: () => say('tell me about whales'),
		speaking: async () => {
			await say('tell me about whales');
			chat.starts('Whales are mammals. ');
		}
	};

	it.each(Object.keys(states))('cleans up while %s, and the turn goes on', async (state) => {
		await states[state]();
		expect(conversation.activity).toBe(state);
		conversation.stop();
		conversation.stop();
		expect(io.orders.filter((o) => o === 'stop')).toHaveLength(1);
		const before = io.orders.length;
		chat.starts('Nobody hears this. ');
		io.emit({ type: 'Dismissed', session: 1, seq: 1, own: false, failed: true });
		loseEvents();
		await chat.ends();
		expect(io.orders).toHaveLength(before);
		expect(conversation.activity).toBe('off');
		expect(chat.cancel).not.toHaveBeenCalled();
		expect(h.toasts).toEqual([]);
	});

	it('follows the chat when it is deleted', async () => {
		chat.gone = true;
		await settle();
		expect(conversation.activity).toBe('off');
		expect(io.orders).toEqual(['stop']);
	});

	it('during the start shows no toast, whatever the start does then', async () => {
		const off = new Conversation(chat, (io = new FakeIo()));
		const started = off.start();
		io.downloading(true);
		expect(off.activity).toBe('starting');
		expect(off.downloading).toBe(true);
		off.stop();
		io.refuse('The conversation was turned off before it started.');
		await started;
		expect(off.activity).toBe('off');
		expect(off.downloading).toBe(false);
		expect(h.toasts).toEqual([]);
	});

	it('stays off when the start succeeds just after', async () => {
		const off = new Conversation(chat, (io = new FakeIo()));
		const started = off.start();
		off.stop();
		io.begin();
		await started;
		expect(off.activity).toBe('off');
	});
});

describe('the page’s conversation', () => {
	beforeEach(() => {
		conversation.stop();
		h.toasts = [];
		h.io = io = new FakeIo();
		return () => stopConversation();
	});

	it('has the microphone from the start until it is off', async () => {
		const started = startConversation(() => chat);
		expect(getConversation()?.target).toBe(chat);
		expect(getVoiceCaptureStatus()).toBe('conversation');
		io.begin();
		await started;

		// Push-to-talk and Shift+F2 do nothing meanwhile, and nor does a second one.
		await startVoiceCapture();
		await toggleListeningFor('chat');
		const other = vi.fn(() => chat);
		await startConversation(other);
		expect(other).not.toHaveBeenCalled();
		expect(getVoiceCaptureStatus()).toBe('conversation');
		expect(h.toasts).toEqual([]);

		stopConversation();
		expect(getConversation()).toBeNull();
		expect(getVoiceCaptureStatus()).toBe('idle');
	});

	it('gives the reason when it fails to start, and can be tried again', async () => {
		const started = startConversation(() => chat);
		io.refuse('The microphone is in use by a conversation');
		await started;
		expect(toasts()).toEqual(['The microphone is in use by a conversation']);
		expect(getConversation()).toBeNull();
		expect(getVoiceCaptureStatus()).toBe('idle');

		h.io = io = new FakeIo();
		const again = startConversation(() => chat);
		io.begin();
		await again;
		expect(getConversation()?.activity).toBe('listening');
	});

	it('opens no chat when something else has the microphone', async () => {
		claimForConversation(() => {});
		const open = vi.fn(() => chat);
		await startConversation(open);
		expect(open).not.toHaveBeenCalled();
		expect(getConversation()).toBeNull();
		releaseConversation();
	});

	it('says why there is none where nothing can be sent, and lets go of the microphone', async () => {
		chat.reason = 'Folder not found: /w';
		await startConversation(() => chat);
		expect(getConversation()).toBeNull();
		expect(toasts()).toEqual(['Folder not found: /w']);
		expect(getVoiceCaptureStatus()).toBe('idle');
	});

	it('is offered in development, or with the preview setting, where the page can hold one', () => {
		vi.stubEnv('DEV', false);
		expect(conversationOffered()).toBe(false);
		h.settings.voiceConversationPreview = true;
		expect(conversationOffered()).toBe(true);
		h.tauri = false;
		expect(conversationOffered()).toBe(false);
		vi.stubEnv('DEV', true);
		h.settings.voiceConversationPreview = false;
		h.tauri = true;
		expect(conversationOffered()).toBe(true);
		vi.unstubAllEnvs();
	});
});
