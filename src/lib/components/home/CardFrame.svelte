<script lang="ts">
	/**
	 * The box every Home card sits in: its title, an optional status line and
	 * "updated" time, and a menu to move, resize or remove it.
	 */
	import type { Snippet } from 'svelte';
	import { cardSize, isTall, isWide, type CardSize } from '#lib/home/cardTypes.ts';

	interface Props {
		title: string;
		size: CardSize;
		/** A short line under the title ("2 running"). */
		status?: string | null;
		/** When the card's data was last fetched, for an "updated" line. */
		updatedAt?: number | null;
		/** Move up and Move down are left out where they would do nothing. */
		canMoveUp?: boolean;
		canMoveDown?: boolean;
		/** False for an unknown card type: Remove is all the menu offers. */
		arrangeable?: boolean;
		onmove?: (dir: -1 | 1) => void;
		onresize?: (size: CardSize) => void;
		/** Read the card's source now (a fetched card); absent for other cards. */
		onrefresh?: () => void;
		/** A refresh is going: the button spins and does nothing. */
		refreshing?: boolean;
		/** Open the card's job in the Jobs tab; absent for a card with no job. */
		onedit?: () => void;
		/** Notify on new items, on or off; null for a card type that never notifies. */
		notify?: boolean | null;
		onnotify?: (on: boolean) => void;
		/** The card type's own menu items ("Inbox"), above Edit job. */
		items?: { label: string; run: () => void }[];
		onremove: () => void;
		/** A press on the header, where a drag to move the card starts. */
		ongrab?: (e: PointerEvent) => void;
		children: Snippet;
	}

	let {
		title,
		size,
		status = null,
		updatedAt = null,
		canMoveUp = false,
		canMoveDown = false,
		arrangeable = true,
		onmove,
		onresize,
		onrefresh,
		refreshing = false,
		onedit,
		notify = null,
		onnotify,
		items = [],
		onremove,
		ongrab,
		children
	}: Props = $props();

	let menuOpen = $state(false);
	const wide = $derived(isWide(size));
	const tall = $derived(isTall(size));

	function pick(action: () => void) {
		menuOpen = false;
		action();
	}

	function updatedLabel(at: number): string {
		return `Updated ${new Date(at).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' })}`;
	}
</script>

<svelte:window
	onkeydown={(e) => {
		if (menuOpen && e.key === 'Escape') menuOpen = false;
	}}
/>

<section class="card" aria-label={title}>
	<!-- The drag is for a pointer; the menu's Move up and Move down do it by keyboard. -->
	<!-- svelte-ignore a11y_no_static_element_interactions -->
	<header class:grab={ongrab !== undefined} onpointerdown={ongrab}>
		<div class="heading">
			<h3>{title}</h3>
			{#if status}
				<span class="status">{status}</span>
			{/if}
		</div>
		<div class="menu-host">
			{#if onrefresh}
				<button
					class="menu-btn"
					class:spinning={refreshing}
					onclick={onrefresh}
					disabled={refreshing}
					aria-label="Refresh"
					title="Refresh"
				>
					↻
				</button>
			{/if}
			<button
				class="menu-btn"
				onclick={() => (menuOpen = !menuOpen)}
				aria-label="Card options"
				aria-haspopup="menu"
				aria-expanded={menuOpen}
			>
				⋯
			</button>
			{#if menuOpen}
				<div class="menu" role="menu" aria-label="Card options">
					{#if arrangeable && canMoveUp}
						<button role="menuitem" onclick={() => pick(() => onmove?.(-1))}>Move up</button>
					{/if}
					{#if arrangeable && canMoveDown}
						<button role="menuitem" onclick={() => pick(() => onmove?.(1))}>Move down</button>
					{/if}
					{#if arrangeable}
						<button role="menuitem" onclick={() => pick(() => onresize?.(cardSize(!wide, tall)))}>
							{wide ? 'Normal width' : 'Wide'}
						</button>
						<button role="menuitem" onclick={() => pick(() => onresize?.(cardSize(wide, !tall)))}>
							{tall ? 'Normal height' : 'Tall'}
						</button>
					{/if}
					{#if arrangeable && notify !== null}
						<button
							role="menuitemcheckbox"
							aria-checked={notify}
							onclick={() => pick(() => onnotify?.(!notify))}
						>
							{notify ? '✓ ' : ''}Notify on new items
						</button>
					{/if}
					{#if arrangeable}
						{#each items as item (item.label)}
							<button role="menuitem" onclick={() => pick(item.run)}>{item.label}</button>
						{/each}
					{/if}
					{#if arrangeable && onedit}
						<button role="menuitem" onclick={() => pick(onedit)}>Edit job</button>
					{/if}
					<button role="menuitem" onclick={() => pick(onremove)}>Remove</button>
				</div>
			{/if}
		</div>
	</header>
	<div class="body">
		{@render children()}
	</div>
	{#if updatedAt}
		<footer>{updatedLabel(updatedAt)}</footer>
	{/if}
</section>

<style>
	.card {
		display: flex;
		flex-direction: column;
		box-sizing: border-box;
		height: 100%;
		min-width: 0;
		border: 1px solid var(--border);
		border-radius: 8px;
		background: var(--bg-secondary);
	}

	header.grab {
		cursor: grab;
	}

	/* A band of the accent colour, so cards don't all read as one grey. */
	header {
		display: flex;
		align-items: flex-start;
		justify-content: space-between;
		gap: 8px;
		margin-bottom: 6px;
		padding: 8px 12px 6px;
		border-bottom: 1px solid color-mix(in srgb, var(--accent) 40%, transparent);
		border-radius: 7px 7px 0 0;
		background: color-mix(in srgb, var(--accent) 18%, var(--bg-secondary));
	}

	.heading {
		display: flex;
		align-items: baseline;
		gap: 8px;
		min-width: 0;
	}

	h3 {
		margin: 0;
		font-size: 0.95rem;
		font-weight: 600;
	}

	.status {
		color: var(--text-secondary);
		font-size: 0.8rem;
	}

	.menu-host {
		position: relative;
		display: flex;
		flex-shrink: 0;
	}

	.menu-btn {
		border: none;
		background: none;
		color: var(--text-secondary);
		cursor: pointer;
		font-size: 1rem;
		line-height: 1;
		padding: 2px 6px;
		border-radius: 4px;
	}

	.menu-btn:disabled {
		cursor: default;
	}

	.menu-btn.spinning {
		animation: spin 1s linear infinite;
	}

	@keyframes spin {
		to {
			transform: rotate(360deg);
		}
	}

	.menu-btn:hover {
		color: var(--text-primary);
		background: var(--bg-primary);
	}

	.menu {
		position: absolute;
		top: calc(100% + 4px);
		right: 0;
		z-index: 10;
		display: flex;
		flex-direction: column;
		min-width: 130px;
		border: 1px solid var(--border);
		border-radius: 6px;
		background: var(--bg-secondary);
		overflow: hidden;
	}

	.menu button {
		text-align: left;
		padding: 6px 10px;
		border: none;
		background: none;
		color: var(--text-primary);
		cursor: pointer;
		font-size: 0.85rem;
	}

	.menu button + button {
		border-top: 1px solid var(--border);
	}

	.menu button:hover {
		background: var(--bg-primary);
	}

	/* Home gives every card the same height; what doesn't fit scrolls. */
	.body {
		flex: 1;
		min-height: 0;
		overflow-y: auto;
		padding: 0 12px 10px;
		font-size: 0.875rem;
	}

	footer {
		padding: 0 12px 8px;
		color: var(--text-secondary);
		font-size: 0.75rem;
	}
</style>
