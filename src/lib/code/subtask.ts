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

/** queued: waiting for a slot. approval: a command of its waits for the user. */
export type SubtaskStatus = 'queued' | 'running' | 'approval' | 'done' | 'stopped' | 'failed';

/** What became of a writing subtask's changes (core's `SubtaskApplyCard`). */
export interface SubtaskApplyState {
	/**
	 * none: it changed nothing. applied: its changes are in the folder.
	 * conflict: they clash with the folder's; its copy is kept.
	 * discarded: it stopped or failed, and its changes were dropped.
	 * kept: they couldn't be applied; its copy is kept.
	 */
	status: 'none' | 'applied' | 'conflict' | 'discarded' | 'kept';
	/** Files its changes touch, relative to the repository. */
	files: string[];
	/** Its kept copy of the project, for a conflict or kept. */
	worktree?: string;
	/** Git's account of a conflict, or why they weren't applied. */
	message?: string;
}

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
	/** A writing subtask's changes, once it has ended. */
	apply?: SubtaskApplyState;
	/** It runs on after the turn that started it. */
	background?: boolean;
	/**
	 * It runs on a model of its own (the 3D delegate's): its calls bring their
	 * own cost, or have none, since the session's prices are another model's.
	 */
	ownModel?: boolean;
	/** The 3D delegate's final render sheet, as a data URL. */
	sheet?: string;
}

/** What separates a subtask's session id from its parent's (core's `SUBTASK_SESSION_MARK`). */
export const SUBTASK_SESSION_MARK = '#subtask-';

/** The parent session of a subtask's session id, or null for any other. */
export function subtaskParent(sessionId: string): string | null {
	const at = sessionId.indexOf(SUBTASK_SESSION_MARK);
	return at > 0 ? sessionId.slice(0, at) : null;
}

const STATUSES: ReadonlySet<string> = new Set([
	'queued',
	'running',
	'approval',
	'done',
	'stopped',
	'failed'
]);
const APPLY_STATUSES: ReadonlySet<string> = new Set([
	'none',
	'applied',
	'conflict',
	'discarded',
	'kept'
]);

/** Core's account of a writer's changes, or undefined when it has none (yet). */
function applyOf(card: SubtaskCard): SubtaskApplyState | undefined {
	const a = card.apply;
	if (!a || !APPLY_STATUSES.has(a.status)) return undefined;
	return {
		status: a.status as SubtaskApplyState['status'],
		files: a.files,
		...(a.worktree ? { worktree: a.worktree } : {}),
		...(a.message ? { message: a.message } : {})
	};
}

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
		...(prev?.costUsd !== undefined ? { costUsd: prev.costUsd } : {}),
		...(applyOf(card) ? { apply: applyOf(card) } : {}),
		...(card.background ? { background: true } : {}),
		...(card.ownModel ? { ownModel: true } : {}),
		...(card.sheet ? { sheet: card.sheet } : {})
	};
}

/** Whether a subtask may still be stopped. */
export function subtaskActive(s: SubtaskState): boolean {
	return s.status === 'queued' || s.status === 'running' || s.status === 'approval';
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
