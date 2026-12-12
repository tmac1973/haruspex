import { invoke } from '@tauri-apps/api/core';
import { describe, it, expect, vi, beforeEach } from 'vitest';
import { invokeCalls, invokeRouter } from '#lib/testing/invoke.ts';
import type { SidecarStatus } from '#lib/ipc/gen/SidecarStatus.ts';

const tauri = vi.hoisted(() => ({
	listeners: new Map<string, (event: { payload: unknown }) => void>()
}));

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore()
);
vi.mock('@tauri-apps/api/event', () => ({
	listen: vi.fn(async (name: string, handler: (event: { payload: unknown }) => void) => {
		tauri.listeners.set(name, handler);
		return () => tauri.listeners.delete(name);
	})
}));

// How many inference turns are running anywhere — what decides whether a
// restart has to wait.
const queue = vi.hoisted(() => ({ running: 0 }));
vi.mock('#lib/agent/inferenceQueue.svelte.ts', () => ({
	getRunningCount: () => queue.running
}));

// The store is module-level $state — re-import fresh per test so a pending
// restart or a remote label can't leak between tests.
async function freshStore() {
	return import('#lib/stores/llamaServer.svelte.ts');
}

function emitStatus(payload: SidecarStatus): void {
	const handler = tauri.listeners.get('server-status-changed');
	if (!handler) throw new Error('status listener not attached');
	handler({ payload });
}

/** The (model, context) pairs the sidecar was started with, in order. */
function starts(): [unknown, unknown][] {
	return invokeCalls(vi.mocked(invoke), 'start_server').map((a) => [a?.modelPath, a?.ctxSize]);
}

beforeEach(() => {
	vi.resetModules();
	vi.mocked(invoke).mockReset();
	vi.mocked(invoke).mockImplementation(invokeRouter({}));
	tauri.listeners.clear();
	queue.running = 0;
});

describe('starting and stopping', () => {
	it('startServer shows "starting" and launches the given model', async () => {
		const { startServer, getServerState } = await freshStore();
		await startServer('/models/a.gguf', 8192);
		expect(getServerState().status).toBe('starting');
		expect(starts()).toEqual([['/models/a.gguf', 8192]]);
	});

	it('startServer shows the error when the launch fails', async () => {
		vi.mocked(invoke).mockImplementation(
			invokeRouter({
				start_server: () => {
					throw 'model file not found';
				}
			})
		);
		const { startServer, getServerState } = await freshStore();
		await startServer('/models/missing.gguf');
		expect(getServerState().status).toBe('error');
		expect(getServerState().errorMessage).toBe('model file not found');
	});

	it('startServer clears the CPU-fallback banner straight away', async () => {
		const { initServerStore, startServer, getServerState } = await freshStore();
		await initServerStore();
		tauri.listeners.get('gpu-fallback-active')!({ payload: { reason: 'out of VRAM' } });
		expect(getServerState().cpuFallback).toEqual({ reason: 'out of VRAM' });

		await startServer('/models/a.gguf');
		expect(getServerState().cpuFallback).toBeUndefined();
	});

	it('stopServer shows "stopped" once the sidecar stops', async () => {
		const { startServer, stopServer, getServerState } = await freshStore();
		await startServer('/models/a.gguf');
		await stopServer();
		expect(getServerState().status).toBe('stopped');
	});

	it('stopServer keeps the status and records the error when stopping fails', async () => {
		vi.mocked(invoke).mockImplementation(
			invokeRouter({
				stop_server: () => {
					throw 'still busy';
				}
			})
		);
		const { startServer, stopServer, getServerState } = await freshStore();
		await startServer('/models/a.gguf');
		await stopServer();
		expect(getServerState().status).toBe('starting');
		expect(getServerState().errorMessage).toBe('still busy');
	});

	it('startActiveModel starts the active model, and says when there is none', async () => {
		vi.mocked(invoke).mockImplementation(
			invokeRouter({ get_active_model_path: '/models/b.gguf' }, undefined)
		);
		const { startActiveModel } = await freshStore();
		expect(await startActiveModel()).toBe('/models/b.gguf');
		await vi.waitFor(() => expect(starts()).toEqual([['/models/b.gguf', expect.any(Number)]]));
		vi.mocked(invoke).mockImplementation(invokeRouter({ get_active_model_path: null }, undefined));
		expect(await startActiveModel()).toBeNull();
	});

	it('getServerLogs returns the server log lines', async () => {
		vi.mocked(invoke).mockImplementation(invokeRouter({ get_server_logs: ['line 1', 'line 2'] }));
		const { getServerLogs } = await freshStore();
		expect(await getServerLogs()).toEqual(['line 1', 'line 2']);
	});

	it('getServerLogs returns empty array on error', async () => {
		vi.mocked(invoke).mockImplementation(
			invokeRouter({
				get_server_logs: () => {
					throw new Error('not available');
				}
			})
		);
		const { getServerLogs } = await freshStore();
		expect(await getServerLogs()).toEqual([]);
	});
});

