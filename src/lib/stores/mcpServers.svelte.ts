/**
 * Live state for configured MCP servers: whether each is running, what protocol
 * it settled on, and which tools it published.
 *
 * Settings own the *configuration* (`settings.integrations.mcp.servers`); this
 * owns everything that is only true while the app is running. Keeping the two
 * apart is what lets a server be reconfigured without restarting it, and a
 * server to crash without the user's settings changing underneath them.
 *
 * The store is also what connects the two halves of the feature: when a server
 * reaches ready it lists its tools and registers them with the agent's tool
 * registry, and when it stops it withdraws them. Nothing else has both facts.
 */

import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import type { SidecarStatus } from '#lib/ipc/gen/SidecarStatus.ts';
import type { McpConnectionInfo } from '#lib/ipc/gen/McpConnectionInfo.ts';
import type { McpToolDescriptor } from '#lib/ipc/gen/McpToolDescriptor.ts';
import type { CompanionStatus } from '#lib/ipc/gen/CompanionStatus.ts';
import type { McpServerConfig } from '#lib/ipc/gen/McpServerConfig.ts';
import type { CatalogEntry } from '#lib/ipc/gen/CatalogEntry.ts';
import type { InstallManifest } from '#lib/ipc/gen/InstallManifest.ts';
import { registerMcpTools, setToolFailureHook, unregisterMcpServer } from '#lib/agent/tools/mcp.ts';
import { mcpDefaultTools } from '#lib/agent/tools/_mcpNames.ts';
import { adoptStoredApprovals, forgetServerApprovals } from '#lib/stores/mcpApproval.svelte.ts';
import { getSettings, mcpServersSaved, startableMcpServers } from '#lib/stores/settings.ts';
import { forgetMcpSecrets } from '#lib/stores/mcpSecrets.ts';
import { signInKey } from '#lib/stores/mcpSuites.ts';
import { errMessage } from '#lib/utils/error.ts';
import { callRpc, isTauriRuntime } from '#lib/ipc/transport.ts';
import { rpc } from '#lib/ipc/rpc.ts';
import { signInFromBrowser } from '#lib/stores/mcpBrowserSignIn.ts';
import { sleep } from '#lib/utils/async.ts';

/** Everything the UI knows about one server right now. */
export interface McpRuntimeState {
	status: SidecarStatus;
	connection: McpConnectionInfo | null;
	tools: McpToolDescriptor[];
	/**
	 * Whether the third-party application this server bridges to is reachable.
	 * `unknown` for a server with no companion at all, which the UI reads as
	 * "nothing to say" rather than as a problem.
	 */
	companion: CompanionStatus;
	/** Why the last start failed, when it did. */
	error: string | null;
	/**
	 * Why the installed version may not start, when the catalog blocks it for a
	 * security problem. Kept apart from `error` because it is not a failure to
	 * report: the fix is to update.
	 */
	blockedReason: string | null;
	/**
	 * Why the server refused the connection when signing in would fix it.
	 * Kept apart from `error` like `blockedReason`: the row shows a Sign in
	 * button, not a failure.
	 */
	signInNeeded: string | null;
	/** True while a start or stop is in flight, so the row can disable itself. */
	busy: boolean;
}

const STOPPED: SidecarStatus = { type: 'Stopped' };

function blank(): McpRuntimeState {
	return {
		status: STOPPED,
		connection: null,
		tools: [],
		companion: { kind: 'unknown' },
		error: null,
		blockedReason: null,
		signInNeeded: null,
		busy: false
	};
}

/** What Rust starts the refusal of a blocked version with (`install.rs`). */
const BLOCKED_VERSION_PREFIX = 'BLOCKED_VERSION:';

/** What Rust starts a refusal with when signing in would fix it (`oauth.rs`). */
const SIGN_IN_REQUIRED_PREFIX = 'SIGN_IN_REQUIRED:';

/** The `storedSecrets` key a browser sign-in's tokens are kept under
 *  (`OAUTH_KEY` in Rust). Rust writes the value; this side only lists it. */
export const OAUTH_KEY = 'oauth';

/** Whether the user signed in to this remote server in the browser. */
export function isSignedIn(config: McpServerConfig): boolean {
	return !!config.storedSecrets?.includes(OAUTH_KEY);
}

