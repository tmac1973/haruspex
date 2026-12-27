/** Phrases that the conversation answers itself, and what it says while a turn works. */
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { FakeChat, FakeIo, settle } from '#lib/audio/conversation/conversationFakes.svelte.ts';
import type { CoreEvent } from '#lib/ipc/gen/CoreEvent.ts';
import { __emitCoreEventForTest } from '#lib/stores/coreEventBridge.svelte.ts';

const h = vi.hoisted(() => ({
	settings: { conversationReadAll: false, ttsReadTablesByColumn: true },
	toasts: [] as string[]
}));

vi.mock('#lib/stores/settings.ts', () => ({
	getSettings: () => h.settings,
	getLiveSettings: () => h.settings
}));
vi.mock('#lib/stores/toasts.svelte.ts', () => ({
	showToast: (message: string) => h.toasts.push(message)
}));

import { Conversation } from '#lib/audio/conversation/controller.svelte.ts';

const FAILED = 'Something went wrong. The details are on screen.';
const WHALES = 'Whales are mammals. They are big. They sing to each other. ';
const TABLE =
	'Here are both laptops.\n\n| Name | Price |\n| - | - |\n| Air | 900 |\n\nThat is all. ';

let io: FakeIo;
let chat: FakeChat;
let conversation: Conversation;
let seq: number;

const said = () => io.said.map((s) => s.text);
/** What was given to say from here on. */
const saysNext = () => {
	const from = io.said.length;
	return () => said().slice(from);
};
const wait = (seconds: number) => vi.advanceTimersByTimeAsync(seconds * 1000);

/** The user says `text`, over speech when `interrupted`. */
async function say(text: string, interrupted = false) {
	io.emit({ type: 'UserSpeaking', session: 1, seq: ++seq, speaking: true });
	io.emit({ type: 'UserSpeaking', session: 1, seq, speaking: false });
	const heard = { text, interrupted, quiet_ms: interrupted ? 0 : 900, clean: true };
	io.emit({ type: 'Utterance', session: 1, seq, ...heard });
	await settle();
}

beforeEach(async () => {
	vi.useFakeTimers();
	seq = 0;
	h.toasts = [];
	h.settings.conversationReadAll = false;
	io = new FakeIo();
	chat = new FakeChat();
	conversation = new Conversation(chat, io);
	void conversation.start();
	io.begin();
	await settle();
	return () => {
		conversation.stop();
		expect(vi.getTimerCount()).toBe(0);
		vi.useRealTimers();
	};
});

