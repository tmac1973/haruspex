/**
 * Follow core's `codeSessionTurn` events: a turn runs in a Code session that
 * is open here. One that another page sent is shown as it runs
 * (`followTurn.ts`). One that no page sent (the turn that tells the session a
 * watched background command has ended, `code::notice`) an idle session
 * follows as its own turn, and saves as it saves its own. A session that
 * missed the start reads its thread again when the turn is in it. Its own
 * module, as `titleWatch.ts` is.
 */
import type { ChatMessage } from '#lib/api.ts';
import type { loadCodeSession } from '#lib/code/db.ts';
import {
	registerCoreEventListener,
	registerResyncListener
} from '#lib/stores/coreEventBridge.svelte.ts';
import {
	followRunning,
	followTurn,
	readSaved,
	type SavedThreadHost
} from '#lib/stores/code/followTurn.ts';
import { getOpenSessions } from '#lib/stores/code/registry.svelte.ts';
import { catchUp } from '#lib/stores/code/sync.ts';
import { runSessionTurn } from '#lib/stores/code/turnDriver.ts';
import type { CodeSessionHost } from '#lib/stores/code/types.ts';

/** How a turn core started is run: `runSessionTurn` with `attach`. */
type Attach = (
	host: CodeSessionHost,
	opening: ChatMessage,
	opts: { attach: string }
) => Promise<boolean>;

/** What of a session a turn started elsewhere touches. */
export type NoticeTurnHost = SavedThreadHost &
	Pick<CodeSessionHost, 'busy' | 'coreTurn' | 'runningTurn' | 'flushWatchNotifications'>;

/**
 * Turn `turnId` runs in `host`: follow it, unless the page has a turn of its
 * own. `opening` is the message core opened it with when no page sent it.
 */
export function noteTurnStarted(
	host: NoticeTurnHost,
	turnId: string,
	opening: string | null | undefined,
	attach: Attach = runSessionTurn,
	follow: (host: CodeSessionHost, turnId: string) => Promise<void> = followTurn
): void {
	if (host.closed) return;
	host.runningTurn = turnId;
	if (host.busy) return;
	if (!opening) {
		void follow(host as CodeSessionHost, turnId);
		return;
	}
	host.coreTurn = turnId;
	void attach(host as CodeSessionHost, { role: 'user', content: opening }, { attach: turnId });
}

/**
 * Turn `turnId` has ended and is in the saved thread. A session that ran or
 * followed it has it already; one that didn't reads the thread again. A
 * session running a turn keeps it.
 */
export async function noteTurnFinished(
	host: NoticeTurnHost,
	turnId: string,
	load?: typeof loadCodeSession
): Promise<void> {
	if (host.closed) return;
	if (host.runningTurn === turnId) host.runningTurn = null;
	if (host.busy || host.coreTurn === turnId) return;
	await readSaved(host, load);
	void host.flushWatchNotifications();
}

/** Events were dropped: a turn may have started or ended in `host` meanwhile. */
async function catchUpAfterGap(host: CodeSessionHost): Promise<void> {
	await followRunning(host);
	if (!host.busy && !host.closed) await catchUp(host);
}

/** Start following; returns the function that stops. */
export function watchCoreNoticeTurns(): () => void {
	const stopEvents = registerCoreEventListener((event) => {
		if (event.type !== 'codeSessionTurn') return;
		const session = getOpenSessions().find((s) => s.id === event.session_id);
		if (!session) return;
		if (event.finished) void noteTurnFinished(session, event.turn_id);
		else noteTurnStarted(session, event.turn_id, event.opening);
	});
	const stopResyncs = registerResyncListener(() => {
		for (const session of getOpenSessions()) void catchUpAfterGap(session);
	});
	return () => {
		stopEvents();
		stopResyncs();
	};
}
