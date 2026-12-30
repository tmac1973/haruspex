import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { McpServerConfig } from '#lib/ipc/gen/McpServerConfig.ts';

const MCP_URL = 'http://hub.lan:8080/mcp';

const rpc = vi.hoisted(() => ({
	mcp_catalog: vi.fn(async () => [
		{
			id: 'app-toolchest',
			name: 'App Toolchest',
			acquisition: { kind: 'selfHosted', defaultUrl: 'http://localhost:8080' }
		}
	]),
	app_toolchest_status: vi.fn(async (): Promise<{ state: string; detail: string | null }> => ({
		state: 'ready',
		detail: null
	})),
	app_toolchest_probe: vi.fn()
}));
vi.mock('#lib/ipc/rpc.ts', () => ({ rpc }));

type Runtime = { status: { type: string }; signInNeeded: string | null; error: string | null };
const mcp = vi.hoisted(() => ({
	runtime: { status: { type: 'Stopped' }, signInNeeded: null, error: null } as Runtime,
	/** What the next start ends in. */
	outcome: {} as Partial<Runtime>,
	removeMcpServer: vi.fn(async () => {}),
	signInMcpServer: vi.fn(async (c: McpServerConfig) => ({ ...c, storedSecrets: ['oauth'] }))
}));
const start = vi.hoisted(() => vi.fn());
const stop = vi.hoisted(() => vi.fn());
vi.mock('#lib/stores/mcpServers.svelte.ts', () => ({
	catalogEntryId: (c: McpServerConfig) =>
		c.source.kind === 'remote' ? (c.source.entryId ?? null) : null,
	mcpState: () => mcp.runtime,
	startMcpServer: start,
	stopMcpServer: stop,
	removeMcpServer: mcp.removeMcpServer,
	signInMcpServer: mcp.signInMcpServer
}));

/** A browser of a server's user: not an admin when `held`. */
const who = vi.hoisted(() => ({ held: false, permitted: false }));
vi.mock('#lib/stores/sessionRole.svelte.ts', () => ({
	isAdminSession: () => !who.held,
	isPermittedDeployer: () => who.held && who.permitted
}));
vi.mock('#lib/ipc/transport.ts', async (importOriginal) => ({
	...(await importOriginal<typeof import('#lib/ipc/transport.ts')>()),
	isTauriRuntime: () => !who.held
}));

const settings = vi.hoisted(() => ({ servers: [] as unknown[], saved: vi.fn(async () => {}) }));
vi.mock('#lib/stores/settings.ts', () => ({
	getSettings: () => ({ integrations: { mcp: { servers: settings.servers } } }),
	setMcpServers: (next: unknown[]) => (settings.servers = next),
	mcpServersSaved: settings.saved
}));

import {
	adoptAppToolchest,
	appToolchest,
	appToolchestServer,
	checkAppToolchest,
	connectAppToolchest,
	defaultAppToolchestUrl,
	deployOffered,
	disconnectAppToolchest,
	handAddedFor,
	isUnencrypted,
	mayConnectAppToolchest,
	mayDeploy,
	signInAppToolchest,
	trustNewCertificate
} from './appToolchest.svelte.ts';

const found = {
	version: '0.1.0',
	mcpUrl: MCP_URL,
	otherAddress: null,
	toolchestId: 'srv-1',
	certificate: null
};
const HTTPS_URL = 'https://hub.lan:8443/mcp';
const offering = (caPem: string, replaces: string | null = null) => ({
	...found,
	mcpUrl: HTTPS_URL,
	certificate: { caPem, fingerprint: `sha of ${caPem}`, replaces }
});

function remote(over: Partial<McpServerConfig> = {}): McpServerConfig {
	return {
		id: 'mcp-1',
		label: 'hub',
		enabled: true,
		addonProjects: [],
		source: { kind: 'remote', url: MCP_URL },
		secrets: {},
		toolEnabled: {},
		proxyUse: 'auto',
		setupComplete: true,
		access: { chat: true, code: true, shell: false },
		...over
	};
}
const connected = (over: Partial<McpServerConfig> = {}) =>
	remote({ source: { kind: 'remote', url: MCP_URL, entryId: 'app-toolchest' }, ...over });

