// Messages said aloud in a conversation: the turn is told that its reply is
// read aloud, and words the turn could no longer take are the next message.
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { CoreChatTurnArgs } from '#lib/testing/coreChat.ts';
import { runLiveCoreChatTurn } from '#lib/stores/chat/coreDriver.ts';
import { getServerState } from '#lib/stores/llamaServer.svelte.ts';
import { sendMessageTo } from '#lib/stores/chat/index.ts';
import * as chat from '#lib/stores/chat.svelte.ts';

vi.mock('#lib/stores/chat/coreDriver.ts', async (importOriginal) =>
	(await import('#lib/testing/coreChat.ts')).mockCoreChatDriver(importOriginal)
);

/** Whether core takes steering, and when it answers. */
const core = vi.hoisted(() => ({
	takes: true,
	answer: Promise.resolve(),
	steered: [] as unknown[]
}));

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore(
		{
			chat_steer_turn: async (args) => {
				core.steered.push(args);
				await core.answer;
				return core.takes;
			}
		},
		() => null
	)
);

const settle = () => new Promise((r) => setTimeout(r));
const aloud = (id: string, text: string) =>
	sendMessageTo(id, text, [], undefined, { spoken: true });

/** Turns that run until the test ends them, oldest first. */
let turns: { args: CoreChatTurnArgs; finish: (reply?: string) => void }[];
let id: string;

const said = () => turns.map(({ args }) => `${args.spoken ? 'aloud' : 'typed'}: ${args.content}`);
const thread = () =>
	chat
		.getConversations()
		.find((c) => c.id === id)!
		.messages.map((m) => `${m.role}: ${m.content}`);

beforeEach(() => {
	turns = [];
	core.takes = true;
	core.answer = Promise.resolve();
	core.steered = [];
	vi.mocked(runLiveCoreChatTurn).mockImplementation(
		(args) =>
			new Promise<string>((resolve, reject) => {
				turns.push({ args, finish: (reply = 'ok') => resolve(reply) });
				args.signal.addEventListener('abort', () =>
					reject(new DOMException('aborted', 'AbortError'))
				);
			})
	);
	getServerState().status = 'ready';
	id = chat.createConversation();
});

describe('a message said aloud', () => {
	it('asks core for a reply to read aloud, and a typed one after it does not', async () => {
		const first = aloud(id, 'how deep is it');
		await settle();
		expect(chat.getRun(id).spoken).toBe(true);
		turns[0].finish();
		expect(await first).toBe(true);
		expect(chat.getRun(id).spoken).toBe(false);

		const second = sendMessageTo(id, 'and how wide');
		await settle();
		turns[1].finish();
		await second;
		expect(said()).toEqual(['aloud: how deep is it', 'typed: and how wide']);
	});

	it('keeps its mark while it waits for the model to start', async () => {
		getServerState().status = 'starting';
		expect(await aloud(id, 'are you there')).toBe(true);
		expect(chat.getRun(id).queuedForStartup).toBe(true);
		expect(chat.getRun(id).spoken).toBe(true);
		chat.cancelGeneration(id);
		expect(chat.getRun(id).spoken).toBe(false);
	});

	it('is not spoken again by a retry', async () => {
		vi.mocked(runLiveCoreChatTurn).mockRejectedValueOnce(new Error('boom'));
		await aloud(id, 'try this');
		expect(chat.getRun(id).lastTurnFailed).toBe(true);
		const again = chat.retryLastTurn(id);
		await settle();
		turns[0].finish();
		await again;
		expect(said()).toEqual(['typed: try this']);
	});

	it('marks the run while it steers, and a typed message into the same turn clears it', async () => {
		const first = sendMessageTo(id, 'typed first');
		await settle();
		expect(await aloud(id, 'shorter please')).toBe(true);
		expect(chat.getRun(id).spoken).toBe(true);
		expect(await sendMessageTo(id, 'typed again')).toBe(true);
		expect(chat.getRun(id).spoken).toBe(false);
		turns[0].args.onSteeringTaken?.(2);
		turns[0].finish();
		await first;
		expect(turns).toHaveLength(1);
	});

	it('tells core which words were said over the reply', async () => {
		void aloud(id, 'tell me a story');
		await settle();
		await aloud(id, 'a short one');
		await sendMessageTo(id, 'stop', [], undefined, { spoken: true, interrupts: true });
		const steer = { conversationId: id, images: null };
		expect(core.steered).toEqual([
			{ ...steer, message: 'a short one' },
			{ ...steer, message: 'stop', interrupts: true }
		]);
		turns[0].finish();
	});

	it('resolves a steering message only when core has answered', async () => {
		let answer = () => {};
		core.answer = new Promise((r) => (answer = r));
		void sendMessageTo(id, 'go');
		await settle();
		const resolved = vi.fn();
		void aloud(id, 'wait').then(resolved);
		await settle();
		expect(resolved).not.toHaveBeenCalled();
		answer();
		await settle();
		expect(resolved).toHaveBeenCalledWith(true);
		turns[0].finish();
	});
});

