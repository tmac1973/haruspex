/**
 * What a Code session shows while its turn streams: the answer (or the round
 * in flight) as `coreRounds.ts` places it. Display only: the thread is what
 * the turn's outcome holds.
 *
 * `roundText` and `pendingToolCalls` are part of what a session view shows
 * (and what the engine sends a remote client); a core turn puts its round
 * text in `streamingContent`, so they stay empty.
 */

import type { PendingToolCall } from '#lib/code/pendingCall.ts';

export class LiveTurn {
	/** The answer, or the round in flight, so far. */
	streamingContent = $state('');
	/** A tool round's own text, apart from the answer. */
	roundText = $state('');
	/** Tool calls the round is writing, until each starts running. */
	pendingToolCalls = $state<PendingToolCall[]>([]);

	/** Forget everything. */
	clear(): void {
		this.streamingContent = '';
		this.roundText = '';
		this.pendingToolCalls = [];
	}
}
