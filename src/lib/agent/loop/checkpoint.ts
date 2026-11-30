/**
 * Mid-turn interactive checkpoints for `runAgentLoop`.
 *
 * When a caller supplies `onCheckpoint`, hitting a step limit or stuckness
 * threshold pauses the loop in place — releasing the inference slot while
 * waiting and reacquiring it on resume — instead of forcing a wrap-up.
 */

import { appendMessage, type LoopContext, type LoopState } from '#lib/agent/loop/context.ts';
import { raceWithAbort } from '#lib/agent/loop/modelCall.ts';
import { automaticCheck } from '#lib/agent/loop/nudges.ts';
import { deliverExplicitSteering, type SteeringMessage } from '#lib/agent/loop/steeringQueue.ts';
import type { StuckReason } from '#lib/agent/loop/stuckness.ts';

export type CheckpointEvent =
	| { kind: 'step_limit'; stepsTaken: number; stepBudget: number; stepIncrement: number }
	| { kind: 'stuck'; reason: StuckReason; detail: string; stepsTaken: number };

export type CheckpointDecision =
	| { action: 'continue'; extraSteps?: number; steering?: SteeringMessage }
	| { action: 'unlimited'; steering?: SteeringMessage }
	| { action: 'wrap_up' };

/** Cap free retries for externally blocked web reads when `maxIterations` is `null`. */
export const UNLIMITED_MAX_FREE_RETRIES = 20;

export const STUCK_CONTINUE_NUDGE =
	'The user chose to continue after repeated tool calls or errors. Do not repeat the same failing call — try a meaningfully different approach, or explain clearly what is blocking you.';

/**
 * Pause the loop for a user checkpoint decision: abort-check first, release
 * the held inference slot while waiting, race against `ctx.signal`, and
 * reacquire the slot before resuming.
 */
export async function awaitLoopCheckpoint(
	ctx: LoopContext,
	event: CheckpointEvent
): Promise<CheckpointDecision> {
	if (ctx.signal?.aborted) throw new DOMException('Aborted', 'AbortError');
	ctx.slot?.release();
	const decision = await raceWithAbort(ctx.options.onCheckpoint!(event), ctx.signal);
	await ctx.slot?.reacquire();
	return decision;
}

export interface BudgetState {
	budget: number | null;
	initialBudget: number | null;
	consumed: number;
}

/**
 * Handle hitting `budget` when `onCheckpoint` is present. Returns `'wrap_up'`
 * if the user chose to wrap up (so the driver exits with `'complete'`), or
 * `'continue'` after updating `budgets` and delivering any steering.
 */
export async function handleStepLimitCheckpoint(
	ctx: LoopContext,
	budgets: BudgetState,
	iteration: number
): Promise<'continue' | 'wrap_up'> {
	const currentBudget = budgets.budget!;
	const increment = budgets.initialBudget ?? currentBudget;
	const decision = await awaitLoopCheckpoint(ctx, {
		kind: 'step_limit',
		stepsTaken: budgets.consumed,
		stepBudget: currentBudget,
		stepIncrement: increment
	});
	if (decision.action === 'wrap_up') return 'wrap_up';
	if (decision.action === 'unlimited') {
		budgets.budget = null;
	} else {
		budgets.budget = currentBudget + (decision.extraSteps ?? budgets.initialBudget ?? 10);
	}
	if (decision.steering) {
		deliverExplicitSteering(ctx, decision.steering, iteration);
	}
	return 'continue';
}

/**
 * Handle a stuckness break when `onCheckpoint` is present. Resets stuckness
 * state on resume, extends `budgets.budget` if needed to avoid a back-to-back
 * step-limit pause, and delivers either user steering or `STUCK_CONTINUE_NUDGE`.
 */
export async function handleStuckCheckpoint(
	ctx: LoopContext,
	state: LoopState,
	budgets: BudgetState,
	iteration: number
): Promise<'continue' | 'wrap_up'> {
	const stuck = state.stuckEvent!;
	state.stuckEvent = null;
	if (!state.allWebReadsBlocked) budgets.consumed++;

	const decision = await awaitLoopCheckpoint(ctx, {
		kind: 'stuck',
		reason: stuck.reason,
		detail: stuck.detail,
		stepsTaken: budgets.consumed
	});
	if (decision.action === 'wrap_up') return 'wrap_up';

	state.stuckness.resetAfterContinue();
	if (decision.action === 'unlimited') {
		budgets.budget = null;
	} else if (
		budgets.budget !== null &&
		(decision.extraSteps !== undefined || budgets.consumed >= budgets.budget)
	) {
		budgets.budget += decision.extraSteps ?? budgets.initialBudget ?? 10;
	}

	const delivered = decision.steering
		? deliverExplicitSteering(ctx, decision.steering, iteration)
		: false;
	if (!delivered) {
		appendMessage(ctx, { role: 'user', content: automaticCheck(STUCK_CONTINUE_NUDGE) });
	}
	return 'continue';
}
