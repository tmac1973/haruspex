import { describe, it, expect, vi, afterEach } from 'vitest';

const tauri = vi.hoisted(() => ({
	handler: null as ((e: { payload: unknown }) => void) | null
}));
vi.mock('@tauri-apps/api/event', () => ({
	listen: vi.fn(async (_name: string, handler: (e: { payload: unknown }) => void) => {
		tauri.handler = handler;
		return () => (tauri.handler = null);
	})
}));

import { listen } from '@tauri-apps/api/event';
import { __setTransportRuntimeForTest } from '#lib/ipc/transport.ts';
import { __emitCoreEventForTest } from '#lib/stores/coreEventBridge.svelte.ts';
import { downloadProxyArg, listenDownloadProgress } from '#lib/models/progress.ts';

afterEach(() => __setTransportRuntimeForTest(null));

describe('download progress', () => {
	it('the window hears the Tauri event', async () => {
		const seen: unknown[] = [];
		const stop = await listenDownloadProgress((p) => seen.push(p));
		expect(listen).toHaveBeenCalledWith('download-progress', expect.any(Function));
		const p = { downloaded: 5, total: 10, speed_bps: 2, stage: 'Downloading model' };
		tauri.handler?.({ payload: p });
		expect(seen).toEqual([p]);
		stop();
	});

	it('a browser reads it from core’s event stream, stage and speed included', async () => {
		__setTransportRuntimeForTest('browser');
		const seen: unknown[] = [];
		const stop = await listenDownloadProgress((p) => seen.push(p));
		__emitCoreEventForTest({
			type: 'downloadProgress',
			id: 'llm:qwen',
			downloaded_bytes: 50,
			total_bytes: 200,
			percent: 25,
			file: null,
			speed_bps: 7,
			stage: 'Downloading vision projector'
		});
		__emitCoreEventForTest({ type: 'memoryChanged' });
		stop();
		__emitCoreEventForTest({
			type: 'downloadProgress',
			id: 'llm:qwen',
			downloaded_bytes: 60,
			total_bytes: 200,
			percent: 30,
			file: null,
			speed_bps: 7,
			stage: ''
		});
		expect(seen).toEqual([
			{ downloaded: 50, total: 200, speed_bps: 7, stage: 'Downloading vision projector' }
		]);
	});

	it('a browser sends no proxy: the host uses the stored one', () => {
		expect(downloadProxyArg()).toHaveProperty('proxy');
		__setTransportRuntimeForTest('browser');
		expect(downloadProxyArg()).toEqual({});
	});
});
