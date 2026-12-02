/**
 * Running one iteration's tool calls and appending their results.
 */

import type { ChatCompletionResponse, ChatMessage } from '#lib/api.ts';
import { toolRoundText } from '#lib/agent/textToolCalls.ts';
import type { ResolvedToolCall } from '#lib/agent/parser.ts';
import { coerceCallArguments, executeTool } from '#lib/agent/tools/index.ts';
import { toolUsesModel } from '#lib/agent/tools/registry.ts';
import {
	argumentsFit,
	deferredFamilyOf,
	deferredToolName,
	familyResult,
	loadedFamilies
} from '#lib/agent/tools/_deferredLoaded.ts';
import { toolResult, type DeferredFamily } from '#lib/agent/tools/types.ts';
import { isFetchFailureResult, isToolErrorResult } from '#lib/agent/tools/_helpers.ts';
import { argumentShape, isVerbosePayloads, logDebug } from '#lib/debugLog.ts';
import { MAKING_TOOLS, NudgeState } from '#lib/agent/loop/nudges.ts';
import { StucknessState } from '#lib/agent/loop/stuckness.ts';
import {
	planToolBatches,
	runToolBatch,
	toolCallConcurrency
} from '#lib/agent/loop/parallelTools.ts';
import { createSlotLender, laneConcurrency } from '#lib/agent/inferenceQueue.svelte.ts';
import { appendMessage, type LoopContext } from '#lib/agent/loop/context.ts';
import { raceWithAbort } from '#lib/agent/loop/modelCall.ts';
import { startRecallRound } from '#lib/agent/loop/responseRoom.ts';
import { runReleasingSlot } from '#lib/agent/loop/slotRelease.ts';

/** The family `name` belongs to, when this turn defers it and it is not loaded. */
function unloadedFamily(ctx: LoopContext, name: string): DeferredFamily | undefined {
	const family = deferredFamilyOf(name, ctx.deferredTools);
	return family && !loadedFamilies(ctx.messages).has(family.id) ? family : undefined;
}

/**
 * A call to a tool this turn lists but has not loaded. When the model's
 * arguments fit its schema, it runs and `family` loads with its result; when
 * they don't, they were a guess, and `answer` gives only the schemas.
 */
function unloadedCall(
	ctx: LoopContext,
	call: ResolvedToolCall,
	args: Record<string, unknown>
): { family?: DeferredFamily; answer?: string } {
	const family = unloadedFamily(ctx, call.name);
	if (!family) return {};
	const schema = family.schemas.find((s) => s.function.name === call.name);
	if (argumentsFit(schema, args)) return { family };
	return { answer: `${familyResult(family)}\nCall ${call.name} again with these parameters.` };
}

/**
 * A call to a deferred tool by a hyphenated name (`video-probe`), renamed to
 * the tool. The history keeps the name the model wrote.
 */
function withDeferredName(call: ResolvedToolCall, ctx: LoopContext): ResolvedToolCall {
	const name = deferredToolName(call.name, ctx.deferredTools);
	if (!name || name === call.name) return call;
	return {
		...call,
		name,
		wire: call.wire ?? { name: call.name, arguments: call.arguments }
	};
}

/**
 * The text kept on a round's calls message. It is dropped (the model
 * regenerates its answer after seeing tool results) unless the caller streamed
 * the round: then the user has read it, and it stays, minus reasoning and any
 * calls written as text. The sentence answering steering is the exception: a
 * caller that doesn't stream rounds gets it as answer text, so the user sees
 * it now.
 */
function toolRoundContent(
	options: LoopContext['options'],
	response: ChatCompletionResponse | undefined,
	steeringReply: boolean
): string {
	if (!options.streamToolRounds && !steeringReply) return '';
	const text = toolRoundText(response?.content);
	if (steeringReply && !options.streamToolRounds && text) {
		options.onStreamChunk({ delta: { content: `${text}\n\n` }, finish_reason: null });
	}
	return text;
}

/** The response's `reasoning_details` and their `served_by`, for the tool round's message. */
function reasoningEcho(response: ChatCompletionResponse | undefined): Partial<ChatMessage> {
	if (!response?.reasoning_details?.length) return {};
	const { reasoning_details, served_by } = response;
	return served_by ? { reasoning_details, served_by } : { reasoning_details };
}

/**
 * Execute the model's tool calls: append the assistant tool_calls message,
 * then run each tool (raced against the abort signal), stream its result back
 * through the callbacks, update nudge bookkeeping, and append the tool result
 * message. Consecutive read-only calls may run side by side (see
 * `parallelTools`); their results are still appended in call order. Throws
 * AbortError if the signal fires mid-tool.
 *
 * Returns `allWebReadsBlocked: true` when EVERY call this iteration was a web
 * read (fetch_url / research_url / web_search) that came back externally
 * blocked — a 403 / bot-detection / paywall page, or a rate-limited search.
 * The driver uses this to grant a bounded free retry: a page the model could
 * not have avoided failing on shouldn't consume the turn budget and force an
 * incomplete answer.
 */