describe('status events', () => {
	it('initServerStore picks up the status the server already has', async () => {
		vi.mocked(invoke).mockImplementation(invokeRouter({ get_server_status: { type: 'Ready' } }));
		const { initServerStore, getServerState } = await freshStore();
		await initServerStore();
		expect(getServerState().status).toBe('ready');
	});

	it('in a browser on a remote backend, still follows the local server', async () => {
		// Settings → Inference can switch to Local and start the server from a
		// browser; with no poll running, its badge stayed on "Starting".
		const { __setTransportRuntimeForTest } = await import('#lib/ipc/transport.ts');
		const { updateSettings, getSettings } = await import('#lib/stores/settings.ts');
		updateSettings({
			inferenceBackend: {
				...getSettings().inferenceBackend,
				mode: 'remote',
				remoteBaseUrl: 'http://box:3000'
			}
		});
		const fetch = vi.fn(async () => Response.json({ type: 'Ready' }));
		vi.stubGlobal('fetch', fetch);
		__setTransportRuntimeForTest('browser');
		try {
			const { initServerStore, getServerState } = await freshStore();
			await initServerStore();
			expect(getServerState().status).toBe('remote');
			expect(getServerState().localStatus).toBe('ready');
			expect(fetch).toHaveBeenCalledWith('/api/v1/rpc/get_server_status', expect.anything());
		} finally {
			__setTransportRuntimeForTest(null);
			vi.unstubAllGlobals();
		}
	});

	it('initServerStore leaves the status alone when the server cannot be asked', async () => {
		vi.mocked(invoke).mockImplementation(
			invokeRouter({
				get_server_status: () => {
					throw 'not ready';
				}
			})
		);
		const { initServerStore, getServerState } = await freshStore();
		await initServerStore();
		expect(getServerState().status).toBe('stopped');
	});

	it('follows each lifecycle event the server sends', async () => {
		const { initServerStore, getServerState } = await freshStore();
		await initServerStore();

		emitStatus({ type: 'Starting' });
		expect(getServerState().status).toBe('starting');
		emitStatus({ type: 'Ready' });
		expect(getServerState().status).toBe('ready');
		emitStatus({ type: 'Stopped' });
		expect(getServerState().status).toBe('stopped');
	});

	it('shows the message of an Error event and clears it on the next event', async () => {
		const { initServerStore, getServerState } = await freshStore();
		await initServerStore();

		emitStatus({ type: 'Error', message: 'out of memory' });
		expect(getServerState()).toMatchObject({ status: 'error', errorMessage: 'out of memory' });

		emitStatus({ type: 'Starting' });
		expect(getServerState().status).toBe('starting');
		expect(getServerState().errorMessage).toBeUndefined();
	});

	it('keeps the remote badge when the idle local server reports Stopped', async () => {
		const { initServerStore, enterRemoteMode, getServerState } = await freshStore();
		await initServerStore();
		enterRemoteMode('http://gpu-box:8080/v1', 'qwen');

		emitStatus({ type: 'Stopped' });
		expect(getServerState().status).toBe('remote');
	});

	it('keeps the remote badge when something starts the local server', async () => {
		const { initServerStore, enterRemoteMode, exitRemoteMode, getServerState } = await freshStore();
		await initServerStore();
		enterRemoteMode('http://gpu-box:8080/v1', 'qwen');

		emitStatus({ type: 'Starting' });
		emitStatus({ type: 'Ready' });
		expect(getServerState().status).toBe('remote');
		expect(getServerState().localStatus).toBe('ready');

		// Leaving remote mode shows the sidecar as it is: running.
		exitRemoteMode();
		expect(getServerState().status).toBe('ready');
	});

	it('startServer in remote mode leaves the badge on remote', async () => {
		const { enterRemoteMode, startServer, getServerState } = await freshStore();
		enterRemoteMode('http://gpu-box:8080/v1', 'qwen');
		await startServer('/models/a.gguf', 8192);
		expect(getServerState().status).toBe('remote');
		expect(getServerState().localStatus).toBe('starting');
		expect(getServerState().localModelPath).toBe('/models/a.gguf');
	});

	it('initServerStore attaches its listeners only once', async () => {
		const { initServerStore, getServerState } = await freshStore();
		await initServerStore();
		tauri.listeners.clear();
		vi.mocked(invoke).mockImplementation(invokeRouter({ get_server_status: { type: 'Ready' } }));

		await initServerStore();
		expect(tauri.listeners.size).toBe(0);
		expect(getServerState().status).toBe('stopped');
	});
});

