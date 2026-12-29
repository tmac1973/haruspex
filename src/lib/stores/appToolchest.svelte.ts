/**
 * The connection to App Toolchest, the user's own server for the web apps
 * they build: Settings → Code → App Toolchest.
 *
 * It is one of the MCP servers in Settings, a remote one that keeps the
 * catalog entry's id, so its sign-in, tools and start are `mcpServers`'s.
 * This store finds a server, makes or adopts that entry, and says in one
 * word how the connection stands. There is at most one.
 */
import type { AppToolchestProbe } from '#lib/ipc/gen/AppToolchestProbe.ts';
import type { AppToolchestState } from '#lib/ipc/gen/AppToolchestState.ts';
import type { CatalogEntry } from '#lib/ipc/gen/CatalogEntry.ts';
import type { McpServerConfig } from '#lib/ipc/gen/McpServerConfig.ts';
import { rpc } from '#lib/ipc/rpc.ts';
import { isTauriRuntime } from '#lib/ipc/transport.ts';
import {
	catalogEntryId,
	mcpState,
	removeMcpServer,
	signInMcpServer,
	startMcpServer,
	stopMcpServer
} from '#lib/stores/mcpServers.svelte.ts';
import { isAdminSession } from '#lib/stores/sessionRole.svelte.ts';
import { getSettings, mcpServersSaved, setMcpServers } from '#lib/stores/settings.ts';
import { errMessage } from '#lib/utils/error.ts';
import { newId } from '#lib/utils/id.ts';
import { snapshot } from '#lib/utils/snapshot.ts';

/** The catalog entry's id (`app_toolchest::ENTRY_ID` in Rust). */
export const APP_TOOLCHEST_ENTRY = 'app-toolchest';

/** Where one set up with its defaults is, until the catalog has said. */
const DEFAULT_URL = 'http://localhost:8080';

export type AppToolchestView = 'not_configured' | AppToolchestState;

interface Connection {
	state: AppToolchestView;
	/** Why it is offline, when the server or the network said. */
	detail: string | null;
	/**
	 * `http://host:port` of the connected server: its own pages. Kept here
	 * since the settings it comes from aren't reactive.
	 */
	address: string | null;
	/** A check is running; `state` is the last one's. */
	checking: boolean;
}

const NONE: Connection = { state: 'not_configured', detail: null, address: null, checking: false };

let connection = $state<Connection>(NONE);
let entry: CatalogEntry | null = null;
/** The latest check: an older one that ends later changes nothing. */
let latest = 0;

export function appToolchest(): Readonly<Connection> {
	return connection;
}

/** The connected server's entry in Settings → MCP servers, if there is one. */
export function appToolchestServer(): McpServerConfig | null {
	return servers().find((s) => catalogEntryId(s) === APP_TOOLCHEST_ENTRY) ?? null;
}

/**
 * Whether this session may connect one: the window, or an administrator's
 * browser on a server with no window, as for the other MCP servers.
 */
export function mayConnectAppToolchest(): boolean {
	return isTauriRuntime() || isAdminSession();
}

/** Whether `address` is the computer it is used on. */
export function isLoopback(address: string): boolean {
	const host = parsed(address)?.hostname ?? '';
	return /^(localhost|.+\.localhost|127\.[\d.]+|\[::1\])$/.test(host);
}

/** Whether traffic to `address` crosses a network unencrypted. */
export function isUnencrypted(address: string): boolean {
	return parsed(address)?.protocol === 'http:' && !isLoopback(address);
}

export async function defaultAppToolchestUrl(): Promise<string> {
	const acquisition = (await catalogEntry())?.acquisition;
	return acquisition?.kind === 'selfHosted' ? acquisition.defaultUrl : DEFAULT_URL;
}

/** Ask the server at `url` whether it is an App Toolchest. */
export function findAppToolchest(url: string): Promise<AppToolchestProbe> {
	return rpc.app_toolchest_probe({ url });
}

/** The remote server the user added by hand for `mcpUrl`, which can be used as it is. */
export function handAddedFor(mcpUrl: string): McpServerConfig | null {
	return (
		servers().find(
			(s) => s.source.kind === 'remote' && !s.source.entryId && sameUrl(s.source.url, mcpUrl)
		) ?? null
	);
}

/** Connect the server that answered. It asks for a sign-in next. */
export async function connectAppToolchest(found: AppToolchestProbe): Promise<void> {
	if (appToolchestServer()) throw new Error('Haruspex connects to one App Toolchest.');
	const label = (await catalogEntry())?.name ?? 'App Toolchest';
	const server: McpServerConfig = {
		id: newId('mcp'),
		label,
		enabled: true,
		addonProjects: [],
		source: { kind: 'remote', url: found.mcpUrl, entryId: APP_TOOLCHEST_ENTRY },
		secrets: {},
		toolEnabled: {},
		proxyUse: 'auto',
		setupComplete: true,
		access: { chat: false, code: true, shell: false }
	};
	await save([...servers(), server]);
	await checkAppToolchest();
}

