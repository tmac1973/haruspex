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

/** What only a turn that hasn't been stopped sends. */
const RUNNING = ['toolRoundStart', 'steeringTaken', 'tokenDelta'];
const ENDS = ['turnComplete', 'turnError'];

/**
 * Which of a session's turns is the current one. A stopped turn can still be
 * ending, behind a tool that is slow to stop, when the next one has started:
 * its end must not pass for the new turn's. It calls the model no more, so its
 * last steps and its end never make it the current one, also when nothing was
 * heard of it before.
 */
class CurrentTurn {
	/** Null when there is none, or when it isn't certain: any turn is heard then. */
	private id: string | null = null;
	/** Turns that have ended, or that a newer one has replaced. */
	private readonly past = new Set<string>();

	/** Its end may never come. */
	forget(): void {
		this.id = null;
	}

	/** Whether `event` is to be heard. */
	takes({ type, turn_id }: TurnEvent): boolean {
		if (this.past.has(turn_id)) return false;
		if (turn_id !== this.id && RUNNING.includes(type)) {
			if (this.id !== null) this.past.add(this.id);
			this.id = turn_id;
		}
		if (this.id !== null && turn_id !== this.id) return false;
		if (ENDS.includes(type)) {
			this.past.add(turn_id);
			this.id = null;
		}
		return true;
	}
}

/**
 * Follow the turns of the session `sessionId` names, until the returned
 * function is called. The id is asked for on each event, because a Shell tab's
 * changes when its terminal starts.
 */
export function turnEvents(sessionId: () => string, handlers: TurnEventHandlers): () => void {
	const current = new CurrentTurn();
	let session = sessionId();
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
		const id = sessionId();
		if (id !== session) current.forget();
		session = id;
		if (event.session_id === id && current.takes(event)) handle(event);
	});
	const stopResyncs = registerResyncListener(() => {
		current.forget();
		handlers.missed();
	});
	return () => {
		stopEvents();
		stopResyncs();
	};
}
