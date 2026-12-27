/** What a Code session keeps of a turn that has ended. */
import type { SteeringMessage } from '#lib/agent/turnTypes.ts';
import { logDebug } from '#lib/debugLog.ts';
import { computeMessageStats } from '#lib/stores/chat.svelte.ts';
import { stepsToKeep, type CodeTurnResult } from '#lib/stores/code/coreOutcome.ts';
import { leaveSteering } from '#lib/stores/code/steering.ts';
import type { CodeSessionHost } from '#lib/stores/code/types.ts';

/** What the thread says of a turn that ended because another page started one. */
const REPLACED_NOTE = 'Stopped: another window or browser started a turn in this session.';

function keepSteps(host: CodeSessionHost, result: CodeTurnResult, answerIndex: number): void {
	const kept = stepsToKeep(result, host.searchSteps, answerIndex, host.messages.length - 1);
	if (kept) host.messageSteps = { ...host.messageSteps, [kept.at]: kept.steps };
}

/** Say how the turn ended, when the model didn't finish on its own. */
function noteEnding(host: CodeSessionHost, result: CodeTurnResult): void {
	if (result.replaced) {
		host.fileNotes = [...host.fileNotes, { text: REPLACED_NOTE, at: host.messages.length }];
		return;
	}
	if (result.outcome === 'error') {
		host.lastError = result.error ?? 'The turn failed.';
		logDebug('code', 'turn failed', { id: host.id, error: host.lastError });
		return;
	}
	if (result.outcome === 'aborted') host.lastError = 'Stopped.';
	else if (result.stopReason === 'complete') return;
	host.noticesHeld = true;
}

/** What this page sent that core never took: core tells every page of all of it. */
function untaken(host: CodeSessionHost, result: CodeTurnResult): SteeringMessage[] {
	const sent = [...host.steeringSent];
	return result.undeliveredSteering.flatMap((m): SteeringMessage[] => {
		const at = sent.findIndex((s) => s.text === m.text);
		if (at < 0) return [];
		const [mine] = sent.splice(at, 1);
		return [mine.spoken ? { ...m, spoken: true } : m];
	});
}

/** Put a turn that has ended in the thread, with its steps and how it ended. */
export function commitTurnResult(
	host: CodeSessionHost,
	result: CodeTurnResult,
	lastCallStats: { durationMs: number; completionTokens: number } | null,
	startedAt: number
): void {
	const start = host.messages.length;
	host.messages = [...host.messages, ...result.added];
	const last = result.added[result.added.length - 1];
	const answerIndex =
		last && last.role === 'assistant' && !last.tool_calls ? start + result.added.length - 1 : -1;
	keepSteps(host, result, answerIndex);
	if (answerIndex >= 0) {
		const stats =
			result.outcome === 'complete'
				? computeMessageStats(lastCallStats, Date.now() - startedAt)
				: null;
		if (stats) host.messageStats = { ...host.messageStats, [answerIndex]: stats };
		if (result.outcome === 'complete' && result.stopReason !== 'complete') {
			host.messageStops = { ...host.messageStops, [answerIndex]: result.stopReason };
		}
	}
	noteEnding(host, result);
	leaveSteering(host, [...untaken(host, result), ...host.steering], result.outcome === 'aborted');
	host.steering = [];
	host.steeringSent = [];
}
