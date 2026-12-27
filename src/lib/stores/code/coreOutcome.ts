/**
 * What a `haruspex-core` Code turn leaves (`CodeTurnOutcome`), turned into
 * what the session keeps: the turn's messages for the thread, a diff card for
 * each file a tool changed, and why the turn stopped.
 *
 * Core reports every message its loop appended. The thread keeps call and
 * result pairs, the user's steering, and the answer (`collectTurnMessages`).
 * The loop's own prompts to the model are left out.
 */
import { messageText, type ChatMessage } from '#lib/api.ts';
import type { AgentStopReason, SearchStep, SteeringMessage } from '#lib/agent/turnTypes.ts';
import { markStepsStopped } from '#lib/agent/steps.ts';
import { FAILED_STEP_RESULT, STOPPED_STEP_RESULT } from '#lib/code/commandResult.ts';
import { buildWriteDiff, type FileDiff } from '#lib/code/diff.ts';
import type { CodeFileChange } from '#lib/ipc/gen/CodeFileChange.ts';
import type { CodeTurnOutcome } from '#lib/ipc/gen/CodeTurnOutcome.ts';
import { fromTurnHistory } from '#lib/stores/coreHistory.ts';
import { deserializeMessageContent } from '#lib/stores/db.ts';
import { imagesOf } from '#lib/stores/code/types.ts';

export interface CodeTurnResult {
	outcome: 'complete' | 'aborted' | 'error';
	/** Set when `outcome` is 'error'. */
	error?: string;
	/**
	 * What the turn adds after its opening message: tool call/result pairs,
	 * steering the model was given (with the answer it was interrupting), and
	 * last the assistant's answer. A stopped turn keeps the calls it stopped,
	 * answered as stopped, and its answer only when some text had arrived; a
	 * failed one keeps only complete pairs.
	 */
	added: ChatMessage[];
	stopReason: AgentStopReason;
	/** Steering the model never saw, for the caller to hand back to the user. */
	undeliveredSteering: SteeringMessage[];
	/** It was stopped by a turn that another page started. */
	replaced?: boolean;
}

/** What a stopped turn records for a call that had not returned. */
export const STOPPED_CALL_RESULT =
	'Stopped by the user before it finished. Do not run it again unless asked.';

/**
 * The messages a turn appended that belong in the saved thread.
 *
 * Kept: tool call/result pairs (so "continue" replays what the turn did),
 * steering messages, and an assistant answer that steering interrupted. A
 * call whose results are not all in is, when the user `stopped` the turn,
 * kept with `STOPPED_CALL_RESULT` for each missing one, so the model knows
 * not to run it again; otherwise (a failure mid-batch) dropped with its
 * partial results. Either way no call goes unanswered, which strict chat
 * templates reject. Dropped: the loop's own recovery nudges, which the answer
 * supersedes. `final`, when given, is appended as the answer.
 */
export function collectTurnMessages(
	appended: ChatMessage[],
	steered: Set<ChatMessage>,
	final: string | null,
	stopped = false
): ChatMessage[] {
	const answered = new Set(
		appended.filter((m) => m.role === 'tool' && m.tool_call_id).map((m) => m.tool_call_id)
	);
	const keptCalls = new Set<string>();
	const out: ChatMessage[] = [];
	// Stopped calls still owed a result, given after their batch's own results.
	let owed: string[] = [];
	const payOwed = () => {
		for (const id of owed)
			out.push({ role: 'tool', tool_call_id: id, content: STOPPED_CALL_RESULT });
		owed = [];
	};
	appended.forEach((m, i) => {
		if (m.role !== 'tool') payOwed();
		if (m.role === 'tool') {
			if (m.tool_call_id && keptCalls.has(m.tool_call_id)) out.push(m);
		} else if (m.role === 'assistant' && m.tool_calls?.length) {
			const missing = m.tool_calls.filter((c) => !answered.has(c.id)).map((c) => c.id);
			if (missing.length === 0 || stopped) {
				for (const c of m.tool_calls) keptCalls.add(c.id);
				owed = missing;
				out.push(m);
			}
		} else if (steered.has(m)) {
			out.push(m);
		} else if (m.role === 'assistant' && steered.has(appended[i + 1])) {
			out.push(m);
		}
	});
	payOwed();
	if (final !== null) out.push({ role: 'assistant', content: final });
	return out;
}

/** How the window saw the turn end. */
export type CoreTurnEnding =
	{ how: 'complete' } | { how: 'aborted' } | { how: 'error'; message: string };

/** How a finished turn ended, for a page that missed its last event. */
export function endingOf(outcome: Pick<CodeTurnOutcome, 'error'>): CoreTurnEnding {
	if (!outcome.error) return { how: 'complete' };
	return /cancel/i.test(outcome.error)
		? { how: 'aborted' }
		: { how: 'error', message: outcome.error };
}

