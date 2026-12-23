/** The turns this window follows, by chat, each until all it leaves is saved. */
import { endStoppedTurn } from '#lib/stores/chat/coreTurnAwait.ts';

const turns = new Map<string, Promise<void>>();

/** Note `turn` as the chat's until it settles. */
export function trackTurn(conversationId: string, turn: Promise<void>): Promise<void> {
	const tracked = turn.finally(() => {
		if (turns.get(conversationId) === tracked) turns.delete(conversationId);
	});
	turns.set(conversationId, tracked);
	return tracked;
}

/** Whether a turn of the chat, stopped or not, is still being wound up here. */
export function hasTurn(conversationId: string): boolean {
	return turns.has(conversationId);
}

/**
 * Before the chat goes on after Stop: end the stopped turn here without
 * waiting for core to finish it (a tool can take long), and wait until what
 * it wrote is saved, so it comes before whatever follows.
 */
export async function leaveStoppedTurn(conversationId: string): Promise<void> {
	endStoppedTurn(conversationId);
	await turns.get(conversationId);
}
