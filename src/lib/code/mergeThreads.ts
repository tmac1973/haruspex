/**
 * Merge a Code session's thread with the one stored meanwhile by another
 * page: the session can be open in the desktop app and in a browser at once,
 * and a save based on an older version is refused (`db/code_sessions.rs`).
 *
 * `base` is the thread both sides last agreed on. What each side cut from it
 * stays cut, and what each side added is kept: the stored turns first, since
 * they were saved first, then this page's.
 */
import type { ChatMessage } from '#lib/api.ts';
import { mergeUsage } from '#lib/code/usageTotals.ts';
import type { CodeCompaction, CodeSessionState } from '#lib/code/session.ts';

export interface MergedThread {
	state: CodeSessionState;
	/** Whether the stored thread had messages this page lacked. */
	gained: boolean;
	/** Where the message at `index` of this page's thread is now, or null if it is gone. */
	movedTo(index: number): number | null;
}

/** One message of the merged thread, and where it was in each side's (-1: nowhere). */
interface Entry {
	message: ChatMessage;
	local: number;
	stored: number;
}

/** What makes two messages the same one, whatever order their keys were stored in. */
function messageKey(m: ChatMessage): string {
	const content =
		typeof m.content === 'string'
			? m.content
			: (m.content ?? []).map((p) => (p.type === 'text' ? ['t', p.text] : ['i', p.image_url.url]));
	return JSON.stringify([
		m.role,
		content,
		m.tool_call_id ?? null,
		(m.tool_calls ?? []).map((c) => c.id)
	]);
}

function commonPrefix(a: string[], b: string[], fromA = 0, fromB = 0): number {
	let n = 0;
	while (fromA + n < a.length && fromB + n < b.length && a[fromA + n] === b[fromB + n]) n++;
	return n;
}

/** How many entries come before the first message of the user's: the rest of a turn. */
function restOfTurn(entries: Entry[]): number {
	const at = entries.findIndex((e) => e.message.role === 'user');
	return at < 0 ? entries.length : at;
}

/** `common`, then both tails, keeping every turn in one piece. */
function join(common: Entry[], local: Entry[], stored: Entry[]): Entry[] {
	const localRest = restOfTurn(local);
	const storedRest = restOfTurn(stored);
	if (localRest === 0 || stored.length === 0) return [...common, ...stored, ...local];
	if (storedRest === 0) {
		return [...common, ...local.slice(0, localRest), ...stored, ...local.slice(localRest)];
	}
	// Both went on with the last common turn, each its own way: keep it twice.
	const opening = common.findLastIndex((e) => e.message.role === 'user');
	if (opening < 0) return [...common, ...stored, ...local];
	const turn = common.slice(opening);
	return [
		...common.slice(0, opening),
		...turn.map((e) => ({ ...e, local: -1 })),
		...stored,
		...turn.map((e) => ({ ...e, stored: -1 })),
		...local
	];
}

/** One index-keyed map of the merged thread: this page's change, else what is stored. */
function mergeMap<T>(
	entries: Entry[],
	base: Record<number, T>,
	local: Record<number, T>,
	stored: Record<number, T>
): Record<number, T> {
	const out: Record<number, T> = {};
	entries.forEach((e, i) => {
		const mine = local[e.local];
		const theirs = stored[e.stored];
		const unchanged = JSON.stringify(mine) === JSON.stringify(base[e.local]);
		const value = unchanged ? (theirs ?? mine) : (mine ?? theirs);
		if (value !== undefined) out[i] = value;
	});
	return out;
}

/** An index a search gave, or null when it found nothing. */
const found = (index: number): number | null => (index < 0 ? null : index);

/** The summary covering the most messages of those that still cover what they did. */
function mergeCompaction(
	entries: Entry[],
	local: CodeCompaction | null | undefined,
	stored: CodeCompaction | null | undefined
): CodeCompaction | null {
	const holds = (c: CodeCompaction | null | undefined, side: 'local' | 'stored') =>
		c && c.at <= entries.length && entries.slice(0, c.at).every((e, i) => e[side] === i) ? c : null;
	const mine = holds(local, 'local');
	const theirs = holds(stored, 'stored');
	if (!mine || !theirs) return mine ?? theirs;
	return theirs.at > mine.at ? theirs : mine;
}

export function mergeThreads(
	base: CodeSessionState,
	local: CodeSessionState,
	stored: CodeSessionState
): MergedThread {
	const baseKeys = base.messages.map(messageKey);
	const localKeys = local.messages.map(messageKey);
	const storedKeys = stored.messages.map(messageKey);
	const localKept = commonPrefix(localKeys, baseKeys);
	const storedKept = commonPrefix(storedKeys, baseKeys);
	const kept = Math.min(localKept, storedKept);
	const both = commonPrefix(localKeys, storedKeys, localKept, storedKept);

	const common: Entry[] = [
		...local.messages.slice(0, kept).map((message, i) => ({ message, local: i, stored: i })),
		...local.messages.slice(localKept, localKept + both).map((message, i) => ({
			message,
			local: localKept + i,
			stored: storedKept + i
		}))
	];
	const localTail = local.messages
		.slice(localKept + both)
		.map((message, i) => ({ message, local: localKept + both + i, stored: -1 }));
	const storedTail = stored.messages
		.slice(storedKept + both)
		.map((message, i) => ({ message, local: -1, stored: storedKept + both + i }));
	const entries = join(common, localTail, storedTail);

	const merge = <T>(pick: (s: CodeSessionState) => Record<number, T>) =>
		mergeMap(entries, pick(base), pick(local), pick(stored));
	return {
		state: {
			messages: entries.map((e) => e.message),
			messageSteps: merge((s) => s.messageSteps),
			messageStats: merge((s) => s.messageStats),
			messageStops: merge((s) => s.messageStops),
			messageHistorySent: merge((s) => s.messageHistorySent),
			compaction: mergeCompaction(entries, local.compaction, stored.compaction),
			usage: mergeUsage(base.usage, local.usage, stored.usage)
		},
		gained: storedTail.length > 0,
		movedTo(index) {
			const place = (i: number) => entries.findIndex((e) => e.local === i);
			if (index < local.messages.length) return found(place(index));
			// Past the last message: still right after it.
			const last = index > 0 ? found(place(index - 1)) : -1;
			return last === null ? null : last + 1;
		}
	};
}
