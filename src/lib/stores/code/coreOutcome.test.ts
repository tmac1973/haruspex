import { describe, expect, it } from 'vitest';
import type { ChatMessage } from '#lib/api.ts';
import type { SearchStep } from '#lib/agent/turnTypes.ts';
import { FAILED_STEP_RESULT, STOPPED_STEP_RESULT } from '#lib/code/commandResult.ts';
import type { CodeTurnOutcome } from '#lib/ipc/gen/CodeTurnOutcome.ts';
import type { TurnHistoryMessage } from '#lib/ipc/gen/TurnHistoryMessage.ts';
import {
	callArguments,
	checkpointMessages,
	collectTurnMessages,
	fileDiffOf,
	STOPPED_CALL_RESULT,
	stepsToKeep,
	stopReasonOf,
	turnResultFromOutcome
} from '#lib/stores/code/coreOutcome.ts';

const call = (id: string, name: string, args: unknown): TurnHistoryMessage => ({
	role: 'assistant',
	content: '',
	toolCalls: [{ id, type: 'function', function: { name, arguments: JSON.stringify(args) } }]
});
const result = (id: string, content: string): TurnHistoryMessage => ({
	role: 'tool',
	content,
	toolCallId: id
});
const said = (role: string, content: string): TurnHistoryMessage => ({ role, content });

function outcome(
	added: TurnHistoryMessage[],
	more: Partial<CodeTurnOutcome> = {}
): CodeTurnOutcome {
	return {
		turnId: 't1',
		added,
		fromUser: [],
		fileChanges: [],
		finished: true,
		undeliveredSteering: [],
		...more
	};
}

describe('turnResultFromOutcome', () => {
	it('keeps each call with the arguments the model wrote, its result, and the answer', () => {
		const turn = turnResultFromOutcome(
			outcome([
				call('c1', 'fs_write_text', { path: 'a.txt', content: 'x' }),
				result('c1', 'Wrote 1 bytes'),
				said('assistant', 'Done.')
			]),
			'Done.',
			{ how: 'complete' }
		);
		expect(turn.outcome).toBe('complete');
		expect(turn.stopReason).toBe('complete');
		expect(turn.added).toEqual([
			{
				role: 'assistant',
				content: '',
				tool_calls: [
					{
						id: 'c1',
						type: 'function',
						function: { name: 'fs_write_text', arguments: '{"path":"a.txt","content":"x"}' }
					}
				]
			},
			{ role: 'tool', content: 'Wrote 1 bytes', tool_call_id: 'c1' },
			{ role: 'assistant', content: 'Done.' }
		]);
	});

	it("keeps the user's steering and leaves out the loop's own prompts", () => {
		const turn = turnResultFromOutcome(
			outcome(
				[
					said('assistant', 'Starting.'),
					said('user', 'use tabs'),
					said('user', 'You stopped early. Carry on.'),
					said('assistant', 'Done, with tabs.')
				],
				{ fromUser: [1] }
			),
			'',
			{ how: 'complete' }
		);
		expect(turn.added.map((m) => m.content)).toEqual(['Starting.', 'use tabs', 'Done, with tabs.']);
	});

	it('answers a call a stopped turn left open, so the model does not run it again', () => {
		const turn = turnResultFromOutcome(
			outcome([call('c1', 'run_command', { command: 'npm test' })]),
			'half an ans',
			{ how: 'aborted' }
		);
		expect(turn.outcome).toBe('aborted');
		expect(turn.added.at(-1)).toEqual({
			role: 'tool',
			tool_call_id: 'c1',
			content: STOPPED_CALL_RESULT
		});
		// The stream of a turn that made calls also holds what came before them.
		expect(turn.added.some((m) => m.content === 'half an ans')).toBe(false);
	});

	it('keeps a part-written answer when a stopped turn had made no calls', () => {
		const turn = turnResultFromOutcome(outcome([]), 'half an ans', { how: 'aborted' });
		expect(turn.added).toEqual([{ role: 'assistant', content: 'half an ans' }]);
	});

	it("drops a failed turn's unanswered call and says why it failed", () => {
		const turn = turnResultFromOutcome(
			outcome([
				call('c1', 'fs_read_text', { path: 'a' }),
				result('c1', 'text'),
				call('c2', 'fs_read_text', { path: 'b' })
			]),
			'',
			{ how: 'error', message: 'The model server stopped answering.' }
		);
		expect(turn.error).toBe('The model server stopped answering.');
		expect(turn.added.map((m) => m.role)).toEqual(['assistant', 'tool']);
	});

	it('hands back steering the model never saw, pictures and all', () => {
		const picture = 'data:image/png;base64,AAAA';
		const stored =
			'\x00MM\x00' +
			JSON.stringify([
				{ type: 'text', text: 'like this' },
				{ type: 'image_url', image_url: { url: picture } }
			]);
		const turn = turnResultFromOutcome(
			outcome([said('assistant', 'Done.')], { undeliveredSteering: ['wait', stored] }),
			'',
			{ how: 'complete' }
		);
		expect(turn.undeliveredSteering).toEqual([
			{ text: 'wait' },
			{ text: 'like this', images: [picture] }
		]);
	});

	it('is an empty turn when core has nothing for it', () => {
		const turn = turnResultFromOutcome(null, '', { how: 'error', message: 'no such session' });
		expect(turn.added).toEqual([]);
		expect(turn.undeliveredSteering).toEqual([]);
	});
});

