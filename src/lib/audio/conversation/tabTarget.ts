import { openChatTarget } from '#lib/audio/conversation/chatTarget.ts';
import { codeTarget } from '#lib/audio/conversation/codeTarget.ts';
import { notebookTarget } from '#lib/audio/conversation/notebookTarget.ts';
import { shellTarget } from '#lib/audio/conversation/shellTarget.ts';
import { ELSEWHERE, type ConversationTarget } from '#lib/audio/conversation/target.ts';
import { getOpenPeerChat, shownNotebookId } from '#lib/notebooks/chatPanel.svelte.ts';
import { getActiveChatSource } from '#lib/stores/activeChatSource.svelte.ts';
import type { ActiveTab } from '#lib/stores/activeTab.svelte.ts';
import { getActiveView } from '#lib/stores/code.svelte.ts';
import { getActiveShellSession } from '#lib/stores/shell.svelte.ts';

/** What a conversation started in `tab` talks to, or why there is none, for the user. */
export function tabTarget(tab: ActiveTab): (() => ConversationTarget) | string {
	switch (tab) {
		case 'chat':
			return getActiveChatSource().peer ? ELSEWHERE : openChatTarget;
		case 'code': {
			const view = getActiveView();
			if (!view) return 'Open a Code session to talk to it';
			return view.peer ? ELSEWHERE : () => codeTarget(view.id);
		}
		case 'shell': {
			const session = getActiveShellSession();
			return session ? () => shellTarget(session.id) : 'Open a shell to talk to its assistant';
		}
		case 'notebooks': {
			const id = shownNotebookId();
			if (!id) return 'Open a notebook to talk to its agent';
			return getOpenPeerChat() ? ELSEWHERE : () => notebookTarget(id);
		}
		default:
			return 'No chat to talk to here';
	}
}
