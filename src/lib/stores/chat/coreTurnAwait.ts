/**
 * Waiting on one `haruspex-core` turn: its streamed text, steps and usage as
 * `CoreEvent`s arrive, until the turn completes or fails.
 */

import type { CoreEvent } from '#lib/ipc/gen/CoreEvent.ts';
import type { AgentStopReason } from '#lib/agent/turnTypes.ts';
import { CoreTurnStream, type CoreRoundText } from '#lib/stores/chat/coreStream.ts';
import {
	registerCoreEventListener,
	registerResyncListener
} from '#lib/stores/coreEventBridge.svelte.ts';

import type { StepTask } from '#lib/ipc/gen/StepTask.ts';
import { logDebug } from '#lib/debugLog.ts';

export interface CoreToolStepUpdate {
	stepId: string;
	toolName: string;
	status: string;
	label: string | null;
	detail: string | null;
	images?: string[] | null;
	/** What the step shows beyond its label (a recall step's memories). */
	args?: Record<string, unknown> | null;
	/** A background task the call started, which the step follows. */
	task?: StepTask | null;
}

export interface CoreUsageUpdate {
	promptTokens: number;
	completionTokens: number;
	totalTokens: number;
	/** What the call cost in USD, when core knows it (OpenRouter, Anthropic). */
	cost?: number;
}

/** What a running turn has published up to event `seq` (`CodeTurnLive`). */
export interface CoreTurnTape {
	events: CoreEvent[];
	seq: number;
}

export interface AwaitCoreTurnOptions {
	sessionId: string;
	signal: AbortSignal;
	startTurn: () => Promise<string>;
	/**
	 * Ask core to stop the turn: true when it had one to stop, which then
	 * ends with `turnError`. False means core has no turn left whose end
	 * could still arrive, so the wait ends at once.
	 */
	cancelTurn: () => Promise<boolean>;
	onDelta: (fullText: string) => void;
	/**
	 * The model call in flight, apart from the calls before it: each new tool
	 * round starts it again. For a view that places a round's text with the
	 * steps it led to, where `onDelta` runs every round together.
	 */
	onRound?: (round: CoreRoundText) => void;
	onReasoningDelta?: (delta: string) => void;
	onUsage?: (usage: CoreUsageUpdate) => void;
	onStep?: (label: string | null) => void;
	onToolStep?: (step: CoreToolStepUpdate) => void;
	onContextNotice?: (detail: string) => void;
	/**
	 * The turn took the next `count` steering messages, oldest first: these,
	 * as stored content, whichever page sent them.
	 */
	onSteeringTaken?: (count: number, messages?: string[]) => void;
	/**
	 * What the turn published before this page came to it, read by the time
	 * `startTurn` resolves. It is applied first, then the events after it.
	 */
	tape?: () => CoreTurnTape | null;
	/** An event of one of the turn's subtasks, or its card's, from the tape. */
	onTapedSubtask?: (event: CoreEvent) => void;
	/** The tape has been applied: what comes now is new. */
	onCaughtUp?: () => void;
	/**
	 * The turn ended: why core stopped it (`agentStopReason` reads it), or
	 * null when the model finished on its own.
	 */
	onComplete?: (stopReason: string | null) => void;
	/**
	 * Whether core still runs the turn `startTurn` started. Asked when the
	 * event bus dropped events, which may have held the turn's end: a turn
	 * that is no longer running then rejects with `CoreTurnLostError`, where
	 * it would otherwise wait for an end that never comes.
	 */
	isRunning?: (turnId: string) => Promise<boolean>;
}

/**
 * The turn ended while the event bus was dropping events, so its end was
 * missed. Core has saved whatever answer it gave; read it back from there.
 */
export class CoreTurnLostError extends Error {
	constructor() {
		super('The turn ended, but this window missed how it ended.');
		this.name = 'CoreTurnLostError';
	}
}

/** The turn was stopped, and not by the page that waits for it. */
export class CoreTurnStoppedError extends Error {}

/**
 * What a core turn's stop reason means to a view: the step limit, an answer
 * cut off at the response limit, an early
 * stop (stuck, or a tool call the server kept refusing), or null when the
 * model finished on its own.
 */
