/**
 * Keep an open Code session together with what another page saves in it. The
 * same session can be open in the desktop app and in a browser; each save
 * names the version it is based on (`updated_at`), and one based on an older
 * version is merged with what is stored, not written over it.
 */
import type { ChatMessage } from '#lib/api.ts';
import { listCodeSessions, loadCodeSession, type CodeSessionRecord } from '#lib/code/db.ts';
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

/** Show `thread` in the session, in place of what it held. */
export function showThread(
	host: Pick<
		CodeSessionHost,
		| 'messages'
		| 'messageSteps'
		| 'messageStats'
		| 'messageStops'
		| 'messageHistorySent'
		| 'compaction'
		| 'totals'
	>,
	thread: CodeSessionState
): void {
	host.messages = thread.messages;
	host.messageSteps = thread.messageSteps;
	host.messageStats = thread.messageStats;
	host.messageStops = thread.messageStops;
	host.messageHistorySent = thread.messageHistorySent;
	host.compaction = thread.compaction ?? null;
	host.totals = thread.usage ?? host.totals;
}

/** Whether a turn holds the thread: it saves, and merges, when it ends. */
export function turnHoldsThread(host: CodeSessionHost): boolean {
	return host.turnDone !== null && host.abortController !== null;
}

/**
 * Merge the stored `row` into this session's thread. `opening` is the message
 * of a turn about to start, which stays last. True when the row had messages
 * this thread lacked.
 */
export function mergeRow(
	host: CodeSessionHost,
	row: Pick<CodeSessionRecord, 'thread' | 'updated_at'>,
	opening: ChatMessage | null = null
): boolean {
	const stored = syncedFrom(row.updated_at, decodeCodeSession(row.thread));
	const local = host.snapshot();
	const last = opening ? host.messages[host.messages.length - 1] : null;
	if (last) local.messages = local.messages.slice(0, -1);
	const { state, gained, movedTo } = mergeThreads(host.synced.state, local, stored.state);
	host.synced = stored;
	showThread(host, last ? { ...state, messages: [...state.messages, last] } : state);
	host.fileNotes = host.fileNotes.flatMap((n) => {
		const at = movedTo(n.at);
		return at === null ? [] : [{ ...n, at }];
	});
	return gained;
}

/**
 * Take what another page saved into this session's thread, before a turn that
 * opens with `opening` or between two. False when a turn began meanwhile and
 * nothing was taken.
 */
export async function mergeStored(
	host: CodeSessionHost,
	opening: ChatMessage | null = null
): Promise<boolean> {
	const row = await loadCodeSession(host.id);
	if (!opening && turnHoldsThread(host)) return false;
	if (mergeRow(host, row, opening)) {
		host.usage = null;
		host.contextNotice = MERGED_NOTICE;
	}
	return true;
}

/**
 * Take what another page saved since. Before a turn, which opens with
 * `opening`, so the model is sent it: a check that fails doesn't stop the
 * turn, and its save is merged at the end.
 */
export async function catchUp(
	host: CodeSessionHost,
	opening: ChatMessage | null = null
): Promise<void> {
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
