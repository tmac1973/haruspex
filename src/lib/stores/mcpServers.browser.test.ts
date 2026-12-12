import { describe, it, expect, vi, afterEach } from 'vitest';
import type { McpServerConfig } from '#lib/ipc/gen/McpServerConfig.ts';
import { __setTransportRuntimeForTest } from '#lib/ipc/transport.ts';
import { mcpState, showRunningMcpServers, startMcpServer } from './mcpServers.svelte';

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore()
);

function config(over: Partial<McpServerConfig> = {}): McpServerConfig {
	return {
		id: 'srv-b',
		label: 'Weather',
		enabled: true,
		source: { kind: 'catalog', entryId: 'weather' },
		secrets: { apiKey: 'key-ref' },
		toolEnabled: {},
		proxyUse: 'auto',
		setupComplete: true,
		addonProjects: [],
		access: { chat: true, code: true, shell: false },
		...over
	};
}

/** Answers `/api/v1/rpc/{cmd}` from `replies`, recording each call's body. */
function host(replies: Record<string, unknown>): Array<[string, unknown]> {
	const calls: Array<[string, unknown]> = [];
	vi.stubGlobal(
		'fetch',
		vi.fn(async (url: string, init: RequestInit) => {
			const cmd = decodeURIComponent(url.split('/').pop() ?? '');
			calls.push([cmd, JSON.parse(String(init.body))]);
			const reply =
				typeof replies[cmd] === 'function' ? (replies[cmd] as () => unknown)() : replies[cmd];
			return new Response(JSON.stringify(reply ?? null), { status: 200 });
		})
	);
	return calls;
}

afterEach(() => {
	__setTransportRuntimeForTest(null);
	vi.unstubAllGlobals();
});

describe('MCP servers in a browser', () => {
	it('starts a server by its id alone, never its configuration', async () => {
		__setTransportRuntimeForTest('browser');
		let started = false;
		const calls = host({
			mcp_server_status: () => (started ? { type: 'Ready' } : { type: 'Stopped' }),
			mcp_start_server: () => {
				started = true;
				return null;
			},
			mcp_connection_info: null,
			mcp_list_tools: [],
			mcp_installed_manifests: {}
		});
		await startMcpServer(config(), null);
		const start = calls.find(([cmd]) => cmd === 'mcp_start_server');
		expect(start?.[1]).toEqual({ id: 'srv-b' });
		expect(mcpState('srv-b').status.type).toBe('Ready');
	});

	it('shows the servers the host already runs, and the state of the rest', async () => {
		__setTransportRuntimeForTest('browser');
		host({
			mcp_server_status: (() => {
				const answers = [{ type: 'Ready' }, { type: 'Stopped' }];
				return () => answers.shift();
			})(),
			mcp_connection_info: null,
			mcp_list_tools: [{ name: 'forecast', description: 'd', inputSchema: {} }],
			mcp_installed_manifests: {}
		});
		await showRunningMcpServers([config({ id: 'srv-up' }), config({ id: 'srv-down' })], []);
		expect(mcpState('srv-up').status.type).toBe('Ready');
		expect(mcpState('srv-up').tools.map((t) => t.name)).toEqual(['forecast']);
		expect(mcpState('srv-down').status.type).toBe('Stopped');
	});
});
