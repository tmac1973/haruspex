<script lang="ts">
	/**
	 * Within Settings → Code → App Toolchest, for the admins of a server with
	 * users: how many apps each person may have, and every app with whose it is,
	 * its links and **Give to…**.
	 */
	import { untrack } from 'svelte';
	import ConfirmDialog from '#lib/components/ConfirmDialog.svelte';
	import type { DeployedApp } from '#lib/ipc/gen/DeployedApp.ts';
	import type { DeployedApps } from '#lib/ipc/gen/DeployedApps.ts';
	import { deployedApps, giveApp, listUsers, type User } from '#lib/owner/users.ts';
	import { getSettings, updateSettings } from '#lib/stores/settings.ts';
	import { clampInt } from '#lib/utils/clampInt.ts';
	import { errMessage } from '#lib/utils/error.ts';

	interface Props {
		/** The connection works; the section says why when it doesn't. */
		ready: boolean;
	}

	let { ready }: Props = $props();

	/** Between two looks while the access of someone who had an app ends. */
	const FOLLOW_MS = 5000;
	const MOST = 1000;
	const ADMINS = 'Admins';

	let limit = $state(getSettings().deployMaxAppsPerUser);
	let listed = $state.raw<DeployedApps | null>(null);
	let users = $state.raw<User[]>([]);
	let error = $state<string | null>(null);
	let giving = $state.raw<DeployedApp | null>(null);
	/** The user picked for it; '' for the admins. */
	let to = $state('');
	let busy = $state(false);

	const problem = $derived(error ?? (ready ? listed?.problem : null));
	const ending = $derived(!!listed?.apps.some((a) => a.ending));
	/** Who else could have the app being given: an admin has every app. */
	const takers = $derived.by(() => {
		if (!giving) return [];
		const people = users
			.filter((u) => !u.admin && u.mayDeploy && u.id !== giving?.owner)
			.map((u) => ({ id: u.id, name: u.name }));
		return giving.owner ? [{ id: '', name: 'The admins' }, ...people] : people;
	});

	// Again once it is signed in or answers.
	$effect(() => {
		void ready;
		untrack(() => void refresh());
	});

	$effect(() => {
		void listed;
		if (!ending) return;
		const timer = setTimeout(() => void refresh(), FOLLOW_MS);
		return () => clearTimeout(timer);
	});

	async function refresh(): Promise<void> {
		try {
			[listed, users] = await Promise.all([deployedApps(), listUsers()]);
			error = null;
		} catch (e) {
			error = errMessage(e);
		}
	}

	function saveLimit(): void {
		limit = clampInt(limit, 1, MOST);
		updateSettings({ deployMaxAppsPerUser: limit });
	}

	function ownerOf(app: DeployedApp): string {
		if (!app.owner) return ADMINS;
		return users.find((u) => u.id === app.owner)?.name ?? 'Someone';
	}

	function begin(app: DeployedApp): void {
		giving = app;
		to = takers[0]?.id ?? '';
	}

	/** Someone could have it who doesn't. */
	function canGive(app: DeployedApp): boolean {
		if (!app.appId) return false;
		return !!app.owner || users.some((u) => !u.admin && u.mayDeploy);
	}

	async function give(): Promise<void> {
		const app = giving;
		giving = null;
		if (!app?.appId) return;
		busy = true;
		try {
			await giveApp(app.appId, to || null);
			await refresh();
		} catch (e) {
			error = errMessage(e);
		} finally {
			busy = false;
		}
	}
</script>

<label
	class="limit"
	title="For people who aren't admins, the apps being made included. An admin can give someone more. 1–{MOST}."
>
	Apps per person
	<input
		type="number"
		min="1"
		max={MOST}
		bind:value={limit}
		onblur={saveLimit}
		onkeydown={(e) => e.key === 'Enter' && saveLimit()}
	/>
</label>

{#if listed && listed.apps.length > 0}
	<ul aria-label="Apps">
		{#each listed.apps as app (app.appId ?? app.app)}
			<li>
				<span class="app">{app.app}</span>
				<span class="meta">{ownerOf(app)}</span>
				{#if app.status}<span class="meta">{app.status.replaceAll('_', ' ')}</span>{/if}
				{#if app.previewUrl}
					<a href={app.previewUrl} target="_blank" rel="noreferrer">Preview</a>
				{/if}
				{#if app.liveUrl}
					<a href={app.liveUrl} target="_blank" rel="noreferrer">Live</a>
				{/if}
				<span class="spacer"></span>
				{#if app.ending}
					<span
						class="meta"
						role="status"
						title="Whoever had it can't use it any more. Its git token is replaced as soon as App Toolchest answers."
					>
						Replacing its git token…
					</span>
				{/if}
				{#if canGive(app)}
					<button class="btn btn-small" disabled={busy} onclick={() => begin(app)}>
						Give to…
					</button>
				{/if}
			</li>
		{/each}
	</ul>
{/if}
{#if problem}
	<p class="error" role="alert">{problem}</p>
{/if}

{#if giving}
	<ConfirmDialog
		open
		title="Give {giving.app} to someone else?"
		message={giving.owner
			? `${ownerOf(giving)} loses it at once. It stays online.`
			: 'The admins keep their access. It stays online.'}
		confirmLabel="Give"
		destructive={false}
		onconfirm={() => void give()}
		oncancel={() => (giving = null)}
	>
		<label class="to">
			Give to
			<select bind:value={to}>
				{#each takers as taker (taker.id)}
					<option value={taker.id}>{taker.name}</option>
				{/each}
			</select>
		</label>
	</ConfirmDialog>
{/if}

<style>
	.limit,
	.to {
		display: flex;
		align-items: center;
		gap: 8px;
		margin-top: 12px;
		font-size: 0.9rem;
	}

	.limit input,
	.to select {
		padding: 6px 8px;
		border: 1px solid var(--border-strong);
		border-radius: 7px;
		background: var(--bg-input);
		color: var(--text-primary);
		font-size: 0.9rem;
	}

	.limit input {
		width: 70px;
	}

	ul {
		list-style: none;
		margin: 8px 0 0;
		padding: 0;
	}

	li {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 10px;
		padding: 5px 0;
		font-size: 0.9rem;
	}

	.app {
		font-weight: 500;
	}

	.meta {
		color: var(--text-secondary);
		font-size: 0.8rem;
	}

	.spacer {
		flex: 1;
	}

	.error {
		margin: 8px 0 0;
		font-size: 0.85rem;
		color: var(--error-text);
	}
</style>
