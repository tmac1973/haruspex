<script lang="ts">
	// The backup job's section of the job editor (see JobTypeEditorProps).
	// The folder is the shared section's working directory.
	import Tooltip from '#lib/components/Tooltip.svelte';
	import { KEEP_MAX, type BackupConfig } from '#lib/agent/jobs/types/backup/config.ts';

	let { config = $bindable() }: { config: Record<string, unknown> } = $props();

	const cfg = config as unknown as BackupConfig;
</script>

<p class="hint">
	Saved secrets, such as API keys, aren't included. Enter them again after a restore.
</p>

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
	.hint {
		margin: 0 0 12px;
		color: var(--text-secondary);
		font-size: 0.85rem;
	}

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

	input[type='number'] {
		width: 6rem;
		padding: 6px 8px;
		border: 1px solid var(--border);
		border-radius: 6px;
		background: var(--bg-input);
		color: var(--text-primary);
		font: inherit;
	}
</style>
