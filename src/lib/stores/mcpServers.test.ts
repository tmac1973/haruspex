import { invoke } from '@tauri-apps/api/core';
import { describe, it, expect, beforeEach, vi } from 'vitest';
import type { McpServerConfig } from '#lib/ipc/gen/McpServerConfig.ts';
import type { CatalogEntry } from '#lib/ipc/gen/CatalogEntry.ts';
import type { McpToolDescriptor } from '#lib/ipc/gen/McpToolDescriptor.ts';
import { IPC } from '#lib/ipc/commands.ts';
import {
	catalogEntryId,
	companionWarning,
	installedDefaultTools,
	isSignedIn,
	loadInstalledManifests,
	OAUTH_KEY,
	signInMcpServer,
	signOutMcpServer,
	startConfiguredMcpServers,
	mcpState,
	probeCompanion,
	refreshMcpTools,
	removeMcpServer,
	startEnabledMcpServers,
	startMcpServer,
	statusLabel,
	stopMcpServer,
	type McpRuntimeState
} from './mcpServers.svelte';
import { registeredMcpToolNames } from '#lib/agent/tools/mcp.ts';
import { mcpDefaultTools } from '#lib/agent/tools/_mcpNames.ts';
import { setMcpServers } from './settings';
import { isAlwaysAllowed, rememberAlwaysAllow } from './mcpApproval.svelte';
import { invokeRouter } from '#lib/testing/invoke.ts';

const ID = 'srv-1';

