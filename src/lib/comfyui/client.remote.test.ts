import { describe, it, expect, vi, afterEach } from 'vitest';
import { __setTransportRuntimeForTest, isRemoteBrowser } from '#lib/ipc/transport.ts';
import { requestJson } from '#lib/comfyui/client.ts';
import { installDirect } from '#lib/image/comfyui/provision.ts';

afterEach(() => {
	__setTransportRuntimeForTest(null);
	vi.unstubAllGlobals();
});

/** `fetch` as the app's own server answers RPC calls; what was asked. */
function hostAnswering(answer: unknown) {
	const calls: { url: string; body: unknown }[] = [];
	vi.stubGlobal(
		'fetch',
		vi.fn(async (url: string, init: { body?: string }) => {
			calls.push({ url, body: init.body ? JSON.parse(init.body) : null });
			return new Response(JSON.stringify(answer), { status: 200 });
		})
	);
	return calls;
}

describe('a ComfyUI server from a browser on Remote control', () => {
	it('is only a remote browser when one is running', () => {
		expect(isRemoteBrowser()).toBe(false);
		__setTransportRuntimeForTest('browser');
		expect(isRemoteBrowser()).toBe(true);
	});

	it('goes through the computer Haruspex runs on, never straight to the server', async () => {
		__setTransportRuntimeForTest('browser');
		const calls = hostAnswering({ devices: [] });
		const cfg = { baseUrl: 'http://127.0.0.1:8188', apiKey: 'haruspex-key-ref:k1' };
		expect(await requestJson(cfg, { path: '/system_stats' })).toEqual({ devices: [] });
		expect(calls).toHaveLength(1);
		expect(calls[0].url).toBe('/api/v1/rpc/comfy_json');
		const sent = (calls[0].body as { call: Record<string, unknown> }).call;
		expect(sent.base_url).toBe('http://127.0.0.1:8188');
		expect(sent.api_key).toBe('haruspex-key-ref:k1');
		expect(sent.path).toBe('/system_stats');
	});

	it('installs through the host, with no proxy from the browser', async () => {
		__setTransportRuntimeForTest('browser');
		const calls = hostAnswering(['vae/a.safetensors']);
		const cfg = { baseUrl: 'http://127.0.0.1:8188', apiKey: '' };
		const proxy = { url: 'http://proxy:3128' } as unknown as Parameters<typeof installDirect>[2];
		expect(await installDirect(cfg, 'ming', proxy)).toEqual(['vae/a.safetensors']);
		expect(calls[0].url).toBe('/api/v1/rpc/comfy_install_direct');
		expect(calls[0].body).toEqual({ baseUrl: 'http://127.0.0.1:8188', apiKey: '', family: 'ming' });
	});
});
