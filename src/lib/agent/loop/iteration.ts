/**
 * One iteration of the agent loop. Keeps the top-level `runAgentLoop` in
 * loop.ts down to a driver that just runs the for-loop and dispatches on
 * each iteration's outcome. The pieces it calls live beside it:
 *
 *   - `context.ts`       LoopContext / LoopState, built once per turn
 *   - `modelCall.ts`     guarded, streamed and final-synthesis model calls
 *   - `recovery.ts`      the no-tool-call recovery guards
 *   - `finalAnswer.ts`   the terminal no-tool-call handler
 *   - `forcedFinal.ts`   the forced final tool and the max-iterations wrap-up
 *   - `toolCalls.ts`     running a round's tool calls
 *   - `steeringQueue.ts` delivering queued steering
 *   - `heuristics.ts`    pure reads of the conversation and nudge texts
 *
 * Cycle note: none of these import loop.ts at runtime. Types from loop.ts
 * come in via `import type` so there's no circular runtime dependency.
 */

import {
	getChatTemplateKwargs,
	getSamplingParams,
	getOpenRouterReasoningParam
} from '#lib/stores/settings.ts';
import { logDebug } from '#lib/debugLog.ts';
import { NudgeState } from '#lib/agent/loop/nudges.ts';
import type { IterationOutcome, LoopContext, LoopState } from '#lib/agent/loop/context.ts';
import { runModelCall, samplingOptionsFor } from '#lib/agent/loop/modelCall.ts';
import { appendToolImages } from '#lib/agent/loop/toolImages.ts';
import {
	handleRejectedToolCall,
	tryContinueOnLength,
	tryDegradedOutput,
	tryFileWriteRecovery,
	tryMalformedToolCall,
	tryNarrateRecovery
} from '#lib/agent/loop/recovery.ts';
import { finalizeNoToolCalls } from '#lib/agent/loop/finalAnswer.ts';
import { executeToolCalls } from '#lib/agent/loop/toolCalls.ts';
import { deliverSteering } from '#lib/agent/loop/steeringQueue.ts';

export {
	buildLoopContext,
	contextResponseFloor,
	inLoopTrimBudget,
	LoopState,
	type IterationOutcome,
	type LoopContext
} from '#lib/agent/loop/context.ts';
export {
	isCodeContext,
	looksLikeImageOnlyRequest,
	wroteRemoteImageMarkdown
} from '#lib/agent/loop/heuristics.ts';
export { runMaxIterationsFinalSynthesis } from '#lib/agent/loop/forcedFinal.ts';

/**
 * One iteration of the agent loop. Returns:
 *   - 'continue': push messages, take another iteration.
 *   - 'break':    exit the loop and run the max-iterations handler.
 *   - 'complete': streamed the final answer; runAgentLoop should return.
 *
 * Pre-conditions on entry: caller has already checked the abort signal.
 */
