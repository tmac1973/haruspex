import { ApiError, type Usage } from '#lib/api.ts';
import type { AgentLoopOptions, AgentStopReason } from '#lib/agent/loop.ts';
import {
	AGENT_CHECK_STEP,
	markStepDone,
	markStepProgress,
	newRunningStep
} from '#lib/agent/steps.ts';
import { describeContextManaged } from '#lib/agent/contextBudget.ts';
import { diagnoseEmptyResponse } from '#lib/agent/diagnostics.ts';
import { logDebug } from '#lib/debugLog.ts';
import { urlForReport } from '#lib/utils/http.ts';
import { noteTurnFinished } from '#lib/agent/memory/scheduler.ts';
import { MEMORY_RECALL_STEP, type RecalledMemory } from '#lib/agent/memory/recall.ts';
import { resolveReplyImages } from '#lib/images/resolve.svelte.ts';
import { placeGeneratedImages } from '#lib/images/eligible.ts';
import { placeGeneratedAudio } from '#lib/audio/eligible.ts';
import { getActiveConversationId } from '#lib/stores/session.svelte.ts';
import { processCitations, renderMarkdown, stripToolCallArtifacts } from '#lib/markdown.ts';
import { appendStreamDelta, createThinkStreamState } from '#lib/agent/thinkStream.ts';
import { updateContextUsage } from '#lib/stores/context.svelte.ts';
import type { ChatRun } from '#lib/stores/chatRun.svelte.ts';
import { dbSaveMessage } from '#lib/stores/db.ts';
import {
	activeRun,
	getActiveConversation,
	getExhaustiveResearch,
	markUnreadUnlessOpen,
	setExhaustiveResearch,
	type Conversation
} from '#lib/stores/chat/state.svelte.ts';
import {
	commitMessage,
	extractUrlsFromSteps,
	userMessageOf,
	type TurnStats
} from '#lib/stores/chat/messages.ts';

export function getSourceUrls(): string[] {
	const conv = getActiveConversation();
	if (!conv) return [];
	const run = activeRun();
	if (run.generating && run.streamingContent) {
		const fetched = extractUrlsFromSteps(conv.searchSteps);
		const { citedUrls } = processCitations(run.streamingContent, fetched);
		return citedUrls;
	}
	return conv.sourceUrls;
}

export function renderStreamingHtml(text: string): string {
	if (!text) return '';
	const conv = getActiveConversation();
	const fetched = extractUrlsFromSteps(conv?.searchSteps ?? []);
	const { content } = processCitations(text, fetched);
	return renderMarkdown(content);
}

export function handleTurnError(run: ChatRun, e: unknown): void {
	const msg =
		e instanceof ApiError
			? e.message
			: e instanceof Error && e.message
				? e.message
				: 'An unexpected error occurred.';
	logDebug('chat', 'turn error', { error: msg });
	run.fail(msg, run.currentTurnId);
}

/** The subset of AgentLoopOptions wired up per turn by sendMessage. */
export type AgentLoopCallbacks = Pick<
	AgentLoopOptions,
	| 'onUsageUpdate'
	| 'onContextManaged'
	| 'onCallStats'
	| 'onToolStart'
	| 'onToolProgress'
	| 'onToolEnd'
	| 'onToolRoundStart'
	| 'onNudge'
	| 'onStreamChunk'
	| 'onComplete'
	| 'onError'
	| 'takeSteering'
	| 'onSteering'
>;

function endExhaustiveResearch(exhaustive: boolean): void {
	if (exhaustive && getExhaustiveResearch()) setExhaustiveResearch(false);
}

/** Commit (or diagnose) the streamed answer when the agent loop finishes. */
export function finalizeStreamedTurn(
	conversation: Conversation,
	run: ChatRun,
	turnStats: TurnStats,
	exhaustive: boolean,
	stopReason?: AgentStopReason
): void {
	const streamingContent = run.streamingContent;
	const fetched = extractUrlsFromSteps(conversation.searchSteps);
	const processed = processCitations(stripToolCallArtifacts(streamingContent).trim(), fetched);
	const finalContent = processed.content
		? placeGeneratedAudio(
				placeGeneratedImages(processed.content, conversation.searchSteps),
				conversation.searchSteps
			)
		: processed.content;
	const stepsThisTurn = [...conversation.searchSteps];

	if (finalContent) {
		logDebug('chat', 'onComplete commit', {
			rawStreamingLen: streamingContent.length,
			finalContentLen: finalContent.length,
			citedUrls: processed.citedUrls.map(urlForReport),
			stopReason
		});
		commitMessage(conversation, finalContent, turnStats, stopReason);
		endExhaustiveResearch(exhaustive);
	} else {
		const diagnosis = diagnoseEmptyResponse(conversation.searchSteps, streamingContent);
		logDebug('chat', `onComplete empty → diagnosis ${diagnosis.type}`, {
			rawStreamingLen: streamingContent.length,
			diagnosis
		});
		if (diagnosis.type === 'commit') {
			commitMessage(conversation, diagnosis.content, turnStats, stopReason);
			endExhaustiveResearch(exhaustive);
		} else {
			run.errorMessage = diagnosis.message;
			run.errorTurnId = run.currentTurnId;
		}
	}
	conversation.sourceUrls = processed.citedUrls;
	if (finalContent) {
		void resolveReplyImages(
			conversation.id,
			finalContent,
			stepsThisTurn,
			() => getActiveConversationId() === conversation.id
		);
	}
	markUnreadUnlessOpen(conversation);
	noteTurnFinished(conversation.id);
}

