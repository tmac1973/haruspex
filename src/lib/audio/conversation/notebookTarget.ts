import type { ConversationTarget } from '#lib/audio/conversation/target.ts';
import { setNotebookChatOpen, shownNotebookId } from '#lib/notebooks/chatPanel.svelte.ts';
import {
	getNotebookChat,
	resolveNotebookCheckpoint,
	steerNotebookChat,
	stopNotebookChat
} from '#lib/notebooks/notebookChat.svelte.ts';
import { setActiveTab } from '#lib/stores/activeTab.svelte.ts';
import {
	getNotebookList,
	isNotebookListLoaded,
	openNotebook
} from '#lib/stores/notebooks.svelte.ts';
import { closeSettings } from '#lib/stores/settingsNav.svelte.ts';

/** The chat of the notebook `id` on this computer. */
export function notebookTarget(id: string): ConversationTarget {
	const notebook = () => getNotebookList().find((n) => n.id === id);
	return {
		surface: 'notebook',
		key: id,
		sessionId: () => `notebook-${id}`,
		label: () => notebook()?.title ?? 'Notebook',
		busy: () => getNotebookChat(id).busy,
		spoken: () => getNotebookChat(id).spoken,
		aloud: () => getNotebookChat(id).aloud,
		blocked: () => null,
		send: (text, interrupts) => steerNotebookChat(id, text, { spoken: true, interrupts }),
		cancel: () => stopNotebookChat(id),
		checkpoint: () => getNotebookChat(id).checkpoint,
		resolveCheckpoint: (decision) => resolveNotebookCheckpoint(id, decision),
		show: () => {
			closeSettings();
			setActiveTab('notebooks');
			setNotebookChatOpen(true);
			if (shownNotebookId() !== id) void openNotebook(id);
		},
		// In Trash, or deleted.
		closed: () => isNotebookListLoaded() && notebook() === undefined
	};
}