export async function runIteration(
	ctx: LoopContext,
	state: LoopState,
	nudges: NudgeState,
	iteration: number
): Promise<IterationOutcome> {
	const { messages } = ctx;
	logDebug('agent', `iteration ${iteration} start`, { messageCount: messages.length });

	// Reset per-iteration; only the tool path below can set it true. Read by
	// the driver on a 'continue' outcome to decide whether this turn counts
	// against the iteration budget.
	state.allWebReadsBlocked = false;
	state.steeringContinue = false;

	// Pictures the previous iteration's tools loaded go after their results,
	// in a message of their own (toolImages.ts).
	if (ctx.pendingImages.length > 0) {
		appendToolImages(messages, ctx.pendingImages);
		ctx.pendingImages.length = 0;
	}

	const sampling = getSamplingParams(ctx.descriptor, samplingOptionsFor(ctx, messages));
	const templateKwargs = getChatTemplateKwargs(
		ctx.descriptor,
		ctx.thinkingEnabled,
		ctx.reasoningEffort
	);
	const reasoning =
		getOpenRouterReasoningParam(ctx.descriptor, ctx.thinkingEnabled, ctx.reasoningEffort) ??
		undefined;
	const { response, toolCalls, rejection } = await runModelCall(
		ctx,
		sampling,
		templateKwargs,
		reasoning,
		iteration
	);
	// Owed by this response only, whichever path it takes below.
	const steeringReply = ctx.steeringReplyDue === true;
	ctx.steeringReplyDue = false;

	// A refused call is handled before the no-tool-calls chain: the model DID
	// attempt a call, so treating this as prose would let a truncated write
	// pass silently as the turn's answer.
	if (rejection) {
		const rejected = handleRejectedToolCall(ctx, nudges, response, rejection, iteration);
		if (rejected) return rejected;
	}

	// No tool calls: run the recovery-guard chain in priority order, then
	// fall through to the terminal no-tool-call handler. Each guard checks
	// its own precondition and returns an outcome to short-circuit, or null
	// to defer to the next. `??` preserves the original sequential-if order.
	if (toolCalls.length === 0) {
		const recovered =
			tryContinueOnLength(ctx, state, nudges, response, iteration) ??
			tryMalformedToolCall(ctx, state, nudges, response, iteration) ??
			tryDegradedOutput(state, response, iteration) ??
			tryNarrateRecovery(ctx, nudges, response, iteration) ??
			tryFileWriteRecovery(ctx, nudges, response, iteration);
		if (recovered) return recovered;
		return await finalizeNoToolCalls(
			ctx,
			state,
			nudges,
			response,
			sampling,
			templateKwargs,
			iteration
		);
	}

	state.usedTools = true;
	// Model emitted real tool_calls — clear any pending narrate-recovery and
	// consecutive malformed / mid-answer-length counters.
	nudges.consumeNarrateRecovery();
	nudges.resetMalformedToolCallRetries();
	nudges.resetMidAnswerLengthContinues();
	const { allWebReadsBlocked } = await executeToolCalls(
		ctx,
		nudges,
		toolCalls,
		response,
		steeringReply,
		state.stuckness
	);
	state.allWebReadsBlocked = allWebReadsBlocked;
	// The forced-final tool IS the turn's terminus: its arguments are the
	// result, and the contract every caller states is "call it exactly once,
	// at the end". End the turn the moment the model calls it — without this,
	// nothing stops the model after submitting, and a model that doesn't fall
	// silent on its own keeps working and re-submitting (observed: ~20
	// submit_iteration_result calls in one coding iteration before the user
	// cancelled the run).
	//
	// ONLY when it is the response's sole call, though. A model can bundle the
	// forced tool speculatively with other work — a real preflight bundled
	// ask_user_question with a submit_preflight whose blocker text was its own
	// to-do note ("need to present commands to user for confirmation"); the
	// user answered the question, the turn ended on the speculative submit,
	// and the run failed on a verdict the model never meant. Bundled calls all
	// execute, then the turn continues so the model can act on their results;
	// the runaway case still dies on its first solo submit.
	if (ctx.forceFinalTool && toolCalls.every((c) => c.name === ctx.forceFinalTool)) {
		ctx.options.onComplete();
		return 'complete';
	}
	if (ctx.options.endTurnWhen && (await ctx.options.endTurnWhen(toolCalls))) {
		logDebug('agent', 'branch=end-turn-when stop', { iteration });
		ctx.options.onComplete();
		return 'complete';
	}
	// Break out of a no-progress loop (identical repeats, 2-step ping-pong, or
	// consecutive tool errors) instead of cycling indefinitely.
	const stuck = state.stuckness.pendingStuck();
	if (stuck) {
		state.stuckEvent = stuck;
		logDebug('agent', 'branch=stuckness stop', stuck);
		return 'break';
	}
	// The iteration boundary: tool results are in, the next model call hasn't
	// gone out. Checked after the two terminal branches above so a turn that is
	// ending anyway hands queued texts back rather than swallowing them.
	deliverSteering(ctx, iteration);
	return 'continue';
}
