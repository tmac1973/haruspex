/**
 * The no-tool-call recovery guards: a response cut off at the token limit, a
 * malformed or refused tool call, degraded output, narration instead of a
 * call, and a file write that was described but never made. Each returns an
 * outcome to short-circuit the iteration, or null to defer to the next.
 */

import { ApiError, type ChatCompletionResponse } from '#lib/api.ts';
import { TOKEN_BYTES_RATIO } from '#lib/agent/contextBudget.ts';
import { stripNonToolText } from '#lib/agent/parser.ts';
import { stripThinkBlocks, stripToolCallArtifacts } from '#lib/markdown.ts';
import { logDebug, privateTextForLog } from '#lib/debugLog.ts';
import { urlForReport } from '#lib/utils/http.ts';
import { MAX_TRUNCATION_RETRIES, NudgeState, automaticCheck } from '#lib/agent/loop/nudges.ts';
import {
	appendMessage,
	type IterationOutcome,
	type LoopContext,
	type LoopState
} from '#lib/agent/loop/context.ts';
import { hasNonThinkingContent, looksLikeClarifyingQuestion } from '#lib/agent/loop/heuristics.ts';

/**
 * Echo the model's last assistant content back into `messages` and append a
 * user `nudge`, returning the `'continue'` outcome. Shared by the no-tool-call
 * recovery guards so they push the assistant/user pair the same way. Pass
 * `stripArtifacts` for the malformed-tool-call case (strips stray `<tool_call>`
 * fragments from the echoed content), and `stripThinking` when the echo exists
 * to be re-read by the model rather than shown to the user.
 */
export function pushNudge(
	ctx: LoopContext,
	response: ChatCompletionResponse,
	nudge: string,
	stripArtifacts = false,
	stripThinking = false,
	reason?: string
): IterationOutcome {
	if (reason) ctx.options.onNudge?.(reason);
	let content = response.content ?? '';
	if (stripArtifacts) content = stripToolCallArtifacts(content);
	// `stripThinking` is for echoes that will be re-sent to the model. Reasoning
	// travels to the chat template in its own field, so leaving `<think>` tags in
	// the content would render a second, nested block inside the template's own.
	if (stripThinking) content = stripThinkBlocks(content).trimStart();
	appendMessage(ctx, { role: 'assistant', content });
	// "Continue." is joined onto the text it continues; the note would only
	// invite a preamble there.
	appendMessage(ctx, { role: 'user', content: nudge === CONTINUE ? nudge : automaticCheck(nudge) });
	return 'continue';
}

/** After a response cut off while the model was still thinking. */
function reasoningOverrunNote(ctx: LoopContext): string {
	return (
		`Your previous response was cut off at the ${ctx.responseRoom.limit}-token ` +
		`limit while you were still thinking, so none of it reached the user. Answer ` +
		`now: keep your reasoning short and spend the response on the answer itself. ` +
		`If the full answer will not fit in one response, say so first and give the ` +
		`most important part.`
	);
}

/** After a response cut off with nothing in it: most often a tool call too long to arrive. */
function cutOffCallNote(ctx: LoopContext): string {
	return (
		`Your previous response was cut off at the ${ctx.responseRoom.limit}-token ` +
		`limit before it finished, so nothing in it ran. Make the next response ` +
		`smaller: keep your reasoning short, and split a long file into parts, a ` +
		`short first version and then edits that add the rest.`
	);
}

/** The bare continuation nudge for a response cut off at the token limit. */
const CONTINUE = 'Continue.';

