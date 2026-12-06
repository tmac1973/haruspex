/**
 * Serialization for Code-tab session threads, stored in `code_sessions` (see
 * `src-tauri/src/db/code_sessions.rs`).
 *
 * The Rust side reads this shape in one place, `fork_thread`, which slices
 * `messages` and the index-keyed sidecars, keeps or drops `compaction`, and
 * drops `usage`; a change to any of them, or to `CODE_SESSION_VERSION`, must
 * be mirrored there.
 *
 * A coding session's value is the conversation (what was decided, what was
 * tried, what failed), so the thread is written as a turn goes, after each
 * tool result, and again when it ends — a shutdown hook never runs when the
 * power goes, and an app closed mid-turn would lose the whole turn.
 *
 * Kept apart from `stores/code.svelte.ts` so the encode/decode contract is
 * unit-testable without a Svelte runtime or a live database.
 */

import type { ChatMessage } from '#lib/api.ts';
import type { SearchStep, AgentStopReason } from '#lib/agent/turnTypes.ts';
import type { MessageStats } from '#lib/stores/chat.svelte.ts';
import { decodeUsage, type SessionUsage } from '#lib/code/usageTotals.ts';

/**
 * Bumped when the payload shape changes incompatibly. A row written by a
 * different version is dropped rather than migrated: the cost of losing one
 * restorable thread is a re-explained coding session, while the cost of
 * mis-decoding one is a corrupted thread silently fed back to the model.
 */
export const CODE_SESSION_VERSION = 1;

/**
 * A summary standing in for the thread's older turns (`code/compaction.ts`).
 * The model is sent the summary and `messages[at…]`; the transcript still
 * shows every message.
 */
export interface CodeCompaction {
	/** Messages `[0, at)` are covered by `summary`. Always a turn's opening. */
	at: number;
	summary: string;
	/** When it was written (ms). */
	summarizedAt: number;
}

export interface CodeSessionSnapshot {
	version: number;
	savedAt: number;
	messages: ChatMessage[];
	/** Index-keyed sidecars, exactly as the live session holds them. */
	messageSteps: Record<number, SearchStep[]>;
	messageStats: Record<number, MessageStats>;
	messageStops: Record<number, AgentStopReason>;
	messageHistorySent: Record<number, string[]>;
	/**
	 * Optional, so no version bump: a build that predates it ignores it and
	 * sends the whole thread, as it always did.
	 */
	compaction?: CodeCompaction | null;
	/**
	 * Tokens and cost so far (`code/usageTotals.ts`). Optional, as above; a
	 * fork drops it and counts its own.
	 */
	usage?: SessionUsage | null;
}

export type CodeSessionState = Omit<CodeSessionSnapshot, 'version' | 'savedAt'>;

/** Encode a live session's thread for storage. */
export function encodeCodeSession(state: CodeSessionState): string {
	const snapshot: CodeSessionSnapshot = {
		version: CODE_SESSION_VERSION,
		savedAt: Date.now(),
		...state
	};
	return JSON.stringify(snapshot);
}

/**
 * Decode a stored thread, or null when it is unusable — absent, corrupt,
 * written by another payload version, or carrying no messages. An empty thread
 * is treated as nothing saved.
 */
export function decodeCodeSession(json: string | null): CodeSessionState | null {
	if (!json) return null;
	let parsed: unknown;
	try {
		parsed = JSON.parse(json);
	} catch {
		return null;
	}
	if (!parsed || typeof parsed !== 'object') return null;
	const snap = parsed as Partial<CodeSessionSnapshot>;
	if (snap.version !== CODE_SESSION_VERSION) return null;
	if (!Array.isArray(snap.messages) || snap.messages.length === 0) return null;
	return {
		messages: snap.messages,
		messageSteps: snap.messageSteps ?? {},
		messageStats: snap.messageStats ?? {},
		messageStops: snap.messageStops ?? {},
		messageHistorySent: snap.messageHistorySent ?? {},
		compaction: decodeCompaction(snap.compaction, snap.messages.length),
		usage: decodeUsage(snap.usage)
	};
}

/**
 * A usable compaction, or null. A bad one is dropped rather than failing the
 * session: the cost is a turn sent uncompacted, which the context fit still
 * bounds.
 */
function decodeCompaction(value: unknown, messageCount: number): CodeCompaction | null {
	if (!value || typeof value !== 'object') return null;
	const c = value as Partial<CodeCompaction>;
	if (!Number.isInteger(c.at) || c.at! <= 0 || c.at! > messageCount) return null;
	if (typeof c.summary !== 'string' || !c.summary.trim()) return null;
	return {
		at: c.at!,
		summary: c.summary,
		summarizedAt: typeof c.summarizedAt === 'number' ? c.summarizedAt : 0
	};
}