describe('"stop"', () => {
	it('ends the turn, says so, and nothing about a failure', async () => {
		await say('tell me about whales');
		chat.starts(WHALES);
		io.orders = [];
		await say('Stop.', true);
		expect(chat.cancel).toHaveBeenCalledTimes(1);
		expect(io.orders).toEqual(['hush', 'say Stopped.']);
		chat.writes('They eat krill. ');
		await chat.fails(true);
		await wait(300);
		expect(io.orders).toEqual(['hush', 'say Stopped.']);
		expect(chat.sent).toEqual(['tell me about whales']);
	});

	it('is a message when more is said with it', async () => {
		await say('Stop the server when the tests finish.');
		expect(chat.sent).toEqual(['Stop the server when the tests finish.']);
		expect(chat.cancel).not.toHaveBeenCalled();
	});

	it('only silences when no turn runs', async () => {
		await say('tell me about whales');
		chat.starts(TABLE);
		await chat.ends();
		io.orders = [];
		await say('Stop.', true);
		expect(io.orders).toEqual(['hush']);
		expect(chat.cancel).not.toHaveBeenCalled();
	});

	it('keeps the rest of the reply, and "start reading again" goes on where it was cut off', async () => {
		await say('tell me about laptops');
		chat.starts(`${WHALES}${TABLE}`);
		await chat.ends();
		io.speaks('Whales are mammals.');
		io.speaks('They are big.', false);
		await say('Stop.', true);
		const next = saysNext();
		await say('Start reading again.');
		const rest = next();
		expect(rest.slice(0, 3)).toEqual([
			'They are big.',
			'They sing to each other.',
			'Here are both laptops.'
		]);
		expect(rest.join(' ')).toContain('Air');
		expect(rest.at(-1)).toBe('That is all.');
		expect(chat.sent).toEqual(['tell me about laptops']);
		// Stopped again, it goes on from there.
		io.speaks('They are big.');
		await say('Stop.', true);
		const again = saysNext();
		await say('Keep reading.');
		expect(again()).toEqual(rest.slice(1));
	});

	it('keeps what a stopped turn had written, until the next reply', async () => {
		await say('tell me about whales');
		chat.starts(WHALES);
		await say('Stop.', true);
		await chat.fails(true);
		const next = saysNext();
		await say('Read the rest.');
		expect(next()).toEqual(['Whales are mammals.', 'They are big.', 'They sing to each other.']);
		await say('Stop.', true);
		await say('and sharks');
		chat.starts('Sharks are fish. ');
		await chat.ends();
		io.speaks('Sharks are fish.');
		// Nothing is left to read, so this is for the model.
		await say('Read the rest.');
		expect(chat.sent).toEqual(['tell me about whales', 'and sharks', 'Read the rest.']);
	});

	it('before the first sign of a turn leaves nothing to read, also of the reply before', async () => {
		await say('tell me about laptops');
		chat.starts(TABLE);
		await chat.ends();
		await say('and sharks');
		await say('Stop.');
		await chat.fails(true);
		await say('Read the rest.');
		expect(chat.sent).toEqual(['tell me about laptops', 'and sharks', 'Read the rest.']);
	});

	it('"keep reading" over a reply with nothing kept back lets it go on', async () => {
		await say('tell me about whales');
		chat.starts(WHALES);
		await chat.ends();
		io.speaks('Whales are mammals.', false);
		io.orders = [];
		await say('Keep reading.', true);
		expect(io.orders).toEqual(['resume']);
		expect(chat.sent).toEqual(['tell me about whales']);
	});

	it('ends a turn before its first sign, which is then not spoken', async () => {
		await say('tell me about whales');
		await say('Stop.');
		chat.starts(WHALES);
		await chat.fails(true);
		expect(said()).toEqual(['Stopped.']);
		await say('and sharks');
		chat.starts('Sharks are fish. ');
		expect(said()).toEqual(['Stopped.', 'Sharks are fish.']);
	});

	it('keeps what is said next until the turn has ended, which would hand it back', async () => {
		await say('tell me about whales');
		chat.starts(WHALES);
		await say('Stop.', true);
		await say('What about sharks?');
		await say('And rays?');
		expect(chat.sent).toEqual(['tell me about whales']);
		await chat.fails(true);
		expect(chat.sent.slice(1)).toEqual(['What about sharks?\n\nAnd rays?']);
		chat.starts('Sharks are fish. ');
		expect(said().at(-1)).toBe('Sharks are fish.');
	});

	it('on screen silences it and says nothing', async () => {
		await say('tell me about whales');
		chat.starts(WHALES);
		io.orders = [];
		await chat.fails(true);
		await wait(300);
		expect(io.orders).toEqual(['hush']);
	});
});