export async function executeToolCalls(
	ctx: LoopContext,
	nudges: NudgeState,
	toolCalls: ResolvedToolCall[],
	response?: ChatCompletionResponse,
	/** The response answers steering (see `steeringNote`): show its text. */
	steeringReply = false,
	stuckness: StucknessState = new StucknessState()
): Promise<{ allWebReadsBlocked: boolean }> {
	const { signal, options } = ctx;
	toolCalls = toolCalls.map((call) => withDeferredName(call, ctx));
	// Count calls that were web reads blocked by an external resource. When
	// this equals toolCalls.length, the whole iteration was wasted on blocks.
	let blockedWebReads = 0;

	// Append assistant message with tool calls, with `toolRoundContent`.
	// For OpenRouter reasoning models, echo `reasoning_details` back
	// unmodified so multi-turn reasoning quality is preserved across the
	// tool loop (OpenRouter docs: reasoning_details must be threaded verbatim),
	// with `served_by`, which keeps the next request on the provider that
	// can verify them.
	const roundText = toolRoundContent(options, response, steeringReply);
	appendMessage(ctx, {
		role: 'assistant',
		content: roundText,
		tool_calls: toolCalls.map((tc) => ({
			id: tc.id,
			type: 'function' as const,
			function: {
				name: tc.wire?.name ?? tc.name,
				arguments: JSON.stringify(tc.wire?.arguments ?? tc.arguments)
			}
		})),
		...reasoningEcho(response)
	});
	startRecallRound(ctx);

	// Read-only calls run side by side when the lane takes parallel requests;
	// everything else, and every call on a serialized lane, one at a time.
	const concurrency = toolCallConcurrency(laneConcurrency(ctx.backend ?? undefined));
	const runInSlot =
		concurrency > 1 ? createSlotLender({ backend: ctx.backend ?? undefined, signal }) : undefined;

	// A tool waiting on the user gives the slot back at once (`releaseSlot`),
	// unless its batch calls the model: then the slot is in use, perhaps lent
	// to a child with no ticket of its own (`createSlotLender`).
	const releaseSlot = () => ctx.slot?.release();
	const runCall = async (call: ResolvedToolCall, batchUsesModel: boolean) => {
		if (signal?.aborted) throw new DOMException('Aborted', 'AbortError');

		// Arguments carry email bodies, file contents and shell commands, and this
		// buffer goes into the feedback bundle: by default each value's type and
		// size, which still shows a model sending an empty `target` or `path`.
		logDebug('agent', `tool start: ${call.name}`, {
			args: isVerbosePayloads() ? call.arguments : argumentShape(call.arguments)
		});
		// Coerced, as the executor will see them. A stage that captures a
		// structured answer here read the model's raw arguments: an `entries`
		// array sent as a JSON string was walked character by character, and
		// a night's asset spec was rejected as dozens of "entries with no id".
		const coerced = coerceCallArguments(call.name, call.arguments);
		options.onToolStart({ ...call, arguments: coerced });
		const unloaded = unloadedCall(ctx, call, coerced);
		if (unloaded.answer !== undefined) {
			options.onToolEnd(call, unloaded.answer);
			return toolResult(unloaded.answer);
		}
		// Race the tool call against the abort signal. Most tools dispatch
		// to Tauri commands or fetch and don't honor signal themselves, so
		// without this race a cancel mid-tool waits for the tool to finish
		// before taking effect — which from the user's perspective looks
		// like the cancel button is broken. The orphaned Rust work
		// completes silently; its result is discarded.
		const output = await raceWithAbort(
			executeTool(call.name, call.arguments, {
				workingDir: ctx.workingDir,
				signal,
				pendingImages: ctx.pendingImages,
				userImages: ctx.userImages,
				userAudio: ctx.userAudio,
				visionSupported: ctx.options.visionSupported ?? true,
				deepResearch: ctx.deepResearch,
				shellMode: ctx.shellMode,
				codeMode: ctx.codeMode,
				codeAutoApprove: ctx.codeAutoApprove,
				interactive: ctx.interactive,
				conversationId: ctx.conversationId,
				notebookChat: ctx.notebookChat,
				backend: ctx.backend,
				runInSlot,
				releaseSlot: ctx.slot && !batchUsesModel ? releaseSlot : undefined,
				turnSlot: ctx.slot,
				askUser: ctx.askUser,
				deferredTools: ctx.deferredTools,
				skills: ctx.skills,
				writeRoot: ctx.writeRoot,
				writablePaths: ctx.writablePaths,
				shellCwd: ctx.shellCwd,
				shellSessionId: ctx.shellSessionId,
				codeSessionId: ctx.codeSessionId,
				jobRunId: ctx.jobRunId,
				shellSandbox: ctx.shellSandbox,
				requester: ctx.requester,
				codeReadOnly: ctx.codeReadOnly,
				codeRemote: ctx.codeRemote,
				codeWriteGuard: ctx.codeWriteGuard,
				codeEffort: ctx.codeEffort,
				subtask: ctx.subtask,
				subtasksStartedThisTurn: ctx.subtasksStartedThisTurn,
				codeHelperConfig: options.codeHelperConfig ?? null,
				codeMcpServers: ctx.codeMcpServers,
				toolAllowlist: ctx.toolAllowlist,
				transcript: () => ctx.messages,
				feedbackThisTurn: ctx.feedbackThisTurn,
				feedback: options.feedback,
				toolCallId: call.id,
				recallArchive: ctx.recallArchive,
				onSubtask: (state) => options.onSubtaskUpdate?.(call, state),
				onSubtaskUsage: options.onSubtaskUsage,
				subtaskStops: options.subtaskStops,
				startBackgroundSubtask: options.startBackgroundSubtask,
				jobSubtasks: options.jobSubtasks,
				onApprovalWait: options.onApprovalWait,
				wslDistro: ctx.wslDistro,
				filesWrittenThisTurn: ctx.filesWrittenThisTurn,
				filesRewritableThisTurn: ctx.filesRewritableThisTurn,
				onProgress: (status: string) => options.onToolProgress?.(call, status)
			}),
			signal
		);
		logDebug('agent', `tool end: ${call.name}`, {
			resultLen: output.result.length,
			// Results carry the same email bodies and files as arguments do.
			resultPreview: isVerbosePayloads() ? output.result : undefined,
			hasThumbnail: !!output.thumbDataUrl,
			artifactCount: output.artifacts?.length ?? 0
		});
		options.onToolEnd(
			call,
			output.result,
			output.thumbDataUrl,
			output.artifacts,
			output.lintIssues,
			output.heroImage,
			output.fileDiff
		);
		// It ran before its family loaded: the result carries the family, so
		// the model has the schemas from here on.
		const loads = unloaded.family;
		return loads
			? { ...output, result: `${familyResult(loads)}\n\n${call.name} result:\n${output.result}` }
			: output;
	};

	// In call order, whatever order the calls finished in.
	const recordResult = (call: ResolvedToolCall, output: Awaited<ReturnType<typeof runCall>>) => {
		// Track successful file-write calls so the hallucination check
		// knows a real write happened.
		if (call.name.startsWith('fs_write_') && !output.result.includes('"error"')) {
			nudges.markFileWritten();
		}

		// Prepend a "[Source: <url>]" header to successful page fetches.
		let toolContent = output.result;
		if (call.name === 'image_search') {
			nudges.markImageSearchUsed();
		}
		if (MAKING_TOOLS.has(call.name) && !isToolErrorResult(toolContent)) {
			nudges.markSomethingMade();
		}
		let isBlockedWebRead = false;
		if (call.name === 'web_search') {
			nudges.markWebSearchUsed();
			// A search that errored out (rate-limited engines, bot gate) left the
			// model with nothing to work with — count it as an external block.
			if (isToolErrorResult(toolContent)) {
				blockedWebReads++;
				isBlockedWebRead = true;
			}
		}
		if (call.name === 'fetch_url' || call.name === 'research_url') {
			const url = call.arguments.url as string | undefined;
			if (isFetchFailureResult(toolContent)) {
				// 403 / bot detection / paywall — the page is unreadable through
				// no fault of the model. Don't let it cost the turn budget.
				blockedWebReads++;
				isBlockedWebRead = true;
			} else if (url) {
				nudges.recordFetchedUrl(url);
				if (output.heroImage) nudges.recordFetchedImage(output.heroImage);
				// The hero image goes on its own line beside the Source header,
				// and the line is omitted entirely when the page declared none —
				// an empty field is something a small model will try to fill in.
				const imageLine = output.heroImage ? `\n[Image: ${output.heroImage}]` : '';
				toolContent = `[Source: ${url}]${imageLine}\n\n${toolContent}`;
			}
		}

		// Cross-tool stuckness / doom-loop guard: identical repeats, 2-step
		// ping-pong cycles, and consecutive tool-error streaks (excluding
		// externally blocked web reads).
		toolContent = stuckness.recordToolCall(call, toolContent, isBlockedWebRead);

		appendMessage(ctx, {
			role: 'tool',
			tool_call_id: call.id,
			content: toolContent
		});
	};

	// A batch that runs past a few seconds gives the turn's slot back, and it
	// stays given back through the batches after it until one calls the model
	// itself, or the tools are done: the loop holds its slot whenever this
	// returns. A stop while it waits to come back throws AbortError.
	for (const batch of planToolBatches(toolCalls)) {
		if (batch.some((call) => toolUsesModel(call.name))) {
			await ctx.slot?.reacquire();
			await runToolBatch(batch, concurrency, (c) => runCall(c, true), recordResult);
		} else {
			await runReleasingSlot(ctx.slot, () =>
				runToolBatch(batch, concurrency, (c) => runCall(c, false), recordResult)
			);
		}
	}
	await ctx.slot?.reacquire();

	// Whole iteration spent on web reads that were all blocked → signal the
	// driver to grant a free retry. An empty toolCalls list never reaches here.
	return { allWebReadsBlocked: blockedWebReads === toolCalls.length };
}
