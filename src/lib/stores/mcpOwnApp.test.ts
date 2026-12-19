import { invoke } from '@tauri-apps/api/core';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { McpServerConfig } from '#lib/ipc/gen/McpServerConfig.ts';
import {
	OWN_APP_KEY,
	clearOwnApp,
	hasOwnApp,
	ownAppRedirect,
	readGoogleClientFile,
	saveOwnApp,
	signsInAtGoogle
} from './mcpOwnApp';

function remote(over: Partial<McpServerConfig> = {}): McpServerConfig {
	return {
		id: 'srv-own',
		label: 'Asana',
		enabled: true,
		source: { kind: 'remote', url: 'https://mcp.asana.com/v2/mcp' },
		secrets: {},
		toolEnabled: {},
		proxyUse: 'auto',
		setupComplete: true,
		addonProjects: [],
		access: { chat: true, code: true, shell: false },
		...over
	};
}

beforeEach(() => {
	vi.mocked(invoke).mockReset();
	vi.mocked(invoke).mockResolvedValue(null);
});

describe('the user’s own app', () => {
	it('gives the redirect URL to register, on 127.0.0.1', () => {
		// Most services refused `localhost` when `127.0.0.1` was registered.
		expect(ownAppRedirect(53682)).toBe('http://127.0.0.1:53682/callback');
	});

	it('saves through Rust and lists its key, so removing the server deletes it', async () => {
		const next = await saveOwnApp(remote({ storedSecrets: ['oauth'] }), 'cid', '', 9000);
		expect(invoke).toHaveBeenCalledWith('mcp_remote_set_own_app', {
			id: 'srv-own',
			clientId: 'cid',
			// Blank keeps the saved one.
			clientSecret: null,
			port: 9000
		});
		expect(next.storedSecrets).toEqual(['oauth', OWN_APP_KEY]);
		expect(hasOwnApp(next)).toBe(true);
		// Saving again lists it once.
		expect((await saveOwnApp(next, 'cid', 's', 9000)).storedSecrets).toEqual([
			'oauth',
			OWN_APP_KEY
		]);
	});

	it('clearing drops the key', async () => {
		const next = await clearOwnApp(remote({ storedSecrets: [OWN_APP_KEY, 'oauth'] }));
		expect(invoke).toHaveBeenCalledWith('mcp_remote_clear_own_app', { id: 'srv-own' });
		expect(next.storedSecrets).toEqual(['oauth']);
	});

	it('leaves the config alone when Rust refuses it', async () => {
		vi.mocked(invoke).mockRejectedValue('Enter the app’s client ID.');
		await expect(saveOwnApp(remote(), ' ', '', 9000)).rejects.toBe('Enter the app’s client ID.');
	});
});

describe('an own app shared by a sign-in group', () => {
	it('is saved and cleared under the group, not the server', async () => {
		const grouped = remote({ signInGroup: 'g1' });
		await saveOwnApp(grouped, 'cid', '', 53682);
		expect(invoke).toHaveBeenCalledWith('mcp_remote_set_own_app', {
			id: 'g1',
			clientId: 'cid',
			clientSecret: null,
			port: 53682
		});
		await clearOwnApp(grouped);
		expect(invoke).toHaveBeenCalledWith('mcp_remote_clear_own_app', { id: 'g1' });
	});
});

describe("Google's client file", () => {
	it('gives a desktop client its ID and secret', () => {
		const file = JSON.stringify({
			installed: { client_id: 'c.apps.googleusercontent.com', client_secret: 's' }
		});
		expect(readGoogleClientFile(file)).toEqual({
			clientId: 'c.apps.googleusercontent.com',
			clientSecret: 's'
		});
	});

	it('refuses a web client, and anything else, saying what to do', () => {
		const web = JSON.stringify({ web: { client_id: 'c', client_secret: 's' } });
		expect(readGoogleClientFile(web)).toEqual({
			error: 'That is a web client. Make a Desktop app client and choose its file.'
		});
		expect(readGoogleClientFile('not json')).toHaveProperty('error');
		expect(readGoogleClientFile('{"installed":{}}')).toHaveProperty('error');
	});

	it('is asked for only by servers that sign in at Google', () => {
		const drive = remote({
			source: { kind: 'remote', url: 'https://drivemcp.googleapis.com/mcp/v1' }
		});
		expect(signsInAtGoogle(drive)).toBe(true);
		expect(signsInAtGoogle(remote())).toBe(false);
		const evil = remote({
			source: { kind: 'remote', url: 'https://googleapis.com.evil.test/mcp' }
		});
		expect(signsInAtGoogle(evil)).toBe(false);
	});
});