/** The outcome's messages, and which of them are the user's own words. */
export function messagesOf(outcome: Pick<CodeTurnOutcome, 'added' | 'fromUser'>): {
	added: ChatMessage[];
	steered: Set<ChatMessage>;
} {
	const added = fromTurnHistory(outcome.added);
	return { added, steered: new Set(outcome.fromUser.map((i) => added[i])) };
}

/** The answer the turn ended on: its last message, when that is plain text from the model. */
function answerOf(added: ChatMessage[]): string | null {
	const last = added.at(-1);
	return last?.role === 'assistant' && !last.tool_calls?.length ? messageText(last.content) : null;
}

/**
 * What the turn would add to the thread if it ended now: whole call/result
 * batches and steering, with no answer. Saved after each step, so an app
 * closed mid-turn keeps what the turn did.
 */
export function checkpointMessages(outcome: CodeTurnOutcome): ChatMessage[] {
	const { added, steered } = messagesOf(outcome);
	return collectTurnMessages(added, steered, null);
}

/** Core's reason for stopping, as the session names it. */
export function stopReasonOf(outcome: CodeTurnOutcome | null): AgentStopReason {
	const reason = outcome?.stopReason;
	if (!reason) return 'complete';
	return reason === 'max_iterations' || reason === 'length' ? reason : 'forced_stop';
}

/** A steering message core holds as stored content. */
export function steeringFrom(stored: string): SteeringMessage {
	const content = deserializeMessageContent(stored);
	const images = imagesOf({ role: 'user', content });
	return { text: messageText(content), ...(images.length > 0 ? { images } : {}) };
}

/**
 * The finished turn, as the session commits it.
 *
 * `streamed` is the answer text the window received. A complete turn's
 * answer is the one in core's record when it has one. A stopped turn keeps a
 * part-written answer only when it made no calls, since the stream of a turn
 * that did also holds what it wrote before them.
 */
export function turnResultFromOutcome(
	outcome: CodeTurnOutcome | null,
	streamed: string,
	ending: CoreTurnEnding
): CodeTurnResult {
	const { added, steered } = outcome
		? messagesOf(outcome)
		: { added: [], steered: new Set<ChatMessage>() };
	const stopped = ending.how === 'aborted';
	let final: string | null = null;
	if (ending.how === 'complete') final = answerOf(added) ?? streamed;
	else if (stopped && added.length === 0 && streamed.trim()) final = streamed;
	return {
		outcome: ending.how,
		...(ending.how === 'error' ? { error: ending.message } : {}),
		added: collectTurnMessages(added, steered, final, stopped),
		stopReason: stopReasonOf(outcome),
		undeliveredSteering: (outcome?.undeliveredSteering ?? []).map(steeringFrom),
		...(stopped && outcome?.replaced ? { replaced: true } : {})
	};
}

/**
 * Where a turn's steps stay once it ends, and as what: on its answer, or,
 * for a turn stopped or failed before it answered, on its last call
 * (`lastAt`), with any step still running marked as ended. A failed turn
 * kept nothing before, so the view lost every step since its opening
 * message (#2007).
 */
export function stepsToKeep(
	result: Pick<CodeTurnResult, 'outcome' | 'added'>,
	steps: SearchStep[],
	answerAt: number,
	lastAt: number
): { at: number; steps: SearchStep[] } | null {
	const ended =
		result.outcome === 'aborted'
			? STOPPED_STEP_RESULT
			: result.outcome === 'error'
				? FAILED_STEP_RESULT
				: null;
	const at = answerAt >= 0 ? answerAt : ended ? lastAt : -1;
	if (at < 0 || result.added.length === 0 || steps.length === 0) return null;
	return { at, steps: ended ? markStepsStopped(steps, ended) : steps };
}

/**
 * The diff card for a file one of core's tools changed. None for a file that
 * is gone, or one too large for core to send the text of.
 */
export function fileDiffOf(change: CodeFileChange, toolName: string): FileDiff | null {
	if (change.after === null || change.after === undefined) return null;
	const diff = buildWriteDiff(change.path, change.before ?? null, change.after);
	return toolName === 'fs_edit_text' && diff.mode === 'write' ? { ...diff, mode: 'edit' } : diff;
}

/** The arguments of the call `id`, as the model wrote them. */
export function callArguments(
	outcome: CodeTurnOutcome,
	id: string
): Record<string, unknown> | null {
	for (const message of outcome.added) {
		const call = message.toolCalls?.find((c) => c.id === id);
		if (!call) continue;
		try {
			const parsed: unknown = JSON.parse(call.function.arguments || '{}');
			return parsed && typeof parsed === 'object' && !Array.isArray(parsed)
				? (parsed as Record<string, unknown>)
				: null;
		} catch {
			return null;
		}
	}
	return null;
}
