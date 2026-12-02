/**
 * Thin client over the Rust-side inference queue (`inference_queue.rs`).
 *
 * The admission gate used to live here as a per-webview JS semaphore, but
 * that can't coordinate once shells are detached into their own windows —
 * each webview is a separate JS context. The gate now lives in Rust, shared
 * process-wide; this module just speaks its command protocol while keeping
 * the same public API (`withInferenceSlot`, `getQueueSnapshot`,
 * `getRunningCount`) so callers (chat / shell / jobs) are unchanged.
 *
 * Protocol per turn:
 *   1. `inference_acquire(reqId, consumer, maxParallel, windowLabel)` — resolves
 *      when admitted, rejects if cancelled/reclaimed.
 *   2. heartbeat `inference_heartbeat(reqId)` on an interval from enqueue
 *      until release, refreshing the lease so a long turn (or a long wait
 *      behind another turn) isn't falsely reclaimed.
 *   3. `inference_cancel(reqId)` on abort, to bail a still-queued waiter.
 *   4. `inference_release(reqId)` in `finally`.
 *
 * Between 1 and 4 a turn may give its slot back (`HeldSlot.release`) while a
 * long tool runs, and take one again (`HeldSlot.reacquire`) under a new
 * request id acquired with `front`, ahead of the lane's waiting turns. The
 * release leaves a reservation (`reserve`) that keeps background turns (Home
 * card jobs) off the lane until the take-back (`replaces`) or step 4 ends it.
 *
 * Rust broadcasts a full `inference://queue` snapshot on every change; we
 * mirror it into `$state` so `getQueueSnapshot()`/`getRunningCount()` reflect
 * every window, not just this one.
 */

import { invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { getCurrentWebviewWindow } from '@tauri-apps/api/webviewWindow';

import type { BackendOverride } from '#lib/api.ts';
import { resolveBackendDescriptor } from '#lib/inference/descriptor.ts';
import { logDebug } from '#lib/debugLog.ts';

export type InferenceConsumer =
	| 'chat'
	| 'shell'
	/** A Code-tab session's turn. */
	| 'code'
	| { kind: 'job'; jobName: string }
	/** Something a Home card does for the user while they wait (Draft reply). */
	| { kind: 'home'; label: string }
	/** A remote web-chat guest; `client` is their session id. See `remote/`. */
	| { kind: 'remote'; client: string }
	/**
	 * Background memory extraction. Queued like everything else so it can
	 * never compete with a turn the user is waiting on — it is the one
	 * consumer nobody asked for, so it always yields.
	 */
	| 'memory'
	/** A caption for an ambient camera event (`camera/captioner.ts`). Background priority. */
	| 'camera'
	/**
	 * A tool's own model call (research_url's page summary) running beside
	 * others from the same turn. See `createSlotLender`.
	 */
	| 'subagent';

export interface InferenceTicket {
	/** `<windowLabel>:<n>` — unique across windows. */
	id: string;
	/** Admission lane (`'local'`, `'remote:<url>'`, `'remote:<url>#<model>'`). */
	lane?: string;
	consumer: InferenceConsumer;
	state: 'waiting' | 'running';
	enqueuedAt: number;
}

export interface WithSlotOptions {
	consumer: InferenceConsumer;
	/**
	 * The remote backend this turn targets, if any (per-job remote model). When
	 * omitted the turn follows the global Settings backend. Used only to pick
	 * the admission lane — turns against different providers don't contend.
	 */
	backend?: BackendOverride;
	signal?: AbortSignal;
	onTicket?: (ticket: InferenceTicket) => void;
	onAdmitted?: () => void;
	/**
	 * A turn taking its slot back (`HeldSlot.reacquire`): called with the
	 * waiting ticket once it has waited 250 ms, and with null when it gets the
	 * slot or stops waiting. The counterpart of `onTicket` / `onAdmitted`.
	 */
	onRequeue?: (ticket: InferenceTicket | null) => void;
	/**
	 * `'background'` for a Home card's job: it waits while its lane has a
	 * foreground or prompt turn waiting, and takes a slot only when one stays
	 * free after it (a turn that gave its slot back for a long tool still
	 * counts as using it). `'prompt'` for a camera event being judged: it waits only for
	 * foreground turns on its lane and goes before background ones. Foreground
	 * otherwise.
	 */
	priority?: InferencePriority;
}

/** How a turn gives way to others on its lane; see `inference_queue.rs`. */
export type InferencePriority = 'foreground' | 'prompt' | 'background';

/** The slot a turn holds, which it can give back while a long tool runs. */
export interface HeldSlot {
	/** Whether the turn holds its slot right now. */
	readonly held: boolean;
	/** Give the slot back. A no-op when it isn't held. */
	release(): void;
	/**
	 * Take a slot again, ahead of the lane's waiting turns. Resolves at once
	 * when held; throws AbortError when the turn's signal fires first.
	 */
	reacquire(): Promise<void>;
}

/** How long a returning turn waits before it shows as queued again. */
const REQUEUE_NOTICE_MS = 250;

/**
 * Refresh the lease well inside the Rust-side TTL (5 min). 60 s gives a
 * comfortable margin even if a few beats are missed while the renderer is
 * busy streaming.
 */
const HEARTBEAT_INTERVAL_MS = 60_000;
const QUEUE_EVENT = 'inference://queue';

// --- window identity / request ids ----------------------------------------

let windowLabel: string | null = null;
function getWindowLabel(): string {
	if (windowLabel === null) {
		try {
			windowLabel = getCurrentWebviewWindow().label;
		} catch {
			// Non-Tauri context (tests) — a stable placeholder is fine.
			windowLabel = 'main';
		}
	}
	return windowLabel;
}

/**
 * Marks this renderer's lifetime in its request ids. The Rust queue outlives
 * a webview reload, and the counter restarts at 1, so without it a new
 * `main:1` could meet the old one's ticket before `reclaimOwnWindowSlots`
 * clears it, and fail as a duplicate id.
 */
let lifetime = `${Math.random().toString(36).slice(2, 8)}-`;
let reqCounter = 0;
function nextReqId(): string {
	reqCounter += 1;
	return `${getWindowLabel()}:${lifetime}${reqCounter}`;
}

/**
 * Resolve which admission *lane* a turn belongs to, and whether that lane's
 * provider admits concurrent turns. Lanes are scoped per inference provider so
 * a turn against one provider never blocks a turn against another: the single
 * local llama-server slot (`'local'` lane) is independent of any remote server.
 *
 * Which backend a turn targets (override vs Settings) is the descriptor
 * resolver's business; here we only map the resolved backend to a lane:
 * remote/OpenRouter backends get a per-URL lane whose concurrency follows
 * `descriptor.allowParallel` plus the slot count the server advertises (the
 * Settings "provider supports parallel
 * inference" toggle). A server that runs each model as its own instance
 * (`descriptor.laneModel`) gets a lane per model, so two models on one URL
 * don't share a slot count. The local lane admits as many turns as the local
 * llama-server has streams (Settings → Inference → Parallel streams, 1 by
 * default).
 */
function laneFor(backend?: BackendOverride): { lane: string; maxParallel: number | null } {
	const descriptor = resolveBackendDescriptor(backend);
	if (descriptor.kind === 'local') {
		return { lane: 'local', maxParallel: descriptor.parallelSlots ?? 1 };
	}
	const lane = descriptor.laneModel
		? `remote:${descriptor.baseUrl}#${descriptor.laneModel}`
		: `remote:${descriptor.baseUrl}`;
	if (!descriptor.allowParallel) return { lane, maxParallel: 1 };
	// A server that advertises N slots gets N. Unbounded only when the count
	// is unknown: exceeding a known slot count doesn't buy concurrency, it just
	// moves the queue inside the server where nothing can report it.
	return { lane, maxParallel: descriptor.parallelSlots };
}

/**
 * How many turns `backend`'s lane admits at once: 1 for a serialized lane
 * (the local llama-server by default), the slot count, or null when
 * the lane is parallel and its limit unknown.
 */
export function laneConcurrency(backend?: BackendOverride): number | null {
	return laneFor(backend).maxParallel;
}

/** The lane `backend`'s turns queue on: two turns share a slot count when it matches. */
export function laneKey(backend?: BackendOverride): string {
	return laneFor(backend).lane;
}

// --- cross-window queue snapshot (event-mirrored) -------------------------

interface RawTicket {
	id: string;
	lane?: string;
	consumer: InferenceConsumer;
	state: 'waiting' | 'running';
	enqueuedAt: number;
}

let snapshot = $state<InferenceTicket[]>([]);
let listenerStarted = false;
let gotEvent = false;
let unlisten: UnlistenFn | null = null;

function applySnapshot(tickets: RawTicket[]): void {
	snapshot = tickets.map((t) => ({
		id: t.id,
		lane: t.lane,
		consumer: t.consumer,
		state: t.state,
		enqueuedAt: t.enqueuedAt
	}));
}

/**
 * Subscribe to the broadcast once, and seed from a one-shot snapshot for a
 * window that joins while turns are already in flight. Events always win
 * over the late initial fetch.
 */
function ensureSnapshotListener(): void {
	if (listenerStarted) return;
	listenerStarted = true;
	void listen<RawTicket[]>(QUEUE_EVENT, (event) => {
		gotEvent = true;
		applySnapshot(event.payload);
	})
		.then((un) => {
			unlisten = un;
		})
		.catch((e) => console.warn('Inference queue events are not reaching this window:', e));
	void invoke<RawTicket[]>('inference_queue_snapshot')
		.then((tickets) => {
			if (!gotEvent) applySnapshot(tickets);
		})
		.catch(() => {});
}

/**
 * Reclaim any inference tickets the Rust queue still attributes to THIS
 * window from a previous renderer lifetime. A renderer crash or reload
 * (e.g. a webview blow-up while rendering a huge artifact) destroys the JS
 * context without firing the OS window-destroyed listener, so neither the
 * `inference_release` in withInferenceSlot's `finally` nor the primary
 * window-cleanup path runs — leaving a phantom "running" ticket that blocks
 * every new turn until the 5-min lease sweeper reclaims it. A freshly loaded
 * renderer owns no in-flight turns, so dropping all of its window's tickets
 * on startup is always safe and restores inference immediately. Call once
 * from app bootstrap.
 */
export async function reclaimOwnWindowSlots(): Promise<void> {
	try {
		await invoke('inference_release_window', { windowLabel: getWindowLabel() });
	} catch {
		// Non-Tauri context (tests / dev browser) — nothing to reclaim.
	}
}

export function getQueueSnapshot(): InferenceTicket[] {
	return snapshot;
}

export function getRunningCount(lane?: string): number {
	return snapshot.filter((t) => t.state === 'running' && (lane === undefined || t.lane === lane))
		.length;
}

// --- the gate -------------------------------------------------------------

/**
 * Run `fn` while holding a process-wide inference slot. Resolves once `fn`
 * resolves; releases the slot on success, error, or abort. `onTicket` fires
 * with the waiting ticket so the UI can render "waiting behind …";
 * `onAdmitted` fires when the slot is granted.
 *
 * `fn` gets the `HeldSlot`, so a turn can give the slot back while a long
 * tool runs and take one again before its next model call.
 *
 * Honors `signal`: aborting before admission cancels the queued waiter and
 * throws `AbortError` without ever calling `fn`. Aborting while `fn` runs is
 * `fn`'s responsibility to propagate; the slot is released regardless.
 */
export async function withInferenceSlot<T>(
	options: WithSlotOptions,
	fn: (slot: HeldSlot) => Promise<T>
): Promise<T> {
	const { consumer, backend, signal, onTicket, onAdmitted } = options;
	if (signal?.aborted) throw new DOMException('Aborted', 'AbortError');

	ensureSnapshotListener();

	const { lane, maxParallel } = laneFor(backend);

	let abortInitiated = false;
	const turn: TurnRequest = {
		reqId: nextReqId(),
		held: false,
		finished: false,
		aborted: () => abortInitiated || !!signal?.aborted
	};
	onTicket?.({ id: turn.reqId, consumer, state: 'waiting', enqueuedAt: Date.now() });

	// Heartbeat from enqueue (covers the waiting period too).
	const heartbeat = setInterval(() => {
		void invoke('inference_heartbeat', { reqId: turn.reqId }).catch(() => {});
	}, HEARTBEAT_INTERVAL_MS);

	let abortListener: (() => void) | null = null;
	if (signal) {
		abortListener = () => {
			abortInitiated = true;
			void invoke('inference_cancel', { reqId: turn.reqId }).catch(() => {});
		};
		signal.addEventListener('abort', abortListener);
	}

	try {
		await invoke('inference_acquire', {
			reqId: turn.reqId,
			consumer,
			lane,
			maxParallel,
			windowLabel: getWindowLabel(),
			priority: options.priority ?? 'foreground'
		});
		// Abort could have raced in between the grant and here.
		if (signal?.aborted) throw new DOMException('Aborted', 'AbortError');
		turn.held = true;
		onAdmitted?.();
		return await fn(heldSlot(turn, options));
	} catch (e) {
		// A cancelled/reclaimed acquire rejects; surface it as AbortError when
		// we (or the caller's signal) initiated the abort, so callers see a
		// consistent "Aborted" rather than the raw Rust string.
		if (turn.aborted()) throw new DOMException('Aborted', 'AbortError');
		throw e;
	} finally {
		// A tool that a stop left running may still call release() or
		// reacquire(); neither does anything now.
		turn.finished = true;
		turn.held = false;
		clearInterval(heartbeat);
		if (abortListener && signal) signal.removeEventListener('abort', abortListener);
		// Harmless no-op server-side if the ticket was never admitted.
		void invoke('inference_release', { reqId: turn.reqId }).catch(() => {});
	}
}

/** One turn's place in the queue, shared by `withInferenceSlot` and its `HeldSlot`. */
interface TurnRequest {
	/**
	 * The newest request: it changes when the turn takes a slot back, and
	 * every later heartbeat, cancel and release is for it.
	 */
	reqId: string;
	held: boolean;
	/** `withInferenceSlot` has returned. */
	finished: boolean;
	/** The turn was stopped. */
	aborted: () => boolean;
}

function heldSlot(turn: TurnRequest, options: WithSlotOptions): HeldSlot {
	const { consumer, backend } = options;
	let returning: Promise<void> | null = null;

	const takeBack = async (): Promise<void> => {
		// The id the slot was given back under: its reservation ends with this acquire.
		const released = turn.reqId;
		turn.reqId = nextReqId();
		const ticket: InferenceTicket = {
			id: turn.reqId,
			consumer,
			state: 'waiting',
			enqueuedAt: Date.now()
		};
		// A Settings change made while the tool ran applies, as it would to a
		// fresh turn.
		const { lane, maxParallel } = laneFor(backend);
		let noticed = false;
		const notice = setTimeout(() => {
			noticed = true;
			options.onRequeue?.(ticket);
		}, REQUEUE_NOTICE_MS);
		try {
			await invoke('inference_acquire', {
				reqId: turn.reqId,
				consumer,
				lane,
				maxParallel,
				windowLabel: getWindowLabel(),
				front: true,
				replaces: released,
				priority: options.priority ?? 'foreground'
			});
			if (turn.aborted() || turn.finished) throw new DOMException('Aborted', 'AbortError');
			turn.held = true;
			logDebug('inference', 'slot back', { consumer, waitedMs: Date.now() - ticket.enqueuedAt });
		} catch (e) {
			if (turn.aborted() || turn.finished) throw new DOMException('Aborted', 'AbortError');
			throw e;
		} finally {
			clearTimeout(notice);
			if (noticed) options.onRequeue?.(null);
		}
	};

	return {
		get held() {
			return turn.held;
		},
		release() {
			if (!turn.held || turn.finished) return;
			turn.held = false;
			// Keep the lane from card jobs while the tool runs.
			void invoke('inference_release', { reqId: turn.reqId, reserve: true }).catch(() => {});
			logDebug('inference', 'slot released', { consumer });
		},
		reacquire() {
			if (turn.held) return Promise.resolve();
			if (turn.finished || turn.aborted()) {
				return Promise.reject(new DOMException('Aborted', 'AbortError'));
			}
			// Two callers share one request rather than queueing two tickets.
			returning ??= takeBack().finally(() => {
				returning = null;
			});
			return returning;
		}
	};
}

/** What one borrower tells the lender. */
export interface LendOptions {
	/** Called once `fn` holds a slot. */
	onAdmitted?: () => void;
	/** Stops this borrower's wait for a slot; defaults to the turn's. */
	signal?: AbortSignal;
}

/**
 * Slots for the model calls tools make while their turn runs them side by
 * side (several research_url summaries at once).
 *
 * The turn already holds a slot, and it sits idle while tools run, so one
 * child at a time borrows it without a ticket. Every other child queues for
 * its own, so N concurrent summaries cost N slots — never more than the lane
 * admits. Only for parallel lanes: on a serialized lane a second child would
 * wait for the parent's slot, which is not released until the children
 * finish.
 *
 * A child with a slot of its own gets it as `fn`'s argument, to give back
 * while its own long tools run; the borrower gets none, since the parent's
 * slot isn't its to give back.
 */
export function createSlotLender(options: {
	backend?: BackendOverride;
	signal?: AbortSignal;
}): <T>(fn: (slot?: HeldSlot) => Promise<T>, opts?: LendOptions) => Promise<T> {
	let borrowed = false;
	return async <T>(fn: (slot?: HeldSlot) => Promise<T>, opts?: LendOptions): Promise<T> => {
		if (!borrowed) {
			borrowed = true;
			try {
				opts?.onAdmitted?.();
				return await fn();
			} finally {
				borrowed = false;
			}
		}
		return withInferenceSlot(
			{
				consumer: 'subagent',
				...options,
				// A child's own signal is tied to the turn's, so it covers both.
				signal: opts?.signal ?? options.signal,
				onAdmitted: opts?.onAdmitted
			},
			(slot) => fn(slot)
		);
	};
}

/** Test-only hook to reset module state between cases. */
export function _resetForTests(): void {
	snapshot = [];
	// Tests name requests `main:1`, `main:2`, …
	lifetime = '';
	reqCounter = 0;
	windowLabel = null;
	listenerStarted = false;
	gotEvent = false;
	if (unlisten) {
		unlisten();
		unlisten = null;
	}
}
