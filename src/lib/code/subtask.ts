/**
 * What a subtask's card shows, kept on the `delegate` step it belongs to
 * (`SearchStep.subtask`) so it is saved with the session's steps.
 *
 * Core sends the card's head (`SubtaskCard`: label, status, report) in
 * `subtaskUpdate` events. The subtask's own steps and tokens come from its
 * own events, under its session (`<parent>#subtask-<id>`).
 *
 * States are plain JSON, never `$state` proxies: they are copied into the
 * saved thread, which `structuredClone` and the snapshot must be able to take.
 */
import type { SearchStep } from '#lib/agent/turnTypes.ts';
import type { SubtaskCard } from '#lib/ipc/gen/SubtaskCard.ts';
import { imageSrc } from '#lib/images/url.ts';

/** queued: waiting for a slot. */
export type SubtaskStatus = 'queued' | 'running' | 'done' | 'stopped' | 'failed';

/** read: reads and searches only. write: works in a copy of its own. */
export type SubtaskMode = 'read' | 'write';

export interface SubtaskState {
	/** The `delegate` tool call's id; also the step's. */
	id: string;
	/** The session the subtask runs as, whose events are its own. */
	session: string;
	label: string;
	task: string;
	mode: SubtaskMode;
	status: SubtaskStatus;
	/** The subtask's own tool steps, as they ran. */
	steps: SearchStep[];
	report: string | null;
	error: string | null;
	startedAt: number | null;
	endedAt: number | null;
	/** Tokens its model calls used, prompt and completion; absent before the first. */
	tokens?: number;
	/** What its calls cost in USD; absent when its model has no price. */
	costUsd?: number;
}

/** What separates a subtask's session id from its parent's (core's `SUBTASK_SESSION_MARK`). */
export const SUBTASK_SESSION_MARK = '#subtask-';

/** The parent session of a subtask's session id, or null for any other. */
export function subtaskParent(sessionId: string): string | null {
	const at = sessionId.indexOf(SUBTASK_SESSION_MARK);
	return at > 0 ? sessionId.slice(0, at) : null;
}

const STATUSES: ReadonlySet<string> = new Set(['queued', 'running', 'done', 'stopped', 'failed']);

/** `prev` (or a new card) with core's head on it; its steps and tokens stay. */
export function withCard(prev: SubtaskState | undefined, card: SubtaskCard): SubtaskState {
	return {
		id: card.id,
		session: card.session,
		label: card.label,
		task: card.task,
		mode: card.mode === 'write' ? 'write' : 'read',
		status: STATUSES.has(card.status) ? (card.status as SubtaskStatus) : 'running',
		steps: prev?.steps ?? [],
		report: card.report ?? null,
		error: card.error ?? null,
		startedAt: card.startedAt,
		endedAt: card.endedAt,
		...(prev?.tokens !== undefined ? { tokens: prev.tokens } : {}),
		...(prev?.costUsd !== undefined ? { costUsd: prev.costUsd } : {})
	};
}

/** Whether a subtask may still be stopped. */
export function subtaskActive(s: SubtaskState): boolean {
	return s.status === 'queued' || s.status === 'running';
}

/** A step's picture: its thumbnail, else the last image core sent with it. */
export function stepPicture(step: SearchStep): string | null {
	if (step.thumbDataUrl) return step.thumbDataUrl;
	if (step.thumbHash) return imageSrc(step.thumbHash);
	const image = step.artifacts?.findLast((a) => a.kind === 'image');
	return image?.kind === 'image' ? image.dataUrl : null;
}

function hasPicture(step: SearchStep): boolean {
	return !!step.thumbDataUrl || !!step.artifacts?.some((a) => a.kind === 'image');
}

/**
 * `steps` with pictures on the newest step that has one only, so a saved
 * session keeps one picture per subtask, not one per check.
 */
export function latestPictureOnly(steps: SearchStep[]): SearchStep[] {
	const last = steps.findLastIndex(hasPicture);
	if (last < 0) return steps;
	return steps.map((step, i) => {
		if (i === last || !hasPicture(step)) return step;
		const copy = { ...step };
		delete copy.thumbDataUrl;
		const kept = step.artifacts?.filter((a) => a.kind !== 'image');
		if (kept?.length) copy.artifacts = kept;
		else delete copy.artifacts;
		return copy;
	});
}
