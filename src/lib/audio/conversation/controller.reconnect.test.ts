/** A conversation in a browser whose connection to the engine breaks off and comes back. */
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { FakeChat, FakeIo, settle } from '#lib/audio/conversation/conversationFakes.svelte.ts';

const h = vi.hoisted(() => ({
	settings: { conversationReadAll: false, ttsReadTablesByColumn: true },
	toasts: [] as string[],
	inWindow: false,
	playing: false
}));

vi.mock('#lib/stores/settings.ts', () => ({
	getSettings: () => h.settings,
	getLiveSettings: () => h.settings,
	isUnattended: () => false
}));
vi.mock('#lib/stores/toasts.svelte.ts', () => ({
	showToast: (message: string) => h.toasts.push(message)
}));
vi.mock('#lib/ipc/transport.ts', async (importOriginal) => ({
	...(await importOriginal<object>()),
	isTauriRuntime: () => h.inWindow
}));
vi.mock('#lib/audio/voiceCapture.svelte.ts', async (importOriginal) => ({
	...(await importOriginal<object>()),
	isPagePlaying: () => h.playing
}));

import { Conversation } from '#lib/audio/conversation/controller.svelte.ts';
import { askCommandApproval } from '#lib/stores/codeCommandApproval.svelte.ts';

const RECONNECTED =
	'I lost the connection for a moment. If you said something, please say it again.';
const FIRST = 'When I finish, say approve to go ahead.';
const EMAIL = 'The email is waiting in Haruspex on your computer.';

let io: FakeIo;
let chat: FakeChat;
let conversation: Conversation;
let turn: AbortController;
let answers: unknown[];

const wait = (seconds: number) => vi.advanceTimersByTimeAsync(seconds * 1000);
/** What the voice was given and hasn't said. */
const waiting = () => io.queue.map((s) => s.text);

/** The turn asks whether it may run `command`. */
async function asks(command = 'npm test') {
	const { signal } = turn;
	void askCommandApproval({ command, reasons: [], sessionId: 'c', signal }).then(
		(a) => answers.push(a),
		() => {}
	);
	await settle();
}

/** A turn runs, and has said `texts`. */
async function works(...texts: string[]) {
	await io.hears('plan my week');
	chat.starts(...texts);
	await settle();
}

beforeEach(async () => {
	vi.useFakeTimers();
	Object.assign(h, { toasts: [], inWindow: false, playing: false });
	answers = [];
	turn = new AbortController();
	io = new FakeIo();
	chat = new FakeChat();
	conversation = new Conversation(chat, io);
	void conversation.start();
	io.begin();
	await settle();
	await io.returns();
	return async () => {
		conversation.stop();
		turn.abort();
		await settle();
		expect(vi.getTimerCount()).toBe(0);
		vi.useRealTimers();
	};
});

describe('what the user sees', () => {
	it('is that it connects again, and then what it did', async () => {
		await works('Rain is due. ');
		await io.loses();
		expect(conversation.state).toBe('Reconnecting…');
		expect(conversation.activity).toBe('starting');
		await io.returns();
		expect(conversation.activity).toBe('speaking');
		io.reads();
		expect(conversation.activity).toBe('working');
		await chat.ends();
		expect(conversation.activity).toBe('listening');
		expect(h.toasts).toEqual([]);
	});

	it('is why it ended', () => {
		io.emit({ type: 'Ended', why: 'The connection to Haruspex was lost.' });
		expect(conversation.activity).toBe('off');
		expect(h.toasts).toEqual(['The connection to Haruspex was lost.']);
	});

	it('is why it ended only once the page can be seen', () => {
		const hidden = vi.spyOn(document, 'hidden', 'get').mockReturnValue(true);
		io.emit({ type: 'Ended', why: 'It needs this page open.' });
		expect(h.toasts).toEqual([]);
		hidden.mockRestore();
		document.dispatchEvent(new Event('visibilitychange'));
		document.dispatchEvent(new Event('visibilitychange'));
		expect(h.toasts).toEqual(['It needs this page open.']);
	});

	it('is one notice that the speakers echo, however often it connects', async () => {
		io.emit({ type: 'TakingTurns', session: 1 });
		await io.loses();
		await io.returns();
		io.emit({ type: 'TakingTurns', session: 1 });
		expect(h.toasts).toHaveLength(1);
	});
});

describe('what was to be said', () => {
	it('is said after it, with what the answer has added meanwhile', async () => {
		await works('One is here. Two is here. ');
		io.reads(1);
		// The second is cut off half way.
		io.starts();
		await io.loses();
		chat.writes('Three is here. ');
		await settle();
		await io.returns();
		expect(io.reads()).toEqual(['Two is here.', 'Three is here.']);
		chat.writes('Four is here.');
		await chat.ends();
		expect(io.reads()).toEqual(['Four is here.']);
		await io.loses();
		await io.returns();
		expect(waiting()).toEqual([]);
	});

	it('is no remark or update, which are for that moment', async () => {
		await works();
		await wait(3);
		expect(waiting()).toEqual(['Let me think.']);
		await io.loses();
		// Nor is one kept that would have come meanwhile.
		await wait(30);
		await io.returns();
		expect(waiting()).toEqual([]);
		await wait(45);
		expect(waiting()).toEqual(['Still working.']);
	});

	it('is that the answer is on screen, when the page missed part of it', async () => {
		await works('Rain is due. ');
		await io.loses();
		chat.missesEvents();
		await chat.ends();
		await io.returns();
		expect(io.reads()).toEqual(['The answer is on screen.']);
	});

	it('is nothing after a click that silenced it', async () => {
		await works('Rain is due. ');
		conversation.silence();
		await io.loses();
		await io.returns();
		expect(waiting()).toEqual([]);
	});

	it('stays kept while the conversation is paused', async () => {
		await works('One is here. ');
		await io.hears('hold on');
		await io.loses();
		chat.writes('Two is here. ');
		await io.returns();
		expect(waiting()).toEqual([]);
		expect(conversation.paused).toBe(true);
		await io.hears("I'm back");
		expect(io.reads()).toEqual(["I'm here.", 'One is here.', 'Two is here.']);
	});
});

