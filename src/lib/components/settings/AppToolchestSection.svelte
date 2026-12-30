<script lang="ts">
	/**
	 * Settings → Code → App Toolchest: find the user's App Toolchest, sign in to
	 * it, and see how the connection stands.
	 */
	import { onMount } from 'svelte';
	import AppToolchestCertificate from '#lib/components/settings/AppToolchestCertificate.svelte';
	import DeployedApps from '#lib/components/settings/DeployedApps.svelte';
	import type { AppToolchestProbe } from '#lib/ipc/gen/AppToolchestProbe.ts';
	import {
		adoptAppToolchest,
		appToolchest,
		appToolchestServer,
		checkAppToolchest,
		connectAppToolchest,
		defaultAppToolchestUrl,
		disconnectAppToolchest,
		findAppToolchest,
		handAddedFor,
		isLoopback,
		isUnencrypted,
		mayConnectAppToolchest,
		signInAppToolchest,
		trustNewCertificate,
		type AppToolchestView
	} from '#lib/stores/appToolchest.svelte.ts';
	import { pasteMcpSignIn } from '#lib/stores/mcpBrowserSignIn.ts';
	import { cancelMcpSignIn } from '#lib/stores/mcpServers.svelte.ts';
	import { isAdminSession, sessionUserId } from '#lib/stores/sessionRole.svelte.ts';
	import { errMessage } from '#lib/utils/error.ts';
	import { openInBrowser } from '#lib/utils/openInBrowser.ts';

	const DOCS = 'https://tmac1973.github.io/app-toolchest';

	const LABELS: Record<AppToolchestView, string> = {
		not_configured: 'Not connected',
		offline: 'Offline',
		certificate_changed: 'Certificate changed',
		sign_in: 'Sign in needed',
		too_old: 'Too old',
		cannot_create: "Can't create apps",
		ready: 'Connected'
	};

	const allowed = mayConnectAppToolchest();
	/** A server with users, whose apps an admin looks after. */
	const forOthers = $derived(isAdminSession() && sessionUserId() !== null);
	const connection = $derived(appToolchest());
	const address = $derived(connection.address);

	let typed = $state('');
	let found = $state<AppToolchestProbe | null>(null);
	/** Nothing at the default address isn't an error: most people have no App Toolchest. */
	let nothingYet = $state(false);
	let error = $state<string | null>(null);
	let busy = $state<'finding' | 'connecting' | 'signing_in' | 'disconnecting' | null>(null);
	let askPaste = $state(false);
	let pasted = $state('');
	let finding = 0;

	const byHand = $derived(found ? handAddedFor(found.mcpUrl) : null);
	const verb = $derived(found?.certificate ? 'Trust and connect' : byHand ? 'Use it' : 'Connect');

	onMount(async () => {
		if (!allowed) return;
		// Also when there is none: it may have been removed in MCP servers.
		await checkAppToolchest();
		if (!appToolchestServer()) await findDefault();
	});

	async function findDefault(): Promise<void> {
		const mine = ++finding;
		const url = await defaultAppToolchestUrl().catch(() => 'http://localhost:8080');
		if (mine !== finding) return;
		typed = url;
		await find(true);
	}

	/** Another address: what a search for the one before finds is no answer to it. */
	function retyped(): void {
		finding++;
		found = null;
		if (busy === 'finding') busy = null;
	}

	async function find(quiet = false): Promise<void> {
		const mine = ++finding;
		found = null;
		error = null;
		nothingYet = false;
		busy = 'finding';
		try {
			const answer = await findAppToolchest(typed);
			if (mine === finding) found = answer;
		} catch (e) {
			if (mine !== finding) return;
			if (quiet) nothingYet = true;
			else error = errMessage(e);
		} finally {
			if (mine === finding) busy = null;
		}
	}

	/** Look at the address the server says it is set up for. */
	function useOther(other: string): Promise<void> {
		typed = other;
		return find();
	}

	async function run(what: typeof busy, work: () => Promise<void>): Promise<void> {
		error = null;
		busy = what;
		try {
			await work();
		} catch (e) {
			error = errMessage(e);
		} finally {
			busy = null;
			askPaste = false;
			pasted = '';
		}
	}

	function connect(): Promise<void> {
		const answer = found;
		if (!answer) return Promise.resolve();
		const existing = byHand;
		return run('connecting', () =>
			existing ? adoptAppToolchest(existing, answer) : connectAppToolchest(answer)
		);
	}

	const signIn = () => run('signing_in', () => signInAppToolchest(() => (askPaste = true)));

	async function finishPaste(): Promise<void> {
		error = null;
		try {
			await pasteMcpSignIn(pasted.trim());
		} catch (e) {
			error = errMessage(e);
		}
	}

	function cancelSignIn(): void {
		const server = appToolchestServer();
		if (server) cancelMcpSignIn(server);
	}

	async function disconnect(): Promise<void> {
		await run('disconnecting', disconnectAppToolchest);
		if (!appToolchestServer()) await findDefault();
	}