export function agentStopReason(core: string | null | undefined): AgentStopReason | null {
	if (!core) return null;
	if (core === 'max_iterations') return 'max_iterations';
	if (core === 'length') return 'length';
	if (core.startsWith('stuck') || core.startsWith('tool_call_rejected')) return 'forced_stop';
	return null;
}

export function toCoreToolStepUpdate(
	event: Extract<CoreEvent, { type: 'toolStep' }>
): CoreToolStepUpdate {
	return {
		stepId: event.step_id,
		toolName: event.tool_name,
		status: event.status,
		label: event.label ?? null,
		detail: event.detail ?? null,
		images: event.images ?? null,
		args: (event.args as Record<string, unknown> | null | undefined) ?? null,
		task: event.task ?? null
	};
}

/** The streamed text of an event, kept in `acc`. False for any other event. */
function applyTextEvent(
	event: CoreEvent,
	opts: AwaitCoreTurnOptions,
	acc: CoreTurnStream
): boolean {
	if (event.type === 'tokenDelta') acc.text(event.delta);
	else if (event.type === 'reasoningDelta') {
		opts.onReasoningDelta?.(event.delta);
		acc.reasoning(event.delta);
	} else if (event.type === 'toolRoundStart') {
		acc.newRound();
		opts.onRound?.(acc.round);
		return true;
	} else return false;
	opts.onDelta(acc.display);
	opts.onRound?.(acc.round);
	return true;
}

/** An event that only tells a hook something, given to it. False for any other event. */
function applyNoticeEvent(event: CoreEvent, opts: AwaitCoreTurnOptions): boolean {
	if (event.type === 'usageUpdate') {
		opts.onUsage?.({
			promptTokens: event.prompt_tokens,
			completionTokens: event.completion_tokens,
			totalTokens: event.total_tokens,
			...(typeof event.cost === 'number' ? { cost: event.cost } : {})
		});
	} else if (event.type === 'toolStep') {
		opts.onStep?.(event.label ?? event.tool_name);
		opts.onToolStep?.(toCoreToolStepUpdate(event));
	} else if (event.type === 'steeringTaken') opts.onSteeringTaken?.(event.count, event.messages);
	else if (event.type === 'contextManaged') opts.onContextNotice?.(event.detail);
	else return false;
	return true;
}

function applyStreamEvent(
	event: CoreEvent,
	opts: AwaitCoreTurnOptions,
	acc: CoreTurnStream
): 'done' | Error | null {
	if (applyTextEvent(event, opts, acc) || applyNoticeEvent(event, opts)) return null;
	if (event.type === 'turnComplete') {
		opts.onComplete?.(event.stop_reason ?? null);
		return 'done';
	}
	if (event.type === 'turnError') {
		return event.cancelled ? new CoreTurnStoppedError(event.message) : new Error(event.message);
	}
	return null;
}

/**
 * The debug log's line for each model call core reports usage for, and for
 * each tool that starts: core logs neither to the window's log. `npm run
 * model-eval` counts a turn's requests, prompt sizes and tools from these
 * (`scripts/model-eval/log.mjs`); change the two together.
 */
export function logCoreTurnEvent(event: CoreEvent, sessionId: string, calls: { n: number }): void {
	if (event.type === 'usageUpdate') {
		calls.n++;
		logDebug('core', `model call #${calls.n}`, {
			session: sessionId,
			prompt_tokens: event.prompt_tokens,
			completion_tokens: event.completion_tokens
		});
	} else if (event.type === 'toolStep' && event.status === 'running') {
		logDebug('core', `tool start: ${event.tool_name}`, { session: sessionId });
	}
}

/** For each session whose turn is waited on here, how to stop waiting. */
const waits = new Map<string, () => void>();

/**
 * Stop waiting for `sessionId`'s turn, when the user has stopped it: it ends
 * here with an `AbortError` as soon as core has taken the stop, though a tool
 * of it may still be finishing there. Its later events are ignored.
 */
export function endStoppedTurn(sessionId: string): void {
	waits.get(sessionId)?.();
}

/**
 * A turn's own events, in order. A turn stopped before it can still be ending
 * in core, so an event that names another turn is left out, and those that
 * come before `start` says which turn this one is wait for it. A turn that
 * ran before this page came to it starts with its tape.
 */