/**
 * Sign in to a remote server in the browser, then connect.
 *
 * Resolves with the config to save, which lists the sign-in's key so that
 * removing the server deletes its tokens. Rejects when the sign-in failed or
 * was cancelled; the row shows why.
 */
export async function signInMcpServer(
	config: McpServerConfig,
	onPaste?: () => void
): Promise<McpServerConfig> {
	patch(config.id, { busy: true });
	try {
		if (isTauriRuntime()) {
			await rpc.mcp_remote_sign_in({ config, proxy: getSettings().proxy });
		} else {
			await signInFromBrowser(config.id, onPaste);
		}
	} finally {
		patch(config.id, { busy: false });
	}
	const storedSecrets = [...(config.storedSecrets ?? []).filter((k) => k !== OAUTH_KEY), OAUTH_KEY];
	return { ...config, storedSecrets };
}

/**
 * Stop a sign-in that is waiting for the browser. The app files it under the
 * server's sign-in group when it shares one; a browser names the server, and
 * its host looks the group up.
 */
export function cancelMcpSignIn(config: McpServerConfig): void {
	const id = isTauriRuntime() ? signInKey(config) : config.id;
	void callRpc('mcp_remote_sign_in_cancel', { id }).catch((e: unknown) =>
		console.warn('mcp: could not cancel a sign-in:', errMessage(e))
	);
}

/**
 * Disconnect a server and end its sign-in: revoked at the service when it
 * allows that, forgotten here either way. Resolves with the config to save
 * and whether the service revoked it.
 */
export async function signOutMcpServer(
	config: McpServerConfig
): Promise<{ next: McpServerConfig; revoked: boolean }> {
	await stopMcpServer(config.id);
	const revoked = isTauriRuntime()
		? await rpc.mcp_remote_sign_out({ config, proxy: getSettings().proxy })
		: await callRpc<boolean>('mcp_remote_sign_out', { id: config.id });
	const storedSecrets = (config.storedSecrets ?? []).filter((k) => k !== OAUTH_KEY);
	return { next: { ...config, storedSecrets }, revoked };
}

const states = $state<Record<string, McpRuntimeState>>({});

/**
 * What is installed for each catalog server, by server id.
 *
 * A release can change a catalog entry under an existing install, so the
 * tested `defaultTools` come from the entry as it was installed, not from the
 * current catalog. Rust launches from the same copy.
 */
const manifests = $state<Record<string, InstallManifest>>({});

export function installedManifest(serverId: string): InstallManifest | null {
	return manifests[serverId] ?? null;
}

/**
 * Read the install manifests for these servers. Merged in rather than replaced,
 * so loading one server's after its install keeps the rest. A failure leaves
 * what was known, and the catalog entry stands in for what wasn't.
 */
export async function loadInstalledManifests(servers: McpServerConfig[]): Promise<void> {
	const catalogServers = servers.filter((s) => s.source.kind === 'catalog');
	if (catalogServers.length === 0) return;
	try {
		const found = await callRpc<Record<string, InstallManifest>>('mcp_installed_manifests', {
			servers: catalogServers
		});
		Object.assign(manifests, found);
	} catch (e) {
		console.warn('mcp: could not read install manifests:', errMessage(e));
	}
}

/** The tools a server starts with on: the installed entry's, else the catalog's. */
export function installedDefaultTools(
	serverId: string,
	catalogEntry: CatalogEntry | null,
	tools: McpToolDescriptor[] = []
): string[] {
	const entry = manifests[serverId]?.entry ?? catalogEntry;
	const on = entry?.defaultTools ?? [];
	return entry?.readOnlyToolsOn ? [...on, ...readOnlyNames(tools)] : on;
}

const readOnlyNames = (tools: McpToolDescriptor[]): string[] =>
	tools.filter((t) => t.annotations?.readOnlyHint === true).map((t) => t.name);

/** The servers whose entry turns every read-only tool on, for a later refresh. */
const readOnlyOn: Record<string, boolean> = {};

/**
 * The catalog entry a server came from: an installed one, or a hosted one
 * added from the catalog (a remote server that kept its entry id). Null for
 * one the user added by hand.
 */
