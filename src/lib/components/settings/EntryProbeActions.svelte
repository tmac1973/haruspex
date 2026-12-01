<script lang="ts">
	/**
	 * Shared Probe button + status detail row for generation-entry editors
	 * (`ImageEntryEditor`, `VideoEntryEditor`, `UpscalerEntryEditor`).
	 */
	import type { EntryProbeBase } from '#lib/components/settings/entryEditor.svelte.ts';

	interface Props {
		probing: boolean;
		disabled?: boolean;
		result: EntryProbeBase | null;
		onProbe: () => void;
	}

	let { probing, disabled = false, result, onProbe }: Props = $props();
</script>

<div class="actions">
	<button onclick={onProbe} disabled={probing || disabled}>
		{probing ? 'Probing…' : 'Probe'}
	</button>
	{#if result}
		<span class="detail" class:bad={!result.ok}>{result.detail}</span>
	{/if}
</div>

<style>
	.actions {
		display: flex;
		align-items: center;
		gap: 10px;
		flex-wrap: wrap;
		margin-top: 6px;
	}

	.detail {
		font-size: 0.85em;
		color: var(--text-muted, #888);
	}

	.detail.bad {
		color: var(--error, #c33);
	}
</style>
