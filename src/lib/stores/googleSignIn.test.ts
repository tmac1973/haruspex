import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const state = vi.hoisted(() => ({
	calls: [] as { cmd: string; args: unknown }[],
	tauri: false,
	startReply: { url: '', paste: true } as unknown,
	startFails: false
}));
const calls = state.calls;
const done = {
	email: 'me@gmail.com',
	passwordRef: 'dav:acc',
	hasCalendars: true,
	hasContacts: true
};

vi.mock('#lib/stores/settings.ts', () => ({ getSettings: () => ({ proxy: null }) }));

vi.mock('#lib/ipc/transport.ts', () => ({
	isTauriRuntime: () => state.tauri,
	callRpc: vi.fn(async (cmd: string, args: unknown) => {
		state.calls.push({ cmd, args });
		if (cmd === 'google_browser_sign_in_start') {
			if (state.startFails) throw new Error('no client');
			return state.startReply;
		}
		if (cmd === 'google_browser_sign_in_wait' || cmd === 'google_sign_in') {
			return {
				email: 'me@gmail.com',
				passwordRef: 'dav:acc',
				hasCalendars: true,
				hasContacts: true
			};
		}
		return null;
	})
}));

import { cancelGoogleSignIn, pasteGoogleSignIn, signInWithGoogle } from './googleSignIn';

describe('Sign in with Google', () => {
	let tab: { opener: unknown; location: { href: string }; close: ReturnType<typeof vi.fn> };
	let openedAfter: number;

	beforeEach(() => {
		state.calls.length = 0;
		state.tauri = false;
		state.startFails = false;
		state.startReply = { url: 'https://accounts.google.com/o/oauth2/v2/auth?state=s', paste: true };
		tab = { opener: {}, location: { href: '' }, close: vi.fn() };
		openedAfter = -1;
		vi.spyOn(window, 'open').mockImplementation(() => {
			openedAfter = calls.length;
			return tab as unknown as Window;
		});
	});
	afterEach(() => vi.restoreAllMocks());

	it('in the window runs the whole sign-in there', async () => {
		state.tauri = true;
		expect(await signInWithGoogle('acc')).toEqual(done);
		expect(calls.map((c) => c.cmd)).toEqual(['google_sign_in']);
		expect(openedAfter).toBe(-1);
	});

	it('in a browser opens the tab first, sends it to Google, asks for the address, then waits', async () => {
		const onPaste = vi.fn();
		expect(await signInWithGoogle('acc', onPaste)).toEqual(done);
		expect(openedAfter).toBe(0);
		expect(tab.opener).toBeNull();
		expect(tab.location.href).toBe('https://accounts.google.com/o/oauth2/v2/auth?state=s');
		expect(onPaste).toHaveBeenCalledOnce();
		expect(calls).toEqual([
			{
				cmd: 'google_browser_sign_in_start',
				args: { accountId: 'acc', origin: window.location.origin }
			},
			{ cmd: 'google_browser_sign_in_wait', args: { accountId: 'acc' } }
		]);
	});

	it('asks for no address when the server comes back by itself', async () => {
		state.startReply = { url: 'https://accounts.google.com/x?state=s', paste: false };
		const onPaste = vi.fn();
		await signInWithGoogle('acc', onPaste);
		expect(onPaste).not.toHaveBeenCalled();
	});

	it('closes the empty tab when the sign-in cannot start', async () => {
		state.startFails = true;
		await expect(signInWithGoogle('acc')).rejects.toThrow('no client');
		expect(tab.close).toHaveBeenCalled();
		expect(calls.map((c) => c.cmd)).toEqual(['google_browser_sign_in_start']);
	});

	it('pastes and cancels through the server', async () => {
		await pasteGoogleSignIn('http://127.0.0.1:5000/?code=c&state=s');
		await cancelGoogleSignIn('acc');
		expect(calls).toEqual([
			{ cmd: 'oauth_sign_in_paste', args: { url: 'http://127.0.0.1:5000/?code=c&state=s' } },
			{ cmd: 'google_browser_sign_in_cancel', args: { accountId: 'acc' } }
		]);
	});
});
