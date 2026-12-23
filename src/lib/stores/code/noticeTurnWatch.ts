/**
 * Follow core's `codeSessionTurn` events: a turn no page started runs in a
 * Code session (on the server, the one that tells it a watched background
 * command has ended, `code::notice`). An open, idle session follows it as
 * its own turn (`attachCoreCodeTurn`): its text streams, its steps show,
 * a message steers it and Stop stops it, and the session saves it as it
 * saves its own. One that missed the start reads its thread again when core
 * has saved the turn into it. Its own module, as `titleWatch.ts` is.
 */
import type { ChatMessage } from '#lib/api.ts';
import { decodeCodeSession } from '#lib/code/session.ts';
import { loadCodeSession } from '#lib/code/db.ts';
import { registerCoreEventListener } from '#lib/stores/coreEventBridge.svelte.ts';
import { getOpenSessions } from '#lib/stores/code/registry.svelte.ts';
import { syncedFrom } from '#lib/stores/code/sync.ts';
import { runSessionTurn } from '#lib/stores/code/turnDriver.ts';
import type { CodeSessionHost } from '#lib/stores/code/types.ts';
import { errMessage } from '#lib/utils/error.ts';

/** How a followed turn is run: `runSessionTurn` with `attach`. */
type Follow = (
	host: CodeSessionHost,
	opening: ChatMessage,
	opts: { attach: string }
) => Promise<boolean>;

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
	| 'synced'
	| 'flushWatchNotifications'
>;

/**
 * Core started turn `turnId` in `host`, opening with `opening`: follow it,
 * unless the page has a turn of its own.
 */
export function noteTurnStarted(
	host: NoticeTurnHost,
	turnId: string,
	opening: string | null | undefined,
	follow: Follow = runSessionTurn
): void {
	if (host.closed || host.busy || !opening) return;
	host.externalTurn = turnId;
	void follow(host as CodeSessionHost, { role: 'user', content: opening }, { attach: turnId });
}

/**
 * Core's turn `turnId` has ended and is in the saved thread. A session that
 * followed it has it already, and saves its own copy, with its steps; one
 * that didn't reads the thread again. A session running a turn of its own
 * keeps it.
 */
export async function noteTurnFinished(
	host: NoticeTurnHost,
	turnId: string,
	load: (id: string) => Promise<{ thread: string | null; updated_at: number }> = loadCodeSession
): Promise<void> {
	if (host.closed) return;
	if (host.externalTurn === turnId) {
		host.externalTurn = null;
		return;
	}
	if (host.busy) return;
	try {
		const row = await load(host.id);
		const thread = decodeCodeSession(row.thread);
		if (thread && !host.closed) {
			host.synced = syncedFrom(row.updated_at, thread);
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
	void host.flushWatchNotifications();
}

/** Start following; returns the function that stops. */
export function watchCoreNoticeTurns(): () => void {
	return registerCoreEventListener((event) => {
		if (event.type !== 'codeSessionTurn') return;
		const session = getOpenSessions().find((s) => s.id === event.session_id);
		if (!session) return;
		if (event.finished) void noteTurnFinished(session, event.turn_id);
		else noteTurnStarted(session, event.turn_id, event.opening);
	});
}