describe('words the turn could no longer take', () => {
	it('are the next message, not text in the input box', async () => {
		void aloud(id, 'tell me a story');
		await settle();
		await aloud(id, 'about a whale');
		await aloud(id, 'a blue one');
		turns[0].finish('Once.');
		await settle();

		expect(said()).toEqual(['aloud: tell me a story', 'aloud: about a whale\n\na blue one']);
		turns[1].finish('Twice.');
		await settle();
		expect(thread()).toEqual([
			'user: tell me a story',
			'assistant: Once.',
			'user: about a whale\n\na blue one',
			'assistant: Twice.'
		]);
		expect(chat.getRun(id).takeReturned()).toEqual({ text: [], images: [] });
	});

	it('leave a typed message for the input box', async () => {
		void aloud(id, 'tell me a story');
		await settle();
		await sendMessageTo(id, 'typed');
		await aloud(id, 'said');
		turns[0].finish();
		await settle();
		expect(said()).toEqual(['aloud: tell me a story', 'aloud: said']);
		expect(chat.getRun(id).takeReturned().text).toEqual(['typed']);
		turns[1].finish();
	});

	it('wait for the end of a turn that refused them, and are sent once', async () => {
		core.takes = false;
		void aloud(id, 'first');
		await settle();
		expect(await aloud(id, 'second')).toBe(true);
		// Not among what the turn may still count as taken.
		expect(chat.getRun(id).steering).toEqual([]);
		expect(turns).toHaveLength(1);
		turns[0].finish();
		await settle();
		expect(said()).toEqual(['aloud: first', 'aloud: second']);
		turns[1].finish();
		await settle();
		expect(turns).toHaveLength(2);
	});

	it('are sent once when the turn ends before core refuses them', async () => {
		core.takes = false;
		let answer = () => {};
		core.answer = new Promise((r) => (answer = r));
		void aloud(id, 'first');
		await settle();
		const second = aloud(id, 'second');
		turns[0].finish();
		await settle();
		answer();
		expect(await second).toBe(true);
		await settle();
		expect(said()).toEqual(['aloud: first', 'aloud: second']);
		turns[1].finish();
	});

	it('go back to the input box when the user stopped the turn', async () => {
		void aloud(id, 'first');
		await settle();
		await aloud(id, 'second');
		chat.cancelGeneration(id);
		await settle();
		expect(turns).toHaveLength(1);
		expect(chat.getRun(id).takeReturned().text).toEqual(['second']);
	});

	it('go back to the input box when the model has stopped meanwhile', async () => {
		void aloud(id, 'first');
		await settle();
		await aloud(id, 'second');
		getServerState().status = 'stopped';
		turns[0].finish();
		await settle();
		expect(turns).toHaveLength(1);
		expect(chat.getRun(id).takeReturned().text).toEqual(['second']);
	});
});
