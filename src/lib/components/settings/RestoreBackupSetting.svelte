<script lang="ts">
	/**
	 * Settings → General → Restore a backup: put a whole backup (a Back up
	 * job's, or `haruspex-server backup`'s) back at a restart. The desktop
	 * window only (`canRestoreHere`).
	 */
	import ConfirmDialog from '#lib/components/ConfirmDialog.svelte';
	import {
		describeBackup,
		pickBackupToRestore,
		restoreAndRestart,
		type BackupSummary
	} from '#lib/backup/restore.ts';
	import { showToast } from '#lib/stores/toasts.svelte.ts';
	import { errMessage } from '#lib/utils/error.ts';

	let busy = $state(false);
	let picked = $state<BackupSummary | null>(null);
	let confirming = $state(false);
	let passphrase = $state('');

	async function choose() {
		busy = true;
		try {
			picked = await pickBackupToRestore();
			passphrase = '';
		} catch (e) {
			showToast(errMessage(e), { kind: 'error' });
		} finally {
			busy = false;
		}
	}

	async function restore() {
		if (!picked) return;
		confirming = false;
		busy = true;
		try {
			await restoreAndRestart(picked, passphrase);
		} catch (e) {
			showToast(`The restore didn't start: ${errMessage(e)}`, { kind: 'error' });
			busy = false;
		}
	}
</script>

<section class="settings-section">
	<h2>Restore a backup</h2>
	<p class="lede">Put a whole backup back, replacing everything here.</p>
	<button
		class="btn"
		onclick={() => void choose()}
		disabled={busy}
		title="A backup a Back up job or haruspex-server backup made. Haruspex restarts to restore it."
	>
		Restore…
	</button>
	{#if picked}
		<div class="restore">
			<p>{describeBackup(picked)}</p>
			{#if picked.secrets}
				<label class="pass">
					<span>Passphrase</span>
					<input
						type="password"
						autocomplete="off"
						bind:value={passphrase}
						aria-label="Backup passphrase"
						title="Restores its saved secrets too. Leave it empty to keep the ones here."
					/>
				</label>
			{/if}
			<div class="actions">
				<button class="btn btn-danger" onclick={() => (confirming = true)} disabled={busy}>
					Restore and restart
				</button>
				<button class="btn" onclick={() => (picked = null)} disabled={busy}>Cancel</button>
			</div>
		</div>
	{/if}
</section>

<ConfirmDialog
	open={confirming}
	title="Restore this backup?"
	message="Haruspex restarts and replaces your conversations, notebooks, jobs and settings with the backup's. What is here now is moved to a restore-previous folder in Haruspex's data folder."
	confirmLabel="Restore and restart"
	onconfirm={() => void restore()}
	oncancel={() => (confirming = false)}
/>

<style>
	.lede {
		margin: 0 0 10px;
		color: var(--text-secondary);
		font-size: 0.9rem;
	}

	.actions {
		display: flex;
		gap: 8px;
		flex-wrap: wrap;
	}

	.restore {
		margin-top: 12px;
		padding: 10px 12px;
		border: 1px solid var(--border);
		border-radius: 8px;
	}

	.restore p {
		margin: 0 0 10px;
		font-size: 0.9rem;
	}

	.pass {
		display: flex;
		align-items: center;
		gap: 8px;
		margin: 0 0 10px;
		font-size: 0.9rem;
	}

	.pass input {
		flex: 1;
		max-width: 260px;
	}
</style>
