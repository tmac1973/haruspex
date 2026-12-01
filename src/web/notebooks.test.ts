import { describe, expect, it, vi } from 'vitest';
import type { EngineClient } from '#lib/engine/client.svelte.ts';
import type { NotebookCard, NotebookDetail, NotebookSummary } from '#lib/notebooks/api.ts';
import { WebNotebooks } from './notebooks.svelte';

function makeCard(over: Partial<NotebookCard> = {}): NotebookCard {
	return {
		id: 'c1',
		notebook_id: 'n1',
		kind: 'text',
		title: 'Notes',
		body: 'hello',
		meta: '{}',
		position: 0,
		version: 1,
		source: '{"kind":"user"}',
		row_count: 0,
		rows: [],
		created_at: 0,
		updated_at: 0,
		deleted_at: null,
		...over
	};
}

function makeDetail(cards: NotebookCard[] = [makeCard()]): NotebookDetail {
	return {
		notebook: {
			id: 'n1',
			title: 'Work',
			tags: [],
			pinned: false,
			card_count: cards.length,
			created_at: 0,
			updated_at: 0,
			deleted_at: null,
			snippet: null
		} as unknown as NotebookDetail['notebook'],
		cards
	};
}

function fakeClient(handler: (op: Record<string, unknown>) => unknown) {
	const listeners = {
		changed: [] as Array<(id: string) => void>,
		chat: [] as Array<(id: string) => void>,
		ready: [] as Array<() => void>
	};
	const ops: Record<string, unknown>[] = [];
	const client = {
		error: null as string | null,
		op: vi.fn(async (o: Record<string, unknown>) => {
			ops.push(o);
			return handler(o);
		}),
		run: vi.fn(async <T>(fn: () => Promise<T>): Promise<T | undefined> => {
			try {
				return await fn();
			} catch (e) {
				client.error = e instanceof Error ? e.message : String(e);
				return undefined;
			}
		}),
		onNotebookChanged: vi.fn((cb: (id: string) => void) => {
			listeners.changed.push(cb);
			return () => {
				const i = listeners.changed.indexOf(cb);
				if (i >= 0) listeners.changed.splice(i, 1);
			};
		}),
		onNotebookChat: vi.fn((cb: (id: string) => void) => {
			listeners.chat.push(cb);
			return () => {
				const i = listeners.chat.indexOf(cb);
				if (i >= 0) listeners.chat.splice(i, 1);
			};
		}),
		onReady: vi.fn((cb: () => void) => {
			listeners.ready.push(cb);
			return () => {
				const i = listeners.ready.indexOf(cb);
				if (i >= 0) listeners.ready.splice(i, 1);
			};
		})
	};
	return { client: client as unknown as EngineClient, raw: client, ops, listeners };
}

describe('WebNotebooks', () => {
	it('loads list, opens notebook with focus, loads chat, and closes', async () => {
		const summary = { id: 'n1', title: 'Work' } as NotebookSummary;
		const detail = makeDetail();
		const { client } = fakeClient((op) => {
			if (op.type === 'notebooks.list') return [summary];
			if (op.type === 'notebooks.get') return detail;
			if (op.type === 'notebooks.chat.get') return { messages: [], streaming: '' };
			return null;
		});
		const nb = new WebNotebooks(client);

		await nb.refreshList();
		expect(nb.list).toEqual([summary]);

		await nb.openNotebook('n1', 'c1', 'r2');
		expect(nb.open).toEqual(detail);
		expect(nb.focus).toEqual({ cardId: 'c1', rowId: 'r2' });
		await vi.waitFor(() => expect(nb.chat).toEqual({ messages: [], streaming: '' }));

		nb.close();
		expect(nb.open).toBeNull();
		expect(nb.chat).toBeNull();
	});

	it('clears search hits on blank query and populates them on non-blank query', async () => {
		const hit = { notebookId: 'n1', cardId: 'c1', snippet: 'match' };
		const { client, ops } = fakeClient((op) => (op.type === 'notebooks.search' ? [hit] : null));
		const nb = new WebNotebooks(client);

		await nb.search('foo');
		expect(nb.hits).toEqual([hit]);

		ops.length = 0;
		await nb.search('   ');
		expect(nb.hits).toBeNull();
		expect(ops).toEqual([]);
	});

	it('updates cards in place on success and reloads with a message on conflict', async () => {
		const initial = makeCard({ version: 1, body: 'v1' });
		const updated = makeCard({ version: 2, body: 'v2' });
		const reloaded = makeCard({ version: 3, body: 'elsewhere' });
		let conflict = false;
		const { client, raw } = fakeClient((op) => {
			if (op.type === 'notebooks.get') return makeDetail([conflict ? reloaded : initial]);
			if (op.type === 'notebooks.chat.get') return { messages: [] };
			if (op.type === 'notebooks.card.update') {
				if (conflict) throw new Error('conflict');
				return updated;
			}
			return null;
		});
		const nb = new WebNotebooks(client);
		await nb.openNotebook('n1');

		expect(await nb.updateCard(initial, { body: 'v2' })).toBe(true);
		expect(nb.open?.cards[0].body).toBe('v2');

		conflict = true;
		expect(await nb.updateCard(updated, { body: 'v3' })).toBe(false);
		expect(raw.error).toBe('This card changed elsewhere — reloaded.');
		expect(nb.open?.cards[0].body).toBe('elsewhere');
	});

	it('subscribes on start(), reacts to matching events, and unsubscribes on stop()', async () => {
		let gets = 0;
		let chats = 0;
		let lists = 0;
		const { client, listeners } = fakeClient((op) => {
			if (op.type === 'notebooks.list') {
				lists++;
				return [];
			}
			if (op.type === 'notebooks.get') {
				gets++;
				return makeDetail();
			}
			if (op.type === 'notebooks.chat.get') {
				chats++;
				return { messages: [] };
			}
			return null;
		});
		const nb = new WebNotebooks(client);
		nb.start();
		await nb.refreshList();
		await nb.openNotebook('n1');
		await vi.waitFor(() => expect(chats).toBe(1));

		// Unrelated notebook id refreshes list but does not reload open notebook.
		listeners.changed[0]('other');
		await vi.waitFor(() => expect(lists).toBe(2));
		expect(gets).toBe(1);

		// Matching notebook id reloads open notebook and chat event refreshes chat.
		listeners.changed[0]('n1');
		listeners.chat[0]('n1');
		await vi.waitFor(() => expect(gets).toBe(2));
		await vi.waitFor(() => expect(chats).toBe(2));

		nb.stop();
		expect(listeners.changed).toHaveLength(0);
		expect(listeners.chat).toHaveLength(0);
		expect(listeners.ready).toHaveLength(0);
	});
});
