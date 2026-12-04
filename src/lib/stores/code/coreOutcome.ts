/**
 * What a `haruspex-core` Code turn leaves (`CodeTurnOutcome`), turned into
 * what the session keeps: the turn's messages for the thread, a diff card for
 * each file a tool changed, and why the turn stopped.
 *
 * Core reports every message its loop appended. The thread keeps the same
 * ones a turn run in this window keeps (`collectTurnMessages`): call and
 * result pairs, the user's steering, and the answer. The loop's own prompts
 * to the model are left out.
 */
import { messageText, type ChatMessage } from '#lib/api.ts';
import type { AgentStopReason, SteeringMessage } from '#lib/agent/loop.ts';
import { buildWriteDiff, type FileDiff } from '#lib/code/diff.ts';
import { collectTurnMessages, type CodeTurnResult } from '#lib/code/runCodeTurn.ts';
import type { CodeFileChange } from '#lib/ipc/gen/CodeFileChange.ts';
import type { CodeTurnOutcome } from '#lib/ipc/gen/CodeTurnOutcome.ts';
import { fromTurnHistory } from '#lib/stores/coreHistory.ts';
import { deserializeMessageContent } from '#lib/stores/db.ts';
import { imagesOf } from '#lib/stores/code/types.ts';

/** How the window saw the turn end. */
export type CoreTurnEnding =
	{ how: 'complete' } | { how: 'aborted' } | { how: 'error'; message: string };

/** The outcome's messages, and which of them are the user's own words. */
function messagesOf(outcome: CodeTurnOutcome): { added: ChatMessage[]; steered: Set<ChatMessage> } {
	const added = fromTurnHistory(outcome.added);
	return { added, steered: new Set(outcome.fromUser.map((i) => added[i])) };
}

/** The answer the turn ended on: its last message, when that is plain text from the model. */
function answerOf(added: ChatMessage[]): string | null {
	const last = added.at(-1);
	return last?.role === 'assistant' && !last.tool_calls?.length ? messageText(last.content) : null;
}

/**
 * What the turn would add to the thread if it ended now: whole call/result
 * batches and steering, with no answer. Saved after each step, so an app
 * closed mid-turn keeps what the turn did.
 */
export function checkpointMessages(outcome: CodeTurnOutcome): ChatMessage[] {
	const { added, steered } = messagesOf(outcome);
	return collectTurnMessages(added, steered, null);
}

/** Core's reason for stopping, as the session names it. */
export function stopReasonOf(outcome: CodeTurnOutcome | null): AgentStopReason {
	const reason = outcome?.stopReason;
	if (!reason) return 'complete';
	return reason === 'max_iterations' ? 'max_iterations' : 'forced_stop';
}

/** Steering core never gave the model, for the composer. */
function undelivered(outcome: CodeTurnOutcome | null): SteeringMessage[] {
	return (outcome?.undeliveredSteering ?? []).map((stored) => {
		const content = deserializeMessageContent(stored);
		const images = imagesOf({ role: 'user', content });
		return { text: messageText(content), ...(images.length > 0 ? { images } : {}) };
	});
}

/**
 * The finished turn, as the session commits it.
 *
 * `streamed` is the answer text the window received. A complete turn's
 * answer is the one in core's record when it has one. A stopped turn keeps a
 * part-written answer only when it made no calls, since the stream of a turn
 * that did also holds what it wrote before them.
 */
export function turnResultFromOutcome(
	outcome: CodeTurnOutcome | null,
	streamed: string,
	ending: CoreTurnEnding
): CodeTurnResult {
	const { added, steered } = outcome
		? messagesOf(outcome)
		: { added: [], steered: new Set<ChatMessage>() };
	const stopped = ending.how === 'aborted';
	let final: string | null = null;
	if (ending.how === 'complete') final = answerOf(added) ?? streamed;
	else if (stopped && added.length === 0 && streamed.trim()) final = streamed;
	return {
		outcome: ending.how,
		...(ending.how === 'error' ? { error: ending.message } : {}),
		added: collectTurnMessages(added, steered, final, stopped),
		stopReason: stopReasonOf(outcome),
		undeliveredSteering: undelivered(outcome)
	};
}

/**
 * The diff card for a file one of core's tools changed. None for a file that
 * is gone, or one too large for core to send the text of.
 */
export function fileDiffOf(change: CodeFileChange, toolName: string): FileDiff | null {
	if (change.after === null || change.after === undefined) return null;
	const diff = buildWriteDiff(change.path, change.before ?? null, change.after);
	return toolName === 'fs_edit_text' && diff.mode === 'write' ? { ...diff, mode: 'edit' } : diff;
}

/** The arguments of the call `id`, as the model wrote them. */
export function callArguments(
	outcome: CodeTurnOutcome,
	id: string
): Record<string, unknown> | null {
	for (const message of outcome.added) {
		const call = message.toolCalls?.find((c) => c.id === id);
		if (!call) continue;
		try {
			const parsed: unknown = JSON.parse(call.function.arguments || '{}');
			return parsed && typeof parsed === 'object' && !Array.isArray(parsed)
				? (parsed as Record<string, unknown>)
				: null;
		} catch {
			return null;
		}
	}
	return null;
}
