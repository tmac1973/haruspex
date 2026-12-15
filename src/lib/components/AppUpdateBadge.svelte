<script lang="ts">
	/**
	 * The header's update notice. GitHub's API says whether a newer release
	 * is out; the app's updater then says whether this install can apply it
	 * (the Windows installers, the macOS app and an AppImage can; a deb or
	 * rpm cannot). Applying it downloads, installs and restarts.
	 * Otherwise the notice links to the release page.
	 */
	import { onMount } from 'svelte';
	import ConfirmDialog from '#lib/components/ConfirmDialog.svelte';
	import { rpc } from '#lib/ipc/rpc.ts';
	import { checkForUpdate, downloadPercent, type UpdateInfo } from '#lib/updates.ts';
	import type { AppUpdateProgress } from '#lib/ipc/gen/AppUpdateProgress.ts';

	interface Props {
		currentVersion: string;
	}

	let { currentVersion }: Props = $props();

	let info = $state<UpdateInfo | null>(null);
	let installable = $state(false);
	let confirming = $state(false);
	let progress = $state<AppUpdateProgress | null>(null);
	let failure = $state<string | null>(null);

	onMount(() => {
		void (async () => {
			const found = await checkForUpdate(currentVersion);
			if (!found) return;
			info = found;
			try {
				const offer = await rpc.app_update_check();
				installable = offer !== null;
			} catch (e) {
				// No latest.json yet, or the updater can't reach it: the link still works.
				console.warn('Update check:', e);
			}
		})();
	});

	async function install(): Promise<void> {
		confirming = false;
		failure = null;
		progress = { downloaded: 0, total: null, installing: false };
		try {
			await rpc.app_update_install((p) => {
				progress = p;
			});
		} catch (e) {
			failure = String(e);
			progress = null;
			installable = false;
			console.error('Update failed:', e);
		}
	}

	const label = $derived.by(() => {
		if (!progress) return `Update to ${info?.version ?? ''}`;
		if (progress.installing) return 'Installing…';
		const pct = downloadPercent(progress);
		return pct === null ? 'Downloading…' : `Downloading ${pct}%`;
	});
</script>

{#if info}
	{#if installable}
		<button
			type="button"
			class="update-link"
			disabled={progress !== null}
			title="Version {info.version} is available"
			onclick={() => (confirming = true)}
		>
			{label}
		</button>
	{:else}
		<a
			class="update-link"
			href={info.url}
			title={failure
				? `The update failed: ${failure}. Download it from GitHub instead.`
				: `Version ${info.version} is available on GitHub`}
		>
			{failure ? 'Update failed' : 'New version available'}
		</a>
	{/if}
	<ConfirmDialog
		open={confirming}
		title="Update to Haruspex {info.version}?"
		message="Haruspex restarts when the update is installed. Running chats, jobs and commands stop."
		confirmLabel="Update and restart"
		destructive={false}
		onconfirm={() => void install()}
		oncancel={() => (confirming = false)}
	/>
{/if}

<style>
	.update-link {
		margin-left: 0.6em;
		font: inherit;
		font-size: 0.75rem;
		font-weight: 500;
		color: var(--accent);
		background: none;
		text-decoration: none;
		padding: 2px 8px;
		border: 1px solid var(--accent);
		border-radius: 10px;
		cursor: pointer;
	}

	.update-link:hover:not(:disabled) {
		background: color-mix(in srgb, var(--accent) 12%, transparent);
	}

	.update-link:disabled {
		cursor: progress;
	}
</style>
