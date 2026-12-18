/**
 * Background tasks as the registry (`haruspex_services::tasks`) holds them, and
 * the per-kind shapes of their `result`.
 */
import type { BackgroundTask } from '#lib/ipc/gen/BackgroundTask.ts';
import type { RenderResult } from '#lib/ipc/gen/RenderResult.ts';
import type { TaskState } from '#lib/ipc/gen/TaskState.ts';

export type { BackgroundTask, RenderResult };

/** Done, failed or cancelled. */
export function hasEnded(state: TaskState): boolean {
	return state === 'done' || state === 'failed' || state === 'cancelled';
}

/** A finished render's result. */
export function renderResult(t: BackgroundTask): RenderResult | null {
	return t.kind === 'video_render' && t.state === 'done' ? (t.result as RenderResult) : null;
}

/** Where a browser plays a finished render: the owner API streams the task's own file. */
export function renderFileUrl(taskId: string): string {
	return `/api/v1/task/${encodeURIComponent(taskId)}/file`;
}
