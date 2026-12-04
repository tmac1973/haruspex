import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { __setTransportRuntimeForTest } from '#lib/ipc/transport.ts';
import {
	__resetSessionRoleForTest,
	authenticateRemoteToken,
	getSessionRole,
	logoutRemoteSession,
	resolveSessionRole
} from '#lib/stores/sessionRole.svelte.ts';

describe('sessionRole store', () => {
	const origFetch = globalThis.fetch;

	beforeEach(() => {
		__setTransportRuntimeForTest(null);
		__resetSessionRoleForTest();
	});

	afterEach(() => {
		globalThis.fetch = origFetch;
		__setTransportRuntimeForTest(null);
		__resetSessionRoleForTest();
	});

	it('returns owner immediately in Tauri Desktop runtime without fetching', async () => {
		__setTransportRuntimeForTest('tauri');
		const fetchMock = vi.fn();
		globalThis.fetch = fetchMock as unknown as typeof fetch;

		const role = await resolveSessionRole();
		expect(role).toEqual({ status: 'owner' });
		expect(fetchMock).not.toHaveBeenCalled();
	});

	it('returns unauthenticated on 401 in browser mode and authenticates Owner via cookie exchange', async () => {
		__setTransportRuntimeForTest('browser');
		globalThis.fetch = vi
			.fn()
			.mockResolvedValueOnce(new Response(null, { status: 401 }))
			.mockResolvedValueOnce(
				new Response(JSON.stringify({ role: 'owner' }), {
					status: 200,
					headers: { 'Content-Type': 'application/json' }
				})
			)
			.mockResolvedValueOnce(new Response(null, { status: 200 })) as unknown as typeof fetch;

		expect(await resolveSessionRole()).toEqual({ status: 'unauthenticated', error: null });
		expect(await authenticateRemoteToken('owner-tok-123')).toBe(true);
		expect(getSessionRole()).toEqual({ status: 'owner' });

		await logoutRemoteSession();
		expect(getSessionRole()).toEqual({ status: 'unauthenticated', error: null });
	});

	it('auto-exchanges ?invite= query param into Guest role and strips it from URL', async () => {
		__setTransportRuntimeForTest('browser');
		window.history.replaceState({}, '', '/?invite=guest-tok-456');
		globalThis.fetch = vi.fn().mockResolvedValueOnce(
			new Response(
				JSON.stringify({
					role: 'guest',
					conversation_id: 'guest-conv',
					allowed_tools: ['web_search']
				}),
				{ status: 200, headers: { 'Content-Type': 'application/json' } }
			)
		) as unknown as typeof fetch;

		const role = await resolveSessionRole();
		expect(role).toEqual({
			status: 'guest',
			conversationId: 'guest-conv',
			allowedTools: ['web_search']
		});
		expect(window.location.search).toBe('');
	});
});