/**
 * Max-tokens truncation: the model was cut off mid-response, so continue the
 * loop to let it finish instead of throwing the work away. Precondition:
 * caller has already established `toolCalls.length === 0`.
 *
 * This used to require `state.usedTools`, which made it unreachable on the
 * first iteration — the case it is most needed for. A heavy reasoner asked for
 * a large one-shot answer overruns the ceiling *before* it ever calls a tool;
 * every other guard then declined it too, and the turn fell through to final
 * synthesis with `ctx.messages` unmutated. The model re-derived the whole
 * answer from an identical prompt (confirmed in a llama.cpp trace: same
 * prompt length, `sim_best = 1.000`), having burned 16K tokens and four
 * minutes on reasoning nobody kept.
 *
 * Two shapes, because they need opposite handling:
 *
 *  - **Cut off mid-answer** — there is real content past the reasoning. Echo
 *    it back and say "Continue.", the original behaviour. `<think>` blocks are
 *    stripped from the echo: the model's reasoning reaches the template through
 *    `reasoning_content`, not through content, so re-sending it as literal tags
 *    would nest a second `<think>` inside the one the template already emits.
 *
 *  - **Nothing to resume** — the model was still reasoning, or was writing a
 *    tool call the server dropped unfinished (OpenRouter returns no partial
 *    call). "Continue." after an empty echo only starts the same overlong
 *    response again: a 3D delegate once spent 30 rounds at $0.09 each that
 *    way, writing one module in one call. Say what happened and ask for a
 *    smaller response instead. Bounded, since a model that overruns on the
 *    retry too must reach the error path rather than eat the iteration budget
 *    in silence.
 */
export function tryContinueOnLength(
	ctx: LoopContext,
	state: LoopState,
	nudges: NudgeState,
	response: ChatCompletionResponse,
	iteration: number
): IterationOutcome | null {
	if (response.finish_reason !== 'length') {
		nudges.resetMidAnswerLengthContinues();
		return null;
	}

	// Cut off with an answer already in flight: resume it (bounded consecutively).
	if (hasNonThinkingContent(response.content)) {
		if (!nudges.needsMidAnswerLengthContinue()) {
			logDebug('agent', `iteration ${iteration} branch=continue-on-length mid-answer exhausted`, {
				retries: nudges.midAnswerLengthContinueCount
			});
			return null;
		}
		nudges.consumeMidAnswerLengthContinue();
		logDebug('agent', `iteration ${iteration} branch=continue-on-length nudge`, {
			usedTools: state.usedTools,
			retry: nudges.midAnswerLengthContinueCount
		});
		return pushNudge(ctx, response, CONTINUE, false, true);
	}

	// Cut off with nothing to resume: still reasoning, or a dropped tool call.
	if (!nudges.needsLengthContinueRetry()) {
		logDebug('agent', `iteration ${iteration} branch=continue-on-length exhausted`, {
			retries: nudges.lengthContinueRetryCount
		});
		return null;
	}
	nudges.consumeLengthContinueRetry();
	// After a tool has run, an empty cut-off is most often a call too long to
	// arrive; before one, the model was still thinking.
	const branch = state.usedTools ? 'cut-off-call' : 'reasoning-overrun';
	logDebug('agent', `iteration ${iteration} branch=${branch} nudge`, {
		retry: nudges.lengthContinueRetryCount
	});
	// No assistant echo: the response was entirely reasoning (or a call that
	// never arrived), and the stripped content would be an empty message.
	appendMessage(ctx, {
		role: 'user',
		content: automaticCheck(state.usedTools ? cutOffCallNote(ctx) : reasoningOverrunNote(ctx))
	});
	return 'continue';
}

/**
 * Malformed tool_call recovery: even with a clean `stop` finish reason, the
 * model can emit a `<tool_call>` XML fragment in its chat content that fails
 * to parse — usually broken JSON arguments or a missing closing tag.
 */
