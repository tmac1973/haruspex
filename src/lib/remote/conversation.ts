/**
 * Keeping a conversation inside the context window, for a turn the window
 * runs itself (the notebook assistant).
 *
 * Guest chat used to run here too. Its turns are core's now
 * (`src-tauri/src/remote/turns.rs`), which names a guest's thread and keeps
 * its history in bounds.
 */
import type { ChatMessage } from '#lib/api.ts';
import { SUMMARY_PREFIX, compactConversation, shouldCompact } from '#lib/agent/compaction.ts';
import { estimateMessagesTokens, getTokenCalibration } from '#lib/agent/contextBudget.ts';
import { logDebug } from '#lib/debugLog.ts';
import { errMessage } from '#lib/utils/error.ts';

/**
 * Turns kept verbatim when a session is summarised. Matches the local chat
 * path's protected window, so a guest's conversation degrades the same way the
 * host's does.
 */
const PROTECTED_MESSAGES = 8;

export interface PreparedHistory {
	messages: ChatMessage[];
	/** True when the history was rewritten and should be persisted as the new one. */
	rewritten: boolean;
}

/**
 * Fit a session's history into the context window.
 *
 * A guest who chats for an hour runs out of room exactly as a local user does,
 * so this reuses the app's summariser rather than inventing a second policy —
 * the conversation keeps its meaning instead of losing its beginning.
 *
 * The fallback matters more than the summary. Summarising is itself a model
 * call, and if it fails (model stopped, backend unreachable) the alternative to
 * trimming is a turn that dies at the context limit while the guest watches. So
 * a failed summary drops the oldest turns and carries on.
 *
 * Call this while holding the inference slot: the summary is a model call, and
 * running it outside the queue would let a guest collide with the person at the
 * keyboard — the exact thing the queue exists to prevent.
 */
export async function prepareHistory(
	history: ChatMessage[],
	contextSize: number,
	signal?: AbortSignal,
	/** The backend's `calibrationKey`. */
	calibrationKey?: string
): Promise<PreparedHistory> {
	if (history.length < 4) return { messages: history, rewritten: false };

	const estimated = estimateMessagesTokens(history) * getTokenCalibration(calibrationKey);
	if (!shouldCompact(estimated, contextSize)) return { messages: history, rewritten: false };

	try {
		const { summary, removedCount } = await compactConversation(history, signal);
		if (summary && removedCount > 0) {
			return { messages: withSummary(history, summary), rewritten: true };
		}
	} catch (error) {
		logDebug('remote', `could not summarise a guest's history: ${errMessage(error)}`);
	}

	return { messages: trimmed(history), rewritten: true };
}

function conversationTurns(history: ChatMessage[]): ChatMessage[] {
	return history.filter((m) => m.role === 'user' || m.role === 'assistant');
}

function withSummary(history: ChatMessage[], summary: string): ChatMessage[] {
	const turns = conversationTurns(history);
	return [
		{ role: 'system', content: `${SUMMARY_PREFIX}\n${summary}` },
		...turns.slice(-PROTECTED_MESSAGES)
	];
}

function trimmed(history: ChatMessage[]): ChatMessage[] {
	return conversationTurns(history).slice(-PROTECTED_MESSAGES);
}
