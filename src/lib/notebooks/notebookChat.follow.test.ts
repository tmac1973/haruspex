// A notebook chat's turn that runs already when a browser's page opens it.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { CoreEvent } from '#lib/ipc/gen/CoreEvent.ts';
import { openBrowserPage, type BrowserPage } from '#lib/testing/browserPage.ts';
import { __emitCoreEventForTest } from '#lib/stores/coreEventBridge.svelte.ts';
import { initDb } from '#lib/stores/db.ts';
import { cancelUserQuestion, getPendingQuestion } from '#lib/stores/userQuestion.svelte.ts';
import {
	anyNotebookChatBusy,
	followRunningNotebooks,
	getNotebookChat,
	loadNotebookChat,
	resolveNotebookCheckpoint,
	sendNotebookChat,
	stopNotebookChat
} from './notebookChat.svelte.ts';

let n = 0;
let seq = 0;
let id: string;
let page: BrowserPage;
let saved: { role: string; content: string }[];
let live: { turnId: string; events: object[]; seq: number } | null;

const session = () => `notebook-${id}`;
const thread = () => getNotebookChat(id).messages.map((m) => `${m.role}: ${m.content}`);
const event = (e: object) => ({ session_id: session(), turn_id: 't1', ...e }) as CoreEvent;
const tell = (e: object) => __emitCoreEventForTest(event(e), ++seq);
const word = (delta: string) => ({ type: 'tokenDelta', delta, provisional: false });
const checkpoint = () => ({
	type: 'promptRequest',
	prompt_id: `limit-${id}`,
	kind: 'request_checkpoint',
	payload: {
		sessionId: session(),
		kind: 'step_limit',
		stepsTaken: 5,
		stepBudget: 5,
		stepIncrement: 5
	}
});
const running = (...events: object[]) => {
	live = { turnId: 't1', events: events.map(event), seq };
};

beforeEach(async () => {
	id = `nb-follow-${++n}`;
	saved = [{ role: 'user', content: 'Plan day one' }];
	live = null;
	page = openBrowserPage({
		db_list_conversations: [],
		notebook_conversation: (a) => `notebook-${String(a?.notebookId)}`,
		db_get_conversation: (a) => ({ id: a?.id, messages: saved.map((m) => ({ id: 1, ...m })) }),
		db_save_message: (a) => {
			saved.push({ role: a?.role as string, content: a?.content as string });
			return 1;
		},
		chat_turn_live: () => live,
		chat_turns_active: () =>
			live ? [session(), 'some-chat'].map((c) => ({ conversationId: c, turnId: 't1' })) : [],
		chat_turn_running: () => live !== null,
		chat_cancel_turn: () => true,
		core_interaction_reply: () => true
	});
	await initDb();
});
afterEach(async () => {
	if (getNotebookChat(id).busy) tell({ type: 'turnComplete', stop_reason: null });
	live = null;
	await vi.waitFor(() => expect(getNotebookChat(id).busy).toBe(false));
	page.close();
});

describe('a notebook turn that runs when its chat is opened', () => {
	it('shows from where it is, and its answer once core has saved it', async () => {
		running(word('First '));
		await loadNotebookChat(id);
		await vi.waitFor(() => expect(getNotebookChat(id).streaming).toBe('First '));
		expect(getNotebookChat(id).busy).toBe(true);
		// No second turn beside it.
		expect(await sendNotebookChat(id, 'and day two')).toBe(false);

		tell(word('the museum.'));
		expect(getNotebookChat(id).streaming).toBe('First the museum.');
		tell({ type: 'turnComplete', stop_reason: null });
		saved.push({ role: 'assistant', content: 'First the museum.' });
		live = null;
		await vi.waitFor(() => expect(getNotebookChat(id).busy).toBe(false));
		expect(thread()).toEqual(['user: Plan day one', 'assistant: First the museum.']);
		expect(getNotebookChat(id).error).toBeNull();
	});

	it('asks at its step limit, whether it asked before or after', async () => {
		await loadNotebookChat(id);
		expect(getNotebookChat(id).busy).toBe(false);
		// Another page sent this one.
		running(checkpoint());
		tell(checkpoint());
		await vi.waitFor(() => expect(getNotebookChat(id).checkpoint?.kind).toBe('step_limit'));
		resolveNotebookCheckpoint(id, { action: 'continue' });
		await vi.waitFor(() =>
			expect(page.callsOf('core_interaction_reply')).toMatchObject([
				{ requestId: `limit-${id}`, ok: true, payload: { action: 'continue' } }
			])
		);
	});

	it('asks at its step limit in a page that never opened the notebook', async () => {
		await followRunningNotebooks();
		expect(anyNotebookChatBusy()).toBe(false);
		running(checkpoint());
		tell(checkpoint());
		await vi.waitFor(() => expect(getNotebookChat(id).checkpoint?.kind).toBe('step_limit'));
	});

	it('marks the tab and asks its question in a page that has just loaded', async () => {
		running(word('First '), {
			type: 'promptRequest',
			prompt_id: `ask-${id}`,
			kind: 'ask_user',
			payload: { session_id: session(), question: 'Museum or park?', options: ['Museum', 'Park'] }
		});
		await followRunningNotebooks();
		await vi.waitFor(() => expect(getPendingQuestion()?.question).toBe('Museum or park?'));
		expect(anyNotebookChatBusy()).toBe(true);
		expect(page.callsOf('chat_turn_live')).not.toContainEqual({ conversationId: 'some-chat' });
		cancelUserQuestion();
	});

	it('stops from here, and keeps what it had written', async () => {
		running(word('First'));
		await loadNotebookChat(id);
		await vi.waitFor(() => expect(getNotebookChat(id).streaming).toBe('First'));
		stopNotebookChat(id);
		live = null;
		tell({ type: 'turnError', message: 'Stream cancelled', cancelled: true });
		await vi.waitFor(() => expect(getNotebookChat(id).busy).toBe(false));
		expect(thread()).toEqual(['user: Plan day one', 'assistant: First']);
		expect(saved).toHaveLength(2);
		expect(getNotebookChat(id).error).toBeNull();
	});

	it('shows once what the page that stopped it kept', async () => {
		running(word('First'));
		await loadNotebookChat(id);
		await vi.waitFor(() => expect(getNotebookChat(id).streaming).toBe('First'));
		live = null;
		tell({ type: 'turnError', message: 'Stream cancelled', cancelled: true });
		saved.push({ role: 'assistant', content: 'First' });
		await vi.waitFor(() => expect(getNotebookChat(id).busy).toBe(false), { timeout: 3000 });
		expect(thread()).toEqual(['user: Plan day one', 'assistant: First']);
		expect(saved).toHaveLength(2);
	});
});