function followTurnEvents(
	sessionId: string,
	onEvent: (event: CoreEvent) => void
): {
	start: (turnId: string, opts: Pick<AwaitCoreTurnOptions, 'tape' | 'onTapedSubtask'>) => void;
	stop: () => void;
} {
	let turnId: string | null = null;
	const early: { event: CoreEvent; seq: number }[] = [];
	const deliver = (event: CoreEvent) => {
		if (!('turn_id' in event) || event.turn_id === turnId) onEvent(event);
	};
	const ofSubtask = (event: CoreEvent) =>
		event.type === 'subtaskUpdate' ||
		('session_id' in event && event.session_id.startsWith(`${sessionId}#`));
	const stop = registerCoreEventListener((event, seq) => {
		if (!('session_id' in event)) return;
		if (turnId === null) {
			if (event.session_id === sessionId || ofSubtask(event)) early.push({ event, seq });
		} else if (event.session_id === sessionId) deliver(event);
	});
	return {
		stop,
		start: (id, { tape: read, onTapedSubtask }) => {
			turnId = id;
			const tape = read?.() ?? null;
			const since = early.splice(0).filter(({ seq }) => !tape || seq > tape.seq);
			for (const event of [...(tape?.events ?? []), ...since.map((e) => e.event)]) {
				if (!ofSubtask(event)) deliver(event);
				// Outside a tape, whoever keeps the cards has had these.
				else if (tape) onTapedSubtask?.(event);
			}
		}
	};
}

/**
 * Stop, for one turn. A turn core still runs ends with `turnError`; one it no
 * longer knows (its end was lost, or never sent) ends here, through `end`.
 * Before the ack core may not have the turn yet, so the ack asks again.
 */
function turnStopper(opts: AwaitCoreTurnOptions, started: () => boolean, end: () => void) {
	/** Core has answered a stop asked for after it had the turn. */
	let taken = false;
	let leaving = false;
	const cancel = () => {
		const hadTurn = started();
		void opts
			.cancelTurn()
			.catch(() => false)
			.then((cancelled) => {
				if (!hadTurn) return;
				taken = true;
				if (!cancelled || leaving) end();
			});
	};
	/** Not before core took the stop: it names only the session, so one still on its way would stop the turn that comes next. */
	const leave = () => {
		if (!opts.signal.aborted) return;
		leaving = true;
		if (taken) end();
	};
	return { cancel, leave };
}

/**
 * Execute a single Rust-core turn and resolve when `turnComplete` or
 * `turnError` arrives on `coreEventBridge` (forwarding `signal` aborts).
 */
export async function awaitCoreTurn(opts: AwaitCoreTurnOptions): Promise<string> {
	const acc = new CoreTurnStream();
	const calls = { n: 0 };

	return new Promise<string>((resolve, reject) => {
		let settled = false;
		let turnId: string | null = null;
		let resyncPending = false;
		/** End the wait, once: false when it had ended. */
		const settle = (): boolean => {
			if (settled) return false;
			settled = true;
			if (waits.get(opts.sessionId) === stopper.leave) waits.delete(opts.sessionId);
			events.stop();
			unsubResync();
			opts.signal.removeEventListener('abort', stopper.cancel);
			return true;
		};
		const fail = (error: unknown) => {
			if (settle()) reject(error);
		};
		const stopper = turnStopper(
			opts,
			() => turnId !== null,
			() => fail(new DOMException('Aborted', 'AbortError'))
		);
		waits.set(opts.sessionId, stopper.leave);
		opts.signal.addEventListener('abort', stopper.cancel, { once: true });
		const checkStillRunning = (id: string) => {
			void opts
				.isRunning?.(id)
				.catch(() => true)
				.then((running) => {
					if (!running) fail(new CoreTurnLostError());
				});
		};
		const unsubResync = registerResyncListener(() => {
			if (turnId) checkStillRunning(turnId);
			else resyncPending = true;
		});
		const events = followTurnEvents(opts.sessionId, (event) => {
			if (settled) return;
			logCoreTurnEvent(event, opts.sessionId, calls);
			const outcome = applyStreamEvent(event, opts, acc);
			if (outcome === 'done') {
				if (settle()) resolve(acc.fullText);
			} else if (outcome !== null) fail(outcome);
		});
		void opts.startTurn().then((id) => {
			turnId = id;
			events.start(id, opts);
			if (settled) return;
			opts.onCaughtUp?.();
			if (opts.signal.aborted) stopper.cancel();
			else if (resyncPending) checkStillRunning(id);
		}, fail);
	});
}
