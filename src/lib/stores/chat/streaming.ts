import { ApiError } from '#lib/api.ts';
import { logDebug } from '#lib/debugLog.ts';
import { processCitations, renderMarkdown } from '#lib/markdown.ts';
import type { ChatRun } from '#lib/stores/chatRun.svelte.ts';
import { activeRun, getActiveConversation } from '#lib/stores/chat/state.svelte.ts';
import { extractUrlsFromSteps } from '#lib/stores/chat/messages.ts';

export function getSourceUrls(): string[] {
	const conv = getActiveConversation();
	if (!conv) return [];
	const run = activeRun();
	if (run.generating && run.streamingContent) {
		const fetched = extractUrlsFromSteps(conv.searchSteps);
		const { citedUrls } = processCitations(run.streamingContent, fetched);
		return citedUrls;
	}
	return conv.sourceUrls;
}

export function renderStreamingHtml(text: string): string {
	if (!text) return '';
	const conv = getActiveConversation();
	const fetched = extractUrlsFromSteps(conv?.searchSteps ?? []);
	const { content } = processCitations(text, fetched);
	return renderMarkdown(content);
}

export function handleTurnError(run: ChatRun, e: unknown): void {
	const msg =
		e instanceof ApiError
			? e.message
			: e instanceof Error && e.message
				? e.message
				: 'An unexpected error occurred.';
	logDebug('chat', 'turn error', { error: msg });
	run.fail(msg, run.currentTurnId);
}
