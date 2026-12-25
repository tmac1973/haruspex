// Stop in Chat, against what core does: it ends a stopped turn with a
// `turnError` like any other, some time after it took the stop.
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import { invokeCalls, invokeRouter } from '#lib/testing/invoke.ts';
import type { CoreEvent } from '#lib/ipc/gen/CoreEvent.ts';
import { __emitCoreEventForTest } from '#lib/stores/coreEventBridge.svelte.ts';
import { getServerState } from '#lib/stores/llamaServer.svelte.ts';
import * as chat from '#lib/stores/chat.svelte.ts';

const emit = (e: object) => __emitCoreEventForTest(e as CoreEvent);
const calls = (cmd: string) => invokeCalls(vi.mocked(invoke), cmd);
const tick = () => new Promise((r) => setTimeout(r));

/** Every command that reaches core or the database, in order. */
let order: string[];
let turns: number;
/** What `chat_send_turn` waits for before it answers. */
let ack: Promise<void>;

beforeEach(async () => {
	order = [];
	turns = 0;
	ack = Promise.resolve();
	vi.mocked(invoke).mockReset();
	vi.mocked(invoke).mockImplementation(
		invokeRouter({
			db_list_conversations: [],
			db_get_conversation: null,
			db_save_message: (a) => {
				order.push(`save ${a!.role}: ${a!.content}`);
				return null;
			},
			chat_send_turn: async (a) => {
				const { content } = (a as { req: { content: string } }).req;
				const turnId = `t${++turns}`;
				await ack;
				order.push(`turn ${turnId}: ${content}`);
				return { conversationId: 'c', turnId };
			},
			chat_cancel_turn: () => {
				order.push('cancel');
				return true;
			}
		})
	);
	await chat.initChatStore();
	getServerState().status = 'ready';
});

const text = (id: string, turn: string, delta: string) =>
	emit({ type: 'tokenDelta', session_id: id, turn_id: turn, delta });
const stopped = (id: string, turn: string) =>
	emit({
		type: 'turnError',
		session_id: id,
		turn_id: turn,
		message: 'Stream cancelled',
		cancelled: true
	});
const thread = () => chat.getActiveConversation()!.messages.map((m) => `${m.role}: ${m.content}`);

/** A turn that has started in core. */
async function ask(question: string) {
	const id = chat.getActiveConversationId() ?? chat.createConversation();
	const before = turns;
	const sent = chat.sendMessage(question);
	await vi.waitFor(() => expect(turns).toBe(before + 1));
	await tick();
	return { id, sent };
}

describe('Stop', () => {
	beforeEach(() => void chat.createConversation());

	it('keeps and saves the text written so far, with no error', async () => {
		const { id, sent } = await ask('explain tides');
		text(id, 't1', 'Tides come from');
		chat.cancelGeneration(id);
		stopped(id, 't1');
		await sent;

		expect(thread()).toEqual(['user: explain tides', 'assistant: Tides come from']);
		expect(order).toContain('save assistant: Tides come from');
		expect(chat.getErrorMessage()).toBeNull();
		expect(chat.getLastTurnFailed()).toBe(false);
	});

	it('adds no answer when only reasoning was written', async () => {
		const { id, sent } = await ask('explain tides');
		emit({ type: 'reasoningDelta', session_id: id, turn_id: 't1', delta: 'The user asks' });
		chat.cancelGeneration(id);
		stopped(id, 't1');
		await sent;

		expect(thread()).toEqual(['user: explain tides']);
		expect(calls('db_save_message')).toHaveLength(0);
		expect(chat.getErrorMessage()).toBeNull();
	});

	it('still shows the error of a turn that failed on its own', async () => {
		const { id, sent } = await ask('explain tides');
		emit({
			type: 'turnError',
			session_id: id,
			turn_id: 't1',
			message: 'connection refused',
			cancelled: false
		});
		await sent;
		expect(chat.getErrorMessage()).toBe('connection refused');
	});

	it('saves nothing to a chat whose deletion stopped the turn', async () => {
		const { id, sent } = await ask('explain tides');
		text(id, 't1', 'Tides come from');
		await chat.deleteConversation(id);
		stopped(id, 't1');
		await sent;
		expect(calls('db_save_message')).toHaveLength(0);
	});
});

describe('a message sent right after Stop', () => {
	beforeEach(() => void chat.createConversation());

	it('is answered, while core still ends the stopped turn', async () => {
		const { id, sent } = await ask('look at this page');
		text(id, 't1', 'The page says');
		chat.cancelGeneration(id);
		const next = await ask('what is 2+2?');

		// The stopped turn's last events, after the new one began.
		text(id, 't1', ' more');
		stopped(id, 't1');
		text(id, 't2', '4');
		await tick();
		expect(chat.getStreamingContent()).toBe('4');
		expect(chat.getIsGenerating()).toBe(true);
		emit({ type: 'turnComplete', session_id: id, turn_id: 't2' });
		await Promise.all([sent, next.sent]);

		expect(thread()).toEqual([
			'user: look at this page',
			'assistant: The page says',
			'user: what is 2+2?',
			'assistant: 4'
		]);
		expect(chat.getErrorMessage()).toBeNull();
		// The partial answer is saved before core saves the new message.
		expect(order).toEqual([
			'turn t1: look at this page',
			'cancel',
			'save assistant: The page says',
			'turn t2: what is 2+2?'
		]);
	});

	it('waits for a stop that was pressed before core had the turn', async () => {
		let answer = () => {};
		ack = new Promise((r) => (answer = r));
		const id = chat.getActiveConversationId()!;
		const first = chat.sendMessage('one');
		await vi.waitFor(() => expect(turns).toBe(1));
		chat.cancelGeneration(id);
		const second = chat.sendMessage('two');
		await tick();
		expect(turns).toBe(1);

		answer();
		await vi.waitFor(() => expect(turns).toBe(2));
		await tick();
		text(id, 't2', 'Two.');
		emit({ type: 'turnComplete', session_id: id, turn_id: 't2' });
		await Promise.all([first, second]);

		// No stop reaches core after the second turn began: it would end that one.
		expect(order).toEqual(['cancel', 'turn t1: one', 'cancel', 'turn t2: two']);
		expect(thread()).toEqual(['user: one', 'user: two', 'assistant: Two.']);
	});
});
