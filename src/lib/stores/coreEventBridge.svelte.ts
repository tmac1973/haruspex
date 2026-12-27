import { subscribeCoreEvents } from '#lib/ipc/events.ts';
import type { CoreEvent } from '#lib/ipc/gen/CoreEvent.ts';
import type { SequencedEvent } from '#lib/ipc/gen/SequencedEvent.ts';
import { rpc } from '#lib/ipc/rpc.ts';
import { isTauriRuntime } from '#lib/ipc/transport.ts';
import {
	routeCoreApproval,
	routeCoreCheckpoint,
	routeCoreFileConflict
} from '#lib/delegates/approvalRouter.ts';
import { askUserQuestion } from '#lib/stores/userQuestion.svelte.ts';
import { coreAnswerText, coreQuestionRequest } from '#lib/delegates/userQuestionReply.ts';
import { errMessage } from '#lib/utils/error.ts';

export type CoreEventListener = (event: CoreEvent, seq: number) => void;
export type ResyncListener = (lastSeq: number) => void;

// Non-reactive callback registries (kept outside `$state`).
// eslint-disable-next-line svelte/prefer-svelte-reactivity
const eventListeners = new Set<CoreEventListener>();
// eslint-disable-next-line svelte/prefer-svelte-reactivity
const resyncListeners = new Set<ResyncListener>();

let stopFn: (() => void) | null = null;
let started = false;
let lastSeq = $state(0);

export function getLastCoreEventSeq(): number {
	return lastSeq;
}

export function registerCoreEventListener(listener: CoreEventListener): () => void {
	eventListeners.add(listener);
	return () => {
		eventListeners.delete(listener);
	};
}

export function registerResyncListener(listener: ResyncListener): () => void {
	resyncListeners.add(listener);
	return () => {
		resyncListeners.delete(listener);
	};
}

/** Prompts whose dialog is open, or waits its turn, in this page. */
// eslint-disable-next-line svelte/prefer-svelte-reactivity
const asking = new Map<string, AbortController>();

/** Prompts core has said are answered, so a tape read just before asks none of them again. */
// eslint-disable-next-line svelte/prefer-svelte-reactivity
const answered = new Set<string>();

/** Answer a prompt with the dialog its kind has in this page, as the desktop window does. */
async function askHere(
	kind: string,
	payload: Record<string, unknown>,
	signal: AbortSignal
): Promise<unknown> {
	if (kind === 'ask_user') {
		const answer = await askUserQuestion(coreQuestionRequest(payload), signal);
		return { answer: coreAnswerText(answer) };
	}
	if (kind === 'resolve_file_conflict') return routeCoreFileConflict(payload, signal);
	return kind === 'request_approval'
		? routeCoreApproval(payload, signal)
		: routeCoreCheckpoint(payload, signal);
}

const PROMPT_KINDS = [
	'ask_user',
	'request_approval',
	'request_checkpoint',
	'resolve_file_conflict'
];

async function handleBrowserPrompt(
	event: Extract<CoreEvent, { type: 'promptRequest' }>
): Promise<void> {
	if (isTauriRuntime() || !PROMPT_KINDS.includes(event.kind)) return;
	const payload =
		typeof event.payload === 'object' && event.payload !== null
			? (event.payload as Record<string, unknown>)
			: {};
	const asked = new AbortController();
	asking.set(event.prompt_id, asked);
	try {
		const reply = await askHere(event.kind, payload, asked.signal);
		// Answered elsewhere, or its turn stopped: nobody waits for this one.
		if (asked.signal.aborted) return;
		await rpc.core_interaction_reply({ requestId: event.prompt_id, ok: true, payload: reply });
	} catch (e) {
		if (asked.signal.aborted) return;
		await rpc.core_interaction_reply({
			requestId: event.prompt_id,
			ok: false,
			payload: null,
			error: errMessage(e)
		});
	} finally {
		asking.delete(event.prompt_id);
	}
}

/** Ask what a turn this page has just come to still waits for (its tape's prompts). */
export function askOpenPrompts(events: CoreEvent[]): void {
	for (const event of events) {
		if (event.type !== 'promptRequest') continue;
		if (asking.has(event.prompt_id) || answered.has(event.prompt_id)) continue;
		void handleBrowserPrompt(event);
	}
}

function dispatchEnvelope(envelope: SequencedEvent): void {
	lastSeq = Math.max(lastSeq, Number(envelope.seq));
	if (envelope.event.type === 'promptRequest') {
		void handleBrowserPrompt(envelope.event);
	} else if (envelope.event.type === 'promptResolved') {
		answered.add(envelope.event.prompt_id);
		asking.get(envelope.event.prompt_id)?.abort();
	}
	for (const listener of eventListeners) {
		listener(envelope.event, Number(envelope.seq));
	}
}

function dispatchResync(seq: number): void {
	lastSeq = Math.max(lastSeq, seq);
	for (const listener of resyncListeners) {
		listener(seq);
	}
}

/**
 * Start the global `haruspex-core` EventBus bridge (idempotent).
 * Works over Tauri `listen('core-event')` on Desktop and `EventSource('/api/v1/events')` in Browser.
 */
export async function startCoreEventBridge(): Promise<void> {
	if (started) return;
	started = true;
	stopFn = await subscribeCoreEvents(dispatchEnvelope, dispatchResync);
}

export function stopCoreEventBridge(): void {
	stopFn?.();
	stopFn = null;
	started = false;
}

/** Test helper: inject a synthetic CoreEvent envelope into all listeners. */
export function __emitCoreEventForTest(event: CoreEvent, seq = lastSeq + 1): void {
	if (event.type === 'resyncRequired') {
		dispatchResync(Number(event.last_seq));
		return;
	}
	dispatchEnvelope({ seq, event });
}
