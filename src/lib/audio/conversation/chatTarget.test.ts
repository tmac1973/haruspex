import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { CoreChatTurnArgs } from '#lib/testing/coreChat.ts';
import { chatTarget, openChatTarget } from '#lib/audio/conversation/chatTarget.ts';
import { getActiveTab, setActiveTab } from '#lib/stores/activeTab.svelte.ts';
import {
	createConversation,
	deleteConversation,
	getActiveConversationId,
	getConversations,
	getRun,
	sendMessageTo
} from '#lib/stores/chat/index.ts';
import { runLiveCoreChatTurn } from '#lib/stores/chat/coreDriver.ts';
import { getServerState } from '#lib/stores/llamaServer.svelte.ts';

vi.mock('#lib/stores/chat/coreDriver.ts', async (importOriginal) =>
	(await import('#lib/testing/coreChat.ts')).mockCoreChatDriver(importOriginal)
);

const settle = () => new Promise((r) => setTimeout(r));
let turns: { args: CoreChatTurnArgs; finish: () => void }[];

beforeEach(() => {
	turns = [];
	getServerState().status = 'ready';
	vi.mocked(runLiveCoreChatTurn).mockImplementation(
		(args) =>
			new Promise<string>((resolve, reject) => {
				turns.push({ args, finish: () => resolve('ok') });
				args.signal.addEventListener('abort', () =>
					reject(new DOMException('aborted', 'AbortError'))
				);
			})
	);
});

describe('a chat as a conversation’s target', () => {
	it('sends to its own chat, also when another one is open', async () => {
		const id = createConversation();
		const target = chatTarget(id);
		createConversation();
		expect(target.busy()).toBe(false);

		const sent = target.send('why are there tides');
		await settle();
		expect(turns[0].args).toMatchObject({ conversationId: id, spoken: true });
		expect([target.busy(), target.spoken()]).toEqual([true, true]);
		expect(target.sessionId()).toBe(id);
		expect(target.label()).toBe(getConversations().find((c) => c.id === id)!.title);

		await sendMessageTo(id, 'typed');
		expect(target.spoken()).toBe(false);
		turns[0].finish();
		expect(await sent).toBe(true);
		expect(target.busy()).toBe(false);
	});

	it('stops its turn, and says no when the model is not running', async () => {
		const target = chatTarget(createConversation());
		const sent = target.send('why are there tides');
		await settle();
		target.cancel();
		await sent;
		expect(target.busy()).toBe(false);
		getServerState().status = 'stopped';
		expect(await target.send('hello')).toBe(false);
	});

	it('answers the step limit that its turn waits at', async () => {
		const id = createConversation();
		const target = chatTarget(id);
		const sent = target.send('why are there tides');
		await settle();
		expect(target.checkpoint()).toBeNull();
		const limit = { kind: 'step_limit', stepsTaken: 9, stepBudget: 9, stepIncrement: 3 } as const;
		const decision = getRun(id).awaitCheckpoint(limit);
		expect(target.checkpoint()).toEqual(limit);
		target.resolveCheckpoint({ action: 'wrap_up' });
		expect(await decision).toEqual({ action: 'wrap_up' });
		expect(target.checkpoint()).toBeNull();
		turns[0].finish();
		await sent;
	});

	it('comes back on screen, and closes when it is deleted', async () => {
		const id = createConversation();
		const target = chatTarget(id);
		createConversation();
		setActiveTab('jobs');
		target.show();
		expect(getActiveTab()).toBe('chat');
		expect(getActiveConversationId()).toBe(id);
		expect(target.closed()).toBe(false);
		await deleteConversation(id);
		expect(target.closed()).toBe(true);
		expect(target.label()).toBe('Chat');
	});

	it('is the chat on screen, or a new one when none is', async () => {
		const id = createConversation();
		expect(openChatTarget().key).toBe(id);
		for (const c of [...getConversations()]) await deleteConversation(c.id);
		const { key } = openChatTarget();
		expect(getConversations().map((c) => c.id)).toEqual([key]);
	});
});
