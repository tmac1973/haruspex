<script lang="ts">
	// The backup job's section of the job editor (see JobTypeEditorProps).
	// The folder is the shared section's working directory.
	import Tooltip from '#lib/components/Tooltip.svelte';
	import {
		KEEP_MAX,
		passphraseKey,
		type BackupConfig
	} from '#lib/agent/jobs/types/backup/config.ts';
	import { deleteSecret, setSecret } from '#lib/stores/secrets.ts';
	import { showToast } from '#lib/stores/toasts.svelte.ts';
	import { errMessage } from '#lib/utils/error.ts';

	let { config = $bindable() }: { config: Record<string, unknown> } = $props();

	const cfg = config as unknown as BackupConfig;
	let passphrase = $state('');
	let saving = $state(false);

	// The passphrase goes to the secret store as soon as it is entered; the
	// job keeps only the name it is under.
	async function savePassphrase() {
		const value = passphrase;
		if (!value) return;
		saving = true;
		try {
			const ref = cfg.passphraseRef || crypto.randomUUID();
			await setSecret(passphraseKey(ref), value);
			cfg.passphraseRef = ref;
			passphrase = '';
		} catch (e) {
			showToast(`The passphrase wasn't saved: ${errMessage(e)}`, { kind: 'error' });
		} finally {
			saving = false;
		}
	}

	async function removePassphrase() {
		const ref = cfg.passphraseRef;
		cfg.passphraseRef = '';
		passphrase = '';
		if (ref) await deleteSecret(passphraseKey(ref));
	}
</script>

<label class="field">
	<span class="label">
		Passphrase
		<Tooltip
			label="About Passphrase"
			text="Saved secrets, such as API keys, go into each backup sealed with this. Without one they're left out, and you enter them again after a restore. Keep it somewhere safe: it can't be recovered."
		/>
	</span>
	<span class="row">
		<input
			type="password"
			autocomplete="new-password"
			bind:value={passphrase}
			onchange={() => void savePassphrase()}
			disabled={saving}
			placeholder={cfg.passphraseRef ? 'Set. Type to change it' : 'None: secrets are left out'}
			aria-label="Passphrase"
		/>
		{#if cfg.passphraseRef}
			<button type="button" class="btn" onclick={() => void removePassphrase()} disabled={saving}>
				Remove
			</button>
		{/if}
	</span>
</label>

<label class="field">
	<span class="label">
		Keep
		<Tooltip
			label="About Keep"
			text="How many backups to keep in the folder. Each run removes the oldest beyond this, and only files it named."
		/>
	</span>
	<input type="number" min="1" max={KEEP_MAX} step="1" bind:value={cfg.keep} aria-label="Keep" />
</label>

<label class="check">
	<input type="checkbox" bind:checked={cfg.withModels} />
	Include models
	<Tooltip
		label="About Include models"
		text="Models can be downloaded again, so they're left out unless this is on. A server user's backup never holds them."
	/>
</label>

<style>
	.field {
		display: flex;
		flex-direction: column;
		gap: 4px;
		margin-bottom: 12px;
	}

	.label,
	.check {
		display: flex;
		align-items: center;
		gap: 4px;
		font-size: 0.9rem;
	}

	.label {
		font-weight: 600;
	}

	.row {
		display: flex;
		gap: 8px;
		align-items: center;
	}

	input[type='password'] {
		flex: 1;
		max-width: 22rem;
	}

	input[type='number'],
	input[type='password'] {
		width: 6rem;
		padding: 6px 8px;
		border: 1px solid var(--border);
		border-radius: 6px;
		background: var(--bg-input);
		color: var(--text-primary);
		font: inherit;
	}
</style>
