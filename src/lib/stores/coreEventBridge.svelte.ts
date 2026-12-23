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

async function handleBrowserAskUser(
	promptId: string,
	payload: Record<string, unknown>
): Promise<void> {
	const answer = await askUserQuestion(coreQuestionRequest(payload));
	await rpc.core_interaction_reply({
		requestId: promptId,
		ok: true,
		payload: { answer: coreAnswerText(answer) }
	});
}

/** Answer a prompt with the dialog its kind has in this page, as the desktop window does. */
async function replyTo(promptId: string, payload: unknown): Promise<void> {
	await rpc.core_interaction_reply({ requestId: promptId, ok: true, payload });
}

async function handleBrowserPrompt(
	event: Extract<CoreEvent, { type: 'promptRequest' }>
): Promise<void> {
	if (isTauriRuntime()) return;
	const payload =
		typeof event.payload === 'object' && event.payload !== null
			? (event.payload as Record<string, unknown>)
			: {};
	try {
		if (event.kind === 'ask_user') {
			await handleBrowserAskUser(event.prompt_id, payload);
		} else if (event.kind === 'request_approval') {
			await replyTo(event.prompt_id, await routeCoreApproval(payload));
		} else if (event.kind === 'request_checkpoint') {
			await replyTo(event.prompt_id, await routeCoreCheckpoint(payload));
		} else if (event.kind === 'resolve_file_conflict') {
			await replyTo(event.prompt_id, await routeCoreFileConflict(payload));
		}
	} catch (e) {
		await rpc.core_interaction_reply({
			requestId: event.prompt_id,
			ok: false,
			payload: null,
			error: errMessage(e)
		});
	}
}

function dispatchEnvelope(envelope: SequencedEvent): void {
	lastSeq = Math.max(lastSeq, Number(envelope.seq));
	if (envelope.event.type === 'promptRequest') {
		void handleBrowserPrompt(envelope.event);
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
