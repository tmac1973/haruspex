/**
 * Rich artifacts that window-hosted tools produce, held until core's step
 * event for that tool arrives (`applyCoreToolStep` in `coreDriver.ts`).
 */
import type { SearchStep } from '#lib/agent/turnTypes.ts';

type StepArtifacts = NonNullable<SearchStep['artifacts']>;
const pendingExternalArtifacts = new Map<string, StepArtifacts[]>();

/**
 * Stash rich artifacts (e.g. background TaskCard progress meters from
 * `generate_video` / `generate_image` / `generate_music`) produced by Desktop
 * WebView external tools so `applyCoreToolStep` renders them inline.
 */
export function recordExternalStepArtifacts(toolName: string, artifacts: StepArtifacts): void {
	const queue = pendingExternalArtifacts.get(toolName) ?? [];
	queue.push(artifacts);
	pendingExternalArtifacts.set(toolName, queue);
}

/** The oldest stashed artifacts for `toolName`, removed from the stash. */
export function takeExternalStepArtifacts(toolName: string): StepArtifacts | undefined {
	const queue = pendingExternalArtifacts.get(toolName);
	if (!queue || queue.length === 0) return undefined;
	const next = queue.shift();
	if (queue.length === 0) pendingExternalArtifacts.delete(toolName);
	return next;
}
