import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/api/event', async () =>
	(await import('#lib/testing/event.ts')).mockTauriEvent()
);

import { listen } from '@tauri-apps/api/event';
import { invoke } from '@tauri-apps/api/core';
import {
	__setTransportRuntimeForTest,
	callRpc,
	isTauriRuntime,
	mediaUrl,
	sendRpcLeaving
} from '#lib/ipc/transport.ts';
import { subscribeCoreEvents } from '#lib/ipc/events.ts';

describe('ipc transport', () => {
	const origFetch = globalThis.fetch;
	const origEventSource = globalThis.EventSource;

	beforeEach(() => {
		vi.mocked(invoke).mockReset();
		vi.mocked(listen).mockReset();
		__setTransportRuntimeForTest(null);
		delete (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__;
	});

	afterEach(() => {
		globalThis.fetch = origFetch;
		globalThis.EventSource = origEventSource;
		__setTransportRuntimeForTest(null);
		delete (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__;
	});

	it('uses Tauri invoke and custom URI schemes when __TAURI_INTERNALS__ is present', async () => {
		__setTransportRuntimeForTest('tauri');
		expect(isTauriRuntime()).toBe(true);
		vi.mocked(invoke).mockResolvedValueOnce({ ok: true });

		const res = await callRpc<{ ok: boolean }>('chat_cancel_turn', { conversationId: 'c1' });
		expect(res).toEqual({ ok: true });
		expect(vi.mocked(invoke)).toHaveBeenCalledWith('chat_cancel_turn', { conversationId: 'c1' });
		expect(mediaUrl('img', 'abc 123')).toBe('haruspex-img://localhost/abc%20123');
	});

	it('uses HTTP POST /api/v1/rpc/{cmd} and /api/v1/media/* in browser mode', async () => {
		__setTransportRuntimeForTest('browser');
		expect(isTauriRuntime()).toBe(false);
		const fetchMock = vi.fn().mockResolvedValueOnce(
			new Response(JSON.stringify({ cancelled: true }), {
				status: 200,
				headers: { 'Content-Type': 'application/json' }
			})
		);
		globalThis.fetch = fetchMock as unknown as typeof fetch;

		const res = await callRpc<{ cancelled: boolean }>('chat_cancel_turn', { conversationId: 'c1' });
		expect(res).toEqual({ cancelled: true });
		expect(fetchMock).toHaveBeenCalledWith(
			'/api/v1/rpc/chat_cancel_turn',
			expect.objectContaining({
				method: 'POST',
				credentials: 'same-origin'
			})
		);
		expect(mediaUrl('img', 'abc')).toBe('/api/v1/media/images/abc');
		expect(mediaUrl('audio', 'a1')).toBe('/api/v1/media/audio/a1');
	});

	it('subscribes to EventSource in browser mode and dispatches resync frames', async () => {
		__setTransportRuntimeForTest('browser');
		const listeners = new Map<string, (ev: MessageEvent<string>) => void>();
		const close = vi.fn();
		class FakeEventSource {
			constructor(public url: string) {}
			addEventListener(type: string, cb: (ev: MessageEvent<string>) => void) {
				listeners.set(type, cb);
			}
			close = close;
		}
		globalThis.EventSource = FakeEventSource as unknown as typeof EventSource;

		const events: unknown[] = [];
		const resyncs: number[] = [];
		const unsub = await subscribeCoreEvents(
			(ev) => events.push(ev),
			(seq) => resyncs.push(seq)
		);

		listeners.get('resync')?.({ data: JSON.stringify({ lastSeq: 42 }) } as MessageEvent<string>);
		expect(resyncs).toEqual([42]);

		listeners.get('core-event')?.({
			data: JSON.stringify({ seq: 43, event: { type: 'tokenDelta', sessionId: 'c1', text: 'hi' } })
		} as MessageEvent<string>);
		expect(events).toHaveLength(1);

		unsub();
		expect(close).toHaveBeenCalled();
	});

	it('sends a command that outlives its page, and lets its failure go', async () => {
		__setTransportRuntimeForTest('browser');
		const fetched = vi.fn().mockRejectedValue(new Error('gone'));
		globalThis.fetch = fetched as unknown as typeof fetch;
		sendRpcLeaving('shell_kill', { sessionId: 4 });
		const [url, init] = fetched.mock.calls[0] as [string, RequestInit];
		expect(url).toBe('/api/v1/rpc/shell_kill');
		expect(init).toMatchObject({
			method: 'POST',
			keepalive: true,
			headers: { 'X-Haruspex': '1' },
			body: '{"sessionId":4}'
		});
	});

	it('throws server JSON error or status text on non-OK HTTP RPC responses', async () => {
		__setTransportRuntimeForTest('browser');
		globalThis.fetch = vi
			.fn()
			.mockResolvedValueOnce(
				new Response(JSON.stringify({ error: 'Remote shell access is disabled' }), {
					status: 403,
					headers: { 'Content-Type': 'application/json' }
				})
			)
			.mockResolvedValueOnce(new Response('Bad Gateway', { status: 502 }))
			.mockResolvedValueOnce(new Response(null, { status: 204 }))
			.mockRejectedValueOnce(new Error('network offline')) as unknown as typeof fetch;

		await expect(callRpc('shell_list_shells')).rejects.toThrow('Remote shell access is disabled');
		await expect(callRpc('home_snapshot')).rejects.toThrow(/502|Bad Gateway/);
		await expect(callRpc('chat_cancel_turn')).resolves.toBeUndefined();
		await expect(callRpc('home_snapshot')).rejects.toThrow('network offline');
	});
});
