import { describe, it, expect, vi, afterEach } from 'vitest';
import { __setTransportRuntimeForTest } from '#lib/ipc/transport.ts';
import { fetchOpenRouterKeyStatus } from '#lib/openrouter.ts';

afterEach(() => {
	__setTransportRuntimeForTest(null);
	vi.unstubAllGlobals();
});

describe('the OpenRouter key check from a browser on Remote control', () => {
	it('asks the computer Haruspex runs on with the key reference, never openrouter.ai itself', async () => {
		__setTransportRuntimeForTest('browser');
		const urls: string[] = [];
		const bodies: unknown[] = [];
		vi.stubGlobal(
			'fetch',
			vi.fn(async (url: string, init: { body?: string }) => {
				urls.push(url);
				bodies.push(init.body ? JSON.parse(init.body) : null);
				return new Response(
					JSON.stringify({ data: { label: 'sk-or-v1-abc...123', usage: 1.5, limit: null } }),
					{ status: 200 }
				);
			})
		);
		const status = await fetchOpenRouterKeyStatus('haruspex-key-ref:k1');
		expect(urls).toEqual(['/api/v1/rpc/openrouter_key_status']);
		expect(bodies).toEqual([{ apiKey: 'haruspex-key-ref:k1' }]);
		expect(status.label).toBe('sk-or-v1-abc...123');
		expect(status.usage).toBe(1.5);
	});
});
