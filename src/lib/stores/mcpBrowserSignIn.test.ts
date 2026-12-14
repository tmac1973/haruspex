import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const calls: { cmd: string; args: unknown }[] = [];
let startReply: unknown = {
	authorizationUrl: 'https://auth.example/authorize?state=s',
	paste: false
};
let startFails = false;

vi.mock('#lib/ipc/transport.ts', () => ({
	callRpc: vi.fn(async (cmd: string, args: unknown) => {
		calls.push({ cmd, args });
		if (cmd === 'mcp_remote_sign_in_start') {
			if (startFails) throw new Error('no metadata');
			return startReply;
		}
		return null;
	})
}));

import { pasteMcpSignIn, signInFromBrowser } from './mcpBrowserSignIn';

describe('signing in to an MCP server from a browser', () => {
	let tab: { opener: unknown; location: { href: string }; close: ReturnType<typeof vi.fn> };
	let opened: number;

	beforeEach(() => {
		calls.length = 0;
		startFails = false;
		startReply = { authorizationUrl: 'https://auth.example/authorize?state=s', paste: false };
		tab = { opener: {}, location: { href: '' }, close: vi.fn() };
		opened = 0;
		vi.spyOn(window, 'open').mockImplementation(() => {
			opened = calls.length;
			return tab as unknown as Window;
		});
	});
	afterEach(() => vi.restoreAllMocks());

	it('opens the tab before asking, sends it to the consent page, then waits', async () => {
		await signInFromBrowser('srv');
		expect(opened).toBe(0);
		expect(tab.opener).toBeNull();
		expect(tab.location.href).toBe('https://auth.example/authorize?state=s');
		expect(calls.map((c) => c.cmd)).toEqual([
			'mcp_remote_sign_in_start',
			'mcp_remote_sign_in_wait'
		]);
		expect(calls[0].args).toEqual({ id: 'srv', origin: window.location.origin });
	});

	it('asks for the address back when the service only takes a loopback redirect', async () => {
		startReply = { authorizationUrl: 'https://auth.example/a?state=s', paste: true };
		const onPaste = vi.fn();
		await signInFromBrowser('srv', onPaste);
		expect(onPaste).toHaveBeenCalledOnce();
		await pasteMcpSignIn('http://127.0.0.1/callback?code=c&state=s');
		expect(calls.at(-1)).toEqual({
			cmd: 'oauth_sign_in_paste',
			args: { url: 'http://127.0.0.1/callback?code=c&state=s' }
		});
	});

	it('closes the empty tab when the sign-in cannot start', async () => {
		startFails = true;
		await expect(signInFromBrowser('srv')).rejects.toThrow('no metadata');
		expect(tab.close).toHaveBeenCalled();
		expect(calls.map((c) => c.cmd)).toEqual(['mcp_remote_sign_in_start']);
	});
});
