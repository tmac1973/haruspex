/**
 * The prompts of `prompts.list` that the chat `id` waits for. A run-python or
 * step-limit prompt names it by `chatId`, a server's question by `sessionId`.
 * MCP, skill and repo-trust prompts name neither: while this chat is busy,
 * such a prompt is its turn's.
 */
export function promptsOfChat(prompts, id, busy) {
	return prompts.filter(
		(p) => p.chatId === id || p.sessionId === id || (busy && !p.chatId && !p.sessionId)
	);
}
