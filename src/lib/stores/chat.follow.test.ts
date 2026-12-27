// A chat's turn that runs already when a browser's page comes to it: after a
// reload, or on another device.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { CoreEvent } from '#lib/ipc/gen/CoreEvent.ts';
import { openBrowserPage, type BrowserPage } from '#lib/testing/browserPage.ts';
import type { InvokeRoute } from '#lib/testing/invoke.ts';
import { __emitCoreEventForTest } from '#lib/stores/coreEventBridge.svelte.ts';
import { getServerState } from '#lib/stores/llamaServer.svelte.ts';
import { hasTurn } from '#lib/stores/chat/runningTurns.ts';
import * as chat from '#lib/stores/chat.svelte.ts';

type Row = { id: number; role: string; content: string };
const row = (role: string, content: string): Row => ({ id: 1, role, content });

let db: Record<string, Row[]>;
/** The turns core runs, by chat, and what each has published. */
let live: Record<string, { turnId: string; events: object[]; seq: number }>;
let page: BrowserPage;
let seq = 0;

const callsOf = (cmd: string) => page.callsOf(cmd);
const settled = () => new Promise((r) => setTimeout(r, 20));
const shown = (id = 'a') =>
	chat
		.getConversations()
		.find((c) => c.id === id)!
		.messages.map((m) => `${m.role}: ${m.content}`);

/** Core publishes `event` of the chat's running turn. */
function tell(id: string, event: object) {
	const whole = { session_id: id, turn_id: live[id]?.turnId ?? 't', ...event };
	live[id]?.events.push(whole);
	__emitCoreEventForTest(whole as CoreEvent, ++seq);
	if (live[id]) live[id].seq = seq;
}
const word = (delta: string) => ({ type: 'tokenDelta', delta, provisional: false });
const step = (status: string, detail?: string) => ({
	type: 'toolStep',
	step_id: 's1',
	tool_name: 'web_search',
	status,
	label: 'Searching',
	...(detail ? { detail } : {})
});
const checkpoint = (prompt_id: string) => ({
	type: 'promptRequest',
	prompt_id,
	kind: 'request_checkpoint',
	payload: { sessionId: 'a', kind: 'step_limit', stepsTaken: 5, stepBudget: 5, stepIncrement: 5 }
});

/** Core runs a turn in chat `id`, which has published `events`. */
function running(id: string, ...events: object[]) {
	const turnId = `turn-${id}`;
	live[id] = {
		turnId,
		seq,
		events: events.map((e) => ({ session_id: id, turn_id: turnId, ...e }))
	};
}

/** The chat's turn ends with `answer`, which core saves. */
function answered(id: string, answer: string) {
	tell(id, { type: 'turnComplete', stop_reason: null });
	db[id].push(row('assistant', answer));
	delete live[id];
}

const routes: Record<string, InvokeRoute> = {
	db_list_conversations: () =>
		Object.keys(db).map((id) => ({
			id,
			title: id,
			created_at: 1,
			updated_at: 1,
			unread: false,
			working_dir: ''
		})),
	db_get_conversation: (x) => ({ id: x!.id, messages: [...db[x!.id as string]] }),
	db_save_message: (x) => {
		db[x!.conversationId as string].push(row(x!.role as string, x!.content as string));
		return 1;
	},
	chat_turns_active: () =>
		Object.entries(live).map(([conversationId, t]) => ({ conversationId, turnId: t.turnId })),
	chat_turn_live: (x) => live[x!.conversationId as string] ?? null,
	chat_turn_running: (x) => live[x!.conversationId as string]?.turnId === x!.turnId,
	chat_cancel_turn: () => true,
	chat_steer_turn: () => true,
	core_interaction_reply: () => true
};

beforeEach(() => {
	db = {
		a: [row('user', 'find the tides')],
		b: [row('user', 'old question'), row('assistant', 'old answer')]
	};
	live = {};
	page = openBrowserPage(routes);
	getServerState().status = 'ready';
});

afterEach(async () => {
	for (const id of Object.keys(live)) answered(id, 'over');
	await vi.waitFor(() => expect(['a', 'b'].some(hasTurn)).toBe(false), { timeout: 3000 });
	page.close();
});

/** Load the page, and wait until it shows the turn of chat `id`. */
async function reload(id = 'a') {
	await chat.initChatStore();
	await vi.waitFor(() => expect(chat.getRun(id).generating).toBe(true));
	await settled();
}

