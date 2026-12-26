/** The `max_tokens` of a short reply asked for with thinking off. */

import type { ChatMessage } from '#lib/api.ts';
import { estimateMessagesTokens } from '#lib/agent/tokenEstimate.ts';
import type { BackendDescriptor } from '#lib/inference/descriptor.ts';

/** Room for a model to think first; core's naming of a Code session gives as much. */
const THINKING_ROOM = 4096;
/** Kept clear between the prompt and the reply, for estimate error. */
const MARGIN = 256;

/** Whether the model has a way to be told not to think, and it takes it. */
function stopsThinking(d: BackendDescriptor): boolean {
	if (d.reasoningMode.kind === 'template-kwarg') return true;
	return d.reasoningSupported && (d.reasoningEffort?.levels.includes('none') ?? false);
}

/**
 * `tokens` for a model that stops thinking when told. Any other may spend the
 * whole limit on thinking and say nothing, so it gets room for that too, as
 * far as `messages` leave it in the context window.
 */
export function replyRoom(d: BackendDescriptor, tokens: number, messages: ChatMessage[]): number {
	if (stopsThinking(d)) return tokens;
	const left = d.contextSize - estimateMessagesTokens(messages) - MARGIN;
	return Math.max(tokens, Math.min(tokens + THINKING_ROOM, left));
}
