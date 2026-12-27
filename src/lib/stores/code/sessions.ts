import { rpc } from '#lib/ipc/rpc.ts';
import { isTauriRuntime } from '#lib/ipc/transport.ts';
import { listen } from '@tauri-apps/api/event';
import type { BackendOverride } from '#lib/api.ts';
import type { CodeForkMode } from '#lib/ipc/gen/CodeForkMode.ts';
import { discardSessionSubtaskWorktrees } from '#lib/code/subtaskGit.ts';
import {
	approveSession,
	codeApprovalKey,
	isSessionApproved
} from '#lib/stores/codeCommandApproval.svelte.ts';
import {
	adoptCodeWatches,
	registerCodeBgWatch,
	takeCodeWatches
} from '#lib/shell/backgroundWatch.ts';
import {
	createCodeSession,
	deleteCodeSession,
	forkCodeSession,
	loadCodeSession,
	type CodeSessionRecord
} from '#lib/code/db.ts';
import { registerCodeOpener } from '#lib/code/bridge.ts';
import { setActiveTab } from '#lib/stores/activeTab.svelte.ts';
import { updateSettings } from '#lib/stores/settings.ts';
import { claimSession, raiseWindow, releaseSession } from '#lib/code/claims.ts';
import { forkPoint, type Prefill } from '#lib/code/fork.ts';
import { removeWorktree, type WorktreeRemoval } from '#lib/code/git.ts';
import { logDebug } from '#lib/debugLog.ts';
import { errMessage } from '#lib/utils/error.ts';
import { followRunning } from '#lib/stores/code/followTurn.ts';
import { CodeSession, setOnSessionConstructed } from '#lib/stores/code/state.svelte.ts';
import {
	adoptSession,
	getActiveSessionId,
	remoteViews,
	sessions,
	setActiveId,
	setActiveSession,
	unregisterOpenView
} from '#lib/stores/code/registry.svelte.ts';

/** Close a sub-tab of either kind (local or remote). */
export async function closeView(id: string): Promise<void> {
	const remote = remoteViews.find((v) => v.id === id);
	if (!remote) return closeSession(id);
	unregisterOpenView(id);
	await remote.close?.();
}

/** Open a saved session (or focus it if already open) and make it active. */
export async function openSession(
	id: string,
	opts: { background?: boolean } = {}
): Promise<CodeSession | null> {
	const show = !opts.background;
	const focus = () => {
		if (show) setActiveSession(id);
	};
	const open = sessions.find((s) => s.id === id);
	if (open) {
		focus();
		return open;
	}
	const claim = await claimSession(id);
	if (claim.owner) {
		if (show) await raiseWindow(claim.owner);
		return null;
	}
	const raced = sessions.find((s) => s.id === id);
	if (raced) {
		focus();
		return raced;
	}
	let record: CodeSessionRecord;
	try {
		record = await loadCodeSession(id);
	} catch (e) {
		await releaseSession(id, claim.handoff).catch(() => {});
		throw e;
	}
	const again = sessions.find((s) => s.id === id);
	if (again) {
		focus();
		return again;
	}
	if (claim.handoff) adoptCodeWatches(claim.handoff.watches);
	if (claim.handoff?.approved) approveSession(codeApprovalKey(id));
	const session = adoptSession(new CodeSession(record), { activate: show });
	if (claim.handoff?.draft) session.prefill = claim.handoff.draft;
	void followRunning(session);
	return session;
}

/** Create a session in `root` and open it. */
export async function newSession(
	root: string,
	opts: {
		backend?: BackendOverride | null;
		effort?: string | null;
		wslDistro?: string | null;
		worktree?: boolean;
	} = {}
): Promise<CodeSession> {
	const record = await createCodeSession(root, opts);
	await claimSession(record.id);
	return adoptSession(new CodeSession(record));
}

/** Fork session `id` at the message at `index` into a new saved session. */
export async function forkSession(
	id: string,
	index: number,
	mode: CodeForkMode = 'readOnly'
): Promise<{ id: string; prefill: Prefill }> {
	const source = sessions.find((s) => s.id === id);
	if (!source) throw new Error('That session is not open here.');
	if (source.busy) throw new Error('Wait for the turn to finish, then fork.');
	const point = forkPoint(source.messages, index);
	if (!point) throw new Error('Only your messages and answers can be forked from.');
	const record = await forkCodeSession(id, point.at, mode);
	return { id: record.id, prefill: point.prefill ?? { text: '', images: [] } };
}

/** Fork and open the fork here as a sub-tab, its input box filled and focused. */
export async function forkAndOpen(
	id: string,
	index: number,
	mode: CodeForkMode = 'readOnly'
): Promise<CodeSession | null> {
	const fork = await forkSession(id, index, mode);
	const session = await openSession(fork.id);
	if (session) session.prefill = fork.prefill;
	return session;
}