export function tryMalformedToolCall(
	ctx: LoopContext,
	state: LoopState,
	nudges: NudgeState,
	response: ChatCompletionResponse,
	iteration: number
): IterationOutcome | null {
	const visible = response.content ? stripNonToolText(response.content) : '';
	if (
		state.usedTools &&
		visible.length > 0 &&
		(/<tool_call>/.test(visible) || /<function=/.test(visible))
	) {
		if (!nudges.needsMalformedToolCallRetry()) {
			logDebug('agent', `iteration ${iteration} branch=malformed-tool-call exhausted`, {
				retries: nudges.malformedToolCallRetryCount
			});
			return 'break';
		}
		nudges.consumeMalformedToolCallRetry();
		logDebug('agent', `iteration ${iteration} branch=malformed-tool-call recovery`, {
			retry: nudges.malformedToolCallRetryCount,
			rawContent: privateTextForLog(response.content ?? '', 400)
		});
		return pushNudge(
			ctx,
			response,
			'Your previous message contained a malformed or incomplete tool call — ' +
				"I couldn't parse it. If you meant to call a tool, retry with valid JSON " +
				'arguments and a properly closed <tool_call>...</tool_call> block. If you ' +
				'meant to write a final answer, write it as plain prose without any ' +
				'<tool_call> tags.',
			true,
			false,
			'Retrying tool call'
		);
	}
	nudges.resetMalformedToolCallRetries();
	return null;
}

/**
 * Detect degraded model output: after using tools, smaller models sometimes
 * emit a bare URL or a naked tool-name fragment as their "answer" instead of
 * either a structured tool_call or real prose. Break so the caller can
 * recover gracefully.
 */
