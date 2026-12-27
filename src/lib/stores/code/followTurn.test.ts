import { invoke } from '@tauri-apps/api/core';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { CodeTurnLive } from '#lib/ipc/gen/CodeTurnLive.ts';
import type { CodeTurnResult } from '#lib/stores/code/coreOutcome.ts';

const mocks = vi.hoisted(() => ({ attach: vi.fn(), load: vi.fn() }));

vi.mock('#lib/stores/code/coreDriver.ts', () => ({ attachCoreCodeTurn: mocks.attach }));
vi.mock('#lib/code/db.ts', async (importOriginal) => ({
	...(await importOriginal<typeof import('#lib/code/db.ts')>()),
	loadCodeSession: mocks.load
}));
vi.mock('#lib/stores/chat.svelte.ts', () => ({ computeMessageStats: () => null }));

import { encodeCodeSession, type CodeSessionState } from '#lib/code/session.ts';
import { emptyUsage } from '#lib/code/usageTotals.ts';
import type { ChatMessage } from '#lib/api.ts';
import { followNext, followRunning, followTurn } from '#lib/stores/code/followTurn.ts';
import { syncedFrom } from '#lib/stores/code/sync.ts';
import type { CodeSessionHost } from '#lib/stores/code/types.ts';
import { __emitCoreEventForTest } from '#lib/stores/coreEventBridge.svelte.ts';
import { invokeCalls, invokeRouter } from '#lib/testing/invoke.ts';

type Host = CodeSessionHost & { status: string };

const you = (content: string): ChatMessage => ({ role: 'user', content });
const model = (content: string): ChatMessage => ({ role: 'assistant', content });

function thread(messages: ChatMessage[], over: Partial<CodeSessionState> = {}): CodeSessionState {
	return {
		messages,
		messageSteps: {},
		messageStats: {},
		messageStops: {},
		messageHistorySent: {},
		compaction: null,
		usage: null,
		...over
	};
}

let version = 0;
function stored(messages: ChatMessage[], over: Partial<CodeSessionState> = {}) {
	mocks.load.mockResolvedValue({
		thread: encodeCodeSession(thread(messages, over)),
		updated_at: ++version,
		notices_seen_at: 9,
		agent_branch: 'main'
	});
}

function host(over: Record<string, unknown> = {}): Host {
	const h = {
		id: 's1',
		closed: false,
		status: 'idle',
		flushing: false,
		followed: false,
		coreTurn: null,
		runningTurn: null,
		coreTurnLive: false,
		saving: Promise.resolve(),
		...thread([you('old'), model('older')]),
		synced: syncedFrom(0, thread([you('old'), model('older')])),
		totals: emptyUsage(),
		fileNotes: [],
		noticesSince: 0,
		searchSteps: [],
		steering: [],
		steeringSent: [],
		steeringDelivered: [],
		returnedSteering: [],
		returnedImages: [],
		unheard: [],
		lastError: null,
		live: { clear: vi.fn() },
		checkpointGate: { cancel: vi.fn() },
		snapshot(this: Host) {
			const { messages, messageSteps, messageStats, messageStops } = this;
			return structuredClone(
				thread(messages, { messageSteps, messageStats, messageStops, usage: this.totals })
			);
		},
		persist: vi.fn(async () => {}),
		countCall: vi.fn(),
		refreshGit: vi.fn(async () => {}),
		refreshBackground: vi.fn(async () => {}),
		sendUnheard: vi.fn(),
		flushWatchNotifications: vi.fn(async () => {}),
		get busy(): boolean {
			return this.status !== 'idle';
		},
		...over
	};
	return h as unknown as Host;
}

const running = (over: Partial<CodeTurnLive> = {}): CodeTurnLive => ({
	turnId: 't1',
	opening: 'fix it',
	at: 2,
	notice: false,
	events: [],
	seq: 0,
	...over
});

const result = (over: Partial<CodeTurnResult> = {}): CodeTurnResult => ({
	outcome: 'complete',
	added: [model('Fixed.')],
	stopReason: 'complete',
	undeliveredSteering: [],
	...over
});

/** Core runs `live`: the page makes itself ready, `during` happens, and it ends with `ends`. */
function coreRuns(
	during: (h: Host, hooks: { onUsage: (u: unknown, n: number) => void }) => unknown = () => {},
	ends: Partial<CodeTurnResult> = {},
	live = running()
) {
	mocks.attach.mockImplementation(async (h: Host, _signal, _id, hooks, _tracking, prepare) => {
		await prepare(live);
		hooks.onAdmitted();
		await during(h, hooks);
		return result(ends);
	});
}

