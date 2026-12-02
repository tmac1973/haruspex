import { describe, it, expect, beforeEach, vi } from 'vitest';
import { nextTask as tick } from '#lib/testing/flush.ts';

// The authoritative queue *logic* (FIFO, capacity, lease, window cleanup)
// lives in Rust now and is covered by `inference_queue.rs` unit tests. These
// tests cover the thin TS client: that it speaks the command protocol, fires
// the right callbacks, cancels on abort, heartbeats while held, and mirrors
// the broadcast snapshot.

const HEARTBEAT_INTERVAL_MS = 60_000;

const mocks = vi.hoisted(() => ({
	mode: 'local' as 'local' | 'remote',
	remoteBaseUrl: 'https://api.example.com',
	allowParallelInference: false,
	// Only a llama-toolchest probe reports a slot count; the descriptor gates
	// on the backend kind, so the mock has to carry both.
	backendKind: null as string | null,
	remoteParallel: null as number | null,
	remoteModelId: '',
	// reqId -> resolver for the pending inference_acquire promise
	acquire: new Map<string, { resolve: () => void; reject: (e: unknown) => void }>(),
	eventHandler: undefined as ((e: { payload: unknown }) => void) | undefined
}));

vi.mock('#lib/stores/settings.ts', async (importOriginal) =>
	(await import('#lib/testing/settings.ts')).mockSettingsModule(importOriginal, {
		settings: () => ({
			contextSize: 32768,
			inferenceBackend: {
				mode: mocks.mode,
				remoteBaseUrl: mocks.remoteBaseUrl,
				allowParallelInference: mocks.allowParallelInference,
				remoteBackendKind: mocks.backendKind,
				remoteParallel: mocks.remoteParallel,
				remoteModelId: mocks.remoteModelId
			}
		}),
		// Read by resolveBackendDescriptor, which laneFor now delegates to.
		getActiveLocalModelFilename: () => '',
		getApiKeyValue: () => undefined
	})
);

vi.mock('@tauri-apps/api/webviewWindow', () => ({
	getCurrentWebviewWindow: () => ({ label: 'main' })
}));

vi.mock('@tauri-apps/api/event', () => ({
	listen: vi.fn(async (_name: string, handler: (e: { payload: unknown }) => void) => {
		mocks.eventHandler = handler;
		return () => {
			mocks.eventHandler = undefined;
		};
	})
}));

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore(
		{
			inference_acquire: (args) =>
				new Promise<void>((resolve, reject) => {
					mocks.acquire.set(args!.reqId as string, { resolve, reject });
				}),
			inference_cancel: (args) => {
				// Mirror Rust: cancelling a waiting acquire rejects it.
				const r = mocks.acquire.get(args!.reqId as string);
				if (r) {
					r.reject(new Error('inference request cancelled'));
					mocks.acquire.delete(args!.reqId as string);
				}
			},
			inference_queue_snapshot: () => []
		},
		undefined
	)
);

import { invoke } from '@tauri-apps/api/core';
import {
	withInferenceSlot,
	getQueueSnapshot,
	getRunningCount,
	createSlotLender,
	laneConcurrency,
	laneKey,
	_resetForTests
} from '#lib/agent/inferenceQueue.svelte.ts';

function deferred<T = void>() {
	let resolve!: (v: T) => void;
	let reject!: (e: unknown) => void;
	const promise = new Promise<T>((res, rej) => {
		resolve = res;
		reject = rej;
	});
	return { promise, resolve, reject };
}

/** Simulate Rust admitting the waiter (resolves its acquire). */
function admit(reqId: string) {
	const r = mocks.acquire.get(reqId);
	if (!r) throw new Error(`no pending acquire for ${reqId}`);
	r.resolve();
	mocks.acquire.delete(reqId);
}

beforeEach(() => {
	_resetForTests();
	mocks.mode = 'local';
	mocks.remoteBaseUrl = 'https://api.example.com';
	mocks.allowParallelInference = false;
	mocks.backendKind = null;
	mocks.remoteParallel = null;
	mocks.remoteModelId = '';
	mocks.acquire.clear();
	mocks.eventHandler = undefined;
	vi.mocked(invoke).mockClear();
});

