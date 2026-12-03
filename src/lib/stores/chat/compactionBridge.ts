import type { ChatMessage } from '#lib/api.ts';
import {
	resolveTurnTools,
	type TurnTools,
	type TurnToolsInput
} from '#lib/agent/loop/turnTools.ts';
import { withInferenceSlot } from '#lib/agent/inferenceQueue.svelte.ts';
import {
	shouldCompact,
	compactConversation,
	remapIndexedRecords,
	chatModelView,
	SUMMARY_PREFIX
} from '#lib/agent/compaction.ts';
import {
	estimateMessagesTokens,
	estimateTokens,
	getTokenCalibration
} from '#lib/agent/contextBudget.ts';
import { logDebug } from '#lib/debugLog.ts';
import { resolveBackendDescriptor } from '#lib/inference/descriptor.ts';
import { getActiveConversationId } from '#lib/stores/session.svelte.ts';
import { errMessage } from '#lib/utils/error.ts';
import { resetContextUsage } from '#lib/stores/context.svelte.ts';
import type { ChatRun } from '#lib/stores/chatRun.svelte.ts';
import { dbReplaceMessages } from '#lib/stores/db.ts';
import type { Conversation } from '#lib/stores/chat/state.svelte.ts';

/** A Chat turn's tools, decided before its prompt. */
export function chatTurnTools(
	conversation: Conversation,
	workingDir: string | null,
	skills: TurnToolsInput['skills'],
	deepResearch: boolean
): TurnTools {
	return resolveTurnTools({
		messages: conversation.messages,
		workingDir,
		deepResearch,
		visionSupported: resolveBackendDescriptor().vision,
		interactive: true,
		conversationId: conversation.id,
		skills
	});
}

function applyCompactionSummary(
	conversation: Conversation,
	view: ChatMessage[],
	summary: string
): ChatMessage[] {
	const remaining = view.filter((m) => m.role === 'user' || m.role === 'assistant');
	const kept = remaining.slice(remaining.length - 8);
	const summaryMsg: ChatMessage = {
		role: 'system',
		content: `${SUMMARY_PREFIX}\n${summary}`
	};
	const cut = conversation.messages.indexOf(kept[0]);
	const newMessages: ChatMessage[] = [
		...conversation.messages.slice(0, cut),
		summaryMsg,
		...conversation.messages.slice(cut)
	];
	conversation.messageSteps = remapIndexedRecords(
		conversation.messages,
		newMessages,
		conversation.messageSteps
	);
	conversation.messageStats = remapIndexedRecords(
		conversation.messages,
		newMessages,
		conversation.messageStats
	);
	conversation.messageStops = remapIndexedRecords(
		conversation.messages,
		newMessages,
		conversation.messageStops
	);
	conversation.messages = newMessages;
	conversation.contextUsage = null;
	conversation.lastTurnTools = undefined;
	if (getActiveConversationId() === conversation.id) resetContextUsage();
	return newMessages;
}

/** `pending`: the message about to be sent, not yet in the conversation. */
export async function compactIfNeeded(
	conversation: Conversation,
	run: ChatRun,
	pending: string
): Promise<void> {
	const view = chatModelView(conversation.messages);
	if (view.length < 10) return;

	const descriptor = resolveBackendDescriptor();
	const calibration = getTokenCalibration(descriptor.calibrationKey);
	const pendingTokens = estimateTokens(pending) * calibration;
	const estimated = estimateMessagesTokens(view) * calibration + pendingTokens;
	const usage = conversation.contextUsage;
	const known = usage ? usage.promptTokens + usage.completionTokens + pendingTokens : 0;
	if (!shouldCompact(Math.max(estimated, known), descriptor.contextSize)) return;

	run.compacting = true;
	try {
		let summary: string;
		let removedCount: number;
		try {
			({ summary, removedCount } = await withInferenceSlot({ consumer: 'chat' }, () =>
				compactConversation(view)
			));
		} catch (e) {
			logDebug('chat', 'compaction failed', { error: errMessage(e) });
			return;
		}
		if (!summary || removedCount === 0) return;

		const newMessages = applyCompactionSummary(conversation, view, summary);
		await dbReplaceMessages(conversation.id, newMessages, conversation.messageSteps);
	} finally {
		run.compacting = false;
	}
}