function says(turnId: string, finished: boolean, session = 's1'): void {
	__emitCoreEventForTest({
		type: 'codeSessionTurn',
		session_id: session,
		turn_id: turnId,
		finished
	} as never);
}

beforeEach(() => {
	vi.mocked(invoke).mockReset();
	vi.mocked(invoke).mockImplementation(invokeRouter({ code_steer_turn: true }));
	mocks.attach.mockReset();
	mocks.load.mockReset();
	stored([you('old'), model('older')]);
});

describe('followTurn', () => {
	it('shows a turn of another page, saves nothing, and reads it once it is saved', async () => {
		const h = host();
		const during = vi.fn((hh: Host) => {
			expect(hh.messages.map((m) => m.content)).toEqual(['old', 'older', 'fix it']);
			expect([hh.followed, hh.busy, hh.coreTurnLive, hh.coreTurn]).toEqual([
				true,
				true,
				true,
				't1'
			]);
		});
		coreRuns(during);
		const done = followTurn(h, 't1');
		await vi.waitFor(() => expect(h.messages.at(-1)?.content).toBe('Fixed.'));
		expect(during).toHaveBeenCalledOnce();
		// It ended, but isn't saved yet.
		expect(h.busy).toBe(true);
		stored([you('old'), model('older'), you('fix it'), model('Fixed.')], {
			usage: { ...emptyUsage(), calls: 3 }
		});
		says('t1', true, 'other');
		says('t1', false);
		await Promise.resolve();
		expect(h.busy).toBe(true);
		says('t1', true);
		await done;
		expect(h.messages).toHaveLength(4);
		expect(h.totals.calls).toBe(3);
		expect([h.noticesSince, h.branchSeenByAgent]).toEqual([9, 'main']);
		expect([h.followed, h.busy, h.coreTurnLive]).toEqual([false, false, false]);
		expect(h.persist).not.toHaveBeenCalled();
	});

	it('saves the text of a stopped answer that nobody else has', async () => {
		stored([you('old'), model('older')]);
		const persist = vi.fn(async () => {});
		const h = host({ persist });
		persist.mockImplementation(async () => {
			expect([h.followed, h.abortController]).toEqual([false, null]);
			expect(h.messages.map((m) => m.content)).toEqual(['old', 'older', 'fix it', 'Half an']);
		});
		coreRuns(() => says('t1', true), { outcome: 'aborted', added: [model('Half an')] });
		await followTurn(h, 't1');
		expect(persist).toHaveBeenCalledOnce();
		expect(h.lastError).toBe('Stopped.');
	});

	it('gives a turn that core saved its steps, in place of the ones saved as it ran', async () => {
		const call = (id: string): ChatMessage => ({
			role: 'assistant',
			content: '',
			tool_calls: [{ id, type: 'function', function: { name: 'x', arguments: '{}' } }]
		});
		const done = (id: string): ChatMessage => ({ role: 'tool', tool_call_id: id, content: 'ok' });
		const added = [call('c1'), done('c1'), call('c2'), done('c2'), model('Fixed.')];
		const step = (id: string) => ({ id, toolName: 'x', label: id, status: 'done' });
		coreRuns(
			(h) => {
				h.searchSteps = [step('c1'), step('c2')] as never;
				stored([you('old'), model('older'), you('fix it'), ...added], {
					messageSteps: { 4: [step('c1')] as never },
					usage: { ...emptyUsage(), calls: 2 }
				});
				says('t1', true);
			},
			{ added }
		);
		const h = host();
		await followTurn(h, 't1');
		expect(Object.keys(h.messageSteps)).toEqual(['7']);
		expect(h.messageSteps[7]).toHaveLength(2);
		expect(h.totals.calls).toBe(2);
		expect(h.persist).toHaveBeenCalledOnce();
	});

	it('steers the turn with what was typed before it was ready', async () => {
		const h = host({ steering: [{ text: 'and lint' }] });
		coreRuns(() => says('t1', true));
		await followTurn(h, 't1');
		expect(invokeCalls(vi.mocked(invoke), 'code_steer_turn')).toEqual([
			{ sessionId: 's1', message: 'and lint', images: null }
		]);
	});

	it('hands back what was typed after the turn ended', async () => {
		const h = host();
		coreRuns();
		const done = followTurn(h, 't1');
		await vi.waitFor(() => expect(h.messages.at(-1)?.content).toBe('Fixed.'));
		h.steering = [{ text: 'thanks' }];
		says('t1', true);
		await done;
		expect(h.returnedSteering).toEqual(['thanks']);
		expect(h.steering).toEqual([]);
	});

	it('finds the opening in a thread its page has saved already', async () => {
		stored([you('old'), model('older'), you('fix it'), model('Working…')]);
		const h = host();
		coreRuns((hh) => {
			expect(hh.messages.map((m) => m.content)).toEqual(['old', 'older', 'fix it']);
			says('t1', true);
		});
		await followTurn(h, 't1');
		expect(mocks.attach).toHaveBeenCalledOnce();
	});

	it('counts only the calls made since it came to the turn', async () => {
		const h = host();
		coreRuns((_h, hooks) => {
			const all = hooks as unknown as { onCaughtUp: () => void } & typeof hooks;
			all.onUsage({ prompt_tokens: 5, completion_tokens: 1 }, 100);
			all.onCaughtUp();
			all.onUsage({ prompt_tokens: 9, completion_tokens: 2 }, 100);
			expect(h.usage).toEqual({ promptTokens: 9, completionTokens: 2, contextSize: 100 });
			says('t1', true);
		});
		await followTurn(h, 't1');
		expect(h.countCall).toHaveBeenCalledExactlyOnceWith({
			prompt_tokens: 9,
			completion_tokens: 2
		});
	});

	it('goes to the turn that took its place, without waiting for a save', async () => {
		const h = host();
		coreRuns(undefined, { outcome: 'aborted', replaced: true, added: [model('Half.')] });
		await followTurn(h, 't1');
		expect(h.lastError).toBeNull();
		expect(h.fileNotes.map((n) => n.text)).toEqual([
			'Stopped: another window or browser started a turn in this session.'
		]);
		expect(h.sendUnheard).toHaveBeenCalledOnce();

		// Its page may not have saved it yet: what this page shows of it stays.
		const next = vi.fn((hh: Host) => {
			expect(hh.messages.map((m) => m.content)).toEqual(['old', 'older', 'fix it', 'Half.', 'go']);
			expect(hh.fileNotes[0].at).toBe(4);
			says('t2', true);
		});
		coreRuns(next, {}, running({ turnId: 't2', opening: 'go' }));
		await followTurn(h, 't2');
		expect(next).toHaveBeenCalledOnce();
	});

	it('reads the thread again when the turn had ended', async () => {
		stored([you('old'), model('older'), you('fix it'), model('Fixed.')]);
		mocks.attach.mockResolvedValue(result({ outcome: 'error', error: 'missed', added: [] }));
		const h = host({ runningTurn: 't1' });
		await followTurn(h, 't1');
		expect(h.messages).toHaveLength(4);
		expect(h.lastError).toBeNull();
		expect([h.coreTurn, h.runningTurn]).toEqual([null, null]);
	});

	it('leaves a closed session as it is', async () => {
		const h = host();
		coreRuns((hh) => {
			Object.assign(hh, { closed: true });
			mocks.load.mockClear();
		});
		await followTurn(h, 't1');
		expect(mocks.load).not.toHaveBeenCalled();
		expect(h.flushWatchNotifications).not.toHaveBeenCalled();
		expect(h.busy).toBe(false);
	});
});

