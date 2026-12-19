import { describe, it, expect, vi, beforeEach } from 'vitest';
import type { McpServerConfig } from '#lib/ipc/gen/McpServerConfig.ts';

const state = await vi.hoisted(async () =>
	(await import('#lib/testing/invoke.ts')).fakeSecretStore()
);

const { unexpectedInvoke } = await vi.hoisted(() => import('#lib/testing/invoke.ts'));

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore(state.routes, unexpectedInvoke)
);

import { getSettings, setMcpServers } from './settings';
import {
	customEnvOf,
	customEnvProblem,
	forgetMcpSecrets,
	hasMcpSecret,
	migrateMcpSecrets,
	replaceCustomEnv,
	storeCustomEnv,
	storeMcpSecret
} from './mcpSecrets';
import { isStepSatisfied, setupStateOf } from './mcpSetup';

function server(over: Partial<McpServerConfig> = {}): McpServerConfig {
	return {
		id: 's1',
		label: 'GitHub',
		enabled: true,
		source: { kind: 'catalog', entryId: 'github' },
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
	state.reset();
	setMcpServers([]);
});

describe('MCP secrets', () => {
	it('are stored per server and key, with the config keeping only that one exists', async () => {
		const c = await storeMcpSecret(server(), 'token', 'ghp_abc');
		expect(state.stored.get('mcp:s1:token')).toBe('ghp_abc');
		expect(c.secrets.token).toBe('');
		expect(c.storedSecrets).toEqual(['token']);
		expect(hasMcpSecret(c, 'token')).toBe(true);
	});

	it('satisfy a setup step once stored', async () => {
		const c = await storeMcpSecret(server(), 'token', 'ghp_abc');
		const step = {
			kind: 'secret',
			key: 'token',
			label: 'Token',
			help: null,
			optional: false
		} as const;
		expect(isStepSatisfied(step as never, setupStateOf(c, [], []), 0)).toBe(true);
	});

	it('never stay in the settings, even where nothing lasts', async () => {
		// Rust keeps it in memory for the session then.
		state.available = false;
		const c = await storeMcpSecret(server(), 'token', 'ghp_abc');
		expect(c.secrets.token).not.toBe('ghp_abc');
		expect(c.storedSecrets).toEqual(['token']);
		expect([...state.stored.values()]).toContain('ghp_abc');
	});

	it('are deleted with the server', async () => {
		const c = await storeMcpSecret(server(), 'token', 'ghp_abc');
		await forgetMcpSecrets(c);
		expect(state.stored.size).toBe(0);
	});

	it("are deleted from a sign-in group's key, unless the group still uses them", async () => {
		const grouped = server({ signInGroup: 'g1', storedSecrets: ['oauth', 'oauthClient'] });
		state.stored.set('mcp:g1:oauth', 'tokens');
		state.stored.set('mcp:g1:oauthClient', 'client');
		await forgetMcpSecrets(grouped, true);
		expect(state.stored.size).toBe(2);
		await forgetMcpSecrets(grouped);
		expect(state.stored.size).toBe(0);
	});

	it('move out of the settings at startup, once', async () => {
		setMcpServers([server({ secrets: { token: 'ghp_old', empty: '' } })]);
		await migrateMcpSecrets();
		const [s] = getSettings().integrations.mcp.servers;
		expect(s.secrets).toEqual({ token: '', empty: '' });
		expect(s.storedSecrets).toEqual(['token']);
		expect(state.stored.get('mcp:s1:token')).toBe('ghp_old');

		state.stored.clear();
		await migrateMcpSecrets();
		expect(state.stored.size).toBe(0);
	});

	it('stay in the settings when the store refuses them, and move on a later start', async () => {
		vi.spyOn(console, 'warn').mockImplementation(() => {});
		setMcpServers([server({ secrets: { token: 'ghp_old', other: 'k_old' } })]);
		state.failKey = 'mcp:s1:token';
		await migrateMcpSecrets();
		let [s] = getSettings().integrations.mcp.servers;
		expect(s.secrets).toEqual({ token: 'ghp_old', other: '' });
		expect(s.storedSecrets).toEqual(['other']);

		state.failKey = '';
		await migrateMcpSecrets();
		[s] = getSettings().integrations.mcp.servers;
		expect(s.secrets).toEqual({ token: '', other: '' });
		expect(s.storedSecrets).toEqual(['other', 'token']);
		expect(state.stored.get('mcp:s1:token')).toBe('ghp_old');
	});

	it('stay in the settings where no store works', async () => {
		state.available = false;
		setMcpServers([server({ secrets: { token: 'ghp_old' } })]);
		await migrateMcpSecrets();
		expect(getSettings().integrations.mcp.servers[0].secrets.token).toBe('ghp_old');
		expect(state.stored.size).toBe(0);
	});

	it("keep a custom server's variables in the store under env: keys", async () => {
		const c = await storeCustomEnv(server({ source: { kind: 'custom', program: 'x', args: [] } }), [
			{ name: ' API_KEY ', value: 'sk_1' },
			{ name: '', value: '' }
		]);
		expect(state.stored.get('mcp:s1:env:API_KEY')).toBe('sk_1');
		expect(c.secrets).toEqual({ 'env:API_KEY': '' });
		expect(c.storedSecrets).toEqual(['env:API_KEY']);
	});

	it('are edited in place: removed ones deleted, blank kept ones left alone', async () => {
		const custom = server({ source: { kind: 'custom', program: 'x', args: [] } });
		const before = await storeCustomEnv(custom, [
			{ name: 'KEEP', value: 'k1' },
			{ name: 'CHANGE', value: 'c1' },
			{ name: 'DROP', value: 'd1' }
		]);
		const rows = customEnvOf(before);
		expect(rows.map((r) => r.name).sort()).toEqual(['CHANGE', 'DROP', 'KEEP']);
		expect(rows.every((r) => r.kept && r.value === '')).toBe(true);

		const after = await replaceCustomEnv(before, [
			{ name: 'KEEP', value: '', kept: true },
			{ name: 'CHANGE', value: 'c2', kept: true },
			{ name: 'NEW', value: 'n1' },
			// Removed, then added again with no value: gone.
			{ name: 'DROP', value: '' }
		]);
		expect(Object.fromEntries(state.stored)).toEqual({
			'mcp:s1:env:KEEP': 'k1',
			'mcp:s1:env:CHANGE': 'c2',
			'mcp:s1:env:NEW': 'n1'
		});
		expect(Object.keys(after.secrets).sort()).toEqual(['env:CHANGE', 'env:KEEP', 'env:NEW']);
		expect([...(after.storedSecrets ?? [])].sort()).toEqual(['env:CHANGE', 'env:KEEP', 'env:NEW']);
	});

	it('refuse a variable name the server could not be given', () => {
		expect(customEnvProblem([{ name: 'API_KEY', value: 'x' }])).toBeNull();
		expect(customEnvProblem([{ name: '', value: '' }])).toBeNull();
		expect(customEnvProblem([{ name: '1KEY', value: 'x' }])).toMatch(/not a variable name/);
		expect(customEnvProblem([{ name: '', value: 'x' }])).toMatch(/not a variable name/);
		expect(
			customEnvProblem([
				{ name: 'A', value: '1' },
				{ name: 'A', value: '2' }
			])
		).toMatch(/twice/);
	});
});
