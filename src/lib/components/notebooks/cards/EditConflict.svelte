<script lang="ts">
	/**
	 * Shown under a card's editor when the card changed elsewhere while it was
	 * typed in: the other version, and a choice between the two.
	 */
	import type { Snippet } from 'svelte';

	interface Props {
		onmine: () => void;
		onother: () => void;
		/** The other version, as the card shows it. */
		children: Snippet;
	}

	let { onmine, onother, children }: Props = $props();
</script>

<div class="conflict">
	<div class="bar">
		<span role="status">This card changed elsewhere.</span>
		<button onclick={onmine} title="The other version stays in ⋯ → History…">Save mine</button>
		<button onclick={onother} title="Replaces what you typed">Use the other</button>
	</div>
	{@render children()}
</div>

<style>
	.conflict {
		margin-top: 6px;
		padding: 8px;
		border: 1px solid var(--warning);
		border-radius: 6px;
		font-size: 0.85rem;
	}

	.bar {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 8px;
		margin-bottom: 6px;
	}

	.bar span {
		margin-right: auto;
		color: var(--warning);
	}

	button {
		padding: 3px 10px;
		border: 1px solid var(--border);
		border-radius: 6px;
		background: var(--bg-secondary);
		color: var(--text-primary);
		cursor: pointer;
		font-size: 0.8rem;
	}

	button:hover {
		border-color: var(--accent);
	}
</style>
