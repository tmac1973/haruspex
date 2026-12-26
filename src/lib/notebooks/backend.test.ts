import { afterEach, describe, it, expect, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import type { EngineClient } from '#lib/engine/client.svelte.ts';
import type { NotebookCard } from '#lib/notebooks/api.ts';

import { peerBackend, PeerNotebookChat } from './backend.svelte';

function fakeClient() {
	const ops: Record<string, unknown>[] = [];
	const client = {
		op: vi.fn(async (o: Record<string, unknown>) => {
			ops.push(o);
			return {};
		})
	} as unknown as EngineClient;
	return { client, ops };
}

const card = { id: 'c1', version: 4 } as NotebookCard;
const USER = { kind: 'user' as const };

describe('a paired computer’s notebooks', () => {
	it('maps each call to its operation there', async () => {
		const { client, ops } = fakeClient();
		const be = peerBackend('p1', 'Laptop', client);
		await be.list();
		await be.get('n1');
		await be.rows('c1', 200, 100);
		await be.search('bass', true);
		await be.addCard(
			'n1',
			{ kind: 'table', title: 'T', body: '', meta: '{}', rows: null },
			USER,
			null
		);
		await be.updateCard(card, { body: 'x' }, USER);
		await be.applyRows(card, [{ op: 'delete', row_id: 'r1' }], USER);
		await be.deleteCard('c1');
		await be.history('c1');
		await be.rollback('c1', 7, USER);
		await be.rename('n1', 'Trip');
		await be.setPinned('n1', true);
		await be.trash('n1');
		expect(ops.map((o) => o.type)).toEqual([
			'notebooks.list',
			'notebooks.get',
			'notebooks.rows',
			'notebooks.search',
			'notebooks.card.add',
			'notebooks.card.update',
			'notebooks.rows.apply',
			'notebooks.card.delete',
			'notebooks.card.history',
			'notebooks.card.rollback',
			'notebooks.rename',
			'notebooks.pin',
			'notebooks.trash'
		]);
		expect(ops.slice(-3)).toEqual([
			{ type: 'notebooks.rename', notebookId: 'n1', title: 'Trip' },
			{ type: 'notebooks.pin', notebookId: 'n1', pinned: true },
			{ type: 'notebooks.trash', notebookId: 'n1' }
		]);
		expect(ops[5]).toMatchObject({ cardId: 'c1', expectedVersion: 4, body: 'x' });
	});

	it('refuses what only that computer can do, naming it', async () => {
		const be = peerBackend('p1', 'Laptop', fakeClient().client);
		expect(be.can.arrange).toBe(false);
		await expect(be.updateCard(card, { meta: '{}' }, USER)).rejects.toThrow(
			'Change this on Laptop.'
		);
		await expect(
			be.addCard('n1', { kind: 'python', title: '', body: '', meta: '{}', rows: null }, USER, null)
		).rejects.toThrow('Laptop');
	});

	const origCreateObjectURL = globalThis.URL.createObjectURL;
	afterEach(() => {
		globalThis.URL.createObjectURL = origCreateObjectURL;
	});

	it('reads a picture once through that computer', async () => {
		vi.mocked(invoke).mockResolvedValue(new Uint8Array([1, 2]).buffer);
		globalThis.URL.createObjectURL = vi.fn(() => 'blob:x');
		const be = peerBackend('p2', 'Laptop', fakeClient().client);
		expect(await be.fileUrl('h', 'image/png')).toBe('blob:x');
		expect(await be.fileUrl('h', 'image/png')).toBe('blob:x');
		expect(invoke).toHaveBeenCalledTimes(1);
		expect(invoke).toHaveBeenCalledWith('peer_image', { peerId: 'p2', hash: 'h' });
	});
});

describe('a paired computer’s notebook chat', () => {
	const idle = { messages: [], busy: false, streaming: '', step: null, error: null };

	/** Its computer answers `get` with `there`, and `send` as told. */
	async function openChat(send: (there: typeof idle) => Promise<unknown>) {
		const there = { ...idle };
		const client = {
			onNotebookChat: () => () => {},
			op: vi.fn(async (o: { type: string }) =>
				o.type === 'notebooks.chat.send' ? send(there) : { ...there, messages: [] }
			)
		} as unknown as EngineClient;
		const chat = new PeerNotebookChat(client, 'n1');
		await chat.refresh();
		return chat;
	}

	it('says why a message was not sent, and leaves it to its sender', async () => {
		let refuse: (error: Error) => void = () => {};
		const chat = await openChat(() => new Promise((_, reject) => (refuse = reject)));
		const sent = chat.send('Add the hotel');
		expect(chat.view).toMatchObject({
			busy: true,
			messages: [{ role: 'user', content: 'Add the hotel' }]
		});
		refuse(new Error('Laptop is not reachable.'));
		expect(await sent).toBe(false);
		expect(chat.view).toMatchObject({
			busy: false,
			messages: [],
			error: 'Laptop is not reachable.'
		});
	});

	it('shows what that computer has once it took the message', async () => {
		const chat = await openChat(async (there) => {
			there.busy = true;
		});
		expect(await chat.send('Add the hotel')).toBe(true);
		expect(chat.view.busy).toBe(true);
	});
});
