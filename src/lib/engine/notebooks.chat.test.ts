import { beforeEach, describe, expect, it, vi } from 'vitest';

const m = vi.hoisted(() => ({
	/** The messages core was given, and how the turn it runs ends. */
	sent: [] as string[],
	answer: (() => {}) as (text: string) => void,
	open: vi.fn()
}));

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore({
		notebook_conversation: (a) => m.open(a?.notebookId),
		notebook_chat_send: (a) => {
			m.sent.push(String(a?.content));
			return { conversationId: 'c', turnId: 't1' };
		}
	})
);
vi.mock('#lib/stores/db.ts', () => ({
	dbLoadMessages: async () => [],
	dbSaveMessage: async () => {},
	dbReplaceMessages: async () => {}
}));
// The turn runs in haruspex-core, until a test ends it.
vi.mock('#lib/stores/chat/coreDriver.ts', () => ({
	awaitCoreTurn: async (opts: { startTurn: () => Promise<string> }) => {
		const ended = new Promise<string>((r) => (m.answer = r));
		await opts.startTurn();
		return ended;
	}
}));
vi.mock('#lib/delegates/hostedTools.ts', () => ({
	startHostedTurn: () => ({ desktop: null, end: () => {} })
}));

import { chatView, dispatchNotebooks } from './notebooks.ts';
import type { EngineClient } from '#lib/engine/client.svelte.ts';
import { PeerNotebookChat } from '#lib/notebooks/backend.svelte.ts';
import { sendNotebookChat } from '#lib/notebooks/notebookChat.svelte.ts';

/** A fresh notebook per test: the chats are module state. */
let n = 0;
let notebookId = '';
const send = (text: string) => dispatchNotebooks({ type: 'notebooks.chat.send', notebookId, text });
const texts = async () => (await chatView(notebookId)).messages.map((x) => x.content);

beforeEach(() => {
	notebookId = `nb${++n}`;
	m.sent.length = 0;
	m.open.mockReset();
	m.open.mockImplementation((id: string) => `notebook-${id}`);
});

describe('a message from another computer', () => {
	it('is refused while a turn runs here, and taken once it has ended', async () => {
		const here = sendNotebookChat(notebookId, 'Organize this');
		await vi.waitFor(() => expect(m.sent).toEqual(['Organize this']));
		await expect(send('Add the hotel')).rejects.toThrow('busy');
		expect(await texts()).toEqual(['Organize this']);

		m.answer('Organized.');
		await here;
		expect(await send('Add the hotel')).toEqual({ sent: true });
		await vi.waitFor(() => expect(m.sent).toEqual(['Organize this', 'Add the hotel']));
		m.answer('Added.');
		await vi.waitFor(async () => expect((await chatView(notebookId)).busy).toBe(false));
	});

	it('stays its sender’s, whose panel had not heard of the turn', async () => {
		const client = { onNotebookChat: () => () => {}, op: dispatchNotebooks };
		const there = new PeerNotebookChat(client as unknown as EngineClient, notebookId);
		await there.refresh();
		const here = sendNotebookChat(notebookId, 'Organize this');
		await vi.waitFor(() => expect(m.sent).toEqual(['Organize this']));
		expect(there.view.busy).toBe(false);
		expect(await there.send('Add the hotel')).toBe(false);
		expect(there.view.error).toMatch('busy');
		m.answer('Organized.');
		await here;
		expect(m.sent).toEqual(['Organize this']);
	});

	it('is refused when another one came at the same time', async () => {
		const both = await Promise.allSettled([send('one'), send('two')]);
		expect(both.map((r) => r.status)).toEqual(['fulfilled', 'rejected']);
		await vi.waitFor(() => expect(m.sent).toEqual(['one']));
		m.answer('Done.');
		await vi.waitFor(async () => expect(await texts()).toEqual(['one', 'Done.']));
	});

	it('is refused with the reason when the chat can’t be opened', async () => {
		m.open.mockImplementation(() => {
			throw new Error('the database is locked');
		});
		await expect(send('Add the hotel')).rejects.toThrow('the database is locked');
		expect(m.sent).toEqual([]);
	});
});
