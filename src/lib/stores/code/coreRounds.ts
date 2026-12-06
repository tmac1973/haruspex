/**
 * Where a `haruspex-core` Code turn's text goes in the session's view: each
 * model call streams on its own, and what it wrote moves onto the step it led
 * to, as a turn run in this window places it.
 */

import type { SearchStep } from '#lib/agent/turnTypes.ts';
import { splitRoundForDisplay, toolRoundText } from '#lib/agent/textToolCalls.ts';
import { splitThinkChannels } from '#lib/markdown.ts';
import type { CoreToolStepUpdate } from '#lib/stores/chat/coreDriver.ts';
import type { CoreRoundText } from '#lib/stores/chat/coreStream.ts';
import type { CodeSessionHost } from '#lib/stores/code/types.ts';

/** What the placer reads and writes of the session. */
export type RoundHost = Pick<CodeSessionHost, 'searchSteps'> & {
	live: Pick<CodeSessionHost['live'], 'streamingContent'>;
};

/**
 * What a tool round wrote, as the first step of its batch carries it: the
 * text (`lead`) without reasoning or calls written as text, and the
 * reasoning, from the reasoning channel or `<think>` tags in the text.
 */
export function roundLead(round: CoreRoundText): Pick<SearchStep, 'lead' | 'reasoning'> {
	const reasoning = [round.reasoning, splitThinkChannels(round.text).reasoning]
		.map((r) => r.trim())
		.filter(Boolean)
		.join('\n\n');
	const lead = toolRoundText(round.text);
	return { ...(reasoning ? { reasoning } : {}), ...(lead ? { lead } : {}) };
}

/**
 * Places each model call's text where a turn run in this window puts it: the
 * call streams on its own, and once its calls start, what it wrote goes on
 * the first of their steps (`lead`, `reasoning`), above the step. Core
 * streams every round of a turn as one text, so without this the text of
 * every round ran together under all the steps.
 */
export function roundPlacer(host: RoundHost) {
	let round: CoreRoundText = { display: '', text: '', reasoning: '' };
	let placed = false;
	return {
		onRound(next: CoreRoundText): void {
			// A new round starts empty.
			if (!next.display) placed = false;
			round = next;
			host.live.streamingContent = placed ? '' : splitRoundForDisplay(next.display).text;
		},
		/** `steps` with `step` applied: a step new to the turn takes the round's text. */
		place(steps: SearchStep[], step: CoreToolStepUpdate): SearchStep[] {
			if (placed || host.searchSteps.some((s) => s.id === step.stepId)) return steps;
			placed = true;
			host.live.streamingContent = '';
			const given = roundLead(round);
			return steps.map((s) => (s.id === step.stepId ? { ...s, ...given } : s));
		}
	};
}