describe('restartServerWhenIdle', () => {
	it('restarts straight away when no inference is running', async () => {
		const { restartServerWhenIdle, getPendingRestart, getServerState } = await freshStore();
		await expect(restartServerWhenIdle('/models/b.gguf', 16384, 'model')).resolves.toBe(true);
		expect(starts()).toEqual([['/models/b.gguf', 16384]]);
		expect(getServerState().status).toBe('starting');
		expect(getPendingRestart()).toBeNull();
	});

	it('queues the restart while a turn is running instead of interrupting it', async () => {
		queue.running = 1;
		const { restartServerWhenIdle, getPendingRestart } = await freshStore();
		await expect(restartServerWhenIdle('/models/b.gguf', 16384, 'context')).resolves.toBe(false);
		expect(starts()).toEqual([]);
		expect(invokeCalls(vi.mocked(invoke), 'stop_server')).toEqual([]);
		expect(getPendingRestart()).toEqual({
			modelPath: '/models/b.gguf',
			ctxSize: 16384,
			reason: 'context'
		});
	});

	it('a later request while busy replaces the queued one', async () => {
		queue.running = 1;
		const { restartServerWhenIdle, getPendingRestart } = await freshStore();
		await restartServerWhenIdle('/models/b.gguf', 8192, 'model');
		await restartServerWhenIdle('/models/c.gguf', 4096, 'parallel');
		expect(getPendingRestart()).toEqual({
			modelPath: '/models/c.gguf',
			ctxSize: 4096,
			reason: 'parallel'
		});
	});

	it('an immediate restart drops a restart queued earlier', async () => {
		queue.running = 1;
		const { restartServerWhenIdle, maybeFlushPendingRestart, getPendingRestart } =
			await freshStore();
		await restartServerWhenIdle('/models/old.gguf', 8192, 'model');

		queue.running = 0;
		await restartServerWhenIdle('/models/new.gguf', 8192, 'model');
		await maybeFlushPendingRestart();

		expect(getPendingRestart()).toBeNull();
		expect(starts()).toEqual([['/models/new.gguf', 8192]]);
	});

	it('cancelPendingRestart forgets the queued restart', async () => {
		queue.running = 1;
		const { restartServerWhenIdle, cancelPendingRestart, maybeFlushPendingRestart } =
			await freshStore();
		await restartServerWhenIdle('/models/b.gguf', 8192, 'model');
		cancelPendingRestart();

		queue.running = 0;
		await maybeFlushPendingRestart();
		expect(starts()).toEqual([]);
	});
});

