/**
 * Pure TypeScript promise gate for one active mid-turn checkpoint.
 *
 * Kept free of Svelte runes and store imports so `agent/loop` stays decoupled
 * from UI stores; each tab store mirrors `onChange(event | null)` into its
 * own `$state`.
 */

import type { CheckpointDecision, CheckpointEvent } from '#lib/agent/turnTypes.ts';

interface PendingGate {
	resolve: (decision: CheckpointDecision) => void;
	reject: (reason: unknown) => void;
	cleanup: () => void;
}

export class CheckpointGate {
	private pending: PendingGate | null = null;

	constructor(private readonly onChange: (event: CheckpointEvent | null) => void) {}

	/**
	 * Pause for a user decision on `event`. Rejects with `AbortError` if any
	 * of `signals` is already aborted or aborts while waiting: the turn's own
	 * (the user stopped it), or core's (it withdrew the prompt). Cancels any
	 * previously pending prompt so no orphaned promise leaks.
	 */
	prompt(
		event: CheckpointEvent,
		...signals: (AbortSignal | undefined)[]
	): Promise<CheckpointDecision> {
		const live = signals.filter((s): s is AbortSignal => s !== undefined);
		if (live.some((s) => s.aborted)) {
			return Promise.reject(new DOMException('Aborted', 'AbortError'));
		}
		if (this.pending) this.cancel();
		this.onChange(event);
		return new Promise<CheckpointDecision>((resolve, reject) => {
			const onAbort = () => {
				this.clear();
				reject(new DOMException('Aborted', 'AbortError'));
			};
			for (const s of live) s.addEventListener('abort', onAbort, { once: true });
			const cleanup = () => {
				for (const s of live) s.removeEventListener('abort', onAbort);
			};
			this.pending = { resolve, reject, cleanup };
		});
	}

	/** Resolve the pending checkpoint with `decision`. Returns false if none is pending. */
	resolve(decision: CheckpointDecision): boolean {
		const gate = this.pending;
		if (!gate) return false;
		this.clear();
		gate.resolve(decision);
		return true;
	}

	/** Cancel any pending checkpoint, rejecting its promise with `AbortError`. */
	cancel(): void {
		const gate = this.pending;
		if (!gate) return;
		this.clear();
		gate.reject(new DOMException('Aborted', 'AbortError'));
	}

	private clear(): void {
		const gate = this.pending;
		if (!gate) return;
		this.pending = null;
		gate.cleanup();
		this.onChange(null);
	}
}

/** `withdrawn` aborts when core stops waiting for the answer. */
type SessionCheckpointHandler = (
	event: CheckpointEvent,
	withdrawn?: AbortSignal
) => Promise<CheckpointDecision>;
const sessionCheckpointHandlers = new Map<string, SessionCheckpointHandler>();

/** Register an active turn's checkpoint handler so core `request_checkpoint`
 *  interactions route to the right Chat/Code/Shell tab's CheckpointGate. */
export function registerSessionCheckpointHandler(
	sessionId: string,
	handler: SessionCheckpointHandler
): () => void {
	sessionCheckpointHandlers.set(sessionId, handler);
	return () => {
		if (sessionCheckpointHandlers.get(sessionId) === handler) {
			sessionCheckpointHandlers.delete(sessionId);
		}
	};
}

/**
 * Where a tab asks at the checkpoint of a turn that another page runs, or ran
 * until it was closed; null for a turn that isn't the tab's.
 */
export type CheckpointPlace = (
	sessionId: string,
	turnId: string
) => SessionCheckpointHandler | null;
const checkpointPlaces = new Set<CheckpointPlace>();

export function registerCheckpointPlace(place: CheckpointPlace): void {
	checkpointPlaces.add(place);
}

/** Whether the session's turn runs, or is followed, in this page. */
export function hasSessionCheckpointHandler(sessionId: string): boolean {
	return sessionCheckpointHandlers.has(sessionId);
}

/** What asks at the session's checkpoints in this page: its turn here, or else its tab. */
function handlerFor(sessionId: string, turnId: string): SessionCheckpointHandler | null {
	const own = sessionCheckpointHandlers.get(sessionId);
	if (own) return own;
	for (const place of checkpointPlaces) {
		const handler = place(sessionId, turnId);
		if (handler) return handler;
	}
	return null;
}

export function canAskCheckpoint(sessionId: string, turnId: string): boolean {
	return handlerFor(sessionId, turnId) !== null;
}

/**
 * Prompt the active session's registered checkpoint handler, or wrap up if
 * none. The prompt comes down when `withdrawn` aborts.
 */
export async function promptSessionCheckpoint(
	sessionId: string,
	event: CheckpointEvent,
	withdrawn?: AbortSignal,
	turnId = ''
): Promise<CheckpointDecision> {
	const handler = handlerFor(sessionId, turnId);
	if (!handler) return { action: 'wrap_up' };
	return handler(event, withdrawn);
}
