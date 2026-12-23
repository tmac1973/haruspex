/**
 * Keep an open Code session together with what another page saves in it. The
 * same session can be open in the desktop app and in a browser; each save
 * names the version it is based on (`updated_at`), and one based on an older
 * version is merged with what is stored, not written over it.
 */
import type { ChatMessage } from '#lib/api.ts';
import { listCodeSessions, loadCodeSession } from '#lib/code/db.ts';
import { mergeThreads } from '#lib/code/mergeThreads.ts';
import { decodeCodeSession, type CodeSessionState } from '#lib/code/session.ts';
import { logDebug } from '#lib/debugLog.ts';
import { errMessage } from '#lib/utils/error.ts';
import type { CodeSessionHost } from '#lib/stores/code/types.ts';

/** The stored thread this page's is based on, and its version. */
export interface SyncedThread {
	version: number;
	state: CodeSessionState;
}

export const MERGED_NOTICE = 'This session has new turns from another window or browser.';

function emptyThread(): CodeSessionState {
	return {
		messages: [],
		messageSteps: {},
		messageStats: {},
		messageStops: {},
		messageHistorySent: {}
	};
}

/** What a stored `thread` at `version` gives a session to start from. */
export function syncedFrom(version: number, thread: CodeSessionState | null): SyncedThread {
	return { version, state: thread ?? emptyThread() };
}

/** Whether a turn holds the thread: it saves, and merges, when it ends. */
export function turnHoldsThread(host: CodeSessionHost): boolean {
	return host.turnDone !== null && host.abortController !== null;
}

/**
 * Take what another page saved into this session's thread. `opening` is the
 * message of a turn about to start, which stays last. False when a turn
 * began meanwhile and nothing was taken.
 */
export async function mergeStored(
	host: CodeSessionHost,
	opening: ChatMessage | null = null
): Promise<boolean> {
	const row = await loadCodeSession(host.id);
	if (!opening && turnHoldsThread(host)) return false;
	const stored = syncedFrom(row.updated_at, decodeCodeSession(row.thread));
	const local = host.snapshot();
	const last = opening ? host.messages[host.messages.length - 1] : null;
	if (last) local.messages = local.messages.slice(0, -1);
	const { state, gained, movedTo } = mergeThreads(host.synced.state, local, stored.state);
	host.synced = stored;
	host.messages = last ? [...state.messages, last] : state.messages;
	host.messageSteps = state.messageSteps;
	host.messageStats = state.messageStats;
	host.messageStops = state.messageStops;
	host.messageHistorySent = state.messageHistorySent;
	host.compaction = state.compaction ?? null;
	host.totals = state.usage ?? host.totals;
	host.fileNotes = host.fileNotes.flatMap((n) => {
		const at = movedTo(n.at);
		return at === null ? [] : [{ ...n, at }];
	});
	if (gained) {
		host.usage = null;
		host.contextNotice = MERGED_NOTICE;
	}
	return true;
}

/**
 * Before a turn: take what another page saved since, so the model is sent
 * it. A check that fails doesn't stop the turn; its save is merged at the end.
 */
export async function catchUp(host: CodeSessionHost, opening: ChatMessage): Promise<void> {
	try {
		const row = (await listCodeSessions())?.find((s) => s.id === host.id);
		if (row && row.updated_at > host.synced.version) await mergeStored(host, opening);
	} catch (e) {
		logDebug('code', 'checking for another page’s turns failed', {
			id: host.id,
			error: errMessage(e)
		});
	}
}
