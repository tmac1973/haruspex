import { describe, it, expect, vi, beforeEach } from 'vitest';
import { invoke } from '@tauri-apps/api/core';

/** The app's path: every call goes through Rust (`src-tauri/crates/haruspex-services/src/comfy.rs`). */

import * as api from './client';
import { FakeChannel, allInvokeArgs, invokeArgs, invokeRouter } from '#lib/testing/invoke.ts';

const cfg = { baseUrl: 'http://box:8188', apiKey: 'sekrit' };

beforeEach(() => {
	vi.mocked(invoke).mockReset();
	FakeChannel.made.length = 0;
});

describe('requests through Rust', () => {
	it('sends the call with its key, body and a cancel id; nothing goes through fetch', async () => {
		const fetchSpy = vi.spyOn(globalThis, 'fetch');
		vi.mocked(invoke).mockResolvedValue({ prompt_id: 'p1' });
		expect(await api.submit(cfg, {}, 'cid')).toBe('p1');
		expect(vi.mocked(invoke).mock.calls[0][0]).toBe('comfy_json');
		const args = invokeArgs<{ call: { id: string } }>(vi.mocked(invoke), 'comfy_json');
		expect(args.call).toMatchObject({
			base_url: 'http://box:8188',
			api_key: 'sekrit',
			method: 'POST',
			path: '/prompt',
			body: { prompt: {}, client_id: 'cid' }
		});
		expect(args.call.id).toMatch(/^comfy-/);
		expect(fetchSpy).not.toHaveBeenCalled();
	});

	it('maps each Rust error onto the kind callers branch on', async () => {
		vi.mocked(invoke).mockRejectedValueOnce({ kind: 'unreachable', message: 'Could not reach it' });
		await expect(api.systemStats(cfg)).rejects.toMatchObject({
			kind: 'unreachable',
			message: 'Could not reach it'
		});
		vi.mocked(invoke).mockRejectedValueOnce({ kind: 'timeout', message: 'late' });
		await expect(api.systemStats(cfg)).rejects.toMatchObject({ kind: 'timeout' });
		vi.mocked(invoke).mockRejectedValueOnce({ kind: 'rejected', status: 400, body: 'bad graph' });
		await expect(api.systemStats(cfg)).rejects.toMatchObject({
			kind: 'rejected',
			status: 400,
			body: 'bad graph'
		});
	});

	it('cancels the Rust call when the caller aborts', async () => {
		const c = new AbortController();
		let reject: (e: unknown) => void = () => {};
		vi.mocked(invoke).mockImplementation(
			invokeRouter({ comfy_json: () => new Promise((_, r) => (reject = r)) }, undefined)
		);
		const pending = api.history(cfg, 'p1', '9', c.signal);
		c.abort();
		expect(invokeArgs<{ id: string }>(vi.mocked(invoke), 'comfy_cancel').id).toBe(
			allInvokeArgs<{ call: { id: string } }>(vi.mocked(invoke))[0].call.id
		);
		reject({ kind: 'cancelled' });
		await expect(pending).rejects.toMatchObject({ kind: 'cancelled' });
	});

	it('fetches image bytes as bytes', async () => {
		vi.mocked(invoke).mockResolvedValue(new Uint8Array([7, 8]).buffer);
		const bytes = await api.view(cfg, { filename: 'a.png', subfolder: '', type: 'output' });
		expect(vi.mocked(invoke).mock.calls[0][0]).toBe('comfy_bytes');
		expect(Array.from(bytes)).toEqual([7, 8]);
	});
});

describe('the progress socket through Rust', () => {
	it('opens with the key (Rust sends it as a header) and forwards progress', async () => {
		vi.mocked(invoke).mockResolvedValue(undefined);
		const seen: unknown[] = [];
		const close = api.subscribe(
			cfg,
			'cid',
			(p) => seen.push(p),
			() => {}
		);
		expect(vi.mocked(invoke).mock.calls[0][0]).toBe('comfy_subscribe');
		const args = invokeArgs<{ id: string }>(vi.mocked(invoke), 'comfy_subscribe');
		expect(args).toMatchObject({ baseUrl: 'http://box:8188', apiKey: 'sekrit', clientId: 'cid' });
		FakeChannel.made[0].onmessage({
			kind: 'message',
			type: 'progress',
			value: 3,
			max: 12,
			node: null
		});
		expect(seen).toEqual([{ phase: 'running', step: 3, totalSteps: 12 }]);
		close();
		expect(vi.mocked(invoke)).toHaveBeenLastCalledWith('comfy_cancel', { id: args.id });
	});

	it('reports failure when the socket cannot open, so the caller polls instead', async () => {
		vi.mocked(invoke).mockRejectedValue({ kind: 'unreachable', message: 'refused' });
		let failed = false;
		api.subscribe(
			cfg,
			'cid',
			() => {},
			() => (failed = true)
		);
		await vi.waitFor(() => expect(failed).toBe(true));
	});
});
