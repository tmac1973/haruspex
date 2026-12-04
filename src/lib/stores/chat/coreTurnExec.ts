/**
 * Executes a live Chat turn through `haruspex-core` with full UI parity
 * (streaming thinking + text, live tool steps, context usage, tok/s stats,
 * citations, and interactive checkpoint registration).
 */

import { registerSessionCheckpointHandler } from '#lib/agent/loop/checkpointGate.ts';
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
import { type Conversation } from '#lib/stores/chat/state.svelte.ts';
import type { ChatRun } from '#lib/stores/chatRun.svelte.ts';
import { updateContextUsage } from '#lib/stores/context.svelte.ts';
import { getActiveConversationId, getWorkingDirFor } from '#lib/stores/session.svelte.ts';
import { chatTurnMaxIterations, getSettings } from '#lib/stores/settings.ts';

export async function executeCoreChatTurn(
	conversation: Conversation,
	run: ChatRun,
	signal: AbortSignal,
	exhaustive: boolean,
	turnStats: TurnStats
): Promise<void> {
	const s = getSettings();
	const ctxSize = resolveBackendDescriptor().contextSize;
	const unregisterCheckpoint = registerSessionCheckpointHandler(conversation.id, (event) =>
		run.awaitCheckpoint(event, signal)
	);
	let reply: string;
	try {
		reply = await runLiveCoreChatTurn({
			conversationId: conversation.id,
			content: lastUserFullText(conversation),
			images: lastUserImages(conversation),
			workdir: getWorkingDirFor(conversation.id) ?? null,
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
				conversation.searchSteps = applyCoreToolStep(conversation.searchSteps, step);
			},
			onContextNotice: (detail) => (run.contextNotice = detail)
		});
	} finally {
		unregisterCheckpoint();
	}
	if (!reply) return;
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
}