/** Close a session's sub-tab: stop its turn and its background processes. */
export async function closeSession(id: string): Promise<void> {
	const idx = sessions.findIndex((s) => s.id === id);
	if (idx < 0) return;
	const session = sessions[idx];
	sessions.splice(idx, 1);
	if (getActiveSessionId() === id) {
		setActiveId((sessions[idx] ?? sessions[idx - 1] ?? null)?.id ?? null);
	}
	// A page that only followed the session's turn leaves its work running.
	const { followed } = session;
	if (!followed) await session.stopBackgroundSubtasks();
	await session.dispose();
	if (!followed) {
		await rpc.code_bg_stop_owner({ owner: id }).catch((e: unknown) => {
			logDebug('code', 'stopping background processes failed', { id, error: errMessage(e) });
		});
	}
	await releaseSession(id).catch((e: unknown) => {
		logDebug('code', 'releasing the session failed', { id, error: errMessage(e) });
	});
}

/** Let another window have an idle session without stopping its background processes. */
export async function handOffSession(id: string): Promise<boolean> {
	const idx = sessions.findIndex((s) => s.id === id);
	if (idx < 0) return false;
	const session = sessions[idx];
	if (session.busy) return false;
	const draft = session.readDraft();
	sessions.splice(idx, 1);
	if (getActiveSessionId() === id) {
		setActiveId((sessions[idx] ?? sessions[idx - 1] ?? null)?.id ?? null);
	}
	const watches = takeCodeWatches(id);
	const approved = isSessionApproved(codeApprovalKey(id));
	await session.dispose();
	await releaseSession(id, { watches, draft, ...(approved ? { approved } : {}) });
	return true;
}

/** Delete a saved session and optionally remove its git worktree. */
export async function deleteSession(
	id: string,
	opts: { removeWorktree?: string | null; wslDistro?: string | null } = {}
): Promise<false | { worktree: WorktreeRemoval | null }> {
	const claim = await claimSession(id);
	if (claim.owner) {
		await raiseWindow(claim.owner);
		return false;
	}
	const place = await loadCodeSession(id).catch(() => null);
	await closeSession(id);
	await rpc.code_bg_stop_owner({ owner: id }).catch(() => {});
	if (place) {
		await discardSessionSubtaskWorktrees(place.root, id, place.wsl_distro ?? null).catch((e) =>
			logDebug('code', 'removing subtask worktrees failed', { id, error: errMessage(e) })
		);
	}
	try {
		await deleteCodeSession(id);
	} finally {
		await releaseSession(id).catch(() => {});
	}
	if (!opts.removeWorktree) return { worktree: null };
	try {
		return { worktree: await removeWorktree(opts.removeWorktree, opts.wslDistro ?? null) };
	} catch (e) {
		return { worktree: { kind: 'kept', reason: errMessage(e) } };
	}
}

/** The Shell's "Open in Code": a new session at the shell's folder, as a sub-tab. */
export async function openCodeSessionAt(
	root: string,
	wslDistro: string | null = null
): Promise<CodeSession> {
	const session = await newSession(root, { wslDistro });
	updateSettings({ codeLastRoot: root, codeLastWslDistro: session.wslDistro ?? '' });
	setActiveTab('code');
	return session;
}

registerCodeOpener(async (root, wslDistro) => {
	await openCodeSessionAt(root, wslDistro ?? null);
});

let prPendingListening = false;
let prPendingOpensClosed = false;

/**
 * Subscribe to Auto-fix's `code-pr-pending` events. A window's work: a
 * browser follows the turns its host runs (`noticeTurnWatch.ts`).
 */
export function listenForPrPending(opts: { opensClosed: boolean }): void {
	if (!isTauriRuntime()) return;
	if (opts.opensClosed) prPendingOpensClosed = true;
	if (prPendingListening) return;
	prPendingListening = true;
	void listen<{ sessionId: string }>('code-pr-pending', (e) => {
		void onPrPending(e.payload.sessionId);
	}).catch((e: unknown) => {
		prPendingListening = false;
		console.warn('code: could not listen for Auto-fix events:', e);
	});
}

let bgWatchListening = false;

/** A watched background command a core turn started (`code://bg-watch`). */
interface BgWatchEvent {
	owner: string;
	processId: string;
	command: string;
	logPath: string;
	startedAtMs: number;
}

/**
 * Follow the watched background commands core turns start, in the window
 * that holds their session, as for one this window's own loop started: the
 * session gets a turn when the command ends (`flushWatchNotificationsOn`).
 * Core gives the turn itself to a session no window has open, so a browser
 * has nothing to listen for.
 */
export function listenForBgWatches(): void {
	if (!isTauriRuntime()) return;
	if (bgWatchListening) return;
	bgWatchListening = true;
	void listen<BgWatchEvent>('code://bg-watch', (e) => {
		if (sessions.some((s) => s.id === e.payload.owner)) registerCodeBgWatch(e.payload);
	}).catch((e: unknown) => {
		bgWatchListening = false;
		console.warn('code: could not listen for watched background commands:', e);
	});
}

setOnSessionConstructed(() => {
	listenForPrPending({ opensClosed: false });
	listenForBgWatches();
});

/** Forget the listeners, for tests. */
export function resetPrPendingListener(): void {
	prPendingListening = false;
	prPendingOpensClosed = false;
	bgWatchListening = false;
}

async function onPrPending(id: string): Promise<void> {
	const open = sessions.find((s) => s.id === id);
	if (open) {
		await open.pr.load();
		await open.flushPrEvents();
		return;
	}
	if (!prPendingOpensClosed) return;
	try {
		await openSession(id, { background: true });
	} catch (e) {
		logDebug('code', 'Auto-fix could not open its session', { id, error: errMessage(e) });
	}
}
