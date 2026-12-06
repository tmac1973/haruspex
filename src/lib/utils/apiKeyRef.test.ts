import { afterEach, describe, expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore()
);

import { invoke } from '@tauri-apps/api/core';
import { __setTransportRuntimeForTest } from '#lib/ipc/transport.ts';
import { apiKeyRef, isApiKeyRef, ownKey } from './apiKeyRef';
import { authHeaders } from '#lib/comfyui/client.ts';
import { openRouterHeaders } from '#lib/openrouterCalls.ts';
import { toolchestKeyFor } from '#lib/toolchest/models.ts';
import { invokeBackend, type Backend } from '#lib/utils/backendCall.ts';

afterEach(() => {
	__setTransportRuntimeForTest(null);
	vi.unstubAllGlobals();
	vi.clearAllMocks();
});

describe('API key references', () => {
	it('never go in a header the page sends itself', () => {
		const ref = apiKeyRef('k1');
		expect(isApiKeyRef(ref)).toBe(true);
		expect(ownKey(ref)).toBe('');
		expect(ownKey(' sk-real ')).toBe('sk-real');
		expect(authHeaders({ baseUrl: 'http://comfy', apiKey: ref })).toEqual({});
		expect(openRouterHeaders(ref)).not.toHaveProperty('Authorization');
		expect(openRouterHeaders('sk-or')).toMatchObject({ Authorization: 'Bearer sk-or' });
	});

	it('stand in for a key in a browser, which reads no secrets', async () => {
		__setTransportRuntimeForTest('browser');
		await expect(toolchestKeyFor('k1')).resolves.toBe(apiKeyRef('k1'));
		await expect(toolchestKeyFor(null)).resolves.toBe('');
		expect(invoke).not.toHaveBeenCalled();
	});
});

class TestError extends Error {
	constructor(readonly kind: string) {
		super(kind);
	}
}

const backend: Backend<TestError> = {
	prefix: 'test',
	server: 'the test server',
	cancelled: () => new TestError('cancelled'),
	error: (kind) => new TestError(kind),
	rejected: (status) => new TestError(`rejected ${status}`)
};

describe('a server call from a browser', () => {
	it('goes through the computer Haruspex runs on and keeps its failure kind', async () => {
		__setTransportRuntimeForTest('browser');
		const sent: { url: string; body: unknown }[] = [];
		vi.stubGlobal(
			'fetch',
			vi.fn(async (url: string, init: RequestInit) => {
				sent.push({ url, body: JSON.parse(String(init.body)) });
				const error = JSON.stringify({ kind: 'rejected', status: 401, body: 'no' });
				return new Response(JSON.stringify({ error }), { status: 400 });
			})
		);
		const call = { base_url: 'http://box:3000', api_key: apiKeyRef('k1') };
		await expect(
			invokeBackend(backend, 'toolchest_json', '/v1/models', (id) => ({ call: { ...call, id } }))
		).rejects.toMatchObject({ kind: 'rejected 401' });
		expect(sent[0].url).toBe('/api/v1/rpc/toolchest_json');
		expect(sent[0].body).toMatchObject({ call });
		expect(invoke).not.toHaveBeenCalled();
	});
});