describe('"hold on"', () => {
	it('waits, and says the rest of the reply after "I\'m back"', async () => {
		await say('tell me about whales');
		chat.starts(WHALES);
		await chat.ends();
		io.speaks('Whales are mammals.');
		const next = saysNext();
		await say('Hold on.');
		expect(next()).toEqual(["Okay, I'll wait."]);
		expect(conversation.paused).toBe(true);
		expect(conversation.state).toBe("Paused. Say “I'm back”.");
		await say("I'm back!");
		expect(conversation.paused).toBe(false);
		expect(next().slice(1)).toEqual(["I'm here.", 'They are big.', 'They sing to each other.']);
		expect(chat.sent).toHaveLength(1);
	});

	it('sends and says nothing until then, whatever is said', async () => {
		await say('tell me about whales');
		await say('Hold on.');
		const next = saysNext();
		io.orders = [];
		for (let i = 0; i < 10; i++) await say('We were talking about lunch.', i < 3);
		expect(io.orders).toEqual(['hush', 'hush', 'hush']);
		chat.starts(WHALES);
		await wait(300);
		io.emit({ type: 'Held', session: 1, held: true });
		io.emit({ type: 'Held', session: 1, held: false });
		expect(conversation.paused).toBe(true);
		expect(next()).toEqual([]);
		expect(chat.sent).toHaveLength(1);
		io.orders = [];
		await say("I'm back.", true);
		expect(io.orders.slice(0, 2)).toEqual(['hush', "say I'm here."]);
		expect(next()).toHaveLength(4);
		// The turn that runs goes on being spoken.
		chat.writes('They eat krill. ');
		expect(next().at(-1)).toBe('They eat krill.');
	});

	it('says three sentences of what was missed, and the others on "read the rest"', async () => {
		await say('Hold on.');
		await say("I'm back.");
		await say('tell me about whales');
		await say('Hold on.');
		chat.starts('One is here. Two is here. Three is here. Four is here. Five is here. ');
		await chat.ends();
		const next = saysNext();
		await say("I'm back.");
		expect(next()).toEqual([
			"I'm here.",
			'One is here.',
			'Two is here.',
			'Three is here.',
			'The rest is on screen.'
		]);
		await say('Read the rest.');
		expect(next().slice(5)).toEqual(['Four is here.', 'Five is here.']);
		expect(chat.sent).toHaveLength(1);
	});

	it('says all that was missed when whole replies are read', async () => {
		h.settings.conversationReadAll = true;
		await say('tell me about whales');
		await say('Hold on.');
		chat.starts('One is here. Two is here. Three is here. Four is here. Five is here. ');
		await say("I'm back.");
		expect(said().at(-1)).toBe('Five is here.');
	});

	it('tells of a failure only after the pause, in place of what was said before it', async () => {
		await say('tell me about whales');
		await say('Hold on.');
		chat.starts(WHALES);
		await chat.fails(false);
		const next = saysNext();
		await say("I'm back.");
		await say('Hold on.');
		await say("I'm back.");
		expect(next()).toEqual(["I'm here.", FAILED, "Okay, I'll wait.", "I'm here.", FAILED]);
	});

	it('says where the answer is after the pause, when events were lost', async () => {
		await say('tell me about whales');
		await say('Hold on.');
		chat.starts(WHALES);
		__emitCoreEventForTest({ type: 'resyncRequired', last_seq: 9 } as unknown as CoreEvent);
		await chat.ends();
		const next = saysNext();
		await say("I'm back.");
		expect(next()).toEqual(["I'm here.", 'The answer is on screen.']);
	});

	it('keeps nothing for the ears when a message is typed meanwhile, or the turn is stopped', async () => {
		for (const meanwhile of [
			() => (chat.type(), chat.calls(), chat.takesSteering(), chat.writes('Typed. '), chat.ends()),
			() => chat.fails(true)
		]) {
			await say('tell me about whales');
			await say('Hold on.');
			chat.starts(WHALES);
			await meanwhile();
			const next = saysNext();
			await say("I'm back.");
			expect(next()).toEqual(["I'm here."]);
		}
	});

	it('leaves "I\'m back" a message when there is no pause', async () => {
		await say("I'm back.");
		expect(chat.sent).toEqual(["I'm back."]);
	});
});