describe('a turn that runs when the page loads', () => {
	it('shows from where it is, and its answer once core has saved it', async () => {
		running('a', { type: 'toolRoundStart', round: 1 }, step('running'));
		await reload();
		expect(shown()).toEqual(['user: find the tides']);
		expect(chat.getSearchSteps()).toMatchObject([{ id: 's1', status: 'running' }]);
		expect(chat.isAnyChatBusy()).toBe(true);

		tell('a', step('done', 'Two pages.'));
		tell('a', { type: 'toolRoundStart', round: 2 });
		tell('a', word('The moon '));
		tell('a', word('pulls.'));
		expect(chat.getStreamingContent()).toBe('The moon pulls.');
		answered('a', 'The moon pulls.');
		await vi.waitFor(() => expect(chat.getIsGenerating()).toBe(false));
		expect(shown()).toEqual(['user: find the tides', 'assistant: The moon pulls.']);
		expect(chat.getSearchSteps()).toEqual([]);
		expect(chat.getErrorMessage()).toBeNull();
	});

	it('shows in a chat that is not the open one', async () => {
		db.b.push(row('user', 'and now?'));
		running('b', word('Now '));
		await reload('b');
		expect(chat.getActiveConversationId()).toBe('a');
		expect(chat.getIsGenerating()).toBe(false);
		await chat.setActiveConversation('b');
		expect(chat.getIsGenerating()).toBe(true);
		expect(chat.getStreamingContent()).toBe('Now ');
		expect(shown('b').at(-1)).toBe('user: and now?');
	});

	it('asks the question it waits for, and gives core the answer', async () => {
		running('a', checkpoint('limit-1'));
		await reload();
		expect(chat.getRun('a').checkpoint).toMatchObject({ kind: 'step_limit', stepsTaken: 5 });
		chat.resolveCheckpoint({ action: 'continue' });
		await vi.waitFor(() =>
			expect(callsOf('core_interaction_reply')).toMatchObject([
				{ requestId: 'limit-1', ok: true, payload: { action: 'continue' } }
			])
		);
	});

	it('stops from here, and keeps what it had written', async () => {
		running('a', word('The moon'));
		await reload();
		chat.cancelGeneration('a');
		expect(callsOf('chat_cancel_turn')).toEqual([{ conversationId: 'a' }]);
		tell('a', { type: 'turnError', message: 'Stream cancelled', cancelled: true });
		delete live.a;
		await vi.waitFor(() => expect(db.a).toHaveLength(2));
		expect(shown()).toEqual(['user: find the tides', 'assistant: The moon']);
		expect(chat.getErrorMessage()).toBeNull();
	});

	it('takes a message sent meanwhile, and starts no turn beside it', async () => {
		running('a', word('The'));
		await reload();
		await chat.sendMessage('briefly');
		await vi.waitFor(() => expect(callsOf('chat_steer_turn')).toHaveLength(1));
		expect(callsOf('chat_send_turn')).toEqual([]);
		// Another device's goes first: this page's still waits.
		db.a.push(row('user', 'in feet'));
		tell('a', { type: 'steeringTaken', count: 1, messages: ['in feet'] });
		expect(chat.getRun('a').steeringDelivered.map((m) => m.text)).toEqual(['in feet']);
		expect(chat.getRun('a').steering.map((m) => m.text)).toEqual(['briefly']);
	});

	it('shows the saved answer when it ends before the page has come to it', async () => {
		running('a');
		const { turnId } = live.a;
		const activeOnce = [{ conversationId: 'a', turnId }];
		db.a.push(row('assistant', 'The moon.'));
		live = {};
		routes.chat_turns_active = () => activeOnce;
		await chat.initChatStore();
		await settled();
		expect(chat.getIsGenerating()).toBe(false);
		expect(chat.getErrorMessage()).toBeNull();
		expect(shown()).toEqual(['user: find the tides', 'assistant: The moon.']);
		routes.chat_turns_active = () =>
			Object.entries(live).map(([conversationId, t]) => ({ conversationId, turnId: t.turnId }));
	});
});

describe('a turn that another page runs', () => {
	it('is come to when it asks at its step limit, and is not answered for', async () => {
		await chat.initChatStore();
		await settled();
		running('a');
		tell('a', checkpoint('limit-2'));
		await vi.waitFor(() => expect(chat.getRun('a').checkpoint).not.toBeNull());
		expect(callsOf('core_interaction_reply')).toEqual([]);
		// Answered in the other page.
		tell('a', { type: 'promptResolved', prompt_id: 'limit-2' });
		await vi.waitFor(() => expect(chat.getRun('a').checkpoint).toBeNull());
		expect(callsOf('core_interaction_reply')).toEqual([]);
	});

	it('goes on from its step limit with a message typed here', async () => {
		await chat.initChatStore();
		await settled();
		running('a');
		tell('a', checkpoint('limit-3'));
		await vi.waitFor(() => expect(chat.getRun('a').checkpoint).not.toBeNull());
		expect(await chat.sendMessageTo('a', 'only the north')).toBe(true);
		await vi.waitFor(() => expect(callsOf('core_interaction_reply')).toHaveLength(1));
		expect(callsOf('core_interaction_reply')).toMatchObject([
			{ requestId: 'limit-3', payload: { action: 'continue', steering: 'only the north' } }
		]);
		expect(callsOf('chat_send_turn')).toEqual([]);
	});

	/** Core tells an open step limit to each page that connects, so it can come before the chats do. */
	it('is asked once, though core tells of its step limit before the page has read its chats', async () => {
		running('a');
		tell('a', checkpoint('limit-4'));
		await reload();
		tell('a', checkpoint('limit-4'));
		await vi.waitFor(() => expect(chat.getRun('a').checkpoint).not.toBeNull());
		await settled();
		expect(callsOf('core_interaction_reply')).toEqual([]);
		chat.resolveCheckpoint({ action: 'continue' }, 'a');
		await vi.waitFor(() => expect(callsOf('core_interaction_reply')).toHaveLength(1));
		await settled();
		expect(callsOf('core_interaction_reply')).toHaveLength(1);
	});

	it('shows what that page kept when it stops the turn', async () => {
		running('a', word('The moon'));
		await reload();
		tell('a', { type: 'turnError', message: 'Stream cancelled', cancelled: true });
		delete live.a;
		db.a.push(row('assistant', 'The moon'));
		await vi.waitFor(() => expect(shown()).toHaveLength(2), { timeout: 3000 });
		expect(chat.getErrorMessage()).toBeNull();
		expect(callsOf('db_save_message')).toEqual([]);
	});
});
