import { invoke } from '@tauri-apps/api/core';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { McpServerConfig } from '#lib/ipc/gen/McpServerConfig.ts';
import { OWN_APP_KEY, clearOwnApp, hasOwnApp, ownAppRedirect, saveOwnApp } from './mcpOwnApp';

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore()
);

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