beforeEach(async () => {
	vi.clearAllMocks();
	settings.servers = [];
	mcp.runtime = { status: { type: 'Stopped' }, signInNeeded: null, error: null };
	mcp.outcome = {};
	start.mockImplementation(async () => {
		mcp.runtime = { status: { type: 'Ready' }, signInNeeded: null, error: null, ...mcp.outcome };
	});
	stop.mockImplementation(async () => {
		mcp.runtime = { status: { type: 'Stopped' }, signInNeeded: null, error: null };
	});
	rpc.app_toolchest_status.mockResolvedValue({ state: 'ready', detail: null });
	rpc.app_toolchest_probe.mockResolvedValue(found);
	await checkAppToolchest();
});

describe('the App Toolchest connection', () => {
	it('is not configured until one is connected, and looks at the catalog address', async () => {
		expect(appToolchest().state).toBe('not_configured');
		expect(await defaultAppToolchestUrl()).toBe('http://localhost:8080');
	});

	it('connects a server that answered, on for Code only', async () => {
		await connectAppToolchest(found);
		expect(appToolchestServer()).toMatchObject({
			label: 'App Toolchest',
			source: { kind: 'remote', url: MCP_URL, entryId: 'app-toolchest', toolchestId: 'srv-1' },
			access: { chat: false, code: true, shell: false }
		});
		expect(appToolchest().state).toBe('ready');
		await expect(connectAppToolchest(found)).rejects.toThrow('one App Toolchest');
		expect(settings.servers).toHaveLength(1);
	});

	it.each([
		[{ signInNeeded: 'needs you to sign in', status: { type: 'Stopped' } }, 'sign_in', null],
		[{ error: 'refused', status: { type: 'Error' } }, 'offline', 'refused']
	])('a start that ends in %o reads as %s', async (outcome, state, detail) => {
		settings.servers = [connected()];
		mcp.outcome = outcome;
		await checkAppToolchest();
		expect(appToolchest()).toEqual({
			state,
			detail,
			address: 'http://hub.lan:8080',
			offered: null,
			checking: false
		});
		expect(rpc.app_toolchest_status).not.toHaveBeenCalled();
	});

	it.each(['too_old', 'cannot_create', 'sign_in'])('passes on %s', async (state) => {
		settings.servers = [connected()];
		rpc.app_toolchest_status.mockResolvedValue({ state, detail: null });
		await checkAppToolchest();
		expect(appToolchest().state).toBe(state);
	});

	it('connects again once when a running one stopped answering', async () => {
		settings.servers = [connected()];
		await checkAppToolchest();
		start.mockClear();
		rpc.app_toolchest_status.mockResolvedValueOnce({ state: 'offline', detail: 'gone' });
		await checkAppToolchest();
		expect(stop).toHaveBeenCalledTimes(1);
		expect(start).toHaveBeenCalledTimes(1);
		expect(appToolchest().state).toBe('ready');
	});

	it('says plainly that nothing answers', async () => {
		settings.servers = [connected()];
		mcp.outcome = { error: 'OAuth metadata discovery failed', status: { type: 'Error' } };
		rpc.app_toolchest_probe.mockRejectedValueOnce(new Error('Nothing answers at http://hub.'));
		await checkAppToolchest();
		expect(rpc.app_toolchest_probe).toHaveBeenCalledWith({ url: 'http://hub.lan:8080' });
		expect(appToolchest()).toMatchObject({
			state: 'offline',
			detail: 'Nothing answers at http://hub.'
		});
	});

	it('keeps the certificate that was accepted with the connection', async () => {
		await connectAppToolchest(offering('A'));
		expect(appToolchestServer()?.source).toMatchObject({ url: HTTPS_URL, caPem: 'A' });
	});

	it('stops at another certificate until it is accepted', async () => {
		await connectAppToolchest(offering('A'));
		mcp.runtime = { status: { type: 'Stopped' }, signInNeeded: null, error: null };
		mcp.outcome = { error: 'connect error', status: { type: 'Error' } };
		// The one that was accepted: something else is wrong.
		rpc.app_toolchest_probe.mockResolvedValue(offering('A'));
		await checkAppToolchest();
		expect(appToolchest()).toMatchObject({ state: 'offline', offered: null });

		rpc.app_toolchest_probe.mockResolvedValue(offering('B', 'sha of A'));
		await checkAppToolchest();
		expect(appToolchest()).toMatchObject({
			state: 'certificate_changed',
			offered: { certificate: { fingerprint: 'sha of B', replaces: 'sha of A' } }
		});
		expect(appToolchestServer()?.source).toMatchObject({ caPem: 'A' });

		mcp.outcome = {};
		await trustNewCertificate();
		expect(appToolchestServer()?.source).toMatchObject({ url: HTTPS_URL, caPem: 'B' });
		expect(appToolchest()).toMatchObject({ state: 'ready', offered: null });
	});

	it('says where a server that moved is now', async () => {
		settings.servers = [connected()];
		mcp.outcome = { error: 'refused', status: { type: 'Error' } };
		rpc.app_toolchest_probe.mockResolvedValue(offering('A'));
		await checkAppToolchest();
		expect(appToolchest()).toMatchObject({
			state: 'offline',
			detail: expect.stringContaining('https://hub.lan:8443 now')
		});
	});

	it('does not start one that is turned off', async () => {
		settings.servers = [connected({ enabled: false })];
		await checkAppToolchest();
		expect(start).not.toHaveBeenCalled();
		expect(appToolchest()).toMatchObject({
			state: 'offline',
			detail: expect.stringContaining('turned off')
		});
	});

	it('adopts a server added by hand with its id, sign-in and switches', async () => {
		const mine = remote({ storedSecrets: ['oauth'], shared: true });
		settings.servers = [mine];
		expect(handAddedFor('http://hub.lan:8080/mcp/')?.id).toBe('mcp-1');
		expect(handAddedFor('http://other:8080/mcp')).toBeNull();
		await adoptAppToolchest(mine, found);
		expect(settings.servers).toEqual([
			{
				...mine,
				shared: false,
				source: { kind: 'remote', url: MCP_URL, entryId: 'app-toolchest', toolchestId: 'srv-1' }
			}
		]);
	});

	it('connects afresh with a new sign-in', async () => {
		settings.servers = [connected()];
		await checkAppToolchest();
		await signInAppToolchest();
		expect(appToolchestServer()?.storedSecrets).toEqual(['oauth']);
		expect(stop).toHaveBeenCalledTimes(1);
		expect(appToolchest().state).toBe('ready');
	});

	it('asks only how it stands for a user who may deploy but not connect', async () => {
		Object.assign(who, { held: true, permitted: false });
		try {
			settings.servers = [];
			expect([mayConnectAppToolchest(), mayDeploy(), deployOffered()]).toEqual([
				false,
				false,
				false
			]);
			who.permitted = true;
			expect([mayConnectAppToolchest(), mayDeploy(), deployOffered()]).toEqual([false, true, true]);
			await checkAppToolchest();
			expect(appToolchest().state).toBe('ready');
			expect(start).not.toHaveBeenCalled();
			rpc.app_toolchest_status.mockRejectedValueOnce(new Error('No App Toolchest is connected.'));
			await checkAppToolchest();
			expect(appToolchest()).toMatchObject({ state: 'not_configured', checking: false });
		} finally {
			Object.assign(who, { held: false, permitted: false });
		}
	});

	it('forgets the server when disconnected', async () => {
		const other = remote({ id: 'mcp-2', source: { kind: 'remote', url: 'https://x.test' } });
		settings.servers = [connected(), other];
		await disconnectAppToolchest();
		expect(mcp.removeMcpServer).toHaveBeenCalledWith('mcp-1', expect.anything());
		expect(settings.servers).toEqual([other]);
		expect(appToolchest().state).toBe('not_configured');
	});

	it('reports a save the host refused', async () => {
		settings.saved.mockRejectedValueOnce(new Error('one App Toolchest'));
		await expect(connectAppToolchest(found)).rejects.toThrow('one App Toolchest');
	});

	it('knows which addresses stay on this computer', () => {
		for (const local of [
			'http://localhost:8080',
			'http://a.localhost',
			'http://127.0.0.1:1',
			'http://[::1]:8080',
			'https://hub.example.com'
		])
			expect(isUnencrypted(local), local).toBe(false);
		for (const open of ['http://hub.lan:8080', 'http://192.168.1.20:8080'])
			expect(isUnencrypted(open), open).toBe(true);
	});
});
