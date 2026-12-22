import { describe, it, expect, vi, beforeEach } from 'vitest';

const mocks = vi.hoisted(() => ({
	getSettings: vi.fn(),
	updateSettings: vi.fn(),
	startGuestActivity: vi.fn()
}));

vi.mock('@tauri-apps/api/event', async () =>
	(await import('#lib/testing/event.ts')).mockTauriEvent()
);
vi.mock('#lib/stores/settings.ts', async (importOriginal) =>
	(await import('#lib/testing/settings.ts')).mockSettingsModule(importOriginal, {
		getSettings: mocks.getSettings,
		updateSettings: mocks.updateSettings
	})
);
vi.mock('#lib/remote/activityEvents.ts', () => ({
	startGuestActivity: mocks.startGuestActivity
}));

import { invoke } from '@tauri-apps/api/core';
import { invokeCalls } from '#lib/testing/invoke.ts';
import { syncRemoteServer } from '#lib/remote/service.ts';
import {
	qrPath,
	remoteLink,
	generateRemoteToken,
	guestBase,
	guestLink,
	linkHostName,
	namesServerPort,
	otherPortNamed
} from '#lib/remote/api.ts';

const RUNNING = { running: true, port: 8788, bindAll: true, sessions: 0 };
const STOPPED = { running: false, port: null, bindAll: false, sessions: 0 };

function settings(overrides: Record<string, unknown> = {}) {
	return {
		remoteAccessEnabled: true,
		remoteAccessPort: 8787,
		remoteAccessToken: 'a-token',
		remoteAccessMode: 'tokens',
		remoteAccessTrustedHosts: [],
		remoteAccessLinkHost: '',
		...overrides
	};
}

/** What the service hands Rust: the fields these tests read. */
interface Sent {
	config: { token: string; access: { extraHost: string } };
}

function invocations(command: string) {
	return invokeCalls<Sent>(vi.mocked(invoke), command);
}

beforeEach(() => {
	vi.mocked(invoke).mockReset().mockResolvedValue(RUNNING);
	mocks.updateSettings.mockReset();
	mocks.startGuestActivity.mockReset().mockResolvedValue(undefined);
	mocks.getSettings.mockReset().mockReturnValue(settings());
});

describe('turning remote access on and off', () => {
	it('starts nothing at all when the setting is off', async () => {
		mocks.getSettings.mockReturnValue(settings({ remoteAccessEnabled: false }));
		vi.mocked(invoke).mockResolvedValue(STOPPED);

		await syncRemoteServer();
		expect(invocations('remote_stop')).toHaveLength(1);
		expect(invocations('remote_start')).toHaveLength(0);
		expect(mocks.startGuestActivity).not.toHaveBeenCalled();
	});

	it('listens before it opens the port', async () => {
		await syncRemoteServer();
		// The other order would leave the first guest out of the panel.
		expect(mocks.startGuestActivity).toHaveBeenCalled();
		expect(invocations('remote_start')).toEqual([
			{
				config: {
					token: 'a-token',
					access: { mode: 'tokens', trustedHosts: [], extraHost: null, trustedSettings: false }
				}
			}
		]);
	});

	it('mints a token on first enable rather than at install time', async () => {
		mocks.getSettings.mockReturnValue(settings({ remoteAccessToken: '' }));
		await syncRemoteServer();

		// A secret with no owner is not created before anyone asks for remote
		// access, and the freshly minted one is what the server gets.
		const minted = invocations('remote_start')[0].config.token;
		expect(minted).toMatch(/^[a-z0-9]{20}$/);
		// Kept in the secret store, not the settings.
		expect(invocations('secret_set')[0]).toEqual({ key: 'remote:token', value: minted });
		expect(mocks.updateSettings).toHaveBeenCalledWith({
			remoteAccessToken: '',
			remoteAccessTokenSaved: true
		});
	});

	it('tells the server who may chat without the link', async () => {
		mocks.getSettings.mockReturnValue(
			settings({ remoteAccessMode: 'trusted', remoteAccessTrustedHosts: ['laptop'] })
		);
		await syncRemoteServer();
		expect(invocations('remote_start')[0].config.access).toEqual({
			mode: 'trusted',
			trustedHosts: ['laptop'],
			extraHost: null,
			trustedSettings: false
		});
	});

	it('tells the server the name guests reach it by', async () => {
		mocks.getSettings.mockReturnValue(
			settings({ remoteAccessLinkHost: 'https://box.example.internal:8787/' })
		);
		await syncRemoteServer();
		expect(invocations('remote_start')[0].config.access.extraHost).toBe('box.example.internal');
	});

	it('survives a port that is already taken', async () => {
		vi.mocked(invoke).mockRejectedValue(new Error('address in use'));
		// Remote access stays off; the app does not come down with it.
		await expect(syncRemoteServer()).resolves.toBeNull();
	});
});

