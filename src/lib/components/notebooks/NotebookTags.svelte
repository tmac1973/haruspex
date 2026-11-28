<script lang="ts">
	/**
	 * The tag chips above the notebook list: the most used few, the active
	 * one, and "+N more", which opens a filter box over every tag.
	 */
	import { focusOnMount } from '#lib/utils/focusOnMount.ts';
	import { matchTags, visibleTags, type TagCount } from '#lib/notebooks/tags.ts';

	interface Props {
		/** Every tag in use, most used first. */
		tags: TagCount[];
		/** The tag the list is filtered by, if any. */
		active: string | null;
		/** Filter by this tag (null: show every notebook). */
		onpick: (tag: string | null) => void;
	}

	let { tags, active, onpick }: Props = $props();

	let browsing = $state(false);
	let query = $state('');

	const row = $derived(visibleTags(tags, active));
	const matches = $derived(matchTags(tags, query));

	function toggle(tag: string): void {
		onpick(active === tag ? null : tag);
	}

	function pick(tag: string): void {
		toggle(tag);
		close();
	}

	function close(): void {
		browsing = false;
		query = '';
	}

	const notebooks = (n: number) => (n === 1 ? '1 notebook' : `${n} notebooks`);
</script>

<div class="tags" role="group" aria-label="Filter by tag">
	{#each row.shown as t (t.tag)}
		<button
			class="chip"
			class:on={active === t.tag}
			aria-pressed={active === t.tag}
			title={notebooks(t.count)}
			onclick={() => toggle(t.tag)}
		>
			{t.tag}
		</button>
	{/each}
	{#if row.hidden > 0}
		<button
			class="chip more"
			aria-expanded={browsing}
			title="Every tag, with a filter box"
			onclick={() => (browsing ? close() : (browsing = true))}
		>
			{browsing ? 'Close' : `+${row.hidden} more`}
		</button>
	{/if}
</div>
{#if browsing}
	<div class="browser">
		<input
			type="search"
			use:focusOnMount
			bind:value={query}
			placeholder="Find a tag"
			aria-label="Find a tag"
			onkeydown={(e) => {
				if (e.key === 'Escape') {
					e.preventDefault();
					close();
				}
				if (e.key === 'Enter' && matches[0]) pick(matches[0].tag);
			}}
		/>
		<div class="all" role="group" aria-label="Every tag">
			{#each matches as t (t.tag)}
				<button
					class="chip"
					class:on={active === t.tag}
					aria-pressed={active === t.tag}
					title={notebooks(t.count)}
					onclick={() => pick(t.tag)}
				>
					{t.tag} <span class="count">{t.count}</span>
				</button>
			{:else}
				<span class="none">No tag matches.</span>
			{/each}
		</div>
	</div>
{/if}

<style>
	.tags,
	.all {
		display: flex;
		flex-wrap: wrap;
		gap: 4px;
	}

	.tags {
		padding: 0 12px 8px;
	}

	.chip {
		border: 1px solid var(--border);
		border-radius: 12px;
		background: none;
		color: var(--text-secondary);
		cursor: pointer;
		padding: 1px 8px;
		font-size: 0.75rem;
	}

	.chip.on {
		border-color: var(--accent);
		background: var(--accent-soft);
		color: var(--text-primary);
	}

	.chip.more {
		border-style: dashed;
	}

	.count {
		color: var(--text-muted);
	}

	.browser {
		margin: 0 12px 8px;
		padding: 6px;
		border: 1px solid var(--border);
		border-radius: 6px;
		background: var(--bg-primary);
	}

	.browser input {
		width: 100%;
		box-sizing: border-box;
		margin-bottom: 6px;
		padding: 4px 6px;
		border: 1px solid var(--border);
		border-radius: 6px;
		background: var(--bg-input);
		color: var(--text-primary);
		font-size: 0.8rem;
	}

	.all {
		max-height: 160px;
		overflow-y: auto;
	}

	.none {
		color: var(--text-muted);
		font-size: 0.75rem;
	}
</style>
