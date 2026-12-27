/** A notebook chat's thread, as its panel shows it. */
import type { ChatMessage } from '#lib/api.ts';

export interface NotebookChatMessage {
	role: 'user' | 'assistant';
	content: string;
	/** Sent into the running turn, which has not taken it yet. */
	waiting?: boolean;
	/** Said aloud in a conversation. Known only while it waits. */
	spoken?: boolean;
}

/** The user and assistant turns of a stored conversation, as the panel shows them. */
export function visibleMessages(messages: ChatMessage[]): NotebookChatMessage[] {
	const out: NotebookChatMessage[] = [];
	for (const m of messages) {
		if ((m.role === 'user' || m.role === 'assistant') && typeof m.content === 'string') {
			if (m.content.trim()) out.push({ role: m.role, content: m.content });
		}
	}
	return out;
}

export const isWaiting = (m: NotebookChatMessage): boolean => m.waiting === true;

/**
 * The thread once the turn took the next `count` waiting messages, oldest
 * first. Core has saved them. `said` is what they say, when core tells:
 * another page may have sent some of them.
 */
export function withTaken(
	messages: NotebookChatMessage[],
	count: number,
	said?: string[]
): NotebookChatMessage[] {
	const waiting = messages.filter(isWaiting);
	const others: NotebookChatMessage[] = [];
	const taken = said
		? said.flatMap((content) => {
				const mine = waiting.findIndex((m) => m.content === content);
				if (mine >= 0) return waiting.splice(mine, 1);
				others.push({ role: 'user', content });
				return [];
			})
		: waiting.slice(0, count);
	const shown = messages.map((m) => (taken.includes(m) ? { role: m.role, content: m.content } : m));
	return [...shown, ...others];
}