describe('stepsToKeep', () => {
	const added: ChatMessage[] = [
		{ role: 'assistant', content: '', tool_calls: [] },
		{ role: 'tool', content: 'text', tool_call_id: 'c1' }
	];
	const steps: SearchStep[] = [
		{ id: 'c1', toolName: 'fs_read_text', query: 'a', status: 'done', result: 'text' },
		{ id: 'c2', toolName: 'run_command', query: 'git status', status: 'running' }
	];

	it("keeps a failed turn's steps on its last call, the running one ended", () => {
		const kept = stepsToKeep({ outcome: 'error', added }, steps, -1, 4);
		expect(kept?.at).toBe(4);
		expect(kept?.steps[0]).toEqual(steps[0]);
		expect(kept?.steps[1]).toMatchObject({ status: 'done', result: FAILED_STEP_RESULT });
	});

	it("keeps a stopped turn's steps on its last call, as stopped by the user", () => {
		const kept = stepsToKeep({ outcome: 'aborted', added }, steps, -1, 4);
		expect(kept?.at).toBe(4);
		expect(kept?.steps[1]).toMatchObject({ status: 'done', result: STOPPED_STEP_RESULT });
	});

	it("keeps a finished turn's steps on its answer as they are", () => {
		expect(stepsToKeep({ outcome: 'complete', added }, steps, 5, 5)).toEqual({ at: 5, steps });
	});

	it('keeps nothing when the turn added nothing or made no calls', () => {
		expect(stepsToKeep({ outcome: 'error', added: [] }, steps, -1, 4)).toBeNull();
		expect(stepsToKeep({ outcome: 'error', added }, [], -1, 4)).toBeNull();
	});
});

describe('checkpointMessages', () => {
	it('is the whole batches so far, with no answer', () => {
		const sofar = checkpointMessages(
			outcome(
				[
					call('c1', 'fs_read_text', { path: 'a' }),
					result('c1', 'text'),
					call('c2', 'fs_read_text', { path: 'b' })
				],
				{ finished: false }
			)
		);
		expect(sofar.map((m) => m.role)).toEqual(['assistant', 'tool']);
	});
});

describe('stopReasonOf', () => {
	it("names core's reasons as the session does", () => {
		expect(stopReasonOf(outcome([]))).toBe('complete');
		expect(stopReasonOf(outcome([], { stopReason: 'max_iterations' }))).toBe('max_iterations');
		expect(stopReasonOf(outcome([], { stopReason: 'length' }))).toBe('length');
		expect(stopReasonOf(outcome([], { stopReason: 'stuck: the same call five times' }))).toBe(
			'forced_stop'
		);
		expect(stopReasonOf(null)).toBe('complete');
	});
});

describe('fileDiffOf', () => {
	it('is a new file, a rewrite, or an edit', () => {
		expect(fileDiffOf({ path: 'a.txt', before: null, after: 'one\n' }, 'fs_write_text')?.mode).toBe(
			'new'
		);
		const rewrite = fileDiffOf({ path: 'a.txt', before: 'one\n', after: 'two\n' }, 'fs_write_text');
		expect(rewrite).toMatchObject({ path: 'a.txt', mode: 'write', added: 1, removed: 1 });
		expect(
			fileDiffOf({ path: 'a.txt', before: 'one\n', after: 'two\n' }, 'fs_edit_text')?.mode
		).toBe('edit');
	});

	it('is nothing for a file that is gone', () => {
		expect(fileDiffOf({ path: 'a.txt', before: 'one\n', after: null }, 'fs_delete')).toBeNull();
	});
});

describe('callArguments', () => {
	it("finds a call's arguments by its id", () => {
		const o = outcome([call('c1', 'run_command', { command: 'git push' })]);
		expect(callArguments(o, 'c1')).toEqual({ command: 'git push' });
		expect(callArguments(o, 'c9')).toBeNull();
	});

	it('is nothing for arguments that are not an object', () => {
		const broken: TurnHistoryMessage = {
			role: 'assistant',
			content: '',
			toolCalls: [{ id: 'c1', type: 'function', function: { name: 'x', arguments: '{oops' } }]
		};
		expect(callArguments(outcome([broken]), 'c1')).toBeNull();
	});
});

const toolResult = (id: string): ChatMessage => ({ role: 'tool', tool_call_id: id, content: 'ok' });

describe('collectTurnMessages', () => {
	const both: ChatMessage = {
		role: 'assistant',
		content: '',
		tool_calls: [
			{ id: 'a', type: 'function', function: { name: 'x', arguments: '{}' } },
			{ id: 'b', type: 'function', function: { name: 'x', arguments: '{}' } }
		]
	};

	it('drops a call whose results are not all in, with its partial results', () => {
		expect(collectTurnMessages([both, toolResult('a')], new Set(), null)).toEqual([]);
	});

	it('keeps a stopped call, answering what had not returned as stopped', () => {
		expect(collectTurnMessages([both, toolResult('a')], new Set(), 'Half', true)).toEqual([
			both,
			toolResult('a'),
			{ role: 'tool', tool_call_id: 'b', content: STOPPED_CALL_RESULT },
			{ role: 'assistant', content: 'Half' }
		]);
	});

	it('drops loop nudges and appends the answer', () => {
		const nudge: ChatMessage = { role: 'user', content: 'Continue.' };
		const echo: ChatMessage = { role: 'assistant', content: 'cut off' };
		expect(collectTurnMessages([echo, nudge], new Set(), 'done')).toEqual([
			{ role: 'assistant', content: 'done' }
		]);
	});
});