describe('inferenceQueue client — protocol', () => {
	it('acquires, fires callbacks, runs fn, releases', async () => {
		const onTicket = vi.fn();
		const onAdmitted = vi.fn();
		const fn = vi.fn(async () => 'result');

		const p = withInferenceSlot({ consumer: 'chat', onTicket, onAdmitted }, fn);
		await tick();

		expect(onTicket).toHaveBeenCalledWith(
			expect.objectContaining({ id: 'main:1', consumer: 'chat', state: 'waiting' })
		);
		expect(invoke).toHaveBeenCalledWith(
			'inference_acquire',
			expect.objectContaining({
				reqId: 'main:1',
				consumer: 'chat',
				lane: 'local',
				maxParallel: 1,
				windowLabel: 'main'
			})
		);
		// Not admitted until Rust resolves.
		expect(onAdmitted).not.toHaveBeenCalled();
		expect(fn).not.toHaveBeenCalled();

		admit('main:1');
		await expect(p).resolves.toBe('result');

		expect(onAdmitted).toHaveBeenCalledTimes(1);
		expect(fn).toHaveBeenCalledTimes(1);
		expect(invoke).toHaveBeenCalledWith('inference_release', { reqId: 'main:1' });
	});

	it('releases the slot even when fn throws', async () => {
		const p = withInferenceSlot({ consumer: 'chat' }, async () => {
			throw new Error('boom');
		});
		await tick();
		admit('main:1');
		await expect(p).rejects.toThrow('boom');
		expect(invoke).toHaveBeenCalledWith('inference_release', { reqId: 'main:1' });
	});

	it('assigns monotonic, window-scoped request ids', async () => {
		const a = withInferenceSlot({ consumer: 'chat' }, async () => 'a');
		const b = withInferenceSlot({ consumer: 'shell' }, async () => 'b');
		await tick();
		const reqIds = vi
			.mocked(invoke)
			.mock.calls.filter((c) => c[0] === 'inference_acquire')
			.map((c) => (c[1] as { reqId: string }).reqId);
		expect(reqIds).toEqual(['main:1', 'main:2']);
		admit('main:1');
		admit('main:2');
		await Promise.all([a, b]);
	});

	/// A parallel-capable backend that never reported a slot count stays
	/// unbounded — right for a hosted API, whose concurrency is not ours to
	/// model.
	it('leaves the remote lane unbounded when no slot count is known', async () => {
		mocks.mode = 'remote';
		mocks.allowParallelInference = true;
		const p = withInferenceSlot({ consumer: 'chat' }, async () => 'x');
		await tick();
		expect(invoke).toHaveBeenCalledWith(
			'inference_acquire',
			expect.objectContaining({ lane: 'remote:https://api.example.com', maxParallel: null })
		);
		admit('main:1');
		await p;
	});

	/// A self-hosted server that advertises N slots gets N. Sending unbounded
	/// would let the extra turn queue inside the server, where the app cannot
	/// see it — losing the "waiting" signal exactly when contention starts.
	it('caps the remote lane at the slot count the server advertises', async () => {
		mocks.mode = 'remote';
		mocks.allowParallelInference = true;
		mocks.backendKind = 'llama-toolchest';
		mocks.remoteParallel = 4;
		const p = withInferenceSlot({ consumer: 'chat' }, async () => 'x');
		await tick();
		expect(invoke).toHaveBeenCalledWith(
			'inference_acquire',
			expect.objectContaining({ maxParallel: 4 })
		);
		admit('main:1');
		await p;
	});

	it('routes a turn with a remote backend override onto that provider lane', async () => {
		// Settings stays local; the per-job override picks the lane. The local
		// llama-server lane is untouched, so local chat/shell can run alongside.
		const p = withInferenceSlot(
			{ consumer: { kind: 'job', jobName: 'Audit' }, backend: { baseUrl: 'https://job.host/' } },
			async () => 'x'
		);
		await tick();
		expect(invoke).toHaveBeenCalledWith(
			'inference_acquire',
			expect.objectContaining({ lane: 'remote:https://job.host', maxParallel: 1 })
		);
		admit('main:1');
		await p;
	});
});

