/**
 * Follow core's `codeSessionTurn` events: a turn no page started runs in a
 * Code session (on the server, the one that tells it a watched background
 * command has ended, `code::notice`). An open session shows it running,
 * so a message steers it and Stop stops it, and reads its thread again when
 * core has saved the turn into it. Its own module, as `titleWatch.ts` is.
 */
import { decodeCodeSession } from '#lib/code/session.ts';
import { loadCodeSession } from '#lib/code/db.ts';
import { registerCoreEventListener } from '#lib/stores/coreEventBridge.svelte.ts';
import { getOpenSessions } from '#lib/stores/code/registry.svelte.ts';
import type { CodeSessionHost } from '#lib/stores/code/types.ts';
import { errMessage } from '#lib/utils/error.ts';

/** What of a session a turn core started touches. */
export type NoticeTurnHost = Pick<
	CodeSessionHost,
	| 'id'
	| 'busy'
	| 'closed'
	| 'status'
	| 'coreTurnLive'
	| 'externalTurn'
	| 'messages'
	| 'messageSteps'
	| 'messageStats'
	| 'messageStops'
	| 'messageHistorySent'
	| 'compaction'
	| 'totals'
	| 'flushWatchNotifications'
>;

/** Core started turn `turnId` in `host`: show it running, unless the page has its own. */
export function noteTurnStarted(host: NoticeTurnHost, turnId: string): void {
	if (host.closed || host.busy) return;
	host.externalTurn = turnId;
	host.status = 'running';
	host.coreTurnLive = true;
}

/**
 * Core's turn `turnId` has ended and is in the saved thread: read it again.
 * A session running a turn of its own keeps it, and saves over it.
 */
export async function noteTurnFinished(
	host: NoticeTurnHost,
	turnId: string,
	load: (id: string) => Promise<{ thread: string | null }> = loadCodeSession
): Promise<void> {
	if (host.closed) return;
	const ours = host.externalTurn === turnId;
	if (!ours && host.busy) return;
	try {
		const thread = decodeCodeSession((await load(host.id)).thread);
		if (thread && !host.closed) {
			host.messages = thread.messages;
			host.messageSteps = thread.messageSteps;
			host.messageStats = thread.messageStats;
			host.messageStops = thread.messageStops;
			host.messageHistorySent = thread.messageHistorySent;
			host.compaction = thread.compaction ?? null;
			host.totals = thread.usage ?? host.totals;
		}
	} catch (e) {
		console.warn('code: could not read the session again:', errMessage(e));
	}
	if (ours) {
		host.externalTurn = null;
		host.status = 'idle';
		host.coreTurnLive = false;
	}
	void host.flushWatchNotifications();
}

/** Start following; returns the function that stops. */
export function watchCoreNoticeTurns(): () => void {
	return registerCoreEventListener((event) => {
		if (event.type !== 'codeSessionTurn') return;
		const session = getOpenSessions().find((s) => s.id === event.session_id);
		if (!session) return;
		if (event.finished) void noteTurnFinished(session, event.turn_id);
		else noteTurnStarted(session, event.turn_id);
	});
}
