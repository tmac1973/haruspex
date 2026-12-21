import type { ResolvedToolCall } from '#lib/agent/parser.ts';
import type { SearchStep } from '#lib/agent/turnTypes.ts';
import { getDisplayLabel, type Artifact, type LintIssue } from '#lib/agent/tools/index.ts';
import { gatedSkill } from '#lib/skills/content.ts';
import { STOPPED_STEP_RESULT } from '#lib/code/commandResult.ts';

/** Synthetic step toolName for an automatic post-response check/retry note. */
export const AGENT_CHECK_STEP = 'agent_check';

/**
 * Build the `SearchStep` for a tool call that just started. Shared by every
 * loop consumer (chat / shell / jobs) so the running-step shape stays
 * identical across them.
 */
export function newRunningStep(call: ResolvedToolCall): SearchStep {
	return {
		id: call.id,
		toolName: call.name,
		query: getDisplayLabel(call.name, call.arguments),
		status: 'running',
		args: call.arguments
	};
}

/**
 * The steps of a turn that ended early: any still running is done, with
 * `result` (by default `STOPPED_STEP_RESULT`, for a turn the user stopped)
 * as its result, so its card no longer says it runs.
 */
export function markStepsStopped(
	steps: SearchStep[],
	result: string = STOPPED_STEP_RESULT
): SearchStep[] {
	return steps.map((s) =>
		s.status === 'running' ? { ...s, status: 'done' as const, result, installStatus: undefined } : s
	);
}

/**
 * Where the steps of a turn that ended with no answer (it failed, or was
 * stopped before it wrote anything) stay: on the user message it answered,
 * the last in the thread, any step still running ended with `result`. None
 * when there are no steps, or the thread does not end with a user message.
 */
export function unansweredSteps(
	messages: { role: string }[],
	steps: SearchStep[],
	result: string
): { at: number; steps: SearchStep[] } | null {
	const at = messages.length - 1;
	if (steps.length === 0 || messages[at]?.role !== 'user') return null;
	return { at, steps: markStepsStopped(steps, result) };
}

/**
 * Return a new steps array with `status` as the running step's transient
 * status line ("Drawing… 12 s"), shown until the step is done.
 */
export function markStepProgress(
	steps: SearchStep[],
	call: ResolvedToolCall,
	status: string
): SearchStep[] {
	return steps.map((s) => (s.id === call.id ? { ...s, installStatus: status } : s));
}

/**
 * Return a new steps array with the step matching `call` transitioned to
 * `done` and its result fields filled in. Clears any transient
 * `installStatus`. Callers that don't surface lint diagnostics simply omit
 * `lintIssues`.
 */
export function markStepDone(
	steps: SearchStep[],
	call: ResolvedToolCall,
	result: string,
	thumbDataUrl?: string,
	artifacts?: Artifact[],
	lintIssues?: LintIssue[],
	heroImage?: string
): SearchStep[] {
	// A call a skill took the place of says so, rather than looking like a
	// second run of the tool.
	const skill = gatedSkill(call.name, result);
	return steps.map((s) =>
		s.id === call.id
			? {
					...s,
					...(skill ? { query: `loaded the ${skill} skill first` } : {}),
					status: 'done' as const,
					result,
					thumbDataUrl,
					artifacts,
					lintIssues,
					heroImage,
					installStatus: undefined
				}
			: s
	);
}