describe('maybeFlushPendingRestart', () => {
	it('does nothing when no restart is queued', async () => {
		const { maybeFlushPendingRestart, getServerState } = await freshStore();
		await maybeFlushPendingRestart();
		expect(starts()).toEqual([]);
		expect(getServerState().status).toBe('stopped');
	});

	it('keeps waiting while inference is still running', async () => {
		queue.running = 2;
		const { restartServerWhenIdle, maybeFlushPendingRestart, getPendingRestart } =
			await freshStore();
		await restartServerWhenIdle('/models/b.gguf', 8192, 'model');

		queue.running = 1;
		await maybeFlushPendingRestart();
		expect(starts()).toEqual([]);
		expect(getPendingRestart()).not.toBeNull();
	});

	it('runs the queued restart once inference goes idle', async () => {
		queue.running = 1;
		const { restartServerWhenIdle, maybeFlushPendingRestart, getPendingRestart } =
			await freshStore();
		await restartServerWhenIdle('/models/b.gguf', 8192, 'model');

		queue.running = 0;
		await maybeFlushPendingRestart();
		expect(starts()).toEqual([['/models/b.gguf', 8192]]);
		expect(getPendingRestart()).toBeNull();
	});

	it('starts the server once even when the layout re-fires during a flush', async () => {
		let finishStop!: () => void;
		vi.mocked(invoke).mockImplementation(
			invokeRouter({ stop_server: () => new Promise<void>((r) => (finishStop = r)) })
		);
		queue.running = 1;
		const { restartServerWhenIdle, maybeFlushPendingRestart } = await freshStore();
		await restartServerWhenIdle('/models/b.gguf', 8192, 'model');

		queue.running = 0;
		const first = maybeFlushPendingRestart();
		const second = maybeFlushPendingRestart();
		finishStop();
		await Promise.all([first, second]);
		expect(starts()).toEqual([['/models/b.gguf', 8192]]);
	});

	it('holds a restart queued mid-flush until that flush finishes, then runs it', async () => {
		let finishStop!: () => void;
		vi.mocked(invoke).mockImplementation(
			invokeRouter({ stop_server: () => new Promise<void>((r) => (finishStop = r)) })
		);
		queue.running = 1;
		const { restartServerWhenIdle, maybeFlushPendingRestart, getPendingRestart } =
			await freshStore();
		await restartServerWhenIdle('/models/b.gguf', 8192, 'model');

		queue.running = 0;
		const first = maybeFlushPendingRestart();

		// A new turn starts and the user changes the context size meanwhile.
		queue.running = 1;
		await restartServerWhenIdle('/models/b.gguf', 4096, 'context');
		queue.running = 0;
		await maybeFlushPendingRestart();
		expect(getPendingRestart()).toMatchObject({ ctxSize: 4096 });

		finishStop();
		await first;
		expect(starts()).toEqual([['/models/b.gguf', 8192]]);

		vi.mocked(invoke).mockImplementation(invokeRouter({}));
		await maybeFlushPendingRestart();
		expect(starts()).toEqual([
			['/models/b.gguf', 8192],
			['/models/b.gguf', 4096]
		]);
		expect(getPendingRestart()).toBeNull();
	});

	it('can flush again after a flush whose start failed', async () => {
		vi.mocked(invoke).mockImplementation(
			invokeRouter({
				start_server: () => {
					throw 'boom';
				}
			})
		);
		queue.running = 1;
		const { restartServerWhenIdle, maybeFlushPendingRestart, getServerState } = await freshStore();
		await restartServerWhenIdle('/models/b.gguf', 8192, 'model');
		queue.running = 0;
		await maybeFlushPendingRestart();
		expect(getServerState().status).toBe('error');

		vi.mocked(invoke).mockImplementation(invokeRouter({}));
		queue.running = 1;
		await restartServerWhenIdle('/models/c.gguf', 8192, 'model');
		queue.running = 0;
		await maybeFlushPendingRestart();
		expect(starts().at(-1)).toEqual(['/models/c.gguf', 8192]);
		expect(getServerState().status).toBe('starting');
	});
});

