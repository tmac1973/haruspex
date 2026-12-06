import type { ChatMessage, Usage } from '#lib/api.ts';
import type { CodeSessionHost } from '#lib/stores/code/types.ts';
import { checkpointSession } from '#lib/stores/code/checkpoints.ts';
import type { CoreCodeTurnHooks } from '#lib/stores/code/coreDriver.ts';

export interface TurnTracking {
	admitted: boolean;
	pushed: boolean;
	lastCallStats: { durationMs: number; completionTokens: number } | null;
}

/** What the session does as a core turn runs (`runLiveCoreCodeTurn`'s hooks). */
export function buildTurnCallbacks(
	host: CodeSessionHost,
	tracking: TurnTracking
): CoreCodeTurnHooks {
	return {
		onCompacting: (active: boolean) => (host.compacting = active),
		onCompacted: (c: CodeSessionHost['compaction']) => {
			host.compaction = c;
			host.usage = null;
			host.contextNotice = null;
		},
		onAdmitted: () => {
			tracking.admitted = true;
			host.ticket = null;
			host.status = 'running';
			checkpointSession(host, []);
		},
		onCheckpoint: (added: ChatMessage[]) => checkpointSession(host, added),
		onCallStats: (stats) => (tracking.lastCallStats = stats),
		onUsage: (usage: Usage, contextSize: number) => {
			host.usage = {
				promptTokens: usage.prompt_tokens,
				completionTokens: usage.completion_tokens,
				contextSize
			};
			host.countCall(usage);
		}
	};
}
