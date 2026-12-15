/**
 * A Code turn's subtask cards, from core's events: the card's head from
 * `subtaskUpdate` on the parent's session, and the subtask's own steps and
 * tokens from its own session's events (`<parent>#subtask-<id>`).
 */
import type { SearchStep } from '#lib/agent/turnTypes.ts';
import { rpc } from '#lib/ipc/rpc.ts';
import type { CoreEvent } from '#lib/ipc/gen/CoreEvent.ts';
import {
	latestPictureOnly,
	subtaskActive,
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
	usage?: {
		prompt_tokens: number;
		completion_tokens: number;
		total_tokens: number;
		/** What the call cost in USD, when the server said. */
		cost?: number;
	};
	session?: string;
	/** The subtask runs on a model of its own (`SubtaskState.ownModel`). */
	ownModel?: boolean;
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
		let ownModel = false;
		const next = onSubtask(steps, event.session_id, (s) => {
			ownModel = s.ownModel === true;
			return { ...s, tokens: (s.tokens ?? 0) + event.total_tokens };
		});
		if (!next) return null;
		return {
			steps: next,
			session: event.session_id,
			usage: {
				prompt_tokens: event.prompt_tokens,
				completion_tokens: event.completion_tokens,
				total_tokens: event.total_tokens,
				...(typeof event.cost === 'number' ? { cost: event.cost } : {})
			},
			...(ownModel ? { ownModel: true } : {})
		};
	}
	return null;
}

/** `steps` with `usd` more on the card of the subtask running as `session`. */
export function addSubtaskCost(steps: SearchStep[], session: string, usd: number): SearchStep[] {
	return onSubtask(steps, session, (s) => ({ ...s, costUsd: (s.costUsd ?? 0) + usd })) ?? steps;
}

/** What a subtask event changed in a whole session: its live turn or a saved message. */
export interface SessionSubtaskEffect {
	searchSteps?: SearchStep[];
	messageSteps?: Record<number, SearchStep[]>;
	usage?: SubtaskEventEffect['usage'];
	session?: string;
	ownModel?: boolean;
	/** A background subtask ended: what to hand the agent. */
	notice?: string;
}

/**
 * What `event` changes in session `sessionId`: the turn that is running, or,
 * for a background subtask that outlived its turn, the saved message that
 * holds its card. Null when it is none of the session's subtasks' events.
 */
export function applySessionSubtaskEvent(
	view: { searchSteps: SearchStep[]; messageSteps: Record<number, SearchStep[]> },
	sessionId: string,
	event: CoreEvent
): SessionSubtaskEffect | null {
	const notice =
		event.type === 'subtaskUpdate' && event.session_id === sessionId
			? (event.subtask.notice ?? undefined)
			: undefined;
	const live = applySubtaskEvent(view.searchSteps, sessionId, event);
	if (live) {
		return {
			searchSteps: live.steps,
			usage: live.usage,
			session: live.session,
			ownModel: live.ownModel,
			notice
		};
	}
	for (const [key, steps] of Object.entries(view.messageSteps)) {
		const saved = applySubtaskEvent(steps, sessionId, event);
		if (saved) {
			return {
				messageSteps: { ...view.messageSteps, [key]: saved.steps },
				usage: saved.usage,
				session: saved.session,
				ownModel: saved.ownModel,
				notice
			};
		}
	}
	return notice ? { notice } : null;
}

/** The ids of the session's background subtasks that still run, for closing it. */
export function activeBackgroundSubtasks(view: {
	searchSteps: SearchStep[];
	messageSteps: Record<number, SearchStep[]>;
}): string[] {
	return activeSubtasks(view, true);
}

/** The ids of the session's subtask cards that say they run; `background` for only those. */
export function activeSubtasks(
	view: { searchSteps: SearchStep[]; messageSteps: Record<number, SearchStep[]> },
	background = false
): string[] {
	return [view.searchSteps, ...Object.values(view.messageSteps)]
		.flat()
		.flatMap((s) =>
			s.subtask && subtaskActive(s.subtask) && (!background || s.subtask.background)
				? [s.subtask.id]
				: []
		);
}

/**
 * `view`'s steps with the cards of subtasks `ids` marked stopped at `now`.
 * Closing a session stops its background subtasks and stops listening at
 * once, so core's own word that they stopped reaches no one: without this,
 * the saved card says running for good.
 */
export function markSubtasksStopped(
	view: { searchSteps: SearchStep[]; messageSteps: Record<number, SearchStep[]> },
	ids: string[],
	now: number
): { searchSteps: SearchStep[]; messageSteps: Record<number, SearchStep[]> } {
	const stop = (steps: SearchStep[]) =>
		steps.map((s) =>
			s.subtask && ids.includes(s.subtask.id) && subtaskActive(s.subtask)
				? {
						...s,
						subtask: {
							...s.subtask,
							status: 'stopped' as const,
							endedAt: Math.max(now, s.subtask.startedAt ?? now)
						}
					}
				: s
		);
	return {
		searchSteps: stop(view.searchSteps),
		messageSteps: Object.fromEntries(
			Object.entries(view.messageSteps).map(([key, steps]) => [key, stop(steps)])
		)
	};
}

/**
 * Turn to stopped the saved cards of subtasks core no longer runs: the app
 * quit while they ran, and nothing else will move them on. They ended no
 * later than the session's last save, `savedAt`.
 */
export async function settleOrphanSubtasks(
	session: {
		searchSteps: SearchStep[];
		messageSteps: Record<number, SearchStep[]>;
		readonly closed: boolean;
		persist(): Promise<void>;
	},
	savedAt: number
): Promise<void> {
	const ids = activeSubtasks(session);
	if (ids.length === 0) return;
	let live: string[];
	try {
		live = await rpc.code_subtasks_live({ subtaskIds: ids });
	} catch (e) {
		console.warn('[code] could not ask which subtasks still run:', e);
		return;
	}
	const gone = ids.filter((id) => !live.includes(id));
	if (gone.length === 0 || session.closed) return;
	const marked = markSubtasksStopped(session, gone, savedAt);
	session.searchSteps = marked.searchSteps;
	session.messageSteps = marked.messageSteps;
	await session.persist().catch((e: unknown) => {
		console.warn('[code] saving stopped subtask cards failed:', e);
	});
}
