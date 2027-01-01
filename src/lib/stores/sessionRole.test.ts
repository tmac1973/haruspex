import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { __setTransportRuntimeForTest } from '#lib/ipc/transport.ts';
import {
	__resetSessionRoleForTest,
	authenticateRemoteToken,
	getSessionRole,
	hasDesktopWindow,
	isAdminSession,
	isPermittedDeployer,
	refreshSessionRole,
	canChangeSettings,
	logoutRemoteSession,
	sessionDeviceId,
	sessionUserId,
	mayUseShell,
	mayUseShellAgent,
	signInWithPassword,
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
		expect(role).toEqual({
			status: 'owner',
			admin: false,
			settings: true,
			deviceId: null,
			userId: null,
			shell: 'own',
			mayDeploy: false,
			hasWindow: true
		});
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

		expect(await resolveSessionRole()).toEqual({
			status: 'unauthenticated',
			error: null,
			passwordLogin: false
		});
		expect(await authenticateRemoteToken('owner-tok-123')).toBe(true);
		expect(getSessionRole()).toEqual({
			status: 'owner',
			admin: false,
			settings: true,
			deviceId: null,
			userId: null,
			shell: 'own',
			mayDeploy: false,
			hasWindow: true
		});

		await logoutRemoteSession();
		expect(getSessionRole()).toEqual({
			status: 'unauthenticated',
			error: null,
			passwordLogin: false
		});
	});

	it('signs a user in with a name and password, and back to the form on sign-out', async () => {
		__setTransportRuntimeForTest('browser');
		const json = (body: unknown, status = 200) =>
			new Response(JSON.stringify(body), {
				status,
				headers: { 'Content-Type': 'application/json' }
			});
		const fetchMock = vi
			.fn()
			.mockResolvedValueOnce(json({ error: 'Unauthorized', passwordLogin: true }, 401))
			.mockResolvedValueOnce(json({ error: 'Wrong name or password' }, 401))
			.mockResolvedValueOnce(
				json({
					role: 'owner',
					scopes: { read: true, drive: true, approve: true, settings: false, admin: false },
					user_id: 'bob-id',
					shell: 'off'
				})
			)
			.mockResolvedValueOnce(json({ ok: true }));
		globalThis.fetch = fetchMock as unknown as typeof fetch;

		expect(await resolveSessionRole()).toMatchObject({ passwordLogin: true });
		expect(await signInWithPassword('bob', 'nope')).toBe(false);
		expect(getSessionRole()).toEqual({
			status: 'unauthenticated',
			error: 'Wrong name or password',
			passwordLogin: true
		});
		expect(await signInWithPassword(' bob ', 'long enough')).toBe(true);
		expect(fetchMock.mock.calls[2][0]).toBe('/api/v1/auth/login');
		expect(JSON.parse(fetchMock.mock.calls[2][1].body as string)).toEqual({
			name: 'bob',
			password: 'long enough'
		});
		expect(sessionUserId()).toBe('bob-id');
		expect(canChangeSettings()).toBe(false);
		// Settings → Users gave him no shell.
		expect(mayUseShell()).toBe(false);

		await logoutRemoteSession();
		expect(getSessionRole()).toEqual({
			status: 'unauthenticated',
			error: null,
			passwordLogin: true
		});
	});

	it('gives the shell to an admin user and to anyone on a server without users', async () => {
		__setTransportRuntimeForTest('browser');
		const owner = (extra: Record<string, unknown>) =>
			new Response(JSON.stringify({ role: 'owner', ...extra }), {
				status: 200,
				headers: { 'Content-Type': 'application/json' }
			});
		globalThis.fetch = vi
			.fn()
			.mockResolvedValueOnce(owner({ scopes: { admin: true, settings: true }, user_id: 'ann' }))
			.mockResolvedValueOnce(owner({ device_id: 'dev' })) as unknown as typeof fetch;
		await resolveSessionRole();
		expect(mayUseShell()).toBe(true);
		expect(mayUseShellAgent()).toBe(true);
		await resolveSessionRole();
		expect(mayUseShell()).toBe(true);
		expect(mayUseShellAgent()).toBe(true);
	});

	it("gives a user who isn't an admin the terminal Settings → Users gave them, and the agent in a sandboxed one", async () => {
		__setTransportRuntimeForTest('browser');
		const bob = (shell: string) =>
			new Response(JSON.stringify({ role: 'owner', user_id: 'bob', shell }), {
				status: 200,
				headers: { 'Content-Type': 'application/json' }
			});
		globalThis.fetch = vi
			.fn()
			.mockResolvedValueOnce(bob('sandboxed'))
			.mockResolvedValueOnce(bob('host_account'))
			.mockResolvedValueOnce(bob('off')) as unknown as typeof fetch;
		for (const [terminal, agent] of [
			[true, true],
			[true, false],
			[false, false]
		]) {
			await resolveSessionRole();
			expect(mayUseShell()).toBe(terminal);
			expect(mayUseShellAgent()).toBe(agent);
		}
	});

	it('knows a device that administers a server, and which device it is', async () => {
		__setTransportRuntimeForTest('browser');
		globalThis.fetch = vi.fn().mockResolvedValueOnce(
			new Response(
				JSON.stringify({
					role: 'owner',
					scopes: { read: true, drive: true, approve: true, settings: true, admin: true },
					device_id: 'dev-1',
					window: false
				}),
				{ status: 200, headers: { 'Content-Type': 'application/json' } }
			)
		) as unknown as typeof fetch;

		expect(await resolveSessionRole()).toEqual({
			status: 'owner',
			admin: true,
			settings: true,
			deviceId: 'dev-1',
			userId: null,
			shell: 'own',
			mayDeploy: false,
			hasWindow: false
		});
		expect(hasDesktopWindow()).toBe(false);
		expect(isAdminSession()).toBe(true);
		expect(sessionDeviceId()).toBe('dev-1');
	});

	it('learns in an open page that an admin lets the user deploy, and that they stop it', async () => {
		__setTransportRuntimeForTest('browser');
		const says = (may_deploy: boolean) =>
			new Response(
				JSON.stringify({
					role: 'owner',
					scopes: { settings: false },
					user_id: 'u2',
					shell: 'off',
					may_deploy
				}),
				{ status: 200, headers: { 'Content-Type': 'application/json' } }
			);
		globalThis.fetch = vi
			.fn()
			.mockResolvedValueOnce(says(false))
			.mockResolvedValueOnce(says(true))
			.mockRejectedValueOnce(new Error('offline'))
			.mockResolvedValueOnce(new Response(null, { status: 503 }))
			.mockResolvedValueOnce(says(false)) as unknown as typeof fetch;
		await resolveSessionRole();
		expect(isPermittedDeployer()).toBe(false);
		await refreshSessionRole();
		expect(isPermittedDeployer()).toBe(true);
		// No answer is no change.
		await refreshSessionRole();
		await refreshSessionRole();
		expect(isPermittedDeployer()).toBe(true);
		await refreshSessionRole();
		expect(isPermittedDeployer()).toBe(false);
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

	describe('a link that was already used', () => {
		const refusal = () => new Response(JSON.stringify({ error: 'Invalid token' }), { status: 401 });

		beforeEach(() => {
			__setTransportRuntimeForTest('browser');
			window.history.replaceState({}, '', '/#pair=used');
		});

		it('still lets in a browser that is signed in', async () => {
			const fetchMock = vi
				.fn()
				.mockResolvedValueOnce(refusal())
				.mockResolvedValueOnce(new Response(JSON.stringify({ role: 'owner', device_id: 'phone' })));
			globalThis.fetch = fetchMock as unknown as typeof fetch;

			expect(await resolveSessionRole()).toMatchObject({ status: 'owner', deviceId: 'phone' });
			expect(fetchMock.mock.calls.map(([url]) => url as string)).toEqual([
				'/api/v1/auth/session',
				'/api/v1/session'
			]);
			expect(window.location.hash).toBe('');
		});

		it('says so on a server with users, beside its name and password form', async () => {
			globalThis.fetch = vi
				.fn()
				.mockResolvedValueOnce(refusal())
				.mockResolvedValueOnce(
					new Response(JSON.stringify({ error: 'Unauthorized', passwordLogin: true }), {
						status: 401
					})
				) as unknown as typeof fetch;
			expect(await resolveSessionRole()).toEqual({
				status: 'unauthenticated',
				error: 'This link was already used or has expired. Open a new one.',
				passwordLogin: true
			});
		});

		it('says so to one that isn’t', async () => {
			globalThis.fetch = vi
				.fn()
				.mockResolvedValueOnce(refusal())
				.mockResolvedValueOnce(new Response(null, { status: 401 })) as unknown as typeof fetch;
			expect(await resolveSessionRole()).toMatchObject({
				status: 'unauthenticated',
				error: 'This link was already used or has expired. Open a new one.'
			});
		});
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
			error: 'Too many people are connected. Try again later.',
			passwordLogin: false
		});
	});
});
