/**
 * Executes a live Chat turn through `haruspex-core` with full UI parity
 * (streaming thinking + text, live tool steps, context usage, tok/s stats,
 * citations, and interactive checkpoint registration).
 */

import { registerSessionCheckpointHandler } from '#lib/agent/checkpointGate.ts';
import { latestUserAudio } from '#lib/agent/latestUser.ts';
import { startHostedTurn, type HostedTurn } from '#lib/delegates/hostedTools.ts';
import { resolveBackendDescriptor } from '#lib/inference/descriptor.ts';
import { processCitations } from '#lib/markdown.ts';
import {
	adoptSaved,
	agentStopReason,
	applyCoreToolStep,
	runLiveCoreChatTurn,
	type CoreToolStepUpdate,
	type CoreUsageUpdate
} from '#lib/stores/chat/coreDriver.ts';
import { steeringFrom } from '#lib/stores/code/coreOutcome.ts';
import {
	computeStats,
	extractUrlsFromSteps,
	lastUserFullText,
	lastUserImages,
	type TurnStats
} from '#lib/stores/chat/messages.ts';
import { markUnreadUnlessOpen, type Conversation } from '#lib/stores/chat/state.svelte.ts';
import type { AgentStopReason } from '#lib/agent/turnTypes.ts';
import type { ChatRun } from '#lib/stores/chatRun.svelte.ts';
import { updateContextUsage } from '#lib/stores/context.svelte.ts';
import { getActiveConversationId, getWorkingDirFor } from '#lib/stores/session.svelte.ts';
import { chatTurnMaxIterations, getSettings, turnReasoning } from '#lib/stores/settings.ts';

/** What this window decides for the conversation's turn, and its hosted tools' context. */
function hostChatTurn(
	conversation: Conversation,
	workdir: string | null,
	vision: boolean,
	exhaustive: boolean,
	images: string[]
): HostedTurn {
	return startHostedTurn(
		conversation.id,
		{
			messages: conversation.messages,
			workingDir: workdir,
			deepResearch: exhaustive,
			visionSupported: vision,
			interactive: true,
			conversationId: conversation.id
		},
		{
			workingDir: workdir,
			conversationId: conversation.id,
			userImages: images,
			userAudio: latestUserAudio(conversation.messages),
			visionSupported: vision,
			deepResearch: exhaustive,
			filesWrittenThisTurn: new Set(),
			shellMode: false,
			codeMode: false,
			codeAutoApprove: false,
			interactive: true
		}
	);
}

/** How a turn's events show in its chat as they come. */
export function chatTurnView(conversation: Conversation, run: ChatRun) {
	const { contextSize } = resolveBackendDescriptor();
	return {
		onUsage: (u: CoreUsageUpdate) => {
			conversation.contextUsage = {
				promptTokens: u.promptTokens,
				completionTokens: u.completionTokens
			};
			if (getActiveConversationId() !== conversation.id) return;
			updateContextUsage(
				{
					prompt_tokens: u.promptTokens,
					completion_tokens: u.completionTokens,
					total_tokens: u.totalTokens
				},
				contextSize
			);
		},
		onToolStep: (step: CoreToolStepUpdate) => {
			// The call that asked for the tool was working, not the answer.
			run.streamingContent = '';
			conversation.searchSteps = applyCoreToolStep(conversation.searchSteps, step);
		},
		onContextNotice: (detail: string) => {
			run.contextNotice = detail;
		},
		onSteeringTaken: (count: number, messages?: string[]) =>
			run.steeringTaken(count, messages?.map(steeringFrom))
	};
}

export async function executeCoreChatTurn(
	conversation: Conversation,
	run: ChatRun,
	signal: AbortSignal,
	exhaustive: boolean,
	turnStats: TurnStats
): Promise<void> {
	const s = getSettings();
	const descriptor = resolveBackendDescriptor();
	const reasoning = turnReasoning(descriptor);
	const workdir = getWorkingDirFor(conversation.id) ?? null;
	const images = lastUserImages(conversation);
	const unregisterCheckpoint = registerSessionCheckpointHandler(
		conversation.id,
		(event, withdrawn) => run.awaitCheckpoint(event, signal, withdrawn)
	);
	const hosted = hostChatTurn(conversation, workdir, descriptor.vision, exhaustive, images);
	const view = chatTurnView(conversation, run);
	let reply: string;
	let stop: AgentStopReason | null = null;
	run.aloud = run.spoken;
	try {
		reply = await runLiveCoreChatTurn({
			conversationId: conversation.id,
			content: lastUserFullText(conversation),
			images,
			desktop: hosted.desktop,
			workdir,
			// The model's own choice, then Model defaults (`turnReasoning`).
			thinkingEnabled: reasoning.thinking,
			reasoningEffort: reasoning.effort,
			customInstructions: s.customSystemPrompt?.trim() || null,
			maxIterations: chatTurnMaxIterations(
				s.chatMaxIterations,
				exhaustive,
				s.chatMaxIterationsEnabled
			),
			deepResearch: exhaustive,
			spoken: run.aloud,
			signal,
			onDelta: (text) => {
				run.streamingContent = text;
			},
			...view,
			onUsage: (u) => {
				view.onUsage(u);
				turnStats.lastCallStats = {
					durationMs: Math.max(1, Date.now() - turnStats.startedAt),
					completionTokens: u.completionTokens
				};
			},
			onComplete: (reason) => (stop = agentStopReason(reason)),
			onSaved: (saved) => adoptSaved(conversation, saved)
		});
	} finally {
		unregisterCheckpoint();
		hosted.end();
	}
	if (reply) commitReply(conversation, reply, turnStats, stop);
	else if (!signal.aborted) {
		// Core saves no message for an empty answer; without an error the
		// chat would just stop, with nothing to say why.
		throw new Error('The model ended its turn without an answer.');
	}
}

/**
 * Show core's answer with the turn's steps, sources and stats, as the turn's
 * end. An answer core stopped (`stop`) gets the stop marker with Continue, and
 * the chat's waiting notices are held until the user goes on.
 */
function commitReply(
	conversation: Conversation,
	reply: string,
	turnStats: TurnStats,
	stop: AgentStopReason | null
): void {
	const completedSteps = conversation.searchSteps.filter((st) => st.status === 'done');
	const fetched = extractUrlsFromSteps(completedSteps);
	const { citedUrls } = processCitations(reply, fetched);
	conversation.sourceUrls = citedUrls;
	const msgIdx = conversation.messages.length;
	if (completedSteps.length > 0) conversation.messageSteps[msgIdx] = completedSteps;
	const stats = computeStats(turnStats);
	if (stats) conversation.messageStats[msgIdx] = stats;
	if (stop) conversation.messageStops[msgIdx] = stop;
	conversation.messages = [...conversation.messages, { role: 'assistant', content: reply }];
	conversation.searchSteps = [];
	markUnreadUnlessOpen(conversation);
}
