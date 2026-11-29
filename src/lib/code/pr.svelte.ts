/**
 * A Code session's pull request (#1391): the row Rust keeps in
 * `code_session_prs`, kept current here by the watcher's `code-pr-changed`
 * event, and the binding that runs after each turn.
 *
 * The watcher itself is in Rust (`code_tools/github_pr/watch.rs`); this only
 * mirrors its row for the header's badge and asks it to look again.
 */
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { logDebug } from '#lib/debugLog.ts';
import { githubServer } from '#lib/home/github.ts';
import type { CheckLog } from '#lib/ipc/gen/CheckLog.ts';
import type { CodeSessionPr } from '#lib/ipc/gen/CodeSessionPr.ts';
import type { GitStatus } from '#lib/ipc/gen/GitStatus.ts';
import type { PrCheck } from '#lib/ipc/gen/PrCheck.ts';
import type { TakeResult } from '#lib/ipc/gen/TakeResult.ts';
import { errMessage } from '#lib/utils/error.ts';

/** What the badge's dot says. */
export type PrBadgeState = 'pending' | 'passed' | 'failed' | 'conflict' | 'merged' | 'closed';

/** The GitHub MCP server to fall back on when gh can't be used, if one is on. */
export function mcpServerId(): string | null {
	const server = githubServer();
	return server?.enabled ? server.id : null;
}

/** A `run_command` call that pushed or touched a PR, so the PR is worth a look now. */
export function touchesPr(name: string, args: Record<string, unknown>): boolean {
	const command = args.command;
	return (
		name === 'run_command' &&
		typeof command === 'string' &&
		/\bgit\s+push\b|\bgh\s+pr\b/.test(command)
	);
}

/** Its PR is open, or hasn't been read yet. */
export function isOpen(row: CodeSessionPr | null): boolean {
	return !!row && (!row.snapshot || row.snapshot.state === 'open');
}

/** One state for the dot, worst first: merged or closed, conflict, failed, running, passed. */
export function badgeState(row: CodeSessionPr): PrBadgeState {
	const snap = row.snapshot;
	if (!snap) return 'pending';
	if (snap.state === 'merged') return 'merged';
	if (snap.state === 'closed') return 'closed';
	if (snap.mergeable === 'conflicting') return 'conflict';
	if (snap.checks.some((c) => c.state === 'failure')) return 'failed';
	if (snap.checks.length > 0 && snap.checks.every((c) => c.state === 'success')) return 'passed';
	return 'pending';
}

export function failingChecks(row: CodeSessionPr): PrCheck[] {
	return row.snapshot?.checks.filter((c) => c.state === 'failure') ?? [];
}

/**
 * GitHub's auto-merge is on (on a merge-queue base: the PR is queued, or
 * will be). Read from what GitHub says, so a change made on github.com shows.
 */
export function autoMergeOn(row: CodeSessionPr): boolean {
	const snap = row.snapshot;
	if (!snap) return row.auto_merge;
	return snap.merge_queue_base
		? snap.is_merge_queue || snap.auto_merge_enabled
		: snap.auto_merge_enabled;
}

/** Why the Auto-merge switch can't be used, or null. */
export function autoMergeBlocked(row: CodeSessionPr): string | null {
	return row.via === 'gh' ? null : 'Auto-merge needs gh signed in.';
}

/** Why the Auto-fix switch can't be turned on, or null. */
export function autoFixBlocked(row: CodeSessionPr): string | null {
	return row.can_push ? null : 'Auto-fix needs push access to this PR.';
}

/** One held problem, as the badge's menu lists it under **Waiting**. */
export interface WaitingItem {
	label: string;
	url: string | null;
}

/**
 * What Auto-fix held and didn't hand over, after it gave up: listed in the
 * menu until it is fixed or Auto-fix is turned back on. Empty while it is on.
 */
export function waitingItems(row: CodeSessionPr): WaitingItem[] {
	if (row.auto_fix) return [];
	return row.pending.flatMap((e): WaitingItem[] => {
		switch (e.kind) {
			case 'checks_failed':
				return e.checks.map((c) => ({ label: c.name, url: c.url }));
			case 'conflict':
				return [{ label: 'Merge conflict', url: row.url }];
			case 'comments':
				return e.comments.map((c) => ({ label: `Comment from ${c.author}`, url: c.url }));
			default:
				return [];
		}
	});
}

const STATE_WORDS: Record<PrBadgeState, string> = {
	pending: 'Checks running',
	passed: 'All checks passed',
	failed: 'Checks failed',
	conflict: 'Merge conflict',
	merged: 'Merged',
	closed: 'Closed'
};

