/**
 * Executes a live Chat turn through `haruspex-core` with full UI parity
 * (streaming thinking + text, live tool steps, context usage, tok/s stats,
 * citations, and interactive checkpoint registration).
 */

import { registerSessionCheckpointHandler } from '#lib/agent/loop/checkpointGate.ts';
import { latestUserAudio } from '#lib/agent/loop/context.ts';
import { startHostedTurn, type HostedTurn } from '#lib/delegates/hostedTools.ts';
import { resolveBackendDescriptor } from '#lib/inference/descriptor.ts';
import { processCitations } from '#lib/markdown.ts';
import { applyCoreToolStep, runLiveCoreChatTurn } from '#lib/stores/chat/coreDriver.ts';
import {
	computeStats,
	extractUrlsFromSteps,
	lastUserFullText,
	lastUserImages,
	type TurnStats
} from '#lib/stores/chat/messages.ts';
import { markUnreadUnlessOpen, type Conversation } from '#lib/stores/chat/state.svelte.ts';
import { noteTurnFinished } from '#lib/agent/memory/scheduler.ts';
import type { ChatRun } from '#lib/stores/chatRun.svelte.ts';
import { updateContextUsage } from '#lib/stores/context.svelte.ts';
import { getActiveConversationId, getWorkingDirFor } from '#lib/stores/session.svelte.ts';
import { chatTurnMaxIterations, getSettings } from '#lib/stores/settings.ts';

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

export async function executeCoreChatTurn(
	conversation: Conversation,
	run: ChatRun,
	signal: AbortSignal,
	exhaustive: boolean,
	turnStats: TurnStats
): Promise<void> {
	const s = getSettings();
	const descriptor = resolveBackendDescriptor();
	const ctxSize = descriptor.contextSize;
	const workdir = getWorkingDirFor(conversation.id) ?? null;
	const images = lastUserImages(conversation);
	const unregisterCheckpoint = registerSessionCheckpointHandler(
		conversation.id,
		(event, withdrawn) => run.awaitCheckpoint(event, signal, withdrawn)
	);
	const hosted = hostChatTurn(conversation, workdir, descriptor.vision, exhaustive, images);
	let reply: string;
	try {
		reply = await runLiveCoreChatTurn({
			conversationId: conversation.id,
			content: lastUserFullText(conversation),
			images,
			desktop: hosted.desktop,
			workdir,
			thinkingEnabled: s.thinkingEnabled ?? null,
			reasoningEffort: s.reasoningEffort ?? null,
			customInstructions: s.customSystemPrompt?.trim() || null,
			maxIterations: chatTurnMaxIterations(
				s.chatMaxIterations,
				exhaustive,
				s.chatMaxIterationsEnabled
			),
			deepResearch: exhaustive,
			signal,
			onDelta: (text) => {
				run.streamingContent = text;
			},
			onUsage: (u) => {
				conversation.contextUsage = {
					promptTokens: u.promptTokens,
					completionTokens: u.completionTokens
				};
				if (getActiveConversationId() === conversation.id) {
					updateContextUsage(
						{
							prompt_tokens: u.promptTokens,
							completion_tokens: u.completionTokens,
							total_tokens: u.totalTokens
						},
						ctxSize
					);
				}
				turnStats.lastCallStats = {
					durationMs: Math.max(1, Date.now() - turnStats.startedAt),
					completionTokens: u.completionTokens
				};
			},
			onToolStep: (step) => {
				// The call that asked for the tool was working, not the answer.
				run.streamingContent = '';
				conversation.searchSteps = applyCoreToolStep(conversation.searchSteps, step);
			},
			onContextNotice: (detail) => (run.contextNotice = detail)
		});
	} finally {
		unregisterCheckpoint();
		hosted.end();
	}
	if (reply) commitReply(conversation, reply, turnStats);
}

/** Show core's answer with the turn's steps, sources and stats, as the turn's end. */
function commitReply(conversation: Conversation, reply: string, turnStats: TurnStats): void {
	const completedSteps = conversation.searchSteps.filter((st) => st.status === 'done');
	const fetched = extractUrlsFromSteps(completedSteps);
	const { citedUrls } = processCitations(reply, fetched);
	conversation.sourceUrls = citedUrls;
	const msgIdx = conversation.messages.length;
	if (completedSteps.length > 0) conversation.messageSteps[msgIdx] = completedSteps;
	const stats = computeStats(turnStats);
	if (stats) conversation.messageStats[msgIdx] = stats;
	conversation.messages = [...conversation.messages, { role: 'assistant', content: reply }];
	conversation.searchSteps = [];
	markUnreadUnlessOpen(conversation);
	// Memory extraction waits for the conversation to settle.
	noteTurnFinished(conversation.id);
}
