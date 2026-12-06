/**
 * The window's part in when memory extraction runs. `haruspex-core` runs the
 * pass itself (`memory_pipeline::MemoryExtractionScheduler`): two minutes
 * after a chat's last turn, one pass at a time. The window adds what only it
 * knows: that the user left a chat, so it can be distilled now, and that
 * memory was switched off, so nothing pending runs afterwards.
 */

import { invoke } from '@tauri-apps/api/core';
import { memoryActive } from '#lib/stores/memory.svelte.ts';
import { logDebug } from '#lib/debugLog.ts';
import { errMessage } from '#lib/utils/error.ts';

/** The user moved to another conversation: distil the one they left. */
export function noteConversationLeft(conversationId: string | null): void {
	if (!conversationId || !memoryActive()) return;
	void invoke('memory_extract_now', { conversationId }).catch((e: unknown) =>
		logDebug('memory', 'asking for an extraction pass failed', { error: errMessage(e) })
	);
}

/**
 * Stop everything pending, and the pass that is running. Called when memory
 * is switched off, so a pass cannot record from a chat afterwards.
 */
export function cancelAllExtraction(): void {
	void invoke('memory_extract_cancel').catch((e: unknown) =>
		logDebug('memory', 'cancelling extraction failed', { error: errMessage(e) })
	);
}