describe('the link the host hands out', () => {
	it('uses the LAN address, never localhost', () => {
		expect(remoteLink('192.168.1.50', 8787, 'abc')).toBe('https://192.168.1.50:8787/?invite=abc');
	});

	it('takes the link address however it was typed', () => {
		for (const typed of [
			'box.example.internal',
			' Box.Example.Internal. ',
			'box.example.internal:8787',
			'https://box.example.internal:8787/'
		]) {
			expect(linkHostName(typed), typed).toBe('box.example.internal');
		}
		expect(linkHostName('100.64.0.7')).toBe('100.64.0.7');
		expect(linkHostName('')).toBeNull();
		expect(linkHostName('not a name')).toBeNull();
	});

	it('in the window, names the link address or the LAN address on the port', () => {
		expect(guestBase('', '192.168.1.50', 8788)).toBe('https://192.168.1.50:8788');
		expect(guestBase('box.lan', '192.168.1.50', 8788)).toBe('https://box.lan:8788');
		// The window keeps the port even for a full URL, as it always has.
		expect(guestBase('https://box.lan/', null, 8788)).toBe('https://box.lan:8788');
		expect(guestBase('', null, 8788)).toBeNull();
	});

	it("on a server, uses the administrator's own address, unless it is loopback", () => {
		// Behind a reverse proxy: its public origin, with no port of the server's.
		expect(guestBase('', '10.0.0.5', 8788, 'https://chat.example.com')).toBe(
			'https://chat.example.com'
		);
		expect(guestBase('', '10.0.0.5', 8788, 'https://box.lan:8788')).toBe('https://box.lan:8788');
		for (const origin of [
			'https://localhost:8788',
			'https://127.0.0.1:8788',
			'https://[::1]:8788'
		]) {
			expect(guestBase('', '10.0.0.5', 8788, origin), origin).toBe('https://10.0.0.5:8788');
		}
		// A link address typed as a URL is kept as typed; a bare name gets the port.
		expect(guestBase('https://chat.example.com/', '10.0.0.5', 8788, 'https://localhost:8788')).toBe(
			'https://chat.example.com'
		);
		expect(guestBase('http://chat.example.com:8443', null, 8788, 'https://x.lan')).toBe(
			'https://chat.example.com:8443'
		);
		expect(guestBase('box.lan', null, 8788, 'https://x.lan')).toBe('https://box.lan:8788');
	});

	it('puts the token on the page', () => {
		expect(guestLink('https://chat.example.com/', 'abc')).toBe(
			'https://chat.example.com/?invite=abc'
		);
	});

	it('escapes a token that would break the query string', () => {
		expect(remoteLink('10.0.0.2', 80, 'a+b/c')).toBe('https://10.0.0.2:80/?invite=a%2Bb%2Fc');
	});

	it('mints tokens that are unguessable and URL-safe', () => {
		const tokens = new Set(Array.from({ length: 50 }, () => generateRemoteToken()));
		expect(tokens.size).toBe(50);
		for (const token of tokens) expect(token).toMatch(/^[a-z0-9]{20}$/);
	});

	it('draws the QR as one path rather than a thousand elements', () => {
		// A 2×2 with the top-left and bottom-right dark.
		const path = qrPath({ size: 2, modules: [true, false, false, true] });
		expect(path).toBe('M0 0h1v1h-1zM1 1h1v1h-1z');
	});
});

describe('a link that goes straight to the server', () => {
	it('names the server port, unlike a reverse proxy in front of it', () => {
		// A bare Link address gets the server's port: on a server listening on
		// this computer only, nobody else can open it.
		expect(namesServerPort(guestBase('demogorgon', null, 8790), 8790)).toBe(true);
		expect(namesServerPort('https://chat.example.com', 8790)).toBe(false);
		expect(namesServerPort('https://chat.example.com:8443', 8790)).toBe(false);
		expect(namesServerPort(null, 8790)).toBe(false);
	});
});

describe('a link address that names another port', () => {
	it('names the port only when it is not the one the server serves on', () => {
		expect(otherPortNamed('https://demogorgon.lan:8788', 8790)).toBe('8788');
		expect(otherPortNamed('https://demogorgon.lan:8790', 8790)).toBeNull();
		// A proxy's address with no port, and nothing set.
		expect(otherPortNamed('https://chat.example.com', 8790)).toBeNull();
		expect(otherPortNamed(null, 8790)).toBeNull();
		expect(otherPortNamed('not a url', 8790)).toBeNull();
	});
});
