/**
 * What a session does with each step and each model call of the turn core
 * runs in it, for `coreDriver.ts`.
 */
import { touchesPr } from '#lib/code/pr.svelte.ts';
import type { CodeTurnOutcome } from '#lib/ipc/gen/CodeTurnOutcome.ts';
import type { CoreToolStepUpdate, CoreUsageUpdate } from '#lib/stores/chat/coreDriver.ts';
import type { CoreCodeTurnHooks } from '#lib/stores/code/coreDriver.ts';
import { callArguments, checkpointMessages, fileDiffOf } from '#lib/stores/code/coreOutcome.ts';
import { BG_TOOLS, type CodeSessionHost } from '#lib/stores/code/types.ts';

/**
 * After each step core finishes: save what the turn has done so far, give
 * the step its arguments and its diff card, and note what it touched.
 */
export function stepSync(
	host: CodeSessionHost,
	hooks: CoreCodeTurnHooks,
	tracking: { pushed: boolean },
	read: () => Promise<CodeTurnOutcome | null>
) {
	/** Steps that ended since core was last read: a turn come to late has many. */
	let ended: CoreToolStepUpdate[] = [];
	let chain: Promise<void> = Promise.resolve();
	const sync = async () => {
		if (ended.length === 0) return;
		const outcome = await read();
		const steps = ended;
		ended = [];
		if (!outcome) return;
		for (const step of steps) {
			const args = callArguments(outcome, step.stepId);
			const fileDiff = outcome.fileChanges
				.filter((c) => c.callId === step.stepId)
				.map((c) => fileDiffOf(c, step.toolName))
				.find((d) => d !== null);
			host.searchSteps = host.searchSteps.map((s) =>
				s.id === step.stepId
					? { ...s, ...(args ? { args } : {}), ...(fileDiff ? { fileDiff } : {}) }
					: s
			);
			if (args && touchesPr(step.toolName, args)) tracking.pushed = true;
		}
		if (steps.some((s) => BG_TOOLS.has(s.toolName))) void host.refreshBackground();
		hooks.onCheckpoint(checkpointMessages(outcome));
	};
	return {
		/** A step ended. */
		stepEnded(step: CoreToolStepUpdate): void {
			ended.push(step);
			chain = chain.then(sync);
		},
		/** Every sync started so far has finished. */
		settled: (): Promise<void> => chain
	};
}

/**
 * Core's usage reports, given to the session as a turn in this window gives
 * them. Core reports once per model call, so the time since the last report
 * is that call's.
 */
export function usageReporter(hooks: CoreCodeTurnHooks, contextSize: number) {
	let callStartedAt = Date.now();
	return (u: CoreUsageUpdate): void => {
		hooks.onUsage(
			{
				prompt_tokens: u.promptTokens,
				completion_tokens: u.completionTokens,
				total_tokens: u.totalTokens,
				...(u.cost !== undefined ? { cost: u.cost } : {})
			},
			contextSize
		);
		const now = Date.now();
		hooks.onCallStats({ durationMs: now - callStartedAt, completionTokens: u.completionTokens });
		callStartedAt = now;
	};
}