function config(over: Partial<McpServerConfig> = {}): McpServerConfig {
	return {
		id: ID,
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

function entry(over: Partial<CatalogEntry> = {}): CatalogEntry {
	return {
		id: 'github',
		name: 'GitHub',
		description: 'd',
		homepage: 'h',
		acquisition: { kind: 'npm', package: 'p', version: '1.0.0', bin: 'p/i.js' },
		command: { args: [], env: {}, files: {}, passDisplay: false },
		defaultTools: ['search'],
		setup: [],
		companion: null,
		provenance: null,
		blockedVersions: [],
		...over
	};
}

const TOOLS: McpToolDescriptor[] = [
	{
		name: 'search',
		title: null,
		description: 'search things',
		inputSchema: { type: 'object' },
		annotations: null
	}
];

const CONNECTION = {
	era: 'modern',
	protocolVersion: '2026-07-28',
	serverName: 'github',
	serverVersion: '1.0.0',
	instructions: null
};

/** Wire up the happy path: spawn config, start, connection info, tool list. */
function mockHappyStart(): void {
	vi.mocked(invoke).mockImplementation(
		invokeRouter({ mcp_connection_info: CONNECTION, mcp_list_tools: TOOLS })
	);
}

beforeEach(async () => {
	vi.mocked(invoke).mockReset();
	vi.mocked(invoke).mockResolvedValue(null);
	await stopMcpServer(ID);
});

describe('starting a server', () => {
	it('reaches ready and registers its tools', async () => {
		mockHappyStart();
		await startMcpServer(config(), entry());

		const state = mcpState(ID);
		expect(state.status.type).toBe('Ready');
		expect(state.connection?.protocolVersion).toBe('2026-07-28');
		expect(state.tools).toHaveLength(1);
		expect(registeredMcpToolNames()).toContain('mcp__srv-1__search');
	});

	it('shows the protocol version in the status line', async () => {
		mockHappyStart();
		await startMcpServer(config(), entry());
		expect(statusLabel(mcpState(ID))).toBe('Running · MCP 2026-07-28');
	});

	it('lands in error with the reason when the spawn config is refused', async () => {
		// The unfinished-setup case: refusing here is what turns "it did
		// nothing" into a sentence the user can act on.
		vi.mocked(invoke).mockRejectedValue('GitHub has not finished its setup');
		await startMcpServer(config({ setupComplete: false }), entry());

		const state = mcpState(ID);
		expect(state.status.type).toBe('Error');
		expect(state.error).toContain('has not finished its setup');
		expect(state.busy).toBe(false);
	});

	it('stops with the reason, not a failure, when its version is blocked', async () => {
		vi.mocked(invoke).mockRejectedValue("BLOCKED_VERSION:Runs any page's script.");
		await startMcpServer(config(), entry());

		const state = mcpState(ID);
		expect(state.blockedReason).toBe("Runs any page's script.");
		expect(state.error).toBeNull();
		expect(statusLabel(state)).toBe('Stopped');
		expect(registeredMcpToolNames()).not.toContain('mcp__srv-1__search');

		// The next start clears it, so an update that fixed it leaves no trace.
		mockHappyStart();
		await startMcpServer(config(), entry());
		expect(mcpState(ID).blockedReason).toBeNull();
	});

	it('registers no tools when a later step fails', async () => {
		// A partial success is a server that looks running with no tools, which
		// is the worst of both: the row says fine and the model has nothing.
		vi.mocked(invoke).mockImplementation(
			invokeRouter({
				mcp_list_tools: () => {
					throw 'tools/list failed';
				}
			})
		);
		await startMcpServer(config(), entry());

		expect(mcpState(ID).status.type).toBe('Error');
		expect(registeredMcpToolNames()).not.toContain('mcp__srv-1__search');
	});
});

describe('a backend that outlived the frontend', () => {
	it('adopts a running server instead of failing to start it again', async () => {
		// `make dev` reloads the frontend and leaves the Rust supervisor running.
		// Without this the card read "Failed: already running" next to a server
		// that was working, and — worse — no tools were registered at all.
		vi.mocked(invoke).mockImplementation(
			invokeRouter({
				mcp_server_status: { type: 'Ready' },
				mcp_connection_info: CONNECTION,
				mcp_list_tools: TOOLS
			})
		);

		await startMcpServer(config(), entry());

		const called = vi.mocked(invoke).mock.calls.map((c) => c[0]);
		expect(called).not.toContain(IPC.mcp_start_server);
		expect(mcpState(ID).status.type).toBe('Ready');
		expect(mcpState(ID).connection?.protocolVersion).toBe('2026-07-28');
		expect(registeredMcpToolNames()).toContain('mcp__srv-1__search');
		await stopMcpServer(ID);
	});

	it('starts normally when the backend has nothing running', async () => {
		vi.mocked(invoke).mockImplementation(
			invokeRouter({ mcp_server_status: { type: 'Stopped' }, mcp_list_tools: TOOLS })
		);

		await startMcpServer(config(), entry());
		expect(vi.mocked(invoke).mock.calls.map((c) => c[0])).toContain(IPC.mcp_start_server);
		await stopMcpServer(ID);
	});

	it('does not adopt a server the backend reports as failed', async () => {
		// Ready is the only state worth taking over. Adopting an Error would
		// hide the failure behind a card that claims to be running.
		vi.mocked(invoke).mockImplementation(
			invokeRouter({
				mcp_server_status: { type: 'Error', message: 'it died' },
				mcp_start_server: () => {
					throw 'still broken';
				}
			})
		);

		await startMcpServer(config(), entry());
		expect(mcpState(ID).status.type).toBe('Error');
	});

	/** The backend answers `mcp_server_status` with each of these in turn. */
	function statusesInTurn(...types: string[]): () => { type: string } {
		let i = 0;
		return () => ({ type: types[Math.min(i++, types.length - 1)] });
	}

	it('waits out a start the backend has under way, then adopts it', async () => {
		// A reload that lands while the server is still negotiating: starting
		// it again is refused, and the card read "Failed: already running".
		vi.mocked(invoke).mockImplementation(
			invokeRouter({
				mcp_server_status: statusesInTurn('Starting', 'Starting', 'Ready'),
				mcp_connection_info: CONNECTION,
				mcp_list_tools: TOOLS
			})
		);

		await startMcpServer(config(), entry());

		expect(vi.mocked(invoke).mock.calls.map((c) => c[0])).not.toContain(IPC.mcp_start_server);
		expect(mcpState(ID).status.type).toBe('Ready');
		expect(registeredMcpToolNames()).toContain('mcp__srv-1__search');
		await stopMcpServer(ID);
	});

	it('starts it afresh when the start under way fails', async () => {
		vi.mocked(invoke).mockImplementation(
			invokeRouter({
				mcp_server_status: statusesInTurn('Starting', 'Error'),
				mcp_connection_info: CONNECTION,
				mcp_list_tools: TOOLS
			})
		);

		await startMcpServer(config(), entry());

		expect(vi.mocked(invoke).mock.calls.map((c) => c[0])).toContain(IPC.mcp_start_server);
		expect(mcpState(ID).status.type).toBe('Ready');
		await stopMcpServer(ID);
	});

	it('stops waiting after the backend’s own deadline has passed', async () => {
		vi.useFakeTimers();
		try {
			vi.mocked(invoke).mockImplementation(
				invokeRouter({
					mcp_server_status: { type: 'Starting' },
					mcp_start_server: () => {
						throw 'server srv-1 is already running';
					}
				})
			);
			const started = startMcpServer(config(), entry());
			await vi.advanceTimersByTimeAsync(26_000);
			await started;
			expect(mcpState(ID).status.type).toBe('Error');
		} finally {
			vi.useRealTimers();
		}
	});
});

describe('a server that changes its toolset while running', () => {
	// Godot gates 27 of its 29 toolsets off and reveals one when the model
	// calls godot_enable_toolset. Without this the newly exposed tools stay
	// invisible until the server is restarted.
	const MORE: McpToolDescriptor[] = [
		...TOOLS,
		{
			name: 'create_node',
			title: null,
			description: 'makes a node',
			inputSchema: { type: 'object', properties: {} },
			annotations: null
		}
	];

	it('picks up tools that appeared after it started', async () => {
		mockHappyStart();
		await startMcpServer(config(), entry());
		expect(registeredMcpToolNames()).not.toContain('mcp__srv-1__create_node');

		vi.mocked(invoke).mockImplementation(invokeRouter({ mcp_list_tools: MORE }));
		await refreshMcpTools(ID);

		expect(mcpState(ID).tools).toHaveLength(2);
		expect(registeredMcpToolNames()).toContain('mcp__srv-1__create_node');
	});

	it('keeps the catalog defaults, so a new tool is not silently enabled', async () => {
		// The defaults were recorded when the server first registered; the
		// notification carries nothing but an id. Re-registering with an empty
		// default list would leave every newly revealed tool resolving as
		// disabled — or, worse, change what the user had chosen.
		mockHappyStart();
		await startMcpServer(config(), entry());
		expect(mcpDefaultTools(ID)).toEqual(['search']);

		vi.mocked(invoke).mockImplementation(invokeRouter({ mcp_list_tools: MORE }));
		await refreshMcpTools(ID);

		expect(mcpDefaultTools(ID)).toEqual(['search']);
	});

	it('withdraws tools that went away', async () => {
		// godot_disable_toolset shrinks the surface. A refresh that only ever
		// added would leave the model holding schemas it can no longer call.
		mockHappyStart();
		await startMcpServer(config(), entry());
		expect(registeredMcpToolNames()).toContain('mcp__srv-1__search');

		vi.mocked(invoke).mockImplementation(invokeRouter({ mcp_list_tools: [] }));
		await refreshMcpTools(ID);

		expect(registeredMcpToolNames()).not.toContain('mcp__srv-1__search');
	});

	it('does nothing for a server it has never started', async () => {
		// The notification can outlive the server: re-registering here would
		// resurrect tools for something that is gone.
		vi.mocked(invoke).mockClear();
		await refreshMcpTools('never-started');
		expect(invoke).not.toHaveBeenCalled();
	});

	it('leaves the row alone when the refresh fails', async () => {
		// The server went away mid-refresh. Its own stop path withdraws the
		// tools; an error here would mark a healthy row broken.
		mockHappyStart();
		await startMcpServer(config(), entry());

		vi.mocked(invoke).mockRejectedValue('server is not connected');
		await refreshMcpTools(ID);

		expect(mcpState(ID).status.type).toBe('Ready');
		expect(mcpState(ID).error).toBeNull();
	});

	it('asks for a sign-in when a call was refused for one', async () => {
		// Google's Workspace servers list their tools for anyone and refuse
		// the first call; Rust then stops the server and announces a change.
		mockHappyStart();
		await startMcpServer(config(), entry());
		expect(registeredMcpToolNames()).toContain('mcp__srv-1__search');

		vi.mocked(invoke).mockRejectedValue('SIGN_IN_REQUIRED:This server needs you to sign in.');
		await refreshMcpTools(ID);

		const state = mcpState(ID);
		expect(state.signInNeeded).toBe(`${config().label} needs you to sign in.`);
		expect(state.error).toBeNull();
		expect(statusLabel(state)).toBe('Stopped');
		expect(registeredMcpToolNames()).not.toContain('mcp__srv-1__search');
	});
});

describe('what was installed', () => {
	const INSTALLED_ID = 'srv-installed';
	const installed = config({ id: INSTALLED_ID });

	beforeEach(async () => {
		// A removed server's manifest goes with it, so each test starts clean.
		vi.mocked(invoke).mockResolvedValue(null);
		await removeMcpServer(INSTALLED_ID);
	});

	it("registers the installed entry's default tools, not the current catalog's", async () => {
		// The release bumped the pin and changed the defaults; the old package
		// is still what runs.
		vi.mocked(invoke).mockImplementation(
			invokeRouter({
				mcp_connection_info: CONNECTION,
				mcp_list_tools: TOOLS,
				mcp_installed_manifests: {
					[INSTALLED_ID]: {
						schema: 1,
						entry: entry({ defaultTools: [] }),
						packageFiles: [],
						installedAt: '2026-11-02T00:00:00Z'
					}
				}
			})
		);
		await startMcpServer(installed, entry({ defaultTools: ['search'] }));

		expect(mcpDefaultTools(INSTALLED_ID)).toEqual([]);
		expect(installedDefaultTools(INSTALLED_ID, entry())).toEqual([]);
	});

	it('turns on every tool marked read-only when the entry says so, a later one too', async () => {
		const marked = (name: string, readOnlyHint: boolean): McpToolDescriptor => ({
			...TOOLS[0],
			name,
			annotations: { title: null, readOnlyHint } as McpToolDescriptor['annotations']
		});
		const listing = (tools: McpToolDescriptor[]) =>
			vi
				.mocked(invoke)
				.mockImplementation(
					invokeRouter({ mcp_connection_info: CONNECTION, mcp_list_tools: tools })
				);
		listing([marked('status', true), marked('exec', false)]);
		const readOnly = entry({ defaultTools: ['promote'], readOnlyToolsOn: true });
		await startMcpServer(config(), readOnly);
		expect(mcpDefaultTools(ID)).toEqual(['promote', 'status']);

		listing([marked('status', true), marked('exec', false), marked('new_one', true)]);
		await refreshMcpTools(ID);
		expect(mcpDefaultTools(ID)).toContain('new_one');
		expect(mcpDefaultTools(ID)).not.toContain('exec');
	});

	it('falls back to the catalog when nothing is known about the install', async () => {
		mockHappyStart();
		await startMcpServer(installed, entry({ defaultTools: ['search'] }));

		expect(mcpDefaultTools(INSTALLED_ID)).toEqual(['search']);
	});

	it('asks only about catalog servers', async () => {
		await loadInstalledManifests([
			config({ id: 'c', source: { kind: 'custom', program: 'x', args: [] } })
		]);
		expect(invoke).not.toHaveBeenCalledWith('mcp_installed_manifests', expect.anything());

		await loadInstalledManifests([installed]);
		expect(invoke).toHaveBeenCalledWith('mcp_installed_manifests', { servers: [installed] });
	});
});

describe('stopping a server', () => {
	it('withdraws its tools and clears the connection', async () => {
		mockHappyStart();
		await startMcpServer(config(), entry());
		expect(registeredMcpToolNames()).toContain('mcp__srv-1__search');

		vi.mocked(invoke).mockResolvedValue(null);
		await stopMcpServer(ID);

		const state = mcpState(ID);
		expect(state.status.type).toBe('Stopped');
		expect(state.connection).toBeNull();
		expect(state.tools).toEqual([]);
		expect(registeredMcpToolNames()).not.toContain('mcp__srv-1__search');
	});

	it('withdraws the tools even when the stop itself fails', async () => {
		// The agent must never be able to call into a server we have given up
		// on, whatever the backend said.
		mockHappyStart();
		await startMcpServer(config(), entry());

		vi.mocked(invoke).mockRejectedValue('kill failed');
		await stopMcpServer(ID);

		expect(mcpState(ID).status.type).toBe('Error');
		expect(registeredMcpToolNames()).not.toContain('mcp__srv-1__search');
	});
});

describe('removing a server', () => {
	it('forgets the approvals the user gave it', async () => {
		// The same id can come back from a reinstall with a different toolset.
		// Inheriting "always allow" would approve tools the user never saw.
		rememberAlwaysAllow(ID, 'create_issue');
		expect(isAlwaysAllowed(ID, 'create_issue')).toBe(true);

		vi.mocked(invoke).mockResolvedValue(null);
		await removeMcpServer(ID);

		expect(isAlwaysAllowed(ID, 'create_issue')).toBe(false);
	});
});

describe('proxy handling', () => {
	it('sends the proxy with a stdio spawn, so the child can be told about it', async () => {
		// A stdio server makes its own outbound calls; the proxy is composed
		// into its environment rather than inherited. Best effort — whether the
		// server honours it is up to its author.
		mockHappyStart();
		await startMcpServer(config(), entry());
		const call = vi.mocked(invoke).mock.calls.find((c) => c[0] === IPC.mcp_start_server);
		expect(call?.[1]).toHaveProperty('proxy');
		await stopMcpServer(ID);
	});
});

describe('remote servers', () => {
	const remote = (over: Partial<McpServerConfig> = {}): McpServerConfig =>
		config({
			id: 'remote-1',
			label: 'mcp.example.test',
			source: { kind: 'remote', url: 'https://mcp.example.test/mcp' },
			...over
		});

	it('takes the remote path rather than asking for a spawn config', async () => {
		// A remote server has no program, arguments or environment. Threading an
		// empty spawn config through the stdio path would mean every caller
		// carrying a shape that means nothing for half its cases.
		vi.mocked(invoke).mockImplementation(invokeRouter({ mcp_list_tools: [] }));
		await startMcpServer(remote(), null);

		const called = vi.mocked(invoke).mock.calls.map((c) => c[0]);
		expect(called).toContain(IPC.mcp_connect_remote_server);
		expect(called).not.toContain(IPC.mcp_start_server);
		expect(mcpState('remote-1').status.type).toBe('Ready');
		await stopMcpServer('remote-1');
	});

	it('carries the per-server proxy override to the backend', async () => {
		// The escape hatch for the cases an address cannot decide: a public host
		// the user wants reached direct, or an internal one that does need the
		// proxy despite the bypass rules.
		vi.mocked(invoke).mockResolvedValue(null);
		await startMcpServer(remote({ id: 'remote-4', proxyUse: 'never' }), null);
		const call = vi.mocked(invoke).mock.calls.find((c) => c[0] === IPC.mcp_connect_remote_server);
		expect((call?.[1] as { config: McpServerConfig }).config.proxyUse).toBe('never');
		await stopMcpServer('remote-4');
	});

	it('sends the configured proxy with the connection', async () => {
		// A user who configured a proxy — often the whole reason they did —
		// must not find that MCP quietly connects direct.
		vi.mocked(invoke).mockResolvedValue(null);
		await startMcpServer(remote({ id: 'remote-2' }), null);
		const call = vi.mocked(invoke).mock.calls.find((c) => c[0] === IPC.mcp_connect_remote_server);
		expect(call?.[1]).toHaveProperty('proxy');
		await stopMcpServer('remote-2');
	});

	it('lands in error with the reason when the host is unreachable', async () => {
		vi.mocked(invoke).mockRejectedValue('mcp.example.test did not answer within 20s');
		await startMcpServer(remote({ id: 'remote-3' }), null);
		expect(mcpState('remote-3').error).toContain('did not answer');
	});
});

describe('signing in to a remote server', () => {
	const remote = (over: Partial<McpServerConfig> = {}): McpServerConfig =>
		config({
			id: 'remote-oauth',
			label: 'Linear',
			source: { kind: 'remote', url: 'https://mcp.linear.app/mcp' },
			...over
		});

	it('stops with a sign-in prompt, not a failure, when the server asks for one', async () => {
		vi.mocked(invoke).mockRejectedValue('SIGN_IN_REQUIRED:Linear needs you to sign in.');
		await startMcpServer(remote(), null);

		const state = mcpState('remote-oauth');
		expect(state.signInNeeded).toBe('Linear needs you to sign in.');
		expect(state.error).toBeNull();
		expect(statusLabel(state)).toBe('Stopped');

		// The next start clears it, so a sign-in that worked leaves no trace.
		vi.mocked(invoke).mockImplementation(invokeRouter({ mcp_list_tools: [] }));
		await startMcpServer(remote(), null);
		expect(mcpState('remote-oauth').signInNeeded).toBeNull();
		await stopMcpServer('remote-oauth');
	});

	it('lists the sign-in key once the browser sign-in finished', async () => {
		vi.mocked(invoke).mockResolvedValue(null);
		const before = remote({ storedSecrets: ['remoteToken'] });
		const after = await signInMcpServer(before);

		expect(vi.mocked(invoke).mock.calls.map((c) => c[0])).toContain(IPC.mcp_remote_sign_in);
		expect(after.storedSecrets).toEqual(['remoteToken', OAUTH_KEY]);
		expect(isSignedIn(after)).toBe(true);
		expect(isSignedIn(before)).toBe(false);
		// Signing in twice lists it once.
		expect((await signInMcpServer(after)).storedSecrets).toEqual(['remoteToken', OAUTH_KEY]);
	});

	it('saves nothing when the sign-in fails', async () => {
		vi.mocked(invoke).mockRejectedValue('Sign-in was cancelled.');
		await expect(signInMcpServer(remote())).rejects.toBe('Sign-in was cancelled.');
		expect(mcpState('remote-oauth').busy).toBe(false);
	});

	it('signing out forgets the tokens, drops the key and says whether the service revoked', async () => {
		vi.mocked(invoke).mockImplementation(invokeRouter({ mcp_remote_sign_out: true }));
		const { next, revoked } = await signOutMcpServer(remote({ storedSecrets: [OAUTH_KEY] }));
		const call = vi.mocked(invoke).mock.calls.find((c) => c[0] === IPC.mcp_remote_sign_out);
		// The URL and proxy go with it, so Rust can reach the service to revoke.
		expect(call?.[1]).toHaveProperty('config');
		expect(call?.[1]).toHaveProperty('proxy');
		expect(isSignedIn(next)).toBe(false);
		expect(revoked).toBe(true);
	});

	it('removing a signed-in server ends the sign-in, even one never started', async () => {
		vi.mocked(invoke).mockResolvedValue(null);
		await removeMcpServer(
			'never-started',
			remote({ id: 'never-started', storedSecrets: [OAUTH_KEY] })
		);
		const called = vi.mocked(invoke).mock.calls.map((c) => c[0]);
		expect(called).toContain(IPC.mcp_remote_sign_out);
		// Its stored secrets go too: the key lives at mcp:<id>:oauth.
		expect(called).toContain(IPC.secret_delete);
	});

	it('removing one of a sign-in group leaves the sign-in its peers use', async () => {
		vi.mocked(invoke).mockResolvedValue(null);
		await removeMcpServer(
			'grouped-1',
			remote({ id: 'grouped-1', signInGroup: 'g1', storedSecrets: [OAUTH_KEY] }),
			true
		);
		const called = vi.mocked(invoke).mock.calls.map((c) => c[0]);
		expect(called).not.toContain(IPC.mcp_remote_sign_out);
		expect(called).not.toContain(IPC.secret_delete);
	});

	it('a failed revocation does not stop the removal', async () => {
		vi.mocked(invoke).mockImplementation(
			invokeRouter({
				mcp_remote_sign_out: () => {
					throw 'offline';
				}
			})
		);
		await removeMcpServer('offline-1', remote({ id: 'offline-1', storedSecrets: [OAUTH_KEY] }));
		expect(vi.mocked(invoke).mock.calls.map((c) => c[0])).toContain(IPC.secret_delete);
	});
});

describe('starting everything on launch', () => {
	it('carries on past a failure so one broken server does not hide the rest', async () => {
		const first = config({ id: 'a', label: 'A' });
		const second = config({ id: 'b', label: 'B' });
		vi.mocked(invoke).mockImplementation(
			invokeRouter({
				mcp_start_server: (args) => {
					if ((args?.config as { id?: string } | undefined)?.id === 'a') throw 'a is broken';
					return null;
				},
				mcp_list_tools: []
			})
		);

		await startEnabledMcpServers([first, second], [entry()]);

		expect(mcpState('a').status.type).toBe('Error');
		expect(mcpState('b').status.type).toBe('Ready');
		await stopMcpServer('a');
		await stopMcpServer('b');
	});

	it("gives a hosted server added from the catalog its entry's default tools", async () => {
		// Otherwise a restart would turn every Notion tool off.
		const notion = entry({
			id: 'notion',
			acquisition: { kind: 'remote', url: 'https://mcp.notion.com/mcp' },
			defaultTools: ['search']
		});
		const hosted = config({
			id: 'hosted-1',
			source: { kind: 'remote', url: 'https://mcp.notion.com/mcp', entryId: 'notion' }
		});
		vi.mocked(invoke).mockImplementation(invokeRouter({ mcp_list_tools: TOOLS }));

		await startEnabledMcpServers([hosted], [notion]);

		expect(installedDefaultTools('hosted-1', notion)).toEqual(['search']);
		expect(mcpDefaultTools('hosted-1')).toEqual(['search']);
		await stopMcpServer('hosted-1');
	});
});

describe('which catalog entry a server came from', () => {
	it('is the entry for an installed or a hosted server, and none for a hand-added one', () => {
		expect(catalogEntryId(config())).toBe('github');
		expect(
			catalogEntryId(
				config({ source: { kind: 'remote', url: 'https://x.test/mcp', entryId: 'notion' } })
			)
		).toBe('notion');
		expect(catalogEntryId(config({ source: { kind: 'remote', url: 'https://x.test/mcp' } }))).toBe(
			null
		);
		expect(catalogEntryId(config({ source: { kind: 'custom', program: 'p', args: [] } }))).toBe(
			null
		);
	});
});

describe('starting at app launch', () => {
	it('starts the servers settings says should be running', async () => {
		// The gap this closes: a tool only exists in the registry while its
		// server runs, and nothing was starting them, so the model never saw a
		// single MCP tool however carefully the user had set one up.
		setMcpServers([config({ id: 'boot-1' })]);
		vi.mocked(invoke).mockImplementation(
			invokeRouter({ mcp_catalog: [entry()], mcp_list_tools: [] })
		);

		await startConfiguredMcpServers();
		expect(mcpState('boot-1').status.type).toBe('Ready');
		await stopMcpServer('boot-1');
		setMcpServers([]);
	});

	it('skips a server whose setup never finished', async () => {
		setMcpServers([config({ id: 'boot-2', setupComplete: false })]);
		vi.mocked(invoke).mockResolvedValue([]);
		await startConfiguredMcpServers();
		expect(mcpState('boot-2').status.type).toBe('Stopped');
		setMcpServers([]);
	});

	it('starts nothing when the catalog cannot be read', async () => {
		// Without it a catalog server has no defaultTools, so every one of its
		// tools would resolve as disabled — a server running with an invisible
		// toolset is worse than one that did not start.
		setMcpServers([config({ id: 'boot-3' })]);
		vi.mocked(invoke).mockImplementation(
			invokeRouter({
				mcp_catalog: () => {
					throw 'no catalog';
				}
			})
		);
		await startConfiguredMcpServers();
		expect(mcpState('boot-3').status.type).toBe('Stopped');
		setMcpServers([]);
	});

	it('does not even read the catalog when no server is configured', async () => {
		// The common case on a fresh install: launch must not pay for a feature
		// nobody has set up.
		setMcpServers([]);
		vi.mocked(invoke).mockClear();
		vi.mocked(invoke).mockResolvedValue(null);
		await startConfiguredMcpServers();
		expect(invoke).not.toHaveBeenCalled();
	});
});

describe('status labels', () => {
	const runtime = (over: Partial<McpRuntimeState>): McpRuntimeState => ({
		status: { type: 'Stopped' },
		connection: null,
		tools: [],
		companion: { kind: 'unknown' },
		error: null,
		blockedReason: null,
		signInNeeded: null,
		busy: false,
		...over
	});

	it('reads plainly in every state', () => {
		expect(statusLabel(runtime({ status: { type: 'Stopped' } }))).toBe('Stopped');
		expect(statusLabel(runtime({ status: { type: 'Starting' }, busy: true }))).toBe('Starting…');
		expect(
			statusLabel(runtime({ status: { type: 'Error', message: 'boom' }, error: 'boom' }))
		).toBe('Failed');
	});

	it('omits the version when a server is running but did not report one', () => {
		expect(statusLabel(runtime({ status: { type: 'Ready' } }))).toBe('Running');
	});
});

describe('companion applications', () => {
	const runtime = (over: Partial<McpRuntimeState>): McpRuntimeState => ({
		status: { type: 'Ready' },
		connection: null,
		tools: [],
		companion: { kind: 'unknown' },
		error: null,
		blockedReason: null,
		signInNeeded: null,
		busy: false,
		...over
	});

	it('says nothing for a server with no companion at all', () => {
		// `unknown` is not a problem to report — most servers have no companion.
		expect(companionWarning(runtime({}))).toBeNull();
	});

	it('says nothing while the companion is attached', () => {
		expect(companionWarning(runtime({ companion: { kind: 'connected' } }))).toBeNull();
	});

	it("shows the catalog entry's own hint when it is not", () => {
		// Carried through rather than composed here: a third companion entry
		// must be a JSON change, not a code change.
		const warning = companionWarning(
			runtime({ companion: { kind: 'disconnected', hint: 'Press N, then Start MCP Server.' } })
		);
		expect(warning).toBe('Press N, then Start MCP Server.');
	});

	it('says nothing about a companion when the server is not running', () => {
		// "Blender is not connected" under a stopped server is noise: of course
		// it is not, nothing is asking it.
		expect(
			companionWarning(
				runtime({
					status: { type: 'Stopped' },
					companion: { kind: 'disconnected', hint: 'Open Blender.' }
				})
			)
		).toBeNull();
	});

	it('probes a catalog server and records the answer', async () => {
		vi.mocked(invoke).mockResolvedValue({ kind: 'disconnected', hint: 'Open Blender.' });
		const status = await probeCompanion(config({ id: 'blender-1' }));
		expect(status).toEqual({ kind: 'disconnected', hint: 'Open Blender.' });
		expect(mcpState('blender-1').companion).toEqual({
			kind: 'disconnected',
			hint: 'Open Blender.'
		});
	});

	it('treats a probe that could not run as unknown, not as missing', async () => {
		// A failed probe is not evidence the application is absent, and telling
		// the user to go and start something that is already running is worse
		// than saying nothing.
		vi.mocked(invoke).mockRejectedValue('server is not connected');
		expect(await probeCompanion(config({ id: 'blender-2' }))).toEqual({ kind: 'unknown' });
	});

	it('passes no entry id for a custom server, which cannot have a companion', async () => {
		vi.mocked(invoke).mockResolvedValue({ kind: 'unknown' });
		await probeCompanion(
			config({ id: 'custom-1', source: { kind: 'custom', program: '/x/srv', args: [] } })
		);
		expect(invoke).toHaveBeenCalledWith(IPC.mcp_probe_companion, {
			id: 'custom-1',
			entryId: null
		});
	});
});