/** Record which memories were injected, as a step on this turn. */
export function recordRecallStep(
	conversation: Conversation,
	turnId: number | null,
	memories: RecalledMemory[]
): void {
	if (memories.length === 0) return;
	conversation.searchSteps = [
		...conversation.searchSteps,
		{
			id: `memory-recall-${turnId}`,
			toolName: MEMORY_RECALL_STEP,
			query: `${memories.length} ${memories.length === 1 ? 'memory' : 'memories'} recalled`,
			status: 'done' as const,
			args: { memories }
		}
	];
}

function buildToolCallbacks(
	conversation: Conversation,
	clearIfProvisional: () => void
): Pick<AgentLoopCallbacks, 'onToolStart' | 'onToolProgress' | 'onToolEnd'> {
	return {
		onToolStart: (call) => {
			clearIfProvisional();
			conversation.searchSteps = [...conversation.searchSteps, newRunningStep(call)];
		},
		onToolProgress: (call, status) => {
			conversation.searchSteps = markStepProgress(conversation.searchSteps, call, status);
		},
		onToolEnd: (call, result, thumbDataUrl, artifacts, lintIssues, heroImage) => {
			conversation.searchSteps = markStepDone(
				conversation.searchSteps,
				call,
				result,
				thumbDataUrl,
				artifacts,
				lintIssues,
				heroImage
			);
		}
	};
}

/** Build the agent-loop callback bundle for one turn. */
export function buildAgentLoopCallbacks(
	conversation: Conversation,
	run: ChatRun,
	activeCtxSize: number,
	turnStats: TurnStats,
	exhaustive: boolean
): AgentLoopCallbacks {
	let thinkState = createThinkStreamState();
	let showingProvisional = false;
	let nudgeSeq = 0;
	const clearProvisional = () => {
		run.streamingContent = '';
		thinkState = createThinkStreamState();
		showingProvisional = false;
	};
	return {
		...buildToolCallbacks(conversation, () => {
			if (showingProvisional) clearProvisional();
		}),
		onUsageUpdate: (u: Usage) => {
			if (getActiveConversationId() === conversation.id) updateContextUsage(u, activeCtxSize);
			conversation.contextUsage = {
				promptTokens: u.prompt_tokens,
				completionTokens: u.completion_tokens
			};
		},
		onContextManaged: (info) => {
			run.contextNotice = describeContextManaged(info);
		},
		onCallStats: (stats) => {
			turnStats.lastCallStats = stats;
		},
		onToolRoundStart: () => {
			clearProvisional();
			showingProvisional = true;
		},
		onNudge: (reason) => {
			clearProvisional();
			nudgeSeq += 1;
			conversation.searchSteps = [
				...conversation.searchSteps,
				{
					id: `agent-check-${run.currentTurnId}-${nudgeSeq}`,
					toolName: AGENT_CHECK_STEP,
					query: reason,
					status: 'done' as const
				}
			];
		},
		onStreamChunk: (chunk, meta) => {
			if (meta?.provisional) showingProvisional = true;
			else if (showingProvisional) clearProvisional();
			run.streamingContent = appendStreamDelta(run.streamingContent, chunk.delta, thinkState);
		},
		onComplete: (meta) => {
			if (meta?.undeliveredSteering) run.handBack(meta.undeliveredSteering);
			if (meta?.aborted) return;
			finalizeStreamedTurn(conversation, run, turnStats, exhaustive, meta?.stopReason);
		},
		onError: (e) => handleTurnError(run, e),
		takeSteering: () => run.takeSteering(),
		onSteering: (steers) => {
			for (const m of steers) {
				const message = userMessageOf(m.text, m.images ?? []);
				conversation.messages.push(message);
				void dbSaveMessage(conversation.id, message);
			}
		}
	};
}
