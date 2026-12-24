/**
 * Where a Shell turn's text goes in the assistant's log. A turn is many model
 * calls, and core streams what they all write as one text: shown whole, it
 * sat under every step of the turn and each new step pushed it down. Here
 * each step takes the text written since the last one (`lead`), which the log
 * draws above it, and only what no step has taken yet is the answer.
 */

import { splitRoundForDisplay, toolRoundText } from '#lib/agent/textToolCalls.ts';
import type { SearchStep } from '#lib/agent/turnTypes.ts';
import { applyCoreToolStep, type CoreToolStepUpdate } from '#lib/stores/chat/coreDriver.ts';
import type { CoreRoundText } from '#lib/stores/chat/coreStream.ts';

/** Texts as paragraphs of one, leaving out the empty ones. */
export function joinTexts(texts: string[]): string {
	return texts.filter((t) => t.trim()).join('\n\n');
}

export class TurnText {
	/** What earlier model calls wrote that no step has taken: they ran no tool. */
	private earlier: string[] = [];
	private call: CoreRoundText = { display: '', text: '', reasoning: '' };
	/** How much of this call's text is taken. */
	private callTaken = 0;
	/** How much of the whole turn's text is taken. */
	private taken = 0;

	/** The texts no step has taken, one for each call that wrote some. */
	private get waiting(): string[] {
		const now = this.call.text.slice(this.callTaken);
		return now ? [...this.earlier, now] : this.earlier;
	}

	/** The model call in flight, as `awaitCoreTurn` reports it: what to show as streaming. */
	onRound(next: CoreRoundText): string {
		// A new call starts empty.
		if (!next.display) {
			this.earlier = this.waiting;
			this.callTaken = 0;
		}
		this.call = next;
		const now =
			this.callTaken > 0
				? next.text.slice(this.callTaken)
				: splitRoundForDisplay(next.display).text;
		return joinTexts([...this.earlier.map(toolRoundText), now]);
	}

	/** `steps` with `step` applied: one new to the turn takes the text before it. */
	place(steps: SearchStep[], step: CoreToolStepUpdate): SearchStep[] {
		const next = applyCoreToolStep(steps, step);
		if (next.length === steps.length) return next;
		const lead = this.take();
		return lead ? next.map((s) => (s.id === step.stepId ? { ...s, lead } : s)) : next;
	}

	/** Take the text written so far: without reasoning, or calls written as text. */
	take(): string {
		const texts = this.waiting;
		this.taken += texts.join('').length;
		this.earlier = [];
		this.callTaken = this.call.text.length;
		return joinTexts(texts.map(toolRoundText));
	}

	/** What is left of the turn's whole text for the answer. */
	answer(whole: string): string {
		return this.earlier.length > 0 ? joinTexts(this.waiting) : whole.slice(this.taken);
	}
}
