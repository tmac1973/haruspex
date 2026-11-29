/**
 * Desktop notifications for a Code session's pull request (#1391): merged,
 * closed, all checks passed, and what needs the user (a failed check, a
 * conflict, a comment), unless Auto-fix is handling it; and what Auto-fix
 * itself has to tell the user.
 *
 * The watcher in Rust emits `code-pr-event` once per change. Only the main
 * window listens, so a detached Code window doesn't notify a second time.
 */
import { listen } from '@tauri-apps/api/event';
import type { CodeSessionPr } from '#lib/ipc/gen/CodeSessionPr.ts';
import type { PrEvent } from '#lib/ipc/gen/PrEvent.ts';
import { notify } from '#lib/notify.ts';

/** At most one notification per PR per kind of event in this long. */
export const THROTTLE_MS = 60_000;

const TITLE_CHARS = 60;
const LINE_CHARS = 80;

interface EventPayload {
	sessionId: string;
	event: PrEvent;
	row: CodeSessionPr;
}

function cut(text: string, max: number): string {
	const flat = text.replace(/\s+/g, ' ').trim();
	return flat.length <= max ? flat : `${flat.slice(0, max - 1).trimEnd()}…`;
}

function andMore(first: string, count: number): string {
	return count > 1 ? `${first} and ${count - 1} more` : first;
}

/** `#123 Its title`, as every PR notification is headed. */
export function prTitle(row: CodeSessionPr): string {
	return `#${row.number} ${cut(row.snapshot?.title ?? '', TITLE_CHARS)}`.trim();
}

/**
 * Auto-fix wakes the session for it instead, so it doesn't notify: a failed
 * check, a conflict or a comment while Auto-fix is on and can push.
 */
export function needsYouHandled(row: CodeSessionPr, event: PrEvent): boolean {
	const needsYou =
		event.kind === 'checks_failed' || event.kind === 'conflict' || event.kind === 'comments';
	return needsYou && row.auto_fix && row.can_push;
}

/** The notification for an event, or null when it shouldn't notify. */
export function notification(
	row: CodeSessionPr,
	event: PrEvent
): { title: string; body: string } | null {
	if (needsYouHandled(row, event)) return null;
	const title = prTitle(row);
	switch (event.kind) {
		case 'merged':
			return { title, body: 'Merged.' };
		case 'closed':
			return { title, body: 'Closed without merging.' };
		case 'checks_passed':
			return { title, body: 'All checks passed.' };
		case 'checks_failed':
			if (event.checks.length === 0) return null;
			return { title, body: andMore(`Failed: ${event.checks[0].name}`, event.checks.length) };
		case 'conflict':
			return { title, body: 'Has a merge conflict.' };
		case 'comments': {
			const first = event.comments[0];
			if (!first) return null;
			const line = cut(first.body.split('\n')[0] ?? '', LINE_CHARS);
			return { title, body: andMore(`${first.author}: ${line}`, event.comments.length) };
		}
	}
}

const lastSent = new Map<string, number>();

/** Notify about `event`, unless the same kind was just sent for this PR. */
export function notifyPrEvent(payload: EventPayload, now = Date.now()): void {
	const n = notification(payload.row, payload.event);
	if (!n) return;
	const key = `${payload.sessionId}:${payload.row.number}:${payload.event.kind}`;
	const last = lastSent.get(key);
	if (last !== undefined && now - last < THROTTLE_MS) return;
	lastSent.set(key, now);
	void notify(n.title, n.body);
}

/** Something Auto-fix has to tell the user about the session's PR. */
export function notifyAutoFix(row: CodeSessionPr, body: string): void {
	void notify(prTitle(row), body);
}

/** Forget what was sent, for tests. */
export function resetPrNotifications(): void {
	lastSent.clear();
}

/** Main window only: notify about each PR event the watcher emits. */
export function startPrNotifications(): void {
	void listen<EventPayload>('code-pr-event', (e) => notifyPrEvent(e.payload)).catch((e: unknown) =>
		console.warn('code: could not listen for PR events:', e)
	);
}
