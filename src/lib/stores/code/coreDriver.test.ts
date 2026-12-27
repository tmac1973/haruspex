import { invoke } from '@tauri-apps/api/core';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { AwaitCoreTurnOptions } from '#lib/stores/chat/coreTurnAwait.ts';

const mocks = vi.hoisted(() => ({
	awaitCoreTurn: vi.fn(),
	compact: vi.fn(),
	hostedEnd: vi.fn(),
	unregisterCheckpoint: vi.fn(),
	listener: null as ((event: unknown) => void) | null,
	subtaskEvent: vi.fn(),
	askOpenPrompts: vi.fn(),
	sleep: vi.fn(async () => {}),
	logDebug: vi.fn(),
	settings: {
		codeAutoApprove: false,
		codeCustomSystemPrompt: '',
		codeMaxIterationsEnabled: false,
		codeMaxIterations: 40
	}
}));

vi.mock('#lib/stores/chat/coreTurnAwait.ts', async (importOriginal) => ({
	...(await importOriginal<typeof import('#lib/stores/chat/coreTurnAwait.ts')>()),
	awaitCoreTurn: mocks.awaitCoreTurn
}));
vi.mock('#lib/stores/code/coreCompaction.ts', () => ({ compactBeforeCoreTurn: mocks.compact }));
vi.mock('#lib/skills/project.ts', () => ({ shellProject: vi.fn(async () => null) }));
vi.mock('#lib/delegates/hostedTools.ts', () => ({
	startHostedTurn: () => ({ desktop: null, end: mocks.hostedEnd })
}));
vi.mock('#lib/agent/checkpointGate.ts', () => ({
	registerSessionCheckpointHandler: () => mocks.unregisterCheckpoint
}));
vi.mock('#lib/stores/coreEventBridge.svelte.ts', () => ({
	askOpenPrompts: mocks.askOpenPrompts,
	registerCoreEventListener: (fn: (event: unknown) => void) => {
		mocks.listener = fn;
		return () => (mocks.listener = null);
	}
}));
vi.mock('#lib/stores/code/coreSubtasks.ts', async (importOriginal) => ({
	...(await importOriginal<typeof import('#lib/stores/code/coreSubtasks.ts')>()),
	applySessionSubtaskEvent: mocks.subtaskEvent
}));
vi.mock('#lib/inference/descriptor.ts', () => ({
	resolveBackendDescriptor: () => ({
		kind: 'local',
		modelId: 'm',
		contextSize: 8192,
		vision: false
	})
}));
vi.mock('#lib/utils/async.ts', async (importOriginal) => ({
	...(await importOriginal<typeof import('#lib/utils/async.ts')>()),
	sleep: mocks.sleep
}));
vi.mock('#lib/debugLog.ts', async (importOriginal) =>
	(await import('#lib/testing/debugLog.ts')).mockDebugLog(importOriginal, {
		logDebug: mocks.logDebug
	})
);
vi.mock('#lib/stores/settings.ts', async (importOriginal) =>
	(await import('#lib/testing/settings.ts')).mockSettingsModule(importOriginal, {
		settings: () => mocks.settings,
		turnReasoning: () => ({ thinking: false, effort: null })
	})
);

import {
	attachCoreCodeTurn,
	followSessionSubtasks,
	runLiveCoreCodeTurn,
	type CoreCodeTurnHooks
} from '#lib/stores/code/coreDriver.ts';
import type { CodeSessionHost } from '#lib/stores/code/types.ts';
import type { CodeTurnLive } from '#lib/ipc/gen/CodeTurnLive.ts';
import type { CodeTurnOutcome } from '#lib/ipc/gen/CodeTurnOutcome.ts';
import { CoreTurnLostError, CoreTurnStoppedError } from '#lib/stores/chat/coreTurnAwait.ts';
import { invokeCalls, invokeRouter, type InvokeRoute } from '#lib/testing/invoke.ts';

function host(over: Record<string, unknown> = {}): CodeSessionHost {
	const h = {
		id: 'sess-1',
		root: '/w',
		wslDistro: null,
		readOnly: false,
		remote: false,
		title: 'A session',
		backend: null,
		effort: null,
		helpers: null,
		helperConfig: null,
		mcpServers: null,
		nameFrom: null,
		messages: [{ role: 'user', content: 'fix the bug' }],
		searchSteps: [],
		messageSteps: {},
		steeringSent: [],
		steeringDelivered: [],
		subtaskNotices: [],
		totals: { costUsd: null },
		busy: true,
		live: { streamingContent: '' },
		turnGuard: null,
		checkpointGate: { prompt: vi.fn() },
		snapshotPlain: <T>(v: T) => structuredClone(v),
		refreshBackground: vi.fn(async () => {}),
		persist: vi.fn(async () => {}),
		flushWatchNotifications: vi.fn(async () => {}),
		countCall: vi.fn(),
		...over
	};
	return h as unknown as CodeSessionHost;
}