describe('what the user said', () => {
	it('is asked for again when it hadn’t been written down', async () => {
		const ends = io.opens();
		expect(conversation.activity).toBe('hearing');
		await io.loses();
		await io.returns();
		expect(conversation.activity).toBe('speaking');
		expect(io.reads()).toEqual([RECONNECTED]);
		expect(conversation.activity).toBe('listening');
		void ends;
	});

	it('is asked for before the rest of the answer', async () => {
		await works('One is here. ');
		io.opens();
		await io.loses();
		await io.returns();
		expect(io.reads()).toEqual([RECONNECTED, 'One is here.']);
	});

	it('is asked for when the loss was noticed late, and only once', async () => {
		await io.loses(true);
		await io.returns();
		io.starts();
		await io.loses(true);
		await io.returns();
		expect(io.reads()).toEqual([RECONNECTED]);
	});

	it('isn’t asked for when it was quiet, had words, or gave none', async () => {
		await io.loses();
		await io.returns();
		await io.makesSound()();
		await io.loses();
		await io.returns();
		expect(waiting()).toEqual([]);
	});

	it('isn’t asked for while the conversation is paused', async () => {
		await io.hears('hold on');
		io.reads();
		io.opens();
		await io.loses(true);
		await io.returns();
		expect(waiting()).toEqual([]);
		await io.hears("I'm back");
		expect(io.reads()).toEqual(["I'm here."]);
	});
});

describe('sound in the page', () => {
	it('no longer holds it when it ended meanwhile', async () => {
		await io.holds(true);
		expect(conversation.held).toBe(true);
		await io.loses();
		await io.returns();
		expect(conversation.held).toBe(false);
		expect(io.orders).toEqual([]);
	});

	it('holds the new engine too while it plays', async () => {
		h.playing = true;
		await works('One is here. ');
		await io.loses();
		await io.returns();
		expect(io.orders).toEqual(['hold true', 'say One is here.']);
	});
});

describe('what a turn asks', () => {
	it('is read out again from its start, once, and nothing of it after the answer', async () => {
		await works();
		await asks();
		io.reads(2);
		io.starts();
		await io.loses();
		await io.returns();
		const again = io.reads();
		expect(again).toEqual(['It wants to run: npm test.', 'Shall I?']);
		await io.hears('approve');
		expect(answers).toEqual(['allow_once']);
		expect(waiting().filter((text) => again.includes(text))).toEqual([]);
	});

	it('comes after the sentence that explains it', async () => {
		await works('I will run the tests now. ');
		await asks();
		io.starts();
		await io.loses();
		await io.returns();
		expect(io.reads()).toEqual([
			'I will run the tests now.',
			FIRST,
			'It wants to run: npm test.',
			'Shall I?'
		]);
	});

	it('is read when it came while there was no connection', async () => {
		await works();
		await io.loses();
		await asks();
		await io.returns();
		expect(io.reads()).toEqual([FIRST, 'It wants to run: npm test.', 'Shall I?']);
	});

	it('can’t be approved with what was heard of it before', async () => {
		await works();
		await asks();
		io.reads();
		await io.loses();
		await io.returns();
		await io.hears('approve', { interrupted: false, quiet_ms: 900 });
		expect(answers).toEqual([]);
	});

	it('doesn’t lose the sentences that wait for its answer', async () => {
		await works();
		await asks();
		chat.writes('That is the plan. ');
		await io.loses();
		await io.returns();
		io.reads();
		await io.hears('no');
		expect(io.reads()).toContain('That is the plan.');
	});
});

describe('an email to look over', () => {
	const step = (status: string, tool_name = 'email_compose') =>
		chat.emit({ type: 'toolStep', step_id: 's', tool_name, status });

	it('waits on the computer, so a browser’s user is told of it', async () => {
		await works('I have written it. ');
		step('running');
		step('progress');
		step('done');
		expect(io.reads()).toEqual(['I have written it.', EMAIL]);
		step('running', 'web_search');
		expect(waiting()).toEqual([]);
	});

	it('is told of only in a conversation’s own turn', async () => {
		chat.type();
		chat.starts('Typed.');
		step('running');
		expect(waiting()).toEqual([]);
	});

	it('opens in the window, which needs no such word', async () => {
		h.inWindow = true;
		await works();
		step('running');
		expect(waiting()).toEqual([]);
	});
});
