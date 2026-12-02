/**
 * Ending a turn without another tool round: the forced final tool call an
 * audit-style turn must finish with, and the final synthesis after the
 * iteration cap.
 */

import { ResponseCutOffError, type ChatCompletionResponse } from '#lib/api.ts';
import { resolveToolCalls } from '#lib/agent/parser.ts';
import {
	getChatTemplateKwargs,
	getSamplingParams,
	getOpenRouterReasoningParam
} from '#lib/stores/settings.ts';
import { isAbortError, errMessage } from '#lib/utils/error.ts';
import { logDebug } from '#lib/debugLog.ts';
import { NudgeState, automaticCheck } from '#lib/agent/loop/nudges.ts';
import type { CompletionMeta } from '#lib/agent/loop.ts';
import { appendMessage, type LoopContext, type LoopState } from '#lib/agent/loop/context.ts';
import { outOfTokensMessage } from '#lib/agent/loop/heuristics.ts';
import { fitForCall } from '#lib/agent/loop/responseRoom.ts';
import {
	completionSender,
	reportCall,
	samplingOptionsFor,
	streamFinalSynthesis
} from '#lib/agent/loop/modelCall.ts';
import { executeToolCalls } from '#lib/agent/loop/toolCalls.ts';

/**
 * True if the forced-final tool has already been called this turn (the
 * model emitted it on its own during a normal iteration). Scans the
 * accumulated assistant tool_calls so the terminal handlers don't force a
 * redundant second call.
 */
export function forceFinalToolAlreadyCalled(ctx: LoopContext): boolean {
	const name = ctx.forceFinalTool;
	if (!name) return false;
	return ctx.messages.some(
		(m) => m.role === 'assistant' && m.tool_calls?.some((tc) => tc.function?.name === name)
	);
}

/**
 * Force the turn to end with a `ctx.forceFinalTool` call. Used when an
 * audit sample/verify turn is wrapping up without having produced its
 * required structured output — a free-text answer would be discarded, so we
 * pin the model to the tool via `tool_choice` and dispatch the result
 * through the normal tool path (firing onToolStart/onToolEnd so the caller
 * captures the arguments). Best-effort: if the forced call fails or the
 * server returns no usable call, the turn completes empty rather than
 * throwing, matching the "model genuinely found nothing" outcome.
 */
export async function forceFinalToolCall(
	ctx: LoopContext,
	nudges: NudgeState,
	meta?: CompletionMeta
): Promise<void> {
	const name = ctx.forceFinalTool!;
	const tool = ctx.tools.find((t) => t.function.name === name);
	logDebug('agent', 'branch=force-final-tool', { tool: name, found: !!tool });

	appendMessage(ctx, {
		role: 'user',
		content:
			`You have finished investigating. Call the ${name} tool now with everything ` +
			`you found. Submitting partial or empty results is acceptable — do NOT reply ` +
			`with prose, and do not investigate further.`
	});

	const sampling = getSamplingParams(ctx.descriptor, samplingOptionsFor(ctx, ctx.messages));
	const templateKwargs = getChatTemplateKwargs(
		ctx.descriptor,
		ctx.thinkingEnabled,
		ctx.reasoningEffort
	);
	const reasoning =
		getOpenRouterReasoningParam(ctx.descriptor, ctx.thinkingEnabled, ctx.reasoningEffort) ??
		undefined;
	// Keep `ctx.tools` intact instead of narrowing to `[tool]`: `tool_choice`
	// already forces the target tool, and shrinking `tools` alters the rendered
	// system prompt at token 0 and invalidates 100% of KV cache at peak context.
	const offered = ctx.tools;
	const maxTokens = fitForCall(ctx, offered);

	let response: ChatCompletionResponse;
	const callStartMs = Date.now();
	try {
		response = await completionSender(ctx)(
			{
				messages: ctx.messages,
				tools: offered,
				backend: ctx.backend ?? undefined,
				tool_choice: { type: 'function', function: { name } },
				...sampling,
				max_tokens: maxTokens,
				chat_template_kwargs: templateKwargs,
				reasoning
			},
			ctx.signal
		);
	} catch (e) {
		if (isAbortError(e)) throw e;
		logDebug('agent', 'forced final tool call failed', { tool: name, error: errMessage(e) });
		ctx.options.onComplete(meta);
		return;
	}

	// Reported before the early returns below: this is the ONLY model call a
	// forced-tool turn makes (it returns without reaching final synthesis), so
	// skipping it on the no-usable-call paths would leave the whole turn
	// unaccounted for — including the reasoning that produced the dud.
	if (response.usage) ctx.options.onUsageUpdate?.(response.usage);
	reportCall(ctx, {
		durationMs: Date.now() - callStartMs,
		usage: response.usage,
		text: response.content
	});

	// A rejected resolution has no usable call either — this path has no retry
	// budget, so it ends the turn the same way an empty result does.
	const resolution = resolveToolCalls(response, ctx.tools);
	const calls = resolution.kind === 'calls' ? resolution.calls.filter((c) => c.name === name) : [];
	if (calls.length === 0) {
		logDebug('agent', 'forced final tool call returned no usable call', { tool: name });
		ctx.options.onComplete(meta);
		return;
	}
	await executeToolCalls(ctx, nudges, calls, response);
	ctx.options.onComplete(meta);
}

