/**
 * What a Shell turn read and ran, kept in the tab's thread. The window writes
 * the visible thread itself as a turn runs; core has the calls and their
 * results. They go in after the message they followed, where the log leaves
 * them out (it draws the turn's steps) and later turns are sent them.
 */

import type { ChatMessage } from '#lib/api.ts';
import { logDebug } from '#lib/debugLog.ts';
import type { ShellTurnOutcome } from '#lib/ipc/gen/ShellTurnOutcome.ts';
import { rpc } from '#lib/ipc/rpc.ts';
import { collectTurnMessages, messagesOf } from '#lib/stores/code/coreOutcome.ts';
import { finishedOutcome } from '#lib/stores/coreHistory.ts';
import { errMessage } from '#lib/utils/error.ts';

/** A turn as core named it. */
export interface ShellCoreTurn {
	sessionId: string;
	turnId: string;
}

/** What `turn` has left, once core has marked it over. Null when core can't say. */
export function shellTurnOutcome(turn: ShellCoreTurn | null): Promise<ShellTurnOutcome | null> {
	if (!turn) return Promise.resolve(null);
	const { sessionId, turnId } = turn;
	return finishedOutcome(turnId, () =>
		rpc.shell_turn_outcome({ sessionId }).catch((e: unknown) => {
			logDebug('shell', 'reading the turn from core failed', { sessionId, error: errMessage(e) });
			return null;
		})
	);
}

/**
 * `messages` with the calls and results of the turn that `messages[opening]`
 * opened. The user's words during the turn split it: the calls before them go
 * ahead of them. A `stopped` turn's unfinished calls are answered as stopped,
 * a failed one's are left out, so none goes unanswered.
 */
export function withToolCalls(
	messages: ChatMessage[],
	opening: number,
	outcome: ShellTurnOutcome,
	stopped: boolean
): ChatMessage[] {
	const { added, steered } = messagesOf(outcome);
	const batches: ChatMessage[][] = [[]];
	for (const m of collectTurnMessages(added, steered, null, stopped)) {
		if (steered.has(m)) batches.push([]);
		else if (m.role === 'tool' || m.tool_calls?.length) batches[batches.length - 1].push(m);
	}
	return messages.flatMap((m, i) =>
		i >= opening && m.role === 'user' ? [m, ...(batches.shift() ?? [])] : [m]
	);
}
