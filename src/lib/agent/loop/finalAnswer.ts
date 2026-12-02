/**
 * The terminal no-tool-call handler: the research nudges, steering, the
 * forced final tool, then committing or re-streaming the answer.
 */

import { ResponseCutOffError, messageText, type ChatCompletionResponse } from '#lib/api.ts';
import { isToolImageMessage } from '#lib/agent/toolImageMessage.ts';
import type { getChatTemplateKwargs, getSamplingParams } from '#lib/stores/settings.ts';
import { logDebug } from '#lib/debugLog.ts';
import { NudgeState } from '#lib/agent/loop/nudges.ts';
import { turnRunsSkill } from '#lib/skills/content.ts';
import type { IterationOutcome, LoopContext, LoopState } from '#lib/agent/loop/context.ts';
import {
	diversityNudgePrompt,
	hasNonThinkingContent,
	looksLikeImageOnlyRequest,
	outOfTokensMessage,
	phantomImageNudgePrompt,
	researchNudgePrompt,
	wroteRemoteImageMarkdown
} from '#lib/agent/loop/heuristics.ts';
import { streamFinalSynthesis } from '#lib/agent/loop/modelCall.ts';
import { forceFinalToolAlreadyCalled, forceFinalToolCall } from '#lib/agent/loop/forcedFinal.ts';
import { pushNudge } from '#lib/agent/loop/recovery.ts';
import { continueForSteering } from '#lib/agent/loop/steeringQueue.ts';

/**
 * Terminal no-tool-call handler: after the recovery guards have all
 * deferred, either nudge for source diversity, commit the clean non-stream
 * answer directly, or re-stream the final synthesis. Always returns a
 * terminal outcome.
 */
export async function finalizeNoToolCalls(
	ctx: LoopContext,
	state: LoopState,
	nudges: NudgeState,
	response: ChatCompletionResponse,
	sampling: ReturnType<typeof getSamplingParams>,
	templateKwargs: ReturnType<typeof getChatTemplateKwargs>,
	iteration: number
): Promise<IterationOutcome> {
	const { tools, options } = ctx;

	// Phantom-image gate. First, because a turn that invented its image URLs
	// has produced an answer promising pictures that cannot exist, and the
	// other gates would let that stand. Hero images returned by fetch_url /
	// research_url are real and eligible, so they don't trigger this gate.
	if (
		nudges.needsPhantomImageNudge(wroteRemoteImageMarkdown(response.content, nudges.knownImageUrls))
	) {
		nudges.consumePhantomImageNudge();
		logDebug('agent', `iteration ${iteration} branch=phantom-image-nudge`);
		nudges.armNarrateRecovery();
		return pushNudge(ctx, response, phantomImageNudgePrompt(), false, false, 'Finding real images');
	}

	const researched = researchGates(ctx, nudges, response, state.usedTools, iteration);
	if (researched) return researched;

	const steered = continueForSteering(ctx, state, response, iteration);
	if (steered) return steered;

	// Audit-style turns: the model is trying to answer in prose, but only a
	// forced-tool call carries a usable result. Pin the tool instead of
	// committing the prose (which the caller would discard).
	if (ctx.forceFinalTool && !forceFinalToolAlreadyCalled(ctx)) {
		await forceFinalToolCall(ctx, nudges);
		return 'complete';
	}

	// If this iteration's non-streaming check call already came back with a
	// clean, substantive answer, surface it directly through the stream
	// callbacks and skip the redundant re-stream.
	if (response.finish_reason === 'stop' && hasNonThinkingContent(response.content)) {
		const content = response.content ?? '';
		logDebug(
			'agent',
			`iteration ${iteration} branch=final-synthesis (commit non-stream response, skip re-stream)`,
			{ contentLen: content.length, usedTools: state.usedTools }
		);
		options.onStreamChunk({
			delta: { content },
			finish_reason: 'stop'
		});
		options.onComplete();
		return 'complete';
	}

	// Re-stream the final answer. After tools, forbid calling one (the model
	// is answering, not calling) and tailor the out-of-tokens hint; the
	// no-tools path keeps tools callable in case it still wants one.
	const postTools = state.usedTools;
	if (postTools) {
		logDebug('agent', `iteration ${iteration} branch=final-synthesis (post-tools re-stream)`, {
			reason:
				response.finish_reason === 'length'
					? 'non-stream truncated (length)'
					: 'non-stream had no usable content'
		});
	} else {
		logDebug('agent', `iteration ${iteration} branch=final-synthesis (no-tools)`);
	}
	// The tools stay in the request either way, so the prompt stays a cached
	// prefix (see streamFinalSynthesis).
	const { lastFinish, totalChunks, totalContent } = await streamFinalSynthesis(
		ctx,
		tools,
		sampling,
		templateKwargs,
		undefined,
		postTools
	);
	logDebug('agent', `final synthesis (${postTools ? 'post-tools' : 'no-tools'}) ended`, {
		chunks: totalChunks,
		contentLen: totalContent,
		lastFinish
	});
	options.onComplete();
	if (lastFinish === 'length') {
		options.onError(new ResponseCutOffError(outOfTokensMessage(ctx, postTools)));
	}
	return 'complete';
}

/**
 * The research and source-diversity nudges, or null when neither applies.
 * A skill's own steps say how much to research: `/weather` runs one script
 * and needs no sources, so neither gate applies to a turn that runs one.
 */
function researchGates(
	ctx: LoopContext,
	nudges: NudgeState,
	response: ChatCompletionResponse,
	usedTools: boolean,
	iteration: number
): IterationOutcome | null {
	const { messages } = ctx;
	if (turnRunsSkill(messages)) return null;

	// Research gate. Checked before the diversity gate because a turn that
	// only grabbed a picture has not researched at all, which is the more
	// basic failure of the two.
	const lastUserText = messageText(
		[...messages].reverse().find((m) => m.role === 'user' && !isToolImageMessage(m))?.content ?? ''
	);
	if (nudges.needsResearchNudge(usedTools, looksLikeImageOnlyRequest(lastUserText))) {
		nudges.consumeResearchNudge();
		logDebug('agent', `iteration ${iteration} branch=research-nudge`);
		nudges.armNarrateRecovery();
		return pushNudge(ctx, response, researchNudgePrompt(), false, false, 'Searching for sources');
	}

	// Diversity gate. Small/lean models and explicit Deep Research turns must
	// corroborate across ≥2 pages; medium models on normal turns only get
	// nudged if they ran web_search and opened zero pages.
	const minPages = !ctx.deepResearch && ctx.descriptor?.capabilityTier === 'medium' ? 1 : 2;
	if (nudges.needsDiversityNudge(usedTools, minPages)) {
		const fetchedCount = nudges.consumeDiversityNudge();
		logDebug('agent', `iteration ${iteration} branch=diversity-nudge`, {
			fetchedCount
		});
		nudges.armNarrateRecovery();
		return pushNudge(
			ctx,
			response,
			diversityNudgePrompt(fetchedCount),
			false,
			false,
			'Checking more sources'
		);
	}
	return null;
}
