/**
 * The streamed tool round: one model call that offers tools, sent as a stream
 * so a UI can show it as it is written, and resolved to the response a
 * non-streaming call would have returned. A transient in-band error is logged
 * with what the round had begun, then the round is sent again.
 */

import {
	abortableDelay,
	ApiError,
	chatCompletionStream,
	isRetriableStatus,
	type ChatCompletionOptions,
	type ChatCompletionResponse,
	type StreamChunk
} from '#lib/api.ts';
import { StreamResponseAssembler } from '#lib/streamAssembly.ts';
import { isVerbosePayloads, logDebug } from '#lib/debugLog.ts';
import type { LoopContext } from '#lib/agent/loop/context.ts';

/**
 * Retries of a streamed tool round that a server ended with an in-band error
 * (after the 200), and the wait before each. The HTTP retry in `api.ts` never
 * sees these: the request succeeded and the failure arrives inside the stream.
 */
const MAX_IN_BAND_RETRIES = 2;
const IN_BAND_RETRY_DELAY_MS = 1000; // 1s, then 2s

/** Longest prefix of a half-written tool call's arguments the debug log keeps. */
const PARTIAL_ARGS_LOG_CHARS = 200;

type InBandError = NonNullable<StreamChunk['error']>;

/**
 * Whether an in-band error is worth sending the round again for. Same rule as
 * an HTTP status: 5xx, 408 and 429 are transient. No code at all (MiniMax's
 * "Internal server error. Please retry your request.") counts as transient,
 * since it asks for exactly that.
 */
function isTransientInBandError(error: InBandError): boolean {
	return typeof error.code !== 'number' || isRetriableStatus(error.code);
}

/**
 * Log an in-band error with what the round had written when it came: the
 * payload as the server sent it, and each tool call the model had begun.
 * Without these a report says only "Internal server error".
 */
function logInBandError(
	chunk: StreamChunk,
	assembler: StreamResponseAssembler,
	chunks: number,
	attempt: number
): void {
	const verbose = isVerbosePayloads();
	const calls = assembler.partials().map((call) => ({
		name: call.name ?? null,
		argsLen: call.argsSoFar.length,
		...(verbose ? { argsStart: call.argsSoFar.slice(0, PARTIAL_ARGS_LOG_CHARS) } : {})
	}));
	const error = chunk.error ?? {};
	logDebug('agent', 'streamed tool round: in-band error', {
		attempt,
		chunks,
		error,
		...(verbose ? { payload: chunk.errorPayload } : {}),
		transient: isTransientInBandError(error),
		partialToolCalls: calls
	});
}

/**
 * One tool round, streamed: forwards the reasoning and text to
 * `onStreamChunk` as provisional, each tool call's progress to
 * `onToolCallDelta`, and resolves to the response `chatCompletion` would have
 * returned (see `StreamResponseAssembler`). Usage is reported by the caller
 * from that response, once, as for a non-streaming call.
 *
 * A transient in-band error is retried: nothing of the round has run yet, and
 * `onToolRoundStart` tells the UI to drop what it showed of the failed try.
 */
export async function streamToolRound(
	ctx: LoopContext,
	options: ChatCompletionOptions,
	signal: AbortSignal | undefined
): Promise<ChatCompletionResponse> {
	for (let attempt = 0; ; attempt++) {
		const result = await streamToolRoundOnce(ctx, options, signal, attempt);
		if (!('error' in result)) return result.response;
		const { error } = result;
		if (attempt >= MAX_IN_BAND_RETRIES || !isTransientInBandError(error)) {
			throw new ApiError(error.message ?? 'The model stream failed.', error.code);
		}
		const delay = IN_BAND_RETRY_DELAY_MS * 2 ** attempt;
		logDebug('agent', `streamed tool round: retry ${attempt + 1}/${MAX_IN_BAND_RETRIES}`, {
			delayMs: delay
		});
		await abortableDelay(delay, signal); // rejects on abort → propagates out
	}
}

/** One try of a streamed tool round: the response, or the in-band error that ended it. */
async function streamToolRoundOnce(
	ctx: LoopContext,
	options: ChatCompletionOptions,
	signal: AbortSignal | undefined,
	attempt: number
): Promise<{ response: ChatCompletionResponse } | { error: InBandError }> {
	ctx.options.onToolRoundStart?.();
	const assembler = new StreamResponseAssembler();
	let chunks = 0;
	for await (const chunk of chatCompletionStream(options, signal)) {
		// An in-band error (OpenRouter, MiniMax, after the 200) would otherwise
		// assemble into an empty response and be handled as a model that said
		// nothing.
		if (chunk.error) {
			logInBandError(chunk, assembler, chunks, attempt);
			return { error: chunk.error };
		}
		chunks++;
		assembler.push(chunk);
		forwardToolRoundChunk(ctx, chunk, assembler);
	}
	const response = assembler.finish();
	logDebug('agent', 'streamed tool round assembled', {
		finish_reason: response.finish_reason,
		content_len: response.content?.length ?? 0,
		tool_calls: response.tool_calls?.map((c) => ({
			name: c.function.name,
			argsLen: c.function.arguments.length
		}))
	});
	return { response };
}

function forwardToolRoundChunk(
	ctx: LoopContext,
	chunk: StreamChunk,
	assembler: StreamResponseAssembler
): void {
	const { delta } = chunk;
	if (delta.content || delta.reasoning_content || delta.reasoning) {
		ctx.options.onStreamChunk(chunk, { provisional: true });
	}
	if (!ctx.options.onToolCallDelta) return;
	for (const tc of delta.tool_calls ?? []) {
		const call = assembler.partial(tc.index);
		if (call) ctx.options.onToolCallDelta(tc.index, call);
	}
}
