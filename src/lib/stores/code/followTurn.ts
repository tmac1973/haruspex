/**
 * Show a turn that another page runs in an open Code session: the desktop's
 * window follows one sent from a browser, a browser one sent from the
 * desktop, and a page opened mid-turn the turn it left. Its text streams, its
 * steps show, a message steers it and Stop stops it, as in the page that sent
 * it. That page saves the turn, and this one reads the saved thread once the
 * turn is in it. When that page is gone, core saves what it kept of the turn
 * (`code::live`), and this one adds what only a page has.
 */
import type { ChatMessage, Usage } from '#lib/api.ts';
import { messageText } from '#lib/api.ts';
import { decodeAgentBranch, loadCodeSession, type CodeSessionRecord } from '#lib/code/db.ts';
import { mergeThreads } from '#lib/code/mergeThreads.ts';
import { cutThread } from '#lib/code/rewind.ts';
import { decodeCodeSession } from '#lib/code/session.ts';
import { logDebug } from '#lib/debugLog.ts';
import type { CodeTurnLive } from '#lib/ipc/gen/CodeTurnLive.ts';
import { rpc } from '#lib/ipc/rpc.ts';
import { registerCoreEventListener } from '#lib/stores/coreEventBridge.svelte.ts';
import { deserializeMessageContent } from '#lib/stores/db.ts';
import { attachCoreCodeTurn, type CoreCodeTurnHooks } from '#lib/stores/code/coreDriver.ts';
import { leaveSteering } from '#lib/stores/code/steering.ts';
import { mergeRow, showThread, syncedFrom } from '#lib/stores/code/sync.ts';
import type { TurnTracking } from '#lib/stores/code/turnCallbacks.ts';
import { clearLive, coreTurnAdmitted } from '#lib/stores/code/turnDriver.ts';
import { commitTurnResult } from '#lib/stores/code/turnResult.ts';
import { waitAtMost, type CodeSessionHost } from '#lib/stores/code/types.ts';
import { errMessage } from '#lib/utils/error.ts';

/** How long to wait for core to say the turn is saved; it gives the page that sent it 5 s. */
const SAVED_WAIT_MS = 8_000;

/**
 * Resolves when core says turn `turnId` is in the session's saved thread, or
 * that another turn has taken its place: core says no more of it then.
 */
function savedTurn(sessionId: string, turnId: string): { done: Promise<void>; stop: () => void } {
	let stop = () => {};
	const done = new Promise<void>((resolve) => {
		stop = registerCoreEventListener((event) => {
			if (event.type !== 'codeSessionTurn' || event.session_id !== sessionId) return;
			if (event.finished === (event.turn_id === turnId)) resolve();
		});
	});
	return { done, stop };
}

/**
 * Where the turn begins in `messages`: at its opening when they have it, else
 * after them. It opened as message `at` of the thread of the page that sent
 * it, which may not have had them all.
 */
function openingAt(messages: ChatMessage[], opening: ChatMessage, at: number | null): number {
	const text = messageText(opening.content);
	const held = messages.findLastIndex(
		(m, i) => i >= (at ?? 0) && m.role === 'user' && messageText(m.content) === text
	);
	return held >= 0 ? held : messages.length;
}

/**
 * Show the session as it was when the turn began, and the message it opened
 * with. Resolves to that message's place.
 */
async function openTurn(host: CodeSessionHost, live: CodeTurnLive): Promise<number> {
	mergeRow(host, await loadCodeSession(host.id));
	const opening: ChatMessage = {
		role: 'user',
		content: deserializeMessageContent(live.opening)
	};
	showThread(host, cutThread(host.snapshot(), openingAt(host.messages, opening, live.at)));
	host.messages = [...host.messages, opening];
	host.usage = null;
	return host.messages.length - 1;
}

/** What another page's turn told the agent is told: the next turn doesn't say it again. */
function noteTold(
	host: Pick<CodeSessionHost, 'noticesSince' | 'branchSeenByAgent'>,
	row: Pick<CodeSessionRecord, 'notices_seen_at' | 'agent_branch'>
): void {
	host.noticesSince = Math.max(host.noticesSince, row.notices_seen_at ?? 0);
	host.branchSeenByAgent = decodeAgentBranch(row.agent_branch) ?? host.branchSeenByAgent;
}

/**
 * Show the saved thread, now that core says the turn that opened as message
 * `openedAt` here is in it. Without the page that sent it, the thread has no
 * diff cards of its last steps, nor the text of an answer that was stopped:
 * save those from here.
 */
async function takeSaved(host: CodeSessionHost, openedAt: number): Promise<void> {
	const row = await loadCodeSession(host.id);
	const stored = decodeCodeSession(row.thread);
	if (!stored || host.closed) return;
	noteTold(host, row);
	const shown = host.snapshot();
	const last = shown.messages.length - 1;
	const { state, movedTo } = mergeThreads(host.synced.state, shown, stored);
	host.synced = syncedFrom(row.updated_at, stored);
	host.fileNotes = host.fileNotes.flatMap((n) => {
		const at = movedTo(n.at);
		return at === null ? [] : [{ ...n, at }];
	});
	const end = movedTo(last) ?? last;
	const whole =
		state.messages.length === stored.messages.length &&
		(!shown.messageSteps[last] || !!stored.messageSteps[end]);
	if (whole) {
		showThread(host, stored);
		return;
	}
	// The steps that page saved as it went are among those shown at the end.
	for (let i = movedTo(openedAt) ?? end; i < end; i++) delete state.messageSteps[i];
	showThread(host, { ...state, usage: stored.usage });
	host.followed = false;
	host.abortController = null;
	await host.persist();
}