export function catalogEntryId(config: McpServerConfig): string | null {
	if (config.source.kind === 'catalog') return config.source.entryId;
	if (config.source.kind === 'remote') return config.source.entryId ?? null;
	return null;
}

/** Current state for a server, never null — an unknown server reads as stopped. */
export function mcpState(serverId: string): McpRuntimeState {
	return states[serverId] ?? blank();
}

export function allMcpStates(): Record<string, McpRuntimeState> {
	return states;
}

function patch(serverId: string, next: Partial<McpRuntimeState>): void {
	states[serverId] = { ...(states[serverId] ?? blank()), ...next };
}

/**
 * Start a configured server and expose its tools.
 *
 * The whole sequence — build the spawn config, spawn and negotiate, list tools,
 * register them — is one operation from the user's point of view, and a partial
 * success is a server that looks running with no tools. So any step failing
 * lands the row in `Error` with the reason.
 */
export async function startMcpServer(
	config: McpServerConfig,
	catalogEntry: CatalogEntry | null
): Promise<void> {
	configs[config.id] = config;
	readOnlyOn[config.id] = catalogEntry?.readOnlyToolsOn === true;
	patch(config.id, {
		busy: true,
		error: null,
		blockedReason: null,
		signInNeeded: null,
		status: { type: 'Starting' }
	});
	try {
		// The backend outlives this module. A frontend reload — `make dev` after
		// a change, or any webview reload — resets the tool registry and this
		// store while the supervisor keeps every server running, so starting one
		// again is refused and the card reads Failed next to a server that is
		// working. Ask what is already up and adopt it instead.
		if (await isAlreadyRunning(config.id)) {
			await adopt(config, catalogEntry);
			return;
		}
		if (!isTauriRuntime()) {
			// A browser names the server; the host starts what Settings holds,
			// with its stored secrets and proxy, so a server just added is
			// saved there first.
			await mcpServersSaved();
			await callRpc('mcp_start_server', { id: config.id });
		} else if (config.source.kind === 'remote') {
			// A remote server has no spawn configuration at all — no program, no
			// arguments, no environment — so it takes its own path rather than
			// threading an empty one through the stdio machinery. The proxy goes
			// with it: a user who configured one must not find that MCP quietly
			// connects direct.
			await rpc.mcp_connect_remote_server({
				config,
				proxy: getSettings().proxy
			});
		} else {
			// The proxy goes with a stdio server too: it is composed into the
			// child's environment so the server can honour it for the calls it
			// makes on its own account. Best effort — see child_env.rs.
			// Rust builds the spawn configuration itself, stored secrets
			// included, so they never come back to the webview.
			await rpc.mcp_start_server({
				config,
				proxy: getSettings().proxy
			});
		}

		const [connection, tools] = await Promise.all([
			callRpc<McpConnectionInfo | null>('mcp_connection_info', { id: config.id }),
			callRpc<McpToolDescriptor[]>('mcp_list_tools', { id: config.id, label: config.label })
		]);

		if (config.source.kind === 'catalog' && !manifests[config.id]) {
			await loadInstalledManifests([config]);
		}
		registerMcpTools(
			config.id,
			config.label,
			tools,
			installedDefaultTools(config.id, catalogEntry, tools)
		);
		patch(config.id, {
			status: { type: 'Ready' },
			connection,
			tools,
			error: null,
			busy: false
		});
		// Probed after the row is already Ready, not before: a companion that is
		// not running is not a reason to call the server broken, and the user
		// should watch it come up and *then* be told what is still missing.
		await probeCompanion(config);
	} catch (e) {
		settleFailedStart(config.id, errMessage(e));
	}
}

/**
 * Land a server whose start failed. A blocked version and a needed sign-in
 * stop it with the reason the row shows instead of a failure, since each has
 * a fix of its own (Update, Sign in); anything else is a failure.
 */
