<script lang="ts">
	/**
	 * Settings → Remote control: the owner API (plan/archive/remote-api/) and its web
	 * page, for using this Haruspex from the owner's other computers.
	 *
	 * Who can connect: devices with a token (each added below, its token or
	 * one-time link shown once), plus, if chosen, listed computers or the whole
	 * local network with no token. Explanations live in tooltips.
	 */
	import { onMount } from 'svelte';
	import { loggedFallback } from '#lib/debugLog.ts';
	import { isTauriRuntime } from '#lib/ipc/transport.ts';
	import {
		isAdminSession,
		sessionDeviceId,
		sessionUserId
	} from '#lib/stores/sessionRole.svelte.ts';

	import { getLinkQr, otherPortNamed, qrPath, type QrMatrix } from '#lib/remote/api.ts';
	import { PAIR_LINK_LIFETIME_MS, forgetLink, keepLink, openLink } from '#lib/owner/openLinks.ts';
	import { getSettings, updateSettings } from '#lib/stores/settings.ts';
	import {
		ALL_SCOPES,
		DEFAULT_SCOPES,
		applyOwnerApi,
		createOwnerClient,
		listOwnerClients,
		ownerApiStatus,
		ownerTrustedHosts,
		pairOwnerClient,
		pairingLink,
		revokeOwnerClient,
		type AccessMode,
		type CreatedOwnerClient,
		type OwnerApiStatus,
		type OwnerClient,
		type Scope,
		type TrustedHost
	} from '#lib/owner/service.ts';
	import { listUsers, type User } from '#lib/owner/users.ts';
	import { errMessage } from '#lib/utils/error.ts';
	import WhoCanConnect from '#lib/components/settings/WhoCanConnect.svelte';
	import OtherComputers from '#lib/components/settings/OtherComputers.svelte';

	const SCOPE_LABELS: Record<Scope, { label: string; title: string }> = {
		read: {
			label: 'Read',
			title: 'List and read Code sessions, chats and jobs, and follow them as they run.'
		},
		drive: {
			label: 'Drive',
			title: 'Start sessions, turns and job runs, steer them and stop them.'
		},
		approve: {
			label: 'Approve',
			title:
				'Answer "Run this command?" and the questions the agent asks you, and write jobs, whose tools run without asking.'
		},
		settings: {
			label: 'Settings',
			title: isTauriRuntime()
				? 'Read and change settings. Never secrets, accounts, MCP servers, Remote control or Guest chat.'
				: 'Administer this server: every setting, the devices and Remote control. Secrets can be set but never read back.'
		}
	};

	const MODES: { value: AccessMode; label: string; title: string }[] = [
		{
			value: 'tokens',
			label: 'Devices with a token',
			title:
				'Only devices you add below can connect. Each gets its own token, or a one-time link that signs a browser in.'
		},
		{
			value: 'trusted',
			label: 'These computers',
			title:
				'The computers you list connect without a token, by name or IP address. Names are looked up on your network, so a changed address still works. Devices with a token still work too.'
		},
		{
			value: 'lan',
			label: 'My whole network',
			title:
				'Any computer on your local network (192.168.x.x, 10.x.x.x, …) connects without a token. Only for a network you trust. Devices with a token still work too.'
		}
	];

	let enabled = $state(getSettings().ownerApiEnabled);
	let port = $state(getSettings().ownerApiPort);
	let bindAll = $state(getSettings().ownerApiBindAll);
	let linkBase = $state(getSettings().ownerApiLinkBase);
	/** The Link address the server's certificate names now. */
	let servedLinkBase = getSettings().ownerApiLinkBase.trim();
	/** A new Link address gave the server a new certificate, and it restarts
	 *  with it: this page's next request fails until it is reloaded. */
	let reloadNeeded = $state(false);
	let mode = $state<AccessMode>(getSettings().ownerApiAccess);
	let trustedHosts = $state<string[]>([...getSettings().ownerApiTrustedHosts]);
	let trustedSettings = $state(getSettings().ownerApiTrustedSettings);
	let allowShell = $state(getSettings().ownerApiAllowShell);

	let status = $state<OwnerApiStatus | null>(null);
	let devices = $state<OwnerClient[]>([]);
	let found = $state<TrustedHost[]>([]);
	let error = $state<string | null>(null);
	let busy = $state(false);

	let adding = $state(false);
	let newName = $state('');
	let newScopes = $state<Scope[]>([...DEFAULT_SCOPES]);
	/** The server's users, and who a new device is for (none: the admin adding it). */
	let users = $state<User[]>([]);
	let newOwner = $state<string | null>(null);
	/** The link and token just made, until the user says they have them. */
	let shown = $state<{ name: string; token: string; link: string | null } | null>(null);
	let qr = $state<QrMatrix | null>(null);
	/** Bumped when a kept link may have expired, so its Show link button goes. */
	let linksTick = $state(0);

	interface Shown {
		shown: NonNullable<typeof shown>;
		qr: QrMatrix | null;
	}

	/** Device `device`'s link this page made, while it may still work. */
	function keptLink(device: OwnerClient): Shown | null {
		void linksTick;
		return openLink<Shown>(device.id, device.lastSeen);
	}

	function showAgain(device: OwnerClient): void {
		const link = keptLink(device);
		if (link) ({ shown, qr } = link);
	}
	let copied = $state<string | null>(null);

	/** Where it answers, from this computer's point of view. */
	const address = $derived(
		status?.running && status.address && status.port
			? `https://${status.address}:${status.port}`
			: null
	);
	/**
	 * Where another computer opens the page: the link address, else the
	 * address. An administrator's browser already has one that works: its own.
	 */
	const base = $derived(
		linkBase.trim()
			? asHttps(linkBase.trim())
			: !isTauriRuntime() && typeof window !== 'undefined'
				? window.location.origin
				: address
	);

	/** A link address as HTTPS, which is all the server speaks: `box.lan` or `http://…` too. */
	function asHttps(link: string): string {
		if (/^http:\/\//i.test(link)) return `https://${link.slice(7)}`;
		return /^[a-z]+:\/\//i.test(link) ? link : `https://${link}`;
	}

	const CERT_HINT =
		'Haruspex made its own certificate, so a browser warns the first time. Continue if the fingerprint it shows matches Settings → Remote control → Advanced → Certificate.';
	const pageUrl = $derived(base ? `${base.replace(/\/+$/, '')}/` : null);

	async function refresh(): Promise<void> {
		try {
			[status, devices, found, users] = await Promise.all([
				ownerApiStatus(),
				listOwnerClients(),
				ownerTrustedHosts(),
				// A server with users: each device is someone's.
				sessionUserId() !== null ? listUsers() : Promise.resolve([])
			]);
		} catch (e) {
			error = errMessage(e);
		}
	}

	/** Whose a device is, on a server with users. */
	function ownerName(device: OwnerClient): string | null {
		if (!device.userId) return null;
		return users.find((u) => u.id === device.userId)?.name ?? null;
	}

	async function apply(): Promise<void> {
		busy = true;
		error = null;
		updateSettings({
			ownerApiEnabled: enabled,
			ownerApiPort: port,
			ownerApiBindAll: bindAll,
			ownerApiLinkBase: linkBase.trim(),
			ownerApiAccess: mode,
			ownerApiTrustedHosts: [...trustedHosts],
			ownerApiTrustedSettings: trustedSettings,
			ownerApiAllowShell: allowShell
		});
		try {
			status = await applyOwnerApi();
			if (!isDesktop && linkBase.trim() !== servedLinkBase) reloadNeeded = true;
			servedLinkBase = linkBase.trim();
			found = await ownerTrustedHosts();
		} catch (e) {
			error = errMessage(e);
			status = await ownerApiStatus().catch(
				loggedFallback(null, 'settings', 'could not read the owner API status')
			);
		} finally {
			busy = false;
		}
	}

	function setMode(next: AccessMode): void {
		mode = next;
		// Letting other computers in without a token means listening for them.
		if (next !== 'tokens') bindAll = true;
		void apply();
	}

	function setHosts(next: string[]): void {
		trustedHosts = next;
		void apply();
	}

	async function show(made: CreatedOwnerClient, lastSeen: number | null): Promise<void> {
		const link = base ? pairingLink(base, made.pairCode) : null;
		shown = { name: made.client.name, token: made.token, link };
		// The QR code is drawn by the desktop app, or for an administrator
		// by the server (`remote_link_qr`): a phone scans it rather than
		// have the pairing code typed in.
		qr =
			link && (isDesktop || isAdmin)
				? await getLinkQr(link).catch(
						loggedFallback(null, 'settings', 'could not make the pairing QR code')
					)
				: null;
		if (link) {
			keepLink(made.client.id, { shown, qr }, lastSeen);
			setTimeout(() => linksTick++, PAIR_LINK_LIFETIME_MS);
		}
	}

	async function add(): Promise<void> {
		error = null;
		try {
			await show(await createOwnerClient(newName, newScopes, newOwner ?? sessionUserId()), null);
			adding = false;
			newName = '';
			newScopes = [...DEFAULT_SCOPES];
			newOwner = null;
			devices = await listOwnerClients();
		} catch (e) {
			error = errMessage(e);
		}
	}

	async function newLink(device: OwnerClient): Promise<void> {
		error = null;
		try {
			await show(await pairOwnerClient(device.id), device.lastSeen);
		} catch (e) {
			error = errMessage(e);
		}
	}

	async function revoke(device: OwnerClient): Promise<void> {
		error = null;
		try {
			await revokeOwnerClient(device.id);
			forgetLink(device.id);
			if (shown?.name === device.name) {
				shown = null;
				qr = null;
			}
			devices = await listOwnerClients();
		} catch (e) {
			error = errMessage(e);
		}
	}

	function toggleScope(scope: Scope, on: boolean): void {
		newScopes = on ? [...newScopes, scope] : newScopes.filter((s) => s !== scope);
	}

	async function copy(text: string, what: string): Promise<void> {
		await navigator.clipboard.writeText(text);
		copied = what;
		setTimeout(() => (copied = copied === what ? null : copied), 1500);
	}

	function seen(at: number | null): string {
		return at === null ? 'never used' : `last used ${new Date(at * 1000).toLocaleString()}`;
	}

	const isDesktop = isTauriRuntime();
	/** A browser that administers a server with no window: the window's place. */
	const isAdmin = !isDesktop && isAdminSession();
	const thisDevice = sessionDeviceId();

	onMount(() => {
		if (isDesktop || isAdmin) void refresh();
	});
</script>

<section class="settings-section">
	<h3>Remote control</h3>

	{#if !isDesktop && !isAdmin}
		<p class="hint">
			Remote control settings can only be viewed or changed on the host computer where Haruspex is
			running.
		</p>
	{:else}
		{#if isDesktop}
			<label
				class="toggle-row"
				title="Serves a web page for using this Haruspex from another device's browser. Turns still run here, with this computer's files and models."
			>
				<input type="checkbox" bind:checked={enabled} onchange={apply} disabled={busy} />
				<span>Let your other computers use this Haruspex</span>
			</label>
		{/if}

		<label
			class="toggle-row"
			title="Lets remote browsers open interactive terminals and run Shell AI turns on this computer. Off by default for safety."
		>
			<input type="checkbox" bind:checked={allowShell} onchange={apply} disabled={busy} />
			<span>Allow remote shell access</span>
		</label>

		{#if error}
			<p class="error" role="alert">{error}</p>
		{/if}

		{#if sessionUserId() !== null}
			<!-- A server with users: no computer gets in without signing in. -->
			<p
				class="block hint"
				title="This server has users, so trusted computers get nothing without signing in. Devices with a token still work, each as the user it belongs to."
			>
				Everyone signs in with a name and password.
			</p>
		{:else}
			<div class="block">
				<WhoCanConnect
					modes={MODES}
					{mode}
					hosts={trustedHosts}
					{found}
					onmode={setMode}
					onhosts={setHosts}
				>
					{#if mode !== 'tokens'}
						<label
							class="row trusted-settings"
							title="Lets these computers read and change settings from a script (settings.get, settings.patch). Secrets, accounts, MCP servers, Remote control and Guest chat stay off limits. Off, they can do everything else; settings need a device token with the Settings permission."
						>
							<input
								type="checkbox"
								bind:checked={trustedSettings}
								onchange={apply}
								disabled={busy}
							/>
							Let them change settings
						</label>
					{/if}
					{#if mode !== 'tokens' && pageUrl}
						<div class="row open">
							<span
								class="label inline"
								title="Open this in a browser on a computer allowed above. No token or link needed.{status?.hostname
									? ` ${status.hostname}'s name may work in place of the address.`
									: ''} {CERT_HINT}"
							>
								Open on your other computer
							</span>
							<code class="value">{pageUrl}</code>
							<button class="btn btn-small" onclick={() => copy(pageUrl!, 'page')}>
								{copied === 'page' ? 'Copied' : 'Copy'}
							</button>
						</div>
					{/if}
				</WhoCanConnect>
			</div>
		{/if}

		<div class="block">
			<span
				class="label"
				title="Each device gets its own token and permissions, and can be revoked on its own. A browser signs in with a one-time link instead of the token."
			>
				Devices with a token
			</span>
			{#if devices.length > 0}
				<ul class="list">
					{#each devices as device (device.id)}
						<li>
							<span class="name">
								{device.name}{#if device.id === thisDevice}
									<span
										class="meta this-browser"
										title="The browser you are using now. Revoking it signs you out."
									>
										(this browser)
									</span>{/if}
							</span>
							<span class="meta">
								{[ownerName(device), device.scopes.map((s) => SCOPE_LABELS[s].label).join(', ')]
									.filter(Boolean)
									.join(' · ')} · {seen(device.lastSeen)}
							</span>
							{#if keptLink(device) && shown?.name !== device.name}
								<button
									class="btn btn-small"
									title="The link made for this device in this page. It works once, within 10 minutes of being made."
									onclick={() => showAgain(device)}
								>
									Show link
								</button>
							{/if}
							<button
								class="btn btn-small"
								title="A new one-time link for this device. It also gets a new token, so anything using the old one must use the new one."
								onclick={() => newLink(device)}
							>
								New link
							</button>
							<button
								class="btn btn-small btn-danger"
								title="Cut this device off now."
								onclick={() => revoke(device)}
							>
								Revoke
							</button>
						</li>
					{/each}
				</ul>
			{/if}

			{#if shown}
				<div class="made" role="status">
					{#if shown.link}
						<span
							class="label"
							title="Open it in a browser on {shown.name}. It works once, within 10 minutes; after that the browser stays signed in."
						>
							Open this link on {shown.name}
						</span>
						<div class="row">
							<code class="value">{shown.link}</code>
							<button class="btn btn-small" onclick={() => copy(shown!.link!, 'link')}>
								{copied === 'link' ? 'Copied' : 'Copy'}
							</button>
						</div>
						{#if qr}
							<svg
								class="qr"
								viewBox="-2 -2 {qr.size + 4} {qr.size + 4}"
								role="img"
								aria-label="QR code for the link"
							>
								<rect x="-2" y="-2" width={qr.size + 4} height={qr.size + 4} fill="#fff" />
								<path d={qrPath(qr)} fill="#000" />
							</svg>
						{/if}
					{:else}
						<span class="label" title="The link needs an address to point at.">
							Turn Remote control on to get a link
						</span>
					{/if}
					<details>
						<summary
							title="For a script or another program: send it as Authorization: Bearer <token>. Shown only now."
						>
							Token for a script
						</summary>
						<div class="row">
							<code class="value">{shown.token}</code>
							<button class="btn btn-small" onclick={() => copy(shown!.token, 'token')}>
								{copied === 'token' ? 'Copied' : 'Copy'}
							</button>
						</div>
					</details>
					<button class="btn btn-small" onclick={() => ((shown = null), (qr = null))}>Done</button>
				</div>
			{:else if adding}
				<form
					class="made"
					onsubmit={(e) => {
						e.preventDefault();
						void add();
					}}
				>
					<div class="field">
						<label for="owner-device-name" title="Only a label for this list.">Name</label>
						<input
							id="owner-device-name"
							placeholder="e.g. Laptop"
							maxlength="60"
							bind:value={newName}
						/>
					</div>
					{#if users.length > 0}
						<div class="field">
							<label
								for="owner-device-user"
								title="The device signs in as them, with what they may do."
							>
								Belongs to
							</label>
							<select
								id="owner-device-user"
								value={newOwner ?? sessionUserId() ?? ''}
								onchange={(e) => (newOwner = e.currentTarget.value)}
							>
								{#each users as user (user.id)}
									<option value={user.id}>{user.name}</option>
								{/each}
							</select>
						</div>
					{/if}
					<div class="row">
						{#each ALL_SCOPES as scope (scope)}
							<label class="scope" title={SCOPE_LABELS[scope].title}>
								<input
									type="checkbox"
									checked={newScopes.includes(scope)}
									onchange={(e) => toggleScope(scope, e.currentTarget.checked)}
								/>
								{SCOPE_LABELS[scope].label}
							</label>
						{/each}
					</div>
					<div class="row">
						<button
							class="btn btn-small btn-primary"
							type="submit"
							disabled={!newName.trim() || newScopes.length === 0}
						>
							Create link
						</button>
						<button class="btn btn-small" type="button" onclick={() => (adding = false)}>
							Cancel
						</button>
					</div>
				</form>
			{:else}
				<button
					class="btn btn-small"
					title="Make a one-time link (and a token) for a device that isn't trusted above."
					onclick={() => (adding = true)}
				>
					Add a device…
				</button>
			{/if}
		</div>

		{#if isDesktop}
			<div class="block">
				<OtherComputers />
			</div>
		{/if}

		<details class="block">
			<summary>Advanced</summary>
			<div class="field">
				<label
					for="owner-port"
					title="The port the page and the API answer on. 8788 unless something else uses it."
				>
					Port
				</label>
				{#if status?.fixedPort && status.port}
					<input
						id="owner-port"
						class="short"
						type="number"
						value={status.port}
						disabled
						title="Set by the server's --port (or its config file), which wins over this field."
					/>
				{:else}
					<input
						id="owner-port"
						class="short"
						type="number"
						min="1024"
						max="65535"
						bind:value={port}
						onchange={apply}
						disabled={busy}
					/>
				{/if}
			</div>
			<label
				class="toggle-row"
				title="On: other computers on your networks can reach the port (choosing These computers or My whole network turns it on). Off: only this computer, or a proxy running on it."
			>
				{#if status?.fixedBindAll}
					<input
						type="checkbox"
						checked
						disabled
						title="Set by the server's --bind-all (or its config file)."
					/>
				{:else}
					<input type="checkbox" bind:checked={bindAll} onchange={apply} disabled={busy} />
				{/if}
				<span>Listen on all networks</span>
			</label>
			<div class="field">
				<label
					for="owner-link-base"
					title="The address other computers use to reach this one, if it isn't the one shown in links (for example a name your router gives it, or a proxy's address). Links and QR codes use it, and the page accepts it as this computer's name."
				>
					Link address
				</label>
				<input
					id="owner-link-base"
					type="url"
					placeholder={address ?? 'https://…'}
					bind:value={linkBase}
					onchange={apply}
				/>
			</div>
			{#if status?.running && status.port && otherPortNamed(base, status.port)}
				<p
					class="warn"
					title="Links and QR codes use the Link address. Leave out the port when a proxy in front of the server takes it."
				>
					The Link address names port {otherPortNamed(base, status.port)}, but the server is on port
					{status.port}.
				</p>
			{/if}
			{#if reloadNeeded}
				<div class="row reload" role="status">
					<span title={CERT_HINT}>
						The server restarted with a new certificate: reload this page.
					</span>
					<button class="btn btn-small" onclick={() => location.reload()}>Reload</button>
				</div>
			{/if}
			{#if status?.fingerprint}
				<div class="field">
					<span class="label" title={CERT_HINT}>Certificate</span>
					<div class="row">
						<code class="value fingerprint" title="SHA-256 fingerprint">{status.fingerprint}</code>
						<button class="btn btn-small" onclick={() => copy(status!.fingerprint!, 'cert')}>
							{copied === 'cert' ? 'Copied' : 'Copy'}
						</button>
						{#if status.certificate}
							<button
								class="btn btn-small"
								title="The certificate itself (PEM), for a script to trust: save it to a file and pass it to curl --cacert."
								onclick={() => copy(status!.certificate!, 'pem')}
							>
								{copied === 'pem' ? 'Copied' : 'Copy certificate'}
							</button>
						{/if}
					</div>
				</div>
			{/if}
		</details>
	{/if}
</section>

<style>
	.warn {
		margin: 0;
		color: var(--warning, var(--error, #b42318));
		font-size: 0.85rem;
	}

	.fingerprint {
		overflow-wrap: anywhere;
		font-size: 0.75rem;
	}

	.block {
		margin-top: 16px;
		padding-top: 14px;
		border-top: 1px solid var(--border);
	}

	.label {
		display: block;
		font-size: 0.85rem;
		font-weight: 600;
		margin-bottom: 8px;
	}

	.label.inline {
		display: inline;
		margin: 0;
	}

	.row {
		display: flex;
		gap: 8px;
		align-items: center;
		flex-wrap: wrap;
		margin-top: 8px;
	}

	.open {
		margin-top: 12px;
	}

	.value {
		flex: 1;
		min-width: 12rem;
		padding: 6px 8px;
		border-radius: 6px;
		background: var(--bg-secondary);
		overflow-wrap: anywhere;
		font-size: 0.85rem;
	}

	.list {
		list-style: none;
		margin: 8px 0;
		padding: 0;
	}

	.list li {
		display: flex;
		align-items: center;
		gap: 10px;
		padding: 5px 0;
	}

	.name {
		font-weight: 500;
	}

	.meta {
		flex: 1;
		color: var(--text-secondary);
		font-size: 0.8rem;
	}

	.this-browser {
		margin-left: 0.35em;
	}

	.made {
		display: flex;
		flex-direction: column;
		gap: 8px;
		padding: 12px;
		border: 1px solid var(--border);
		border-radius: 8px;
	}

	.made > button {
		align-self: flex-start;
	}

	.trusted-settings {
		font-size: 0.85rem;
	}

	.scope {
		display: flex;
		align-items: center;
		gap: 4px;
		font-size: 0.85rem;
	}

	.qr {
		width: 180px;
		height: 180px;
		border-radius: 6px;
		shape-rendering: crispEdges;
	}

	summary {
		cursor: pointer;
		font-size: 0.85rem;
		font-weight: 600;
	}

	details .field,
	details .toggle-row {
		margin-top: 12px;
	}

	.short {
		width: 8rem;
	}

	.reload {
		color: var(--warning, var(--text-secondary));
		font-size: 0.85rem;
	}

	.error {
		color: var(--error, #b42318);
		font-size: 0.85rem;
	}
</style>