/** What of a session `readSaved` changes. */
export type SavedThreadHost = Pick<
	CodeSessionHost,
	| 'id'
	| 'closed'
	| 'synced'
	| 'messages'
	| 'messageSteps'
	| 'messageStats'
	| 'messageStops'
	| 'messageHistorySent'
	| 'compaction'
	| 'totals'
	| 'fileNotes'
	| 'noticesSince'
	| 'branchSeenByAgent'
>;

type SavedThread = Pick<
	CodeSessionRecord,
	'thread' | 'updated_at' | 'notices_seen_at' | 'agent_branch'
>;

/** Read the session's thread again, once another page or core has saved it. */
export async function readSaved(
	host: SavedThreadHost,
	load: (id: string) => Promise<SavedThread> = loadCodeSession
): Promise<void> {
	try {
		const row = await load(host.id);
		const thread = decodeCodeSession(row.thread);
		if (!thread || host.closed) return;
		host.synced = syncedFrom(row.updated_at, thread);
		showThread(host, thread);
		host.fileNotes = host.fileNotes.map((n) => ({
			...n,
			at: Math.min(n.at, thread.messages.length)
		}));
		noteTold(host, row);
	} catch (e) {
		console.warn('code: could not read the session again:', errMessage(e));
	}
}

/** What the session does as a turn of another page's runs: it shows it, and saves nothing. */
function followHooks(host: CodeSessionHost, tracking: TurnTracking): CoreCodeTurnHooks {
	// The saved totals have the calls made before this page came to the turn.
	let counts = false;
	return {
		onCompacting: () => {},
		onCompacted: () => {},
		onAdmitted: () => coreTurnAdmitted(host),
		onCheckpoint: () => {},
		onCallStats: (stats) => (tracking.lastCallStats = stats),
		onUsage: (usage: Usage, contextSize: number) => {
			host.usage = {
				promptTokens: usage.prompt_tokens,
				completionTokens: usage.completion_tokens,
				contextSize
			};
			if (counts) host.countCall(usage);
		},
		onCaughtUp: () => (counts = true)
	};
}

async function follow(host: CodeSessionHost, turnId: string): Promise<void> {
	const abort = new AbortController();
	host.abortController = abort;
	host.lastError = null;
	host.contextNotice = null;
	clearLive(host);
	const tracking: TurnTracking = {
		admitted: false,
		pushed: false,
		toldWaiting: false,
		lastCallStats: null
	};
	const saved = savedTurn(host.id, turnId);
	const startedAt = Date.now();
	let openedAt = -1;
	try {
		await host.saving;
		const result = await attachCoreCodeTurn(
			host,
			abort.signal,
			turnId,
			followHooks(host, tracking),
			tracking,
			async (live) => {
				openedAt = await openTurn(host, live);
			}
		);
		host.coreTurnLive = false;
		if (host.closed) return;
		if (openedAt < 0) {
			// It had ended: core's word that it is saved may have come, or is to come.
			host.coreTurn = null;
			if (host.runningTurn === turnId) host.runningTurn = null;
			return await readSaved(host);
		}
		commitTurnResult(host, result, tracking.lastCallStats, startedAt);
		clearLive(host);
		// The turn that took its place comes next, and is saved with it.
		if (result.replaced) return;
		const cut = new Promise<void>((resolve) => (host.cutCleanup = resolve));
		await waitAtMost(saved.done, SAVED_WAIT_MS, cut);
		if (!host.closed) await takeSaved(host, openedAt);
	} finally {
		saved.stop();
	}
}

/** Follow turn `turnId`, which another page runs in the session, until it is saved. */
export function followTurn(host: CodeSessionHost, turnId: string): Promise<void> {
	if (host.busy || host.closed) return Promise.resolve();
	host.coreTurn = turnId;
	host.followed = true;
	host.status = 'running';
	const done = follow(host, turnId)
		.catch((e: unknown) => {
			logDebug('code', 'following a turn failed', { id: host.id, error: errMessage(e) });
		})
		.finally(() => {
			host.coreTurnLive = false;
			host.abortController = null;
			host.cutCleanup = null;
			host.followed = false;
			host.status = 'idle';
			host.turnDone = null;
			if (host.closed) return;
			// Typed after the turn's end: no turn is there to take it.
			leaveSteering(host, host.steering);
			host.steering = [];
			host.checkpointGate.cancel();
			void host.refreshGit();
			void host.refreshBackground();
			host.sendUnheard();
			queueMicrotask(() => void host.flushWatchNotifications());
		});
	host.turnDone = done;
	return done;
}

/** Follow the turn another page has started since this one's began. False when there is none. */
export function followNext(host: CodeSessionHost): boolean {
	const next = host.runningTurn;
	if (!next || next === host.coreTurn || host.busy || host.closed) return false;
	void followTurn(host, next);
	return true;
}

/**
 * Follow the turn that runs in the session, when one does: it was started
 * before this page opened the session, or while the page heard nothing. The
 * notices that wait for a turn of their own wait for the answer.
 */
export async function followRunning(host: CodeSessionHost): Promise<void> {
	if (host.busy || host.closed || host.flushing) return;
	host.flushing = true;
	let live: CodeTurnLive | null = null;
	try {
		live = await rpc.code_turn_live({ sessionId: host.id });
	} catch (e) {
		logDebug('code', 'asking for a running turn failed', { id: host.id, error: errMessage(e) });
	} finally {
		host.flushing = false;
	}
	host.runningTurn = live?.turnId ?? null;
	if (live) await followTurn(host, live.turnId);
	else await host.flushWatchNotifications();
}