function hooks(): CoreCodeTurnHooks {
	return {
		onAdmitted: vi.fn(),
		onCheckpoint: vi.fn(),
		onUsage: vi.fn(),
		onCallStats: vi.fn(),
		onCompacting: vi.fn(),
		onCompacted: vi.fn()
	} as unknown as CoreCodeTurnHooks;
}

function outcome(over: Partial<CodeTurnOutcome> = {}): CodeTurnOutcome {
	return {
		turnId: 't1',
		added: [{ role: 'assistant', content: 'Fixed.' }],
		fromUser: [],
		fileChanges: [],
		finished: true,
		undeliveredSteering: [],
		...over
	} as CodeTurnOutcome;
}

/** A turn core runs, as a page that comes to it reads it. */
function live(over: Partial<CodeTurnLive> = {}): CodeTurnLive {
	return { turnId: 't1', opening: 'Notice.', at: 1, notice: true, events: [], seq: 0, ...over };
}

function route(routes: Record<string, InvokeRoute>) {
	vi.mocked(invoke).mockImplementation(
		invokeRouter({
			code_notice_follow: undefined,
			code_cancel_turn: true,
			code_turn_live: () => live(),
			...routes
		})
	);
}

/** Run the turn as core would: start it, then whatever `during` does. */
function coreRuns(during: (o: AwaitCoreTurnOptions) => Promise<string> | string = () => '') {
	mocks.awaitCoreTurn.mockImplementation(async (o: AwaitCoreTurnOptions) => {
		await o.startTurn();
		o.onCaughtUp?.();
		return during(o);
	});
}

const calls = (cmd: string) => invokeCalls(vi.mocked(invoke), cmd);

beforeEach(() => {
	vi.mocked(invoke).mockReset();
	for (const m of [
		mocks.awaitCoreTurn,
		mocks.compact,
		mocks.hostedEnd,
		mocks.unregisterCheckpoint,
		mocks.subtaskEvent,
		mocks.askOpenPrompts,
		mocks.logDebug
	])
		m.mockReset();
	mocks.sleep.mockClear();
	mocks.compact.mockResolvedValue(null);
	mocks.settings.codeCustomSystemPrompt = '';
	mocks.settings.codeMaxIterationsEnabled = false;
});

