import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { PeerNotebookChat } from './backend.svelte.ts';

const h = vi.hoisted(() => ({
	open: null as string | null,
	trash: false,
	stored: {} as Record<string, { role: string; content: string }[]>,
	load: vi.fn()
}));

vi.mock('#lib/stores/notebooks.svelte.ts', () => ({
	getOpenNotebook: () => (h.open ? { notebook: { id: h.open } } : null),
	isTrashShown: () => h.trash
}));
vi.mock('#lib/notebooks/notebookChat.svelte.ts', () => ({
	loadNotebookChat: h.load,
	getNotebookChat: (id: string) => ({ messages: h.stored[id] ?? [] })
}));

import {
	isNotebookChatOpen,
	lastNotebookAnswer,
	setNotebookChatOpen,
	setOpenPeerChat,
	shownNotebookId
} from './chatPanel.svelte.ts';

beforeEach(() => {
	Object.assign(h, { open: 'n1', trash: false, stored: {} });
	h.load.mockReset();
	setOpenPeerChat(null);
});

describe('the open notebook’s chat panel', () => {
	it('is open at first, and keeps what was chosen for the next start', () => {
		expect(isNotebookChatOpen()).toBe(true);
		setNotebookChatOpen(false);
		expect(isNotebookChatOpen()).toBe(false);
		expect(localStorage.getItem('haruspex.notebookChatOpen')).toBe('false');
		setNotebookChatOpen(true);
		expect(localStorage.getItem('haruspex.notebookChatOpen')).toBe('true');
	});

	it('is closed at first on a phone, and what is chosen there is not kept', async () => {
		localStorage.removeItem('haruspex.notebookChatOpen');
		vi.stubGlobal('matchMedia', () => ({ matches: true }));
		vi.resetModules();
		try {
			const phone = await import('./chatPanel.svelte.ts');
			expect(phone.isNotebookChatOpen()).toBe(false);
			phone.setNotebookChatOpen(true);
			expect(phone.isNotebookChatOpen()).toBe(true);
			phone.setNotebookChatOpen(false);
			expect(localStorage.getItem('haruspex.notebookChatOpen')).toBeNull();
		} finally {
			vi.unstubAllGlobals();
			vi.resetModules();
		}
	});

	it('has no notebook in Trash, or with none open', () => {
		expect(shownNotebookId()).toBe('n1');
		h.trash = true;
		expect(shownNotebookId()).toBeUndefined();
		Object.assign(h, { trash: false, open: null });
		expect(shownNotebookId()).toBeUndefined();
	});
});

describe('lastNotebookAnswer', () => {
	it('is the last answer, read from the database when the panel never showed it', async () => {
		h.load.mockImplementation(async (id: string) => {
			h.stored[id] = [
				{ role: 'assistant', content: 'First.' },
				{ role: 'assistant', content: ' Two hotels. ' },
				{ role: 'user', content: 'And flights?' }
			];
		});
		expect(await lastNotebookAnswer()).toBe('Two hotels.');
		expect(h.load).toHaveBeenCalledWith('n1');
	});

	it('is empty with no answer yet, or no notebook open', async () => {
		expect(await lastNotebookAnswer()).toBe('');
		h.open = null;
		h.stored.n1 = [{ role: 'assistant', content: 'Not shown.' }];
		expect(await lastNotebookAnswer()).toBe('');
	});

	it('is the other computer’s for a notebook that is there', async () => {
		const view = { messages: [{ role: 'assistant', content: 'From the desk.' }] };
		setOpenPeerChat({ view } as unknown as PeerNotebookChat);
		expect(await lastNotebookAnswer()).toBe('From the desk.');
		expect(h.load).not.toHaveBeenCalled();
	});
});