describe('remote mode label', () => {
	it.each([
		['http://gpu-box:8080/v1', 'qwen3-32b', 'qwen3-32b @ gpu-box:8080'],
		['https://api.example.com/v1', 'llama', 'llama @ api.example.com'],
		['http://gpu-box:8080/v1', '  ', 'gpu-box:8080'],
		['http://gpu-box:8080/v1', ' qwen ', 'qwen @ gpu-box:8080'],
		['not a url', 'qwen', 'qwen @ not a url'],
		['', 'qwen', 'qwen'],
		['', '', ''],
		['https://openrouter.ai/api/v1', 'anthropic/claude', 'anthropic/claude @ OpenRouter (cloud)'],
		['https://openrouter.ai/api/v1', '', 'OpenRouter (cloud)']
	])('%j with model %j reads %j', async (baseUrl, modelId, label) => {
		const { enterRemoteMode, getServerState } = await freshStore();
		enterRemoteMode(baseUrl, modelId);
		expect(getServerState().status).toBe('remote');
		expect(getServerState().remoteLabel).toBe(label);
	});

	it('does not call a look-alike host OpenRouter', async () => {
		const { enterRemoteMode, getServerState } = await freshStore();
		enterRemoteMode('https://openrouter.ai.evil.example/v1', 'm');
		expect(getServerState().remoteLabel).toBe('m @ openrouter.ai.evil.example');
	});

	it('exitRemoteMode clears the label and returns to stopped', async () => {
		const { enterRemoteMode, exitRemoteMode, getServerState } = await freshStore();
		enterRemoteMode('http://gpu-box:8080/v1', 'qwen');
		exitRemoteMode();
		expect(getServerState().status).toBe('stopped');
		expect(getServerState().remoteLabel).toBeUndefined();
	});
});

describe('syncBackendMode', () => {
	const remote = {
		mode: 'remote',
		remoteBaseUrl: 'http://gpu-box:8080',
		remoteModelId: 'qwen'
	} as const;

	it('enters remote mode when Settings changed without the Settings page', async () => {
		const { syncBackendMode, getServerState } = await freshStore();
		syncBackendMode(remote);
		expect(getServerState().status).toBe('remote');
		expect(getServerState().remoteLabel).toBe('qwen @ gpu-box:8080');
	});

	it('leaves remote mode for local, or for remote with no server URL', async () => {
		const { syncBackendMode, getServerState } = await freshStore();
		syncBackendMode(remote);
		syncBackendMode({ ...remote, mode: 'local' });
		expect(getServerState().status).toBe('stopped');
		syncBackendMode(remote);
		syncBackendMode({ ...remote, remoteBaseUrl: '  ' });
		expect(getServerState().status).toBe('stopped');
	});

	it('stops a running local server on entering remote mode, as the Settings page does', async () => {
		const { startServer, syncBackendMode, getServerState } = await freshStore();
		await startServer('/models/a.gguf');
		syncBackendMode(remote);
		expect(getServerState().status).toBe('remote');
		await vi.waitFor(() => expect(invokeCalls(vi.mocked(invoke), 'stop_server')).toHaveLength(1));
		await vi.waitFor(() => expect(getServerState().localStatus).toBe('stopped'));
		// Already remote, and nothing running: nothing more to stop.
		syncBackendMode({ ...remote, remoteModelId: 'other' });
		expect(invokeCalls(vi.mocked(invoke), 'stop_server')).toHaveLength(1);
	});

	it('stops nothing when no local server runs', async () => {
		const { syncBackendMode } = await freshStore();
		syncBackendMode(remote);
		expect(invokeCalls(vi.mocked(invoke), 'stop_server')).toEqual([]);
	});

	it('keeps a found problem while the server and model stay the same', async () => {
		const { syncBackendMode, setRemoteProblem, getServerState } = await freshStore();
		syncBackendMode(remote);
		setRemoteProblem('http://gpu-box:8080', 'qwen', { kind: 'missing', modelId: 'qwen' });
		syncBackendMode(remote);
		expect(getServerState().remoteProblem).toBeDefined();
		syncBackendMode({ ...remote, remoteModelId: 'other' });
		expect(getServerState().remoteLabel).toBe('other @ gpu-box:8080');
		expect(getServerState().remoteProblem).toBeUndefined();
	});
});