describe('attachCoreCodeTurn', () => {
	it("follows core's turn while it runs, and returns what core kept", async () => {
		route({ code_turn_outcome: outcome() });
		coreRuns(() => 'Fixed.');
		const h = host();
		const k = hooks();
		const result = await attachCoreCodeTurn(h, new AbortController().signal, 't1', k, {
			pushed: false
		});
		expect(calls('code_notice_follow').map((a) => a?.following)).toEqual([true, false]);
		expect(k.onAdmitted).toHaveBeenCalledOnce();
		expect(mocks.unregisterCheckpoint).toHaveBeenCalledOnce();
		expect(result.outcome).toBe('complete');
		expect(result.added.map((m) => m.content)).toEqual(['Fixed.']);
	});

	it('still follows the turn when core cannot be told', async () => {
		route({
			code_turn_outcome: outcome(),
			code_notice_follow: () => {
				throw new Error('gone');
			}
		});
		coreRuns();
		const result = await attachCoreCodeTurn(host(), new AbortController().signal, 't1', hooks(), {
			pushed: false
		});
		expect(result.outcome).toBe('complete');
		expect(mocks.logDebug).toHaveBeenCalledWith(
			'code',
			'following the turn failed',
			expect.objectContaining({ error: 'gone' })
		);
	});

	it('waits for core to mark the turn finished', async () => {
		const reads = [outcome({ finished: false, added: [] }), outcome()];
		route({ code_turn_outcome: () => reads.shift() ?? outcome() });
		coreRuns();
		const result = await attachCoreCodeTurn(host(), new AbortController().signal, 't1', hooks(), {
			pushed: false
		});
		expect(mocks.sleep).toHaveBeenCalledOnce();
		expect(result.added.map((m) => m.content)).toEqual(['Fixed.']);
	});

	it('gives up waiting after a while and takes the last record', async () => {
		let now = 1_000_000;
		const clock = vi.spyOn(Date, 'now').mockImplementation(() => now);
		mocks.sleep.mockImplementation(async () => {
			now += 1000;
		});
		route({
			code_turn_outcome: outcome({
				finished: false,
				added: [{ role: 'assistant', content: 'Half done.' }]
			})
		});
		coreRuns();
		try {
			const result = await attachCoreCodeTurn(host(), new AbortController().signal, 't1', hooks(), {
				pushed: false
			});
			expect(mocks.sleep).toHaveBeenCalledTimes(2);
			expect(result.added.map((m) => m.content)).toEqual(['Half done.']);
		} finally {
			clock.mockRestore();
			mocks.sleep.mockImplementation(async () => {});
		}
	});

	it("does not take another turn's record as this one's", async () => {
		route({ code_turn_outcome: outcome({ turnId: 'older' }) });
		coreRuns(() => 'What streamed.');
		const result = await attachCoreCodeTurn(host(), new AbortController().signal, 't1', hooks(), {
			pushed: false
		});
		expect(result.added.map((m) => m.content)).toEqual(['What streamed.']);
	});

	it('reports a turn that failed, or that was stopped', async () => {
		route({ code_turn_outcome: outcome({ added: [] }) });
		mocks.awaitCoreTurn.mockImplementation(async (o: AwaitCoreTurnOptions) => {
			await o.startTurn();
			throw new Error('The model server went away.');
		});
		const failed = await attachCoreCodeTurn(host(), new AbortController().signal, 't1', hooks(), {
			pushed: false
		});
		expect(failed).toMatchObject({ outcome: 'error', error: 'The model server went away.' });

		const stop = new AbortController();
		stop.abort();
		const stopped = await attachCoreCodeTurn(host(), stop.signal, 't1', hooks(), {
			pushed: false
		});
		expect(stopped.outcome).toBe('aborted');
		expect(mocks.unregisterCheckpoint).toHaveBeenCalledTimes(2);
	});

	it("gives each ended step its arguments, checkpoints the turn, and refreshes the session's processes", async () => {
		const record = outcome({
			finished: true,
			added: [
				{
					role: 'assistant',
					content: '',
					toolCalls: [
						{
							id: 's1',
							type: 'function',
							function: { name: 'run_command', arguments: '{"command":"npm test"}' }
						}
					]
				},
				{ role: 'tool', content: 'ok', toolCallId: 's1' },
				{ role: 'assistant', content: 'Fixed.' }
			]
		});
		route({ code_turn_outcome: record });
		const step = { stepId: 's1', toolName: 'run_command', label: 'npm test', detail: null };
		coreRuns(async (o) => {
			o.onToolStep?.({ ...step, status: 'running' });
			o.onToolStep?.({ ...step, status: 'done' });
			return 'Fixed.';
		});
		const h = host();
		const k = hooks();
		await attachCoreCodeTurn(h, new AbortController().signal, 't1', k, { pushed: false });
		expect(h.searchSteps).toHaveLength(1);
		expect(h.searchSteps[0]).toMatchObject({ id: 's1', args: { command: 'npm test' } });
		expect(h.refreshBackground).toHaveBeenCalledOnce();
		// Only the step that ended is synced.
		expect(k.onCheckpoint).toHaveBeenCalledOnce();
	});

	it('gives each model call its usage and how long it took', async () => {
		route({ code_turn_outcome: outcome() });
		coreRuns(async (o) => {
			o.onUsage?.({ promptTokens: 100, completionTokens: 20, totalTokens: 120 });
			return '';
		});
		const k = hooks();
		await attachCoreCodeTurn(host(), new AbortController().signal, 't1', k, { pushed: false });
		expect(k.onUsage).toHaveBeenCalledWith(
			{ prompt_tokens: 100, completion_tokens: 20, total_tokens: 120 },
			8192
		);
		expect(k.onCallStats).toHaveBeenCalledWith(expect.objectContaining({ completionTokens: 20 }));
	});

	it('passes on what a call cost', async () => {
		route({ code_turn_outcome: outcome() });
		coreRuns(async (o) => {
			o.onUsage?.({ promptTokens: 100, completionTokens: 20, totalTokens: 120, cost: 0.25 });
			return '';
		});
		const k = hooks();
		await attachCoreCodeTurn(host(), new AbortController().signal, 't1', k, { pushed: false });
		expect(k.onUsage).toHaveBeenCalledWith(expect.objectContaining({ cost: 0.25 }), 8192);
	});
});