export function tryDegradedOutput(
	state: LoopState,
	response: ChatCompletionResponse,
	iteration: number
): IterationOutcome | null {
	if (!state.usedTools) return null;
	const raw = stripThinkBlocks(response.content).trim();
	const isBareUrl = /^https?:\/\/\S+$/.test(raw);
	const looksLikeNakedToolCall = /^(fetch_url|web_search|research_url|fs_[a-z_]+)\s*[:=(]/.test(
		raw
	);
	if (raw.length > 0 && (isBareUrl || looksLikeNakedToolCall)) {
		logDebug('agent', `iteration ${iteration} branch=degraded-output break`, {
			raw: isBareUrl ? urlForReport(raw) : privateTextForLog(raw, 200),
			isBareUrl,
			looksLikeNakedToolCall
		});
		return 'break';
	}
	return null;
}

/**
 * Narrate-recovery: a prior iteration pushed a nudge that demanded a tool
 * call. The model came back with text but no tool_calls — the classic
 * "describe the plan instead of executing it" failure on smaller models.
 * Force action before any final-synthesis path that would otherwise commit
 * the narration as the final answer.
 */
export function tryNarrateRecovery(
	ctx: LoopContext,
	nudges: NudgeState,
	response: ChatCompletionResponse,
	iteration: number
): IterationOutcome | null {
	if (nudges.needsNarrateRecovery() && !looksLikeClarifyingQuestion(response.content || '')) {
		nudges.consumeNarrateRecovery();
		logDebug('agent', `iteration ${iteration} branch=narrate-recovery`, {
			assistantContent: privateTextForLog(response.content ?? '', 400)
		});
		return pushNudge(
			ctx,
			response,
			'STOP. Your previous response described what you would do next but did not ' +
				'actually emit a tool_calls block. Do not reply with more text explaining ' +
				'your plan — your NEXT output must be the tool_calls block that performs ' +
				'the action you just described.',
			false,
			false,
			'Running the next step'
		);
	}
	return null;
}

/**
 * A tool call was refused — truncated mid-generation, or ambiguous. Ask the
 * model to re-emit it whole while there is retry budget left; when that runs
 * out, end the turn with an error naming the ceiling that caused it.
 *
 * Returning null is not an option here: falling through to the no-tool-calls
 * chain would treat a refused write as the turn's prose answer, which is the
 * silent half-success this guard exists to prevent.
 */
export function handleRejectedToolCall(
	ctx: LoopContext,
	nudges: NudgeState,
	response: ChatCompletionResponse,
	reason: string,
	iteration: number
): IterationOutcome {
	if (nudges.needsTruncationRetry()) {
		nudges.consumeTruncationRetry();
		logDebug('agent', `iteration ${iteration} branch=tool-call-rejected retry`, {
			reason,
			retry: nudges.truncationRetryCount,
			finish_reason: response.finish_reason
		});
		return pushNudge(
			ctx,
			response,
			`Your last tool call was not run: ${reason}. Nothing was written and no ` +
				`action was taken. Emit the call again as a single complete tool_calls ` +
				`block, with the whole value of each argument present — do not split an ` +
				`argument across repeated parameters, and do not describe the call in ` +
				`prose.\n\n` +
				`If the content is too long to fit in one response, do NOT send it in ` +
				`pieces — a second write to the same path replaces the first rather than ` +
				`appending, so chunking loses everything but the last chunk. Instead:\n` +
				`- To change part of an existing file, use fs_edit_text with a targeted ` +
				`old_str/new_str. It never requires emitting the whole file, so it works ` +
				`at any file size.\n` +
				`- To create a new file, write less content, or split the material across ` +
				`separate files with different paths.`,
			true,
			false,
			'Retrying incomplete tool call'
		);
	}

	logDebug('agent', `iteration ${iteration} branch=tool-call-rejected exhausted`, {
		reason,
		finish_reason: response.finish_reason
	});
	ctx.options.onComplete();
	ctx.options.onError(new ApiError(rejectedCallMessage(ctx, response, reason)));
	return 'complete';
}

/**
 * Why the turn ended. Only a `length` finish means the output ceiling did it;
 * the parser also refuses whole calls it can't read unambiguously (a repeated
 * parameter), where raising the ceiling would not help.
 */
function rejectedCallMessage(
	ctx: LoopContext,
	response: ChatCompletionResponse,
	reason: string
): string {
	if (response.finish_reason !== 'length') {
		return (
			`The model's tool call could not be run (${reason}), and it could not re-send ` +
			`it correctly within ${MAX_TRUNCATION_RETRIES} attempts. Nothing was written — ` +
			`no file was created or partially overwritten. Try again, or ask for the work ` +
			`in smaller steps.`
		);
	}
	const settingLabel = ctx.expectsFileOutput
		? 'Max response tokens (file writes)'
		: 'Max response tokens';
	return (
		`The model's tool call was cut off before it finished (${reason}), and it ` +
		`could not re-send it within ${MAX_TRUNCATION_RETRIES} attempts. Nothing ` +
		`was written — no file was created or partially overwritten. The response ` +
		`hit its ${ctx.maxResponseTokens}-token ceiling, which is roughly ` +
		`${Math.round((ctx.maxResponseTokens * TOKEN_BYTES_RATIO) / 1024)} KB of ` +
		`content before the model's reasoning is subtracted. Raise Settings → ` +
		`Inference → Model defaults → ${settingLabel}, or ask for a smaller piece of ` +
		`work. Note that editing an existing file (fs_edit_text) has no such limit ` +
		`— only rewriting one whole does.`
	);
}

/** File-write hallucination recovery. */
export function tryFileWriteRecovery(
	ctx: LoopContext,
	nudges: NudgeState,
	response: ChatCompletionResponse,
	iteration: number
): IterationOutcome | null {
	if (
		nudges.needsFileWriteNudge(ctx.expectsFileOutput) &&
		!looksLikeClarifyingQuestion(response.content || '')
	) {
		nudges.consumeFileWriteNudge();
		logDebug(
			'agent',
			`iteration ${iteration} branch=file-write-hallucination retry ${nudges.fileWriteRetryCount}`,
			{
				assistantContent: privateTextForLog(response.content ?? '', 400)
			}
		);
		nudges.armNarrateRecovery();
		return pushNudge(
			ctx,
			response,
			'You have not emitted an fs_write_* tool call this turn, so nothing has been ' +
				'written or changed. If the file needs writing or changing, emit that call ' +
				'now — fs_write_text for markdown or plain text, or fs_write_document / ' +
				'fs_write_spreadsheet / fs_write_slides for a binary document — with the complete ' +
				'content as the `content` argument and a short relative path, as a ' +
				'tool_calls block rather than a description of one. If the file is already ' +
				'correct and genuinely needs no change, say so directly instead of ' +
				'describing a write you did not make.',
			false,
			false,
			'Saving the requested file'
		);
	}
	return null;
}