describe('words that only show that the user listens', () => {
	it('let the reply go on where it stopped', async () => {
		await say('tell me about whales');
		chat.starts('Whales are mammals. They are big. ');
		io.speaks('Whales are mammals.');
		io.speaks('They are big.', false);
		io.orders = [];
		await say('Okay.', true);
		await say('Mm-hm.', true);
		chat.writes('They sing to each other. They eat krill. ');
		expect(io.orders).toEqual([
			'resume',
			'resume',
			'say They sing to each other.',
			'say They eat krill.'
		]);
		expect(chat.sent).toHaveLength(1);
		expect(chat.interrupting).toEqual([]);
	});

	it('are what the speech model makes of a noise too, so they never cut a reply off', async () => {
		await say('tell me about whales');
		chat.starts(WHALES);
		await chat.ends();
		io.speaks('Whales are mammals.');
		io.orders = [];
		await say('Thank you.', true);
		await say("I don't know.", true);
		expect(io.orders).toEqual(['resume', 'resume']);
		// Nor does one of them ask for a reply once it is quiet.
		io.finishSpeaking();
		await say('Thank you.');
		await say("I don't know.");
		expect(chat.sent).toEqual(['tell me about whales']);
	});

	it('are an answer to a question, if they can be one', async () => {
		await say('fix the test');
		chat.starts('Which one do you mean? ');
		await chat.ends();
		io.finishSpeaking();
		await say('Thank you.');
		await say("I don't know.");
		expect(chat.sent).toEqual(['fix the test', "I don't know."]);
	});

	it('are a message when nothing runs, but never "mm"', async () => {
		await say('Okay.');
		await chat.ends();
		await say('Hmm.');
		expect(chat.sent).toEqual(['Okay.']);
	});

	it('answer a question that was just asked, also over its end', async () => {
		const question = 'Do you want me to fix it?';
		await say('why does it fail');
		chat.starts(`${question} `);
		io.speaks(question, false);
		await say('Mm.', true);
		await say('Yeah.', true);
		expect(chat.interrupting).toEqual(['Yeah.']);
		// Its answer isn't the answer to anything after it.
		await say('Okay.');
		expect(chat.sent).toEqual(['why does it fail', 'Yeah.']);
	});

	it('answer one in quotes', async () => {
		await say('what does it ask');
		chat.starts('It asks “Overwrite the file?” ');
		await chat.ends();
		io.finishSpeaking();
		await say('Sure.');
		expect(chat.sent).toHaveLength(2);
	});
});

describe('"read the rest"', () => {
	it('reads the table and what follows it, and is not sent', async () => {
		await say('compare them');
		chat.starts(TABLE);
		await chat.ends();
		io.finishSpeaking();
		const next = saysNext();
		await say('Read the rest.');
		expect(next().join(' ')).toMatch(/Air.*900.*That is all\./);
		expect(chat.sent).toHaveLength(1);
		// All of it was read, so there is no more.
		await say('Read the rest.');
		expect(chat.sent).toHaveLength(2);
	});

	it('lets the opening end first when it is said over it', async () => {
		await say('compare them');
		chat.starts(TABLE);
		io.speaks('Here are both laptops.', false);
		io.orders = [];
		await say('Read it all.', true);
		expect(io.orders[0]).toBe('resume');
		expect(io.orders.slice(1).every((o) => o.startsWith('say '))).toBe(true);
		// What is still to come is read too.
		const next = saysNext();
		chat.writes('\n\n- light and thin\n- quiet at night\n\n');
		await chat.ends();
		expect(next().join(' ')).toContain('quiet at night');
	});

	it('is a message when nothing was held back', async () => {
		await say('tell me about whales');
		chat.starts(WHALES);
		await chat.ends();
		await say('Read the rest.');
		expect(chat.sent).toEqual(['tell me about whales', 'Read the rest.']);
	});
});

