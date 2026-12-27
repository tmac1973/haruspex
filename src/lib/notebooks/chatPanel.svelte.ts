/**
 * The open notebook's chat panel, for the tab that shows it and for the keys
 * that reach it from the layout (F2, Shift+F2, F3): whether the panel is open,
 * and whose chat it shows.
 */
import { getNotebookChat, loadNotebookChat } from '#lib/notebooks/notebookChat.svelte.ts';
import type { PeerNotebookChat } from '#lib/notebooks/backend.svelte.ts';
import { persistItem } from '#lib/persist.ts';
import { getOpenNotebook, isTrashShown } from '#lib/stores/notebooks.svelte.ts';
import { isNarrowScreen } from '#lib/utils/narrowScreen.ts';

const OPEN_KEY = 'haruspex.notebookChatOpen';

function openAtStart(): boolean {
	try {
		return localStorage.getItem(OPEN_KEY) !== 'false';
	} catch {
		return true;
	}
}

// On a phone the panel covers the notebook: it starts closed there, and what
// is kept is the wide window's choice.
let panelOpen = $state(openAtStart() && !isNarrowScreen());
let peerChat = $state.raw<PeerNotebookChat | null>(null);

export function isNotebookChatOpen(): boolean {
	return panelOpen;
}

export function setNotebookChatOpen(open: boolean): void {
	if (open === panelOpen) return;
	panelOpen = open;
	if (isNarrowScreen()) return;
	try {
		persistItem(OPEN_KEY, String(open));
	} catch {
		// a convenience only
	}
}

/** The open notebook's chat when the notebook is on another computer. */
export function getOpenPeerChat(): PeerNotebookChat | null {
	return peerChat;
}

export function setOpenPeerChat(chat: PeerNotebookChat | null): void {
	peerChat = chat;
}

/** The notebook the tab shows a chat for; undefined in Trash, or with none open. */
export function shownNotebookId(): string | undefined {
	return isTrashShown() ? undefined : getOpenNotebook()?.notebook.id;
}

/** The last answer in the shown notebook's chat, or '' without one. */
export async function lastNotebookAnswer(): Promise<string> {
	const id = shownNotebookId();
	if (!id) return '';
	// The panel loads the chat, and may have been hidden since the start.
	if (!peerChat) await loadNotebookChat(id);
	const { messages } = peerChat?.view ?? getNotebookChat(id);
	return messages.findLast((m) => m.role === 'assistant')?.content.trim() ?? '';
}
