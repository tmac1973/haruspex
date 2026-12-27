import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { _resetForTests, debugLogsSince } from '#lib/debugLog.ts';
import type { CoreEvent } from '#lib/ipc/gen/CoreEvent.ts';
import { readLog } from '../../../../scripts/model-eval/log.mjs';
import { __emitCoreEventForTest } from '#lib/stores/coreEventBridge.svelte.ts';
import {
	awaitCoreTurn,
	CoreTurnStoppedError,
	logCoreTurnEvent,
	type AwaitCoreTurnOptions
} from './coreTurnAwait';

beforeEach(() => _resetForTests());
afterEach(() => _resetForTests());

const usage = (session: string, prompt: number): CoreEvent => ({
	type: 'usageUpdate',
	session_id: session,
	prompt_tokens: prompt,
	completion_tokens: 40,
	total_tokens: prompt + 40
});

const step = (session: string, tool: string, status: string): CoreEvent => ({
	type: 'toolStep',
	session_id: session,
	turn_id: 't1',
	step_id: `${tool}-1`,
	tool_name: tool,
	status
});

describe('logCoreTurnEvent', () => {
	it('logs the lines model-eval counts a turn by', () => {
		const calls = { n: 0 };
		for (const e of [
			usage('c1', 5321),
			step('c1', 'load_tools', 'running'),
			step('c1', 'load_tools', 'done'),
			step('c1', 'web_search', 'running'),
			usage('c1', 6100),
			{ type: 'tokenDelta', session_id: 'c1', turn_id: 't1', delta: 'hi', provisional: false }
		] as CoreEvent[]) {
			logCoreTurnEvent(e, 'c1', calls);
		}
		const { lines } = debugLogsSince(0, { limit: 100, contains: '[core] ' });
		expect(lines).toHaveLength(4);
		expect(readLog(lines, 'c1')).toEqual({
			ran: ['load_tools', 'web_search'],
			loads: 1,
			requests: 2,
			promptTokens: [5321, 6100]
		});
		// Another session's turn is not this one's.
		expect(readLog(lines, 'c2').requests).toBe(0);
	});
});

describe('a turn this page comes to while it runs', () => {
	const ids = { session_id: 's1', turn_id: 't1' };
	const delta = (text: string) =>
		({ type: 'tokenDelta', ...ids, delta: text, provisional: false }) as CoreEvent;
	const card = { type: 'subtaskUpdate', session_id: 's1', subtask: { id: 'a' } } as never;

	/** Come to the turn with `tape`, read while `meanwhile` is published. */
	function come(
		tape: { events: CoreEvent[]; seq: number },
		meanwhile: () => void,
		over: Partial<AwaitCoreTurnOptions> = {}
	) {
		return awaitCoreTurn({
			sessionId: 's1',
			signal: new AbortController().signal,
			startTurn: async () => {
				meanwhile();
				return 't1';
			},
			cancelTurn: async () => true,
			onDelta: () => {},
			tape: () => tape,
			...over
		});
	}

	it('starts with what the turn has done, and hears nothing twice', async () => {
		const seen: string[] = [];
		const turn = come(
			{ events: [delta('One, ')], seq: 501 },
			() => {
				__emitCoreEventForTest(delta('One, '), 501);
				__emitCoreEventForTest(delta('two, '), 502);
			},
			{ onDelta: (full) => seen.push(full), onCaughtUp: () => seen.push('caught up') }
		);
		await Promise.resolve();
		__emitCoreEventForTest(delta('three.'), 503);
		__emitCoreEventForTest({ type: 'turnComplete', ...ids, stop_reason: null } as never, 504);
		expect(await turn).toBe('One, two, three.');
		expect(seen).toEqual(['One, ', 'One, two, ', 'caught up', 'One, two, three.']);
	});

	it("gives its subtasks' part apart, with what came of them since", async () => {
		const onTapedSubtask = vi.fn();
		const child = { ...step('s1#a', 'fs_read_text', 'done'), turn_id: 'ta' } as CoreEvent;
		const turn = come(
			{ events: [card, child], seq: 601 },
			() => __emitCoreEventForTest(card, 602),
			{ onTapedSubtask }
		);
		await Promise.resolve();
		__emitCoreEventForTest({ type: 'turnComplete', ...ids, stop_reason: null } as never, 603);
		await turn;
		expect(onTapedSubtask.mock.calls.flat()).toEqual([card, child, card]);
	});

	it('says when it was stopped, not that it failed', async () => {
		const end = (cancelled: boolean) =>
			come({ events: [], seq: 0 }, () =>
				__emitCoreEventForTest({
					type: 'turnError',
					...ids,
					message: 'Stream cancelled',
					cancelled
				} as never)
			);
		await expect(end(true)).rejects.toBeInstanceOf(CoreTurnStoppedError);
		await expect(end(false)).rejects.not.toBeInstanceOf(CoreTurnStoppedError);
		await expect(end(false)).rejects.toThrow('Stream cancelled');
	});
});
