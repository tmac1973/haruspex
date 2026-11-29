<script lang="ts">
	/**
	 * "Your own app" for a remote server: the client ID, secret and callback
	 * port of an OAuth app the user registered with a service that lets no
	 * app register itself. The redirect URL to register is shown for the port
	 * typed, since services want it character for character.
	 */
	import { onMount } from 'svelte';
	import type { McpServerConfig } from '#lib/ipc/gen/McpServerConfig.ts';
	import type { OwnApp } from '#lib/ipc/gen/OwnApp.ts';
	import {
		DEFAULT_OWN_APP_PORT,
		clearOwnApp,
		hasOwnApp,
		loadOwnApp,
		ownAppRedirect,
		saveOwnApp
	} from '#lib/stores/mcpOwnApp.ts';
	import { errMessage } from '#lib/utils/error.ts';

	interface Props {
		config: McpServerConfig;
		onchange: (next: McpServerConfig) => void;
		ondone: () => void;
	}

	const { config, onchange, ondone }: Props = $props();

	let saved = $state<OwnApp | null>(null);
	let clientId = $state('');
	let clientSecret = $state('');
	let port = $state(DEFAULT_OWN_APP_PORT);
	let error = $state<string | null>(null);
	let busy = $state(false);

	const redirect = $derived(ownAppRedirect(Number(port) || DEFAULT_OWN_APP_PORT));

	onMount(async () => {
		if (!hasOwnApp(config)) return;
		try {
			saved = await loadOwnApp(config.id);
			if (saved) {
				clientId = saved.clientId;
				port = saved.port;
			}
		} catch (e) {
			error = errMessage(e);
		}
	});

	async function save(): Promise<void> {
		error = null;
		busy = true;
		try {
			onchange(await saveOwnApp(config, clientId, clientSecret, Number(port)));
			ondone();
		} catch (e) {
			error = errMessage(e);
		} finally {
			busy = false;
		}
	}

	async function clear(): Promise<void> {
		error = null;
		busy = true;
		try {
			onchange(await clearOwnApp(config));
			ondone();
		} catch (e) {
			error = errMessage(e);
		} finally {
			busy = false;
		}
	}
</script>

<div class="own-app">
	<p class="help">
		Register an app with the service, with this redirect URL, then enter its details.
	</p>
	<code class="redirect" title="Copy this into the service's app settings exactly.">
		{redirect}
	</code>
	<label>
		Client ID
		<input bind:value={clientId} autocomplete="off" />
	</label>
	<label>
		Client secret
		<input
			type="password"
			bind:value={clientSecret}
			autocomplete="off"
			placeholder={saved?.hasSecret ? 'Saved; leave blank to keep it' : 'Leave blank if none'}
		/>
	</label>
	<label>
		Callback port
		<input
			type="number"
			min="1024"
			max="65535"
			bind:value={port}
			title="The port in the redirect URL above. Change it only if another program uses it."
		/>
	</label>
	{#if error}<p class="error">{error}</p>{/if}
	<div class="buttons">
		<button type="button" disabled={busy || !clientId.trim()} onclick={save}>Save</button>
		{#if saved}
			<button type="button" disabled={busy} onclick={clear}>Stop using it</button>
		{/if}
		<button type="button" disabled={busy} onclick={ondone}>Cancel</button>
	</div>
</div>

<style>
	.own-app {
		display: flex;
		flex-direction: column;
		gap: 0.5rem;
		margin-top: 0.5rem;
		padding: 0.75rem;
		border: 1px solid var(--border-subtle, #292524);
		border-radius: 8px;
	}
	.help {
		margin: 0;
		font-size: 0.9em;
	}
	.redirect {
		font-size: 0.85em;
		user-select: all;
		word-break: break-all;
	}
	label {
		display: flex;
		flex-direction: column;
		gap: 0.2rem;
		font-size: 0.9em;
	}
	.buttons {
		display: flex;
		gap: 0.5rem;
	}
	.error {
		margin: 0;
		font-size: 0.9em;
		color: var(--danger, #ef4444);
	}
</style>
