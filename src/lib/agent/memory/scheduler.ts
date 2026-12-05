/**
 * When the window's extraction runs: on a chat switch, leaving a conversation
 * with unextracted turns. The user has moved on, so the transcript is
 * finished in every sense that matters. (After each turn, `haruspex-core`
 * runs its own extraction: `memory_pipeline::MemoryExtractionScheduler`.)
 *
 * Single-flight: one pass at a time, with the rest queued. Extraction holds an
 * inference slot, and several at once on a one-slot local server would be felt
 * as the app going quiet.
 *
 * Nothing here is urgent. Every failure mode resolves to "the turns stay
 * unextracted and the next trigger picks them up", which the watermark makes
 * safe.
 */

import { extractMemories } from '#lib/agent/memory/extraction.ts';
import { memoryActive } from '#lib/stores/memory.svelte.ts';
import { logDebug } from '#lib/debugLog.ts';
import { errMessage } from '#lib/utils/error.ts';

// A plain Set, and a plain module (not `.svelte.ts`): nothing here is
// rendered, so a reactive collection would buy nothing and cost the proxy.
const queued = new Set<string>();
let running = false;

/** The user moved to another conversation: distil the one they left. */
export function noteConversationLeft(conversationId: string | null): void {
	if (!conversationId || !memoryActive()) return;
	enqueue(conversationId);
}

/**
 * Stop everything pending. Called when memory is switched off, so a queued
 * pass cannot run afterwards and record from a chat the user has since
 * decided should not be remembered.
 */
export function cancelAllExtraction(): void {
	queued.clear();
}

/**
 * Queue a conversation, then drain. A conversation already queued is not
 * added twice: the pass reads whatever is unextracted when it runs, so two
 * entries would be one real pass and one no-op.
 */
function enqueue(conversationId: string): void {
	queued.add(conversationId);
	void drain();
}

async function drain(): Promise<void> {
	if (running) return;
	running = true;
	try {
		while (queued.size > 0) {
			// Re-checked every iteration: memory can be switched off midway
			// through a backlog, and the rest of it must not run.
			if (!memoryActive()) {
				queued.clear();
				break;
			}
			const next = queued.values().next().value as string;
			queued.delete(next);
			try {
				await extractMemories(next);
			} catch (e) {
				// Already handled inside extractMemories; this catches the
				// unexpected so one bad conversation cannot stall the queue.
				logDebug('memory', 'extraction threw out of the pipeline', {
					conversationId: next,
					error: errMessage(e)
				});
			}
		}
	} finally {
		running = false;
	}
}

/** Test seam — clears the queue between cases. */
export function __resetSchedulerForTests(): void {
	cancelAllExtraction();
	running = false;
}