describe('a turn that takes long', () => {
	it('gets a remark, and updates after longer and longer silences', async () => {
		await say('run the tests');
		chat.starts();
		const step = { type: 'toolStep', status: 'running', tool: 'x', step_id: '1' };
		chat.emit({ ...step, tool_name: 'run_command', label: 'cargo test --all' });
		const heard: [number, string][] = [];
		for (let second = 1; second <= 200; second++) {
			const next = saysNext();
			await wait(1);
			for (const text of next()) heard.push([second, text]);
			io.finishSpeaking();
		}
		expect(heard).toEqual([
			[3, 'Let me think.'],
			[23, 'Still working: running a command.'],
			[68, 'Still working: running a command.'],
			[188, 'Still working: running a command.']
		]);

		// A sentence of the reply starts it over.
		chat.writes('They still run. ');
		io.finishSpeaking();
		chat.calls();
		const next = saysNext();
		await wait(19);
		expect(next()).toEqual([]);
		await wait(1);
		expect(next()).toEqual(['Still working.']);
	});

	it('gets no remark once the reply has begun', async () => {
		await say('tell me about whales');
		await wait(2);
		chat.starts(WHALES);
		const next = saysNext();
		io.finishSpeaking();
		await wait(5);
		expect(next()).toEqual([]);
	});

	it('is silent while the user speaks, and says nothing old after a video', async () => {
		await say('run the tests');
		chat.starts();
		io.emit({ type: 'UserSpeaking', session: 1, seq: ++seq, speaking: true });
		await wait(3);
		expect(said()).toEqual([]);
		io.emit({ type: 'Dismissed', session: 1, seq, own: false, failed: false });
		io.emit({ type: 'Held', session: 1, held: true });
		await wait(120);
		io.emit({ type: 'Held', session: 1, held: false });
		await settle();
		expect(said()).toEqual([]);
	});

	it('is silent after a typed message', async () => {
		chat.type();
		chat.starts();
		await wait(300);
		await chat.fails(false);
		await say('and aloud');
		chat.starts('Everyone hears this. ');
		io.finishSpeaking();
		chat.type();
		chat.calls();
		chat.takesSteering();
		await wait(300);
		await chat.fails(false);
		expect(said()).toEqual(['Everyone hears this.']);
	});

	it('gets updates also when the session starts it itself', async () => {
		await say('run the tests');
		chat.starts('I started them. ');
		await chat.ends();
		io.finishSpeaking();
		chat.startsItself();
		const next = saysNext();
		await wait(20);
		expect(next()).toEqual(['Still working.']);
	});
});

describe('a question while a long answer is written in silence', () => {
	const LATER = "I'll answer when this is written.";

	beforeEach(async () => {
		await say('write me a story');
		chat.starts("Here is your story, it's on screen.\n\nOnce there was a whale. ");
		io.finishSpeaking();
	});

	it('is told once that it waits, and the answer goes on', async () => {
		const next = saysNext();
		await say('Is it long?');
		chat.writes('It sang all day. ');
		await wait(3);
		expect(next()).toEqual([LATER]);
		io.finishSpeaking();
		await say('Okay.');
		for (let i = 0; i < 10; i++) {
			chat.writes('It sang all day. ');
			await wait(1);
		}
		expect(next()).toEqual([LATER]);
		expect(chat.sent).toEqual(['write me a story', 'Is it long?']);
		expect(chat.interrupting).toEqual([]);
		expect(chat.cancel).not.toHaveBeenCalled();
		await chat.ends();
		chat.starts('It has two pages. ');
		expect(next()).toEqual([LATER, 'It has two pages.']);
	});

	it.each([
		['nothing was written since', () => {}],
		[
			'a tool runs',
			() => {
				chat.writes('It sang all day. ');
				chat.emit({ type: 'toolStep', status: 'running', tool_name: 'web_search', step_id: '1' });
			}
		],
		[
			'the model has the words',
			() => {
				chat.calls();
				chat.takesSteering();
			}
		]
	])('gets an ordinary remark when %s', async (_, happens) => {
		const next = saysNext();
		await say('Is it long?');
		happens();
		await wait(3);
		expect(next()).toEqual(['Let me think.']);
	});
});

describe('a turn that fails', () => {
	it('is told, once', async () => {
		await say('tell me about whales');
		chat.starts('Whales are mammals. ');
		await chat.fails(false);
		await wait(300);
		expect(said()).toEqual(['Whales are mammals.', FAILED]);
	});

	it('is told when it fails before its first sign', async () => {
		await say('tell me about whales');
		await chat.fails(false);
		expect(said()).toEqual([FAILED]);
	});

	it('is told in place of where the answer is, when events were lost', async () => {
		await say('tell me about whales');
		chat.starts();
		__emitCoreEventForTest({ type: 'resyncRequired', last_seq: 9 } as unknown as CoreEvent);
		await chat.fails(false);
		expect(said()).toEqual([FAILED]);
	});

	it.each([true, false])(
		'is not told late, over the newer reply (cancelled: %s)',
		async (cancelled) => {
			await say('and sharks');
			chat.starts('Sharks are fish. ');
			await chat.ends();
			io.orders = [];
			chat.emit({ type: 'turnError', turn_id: 'old', message: 'no', cancelled });
			await wait(300);
			expect(io.orders).toEqual([]);
		}
	);
});