/** Use a server added by hand: it keeps its id, sign-in and app grants. */
export async function adoptAppToolchest(server: McpServerConfig): Promise<void> {
	if (server.source.kind !== 'remote') return;
	const next: McpServerConfig = {
		...server,
		enabled: true,
		shared: false,
		source: { ...server.source, entryId: APP_TOOLCHEST_ENTRY }
	};
	await save(servers().map((s) => (s.id === next.id ? next : s)));
	// Listed again under the entry, for the tools it starts with on.
	await startMcpServer(next, await catalogEntry());
	await checkAppToolchest();
}

/** Sign in in the browser, then connect with it. `onPaste` as in `signInFromBrowser`. */
export async function signInAppToolchest(onPaste?: () => void): Promise<void> {
	const server = appToolchestServer();
	if (!server) return;
	const next = await signInMcpServer(server, onPaste);
	await save(servers().map((s) => (s.id === next.id ? next : s)));
	// One already running holds the old sign-in.
	await stopMcpServer(next.id);
	await checkAppToolchest();
}

/** End the sign-in and forget the server. The apps on it stay. */
export async function disconnectAppToolchest(): Promise<void> {
	const server = appToolchestServer();
	if (!server) return;
	await removeMcpServer(server.id, server);
	await save(servers().filter((s) => s.id !== server.id));
	await checkAppToolchest();
}

/** Look at how the connection stands, connecting it first if it isn't. */
export async function checkAppToolchest(): Promise<void> {
	const mine = ++latest;
	const server = appToolchestServer();
	if (!server) {
		connection = NONE;
		return;
	}
	connection = { ...connection, address: originOf(server), checking: true };
	let next: Pick<Connection, 'state' | 'detail'>;
	try {
		next = await look(server);
	} catch (e) {
		next = { state: 'offline', detail: errMessage(e) };
	}
	if (mine === latest) connection = { ...connection, ...next, checking: false };
}

async function look(server: McpServerConfig): Promise<Pick<Connection, 'state' | 'detail'>> {
	if (!server.enabled) {
		return { state: 'offline', detail: "It's turned off in Settings → MCP servers." };
	}
	const wasUp = mcpState(server.id).status.type === 'Ready';
	const first = await startAndAsk(server);
	if (first.state !== 'offline') return first;
	if (!wasUp) return plainly(server, first);
	// A server that restarted since has forgotten this connection.
	await stopMcpServer(server.id);
	return plainly(server, await startAndAsk(server));
}

async function startAndAsk(server: McpServerConfig): Promise<Pick<Connection, 'state' | 'detail'>> {
	if (mcpState(server.id).status.type !== 'Ready') {
		await startMcpServer(server, await catalogEntry());
		const { signInNeeded, error } = mcpState(server.id);
		if (signInNeeded) return { state: 'sign_in', detail: null };
		if (error) return { state: 'offline', detail: error };
	}
	return rpc.app_toolchest_status({ id: server.id });
}

/**
 * Say why it is offline in plain words when nothing answers at all: what a
 * failed start reports then is about OAuth metadata.
 */
async function plainly(
	server: McpServerConfig,
	seen: Pick<Connection, 'state' | 'detail'>
): Promise<Pick<Connection, 'state' | 'detail'>> {
	const address = originOf(server);
	if (seen.state !== 'offline' || !address) return seen;
	try {
		await findAppToolchest(address);
		return seen;
	} catch (e) {
		return { state: 'offline', detail: errMessage(e) };
	}
}

async function catalogEntry(): Promise<CatalogEntry | null> {
	if (!entry) {
		const all = await rpc.mcp_catalog();
		entry = all.find((e) => e.id === APP_TOOLCHEST_ENTRY) ?? null;
	}
	return entry;
}

function originOf({ source }: McpServerConfig): string | null {
	return source.kind === 'remote' ? (parsed(source.url)?.origin ?? null) : null;
}

function servers(): McpServerConfig[] {
	return snapshot(getSettings().integrations.mcp.servers);
}

async function save(next: McpServerConfig[]): Promise<void> {
	setMcpServers(next);
	// A browser's save goes to the host, which may refuse it.
	await mcpServersSaved();
}

function parsed(url: string): URL | null {
	try {
		return new URL(url);
	} catch {
		return null;
	}
}

function sameUrl(a: string, b: string): boolean {
	const plain = (url: string) => parsed(url)?.href.replace(/\/$/, '');
	return plain(a) !== undefined && plain(a) === plain(b);
}
