/**
 * A session's earlier messages as a `haruspex-core` Code or Shell turn is
 * sent them (`history`). Core keeps no thread for those tabs, so each turn
 * carries what the model should remember: every message of the view, with
 * its pictures, its tool calls and their results. Dropping the tool messages
 * left the model with answers and no record of what it had read or run.
 */
import type { ChatMessage } from '#lib/api.ts';
import type { TurnHistoryMessage } from '#lib/ipc/gen/TurnHistoryMessage.ts';
import { deserializeMessageContent, serializeMessageContent } from '#lib/stores/db.ts';
import { sleep } from '#lib/utils/async.ts';

export function toTurnHistory(messages: readonly ChatMessage[]): TurnHistoryMessage[] {
	return messages.map((m) => ({
		role: m.role,
		content: serializeMessageContent(m.content),
		...(m.tool_calls?.length
			? {
					toolCalls: m.tool_calls.map((call) => ({
						id: call.id,
						type: call.type,
						function: { name: call.function.name, arguments: call.function.arguments }
					}))
				}
			: {}),
		...(m.tool_call_id ? { toolCallId: m.tool_call_id } : {})
	}));
}

/** How long to wait for core to mark a turn finished after its last event. */
const OUTCOME_WAIT_MS = 2000;

/** The turn's outcome once core has marked it finished, or the last one `read`. */
export async function finishedOutcome<T extends { turnId: string; finished: boolean }>(
	turnId: string,
	read: () => Promise<T | null>
): Promise<T | null> {
	const deadline = Date.now() + OUTCOME_WAIT_MS;
	for (;;) {
		const outcome = await read();
		// Another turn's record is not this turn's.
		if (outcome && outcome.turnId !== turnId) return null;
		if (!outcome || outcome.finished || Date.now() >= deadline) return outcome;
		await sleep(25);
	}
}

/** Messages a core turn reports (its outcome's `added`), as a thread holds them. */
export function fromTurnHistory(messages: readonly TurnHistoryMessage[]): ChatMessage[] {
	return messages.map((m) => ({
		role: m.role as ChatMessage['role'],
		content: deserializeMessageContent(m.content),
		...(m.toolCalls?.length
			? {
					tool_calls: m.toolCalls.map((call) => ({
						id: call.id,
						type: 'function' as const,
						function: { name: call.function.name, arguments: call.function.arguments }
					}))
				}
			: {}),
		...(m.toolCallId ? { tool_call_id: m.toolCallId } : {})
	}));
}
