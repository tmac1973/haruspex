import type { ConversationTarget } from '#lib/audio/conversation/target.ts';
import { closeRemoteChat } from '#lib/peers/remoteChat.svelte.ts';
import { setActiveTab } from '#lib/stores/activeTab.svelte.ts';
import {
	cancelGeneration,
	createConversation,
	getActiveConversationId,
	getConversations,
	getRun,
	resolveCheckpoint,
	sendMessageTo,
	setActiveConversation
} from '#lib/stores/chat/index.ts';
import { closeSettings } from '#lib/stores/settingsNav.svelte.ts';

/** The chat `id` on this computer. */
export function chatTarget(id: string): ConversationTarget {
	const chat = () => getConversations().find((c) => c.id === id);
	return {
		surface: 'chat',
		key: id,
		sessionId: () => id,
		label: () => chat()?.title ?? 'Chat',
		busy: () => getRun(id).busy,
		spoken: () => getRun(id).spoken,
		aloud: () => getRun(id).aloud,
		blocked: () => null,
		send: (text, interrupts) =>
			sendMessageTo(id, text, [], undefined, { spoken: true, interrupts }),
		cancel: () => cancelGeneration(id),
		checkpoint: () => getRun(id).checkpoint,
		resolveCheckpoint: (decision) => void resolveCheckpoint(decision, id),
		show: () => {
			closeSettings();
			setActiveTab('chat');
			closeRemoteChat();
			void setActiveConversation(id);
		},
		closed: () => chat() === undefined
	};
}

/** The chat on screen, or a new one when none is. */
export function openChatTarget(): ConversationTarget {
	return chatTarget(getActiveConversationId() ?? createConversation());
}
