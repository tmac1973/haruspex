/**
 * Summarising a Code session's older turns before a turn `haruspex-core`
 * runs, when the thread has grown to where a turn run in this window would
 * summarise it (`compactionDue`).
 *
 * Core fits every prompt into the model's window by dropping the oldest
 * turns, which keeps a turn running and loses what those turns did. The
 * session's summary is what keeps it. The session owns its thread and its
 * summary, so the summarising stays here, with the summariser the window's
 * turns and `/compact` use.
 */
import { withInferenceSlot } from '#lib/agent/inferenceQueue.svelte.ts';
import type { BackendOverride, ChatMessage } from '#lib/api.ts';
import { compactCodeThread, compactionDue, modelThread } from '#lib/code/compaction.ts';
import { logDebug } from '#lib/debugLog.ts';
import type { CodeSessionHost } from '#lib/stores/code/types.ts';
import { errMessage } from '#lib/utils/error.ts';

type Compaction = CodeSessionHost['compaction'];

export interface CompactionHooks {
	onCompacting: (active: boolean) => void;
	onCompacted: (compaction: Compaction) => void;
}

/**
 * The summary to send this turn with: the session's own, or a new one when
 * one was due and could be made. A failure is logged and the turn goes on
 * with the old one, since core's fit still keeps the prompt inside the
 * window. Rejects only when the turn was stopped.
 */
export async function compactBeforeCoreTurn(
	host: CodeSessionHost,
	thread: ChatMessage[],
	backend: BackendOverride | null,
	model: { contextSize: number; calibrationKey?: string },
	signal: AbortSignal,
	hooks: CompactionHooks
): Promise<Compaction> {
	// Core adds the system prompt and the tool schemas. The size the server
	// counted for the session's last call covers both; the thread alone is the
	// estimate until there is one.
	const lastPromptTokens =
		host.usage?.contextSize === model.contextSize ? host.usage.promptTokens : 0;
	const view = modelThread({ messages: thread, compaction: host.compaction });
	if (!compactionDue(view, model.contextSize, lastPromptTokens, model.calibrationKey)) {
		return host.compaction;
	}
	hooks.onCompacting(true);
	try {
		const next = await withInferenceSlot(
			{ consumer: 'code', backend: backend ?? undefined, signal },
			() =>
				compactCodeThread({
					messages: thread,
					compaction: host.compaction,
					backend,
					contextSize: model.contextSize,
					signal
				})
		);
		if (!next) return host.compaction;
		hooks.onCompacted(next);
		return next;
	} catch (e) {
		if (signal.aborted) throw e;
		logDebug('code', 'compaction failed', { id: host.id, error: errMessage(e) });
		return host.compaction;
	} finally {
		hooks.onCompacting(false);
	}
}