</script>

<section class="settings-section" id="app-toolchest">
	<h2>App Toolchest</h2>
	{#if !allowed}
		<p class="help">Set this up in Haruspex on the computer it runs on, or ask an admin.</p>
	{:else if address}
		<div class="row">
			<code title={address}>{address}</code>
			<span class="state {connection.state}" role="status">
				{connection.checking ? 'Checking…' : LABELS[connection.state]}
			</span>
		</div>
		{#if !connection.checking}
			{#if connection.state === 'offline'}
				<p class="help">{connection.detail ?? "It doesn't answer."}</p>
			{:else if connection.state === 'certificate_changed' && connection.offered?.certificate}
				<AppToolchestCertificate certificate={connection.offered.certificate} {address} />
			{:else if connection.state === 'sign_in'}
				<p class="help">Allow <strong>Create new apps</strong> on the page that opens.</p>
			{:else if connection.state === 'too_old'}
				<p class="help">
					<a href="{DOCS}/upgrading" target="_blank" rel="noreferrer">Update App Toolchest</a>, then
					check again.
				</p>
			{:else if connection.state === 'cannot_create'}
				<p class="help">
					Allow <strong>Create new apps</strong> for Haruspex on its
					<a href="{address}/connections" target="_blank" rel="noreferrer">Connections page</a>,
					then check again.
				</p>
			{/if}
		{/if}
		{#if isUnencrypted(address)}
			<p class="help">Traffic to this server is not encrypted.</p>
		{/if}
		<div class="actions">
			{#if busy === 'signing_in'}
				<span class="none">Waiting for your browser…</span>
				<button class="btn btn-small" onclick={cancelSignIn}>Cancel</button>
			{:else}
				{#if connection.state === 'sign_in'}
					<button
						class="btn btn-small btn-primary"
						disabled={busy !== null || connection.checking}
						onclick={() => void signIn()}
					>
						Sign in
					</button>
				{:else if connection.state === 'certificate_changed'}
					<button
						class="btn btn-small btn-primary"
						title="Then reconnect each project that deploys to it."
						disabled={busy !== null || connection.checking}
						onclick={() => void run('connecting', trustNewCertificate)}
					>
						{busy === 'connecting' ? 'Connecting…' : 'Trust and connect'}
					</button>
				{:else if connection.state !== 'ready'}
					<button
						class="btn btn-small"
						disabled={busy !== null || connection.checking}
						onclick={() => void checkAppToolchest()}
					>
						Check again
					</button>
				{/if}
				<button class="btn btn-small" onclick={() => void openInBrowser(address)}>
					Open App Toolchest
				</button>
				<button
					class="btn btn-small"
					title="Ends the sign-in here. Your apps stay on the server."
					disabled={busy !== null}
					onclick={() => void disconnect()}
				>
					{busy === 'disconnecting' ? 'Disconnecting…' : 'Disconnect'}
				</button>
			{/if}
		</div>
		{#if forOthers}
			<DeployedApps ready={connection.state === 'ready'} />
		{/if}
		{#if askPaste}
			<p class="help">If the page that opens doesn't load, paste its address here.</p>
			<div class="row">
				<input
					type="text"
					aria-label="Address of the page"
					spellcheck="false"
					bind:value={pasted}
				/>
				<button class="btn btn-small" disabled={!pasted.trim()} onclick={() => void finishPaste()}>
					Finish
				</button>
			</div>
		{/if}
	{:else}
		<form
			class="row"
			onsubmit={(e) => {
				e.preventDefault();
				void find();
			}}
		>
			<input
				type="text"
				aria-label="App Toolchest address"
				placeholder="http://localhost:8080"
				spellcheck="false"
				disabled={busy === 'connecting'}
				bind:value={typed}
				oninput={retyped}
			/>
			<button class="btn btn-small" type="submit" disabled={busy !== null || !typed.trim()}>
				{busy === 'finding' ? 'Looking…' : 'Find'}
			</button>
		</form>
		{#if found?.otherAddress}
			<p class="error" role="alert">
				{#if isLoopback(found.otherAddress)}
					This server accepts sign-ins only on its own computer, at {found.otherAddress}. From here
					it needs network access; see
					<a href="{DOCS}/network" target="_blank" rel="noreferrer">its network guide</a>.
				{:else}
					This server is set up for {found.otherAddress}, so signing in works only there.
				{/if}
			</p>
			{#if !isLoopback(found.otherAddress)}
				{@const other = found.otherAddress}
				<div class="actions">
					<button
						class="btn btn-small"
						disabled={busy !== null}
						onclick={() => void useOther(other)}
					>
						Use this address
					</button>
				</div>
			{/if}
		{:else if found}
			{#if found.certificate}
				<AppToolchestCertificate
					certificate={found.certificate}
					address={new URL(found.mcpUrl).origin}
				/>
			{/if}
			<div class="actions">
				<span class="none" role="status">
					{byHand
						? `Already in Settings → MCP servers as “${byHand.label}”.`
						: `App Toolchest ${found.version} is running at ${new URL(found.mcpUrl).origin}.`}
				</span>
				<button
					class="btn btn-small btn-primary"
					title={byHand ? 'Keeps its sign-in and the apps it may use.' : undefined}
					disabled={busy !== null}
					onclick={() => void connect()}
				>
					{busy === 'connecting' ? 'Connecting…' : verb}
				</button>
				{#if found.certificate}
					<button class="btn btn-small" disabled={busy !== null} onclick={() => (found = null)}>
						Cancel
					</button>
				{/if}
			</div>
		{:else if nothingYet}
			<p class="help">Nothing answers there yet.</p>
		{/if}
		<p class="help">
			Your own server for the web apps you build.
			<a href="{DOCS}/" target="_blank" rel="noreferrer">About App Toolchest</a>
		</p>
	{/if}
	{#if error}
		<p class="error" role="alert">{error}</p>
	{/if}
</section>

<style>
	.row,
	.actions {
		display: flex;
		align-items: center;
		flex-wrap: wrap;
		gap: 8px;
		min-width: 0;
		font-size: 0.9rem;
	}

	.actions {
		margin-top: 8px;
	}

	code {
		min-width: 0;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	input {
		flex: 1;
		min-width: 0;
		padding: 6px 8px;
		border: 1px solid var(--border-strong);
		border-radius: 7px;
		background: var(--bg-input);
		color: var(--text-primary);
		font-family: var(--font-mono, monospace);
		font-size: 0.85rem;
	}

	.state,
	.none,
	.help {
		color: var(--text-secondary);
	}

	.state {
		font-size: 0.85rem;
	}

	.state.ready {
		color: var(--success);
	}

	.help {
		margin: 8px 0 0;
		font-size: 0.85rem;
	}

	.error {
		margin: 8px 0 0;
		font-size: 0.85rem;
		color: var(--error-text);
	}
</style>