/**
 * A file request that used its whole iteration budget without writing: offer
 * only the fs_write_* tools for one call, so the research becomes the file the
 * user asked for. The answer-only synthesis after this can't call a tool, and
 * on vLLM a write attempted there is dropped without a trace (a 1.5K-token PDF
 * call, 2026-10-20). Best-effort: a failed call or no call goes on to the
 * synthesis, which then has to explain in text.
 */
async function writeFileBeforeWrapUp(ctx: LoopContext, nudges: NudgeState): Promise<void> {
	const writeTools = ctx.tools.filter((t) => t.function.name.startsWith('fs_write_'));
	if (!ctx.expectsFileOutput || nudges.hasWrittenFile() || writeTools.length === 0) return;
	logDebug('agent', 'branch=max-iterations file write', {
		tools: writeTools.map((t) => t.function.name)
	});
	appendMessage(ctx, {
		role: 'user',
		content: automaticCheck(
			'The research budget for this turn is spent and only the fs_write_* tools are ' +
				'left. Write the file the user asked for now, with the complete content, from ' +
				'what you have found. Do not search for anything else.'
		)
	});
	// Reasoning off, as for the synthesis: the thinking is done, and the file
	// content needs the response budget.
	const sampling = getSamplingParams(ctx.descriptor, {
		...samplingOptionsFor(ctx, ctx.messages),
		thinkingEnabled: false
	});
	const templateKwargs = getChatTemplateKwargs(ctx.descriptor, false, ctx.reasoningEffort);
	const reasoning =
		getOpenRouterReasoningParam(ctx.descriptor, false, ctx.reasoningEffort) ?? undefined;
	const maxTokens = fitForCall(ctx, writeTools);
	let response: ChatCompletionResponse;
	const callStartMs = Date.now();
	try {
		response = await completionSender(ctx)(
			{
				messages: ctx.messages,
				tools: writeTools,
				backend: ctx.backend ?? undefined,
				...sampling,
				max_tokens: maxTokens,
				chat_template_kwargs: templateKwargs,
				reasoning
			},
			ctx.signal
		);
	} catch (e) {
		if (isAbortError(e)) throw e;
		logDebug('agent', 'max-iterations file write failed', { error: errMessage(e) });
		return;
	}
	if (response.usage) ctx.options.onUsageUpdate?.(response.usage);
	reportCall(ctx, {
		durationMs: Date.now() - callStartMs,
		usage: response.usage,
		text: response.content
	});
	const resolution = resolveToolCalls(response, writeTools);
	const calls = resolution.kind === 'calls' ? resolution.calls : [];
	logDebug('agent', 'max-iterations file write resolved', {
		calls: calls.map((c) => c.name),
		finish_reason: response.finish_reason
	});
	if (calls.length > 0) await executeToolCalls(ctx, nudges, calls, response);
}

