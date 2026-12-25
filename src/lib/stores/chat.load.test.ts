// Which of a chat's saved messages the store shows, and that Edit and Retry
// never cut a chat it doesn't show in full.
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import { invokeRouter } from '#lib/testing/invoke.ts';
import type { CoreEvent } from '#lib/ipc/gen/CoreEvent.ts';
import { __emitCoreEventForTest } from '#lib/stores/coreEventBridge.svelte.ts';
import { getServerState } from '#lib/stores/llamaServer.svelte.ts';
import * as chat from '#lib/stores/chat.svelte.ts';

type Row = { id: number; role: string; content: string };
let db: Record<string, Row[]>;
let readable: boolean;
let list: () => unknown;
const row = (role: string, content: string): Row => ({ id: 1, role, content });
const emit = (e: object) => __emitCoreEventForTest(e as CoreEvent);
const saved = (id: string) => db[id].map((r) => r.content);
const shown = () => chat.getActiveConversation()!.messages.map((m) => m.content);
/** Longer than live sync waits before it reads the list again. */
const synced = () => new Promise((r) => setTimeout(r, 300));

const summaries = () =>
	Object.keys(db).map((id) => ({
		id,
		title: id,
		created_at: 1,
		updated_at: 1,
		unread: false,
		working_dir: ''
	}));

beforeEach(async () => {
	db = {
		a: [row('user', 'render it'), row('assistant', 'Started.')],
		b: [row('user', 'old question'), row('assistant', 'old answer')]
	};
	readable = true;
	list = summaries;
	vi.mocked(invoke).mockReset();
	vi.mocked(invoke).mockImplementation(
		invokeRouter({
			db_list_conversations: () => list(),
			db_get_conversation: (x) => {
				if (!readable) throw new Error('database is locked');
				return { id: x!.id, messages: [...db[x!.id as string]] };
			},
			db_delete_conversation: (x) => {
				delete db[x!.id as string];
				return null;
			},
			db_truncate_messages: (x) => {
				db[x!.conversationId as string].splice(x!.keep as number);
				return null;
			},
			// Core saves the message, then the model call fails.
			chat_send_turn: (x) => {
				const { conversationId, content } = (
					x as { req: { conversationId: string; content: string } }
				).req;
				db[conversationId].push(row('user', content));
				setTimeout(() =>
					emit({
						type: 'turnError',
						session_id: conversationId,
						turn_id: 't',
						message: 'refused',
						cancelled: false
					})
				);
				return { conversationId, turnId: 't' };
			}
		})
	);
	await chat.initChatStore(); // opens and reads `a`
	getServerState().status = 'ready';
});

/** Core's own turn in `id`: a background task's result, and the answer to it. */
function noticeTurn(id: string) {
	emit({ type: 'toolRoundStart', session_id: id, turn_id: 'n', round: 1 });
	db[id].push(row('user', 'Task finished'), row('assistant', 'Your clip is ready.'));
	emit({ type: 'turnComplete', session_id: id, turn_id: 'n' });
}

describe('the chat shown after the open one is deleted', () => {
	it('has its messages', async () => {
		await chat.deleteConversation('a');
		expect(chat.getActiveConversationId()).toBe('b');
		expect(shown()).toEqual(['old question', 'old answer']);
	});

	it('keeps its history when a failed message there is edited', async () => {
		await chat.deleteConversation('a');
		await chat.sendMessage('new question');
		expect(await chat.rewindConversation('b', shown().indexOf('new question'))).toBe(true);
		expect(saved('b')).toEqual(['old question', 'old answer']);
	});
});

describe('a turn that ran in a chat read earlier', () => {
	it('shows when the chat is opened again', async () => {
		await chat.setActiveConversation('b');
		noticeTurn('a');
		await synced();
		await chat.setActiveConversation('a');
		expect(shown()).toEqual(['render it', 'Started.', 'Task finished', 'Your clip is ready.']);
	});

	it('shows after events were missed', async () => {
		await chat.setActiveConversation('b');
		db.a.push(row('user', 'from a browser'));
		db.b.push(row('user', 'from a browser too'));
		emit({ type: 'resyncRequired', last_seq: 9 });
		await synced();
		expect(shown()).toContain('from a browser too');
		await chat.setActiveConversation('a');
		expect(shown()).toContain('from a browser');
	});
});

describe('a cut', () => {
	it('is refused when it would delete messages the open chat does not show yet', async () => {
		noticeTurn('a');
		expect(await chat.rewindConversation('a', 1)).toBe(false);
		expect(saved('a')).toHaveLength(4);
		// They show now, so the same cut is the user's to make.
		expect(shown()).toHaveLength(4);
		expect(await chat.rewindConversation('a', 1)).toBe(true);
		expect(saved('a')).toEqual(['render it']);
	});

	it('is refused while a turn elsewhere has only saved its message', async () => {
		db.a.push(row('user', 'Task finished'));
		emit({ type: 'toolRoundStart', session_id: 'a', turn_id: 'n', round: 1 });
		expect(await chat.rewindConversation('a', 1)).toBe(false);
		expect(saved('a')).toHaveLength(3);
	});

	it('goes ahead when the chat already shows all there is', async () => {
		emit({ type: 'turnComplete', session_id: 'a', turn_id: 'own' });
		expect(await chat.rewindConversation('a', 1)).toBe(true);
		expect(saved('a')).toEqual(['render it']);
	});

	it('reads a chat that is not open first', async () => {
		expect(await chat.rewindConversation('b', 1)).toBe(true);
		expect(saved('b')).toEqual(['old question']);
	});

	it('is refused for a chat that could not be read', async () => {
		readable = false;
		await chat.setActiveConversation('b');
		expect(await chat.rewindConversation('b', 0)).toBe(false);
		readable = true;
		expect(saved('b')).toHaveLength(2);
	});
});

describe('a chat made while the list is read again', () => {
	it('stays, and stays open', async () => {
		let answer: (v: unknown) => void = () => {};
		list = () => new Promise((r) => (answer = r));
		emit({ type: 'turnComplete', session_id: 'b', turn_id: 't' });
		await synced();
		const id = chat.createConversation();
		answer(summaries());
		await new Promise((r) => setTimeout(r));
		expect(chat.getActiveConversation()?.id).toBe(id);
		expect(chat.getConversations().map((c) => c.id)).toEqual([id, 'a', 'b']);
	});

	it('goes when another client deletes it later', async () => {
		const id = chat.createConversation();
		await new Promise((r) => setTimeout(r));
		emit({ type: 'turnComplete', session_id: 'b', turn_id: 't' });
		await synced();
		expect(chat.getConversations().map((c) => c.id)).not.toContain(id);
	});
});
