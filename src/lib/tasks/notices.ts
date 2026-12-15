/**
 * When a background task ends, the Chat conversation or Code session that
 * started it gets a follow-up turn saying how it went. Core gives that turn
 * itself, on the desktop and on the server (`host_tools::task_notices`):
 * the notice waits in the registry until core has saved the turn into the
 * chat or session, and the turn reaches every open page as any other turn
 * does. No window or browser takes it, so none misses it and none gets it
 * twice.
 *
 * Each owner may register a handler here, to be told when one of its tasks
 * ends (the Chat store's toast).
 *
 * Deliberately free of store imports, like `#lib/shell/backgroundWatch.ts`,
 * so the stores can import it.
 */
import type { BackgroundTask } from '#lib/tasks/types.ts';

/** Told an owner's task ended; the task comes too, for what to call it. */
type Handler = (owner: string, task?: BackgroundTask) => void;

const handlers = new Map<string, Handler>();

/** The owner string a tool records for its turn: its Code session, or its chat. */
export function taskOwner(ctx: { conversationId?: string; codeSessionId?: string }): string {
	if (ctx.codeSessionId) return `code:${ctx.codeSessionId}`;
	if (ctx.conversationId) return `chat:${ctx.conversationId}`;
	return '';
}

/** A handler for an owner's notices; returns its unregister. */
export function setTaskHandler(owner: string, fn: Handler): () => void {
	handlers.set(owner, fn);
	return () => {
		if (handlers.get(owner) === fn) handlers.delete(owner);
	};
}

/** Every chat owner (`chat:…`) is handled by the one Chat store. */
export function setChatTaskHandler(fn: Handler): () => void {
	return setTaskHandler('chat:*', fn);
}

/** A task ended: tell its owner, if it is here to hear. */
export function noteEnded(t: BackgroundTask): void {
	if (!t.owner || t.noticeDelivered) return;
	const handler =
		handlers.get(t.owner) ?? (t.owner.startsWith('chat:') ? handlers.get('chat:*') : undefined);
	handler?.(t.owner, t);
}

export function _resetForTests(): void {
	handlers.clear();
}
