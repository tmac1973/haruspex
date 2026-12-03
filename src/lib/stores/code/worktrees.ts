import { rpc } from '#lib/ipc/rpc.ts';
import { folderExists, loadCodeSession, setCodeSessionRoot } from '#lib/code/db.ts';
import { prEndedNotice } from '#lib/code/prNotice.ts';
import { branchNotice, branchSeen, gitStatus } from '#lib/code/git.ts';
import { formatFileNotices, takeFileNotices } from '#lib/code/folders.ts';
import { logDebug } from '#lib/debugLog.ts';
import { autoFixMessage, failingChecksOf, problemLabel } from '#lib/code/prFix.ts';
import { notifyAutoFix } from '#lib/code/prNotify.ts';
import type { CodeSessionPr } from '#lib/ipc/gen/CodeSessionPr.ts';
import { getSettings } from '#lib/stores/settings.ts';
import { errMessage } from '#lib/utils/error.ts';
import { BG_POLL_MS, type CodeSessionHost } from '#lib/stores/code/types.ts';

/** Check whether the session's folder still exists while idle. */
export async function checkSessionFolder(host: CodeSessionHost): Promise<boolean> {
	if (host.closed || host.busy) return !host.folderMissing;
	const root = host.root;
	const distro = host.wslDistro;
	const ok = await folderExists(root, distro);
	if (!host.closed && !host.busy && host.root === root && host.wslDistro === distro) {
		host.folderMissing = !ok;
	}
	return ok;
}

/** Point the session at another folder when its own is gone. */
export async function moveSessionTo(
	host: CodeSessionHost,
	root: string,
	wslDistro: string | null = null
): Promise<void> {
	if (host.busy) throw new Error('Wait for the turn to finish.');
	const record = await setCodeSessionRoot(host.id, root, wslDistro);
	host.root = record.root;
	host.wslDistro = record.wsl_distro ?? null;
	host.worktree = record.worktree ?? null;
	host.folderMissing = false;
	host.projectRoot = null;
	host.agentsMd = null;
	host.git = null;
	await host.refreshGit();
}

/** Re-read the folder's branch and changes. */
export async function refreshSessionGit(host: CodeSessionHost): Promise<void> {
	if (host.closed) return;
	const status = await gitStatus(host.root, host.wslDistro).catch(() => null);
	if (!host.closed) host.git = status;
}

/** The folder of the session this worktree fork came from, or null. */
export async function resolveWorktreeSource(host: CodeSessionHost): Promise<string | null> {
	if (!host.forkedFrom) return null;
	if (host.forkSource === undefined) {
		host.forkSource = await loadCodeSession(host.forkedFrom)
			.then((r) => (r.root === host.root ? null : r.root))
			.catch(() => null);
	}
	return host.forkSource;
}

/** Other sessions' changes, branch switches, and PR ends since the last turn. */
export async function takeSessionNotice(host: CodeSessionHost): Promise<string | null> {
	const batch = await takeFileNotices(host.id, host.root, host.noticesSince, host.wslDistro);
	host.noticesSince = batch.now;
	const files = formatFileNotices(batch.notices, host.root);
	await host.refreshGit();
	const now = branchSeen(host.git);
	const branch = branchNotice(host.branchSeenByAgent, now);
	const shown = host.branchSeenByAgent === undefined ? null : branch;
	host.branchSeenByAgent = now;
	await host.pr.loaded;
	const ended = prEndedNotice(host.pr.row, host.prEndTold);
	host.prEndTold = ended.told;
	const display = [shown, ended.text, files].filter(Boolean).join('\n');
	if (display) {
		host.fileNotes = [...host.fileNotes, { text: display, at: host.messages.length - 1 }];
	}
	return [branch, ended.text, files].filter(Boolean).join('\n') || null;
}

/** Take what Auto-fix holds: the opening of its turn, or null. */
export async function takeSessionAutoFix(
	host: CodeSessionHost,
	row: CodeSessionPr
): Promise<string | null> {
	const taken = await host.pr.takePending(getSettings().codePrFixTries);
	if (taken.kind === 'gave_up') {
		notifyAutoFix(
			row,
			`Auto-fix gave up on ${problemLabel(taken.key)} after ${taken.tries} tries.`
		);
		return null;
	}
	if (taken.kind !== 'run') return null;
	const checks = failingChecksOf(taken.events);
	const logs = checks.length
		? await host.pr.failedLogs(checks).catch((e: unknown) => {
				logDebug('code', 'Auto-fix could not read failed logs', { error: errMessage(e) });
				return [];
			})
		: [];
	return autoFixMessage(taken.events, taken.snapshot, logs);
}

/** Refresh `background` via typed RPC, and keep polling while any process runs. */
export async function refreshSessionBackground(host: CodeSessionHost): Promise<void> {
	if (host.closed) return;
	try {
		host.background = await rpc.code_bg_status({ owner: host.id });
	} catch (e) {
		logDebug('code', 'background status failed', { id: host.id, error: errMessage(e) });
	}
	scheduleBackgroundPoll(host);
}

/** Stop one of the session's background processes via typed RPC. */
export async function stopSessionBackground(host: CodeSessionHost, id: string): Promise<void> {
	try {
		await rpc.code_bg_stop({ id });
	} finally {
		await host.refreshBackground();
	}
}

export function scheduleBackgroundPoll(host: CodeSessionHost): void {
	if (host.bgTimer !== null) clearTimeout(host.bgTimer);
	host.bgTimer = null;
	if (host.closed || !host.background.some((p) => p.running)) return;
	host.bgTimer = setTimeout(() => {
		host.bgTimer = null;
		void host.refreshBackground();
	}, BG_POLL_MS);
}
