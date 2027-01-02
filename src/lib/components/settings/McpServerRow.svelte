<script lang="ts">
	/**
	 * One configured MCP server: its status, what protocol it settled on, and
	 * the controls to run, configure or remove it.
	 *
	 * A non-technical user's entire diagnostic surface for a third-party server
	 * is this row, so a failure says what went wrong in words first, with the
	 * raw log available behind a disclosure rather than shouted.
	 */
	import ReportIssueButton from '#lib/components/ReportIssueButton.svelte';
	import { mcpLog } from '#lib/reportLogs.ts';
	import { pasteMcpSignIn } from '#lib/stores/mcpBrowserSignIn.ts';
	import type { McpServerConfig } from '#lib/ipc/gen/McpServerConfig.ts';
	import type { CatalogEntry } from '#lib/ipc/gen/CatalogEntry.ts';
	import { APP_TOOLCHEST_ENTRY } from '#lib/stores/appToolchest.svelte.ts';
	import {
		cancelMcpSignIn,
		catalogEntryId,
		companionWarning,
		installedDefaultTools,
		isSignedIn,
		mcpServerLogs,
		mcpState,
		probeCompanion,
		removeMcpServer,
		signInMcpServer,
		signOutMcpServer,
		startMcpServer,
		statusLabel,
		stopMcpServer
	} from '#lib/stores/mcpServers.svelte.ts';
	import { customEnvOf, replaceCustomEnv } from '#lib/stores/mcpSecrets.ts';
	import {
		existingAddonProjects,
		forgetUpdateNotice,
		mcpUpdateResult,
		mcpUpdateStatus,
		runningMcpUpdate,
		updateMcpServer
	} from '#lib/stores/mcpUpdate.svelte.ts';
	import { callRpc } from '#lib/ipc/transport.ts';
	import DownloadProgressBar from '#lib/components/settings/DownloadProgressBar.svelte';
	import { addonStepIndex, pickAndInstallAddon } from '#lib/stores/mcpAddon.ts';
	import McpToolList from '#lib/components/settings/McpToolList.svelte';
	import McpOwnAppForm from '#lib/components/settings/McpOwnAppForm.svelte';
	import { hasOwnApp, signsInAtGoogle } from '#lib/stores/mcpOwnApp.ts';
	import McpSetupWizard from '#lib/components/settings/McpSetupWizard.svelte';
	import McpCustomServerForm, {
		customServerLabel,
		type CustomServerForm
	} from '#lib/components/settings/McpCustomServerForm.svelte';
	import { errMessage } from '#lib/utils/error.ts';
	import { isAdminSession, sessionUserId } from '#lib/stores/sessionRole.svelte.ts';

	interface Props {
		config: McpServerConfig;
		entry: CatalogEntry | null;
		onchange: (next: McpServerConfig) => void;
		onremove: () => void;
		/**
		 * Another server of its sign-in group still uses its sign-in, so
		 * removing this one leaves the sign-in in place.
		 */
		sharesSignIn?: boolean;
		/** One a server user added for themselves: no app of their own, since
		 *  that signs in through a fixed port on the host. */
		own?: boolean;
	}

	const { config, entry, onchange, onremove, own = false, sharesSignIn = false }: Props = $props();

	let showTools = $state(false);
	let showSetup = $state(false);
	let showEdit = $state(false);
	let logs = $state<string[]>([]);
	let showLogs = $state(false);

	/** An admin of a server with users, who decides who else may use it. */
	const sharing = $derived(
		isAdminSession() &&
			sessionUserId() !== null &&
			// Its sign-in can create and publish apps, so it stays the admins'.
			catalogEntryId(config) !== APP_TOOLCHEST_ENTRY
	);
	const runtime = $derived(mcpState(config.id));
	const running = $derived(runtime.status.type === 'Ready');
	const failed = $derived(runtime.status.type === 'Error');
	const detail = $derived(statusLabel(runtime));
	// The second status line. A process that is fine while the application it
	// bridges to is absent is exactly the case a single green dot gets wrong.
	const companionHint = $derived(companionWarning(runtime));
	let reprobing = $state(false);

	// A companion addon is per project, so this stays available after setup is
	// finished: the user who starts a second Godot project needs it there too,
	// and should not have to walk back through a wizard to say so.
	const addonStep = $derived(entry ? addonStepIndex(entry.setup) : null);
	const addonProjects = $derived(config.addonProjects ?? []);
	const addonLabel = $derived(
		entry?.companion?.app
			? `Add the plugin to a ${entry.companion.app} project…`
			: 'Add the plugin to a project…'
	);
	let addingAddon = $state(false);
	let addonError = $state<string | null>(null);
	let addonAdded = $state<string | null>(null);

	async function addAddonProject(): Promise<void> {
		if (addonStep === null) return;
		addonError = null;
		addonAdded = null;
		addingAddon = true;
		try {
			const done = await pickAndInstallAddon(config, addonStep);
			if (!done) return;
			onchange(done.next);
			addonAdded = done.installedAt;
		} catch (e) {
			addonError = errMessage(e);
		} finally {
			addingAddon = false;
		}
	}

	/**
	 * What each proxy choice does, named against the settings the user can go
	 * and look at.
	 *
	 * A remote server's connection is ours to make, so the wording is about what
	 * Haruspex does. A stdio server's connections are its own; all we do is set
	 * environment variables and hope it reads them, so the wording names the
	 * variables and says "should" rather than "will".
	 *
	 * `title` on an <option> is not shown by every browser, so the same text
	 * also sits on the summary beside the control.
	 */
	const proxyHelp = $derived(
		config.source.kind === 'remote'
			? {
					auto: 'Haruspex connects through the proxy in Settings → Network, except for hosts on the Proxy Bypass List and localhost.',
					always:
						'Haruspex connects through the proxy in Settings → Network even for hosts on the Proxy Bypass List. localhost is still reached directly.',
					never: 'Haruspex connects directly, even when a proxy is set in Settings → Network.'
				}
			: {
					auto: 'Sets HTTP_PROXY, HTTPS_PROXY, ALL_PROXY and NO_PROXY (upper and lower case) from Settings → Network; NO_PROXY holds the Proxy Bypass List plus localhost. Connections this server makes should go through the proxy, if it reads these variables.',
					always:
						'Sets the same variables, but NO_PROXY holds only localhost — the Proxy Bypass List is ignored. Connections this server makes should go through the proxy even for hosts on that list.',
					never:
						'Sets no proxy environment variables for this server. Connections this server makes should be direct.'
				}
	);

	const proxySummary = $derived(
		config.source.kind === 'remote' ? 'For this connection' : 'Passed to the server; best effort'
	);

	async function recheckCompanion(): Promise<void> {
		reprobing = true;
		try {
			await probeCompanion(config);
		} finally {
			reprobing = false;
		}
	}

	async function toggleLogs(): Promise<void> {
		showLogs = !showLogs;
		if (showLogs) logs = await mcpServerLogs(config.id);
	}

	async function start(next: McpServerConfig = config): Promise<void> {
		await startMcpServer(next, entry);
	}

	const signedIn = $derived(isSignedIn(config));
	let signingIn = $state(false);
	let signInError = $state<string | null>(null);
	/** Set when the service only takes a 127.0.0.1 redirect: paste the address back. */
	let askPaste = $state(false);
	let pasted = $state('');
	let pasteError = $state<string | null>(null);

	async function submitPaste(): Promise<void> {
		pasteError = null;
		try {
			await pasteMcpSignIn(pasted);
			askPaste = false;
			pasted = '';
		} catch (e) {
			pasteError = errMessage(e);
		}
	}
	let showOwnApp = $state(false);
	const usesOwnApp = $derived(hasOwnApp(config));

	/** Sign in in the browser, save the config that lists the sign-in, and connect. */
	async function signIn(): Promise<void> {
		signInError = null;
		signingIn = true;
		askPaste = false;
		try {
			const next = await signInMcpServer(config, () => (askPaste = true));
			onchange(next);
			await start(next);
		} catch (e) {
			signInError = errMessage(e);
			// `needs_own_app` in oauth.rs: the service lets no app register itself.
			if (signInError.includes('Your own app')) {
				showOwnApp = true;
				// Google's form says what to do; the general line would only repeat it.
				if (signsInAtGoogle(config)) signInError = null;
			}
		} finally {
			signingIn = false;
			askPaste = false;
		}
	}

	/** Set when a sign-out could not end Haruspex's access at the service. */
	let notRevoked = $state(false);

	async function signOut(): Promise<void> {
		signInError = null;
		notRevoked = false;
		try {
			const { next, revoked } = await signOutMcpServer(config);
			onchange(next);
			notRevoked = !revoked;
		} catch (e) {
			signInError = errMessage(e);
		}
	}

	async function stop(): Promise<void> {
		await stopMcpServer(config.id);
	}

	/**
	 * The switch takes effect now, not at the next launch: off stops a
	 * running server, on starts one that is ready to.
	 */
	async function toggleEnabled(): Promise<void> {
		const next = { ...config, enabled: !config.enabled };
		onchange(next);
		if (!next.enabled) {
			if (running || runtime.status.type === 'Starting') await stop();
		} else if (next.setupComplete && blockedReason === null && !running) {
			await start(next);
		}
	}

	/**
	 * Finishing setup starts the server.
	 *
	 * Otherwise the wizard ends on a card that says nothing is running and a
	 * Start button the user has to notice — which is not what someone who just
	 * completed a five-step Google sign-in is expecting.
	 */
	function onSetupDone(finished: McpServerConfig): void {
		showSetup = false;
		if (finished.setupComplete && !running) void start(finished);
	}

	/**
	 * Save an edited custom server under the same id, so its stored variables,
	 * tool switches and always-allow decisions carry over. A running server is
	 * restarted to pick the change up.
	 */
	async function saveEdit({ program, args, env }: CustomServerForm): Promise<void> {
		if (config.source.kind !== 'custom') return;
		// A label the user never changed follows the program.
		const label =
			config.label === customServerLabel(config.source.program)
				? customServerLabel(program)
				: config.label;
		const next = await replaceCustomEnv(
			{ ...config, label, source: { kind: 'custom', program, args } },
			env
		);
		onchange(next);
		showEdit = false;
		if (running) {
			await stopMcpServer(config.id);
			await start(next);
		}
	}

	const updateStatus = $derived(mcpUpdateStatus(config.id));
	const runningUpdate = $derived(runningMcpUpdate());
	const updatingThis = $derived(runningUpdate?.serverId === config.id);
	const updateResult = $derived(mcpUpdateResult(config.id));
	// Known from the status before the server is ever started, and from the
	// refusal once it has been.
	const blockedReason = $derived(runtime.blockedReason ?? updateStatus?.blockedReason ?? null);
	// The addon projects an update will overwrite, waiting for a yes.
	let confirmProjects = $state<string[] | null>(null);
	let pendingUpdate = $state<McpServerConfig | null>(null);

	/**
	 * An update replaces the addon in every project it was added to, so those
	 * are listed first. Projects that have gone are dropped before asking.
	 */
	async function beginUpdate(): Promise<void> {
		if (!entry) return;
		let next = config;
		if (addonStep !== null && addonProjects.length > 0) {
			const existing = await existingAddonProjects(config);
			if (existing.length !== addonProjects.length) {
				next = { ...config, addonProjects: existing };
				onchange(next);
			}
			if (existing.length > 0) {
				pendingUpdate = next;
				confirmProjects = existing;
				return;
			}
		}
		await updateMcpServer(next, entry);
	}

	async function confirmUpdate(): Promise<void> {
		const next = pendingUpdate;
		confirmProjects = null;
		pendingUpdate = null;
		if (next && entry) await updateMcpServer(next, entry);
	}

	async function remove(): Promise<void> {
		await removeMcpServer(config.id, config, sharesSignIn);
		forgetUpdateNotice(config.id);
		onremove();
	}
