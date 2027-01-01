import { callRpc } from '#lib/ipc/transport.ts';

interface Write {
	data: string;
	done: Promise<void>;
}

/** The last write of each terminal that isn't answered yet. */
const last = new Map<number, Write>();
/** The write of each terminal that waits for the one before it. */
const waiting = new Map<number, Write>();

/**
 * Type `data` into terminal `sessionId`, after all that was typed before it.
 * In a browser a write is a request, and of two on their way at once the
 * second can arrive first. So they go one at a time, and what is typed while
 * one is on its way goes together in the next.
 */
export function writeToPty(sessionId: number, data: string): Promise<void> {
	const joined = waiting.get(sessionId);
	if (joined) {
		joined.data += data;
		return joined.done;
	}
	const before = last.get(sessionId);
	const write: Write = { data, done: Promise.resolve() };
	const send = () => {
		if (waiting.get(sessionId) === write) waiting.delete(sessionId);
		return callRpc<void>('shell_write', { sessionId, data: write.data });
	};
	// One that failed is its caller's to report: what comes after still goes.
	write.done = before ? before.done.then(send, send) : send();
	if (before) waiting.set(sessionId, write);
	last.set(sessionId, write);
	const answered = () => {
		if (last.get(sessionId) === write) last.delete(sessionId);
	};
	void write.done.then(answered, answered);
	return write.done;
}
