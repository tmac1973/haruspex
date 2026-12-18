<script lang="ts">
	/**
	 * The footer a list shows in select mode (`RowSelection`): select every
	 * row shown, delete the ones picked, or leave select mode.
	 */
	let {
		count,
		onselectall,
		ondelete,
		oncancel
	}: {
		/** How many rows are selected. */
		count: number;
		onselectall: () => void;
		ondelete: () => void;
		oncancel: () => void;
	} = $props();
</script>

<div class="select-footer">
	<button class="link-btn" onclick={onselectall}>Select all shown</button>
	<button class="delete-selected-btn" disabled={count === 0} onclick={ondelete}>
		Delete {count}
	</button>
	<button class="link-btn" onclick={oncancel}>Cancel</button>
</div>

<style>
	.select-footer {
		display: flex;
		align-items: center;
		gap: 8px;
		padding: 8px;
		border-top: 1px solid var(--border);
	}
	.link-btn {
		background: none;
		border: none;
		padding: 4px 2px;
		font-size: 0.78rem;
		color: var(--text-secondary);
		cursor: pointer;
	}
	.link-btn:hover {
		color: var(--text-primary);
	}
	.delete-selected-btn {
		margin-left: auto;
		padding: 5px 10px;
		border: 1px solid var(--error-text);
		border-radius: 6px;
		background: none;
		color: var(--error-text);
		font-size: 0.8rem;
		cursor: pointer;
	}
	.delete-selected-btn:disabled {
		opacity: 0.4;
		cursor: default;
	}
</style>