describe('inferenceQueue client — abort', () => {
	it('throws AbortError without acquiring when pre-aborted', async () => {
		const ctrl = new AbortController();
		ctrl.abort();
		const fn = vi.fn(async () => 'ran');
		await expect(withInferenceSlot({ consumer: 'chat', signal: ctrl.signal }, fn)).rejects.toThrow(
			/Aborted/
		);
		expect(fn).not.toHaveBeenCalled();
		expect(invoke).not.toHaveBeenCalledWith('inference_acquire', expect.anything());
	});

	it('cancels a queued waiter on abort and throws AbortError', async () => {
		const ctrl = new AbortController();
		const fn = vi.fn(async () => 'ran');
		const p = withInferenceSlot({ consumer: 'chat', signal: ctrl.signal }, fn);
		await tick();

		ctrl.abort();
		await expect(p).rejects.toThrow(/Aborted/);
		expect(invoke).toHaveBeenCalledWith('inference_cancel', { reqId: 'main:1' });
		expect(fn).not.toHaveBeenCalled();
		expect(invoke).toHaveBeenCalledWith('inference_release', { reqId: 'main:1' });
	});
});

describe('inferenceQueue client — heartbeat', () => {
	it('heartbeats on an interval while a slot is held/queued', async () => {
		vi.useFakeTimers();
		try {
			const work = deferred();
			const p = withInferenceSlot({ consumer: 'chat' }, () => work.promise);
			await Promise.resolve();
			await vi.advanceTimersByTimeAsync(HEARTBEAT_INTERVAL_MS + 10);
			expect(invoke).toHaveBeenCalledWith('inference_heartbeat', { reqId: 'main:1' });
			admit('main:1');
			work.resolve();
			await p;
		} finally {
			vi.useRealTimers();
		}
	});
});

describe('inferenceQueue client — snapshot mirror', () => {
	it('reflects the broadcast queue snapshot across windows', async () => {
		// Kick off a turn so the snapshot listener registers.
		const p = withInferenceSlot({ consumer: 'chat' }, async () => 'x');
		await tick();

		expect(mocks.eventHandler).toBeDefined();
		mocks.eventHandler!({
			payload: [
				{ id: 'main:1', lane: 'local', consumer: 'chat', state: 'running', enqueuedAt: 1 },
				{
					id: 'main:2',
					lane: 'remote:https://openrouter.ai/api',
					consumer: { kind: 'job', jobName: 'audit' },
					state: 'running',
					enqueuedAt: 2
				},
				{ id: 'win-2:1', lane: 'local', consumer: 'shell', state: 'waiting', enqueuedAt: 3 }
			]
		});

		expect(getQueueSnapshot()).toHaveLength(3);
		expect(getRunningCount()).toBe(2);
		expect(getRunningCount('local')).toBe(1);
		expect(getRunningCount('remote:https://openrouter.ai/api')).toBe(1);

		admit('main:1');
		await p;
	});
});

describe('inferenceQueue client — lane concurrency', () => {
	it('is 1 on the local lane, whatever the parallel setting says', () => {
		mocks.allowParallelInference = true;
		expect(laneConcurrency()).toBe(1);
	});

	it('is unknown (null) on a parallel remote lane with no slot count', () => {
		mocks.mode = 'remote';
		mocks.allowParallelInference = true;
		expect(laneConcurrency()).toBeNull();
	});

	it('is 1 on a remote lane without parallel inference', () => {
		mocks.mode = 'remote';
		expect(laneConcurrency()).toBe(1);
	});
});