function settleFailedStart(serverId: string, message: string): void {
	// Withdraw anything a previous run left registered: a half-started
	// server must not leave callable tools behind.
	unregisterMcpServer(serverId);
	const stopped = {
		connection: null,
		tools: [],
		companion: { kind: 'unknown' } as CompanionStatus,
		busy: false
	};
	if (message.startsWith(BLOCKED_VERSION_PREFIX)) {
		patch(serverId, {
			...stopped,
			status: STOPPED,
			error: null,
			blockedReason: message.slice(BLOCKED_VERSION_PREFIX.length)
		});
	} else if (message.startsWith(SIGN_IN_REQUIRED_PREFIX)) {
		patch(serverId, {
			...stopped,
			status: STOPPED,
			error: null,
			signInNeeded: message.slice(SIGN_IN_REQUIRED_PREFIX.length)
		});
	} else {
		patch(serverId, { ...stopped, status: { type: 'Error', message }, error: message });
	}
}

/**
 * How long to wait for a start the backend already has under way, as after a
 * reload that lands while a server is still negotiating. Longer than the
 * supervisor's own negotiation deadline (20 s, `timing::NEGOTIATION_DEADLINE`
 * in process.rs), so a start that will settle always has.
 */
const SETTLE_WAIT_MS = 25_000;
const SETTLE_POLL_MS = 250;

/**
 * Whether the backend already has this server up, waiting out a start in
 * progress rather than starting it a second time — which the supervisor
 * refuses, and which left the row Failed beside a server that came up.
 *
 * A probe rather than an inference from an error message: "already running" is
 * prose, and matching on it would break the first time someone reworded it.
 */
async function isAlreadyRunning(serverId: string): Promise<boolean> {
	const deadline = Date.now() + SETTLE_WAIT_MS;
	for (;;) {
		let status: SidecarStatus | null;
		try {
			status = await callRpc<SidecarStatus | null>('mcp_server_status', { id: serverId });
		} catch {
			return false;
		}
		if (!status) return false;
		// Stopped or failed: the supervisor takes a new start from either.
		if (status.type !== 'Starting' || Date.now() >= deadline) return status.type === 'Ready';
		await sleep(SETTLE_POLL_MS);
	}
}

/**
 * Take over a server the backend is already running: read back what it
 * negotiated, re-list its tools, and put them into the registry.
 *
 * Everything after the spawn is the same work `startMcpServer` does, which is
 * the point — a reload should leave the app in the state it would have been in
 * had it started the server itself.
 */
async function adopt(config: McpServerConfig, catalogEntry: CatalogEntry | null): Promise<void> {
	const [connection, tools] = await Promise.all([
		callRpc<McpConnectionInfo | null>('mcp_connection_info', { id: config.id }),
		callRpc<McpToolDescriptor[]>('mcp_list_tools', { id: config.id, label: config.label })
	]);
	if (config.source.kind === 'catalog' && !manifests[config.id]) {
		await loadInstalledManifests([config]);
	}
	registerMcpTools(
		config.id,
		config.label,
		tools,
		installedDefaultTools(config.id, catalogEntry, tools)
	);
	patch(config.id, {
		status: { type: 'Ready' },
		connection,
		tools,
		error: null,
		busy: false
	});
	await probeCompanion(config);
}

/**
 * A browser's view of the servers the host already runs. The host starts
 * them itself (its window, or the server's auto-start), so each one that is
 * up is read back here as if this page had started it.
 */
export async function showRunningMcpServers(
	servers: McpServerConfig[],
	catalog: CatalogEntry[]
): Promise<void> {
	await Promise.all(
		servers.map(async (config) => {
			let status: SidecarStatus | null;
			try {
				status = await callRpc<SidecarStatus | null>('mcp_server_status', { id: config.id });
			} catch {
				return;
			}
			if (!status) return;
			if (status.type !== 'Ready') {
				patch(config.id, { status });
				return;
			}
			configs[config.id] = config;
			const entryId = catalogEntryId(config);
			const entry = entryId ? (catalog.find((e) => e.id === entryId) ?? null) : null;
			try {
				await adopt(config, entry);
			} catch (e) {
				patch(config.id, { error: errMessage(e) });
			}
		})
	);
}

/**
 * Ask whether a server's companion application is reachable, and record it.
 *
 * A server with no companion answers `unknown` and costs one round trip. Called
 * on start, from the row's "Check again", on the settings panel's slow poll,
 * and after a failed tool call — a failed call is the strongest signal the
 * companion dropped.
 */
