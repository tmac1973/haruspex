import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { __setTransportRuntimeForTest } from '#lib/ipc/transport.ts';
import {
	__resetSessionRoleForTest,
	authenticateRemoteToken,
	getSessionRole,
	isAdminSession,
	canChangeSettings,
	logoutRemoteSession,
	sessionDeviceId,
	resolveSessionRole,
	startGuestNewChat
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
		expect(role).toEqual({ status: 'owner', admin: false, settings: true, deviceId: null });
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
		expect(getSessionRole()).toEqual({
			status: 'owner',
			admin: false,
			settings: true,
			deviceId: null
		});

		await logoutRemoteSession();
		expect(getSessionRole()).toEqual({ status: 'unauthenticated', error: null });
	});

	it('knows a device that administers a server, and which device it is', async () => {
		__setTransportRuntimeForTest('browser');
		globalThis.fetch = vi.fn().mockResolvedValueOnce(
			new Response(
				JSON.stringify({
					role: 'owner',
					scopes: { read: true, drive: true, approve: true, settings: true, admin: true },
					device_id: 'dev-1'
				}),
				{ status: 200, headers: { 'Content-Type': 'application/json' } }
			)
		) as unknown as typeof fetch;

		expect(await resolveSessionRole()).toEqual({
			status: 'owner',
			admin: true,
			settings: true,
			deviceId: 'dev-1'
		});
		expect(isAdminSession()).toBe(true);
		expect(sessionDeviceId()).toBe('dev-1');
	});

	it('knows a device that may look at settings but not change them', async () => {
		__setTransportRuntimeForTest('browser');
		globalThis.fetch = vi.fn().mockResolvedValueOnce(
			new Response(
				JSON.stringify({
					role: 'owner',
					scopes: { read: true, drive: true, approve: true, settings: false, admin: false },
					device_id: 'dev-2'
				}),
				{ status: 200, headers: { 'Content-Type': 'application/json' } }
			)
		) as unknown as typeof fetch;

		await resolveSessionRole();
		expect(canChangeSettings()).toBe(false);
		expect(isAdminSession()).toBe(false);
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
			allowedTools: ['web_search'],
			guestId: null,
			name: null
		});
		expect(window.location.search).toBe('');
	});

	it('reads a guest-chat guest, and starts its next chat', async () => {
		__setTransportRuntimeForTest('browser');
		window.history.replaceState({}, '', '/');
		const guest = (chat: number, name: string | null) =>
			new Response(
				JSON.stringify({
					role: 'guest',
					conversation_id: `guest-abc-${chat}`,
					allowed_tools: ['web_search'],
					guest_id: 'abc',
					...(name ? { name } : {})
				}),
				{ status: 200 }
			);
		const fetchMock = vi
			.fn()
			.mockResolvedValueOnce(guest(0, null))
			.mockResolvedValueOnce(guest(1, 'Ana'));
		globalThis.fetch = fetchMock as unknown as typeof fetch;

		expect(await resolveSessionRole()).toMatchObject({ guestId: 'abc', name: null });
		await startGuestNewChat();
		expect(fetchMock.mock.calls[1][0]).toBe('/api/v1/guest/new-chat');
		expect(getSessionRole()).toMatchObject({ conversationId: 'guest-abc-1', name: 'Ana' });
	});

	it('says so when guest chat is full', async () => {
		__setTransportRuntimeForTest('browser');
		window.history.replaceState({}, '', '/');
		globalThis.fetch = vi.fn().mockResolvedValueOnce(
			new Response(JSON.stringify({ error: 'Too many people are connected. Try again later.' }), {
				status: 503
			})
		) as unknown as typeof fetch;
		expect(await resolveSessionRole()).toEqual({
			status: 'unauthenticated',
			error: 'Too many people are connected. Try again later.'
		});
	});
});