function wrapUpPrompt(ctx: LoopContext): string {
	if (ctx.shellMode) {
		return 'Wrap up now using what you have found so far. If your investigation is incomplete, briefly say so and suggest the next command or file the user could share with you to continue.';
	}
	if (ctx.codeMode) {
		return 'Tools are switched off for this wrap-up. Summarize the changes you actually made so far, any checks or tests you ran, and what remains to be done. Claim only changes made by your earlier tool calls.';
	}
	return 'The research budget for this turn is spent and tools are switched off: a tool call now is discarded and the user sees nothing. Write your answer to the user as plain text now, from what you have found, and say what you could not confirm. Nothing more gets saved or changed this turn: claim only the changes your earlier tool calls made, and name what is still to do.';
}
export async function runMaxIterationsFinalSynthesis(
	ctx: LoopContext,
	state: LoopState,
	nudges: NudgeState,
	stopReason: 'max_iterations' | 'forced_stop' | 'complete'
): Promise<void> {
	logDebug('agent', `branch=max-iterations reached`, {
		maxIterations: ctx.maxIterations,
		usedTools: state.usedTools
	});
	// Audit-style turns must finish with their structured-output tool. The
	// model spent its whole budget investigating and never submitted, so a
	// prose synthesis here would be thrown away — force the tool instead.
	if (ctx.forceFinalTool && !forceFinalToolAlreadyCalled(ctx)) {
		await forceFinalToolCall(ctx, nudges, { stopReason });
		return;
	}
	await writeFileBeforeWrapUp(ctx, nudges);
	if (state.usedTools) {
		// Chat/research turns want a definitive "stop searching, answer
		// now" nudge; shell-troubleshooting turns should wrap up with
		// what they have AND tell the user what they would have looked
		// at next. The harsh prompt for chat produces a clean answer;
		// the same prompt in shell mode produces 128-char aborts.
		//
		// The chat prompt says the tools are off and a call is thrown away:
		// told only "do not search", ThinkingCap 27B on vLLM wrote another
		// tool call on 3 of 5 file requests, which vLLM drops, leaving no
		// answer. This wording got text on 5 of 5.
		//
		// It also says nothing more gets saved: a notebook chat that ran out
		// of steps between finding item links and writing them listed the
		// links and said it had added them to the table.
		appendMessage(ctx, { role: 'user', content: automaticCheck(wrapUpPrompt(ctx)) });
	}
	// Reasoning off: the thinking happened over the whole turn, and this call
	// writes it up. With it on, a model at the end of a long research turn
	// spent most of the response cap deliberating and was cut off mid-answer
	// (run 94: 14K of 22K output tokens were reasoning).
	const sampling = getSamplingParams(ctx.descriptor, {
		...samplingOptionsFor(ctx, ctx.messages),
		thinkingEnabled: false
	});
	const templateKwargs = getChatTemplateKwargs(ctx.descriptor, false, ctx.reasoningEffort);
	// Tools offered but not callable, so the prompt stays a cached prefix
	// (see streamFinalSynthesis).
	const { lastFinish, totalChunks, totalContent } = await streamFinalSynthesis(
		ctx,
		ctx.tools,
		sampling,
		templateKwargs,
		false,
		true
	);
	logDebug('agent', `final synthesis (max-iterations) ended`, {
		chunks: totalChunks,
		contentLen: totalContent,
		lastFinish
	});
	ctx.options.onComplete({ stopReason });
	if (lastFinish === 'length') {
		// Same `length` finish reason as the normal path, so the same limit is at
		// fault — the iteration cap is why the turn ended here, not why the answer
		// was cut off. Don't point at the context size for an output-cap failure.
		ctx.options.onError(
			new ResponseCutOffError(
				'Reached the iteration limit, and the final answer was then cut off too. ' +
					outOfTokensMessage(ctx, true)
			)
		);
	}
}