describe('inferenceQueue client — lane per model', () => {
	const url = 'https://api.example.com';

	it("gives each toolchest model its own lane when the probe reported the model's slots", () => {
		mocks.mode = 'remote';
		mocks.backendKind = 'llama-toolchest';
		mocks.remoteParallel = 1;
		mocks.remoteModelId = 'model-a';
		const other = { baseUrl: url, modelId: 'model-b', discovered: { parallel: 2 } };
		expect(laneKey()).toBe(`remote:${url}#model-a`);
		expect(laneKey(other)).toBe(`remote:${url}#model-b`);
		// Each instance has its own slot count, not the Settings toggle's.
		expect(laneConcurrency()).toBe(1);
		expect(laneConcurrency(other)).toBe(2);
	});

	it('keeps one lane per URL when no slot count is known', () => {
		mocks.mode = 'remote';
		mocks.remoteModelId = 'model-a';
		expect(laneKey()).toBe(`remote:${url}`);
		expect(laneKey({ baseUrl: url, modelId: 'model-b' })).toBe(`remote:${url}`);
	});

	it('puts two overrides for one model on one lane', () => {
		const a = { baseUrl: url, modelId: 'm', discovered: { parallel: 2 } };
		const b = { baseUrl: `${url}/`, modelId: 'm', discovered: { parallel: 2 } };
		expect(laneKey(a)).toBe(laneKey(b));
	});

	it('ignores a slot count on an OpenRouter override', () => {
		const o = { baseUrl: 'https://openrouter.ai/api', modelId: 'x', discovered: { parallel: 2 } };
		expect(laneKey(o)).toBe('remote:https://openrouter.ai/api');
	});
});

describe('inferenceQueue client — slot lender', () => {
	function acquires() {
		return vi.mocked(invoke).mock.calls.filter(([cmd]) => cmd === 'inference_acquire');
	}

	it("runs one child at a time on the parent's slot, without a ticket", async () => {
		const lend = createSlotLender({});
		expect(await lend(async () => 'a')).toBe('a');
		expect(await lend(async () => 'b')).toBe('b');
		expect(acquires()).toHaveLength(0);
	});

	it('queues a concurrent child for a slot of its own', async () => {
		mocks.mode = 'remote';
		mocks.allowParallelInference = true;
		const lend = createSlotLender({});
		const first = deferred<string>();
		const p1 = lend(() => first.promise);
		const p2 = lend(async () => 'second');
		await tick();

		expect(acquires()).toHaveLength(1);
		expect(acquires()[0][1]).toMatchObject({ consumer: 'subagent' });
		admit('main:1');
		expect(await p2).toBe('second');

		first.resolve('first');
		expect(await p1).toBe('first');
		expect(acquires()).toHaveLength(1);
	});

	it('gives a queued child its own slot to give back, and the borrower none', async () => {
		mocks.mode = 'remote';
		mocks.allowParallelInference = true;
		const lend = createSlotLender({});
		const first = deferred<string>();
		let borrowed: unknown = 'unset';
		let queuedHeld: boolean | undefined;
		const p1 = lend((slot) => {
			borrowed = slot;
			return first.promise;
		});
		const p2 = lend(async (slot) => {
			queuedHeld = slot?.held;
			return 'second';
		});
		await tick();
		admit('main:1');
		await p2;
		expect(borrowed).toBeUndefined();
		expect(queuedHeld).toBe(true);
		first.resolve('first');
		await p1;
	});

	it('says when a borrower holds a slot: at once when it borrows, on admission when it queues', async () => {
		mocks.mode = 'remote';
		mocks.allowParallelInference = true;
		const lend = createSlotLender({});
		const first = deferred<string>();
		const admitted: string[] = [];
		const p1 = lend(() => first.promise, { onAdmitted: () => admitted.push('first') });
		const p2 = lend(async () => 'second', { onAdmitted: () => admitted.push('second') });
		await tick();
		expect(admitted).toEqual(['first']);
		admit('main:1');
		expect(await p2).toBe('second');
		expect(admitted).toEqual(['first', 'second']);
		first.resolve('first');
		await p1;
	});

	it('lends the slot again once the borrower is done', async () => {
		const lend = createSlotLender({});
		await lend(async () => 'a').catch(() => {});
		await expect(lend(async () => Promise.reject(new Error('boom')))).rejects.toThrow('boom');
		expect(await lend(async () => 'c')).toBe('c');
		expect(acquires()).toHaveLength(0);
	});
});
