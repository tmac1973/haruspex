import { describe, it, expect, vi, beforeEach } from 'vitest';

const mocks = vi.hoisted(() => ({
	state: { status: 'stopped', localStatus: 'stopped' } as Record<string, unknown>,
	running: false,
	start: vi.fn(async (): Promise<string | null> => '/models/Qwen3.5-9B-Q4_K_M.gguf'),
	stop: vi.fn(async () => {}),
	mode: 'local'
}));
vi.mock('#lib/stores/llamaServer.svelte.ts', () => ({
	getServerState: () => mocks.state,
	localServerRunning: () => mocks.running,
	startActiveModel: mocks.start,
	stopServerNow: mocks.stop
}));
vi.mock('#lib/stores/settings.ts', async (importOriginal) =>
	(await import('#lib/testing/settings.ts')).mockSettingsModule(importOriginal, {
		settings: () => ({ inferenceBackend: { mode: mocks.mode } })
	})
);
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));

import { invoke } from '@tauri-apps/api/core';
import { invokeRouter } from '#lib/testing/invoke.ts';
import { dispatchServers } from './servers.ts';

beforeEach(() => {
	mocks.state = { status: 'stopped', localStatus: 'stopped' };
	mocks.running = false;
	mocks.mode = 'local';
	mocks.start.mockClear();
	mocks.stop.mockClear();
	vi.mocked(invoke).mockReset();
});

describe('the local model server', () => {
	it('says how it is, with the model by file name', async () => {
		mocks.state = {
			status: 'remote',
			localStatus: 'ready',
			localModelPath: '/home/u/.local/share/m/Qwen3.6-35B.gguf'
		};
		mocks.mode = 'remote';
		expect(await dispatchServers({ type: 'inference.server' })).toEqual({
			mode: 'remote',
			status: 'ready',
			model: 'Qwen3.6-35B.gguf',
			error: null
		});
	});

	it("reads remote mode with no sidecar report as stopped, not 'remote'", async () => {
		mocks.state = { status: 'remote' };
		expect(await dispatchServers({ type: 'inference.server' })).toMatchObject({
			status: 'stopped',
			model: null
		});
	});

	it('starts the active model in Local mode only', async () => {
		expect(await dispatchServers({ type: 'inference.start' })).toEqual({
			starting: true,
			model: 'Qwen3.5-9B-Q4_K_M.gguf'
		});
		mocks.mode = 'remote';
		await expect(dispatchServers({ type: 'inference.start' })).rejects.toThrow(
			'patch inferenceBackend.mode to "local" first'
		);
		expect(mocks.start).toHaveBeenCalledTimes(1);
	});

	it('says when there is no model to start', async () => {
		mocks.start.mockResolvedValueOnce(null);
		await expect(dispatchServers({ type: 'inference.start' })).rejects.toThrow(
			'no local model is installed'
		);
	});

	it('stops it in any mode, saying whether it was running', async () => {
		mocks.mode = 'remote';
		mocks.running = true;
		expect(await dispatchServers({ type: 'inference.stop' })).toEqual({ stopped: true });
		mocks.running = false;
		expect(await dispatchServers({ type: 'inference.stop' })).toEqual({ stopped: false });
		expect(mocks.stop).toHaveBeenCalledTimes(2);
	});
});

describe('the bundled image engine', () => {
	it('stops it, saying whether it was running', async () => {
		let status = 'Ready';
		vi.mocked(invoke).mockImplementation(
			invokeRouter(
				{
					image_engine_status: () => ({
						status: { type: status },
						model: 'qwen21',
						available: true
					}),
					image_engine_stop: () => {
						status = 'Stopped';
					}
				},
				true
			)
		);
		expect(await dispatchServers({ type: 'imageEngine.stop' })).toEqual({ stopped: true });
		expect(await dispatchServers({ type: 'imageEngine.stop' })).toEqual({ stopped: false });
		expect(invoke).toHaveBeenCalledWith('image_engine_stop');
	});
});
