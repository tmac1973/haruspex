/** What a `notebook:` link does when clicked: show the Notebooks tab on it. */
import { setNotebookChatOpen } from '#lib/notebooks/chatPanel.svelte.ts';
import { setActiveTab } from '#lib/stores/activeTab.svelte.ts';
import { openNotebook } from '#lib/stores/notebooks.svelte.ts';
import { isNarrowScreen } from '#lib/utils/narrowScreen.ts';

export async function openNotebookLink(id: string, cardId?: string): Promise<void> {
	setActiveTab('notebooks');
	// A notebook's agent links to its cards, and on a phone its chat covers them.
	if (isNarrowScreen()) setNotebookChatOpen(false);
	await openNotebook(id, cardId);
}
