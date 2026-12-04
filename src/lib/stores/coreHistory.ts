/**
 * A session's earlier messages as a `haruspex-core` Code or Shell turn is
 * sent them (`history`). Core keeps no thread for those tabs, so each turn
 * carries what the model should remember: every message of the view, with
 * its pictures, its tool calls and their results. Dropping the tool messages
 * left the model with answers and no record of what it had read or run.
 */
import type { ChatMessage } from '#lib/api.ts';
import type { TurnHistoryMessage } from '#lib/ipc/gen/TurnHistoryMessage.ts';
import { serializeMessageContent } from '#lib/stores/db.ts';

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
