/**
 * One session's turns, as a spoken conversation follows them: the reply's
 * text while it streams, what the turn is doing, and how it ends. Chat, Shell,
 * Code and notebooks all run their turns in core, so this serves each of them,
 * in the window and in a browser.
 */
import type { CoreEvent } from '#lib/ipc/gen/CoreEvent.ts';
import { toCoreToolStepUpdate, type CoreToolStepUpdate } from '#lib/stores/chat/coreTurnAwait.ts';
import {
	registerCoreEventListener,
	registerResyncListener
} from '#lib/stores/coreEventBridge.svelte.ts';

export interface TurnEventHandlers {
	/** More of the reply. Reasoning that the server sends apart never comes here. */
	text(delta: string): void;
	/**
	 * The text before this is whole. Sent as each model call starts, and as the
	 * first tool of a call starts, so words said before a tool don't wait for it.
	 */
	round(): void;
	/** A tool call started, reported progress or ended. */
	step(step: CoreToolStepUpdate): void;
	/** The model was given this many of the messages sent during the turn. */
	steered(count: number): void;
	/** Events were lost, so part of a reply, or its end, may be missing. */
	missed(): void;
	/** The turn ended with an answer; `stopReason` is core's when it cut the turn short. */
	done(stopReason: string | null): void;
	/** The turn ended without one. `cancelled` when it was stopped, by whoever. */
	failed(how: { cancelled: boolean; message: string }): void;
}

type TurnEvent = Extract<CoreEvent, { session_id: string; turn_id: string }>;

/**
 * Tells an event of a turn that a newer one has replaced. A stopped turn can
 * still be ending, behind a tool that is slow to stop, when the next one has
 * started: its end must not pass for the new turn's.
 */
function replacedTurns(): (turnId: string) => boolean {
	let current: string | null = null;
	const replaced = new Set<string>();
	return (turnId) => {
		if (turnId === current) return false;
		if (replaced.has(turnId)) return true;
		if (current !== null) replaced.add(current);
		current = turnId;
		return false;
	};
}

/**
 * Follow the turns of the session `sessionId` names, until the returned
 * function is called. The id is asked for on each event, because a Shell tab's
 * changes when its terminal starts.
 */
export function turnEvents(sessionId: () => string, handlers: TurnEventHandlers): () => void {
	const isReplaced = replacedTurns();
	/** Text has come that no `round` has ended. */
	let textOpen = false;
	const endText = () => {
		textOpen = false;
		handlers.round();
	};
	const handle = (event: TurnEvent) => {
		switch (event.type) {
			case 'tokenDelta':
				// Text of a call whose words are not the answer.
				if (event.provisional) return;
				textOpen = true;
				return handlers.text(event.delta);
			case 'toolRoundStart':
				return endText();
			case 'toolStep':
				// A tool's first event is always this one; the others end nothing.
				if (textOpen && event.status === 'running') endText();
				return handlers.step(toCoreToolStepUpdate(event));
			case 'steeringTaken':
				return handlers.steered(event.count);
			case 'turnComplete':
				textOpen = false;
				return handlers.done(event.stop_reason ?? null);
			case 'turnError':
				textOpen = false;
				return handlers.failed({ cancelled: event.cancelled, message: event.message });
		}
	};
	const stopEvents = registerCoreEventListener((event) => {
		if (!('session_id' in event && 'turn_id' in event)) return;
		if (event.session_id !== sessionId() || isReplaced(event.turn_id)) return;
		handle(event);
	});
	const stopResyncs = registerResyncListener(() => handlers.missed());
	return () => {
		stopEvents();
		stopResyncs();
	};
}
