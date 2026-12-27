// The step limit of a chat's or a notebook's turn that this browser page
// doesn't run: another page does, or this one did before it was reloaded.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { registerSessionCheckpointHandler } from '#lib/agent/checkpointGate.ts';
import type { CoreEvent } from '#lib/ipc/gen/CoreEvent.ts';
import * as notebooks from '#lib/notebooks/notebookChat.svelte.ts';
import * as chat from '#lib/stores/chat.svelte.ts';
import { initDb } from '#lib/stores/db.ts';
import { __emitCoreEventForTest } from '#lib/stores/coreEventBridge.svelte.ts';
import { openBrowserPage, type BrowserPage } from '#lib/testing/browserPage.ts';

type Row = { id: number; role: string; content: string };
const row = (role: string, content: string): Row => ({ id: 1, role, content });

let saved: Row[];
let page: BrowserPage;
/** Every test has its own chat and prompt: both stores keep theirs. */
let n = 0;
let session: string;
let prompt: string;

const tell = (event: object) =>
	__emitCoreEventForTest({ session_id: session, turn_id: 'turn-1', ...event } as CoreEvent);
const limit = (turnId = 'turn-1') =>
	tell({
		type: 'promptRequest',
		prompt_id: prompt,
		kind: 'request_checkpoint',
		payload: { sessionId: session, turnId, kind: 'step_limit', stepsTaken: 5, stepIncrement: 5 }
	});
/** Long enough for an answer that must not come. */
const settled = () => new Promise((r) => setTimeout(r, 20));
const replies = () => page.callsOf('core_interaction_reply');
const replied = () => vi.waitFor(() => expect(replies()).toHaveLength(1));

function open(id: string) {
	session = id;
	prompt = `prompt of ${id}`;
	saved = [row('user', 'find the tides')];
}

beforeEach(async () => {
	page = openBrowserPage({
		db_list_conversations: () => [
			{ id: session, title: 'Tides', created_at: 1, updated_at: 1, unread: false, working_dir: '' }
		],
		db_get_conversation: () => ({ id: session, messages: [...saved] }),
		notebook_conversation: () => session,
		chat_turn_running: false,
		core_interaction_reply: true
	});
	await initDb();
});
afterEach(() => page.close());

describe('in Chat', () => {
	beforeEach(async () => {
		open(`conv-${++n}`);
		await chat.initChatStore();
	});

	it('is asked in the chat, and gives core the answer', async () => {
		limit();
		await settled();
		expect(chat.getRun(session).checkpoint).toMatchObject({ kind: 'step_limit', stepsTaken: 5 });
		expect(replies()).toEqual([]);

		chat.resolveCheckpoint({ action: 'continue' }, session);
		await replied();
		expect(replies()).toMatchObject([
			{ requestId: prompt, ok: true, payload: { action: 'continue' } }
		]);
		expect(chat.getRun(session).checkpoint).toBeNull();
	});

	it('takes a message as the way to go on, and starts no turn', async () => {
		limit();
		await settled();
		expect(await chat.sendMessageTo(session, 'only the north')).toBe(true);
		await replied();
		expect(replies()).toMatchObject([
			{ payload: { action: 'continue', steering: 'only the north' } }
		]);
		expect(page.callsOf('chat_send_turn')).toEqual([]);
	});

	it('goes when another page answers', async () => {
		limit();
		await settled();
		tell({ type: 'promptResolved', prompt_id: prompt });
		await settled();
		expect(chat.getRun(session).checkpoint).toBeNull();
		expect(replies()).toEqual([]);
	});
});

describe('in Code', () => {
	/** Its id is a UUID, like a chat's: Chat once took the question, and the session never showed it. */
	it('is asked once the session is opened, and not in Chat', async () => {
		open(`uuid-${++n}`);
		limit('code-turn-1');
		await settled();
		expect(chat.getRun(session).checkpoint).toBeNull();
		expect(replies()).toEqual([]);

		const asked = vi.fn(async () => ({ action: 'continue' }) as const);
		const close = registerSessionCheckpointHandler(session, asked);
		// Its tape has the question, and so has a stream that comes back.
		limit('code-turn-1');
		await replied();
		expect(asked).toHaveBeenCalledTimes(1);
		close();
	});
});

describe('in a notebook', () => {
	let id: string;
	beforeEach(() => {
		id = `nb${++n}`;
		open(`notebook-${id}`);
	});

	it('is asked in its chat, which shows the answer at the end', async () => {
		// Core tells a page that connects, perhaps before the notebook is open.
		limit();
		await settled();
		await notebooks.loadNotebookChat(id);
		expect(notebooks.getNotebookChat(id).checkpoint).toMatchObject({ stepsTaken: 5 });
		expect(replies()).toEqual([]);

		notebooks.resolveNotebookCheckpoint(id, { action: 'continue' });
		await replied();
		expect(replies()).toMatchObject([{ payload: { action: 'continue' } }]);
		expect(notebooks.getNotebookChat(id).checkpoint).toBeNull();

		saved.push(row('assistant', 'High at noon.'));
		tell({ type: 'turnComplete', stop_reason: null });
		await vi.waitFor(() =>
			expect(notebooks.getNotebookChat(id).messages.at(-1)?.content).toBe('High at noon.')
		);
	});

	it('takes a message as the way to go on, and starts no turn', async () => {
		await notebooks.loadNotebookChat(id);
		limit();
		await settled();
		expect(await notebooks.steerNotebookChat(id, 'only the north')).toBe(true);
		await replied();
		expect(replies()).toMatchObject([
			{ payload: { action: 'continue', steering: 'only the north' } }
		]);
		expect(page.callsOf('notebook_chat_send')).toEqual([]);
	});
});
