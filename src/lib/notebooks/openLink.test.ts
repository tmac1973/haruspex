import { beforeEach, expect, it, vi } from 'vitest';

const h = vi.hoisted(() => ({ narrow: false, tab: vi.fn(), chat: vi.fn(), open: vi.fn() }));

vi.mock('#lib/utils/narrowScreen.ts', () => ({ isNarrowScreen: () => h.narrow }));
vi.mock('#lib/stores/activeTab.svelte.ts', () => ({ setActiveTab: h.tab }));
vi.mock('#lib/stores/notebooks.svelte.ts', () => ({ openNotebook: h.open }));
vi.mock('#lib/notebooks/chatPanel.svelte.ts', () => ({ setNotebookChatOpen: h.chat }));

import { openNotebookLink } from './openLink.ts';

beforeEach(() => vi.clearAllMocks());

it('opens the notebook at its card, and leaves the chat beside it open', async () => {
	h.narrow = false;
	await openNotebookLink('nb1', 'c2');
	expect(h.tab).toHaveBeenCalledWith('notebooks');
	expect(h.open).toHaveBeenCalledWith('nb1', 'c2');
	expect(h.chat).not.toHaveBeenCalled();
});

it('closes the chat on a phone, where it covers the card', async () => {
	h.narrow = true;
	await openNotebookLink('nb1', 'c2');
	expect(h.chat).toHaveBeenCalledWith(false);
	expect(h.open).toHaveBeenCalledWith('nb1', 'c2');
});