export async function probeCompanion(config: McpServerConfig): Promise<CompanionStatus> {
	const entryId = config.source.kind === 'catalog' ? config.source.entryId : null;
	// A companion app runs beside the window; a browser has none to probe.
	if (!isTauriRuntime()) return { kind: 'unknown' };
	try {
		const companion = await rpc.mcp_probe_companion({
			id: config.id,
			entryId
		});
		patch(config.id, { companion });
		return companion;
	} catch {
		// A probe that could not run is not evidence the application is missing.
		patch(config.id, { companion: { kind: 'unknown' } });
		return { kind: 'unknown' };
	}
}

/** Stop a server and withdraw its tools. Idempotent. */
export async function stopMcpServer(serverId: string): Promise<void> {
	patch(serverId, { busy: true });
	unregisterMcpServer(serverId);
	try {
		await callRpc('mcp_stop_server', { id: serverId });
		patch(serverId, {
			status: STOPPED,
			connection: null,
			tools: [],
			companion: { kind: 'unknown' },
			error: null,
			busy: false
		});
	} catch (e) {
		// The tools are already withdrawn, so the agent is safe either way; the
		// row still has to say the stop did not go cleanly.
		patch(serverId, { status: { type: 'Error', message: errMessage(e) }, busy: false });
	}
}

/**
 * Stop a server, remove its files, and forget what the user approved for it.
 *
 * The approvals matter: the same server id can come back from a reinstall with
 * a different toolset, and inheriting "always allow" decisions the user made
 * about the old one would approve tools they never saw.
 */
export async function removeMcpServer(
	serverId: string,
	saved: McpServerConfig | null = null,
	sharesSignIn = false
): Promise<void> {
	await stopMcpServer(serverId);
	forgetServerApprovals(serverId);
	// The row hands its config over: one never started this session is not in
	// `configs`, and its secrets would otherwise be left behind.
	const config = saved ?? configs[serverId];
	// A remote server has nothing installed, and someone on a server who
	// isn't an admin may remove their own but uninstall nothing.
	if (config?.source.kind !== 'remote') {
		try {
			await callRpc('mcp_uninstall_server', { serverId });
		} catch (e) {
			patch(serverId, { error: errMessage(e) });
			return;
		}
	}
	// Ask the service to end the sign-in too, so Haruspex is not left listed
	// in its settings with a grant nothing holds. Best effort.
	// A sign-in other servers of its group still use stays, at the service
	// and here.
	if (config && isSignedIn(config) && !sharesSignIn) {
		const ended = isTauriRuntime()
			? rpc.mcp_remote_sign_out({ config, proxy: getSettings().proxy })
			: callRpc('mcp_remote_sign_out', { id: config.id });
		await ended.catch((e: unknown) => console.warn('mcp: could not end a sign-in:', errMessage(e)));
	}
	if (config) void forgetMcpSecrets(config, sharesSignIn);
	delete configs[serverId];
	delete states[serverId];
	delete manifests[serverId];
}

/** The tail of a server's stderr, for the inline diagnostic in an error row. */
export async function mcpServerLogs(serverId: string): Promise<string[]> {
	try {
		return await callRpc<string[]>('mcp_server_logs', { id: serverId });
	} catch {
		return [];
	}
}

/**
 * Start every server the settings say should be running.
 *
 * Sequential rather than parallel: each start spawns a child process and may
 * negotiate for several seconds, and a user with four servers watching four
 * rows flicker at once learns less than one watching them come up in order.
 * Failures do not stop the rest — one broken server must not hide the others.
 */
export async function startEnabledMcpServers(
	configs: McpServerConfig[],
	catalog: CatalogEntry[]
): Promise<void> {
	for (const config of configs) {
		const entryId = catalogEntryId(config);
		const entry = entryId ? (catalog.find((e) => e.id === entryId) ?? null) : null;
		await startMcpServer(config, entry);
	}
}

/**
 * The second status line: what is wrong when the process is fine but the
 * application it bridges to is not there. Null when there is nothing to say.
 *
 * The text is the catalog entry's own hint, carried through rather than
 * composed here — a third companion entry must be a JSON change.
 */
export function companionWarning(state: McpRuntimeState): string | null {
	return state.status.type === 'Ready' && state.companion.kind === 'disconnected'
		? state.companion.hint
		: null;
}

