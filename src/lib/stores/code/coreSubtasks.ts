/**
 * A Code turn's subtask cards, from core's events: the card's head from
 * `subtaskUpdate` on the parent's session, and the subtask's own steps and
 * tokens from its own session's events (`<parent>#subtask-<id>`).
 */
import type { SearchStep } from '#lib/agent/turnTypes.ts';
import type { CoreEvent } from '#lib/ipc/gen/CoreEvent.ts';
import {
	latestPictureOnly,
	subtaskParent,
	withCard,
	type SubtaskState
} from '#lib/code/subtask.ts';
import { applyCoreToolStep } from '#lib/stores/chat/coreDriver.ts';
import { toCoreToolStepUpdate } from '#lib/stores/chat/coreTurnAwait.ts';

/** What one event changed: the session's steps, and a subtask call's tokens. */
export interface SubtaskEventEffect {
	steps: SearchStep[];
	/** A subtask's model call, for the session's totals, and the subtask's session. */
	usage?: { prompt_tokens: number; completion_tokens: number; total_tokens: number };
	session?: string;
}

/** `steps` with the subtask running as `session` changed by `change`; null when none is. */
function onSubtask(
	steps: SearchStep[],
	session: string,
	change: (s: SubtaskState) => SubtaskState
): SearchStep[] | null {
	const idx = steps.findIndex((s) => s.subtask?.session === session);
	if (idx < 0) return null;
	const step = steps[idx];
	return steps.map((s, i) => (i === idx ? { ...step, subtask: change(step.subtask!) } : s));
}

/**
 * What `event` changes in the steps of `sessionId`'s turn, or null when it
 * isn't one of its subtasks' events.
 */
export function applySubtaskEvent(
	steps: SearchStep[],
	sessionId: string,
	event: CoreEvent
): SubtaskEventEffect | null {
	if (event.type === 'subtaskUpdate') {
		if (event.session_id !== sessionId) return null;
		const idx = steps.findIndex((s) => s.id === event.step_id);
		if (idx < 0) return null;
		return {
			steps: steps.map((s, i) =>
				i === idx ? { ...s, subtask: withCard(s.subtask, event.subtask) } : s
			)
		};
	}
	if (!('session_id' in event) || subtaskParent(event.session_id) !== sessionId) return null;
	if (event.type === 'toolStep') {
		const next = onSubtask(steps, event.session_id, (s) => ({
			...s,
			steps: latestPictureOnly(applyCoreToolStep(s.steps, toCoreToolStepUpdate(event)))
		}));
		return next ? { steps: next } : null;
	}
	if (event.type === 'usageUpdate') {
		const next = onSubtask(steps, event.session_id, (s) => ({
			...s,
			tokens: (s.tokens ?? 0) + event.total_tokens
		}));
		if (!next) return null;
		return {
			steps: next,
			session: event.session_id,
			usage: {
				prompt_tokens: event.prompt_tokens,
				completion_tokens: event.completion_tokens,
				total_tokens: event.total_tokens
			}
		};
	}
	return null;
}

/** `steps` with `usd` more on the card of the subtask running as `session`. */
export function addSubtaskCost(steps: SearchStep[], session: string, usd: number): SearchStep[] {
	return onSubtask(steps, session, (s) => ({ ...s, costUsd: (s.costUsd ?? 0) + usd })) ?? steps;
}
