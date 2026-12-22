import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { McpServerConfig } from '#lib/ipc/gen/McpServerConfig.ts';
import { reply, toolError } from '#lib/home/github.fixtures.ts';

/** `get_me`, as github-mcp-server v1.12.0 sends it. */
const GET_ME = { login: 'octocat', id: 583231, profile_url: 'https://github.com/octocat' };

const m = vi.hoisted(() => ({
	servers: [] as Partial<McpServerConfig>[],
	status: { type: 'Ready' } as { type: string },
	calls: [] as { name: string; arguments: Record<string, unknown> }[],
	answer: (() => null) as (name: string, args: Record<string, unknown>) => unknown
}));
vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore(
		{},
		(_cmd: string, a: { name: string; arguments: Record<string, unknown> }) => {
			m.calls.push({ name: a.name, arguments: a.arguments });
			return m.answer(a.name, a.arguments);
		}
	)
);
vi.mock('#lib/stores/settings.ts', async (importOriginal) =>
	(await import('#lib/testing/settings.ts')).mockSettingsModule(importOriginal, {
		settings: () => ({ integrations: { mcp: { servers: m.servers } } })
	})
);
vi.mock('#lib/stores/mcpServers.svelte.ts', () => ({
	mcpState: () => ({ status: m.status })
}));

import { _resetForTests, ownerLogin } from './requests';

const github = { id: 'gh', enabled: true, source: { kind: 'catalog', entryId: 'github' } };
const names = () => m.calls.map((c) => c.name);

beforeEach(() => {
	_resetForTests();
	m.servers = [github as Partial<McpServerConfig>];
	m.status = { type: 'Ready' };
	m.calls = [];
	m.answer = () => {
		throw new Error('unexpected call');
	};
});

describe('ownerLogin', () => {
	it('asks once while the server stays ready', async () => {
		m.answer = () => reply(GET_ME);
		expect(await ownerLogin()).toBe('octocat');
		expect(await ownerLogin()).toBe('octocat');
		expect(names()).toEqual(['get_me']);
	});

	it('asks again after the server restarts', async () => {
		m.answer = () => reply(GET_ME);
		await ownerLogin();
		m.status = { type: 'Stopped' };
		m.answer = () => toolError('server not running');
		await expect(ownerLogin()).rejects.toThrow('server not running');
		m.status = { type: 'Ready' };
		m.answer = () => reply({ ...GET_ME, login: 'other' });
		expect(await ownerLogin()).toBe('other');
	});
});