describe('a turn another page sent', () => {
	const attach = (h: CodeSessionHost, k = hooks(), prepare = vi.fn(async () => {})) =>
		attachCoreCodeTurn(h, new AbortController().signal, 't1', k, { pushed: false }, prepare);

	it('is made ready before it is shown, and keeps its questions where it was sent', async () => {
		const running = live({ notice: false, opening: 'fix it' });
		route({ code_turn_live: running, code_turn_outcome: outcome() });
		const order: string[] = [];
		const k = { ...hooks(), onCaughtUp: vi.fn(() => order.push('caught up')) };
		coreRuns((o) => {
			expect(o.tape?.()).toEqual(running);
			return 'Fixed.';
		});
		const result = await attach(
			host(),
			k,
			vi.fn(async () => void order.push('ready'))
		);
		expect(order).toEqual(['ready', 'caught up']);
		expect(result.outcome).toBe('complete');
		expect(calls('code_notice_follow')).toEqual([]);
		expect(mocks.askOpenPrompts).toHaveBeenCalledWith(running.events);
	});

	it('is left when it has ended, or another has its place', async () => {
		for (const running of [null, live({ turnId: 't2' })]) {
			route({ code_turn_live: running, code_turn_outcome: outcome() });
			coreRuns();
			const h = host();
			const prepare = vi.fn(async () => {});
			await attach(h, hooks(), prepare);
			expect(prepare).not.toHaveBeenCalled();
			expect(h.coreTurn).toBeUndefined();
		}
	});

	it('goes on when the page that follows it closes, and stops when asked', async () => {
		route({ code_turn_outcome: outcome() });
		const h = host({ followed: true, closed: true });
		coreRuns(async (o) => {
			expect(await o.cancelTurn()).toBe(false);
			h.closed = false;
			expect(await o.cancelTurn()).toBe(true);
			return '';
		});
		await attach(h);
		expect(calls('code_cancel_turn')).toHaveLength(1);
	});

	it('shows its subtasks as the tape has them', async () => {
		route({ code_turn_outcome: outcome() });
		mocks.subtaskEvent.mockReturnValue({ searchSteps: [{ id: 'card' }], notice: 'Done.' });
		coreRuns((o) => {
			o.onTapedSubtask?.({ type: 'subtaskUpdate' } as never);
			return '';
		});
		const h = host();
		await attach(h);
		expect(h.searchSteps).toEqual([{ id: 'card' }]);
		// Its result went to the page that was there when it ended.
		expect(h.subtaskNotices).toEqual([]);
	});
});

describe('how a turn ended', () => {
	const ends = async (error: Error, record: CodeTurnOutcome) => {
		route({ code_turn_outcome: record });
		coreRuns(() => Promise.reject(error));
		return attachCoreCodeTurn(host(), new AbortController().signal, 't1', hooks(), {
			pushed: false
		});
	};

	it('says when another page stopped it, or took its place', async () => {
		const stopped = new CoreTurnStoppedError('Stream cancelled');
		expect(await ends(stopped, outcome())).toMatchObject({ outcome: 'aborted' });
		expect((await ends(stopped, outcome())).replaced).toBeUndefined();
		expect(await ends(stopped, outcome({ replaced: true }))).toMatchObject({
			outcome: 'aborted',
			replaced: true
		});
	});

	it('comes from core when the page missed it', async () => {
		const lost = new CoreTurnLostError();
		expect(await ends(lost, outcome())).toMatchObject({ outcome: 'complete' });
		expect(await ends(lost, outcome({ error: 'No model.' }))).toMatchObject({
			outcome: 'error',
			error: 'No model.'
		});
		expect(await ends(lost, outcome({ error: 'Stream cancelled' }))).toMatchObject({
			outcome: 'aborted'
		});
	});

	it('asks core whether it still runs', async () => {
		const running = vi.fn();
		coreRuns(async (o) => {
			running(await o.isRunning?.('t1'));
			return '';
		});
		for (const record of [outcome({ finished: false }), outcome(), null]) {
			const reads = [record];
			route({ code_turn_outcome: () => (reads.length ? reads.shift() : outcome()) });
			await attachCoreCodeTurn(host(), new AbortController().signal, 't1', hooks(), {
				pushed: false
			});
		}
		expect(running.mock.calls.flat()).toEqual([true, false, false]);
	});
});

