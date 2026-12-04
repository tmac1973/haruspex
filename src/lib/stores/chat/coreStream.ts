/**
 * The text a `haruspex-core` turn streams, as the window keeps it: the whole
 * turn's, and the model call in flight on its own.
 */

import { appendStreamDelta, createThinkStreamState } from '#lib/agent/thinkStream.ts';

/** One model call's output so far. */
export interface CoreRoundText {
	/** Reasoning in `<think>` tags, then the text, as a stream shows it. */
	display: string;
	/** The text alone. */
	text: string;
	/** The reasoning alone. */
	reasoning: string;
}

const EMPTY_ROUND: CoreRoundText = { display: '', text: '', reasoning: '' };

export class CoreTurnStream {
	/** Every text delta of the turn, in order. */
	fullText = '';
	/** Every round's reasoning and text together, as a stream shows them. */
	display = '';
	/** The model call in flight. */
	round: CoreRoundText = EMPTY_ROUND;
	private think = createThinkStreamState();
	private roundThink = createThinkStreamState();

	text(delta: string): void {
		this.fullText += delta;
		this.display = appendStreamDelta(this.display, { content: delta }, this.think);
		this.round = {
			display: appendStreamDelta(this.round.display, { content: delta }, this.roundThink),
			text: this.round.text + delta,
			reasoning: this.round.reasoning
		};
	}

	reasoning(delta: string): void {
		this.display = appendStreamDelta(this.display, { reasoning: delta }, this.think);
		this.round = {
			display: appendStreamDelta(this.round.display, { reasoning: delta }, this.roundThink),
			text: this.round.text,
			reasoning: this.round.reasoning + delta
		};
	}

	/** A new model call starts. */
	newRound(): void {
		this.round = EMPTY_ROUND;
		this.roundThink = createThinkStreamState();
	}
}
