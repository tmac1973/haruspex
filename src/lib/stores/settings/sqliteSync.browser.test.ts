import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { __setTransportRuntimeForTest } from '#lib/ipc/transport.ts';
import { __resetSessionRoleForTest, resolveSessionRole } from '#lib/stores/sessionRole.svelte.ts';
import { persistDirtySections } from './sqliteSync';

const origFetch = globalThis.fetch;
/** What the page asked its host for, by command. */
let sent: string[] = [];

/** A browser the host answers `/api/v1/session` with `role`. */
async function signIn(role: Record<string, unknown>): Promise<void> {
	globalThis.fetch = vi.fn(async (url: string) => {
		if (url === '/api/v1/session') return new Response(JSON.stringify(role));
		sent.push(url.replace('/api/v1/rpc/', ''));
		return new Response('null');
	}) as unknown as typeof fetch;
	await resolveSessionRole();
}

const change = () => persistDirtySections({ theme: 'light' }, { theme: 'dark' });

beforeEach(() => {
	sent = [];
	(globalThis as { isTauri?: boolean }).isTauri = true;
	__setTransportRuntimeForTest('browser');
	__resetSessionRoleForTest();
});

afterEach(() => {
	globalThis.fetch = origFetch;
	delete (globalThis as { isTauri?: boolean }).isTauri;
	__setTransportRuntimeForTest(null);
	__resetSessionRoleForTest();
});

describe('settings a browser changes', () => {
	it('are saved for a device with the Settings permission', async () => {
		await signIn({ role: 'owner', scopes: { settings: true }, device_id: 'd1' });
		change();
		await vi.waitFor(() => expect(sent).toEqual(['settings_update_section']));
	});

	it('stay in the browser without it, since the host refuses them', async () => {
		await signIn({ role: 'owner', scopes: { settings: false }, device_id: 'd1' });
		change();
		await new Promise((r) => setTimeout(r, 0));
		expect(sent).toEqual([]);
	});

	it('are not sent before the page is signed in', async () => {
		await signIn({});
		change();
		await new Promise((r) => setTimeout(r, 0));
		expect(sent).toEqual([]);
	});
});