describe('runLiveCoreCodeTurn', () => {
	it('sends core the opening message and what the session decides for the turn', async () => {
		mocks.settings.codeCustomSystemPrompt = '  Be brief.  ';
		mocks.settings.codeMaxIterationsEnabled = true;
		route({ code_turn_outcome: outcome(), code_send_turn: { turnId: 't1' } });
		coreRuns();
		const h = host({
			messages: [
				{ role: 'user', content: 'first' },
				{ role: 'assistant', content: 'ok' },
				{ role: 'user', content: 'fix the bug' }
			]
		});
		const result = await runLiveCoreCodeTurn(
			h,
			new AbortController().signal,
			'src/a.ts changed',
			hooks(),
			{ pushed: false }
		);
		expect(result.outcome).toBe('complete');
		const [{ req }] = invokeCalls<{ req: Record<string, unknown> }>(
			vi.mocked(invoke),
			'code_send_turn'
		);
		expect(req).toMatchObject({
			sessionId: 'sess-1',
			repoRoot: '/w',
			readOnly: false,
			customInstructions: 'Be brief.',
			maxIterations: 40,
			checkpointAt: 2,
			title: 'A session'
		});
		expect(req.content).toContain('src/a.ts changed');
		expect(req.content).toContain('fix the bug');
		expect(req.history).toHaveLength(2);
		// What the thread shows, for the pages that follow the turn.
		expect(req.shown).toBe('fix the bug');
		expect(mocks.hostedEnd).toHaveBeenCalledOnce();
	});

	it('tells core when the message was said aloud', async () => {
		route({ code_turn_outcome: outcome(), code_send_turn: { turnId: 't1' } });
		coreRuns();
		for (const aloud of [true, false]) {
			const { signal } = new AbortController();
			await runLiveCoreCodeTurn(host({ aloud }), signal, null, hooks(), { pushed: false });
		}
		const sent = invokeCalls<{ req: { spoken?: boolean } }>(vi.mocked(invoke), 'code_send_turn');
		expect(sent.map(({ req }) => req.spoken)).toEqual([true, undefined]);
	});

	it('ends its hosted tools when core refuses the turn', async () => {
		route({
			code_send_turn: () => {
				throw new Error('busy');
			}
		});
		mocks.awaitCoreTurn.mockImplementation((o: AwaitCoreTurnOptions) => o.startTurn());
		const result = await runLiveCoreCodeTurn(host(), new AbortController().signal, null, hooks(), {
			pushed: false
		});
		expect(result).toMatchObject({ outcome: 'error', error: 'busy' });
		expect(mocks.hostedEnd).toHaveBeenCalledOnce();
		// No turn started, so no record of core's is read as this one's.
		expect(calls('code_turn_outcome')).toEqual([]);
	});

	it('sends nothing when stopped before it starts', async () => {
		const stop = new AbortController();
		stop.abort();
		const result = await runLiveCoreCodeTurn(host(), stop.signal, null, hooks(), {
			pushed: false
		});
		expect(result.outcome).toBe('aborted');
		expect(mocks.compact).not.toHaveBeenCalled();
		expect(calls('code_send_turn')).toEqual([]);
	});

	it('sends nothing when stopped while older turns are summarised', async () => {
		mocks.compact.mockRejectedValue(new Error('aborted'));
		const result = await runLiveCoreCodeTurn(host(), new AbortController().signal, null, hooks(), {
			pushed: false
		});
		expect(result.outcome).toBe('aborted');
		expect(calls('code_send_turn')).toEqual([]);
		expect(mocks.awaitCoreTurn).not.toHaveBeenCalled();
	});
});

describe('followSessionSubtasks', () => {
	it("queues a finished subtask's result for a turn, and stops when asked", () => {
		const h = host();
		const stop = followSessionSubtasks(h);
		mocks.subtaskEvent.mockReturnValue({ notice: 'Subtask done.' });
		mocks.listener?.({ type: 'subtaskUpdate', subtask: { id: 'sub-1' } });
		expect(h.subtaskNotices).toEqual([{ id: 'sub-1', text: 'Subtask done.' }]);
		expect(h.flushWatchNotifications).toHaveBeenCalledOnce();
		stop();
		expect(mocks.listener).toBeNull();
	});

	it("saves a saved message's new steps only between turns", () => {
		const h = host({ busy: false });
		followSessionSubtasks(h);
		mocks.subtaskEvent.mockReturnValue({ messageSteps: { 3: [] } });
		mocks.listener?.({ kind: 'x' });
		expect(h.messageSteps).toEqual({ 3: [] });
		expect(h.persist).toHaveBeenCalledOnce();

		const busy = host({ busy: true });
		followSessionSubtasks(busy);
		mocks.listener?.({ kind: 'x' });
		expect(busy.persist).not.toHaveBeenCalled();
	});

	it('ignores events that are not this session’s', () => {
		const h = host();
		followSessionSubtasks(h);
		mocks.subtaskEvent.mockReturnValue(null);
		mocks.listener?.({ kind: 'x' });
		expect(h.subtaskNotices).toEqual([]);
		expect(h.countCall).not.toHaveBeenCalled();
	});
});
