/**
 * One Chat conversation's turn state: whether a turn runs, waits for the
 * model or for the server to start, what it has streamed so far, and how the
 * last one failed. Each conversation has its own, so turns in different
 * conversations run side by side, each with its own Stop and error banner.
 *
 * Display and control only: the conversation's messages and steps live on
 * the `Conversation` in the chat store.
 */

import type { CheckpointDecision, CheckpointEvent, SteeringMessage } from '#lib/agent/turnTypes.ts';
import { CheckpointGate } from '#lib/agent/checkpointGate.ts';

export class ChatRun {
	/**
	 * Messages sent into the running turn that its next step has not taken
	 * yet. Core holds them, so they can't be taken back.
	 */
	steering = $state.raw<SteeringMessage[]>([]);
	/** Messages the running turn has taken, which core saves; the thread shows them once it ends. */
	steeringDelivered = $state<SteeringMessage[]>([]);
	/**
	 * Steering the turn ended without delivering (stopped, or typed after
	 * its last step), for the input box to take back.
	 */
	returnedText = $state<string[]>([]);
	returnedImages = $state<string[]>([]);
	/** A turn is running, or waiting for an inference slot. */
	generating = $state(false);
	/** The turn is waiting for an inference slot. */
	waitingForSlot = $state(false);
	/** The user's message waits for llama-server to finish starting. */
	queuedForStartup = $state(false);
	compacting = $state(false);
	/** The answer so far. */
	streamingContent = $state('');
	/**
	 * Set when the pre-send guard had to reduce history to fit the model's
	 * context window. Shown inline in the thread, cleared at the next turn.
	 */
	contextNotice = $state<string | null>(null);
	errorMessage = $state<string | null>(null);
	/**
	 * Turn id of the agent run that produced the error, for the "copy debug
	 * log for this failure" button.
	 */
	errorTurnId = $state<number | null>(null);
	/**
	 * The last turn ended in a retryable failure. The user message is already
	 * in history, so a retry just re-runs the turn against it.
	 */
	lastTurnFailed = $state(false);

	/**
	 * The last message sent was said aloud, so the turn is told that its reply
	 * is read aloud. A typed message, a retry and the turn's end clear it.
	 */
	spoken = false;
	/** Core was told so of the turn that runs, or ran last. */
	aloud = false;
	currentTurnId: number | null = null;
	abortController: AbortController | null = null;
	/** Active mid-turn step-limit or stuckness checkpoint awaiting user action. */
	checkpoint = $state<CheckpointEvent | null>(null);
	private checkpointGate = new CheckpointGate((e) => {
		this.checkpoint = e;
	});

	/** Anything in flight: a turn, a queued send, or a summary being made. */
	get busy(): boolean {
		return this.generating || this.queuedForStartup || this.compacting;
	}

	clearError(): void {
		this.errorMessage = null;
		this.errorTurnId = null;
		this.lastTurnFailed = false;
	}

	/** Start a turn: fresh stream, no error, a new abort controller. */
	begin(turnId: number): AbortSignal {
		this.generating = true;
		this.streamingContent = '';
		this.steeringDelivered = [];
		this.clearError();
		this.currentTurnId = turnId;
		this.abortController = new AbortController();
		return this.abortController.signal;
	}

	/** Record a failure the user can retry. */
	fail(message: string, turnId: number | null): void {
		this.errorMessage = message;
		this.errorTurnId = turnId;
		this.lastTurnFailed = true;
		this.spoken = false;
	}

	/**
	 * End the turn that owns `signal`. A turn cancelled and replaced while it
	 * was still unwinding must not clear the new turn's state.
	 */
	end(signal: AbortSignal): void {
		if (this.abortController !== null && this.abortController.signal !== signal) return;
		this.checkpointGate.cancel();
		this.generating = false;
		this.waitingForSlot = false;
		this.streamingContent = '';
		this.steeringDelivered = [];
		this.abortController = null;
		this.spoken = false;
	}

	/** Pause for a user checkpoint decision on this conversation's active turn. */
	awaitCheckpoint(
		event: CheckpointEvent,
		...signals: (AbortSignal | undefined)[]
	): Promise<CheckpointDecision> {
		return this.checkpointGate.prompt(event, ...signals);
	}

	/** Resolve the active checkpoint with the user's decision. */
	resolveCheckpoint(decision: CheckpointDecision): boolean {
		return this.checkpointGate.resolve(decision);
	}

	/** A message sent into the running turn, for its next step. */
	steer(message: SteeringMessage): void {
		this.steering = [...this.steering, message];
	}

	/**
	 * The turn refused `message` (it had ended): it is no longer waiting. False
	 * when the turn's end already took it.
	 */
	unsteer(message: SteeringMessage): boolean {
		const waiting = this.steering.includes(message);
		this.steering = this.steering.filter((m) => m !== message);
		return waiting;
	}

	/** Words said aloud that the turn refused, to send once it has ended. */
	private refusedSpeech: SteeringMessage[] = [];

	/** Keep `message` for `takeSteering`, apart from what the turn may still take. */
	sendAfterTurn(message: SteeringMessage): void {
		this.refusedSpeech = [...this.refusedSpeech, message];
	}

	/**
	 * The turn took the next `count` messages, oldest first. `said` is what
	 * they say, when core tells: another page may have sent some of them.
	 */
	steeringTaken(count: number, said?: SteeringMessage[]): void {
		const waiting = [...this.steering];
		const taken = said
			? said.map((m) => {
					const mine = waiting.findIndex((w) => w.text === m.text);
					return mine < 0 ? m : waiting.splice(mine, 1)[0];
				})
			: waiting.splice(0, count);
		this.steering = waiting;
		this.steeringDelivered = [...this.steeringDelivered, ...taken];
	}

	/**
	 * Answer the checkpoint with the user's words. The turn takes them as it
	 * goes on, and doesn't report them as taken steering.
	 */
	guide(message: SteeringMessage): void {
		this.steeringDelivered = [...this.steeringDelivered, message];
		this.resolveCheckpoint({ action: 'continue', steering: message });
	}

	/** Take the messages the turn never took, as it ends. */
	takeSteering(): SteeringMessage[] {
		const steers = [...this.steering, ...this.refusedSpeech];
		this.steering = [];
		this.refusedSpeech = [];
		return steers;
	}

	/** Give steering the model never saw back to the input box. */
	handBack(steers: SteeringMessage[]): void {
		for (const m of steers) {
			if (m.text) this.returnedText = [...this.returnedText, m.text];
			if (m.images?.length) this.returnedImages = [...this.returnedImages, ...m.images];
		}
	}

	/** Take what was handed back, clearing it. */
	takeReturned(): { text: string[]; images: string[] } {
		const out = { text: this.returnedText, images: this.returnedImages };
		this.returnedText = [];
		this.returnedImages = [];
		return out;
	}

	/**
	 * Stop whatever is in flight. A send queued for startup is unqueued and
	 * left as a retryable failure: its message is already in history.
	 */
	cancel(): void {
		if (this.queuedForStartup) {
			this.queuedForStartup = false;
			this.fail('Cancelled before the model started.', null);
			return;
		}
		this.spoken = false;
		this.checkpointGate.cancel();
		this.abortController?.abort();
		this.abortController = null;
		this.generating = false;
		this.waitingForSlot = false;
	}
}