</script>

<section class="settings-section" class:failed>
	<h2 title={updateStatus ? `Version ${updateStatus.installedVersion}` : undefined}>
		{config.label}
		{#if updateStatus?.updateAvailable}<span class="update-pill">Update</span>{/if}
	</h2>
	<div class="header">
		<label class="toggle-row">
			<input
				type="checkbox"
				checked={config.enabled}
				disabled={runtime.busy}
				onchange={toggleEnabled}
			/>
			<span>Enabled</span>
		</label>
		<span class="status" class:running class:failed>{detail}</span>
		{#if config.source.kind === 'remote'}
			<span class="remote" title={config.source.url}>remote</span>
		{/if}
		{#if runtime.connection}
			<span class="era">{runtime.connection.era === 'modern' ? 'stateless' : 'handshake'}</span>
		{/if}
		{#if runtime.tools.length}
			<span class="tool-count">{runtime.tools.length} tools</span>
		{/if}
	</div>

	{#if companionHint}
		<p class="companion">
			<span class="companion-state">
				{entry?.companion?.app ?? 'The application'} not connected
			</span>
			{companionHint}
			<button type="button" class="link-button" disabled={reprobing} onclick={recheckCompanion}>
				{reprobing ? 'Checking…' : 'Check again'}
			</button>
		</p>
	{/if}

	{#if !config.setupComplete}
		<p class="needs-setup">
			Setup unfinished.
			<button type="button" class="link-button" onclick={() => (showSetup = true)}>Continue</button>
		</p>
	{/if}

	{#if blockedReason}
		<p class="error">Stopped for a security problem: {blockedReason}</p>
	{/if}

	{#if signingIn}
		<p class="sign-in">
			Finish signing in in your browser.
			<button type="button" class="link-button" onclick={() => cancelMcpSignIn(config)}>
				Cancel
			</button>
		</p>
		{#if askPaste}
			<form
				class="sign-in paste"
				onsubmit={(e) => {
					e.preventDefault();
					void submitPaste();
				}}
			>
				<input
					type="url"
					bind:value={pasted}
					placeholder="Address the sign-in tab ended on"
					aria-label="Address the sign-in tab ended on"
					title="This service only sends you back to 127.0.0.1, which this browser can't reach. After you allow access, copy the address from the tab's address bar."
				/>
				<button type="submit" disabled={!pasted.trim()}>Finish</button>
			</form>
			{#if pasteError}<p class="error">{pasteError}</p>{/if}
		{/if}
	{:else if runtime.signInNeeded}
		<p class="sign-in">
			{runtime.signInNeeded}
			<button
				type="button"
				disabled={runtime.busy}
				title="Opens the service's sign-in page in your browser."
				onclick={signIn}
			>
				Sign in
			</button>
		</p>
	{/if}
	{#if signInError}
		<p class="error">{signInError}</p>
	{/if}
	{#if notRevoked}
		<p class="sign-out-note">
			Signed out here. To end Haruspex's access, remove it in the service's settings.
		</p>
	{/if}

	{#if runtime.error}
		<p class="error">
			{runtime.error}
			<ReportIssueButton
				inline
				where={`MCP server "${config.label}"`}
				error={runtime.error}
				log={mcpLog(config.id)}
				logTitle="The server's output"
			/>
		</p>
	{/if}

	{#if updateStatus?.updateAvailable && entry}
		<div class="update">
			<span class="hint">Version {updateStatus.pinnedVersion} is available.</span>
			<button
				type="button"
				disabled={runningUpdate !== null || runtime.busy || confirmProjects !== null}
				onclick={beginUpdate}
			>
				{updatingThis ? 'Updating…' : 'Update'}
			</button>
		</div>
	{/if}

	{#if confirmProjects}
		<div class="confirm">
			<p>Update replaces the {entry?.companion?.app ?? ''} addon in these projects:</p>
			<ul>
				{#each confirmProjects as project (project)}<li>{project}</li>{/each}
			</ul>
			<button type="button" onclick={confirmUpdate}>Update</button>
			<button
				type="button"
				onclick={() => {
					confirmProjects = null;
					pendingUpdate = null;
				}}
			>
				Cancel
			</button>
		</div>
	{/if}

	{#if updatingThis && runningUpdate}
		<p class="update-note ok">{runningUpdate.stage}</p>
		{#if runningUpdate.progress}
			<DownloadProgressBar
				progress={runningUpdate.progress}
				oncancel={() => void callRpc('mcp_cancel_install')}
			/>
		{/if}
	{/if}

	{#if updateResult}
		<p
			class="update-note"
			class:ok={updateResult.ok}
			class:error={!updateResult.ok}
			title={updateResult.detail ?? undefined}
		>
			{updateResult.text}
		</p>
	{/if}

	<!-- Available whether or not the server failed: a running server's own
	     output is where you look when it is answering but doing the wrong
	     thing. The Log Viewer's MCP tab shows the same buffer. -->
	<button type="button" class="link-button" onclick={toggleLogs}>
		{showLogs ? 'Hide output' : 'Show output'}
	</button>
	{#if showLogs}
		<pre class="logs">{logs.join('\n') || 'No output.'}</pre>
	{/if}

	<div class="actions">
		{#if running}
			<button type="button" disabled={runtime.busy} onclick={stop}>Stop</button>
		{:else}
			<button
				type="button"
				disabled={runtime.busy || !config.setupComplete || blockedReason !== null}
				title={blockedReason !== null ? 'Update to start it.' : undefined}
				onclick={() => start()}
			>
				Start
			</button>
		{/if}
		{#if entry?.setup.length}
			<button type="button" onclick={() => (showSetup = !showSetup)}>
				{showSetup ? 'Close setup' : 'Setup'}
			</button>
		{/if}
		{#if config.source.kind === 'custom'}
			<button type="button" disabled={runtime.busy} onclick={() => (showEdit = !showEdit)}>
				{showEdit ? 'Close' : 'Edit'}
			</button>
		{/if}
		<button type="button" onclick={() => (showTools = !showTools)}>
			{showTools ? 'Hide tools' : 'Tools'}
		</button>
		{#if config.source.kind === 'remote' && !own}
			<button
				type="button"
				title="Sign in as an app you registered with the service, for one that lets no app register itself."
				onclick={() => (showOwnApp = !showOwnApp)}
			>
				{showOwnApp ? 'Close' : 'Your own app'}
			</button>
		{/if}
		{#if signedIn}
			<button
				type="button"
				disabled={runtime.busy || signingIn}
				title={config.signInGroup
					? 'Signs out every server added with this one: they share one sign-in.'
					: "Ends Haruspex's access at the service, when it allows that, and forgets the sign-in here."}
				onclick={signOut}
			>
				Sign out
			</button>
		{/if}
		<button type="button" class="danger" onclick={remove}>Remove</button>
	</div>

	{#if addonStep !== null && entry}
		<div class="addon">
			<button type="button" disabled={addingAddon} onclick={addAddonProject}>
				{addingAddon ? 'Installing…' : addonLabel}
			</button>
			{#if addonProjects.length > 0}
				<p class="hint" title={addonProjects.join('\n')}>
					Added to {addonProjects.length}
					{addonProjects.length === 1 ? 'project' : 'projects'}.
				</p>
			{/if}
			{#if addonAdded}<p class="hint">Added to {addonAdded}</p>{/if}
			{#if addonError}<p class="error">{addonError}</p>{/if}
		</div>
	{/if}

	{#if usesOwnApp && !showOwnApp}
		<p class="sign-out-note">Signs in as your own app.</p>
	{/if}
	{#if showOwnApp && config.source.kind === 'remote'}
		<McpOwnAppForm {config} {onchange} ondone={() => (showOwnApp = false)} />
	{/if}

	{#if showEdit && config.source.kind === 'custom'}
		<div class="edit">
			<McpCustomServerForm
				program={config.source.program}
				args={config.source.args}
				env={customEnvOf(config)}
				saveLabel="Save"
				onsave={saveEdit}
			/>
		</div>
	{/if}

	{#if showSetup && entry}
		<McpSetupWizard
			{config}
			steps={entry.setup}
			{onchange}
			ondone={onSetupDone}
			oncancel={() => (showSetup = false)}
		/>
	{/if}

	<div class="access-section">
		<span class="access-label">Available in</span>
		<div class="access-checks">
			<label
				class="access-check"
				title="Expose this server's tools in interactive Chat turns (off in Lean mode)."
			>
				<input
					type="checkbox"
					checked={config.access.chat}
					onchange={(e) =>
						onchange({
							...config,
							access: { ...config.access, chat: e.currentTarget.checked }
						})}
				/>
				<span>Chat</span>
			</label>
			<label
				class="access-check"
				title="Default for new Code sessions. Individual sessions can override this in their Extras menu."
			>
				<input
					type="checkbox"
					checked={config.access.code}
					onchange={(e) =>
						onchange({
							...config,
							access: { ...config.access, code: e.currentTarget.checked }
						})}
				/>
				<span>Code</span>
			</label>
			<label
				class="access-check"
				title="Expose this server's tools in Shell tabs switched to Full access. Read-only Shell never uses MCP tools."
			>
				<input
					type="checkbox"
					checked={config.access.shell}
					onchange={(e) =>
						onchange({
							...config,
							access: { ...config.access, shell: e.currentTarget.checked }
						})}
				/>
				<span>Shell (Full access)</span>
			</label>
			{#if sharing}
				<label
					class="access-check"
					title="Let people who aren't admins use it too. Its tools act as the account it was set up with."
				>
					<input
						type="checkbox"
						checked={config.shared ?? false}
						onchange={(e) => onchange({ ...config, shared: e.currentTarget.checked })}
					/>
					<span>Everyone</span>
				</label>
			{/if}
		</div>
		<p class="access-hint">
			Code sessions can override this in their Extras menu.{entry?.id === 'github' ||
			entry?.id === 'github-hosted'
				? ' Home cards and PR badges still use GitHub while this server is enabled.'
				: ''}
		</p>
	</div>

	<label class="proxy-choice">
		Proxy
		<select
			value={config.proxyUse}
			onchange={(e) =>
				onchange({ ...config, proxyUse: e.currentTarget.value as McpServerConfig['proxyUse'] })}
		>
			<option value="auto" title={proxyHelp.auto}>Use the app setting</option>
			<option value="always" title={proxyHelp.always}>Always</option>
			<option value="never" title={proxyHelp.never}>Never</option>
		</select>
		<span class="hint" title={proxyHelp[config.proxyUse]}>{proxySummary}</span>
	</label>

	{#if showTools}
		<McpToolList
			server={config}
			tools={runtime.tools}
			toolEnabled={config.toolEnabled as Record<string, boolean>}
			defaultTools={installedDefaultTools(config.id, entry, runtime.tools)}
			onchange={(toolEnabled) => onchange({ ...config, toolEnabled })}
		/>
	{/if}
</section>

<style>
	.edit {
		margin-top: 0.75rem;
	}
	.addon {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 0.5rem;
		margin-top: 0.5rem;
	}
	.addon .hint {
		margin: 0;
	}
	.failed {
		border-color: var(--danger, #ef4444);
	}
	.update-pill {
		margin-left: 0.5rem;
		padding: 0.05rem 0.45rem;
		border-radius: 999px;
		background: var(--accent-soft);
		color: var(--accent);
		font-size: 0.7rem;
		font-weight: 600;
		vertical-align: middle;
	}
	.update {
		display: flex;
		align-items: center;
		gap: 0.5rem;
		margin: 0.5rem 0;
	}
	.update .hint,
	.confirm,
	.update-note {
		font-size: 0.9em;
	}
	.update-note.ok {
		color: var(--text-secondary, #a8a29e);
	}
	.confirm ul {
		margin: 0.25rem 0 0.5rem;
		padding-left: 1.25rem;
		font-family: var(--font-mono, monospace);
		font-size: 0.85em;
	}
	.header {
		display: flex;
		align-items: center;
		gap: 0.6rem;
		flex-wrap: wrap;
	}
	.status,
	.era,
	.remote,
	.tool-count {
		font-size: 0.85em;
		color: var(--text-secondary, #a8a29e);
	}
	.remote {
		border: 1px solid var(--border-subtle, #292524);
		border-radius: 3px;
		padding: 0 0.35rem;
	}
	.status.running {
		color: var(--accent, #14b8a6);
	}
	.status.failed {
		color: var(--danger, #ef4444);
	}
	.needs-setup,
	.companion,
	.sign-in,
	.error {
		font-size: 0.9em;
	}
	.sign-out-note {
		font-size: 0.9em;
		color: var(--text-secondary, #a8a29e);
	}
	.sign-in {
		display: flex;
		align-items: center;
		gap: 0.5rem;
		flex-wrap: wrap;
	}
	.paste {
		display: flex;
		gap: 0.4rem;
	}
	.paste input {
		flex: 1;
		min-width: 0;
	}
	.companion {
		border-left: 3px solid var(--warning, #d97706);
		padding-left: 0.75rem;
	}
	.companion-state {
		font-weight: 600;
		display: block;
	}
	.error {
		color: var(--danger, #ef4444);
	}
	.logs {
		max-height: 12rem;
		overflow: auto;
		font-size: 0.8em;
		white-space: pre-wrap;
	}
	.actions {
		display: flex;
		gap: 0.5rem;
		margin-top: 0.5rem;
	}
	.access-section {
		margin-top: 0.5rem;
		font-size: 0.9em;
	}
	.access-label {
		display: inline-block;
		margin-right: 0.6rem;
		color: var(--text-secondary, #a8a29e);
	}
	.access-checks {
		display: inline-flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 0.75rem;
	}
	.access-check {
		display: inline-flex;
		align-items: center;
		gap: 0.3rem;
		cursor: pointer;
	}
	.access-hint {
		margin: 0.25rem 0 0;
		font-size: 0.85em;
		color: var(--text-secondary, #a8a29e);
	}
	.proxy-choice {
		display: flex;
		align-items: center;
		gap: 0.5rem;
		flex-wrap: wrap;
		margin-top: 0.5rem;
		font-size: 0.9em;
	}
	.proxy-choice .hint {
		color: var(--text-secondary, #a8a29e);
		font-size: 0.85em;
	}
	.link-button {
		background: none;
		border: none;
		padding: 0;
		color: var(--accent, #14b8a6);
		cursor: pointer;
	}
	.danger {
		color: var(--danger, #ef4444);
	}
</style>
