<script lang="ts">
	/**
	 * The MCP servers section: the configured servers, the catalog to add more,
	 * and the tier-3 escape hatch for a server the user supplies themselves.
	 *
	 * Owns the CRUD around `settings.integrations.mcp.servers`, the same way
	 * `EmailSection` owns the email accounts. Live state — running, failed,
	 * which tools — lives in `mcpServers.svelte.ts`, because it is not
	 * configuration and must not be persisted.
	 */
	import { callRpc, isTauriRuntime } from '#lib/ipc/transport.ts';
	import { listenMcpInstallProgress } from '#lib/models/progress.ts';
	import { onMount, onDestroy } from 'svelte';
	import {
		DEFAULT_MCP_ACCESS,
		getSettings,
		mcpServersSaved,
		setMcpServers
	} from '#lib/stores/settings.ts';
	import { snapshot } from '#lib/utils/snapshot.ts';
	import { personalSettingsOnly } from '#lib/stores/sessionRole.svelte.ts';
	import { storeCustomEnv, storeMcpSecret } from '#lib/stores/mcpSecrets.ts';
	import type { McpServerConfig } from '#lib/ipc/gen/McpServerConfig.ts';
	import type { CatalogEntry } from '#lib/ipc/gen/CatalogEntry.ts';
	import type { RuntimeAvailability } from '#lib/ipc/gen/RuntimeAvailability.ts';
	import type { DownloadProgress } from '#lib/ipc/gen/DownloadProgress.ts';
	import McpServerRow from '#lib/components/settings/McpServerRow.svelte';
	import McpCatalogBrowser from '#lib/components/settings/McpCatalogBrowser.svelte';
	import McpCustomServerForm, {
		customServerLabel,
		type CustomServerForm
	} from '#lib/components/settings/McpCustomServerForm.svelte';
	import {
		catalogEntryId,
		loadInstalledManifests,
		isSignedIn,
		probeCompanion,
		showRunningMcpServers,
		startMcpServer,
		stopMcpServer
	} from '#lib/stores/mcpServers.svelte.ts';
	import { addToSuite, groupPeers, shareSignIn, type SuiteAccess } from '#lib/stores/mcpSuites.ts';
	import Modal from '#lib/components/Modal.svelte';
	import { refreshUpdateStatuses } from '#lib/stores/mcpUpdate.svelte.ts';
	import { openSettings } from '#lib/stores/settingsNav.svelte.ts';
	import { newId } from '#lib/utils/id.ts';
	import { errMessage } from '#lib/utils/error.ts';

	/**
	 * How often to re-check companion applications while this panel is open.
	 *
	 * The realistic flow is: the user reads "Blender is not connected", alt-tabs
	 * to Blender, starts the add-on, and comes back. Without a poll they would
	 * be looking at a stale warning and have to find the "Check again" button to
	 * learn it is fixed. Slow, and only while the panel is visible — a loopback
	 * connect is cheap but not free, and nothing off-screen needs it.
	 */
	const COMPANION_POLL_MS = 5000;

	/** The window, rather than a browser on Remote control. */
	const desktop = isTauriRuntime();
	/**
	 * Someone on a server who isn't an admin: they see the servers an admin
	 * shared, and add remote servers of their own (`save_own_servers`).
	 */
	const ownOnly = personalSettingsOnly();
	let servers = $state<McpServerConfig[]>(snapshot(getSettings().integrations.mcp.servers));
	let catalog = $state<CatalogEntry[]>([]);
	let runtimes = $state<RuntimeAvailability | null>(null);
	let progress = $state<DownloadProgress | null>(null);
	let installingId = $state<string | null>(null);
	let error = $state<string | null>(null);
	let showCatalog = $state(false);
	let showCustom = $state(false);
	let showRemote = $state(false);
	let remoteUrl = $state('');
	let remoteToken = $state('');
	let unlisten: (() => void) | null = null;
	let companionPoll: ReturnType<typeof setInterval> | null = null;

	const installedEntryIds = $derived(servers.flatMap((s) => catalogEntryId(s) ?? []));

	/**
	 * Missing runtimes are a broken install of Haruspex, not of a server, so
	 * they are named at the top of the section rather than left to fail an
	 * install halfway through.
	 */
	const runtimeWarning = $derived.by(() => {
		if (!runtimes) return null;
		const missing = [!runtimes.node && 'Node', !runtimes.npm && 'npm', !runtimes.uv && 'uv'].filter(
			(x): x is string => typeof x === 'string'
		);
		if (missing.length === 0) return null;
		return `${missing.join(', ')} ${missing.length === 1 ? 'is' : 'are'} missing from this installation of Haruspex. Servers that need ${missing.length === 1 ? 'it' : 'them'} cannot be installed. Reinstalling the app should restore ${missing.length === 1 ? 'it' : 'them'}.`;
	});

	function persist(next: McpServerConfig[]): void {
		servers = next;
		setMcpServers(next);
		// A browser's save goes to the host, which may refuse it.
		if (!desktop) void mcpServersSaved().catch((e: unknown) => (error = errMessage(e)));
	}

	async function install(entry: CatalogEntry): Promise<void> {
		error = null;
		const id = newId('mcp');
		if (entry.acquisition.kind === 'remote') {
			addHosted(entry, entry.acquisition.url, id);
			return;
		}
		// It has no fixed address: its own settings find and connect it.
		if (entry.acquisition.kind === 'selfHosted') {
			showCatalog = false;
			openSettings('code', entry.id);
			return;
		}
		installingId = entry.id;
		progress = null;
		try {
			// Downloads are our own egress, so they follow the app proxy with no
			// per-server override to consult.
			await callRpc('mcp_install_server', {
				entryId: entry.id,
				serverId: id,
				proxy: getSettings().proxy
			});
			const server: McpServerConfig = {
				id,
				label: entry.name,
				enabled: true,
				addonProjects: [],
				source: { kind: 'catalog', entryId: entry.id },
				secrets: {},
				toolEnabled: {},
				proxyUse: 'auto',
				// An entry with no setup steps is ready immediately; one with
				// steps is not startable until the wizard says so.
				setupComplete: entry.setup.length === 0,
				access: { ...DEFAULT_MCP_ACCESS }
			};
			persist([...servers, server]);
			void loadInstalledManifests([server]);
			showCatalog = false;
		} catch (e) {
			error = errMessage(e);
		} finally {
			installingId = null;
			progress = null;
		}
	}

	/**
	 * A hosted entry installs nothing: it becomes a remote server that keeps
	 * its entry id, for its icon and tested default tools. It is started at
	 * once, so the card shows Sign in straight away.
	 */
	function addHosted(entry: CatalogEntry, url: string, id: string): void {
		const server: McpServerConfig = {
			id,
			label: entry.name,
			enabled: true,
			addonProjects: [],
			source: { kind: 'remote', url, entryId: entry.id },
			secrets: {},
			toolEnabled: {},
			proxyUse: 'auto',
			setupComplete: true,
			access: { ...DEFAULT_MCP_ACCESS }
		};
		persist([...servers, server]);
		showCatalog = false;
		void startMcpServer(server, entry);
	}

	async function cancelInstall(): Promise<void> {
		await callRpc('mcp_cancel_install');
	}

	async function addCustom({ program, args, env }: CustomServerForm): Promise<void> {
		let server: McpServerConfig = {
			id: newId('mcp'),
			addonProjects: [],
			label: customServerLabel(program),
			enabled: true,
			source: { kind: 'custom', program, args },
			secrets: {},
			toolEnabled: {},
			proxyUse: 'auto',
			// No catalog entry means no setup steps to complete.
			setupComplete: true,
			access: { ...DEFAULT_MCP_ACCESS }
		};
		server = await storeCustomEnv(server, env);
		persist([...servers, server]);
		showCustom = false;
	}

	async function addRemote(): Promise<void> {
		const url = remoteUrl.trim();
		if (!url) return;
		let label = url;
		try {
			label = new URL(url).host;
		} catch {
			// An unparseable URL is rejected by the backend with a message about
			// what was typed; falling back to the raw string keeps the row
			// identifiable until then.
		}
		let server: McpServerConfig = {
			id: newId('mcp'),
			label,
			enabled: true,
			addonProjects: [],
			source: { kind: 'remote', url },
			secrets: {},
			toolEnabled: {},
			proxyUse: 'auto',
			// Nothing to install and no setup steps, so it is ready at once.
			setupComplete: true,
			access: { ...DEFAULT_MCP_ACCESS }
		};
		// The pasted credential is a secret like any other, under the key the
		// backend reads, and kept out of the settings like the rest.
		if (remoteToken.trim()) {
			server = await storeMcpSecret(server, 'remoteToken', remoteToken.trim());
		}
		persist([...servers, server]);
		remoteUrl = '';
		remoteToken = '';
		showRemote = false;
	}

	/**
	 * A suite's card: a server for each member picked, sharing one sign-in.
	 * Started at once, so each row shows Sign in straight away.
	 */
	function addSuite(suite: CatalogEntry, members: CatalogEntry[], access: SuiteAccess): void {
		const { servers: all, added } = addToSuite(servers, suite, members, access, newId);
		if (added.length === 0) return;
		persist(all);
		showCatalog = false;
		for (const server of added) void startMcpServer(server, entryFor(server));
	}

	/**
	 * Keep a row's change, and give the other servers of its sign-in group
	 * the same sign-in: one that just signed in connects, one that was
	 * signed out stops and shows Sign in.
	 */
	function changeServer(next: McpServerConfig): void {
		const before = new Map(servers.map((s) => [s.id, isSignedIn(s)]));
		const replaced = servers.map((s) => (s.id === next.id ? next : s));
		const { servers: all, moved } = shareSignIn(replaced, next);
		persist(all);
		for (const peer of moved) {
			if (isSignedIn(peer) === before.get(peer.id)) continue;
			const entry = entryFor(peer);
			void (async () => {
				if (!isSignedIn(peer)) await stopMcpServer(peer.id);
				await startMcpServer(peer, entry);
			})();
		}
	}

	function entryFor(config: McpServerConfig): CatalogEntry | null {
		const entryId = catalogEntryId(config);
		return entryId ? (catalog.find((e) => e.id === entryId) ?? null) : null;
	}

	onMount(async () => {
		try {
			catalog = await callRpc<CatalogEntry[]>('mcp_catalog');
		} catch (e) {
			error = errMessage(e);
		}
		// The row's tool defaults come from what was installed, including for
		// servers that are not running.
		void loadInstalledManifests(servers);
		// A browser didn't start the host's servers, so it asks which are up.
		if (!desktop) void showRunningMcpServers(servers, catalog);
		void refreshUpdateStatuses(servers);
		try {
			runtimes = await callRpc<RuntimeAvailability>('mcp_runtimes_available');
		} catch {
			// A failed probe is not worth an error banner: the install itself
			// will still say what went wrong, and every kind stays enabled.
		}
		unlisten = await listenMcpInstallProgress((p) => {
			progress = p;
		});
		// A companion app runs beside the window; a browser has none to probe.
		if (!desktop) return;
		companionPoll = setInterval(() => {
			for (const server of servers) {
				if (server.source.kind === 'catalog') void probeCompanion(server);
			}
		}, COMPANION_POLL_MS);
	});

	onDestroy(() => {
		unlisten?.();
		if (companionPoll !== null) clearInterval(companionPoll);
	});