/**
 * Configurations by server id, so a failed tool call can re-probe without the
 * caller having to hand the config back. Populated on start.
 *
 * A plain object rather than a Map: nothing renders from it, so it is not
 * reactive state, and a Map living in a `.svelte.ts` module reads as though it
 * were.
 */
const configs: Record<string, McpServerConfig> = {};

// Re-probe the companion whenever a tool call fails. Registered once at module
// load: a failed call is the strongest signal an application has dropped, and
// re-probing here is what turns "it failed" into "Blender is not running".
setToolFailureHook((serverId) => {
	const config = configs[serverId];
	if (config) void probeCompanion(config);
});

/** Backend event carrying the id of a server whose toolset changed. */
const TOOLS_CHANGED_EVENT = 'mcp-tools-changed';

/**
 * Re-read one server's tools and re-register them.
 *
 * A running server can change what it publishes. Godot's gates 27 of its 29
 * toolsets off and reveals one when the model calls `godot_enable_toolset`,
 * which is useless if the tools it just exposed stay invisible until a
 * restart.
 *
 * The catalog defaults are re-read from `mcpNames` rather than passed in: the
 * notification arrives with nothing but an id, and the defaults were already
 * recorded when the server first registered.
 */
export async function refreshMcpTools(serverId: string): Promise<void> {
	const config = configs[serverId];
	// A server that stopped, or was removed, between the notification being
	// sent and this running. Nothing to refresh, and re-registering would
	// resurrect tools for a server that is gone.
	if (!config) return;
	try {
		const tools = await rpc.mcp_list_tools({
			id: serverId,
			label: config.label
		});
		const defaults = mcpDefaultTools(serverId);
		const on = readOnlyOn[serverId] ? [...defaults, ...readOnlyNames(tools)] : defaults;
		registerMcpTools(serverId, config.label, tools, on);
		patch(serverId, { tools });
	} catch (e) {
		// A call the server refused until the user signs in, which Rust
		// announces as a tools change: the row shows Sign in, by the
		// server's name, and its tools are withdrawn.
		if (errMessage(e).startsWith(SIGN_IN_REQUIRED_PREFIX)) {
			settleFailedStart(
				serverId,
				`${SIGN_IN_REQUIRED_PREFIX}${config.label} needs you to sign in.`
			);
		}
		// Anything else: the server went away mid-refresh. Its own stop path
		// withdraws the tools; failing loudly here would put an error on a
		// row whose server is fine or already known to be gone.
	}
}

/**
 * Listen for servers changing their toolset while running.
 *
 * Returns the unlisten handle. Called once at launch beside
 * `startConfiguredMcpServers`, from the root layout, so it covers every tab.
 */
export function listenForMcpToolChanges(): Promise<UnlistenFn> {
	return listen<string>(TOOLS_CHANGED_EVENT, (event) => {
		void refreshMcpTools(event.payload);
	});
}

/**
 * Start every configured server that should be running, in the background.
 *
 * Called once at app launch. Eager rather than lazy because a tool the model
 * cannot see is a tool it will not use: the schemas have to be in the registry
 * before the first message, not after something has already asked for them.
 *
 * Nothing is awaited by the caller — servers come up over the first few seconds
 * and their tools appear as they do, rather than holding the window closed
 * while four child processes negotiate.
 */
export async function startConfiguredMcpServers(): Promise<void> {
	adoptStoredApprovals();
	const configs = startableMcpServers();
	if (configs.length === 0) return;
	let catalog: CatalogEntry[];
	try {
		catalog = await rpc.mcp_catalog();
	} catch {
		// Without the catalog a catalog server has no defaultTools, so every one
		// of its tools would resolve as disabled. Better to start nothing than
		// to start servers whose tools are all invisible.
		return;
	}
	await startEnabledMcpServers(configs, catalog);
}

/** Human-readable one-liner for a status, for the row and for tests. */
export function statusLabel(state: McpRuntimeState): string {
	switch (state.status.type) {
		case 'Ready':
			return state.connection ? `Running · MCP ${state.connection.protocolVersion}` : 'Running';
		case 'Starting':
			return 'Starting…';
		case 'Error':
			return 'Failed';
		default:
			return 'Stopped';
	}
}
