// Messages sent into a running Chat turn, against what core does: it saves
// each one as the turn takes it, after the message that opened the turn.
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import { invokeRouter } from '#lib/testing/invoke.ts';
import { promptSessionCheckpoint } from '#lib/agent/checkpointGate.ts';
import type { CoreEvent } from '#lib/ipc/gen/CoreEvent.ts';
import { __emitCoreEventForTest } from '#lib/stores/coreEventBridge.svelte.ts';
import { getServerState } from '#lib/stores/llamaServer.svelte.ts';
import * as chat from '#lib/stores/chat.svelte.ts';

/** The chat as core has saved it. */
let saved: { role: string; content: string }[];
/** The content of each turn core was asked for. */
let turns: string[];
let id: string;

const emit = (e: object) =>
	__emitCoreEventForTest({ session_id: id, turn_id: `t${turns.length}`, ...e } as CoreEvent);
const thread = () => chat.getActiveConversation()!.messages.map((m) => `${m.role}: ${m.content}`);
const savedThread = () => saved.map((m) => `${m.role}: ${m.content}`);
const save = (role: string, content: string) => void saved.push({ role, content });

beforeEach(async () => {
	saved = [];
	turns = [];
	vi.mocked(invoke).mockReset();
	vi.mocked(invoke).mockImplementation(
		invokeRouter({
			db_list_conversations: [],
			db_get_conversation: () => ({ id, messages: saved.map((m) => ({ ...m })) }),
			db_save_message: (a) => save(a!.role as string, a!.content as string),
			chat_send_turn: (a) => {
				const { content } = (a as { req: { content: string } }).req;
				turns.push(content);
				const last = saved.at(-1);
				if (last?.role !== 'user' || last.content !== content) save('user', content);
				return { conversationId: id, turnId: `t${turns.length}` };
			},
			chat_steer_turn: true,
			chat_cancel_turn: true
		})
	);
	await chat.initChatStore();
	getServerState().status = 'ready';
	id = chat.createConversation();
});

/** A turn that has taken "Skip the prices", sent while it ran a tool. */
async function steeredTurn() {
	const sent = chat.sendMessage('Organize this');
	await vi.waitFor(() => expect(turns).toHaveLength(1));
	await new Promise((r) => setTimeout(r));
	const step = { type: 'toolStep', step_id: 's1', tool_name: 'fs_list_dir', label: 'List files' };
	emit({ ...step, status: 'running' });
	emit({ ...step, status: 'done', detail: 'a.txt' });
	expect(await chat.sendMessage('Skip the prices')).toBe(true);
	save('user', 'Skip the prices');
	emit({ type: 'steeringTaken', count: 1 });
	expect(chat.getRun(id).steeringDelivered).toHaveLength(1);
	return sent;
}

function answer(text: string) {
	emit({ type: 'tokenDelta', delta: text });
	save('assistant', text);
	emit({ type: 'turnComplete' });
}

const ASKED = ['user: Organize this', 'user: Skip the prices'];

describe('a message sent while Chat works', () => {
	it('stays in the thread between the first message and the answer', async () => {
		const sent = steeredTurn();
		await vi.waitFor(() => expect(chat.getRun(id).steeringDelivered).toHaveLength(1));
		answer('No prices.');
		await sent;
		expect(thread()).toEqual([...ASKED, 'assistant: No prices.']);
		expect(thread()).toEqual(savedThread());
		// The steps are the answer's.
		expect(Object.keys(chat.getActiveConversation()!.messageSteps)).toEqual(['2']);
		expect(chat.getRun(id).steeringDelivered).toEqual([]);
	});

	it('stays when the turn fails, and Retry adds nothing', async () => {
		const sent = steeredTurn();
		await vi.waitFor(() => expect(chat.getRun(id).steeringDelivered).toHaveLength(1));
		emit({ type: 'turnError', message: 'connection refused', cancelled: false });
		await sent;
		expect(thread()).toEqual(ASKED);
		expect(Object.keys(chat.getActiveConversation()!.messageSteps)).toEqual(['1']);

		const retried = chat.retryLastTurn(id);
		await vi.waitFor(() => expect(turns).toEqual(['Organize this', 'Skip the prices']));
		await new Promise((r) => setTimeout(r));
		answer('No prices.');
		await retried;
		expect(thread()).toEqual([...ASKED, 'assistant: No prices.']);
		expect(thread()).toEqual(savedThread());
	});

	it('stays ahead of what a stopped turn had written', async () => {
		const sent = steeredTurn();
		await vi.waitFor(() => expect(chat.getRun(id).steeringDelivered).toHaveLength(1));
		emit({ type: 'tokenDelta', delta: 'So far' });
		chat.cancelGeneration(id);
		emit({ type: 'turnError', message: 'Turn cancelled', cancelled: true });
		await sent;
		expect(thread()).toEqual([...ASKED, 'assistant: So far']);
		expect(thread()).toEqual(savedThread());
	});

	it('is kept when it answers a step limit', async () => {
		const sent = chat.sendMessage('Read the report');
		await vi.waitFor(() => expect(turns).toHaveLength(1));
		await new Promise((r) => setTimeout(r));
		const event = { kind: 'step_limit', stepsTaken: 1, stepBudget: 1, stepIncrement: 1 } as const;
		const decided = promptSessionCheckpoint(id, event);
		await vi.waitFor(() => expect(chat.getRun(id).checkpoint).not.toBeNull());
		await chat.sendMessage('Only the first page');
		expect(await decided).toMatchObject({ steering: { text: 'Only the first page' } });
		// Shown while the turn goes on: core reports no `steeringTaken` for it.
		expect(chat.getRun(id).steeringDelivered.map((m) => m.text)).toEqual(['Only the first page']);
		save('user', 'Only the first page');
		answer('Read it.');
		await sent;
		expect(thread()).toEqual([
			'user: Read the report',
			'user: Only the first page',
			'assistant: Read it.'
		]);
		expect(thread()).toEqual(savedThread());
	});
});