</script>

<section class="settings-section">
	<h2>MCP integrations</h2>
	<p class="section-help">Connect Haruspex to other services through MCP servers.</p>

	{#if runtimeWarning && !ownOnly}
		<p class="warning">{runtimeWarning}</p>
	{/if}
	{#if ownOnly}
		<p class="section-help">
			Servers an admin shares are listed here too. You can add remote servers of your own.
		</p>
	{/if}
	{#if error}
		<p class="error">{error}</p>
	{/if}

	{#if servers.length === 0}
		<p class="section-help">No servers yet.</p>
	{/if}

	<div class="actions">
		{#if !ownOnly}
			<button
				type="button"
				title="Servers Haruspex knows how to set up for you."
				onclick={() => (showCatalog = true)}
			>
				Add from the catalog
			</button>
		{/if}
		{#if desktop}
			<!-- Its program would run on the host, so only the app adds one. -->
			<button
				type="button"
				class="advanced"
				title="An MCP server you already have on this machine. Nothing is installed."
				onclick={() => (showCustom = !showCustom)}
			>
				{showCustom ? 'Close' : 'Add a server on this computer'}
			</button>
		{/if}
		<button
			type="button"
			class="advanced"
			title="Connect to an MCP server running elsewhere. Nothing is installed."
			onclick={() => (showRemote = !showRemote)}
		>
			{showRemote ? 'Close' : 'Add a remote server'}
		</button>
	</div>

	<Modal
		open={showCatalog}
		title="Add from the catalog"
		labelledBy="mcp-catalog-title"
		maxWidth={640}
		dismissable
		onclose={() => (showCatalog = false)}
	>
		{#if error}<p class="error">{error}</p>{/if}
		<McpCatalogBrowser
			entries={catalog}
			{installedEntryIds}
			{runtimes}
			{progress}
			{installingId}
			oninstall={install}
			onaddsuite={addSuite}
			oncancel={cancelInstall}
		/>
	</Modal>

	{#if showRemote}
		<div class="custom-form">
			<p class="warning">
				This server sees whatever the assistant sends it, including parts of your conversation.
			</p>
			<label>
				Server URL
				<input
					bind:value={remoteUrl}
					placeholder="https://mcp.example.com/mcp"
					title="Saved in plain settings. Put a key in the token field, not the URL."
				/>
			</label>
			<label>
				Token or API key (optional)
				<input type="password" bind:value={remoteToken} placeholder="Leave blank if none" />
			</label>
			<p
				class="section-help"
				title={ownOnly ? 'Your own servers reach only public addresses.' : undefined}
			>
				Leave the token blank for a server you sign in to in the browser.
			</p>
			<button type="button" disabled={!remoteUrl.trim()} onclick={addRemote}>Add</button>
		</div>
	{/if}

	{#if showCustom}
		<div class="custom-form">
			<p class="section-help">Run an MCP server you already have on this machine.</p>
			<McpCustomServerForm saveLabel="Add" onsave={addCustom} />
		</div>
	{/if}
</section>

<!-- One card per server, siblings of the card above rather than rows inside it:
	 a configured server has its own status, tools, setup and proxy choice, which
	 is more than a row can carry legibly. -->
{#each servers as config (config.id)}
	{#if ownOnly && config.shared}
		<!-- An admin's: theirs to change, with their account. -->
		<fieldset class="shared" disabled title="An admin shared it. Only an admin can change it.">
			<McpServerRow {config} entry={entryFor(config)} onchange={() => {}} onremove={() => {}} />
		</fieldset>
	{:else}
		<McpServerRow
			{config}
			entry={entryFor(config)}
			own={ownOnly}
			sharesSignIn={groupPeers(servers, config).length > 0}
			onchange={changeServer}
			onremove={() => persist(servers.filter((s) => s.id !== config.id))}
		/>
	{/if}
{/each}

<style>
	.warning {
		border-left: 3px solid var(--warning, #d97706);
		padding-left: 0.75rem;
		font-size: 0.9em;
	}
	.error {
		color: var(--danger, #ef4444);
		font-size: 0.9em;
	}
	.actions {
		display: flex;
		gap: 0.5rem;
		margin-top: 0.75rem;
	}
	.advanced {
		font-size: 0.9em;
	}
	.shared {
		border: none;
		margin: 0;
		padding: 0;
	}
	.custom-form {
		margin-top: 0.75rem;
		display: flex;
		flex-direction: column;
		gap: 0.5rem;
	}
</style>