describe('followNext', () => {
	it("follows a turn that started during the session's own", () => {
		coreRuns(() => says('t2', true), {}, running({ turnId: 't2' }));
		expect(followNext(host())).toBe(false);
		expect(followNext(host({ coreTurn: 't1', runningTurn: 't1' }))).toBe(false);
		expect(followNext(host({ status: 'running', runningTurn: 't2' }))).toBe(false);
		expect(mocks.attach).not.toHaveBeenCalled();
		const h = host({ coreTurn: 't1', runningTurn: 't2' });
		expect(followNext(h)).toBe(true);
		expect(h.busy).toBe(true);
	});
});

describe('followRunning', () => {
	it('follows the turn that runs as the session opens', async () => {
		vi.mocked(invoke).mockImplementation(invokeRouter({ code_turn_live: running() }));
		coreRuns(() => says('t1', true));
		const h = host();
		await followRunning(h);
		expect(mocks.attach.mock.calls[0][2]).toBe('t1');
	});

	it('lets the notices go when none runs, or core does not say', async () => {
		const h = host({ runningTurn: 'stale' });
		await followRunning(h);
		expect(h.runningTurn).toBeNull();
		vi.mocked(invoke).mockRejectedValue(new Error('offline'));
		await followRunning(h);
		expect(mocks.attach).not.toHaveBeenCalled();
		expect(h.flushWatchNotifications).toHaveBeenCalledTimes(2);
		expect(h.flushing).toBe(false);
	});
});