/** The badge's tooltip: title, state, where it's read from, when, and any error. */
export function badgeTitle(row: CodeSessionPr, error: string | null): string {
	const lines = [row.snapshot?.title ?? `#${row.number}`, STATE_WORDS[badgeState(row)]];
	lines.push(row.via === 'gh' ? 'Checked via gh' : 'Checked via the GitHub MCP server');
	if (row.snapshot?.fetched_at) {
		// Formatted once, never rendered as state.
		// eslint-disable-next-line svelte/prefer-svelte-reactivity
		const at = new Date(row.snapshot.fetched_at);
		lines.push(`Last checked ${at.toLocaleTimeString()}`);
	}
	if (error) lines.push(error);
	return lines.join('\n');
}

// ── Keeping rows current ────────────────────────────────────────────────

interface ChangedPayload {
	sessionId: string;
	row: CodeSessionPr;
	error: string | null;
}

// Bookkeeping the UI never renders, so plain Maps and Sets: the rows are state.
// eslint-disable-next-line svelte/prefer-svelte-reactivity
const live = new Map<string, Set<SessionPr>>();
let listening: Promise<unknown> | null = null;

function startListening(): void {
	if (listening) return;
	listening = listen<ChangedPayload>('code-pr-changed', (e) => {
		for (const pr of live.get(e.payload.sessionId) ?? []) {
			pr.row = e.payload.row;
			pr.error = e.payload.error;
		}
	}).catch((e: unknown) => {
		listening = null;
		console.warn('code: could not listen for PR changes:', e);
	});
}

/** Forget the listener, for tests. */
export function resetPrListener(): void {
	live.clear();
	listening = null;
}

/** A session's PR, as the header shows it. */
export class SessionPr {
	row = $state<CodeSessionPr | null>(null);
	/** Why the last check couldn't read GitHub, or null. */
	error = $state<string | null>(null);

	readonly sessionId: string;
	/** Settles once the first `load` has. */
	loaded: Promise<void> = Promise.resolve();

	constructor(sessionId: string) {
		this.sessionId = sessionId;
		let set = live.get(sessionId);
		// eslint-disable-next-line svelte/prefer-svelte-reactivity
		if (!set) live.set(sessionId, (set = new Set()));
		set.add(this);
		startListening();
	}

	load(): Promise<void> {
		this.loaded = invoke<CodeSessionPr | null>('code_pr_get', { sessionId: this.sessionId }).then(
			(row) => {
				this.row = row;
			},
			(e: unknown) => logDebug('code', 'could not read the session PR', { error: errMessage(e) })
		);
		return this.loaded;
	}

	/**
	 * After a turn: bind the open PR for the session's branch when it has no
	 * open one, and look at it now if the turn pushed. Best-effort: a failure
	 * goes to the debug log, since nobody asked for it.
	 */
	async afterTurn(git: GitStatus | null, pushed: boolean): Promise<void> {
		const branch = git?.branch;
		try {
			if (!isOpen(this.row) && branch && branch !== git?.default_branch) {
				const row = await invoke<CodeSessionPr | null>('code_pr_find', {
					sessionId: this.sessionId,
					branch,
					mcpServerId: mcpServerId()
				});
				if (row) this.row = row;
			}
			if (pushed && isOpen(this.row)) await this.pollNow();
		} catch (e) {
			logDebug('code', 'could not find the session PR', { error: errMessage(e) });
		}
	}

	/** Link PR…: bind the PR at `url`. Throws GitHub's reason in one sentence. */
	async link(url: string): Promise<void> {
		this.row = await invoke<CodeSessionPr>('code_pr_link', {
			sessionId: this.sessionId,
			url: url.trim(),
			mcpServerId: mcpServerId()
		});
		this.error = null;
	}

	/** The Auto-merge switch. Throws GitHub's reason in one sentence. */
	async setAutoMerge(enabled: boolean): Promise<void> {
		this.row = await invoke<CodeSessionPr>('code_pr_set_auto_merge', {
			sessionId: this.sessionId,
			enabled
		});
	}

	/** The Auto-fix switch. Throws the reason it can't, in one sentence. */
	async setAutoFix(enabled: boolean): Promise<void> {
		this.row = await invoke<CodeSessionPr>('code_pr_set_auto_fix', {
			sessionId: this.sessionId,
			enabled
		});
	}

	/** Take what Auto-fix holds, re-checked against GitHub now. */
	takePending(maxTries: number): Promise<TakeResult> {
		return invoke<TakeResult>('code_pr_take_pending', { sessionId: this.sessionId, maxTries });
	}

	/** The failed logs of up to three of `checks`. */
	failedLogs(checks: PrCheck[]): Promise<CheckLog[]> {
		return invoke<CheckLog[]>('code_pr_failed_logs', { sessionId: this.sessionId, checks });
	}

	async unlink(): Promise<void> {
		await invoke('code_pr_unlink', { sessionId: this.sessionId });
		this.row = null;
		this.error = null;
	}

	/** Ask the watcher to look at it now. */
	async pollNow(): Promise<void> {
		if (!isOpen(this.row)) return;
		await invoke('code_pr_poll_now', { sessionId: this.sessionId });
	}

	dispose(): void {
		live.get(this.sessionId)?.delete(this);
	}
}