describe('remote model problem', () => {
	const missing = { kind: 'missing', modelId: 'qwen' } as const;

	it('is recorded for the server and model the badge shows', async () => {
		const { enterRemoteMode, setRemoteProblem, getServerState } = await freshStore();
		enterRemoteMode('http://gpu-box:8080', 'qwen');
		expect(setRemoteProblem('http://gpu-box:8080', 'qwen', missing)).toBe(true);
		expect(getServerState().remoteProblem).toEqual(missing);
	});

	it('is dropped when Settings → Inference moved on while the check ran', async () => {
		const { enterRemoteMode, setRemoteProblem, getServerState } = await freshStore();
		enterRemoteMode('http://gpu-box:8080', 'other');
		expect(setRemoteProblem('http://gpu-box:8080', 'qwen', missing)).toBe(false);
		expect(getServerState().remoteProblem).toBeUndefined();
	});

	it('is dropped outside remote mode', async () => {
		const { setRemoteProblem, getServerState } = await freshStore();
		expect(setRemoteProblem('http://gpu-box:8080', 'qwen', missing)).toBe(false);
		expect(getServerState().remoteProblem).toBeUndefined();
	});

	it('is cleared by picking a model again or leaving remote mode', async () => {
		const { enterRemoteMode, exitRemoteMode, setRemoteProblem, getServerState } =
			await freshStore();
		enterRemoteMode('http://gpu-box:8080', 'qwen');
		setRemoteProblem('http://gpu-box:8080', 'qwen', missing);
		enterRemoteMode('http://gpu-box:8080', 'qwen');
		expect(getServerState().remoteProblem).toBeUndefined();
		setRemoteProblem('http://gpu-box:8080', 'qwen', missing);
		exitRemoteMode();
		expect(getServerState().remoteProblem).toBeUndefined();
	});
});

describe('in a browser on Remote control', () => {
	/** The store as a browser loads it, with `fetch` answering RPC calls. */
	async function browserStore(answers: Record<string, unknown>) {
		const transport = await import('#lib/ipc/transport.ts');
		transport.__setTransportRuntimeForTest('browser');
		const calls: [string, unknown][] = [];
		vi.stubGlobal(
			'fetch',
			vi.fn(async (url: string, init: { body?: string }) => {
				const cmd = decodeURIComponent(url.split('/').pop() ?? '');
				calls.push([cmd, init.body ? JSON.parse(init.body) : null]);
				return new Response(JSON.stringify(answers[cmd] ?? null), { status: 200 });
			})
		);
		return { store: await freshStore(), calls, transport };
	}

	it('leaves the server to the window for a settings change, and starts nothing here', async () => {
		const { store, calls, transport } = await browserStore({});
		try {
			await store.startServer('/models/a.gguf', 8192);
			await store.stopServer();
			expect(await store.restartServerWhenIdle('/models/a.gguf', 8192, 'context')).toBe(true);
			expect(calls).toEqual([]);
			expect(vi.mocked(invoke)).not.toHaveBeenCalled();
		} finally {
			transport.__setTransportRuntimeForTest(null);
			vi.unstubAllGlobals();
		}
	});

	it('Restart and Stop ask the host, and the status is read through it', async () => {
		const { store, calls, transport } = await browserStore({
			llama_server_action: '/models/a.gguf',
			get_server_status: { type: 'Ready' }
		});
		try {
			expect(await store.startActiveModel()).toBe('/models/a.gguf');
			await store.stopServerNow();
			expect(calls).toEqual([
				['llama_server_action', { action: 'restart' }],
				['llama_server_action', { action: 'stop' }]
			]);
			await store.initServerStore();
			expect(calls.at(-1)?.[0]).toBe('get_server_status');
			expect(store.getServerState().localStatus).toBe('ready');
		} finally {
			transport.__setTransportRuntimeForTest(null);
			vi.unstubAllGlobals();
		}
	});
});
