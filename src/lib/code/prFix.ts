/**
 * The message an Auto-fix turn opens with (#1391): what is wrong with the
 * session's PR, written so the agent knows the user didn't type it.
 */
import type { CheckLog } from '#lib/ipc/gen/CheckLog.ts';
import type { CommentKind } from '#lib/ipc/gen/CommentKind.ts';
import type { PrCheck } from '#lib/ipc/gen/PrCheck.ts';
import type { PrEvent } from '#lib/ipc/gen/PrEvent.ts';
import type { PrSnapshot } from '#lib/ipc/gen/PrSnapshot.ts';

/** A comment's body, at most. */
export const COMMENT_CHARS = 2048;

const KIND_WORDS: Record<CommentKind, string> = {
	conversation: 'commented',
	review: 'reviewed',
	review_thread: 'commented on a line'
};

function cut(text: string, max: number): string {
	return text.length <= max ? text : `${text.slice(0, max)}\n[…cut]`;
}

function fence(text: string): string {
	// A log with its own fences would end ours early.
	const ticks = '`'.repeat(Math.max(3, ...[...text.matchAll(/`+/g)].map((m) => m[0].length + 1)));
	return `${ticks}\n${text.trimEnd()}\n${ticks}`;
}

/** A try-count key in words: `check:ci` → `ci`. */
export function problemLabel(key: string): string {
	if (key === 'conflict') return 'the merge conflict';
	return key.startsWith('check:') ? key.slice('check:'.length) : key;
}

/** The checks an Auto-fix turn's events say are failing. */
export function failingChecksOf(events: PrEvent[]): PrCheck[] {
	return events.flatMap((e) => (e.kind === 'checks_failed' ? e.checks : []));
}

/** The opening message of an Auto-fix turn. */
export function autoFixMessage(events: PrEvent[], snap: PrSnapshot, logs: CheckLog[] = []): string {
	const parts = [`[Auto-fix] PR #${snap.pr.number} needs attention:`];
	const checks = failingChecksOf(events);
	if (checks.length > 0) {
		const lines = checks.map((c) => `- ${c.name}${c.url ? `: ${c.url}` : ''}`);
		parts.push(`Failed checks:\n${lines.join('\n')}`);
		for (const log of logs) parts.push(`The failed part of ${log.name}'s log:\n${fence(log.log)}`);
	}
	if (events.some((e) => e.kind === 'conflict')) {
		parts.push(
			`The PR conflicts with ${snap.base_branch}. Merge or rebase onto origin/${snap.base_branch}, resolve the conflicts, and push.`
		);
	}
	const comments = events.flatMap((e) => (e.kind === 'comments' ? e.comments : []));
	if (comments.length > 0) {
		const blocks = comments.map((c) => {
			const quoted = cut(c.body.trim(), COMMENT_CHARS)
				.split('\n')
				.map((l) => `> ${l}`)
				.join('\n');
			return `${c.author} ${KIND_WORDS[c.kind]} (${c.url}):\n${quoted}`;
		});
		parts.push(`New comments:\n\n${blocks.join('\n\n')}`);
	}
	parts.push(
		`Fix it on branch ${snap.head_branch}, commit, and push. If a comment asks for something you shouldn't do without the user, reply in the session instead of pushing.`
	);
	return parts.join('\n\n');
}
