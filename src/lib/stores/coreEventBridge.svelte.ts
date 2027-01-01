import { hasSessionCheckpointHandler } from '#lib/agent/checkpointGate.ts';
import { subscribeCoreEvents } from '#lib/ipc/events.ts';
import type { CoreEvent } from '#lib/ipc/gen/CoreEvent.ts';
import type { SequencedEvent } from '#lib/ipc/gen/SequencedEvent.ts';
import { rpc } from '#lib/ipc/rpc.ts';
import { isTauriRuntime } from '#lib/ipc/transport.ts';
import {
	routeCoreApproval,
	routeCoreCheckpoint,
	routeCoreFileConflict,
	routeCoreReviewEditor
} from '#lib/delegates/approvalRouter.ts';
import type { PromptOrigin } from '#lib/stores/approvalQueue.svelte.ts';
import { browserOrigin } from '#lib/stores/browserPrompts.ts';
import { askUserQuestion } from '#lib/stores/userQuestion.svelte.ts';
import { coreAnswerText, coreQuestionRequest } from '#lib/delegates/userQuestionReply.ts';
import { errMessage, isAbortError } from '#lib/utils/error.ts';

export type CoreEventListener = (event: CoreEvent, seq: number) => void;
export type ResyncListener = (lastSeq: number) => void;

// Non-reactive callback registries (kept outside `$state`).
// eslint-disable-next-line svelte/prefer-svelte-reactivity
const eventListeners = new Set<CoreEventListener>();
// eslint-disable-next-line svelte/prefer-svelte-reactivity
const resyncListeners = new Set<ResyncListener>();

/** How long a page waits for the event stream before it goes on without. */
const STREAM_WAIT_MS = 5_000;

let streamOpen = () => {};
const opened = new Promise<void>((resolve) => (streamOpen = resolve));

/**
 * Resolves once core's events reach this page, so that what is read from core
 * after it has no gap before the first of them. Not later than a few seconds:
 * a stream that is slow to open is no reason to show nothing.
 */
export function coreEventsOpen(): Promise<void> {
	return Promise.race([opened, new Promise<void>((r) => setTimeout(r, STREAM_WAIT_MS))]);
}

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

/**
 * Answer a prompt with the dialog its kind has in this page, as the desktop
 * window does for its own turns. `origin` names the browser in the window.
 */
async function askHere(
	kind: string,
	payload: Record<string, unknown>,
	signal: AbortSignal,
	origin?: PromptOrigin
): Promise<unknown> {
	if (kind === 'ask_user') {
		const request = { ...coreQuestionRequest(payload), ...(origin ? { origin } : {}) };
		return { answer: coreAnswerText(await askUserQuestion(request, signal)) };
	}
	if (kind === 'resolve_file_conflict') return routeCoreFileConflict(payload, signal, origin);
	if (kind === 'open_review_editor') return routeCoreReviewEditor(payload, signal, origin);
	return kind === 'request_approval'
		? routeCoreApproval(payload, signal, origin)
		: routeCoreCheckpoint(payload, signal);
}

const PROMPT_KINDS = [
	'ask_user',
	'request_approval',
	'request_checkpoint',
	'resolve_file_conflict',
	'open_review_editor'
];

type PromptRequest = Extract<CoreEvent, { type: 'promptRequest' }>;

/** A Shell turn's thread is only in the page that sent it: after a reload nobody could answer it. */
const isShellTurn = ({ payload }: PromptRequest): boolean =>
	((payload as { turnId?: string } | null)?.turnId ?? '').startsWith('shell-turn-');

/**
 * A checkpoint is asked where its turn shows, and every page of the user hears
 * of it. A page that neither runs nor follows the turn leaves it: an answer
 * from here would be taken for the user's, while another page asks them. The
 * next page to come to the turn asks it from the turn's tape
 * (`askOpenPrompts`). A Shell turn's is still answered (wrap up), but not by
 * the desktop's window, which never runs a browser's.
 */
const leaveToAnotherPage = (event: PromptRequest): boolean =>
	event.kind === 'request_checkpoint' &&
	!hasSessionCheckpointHandler(event.session_id) &&
	(isTauriRuntime() || !isShellTurn(event));

/**
 * The checkpoint's bar closed without an answer: the turn was stopped, which
 * core knows, or this page only followed it and it still waits.
 */
const closedUnanswered = (event: PromptRequest, e: unknown): boolean =>
	event.kind === 'request_checkpoint' && isAbortError(e) && !isShellTurn(event);

/**
 * Ask what a browser's turn waits for: in the user's pages, and in the
 * desktop's window, which says that a browser asks (`browserOrigin`). A step
 * limit shows with its turn there, as in a page.
 */
async function handleBrowserPrompt(event: PromptRequest): Promise<void> {
	if (!PROMPT_KINDS.includes(event.kind) || leaveToAnotherPage(event)) return;
	const payload =
		typeof event.payload === 'object' && event.payload !== null
			? (event.payload as Record<string, unknown>)
			: {};
	const asked = new AbortController();
	asking.set(event.prompt_id, asked);
	try {
		let origin: PromptOrigin | undefined;
		if (isTauriRuntime()) {
			const from = await browserOrigin(event.session_id, asked.signal);
			if (!from) return;
			origin = from;
		}
		const reply = await askHere(event.kind, payload, asked.signal, origin);
		// Answered elsewhere, or its turn stopped: nobody waits for this one.
		if (asked.signal.aborted) return;
		await rpc.core_interaction_reply({ requestId: event.prompt_id, ok: true, payload: reply });
	} catch (e) {
		if (asked.signal.aborted || closedUnanswered(event, e)) return;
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
		// One that still waits is sent again when the stream reconnects.
		if (!asking.has(envelope.event.prompt_id)) void handleBrowserPrompt(envelope.event);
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
	stopFn = await subscribeCoreEvents(dispatchEnvelope, dispatchResync, streamOpen);
	if (!isTauriRuntime()) return;
	// Asked before this window opened.
	void rpc
		.browser_prompts_open()
		.then(askOpenPrompts)
		.catch((e: unknown) => console.warn("reading the browsers' questions:", errMessage(e)));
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
