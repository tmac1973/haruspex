<script lang="ts" generics="E extends GenerationEntry<string, unknown>">
	/**
	 * The ordered list of generation models a Settings section keeps (image,
	 * video, upscalers): a row per model with an on/off box, its place, up and
	 * down, Remove, a line on
	 * what it can do, and its editor under it. One row's editor is open at a
	 * time. The section owns the list; this only shows it and reports clicks.
	 * With `check`, Check all probes every row and offers to turn off or
	 * remove the ones their server no longer has.
	 */
	import type { Snippet } from 'svelte';
	import ConfirmDialog from '#lib/components/ConfirmDialog.svelte';
	import { entryConfigKey, type GenerationEntry } from '#lib/generation/entry.ts';
	import { checkEntries, type EntryCheck, type ProbeLike } from '#lib/generation/checkAll.ts';

	interface Props {
		entries: E[];
		/** Where it runs, for its row. */
		place: (e: E) => string;
		/** What it can do, with detail for a tooltip; null before a probe. */
		capsLine: (e: E) => { text: string; title?: string } | null;
		onMove: (id: string, delta: -1 | 1) => void;
		/** Turn a model on or off; it stays in the list either way. */
		onEnable: (e: E, on: boolean) => void;
		onRemove: (e: E) => void;
		/** Probe one entry for Check all; the section saves what it learns. */
		check?: (e: E) => Promise<ProbeLike>;
		editor: Snippet<[E]>;
		openId: string | null;
	}

	let {
		entries,
		place,
		capsLine,
		onMove,
		onEnable,
		onRemove,
		check,
		editor,
		openId = $bindable()
	}: Props = $props();

	function toggle(id: string) {
		openId = openId === id ? null : id;
	}

	/** Check all's answers by entry id, with the config each was for. */
	let checks = $state<Record<string, EntryCheck & { key: string }>>({});
	let checking = $state(false);
	let checked = $state(false);
	let confirmRemove = $state(false);

	/** Entry `e`'s answer, unless it was changed since. */
	function checkOf(e: E): EntryCheck | null {
		const c = checks[e.id];
		return c && c.key === entryConfigKey(e) ? c : null;
	}

	const gone = $derived(entries.filter((e) => checkOf(e)?.outcome === 'gone'));
	const problems = $derived(entries.filter((e) => checkOf(e)?.outcome === 'problem').length);
	const summary = $derived.by(() => {
		if (!checked || checking) return '';
		const parts = [];
		if (gone.length) parts.push(`${gone.length} no longer on the server`);
		if (problems) parts.push(`${problems} with a problem`);
		return parts.length ? `${parts.join(', ')}.` : 'All answered.';
	});

	async function checkAll() {
		if (!check) return;
		checking = true;
		checks = {};
		try {
			await checkEntries(entries, check, (e, c) => {
				checks[e.id] = { ...c, key: entryConfigKey(e) };
			});
		} finally {
			checking = false;
			checked = true;
		}
	}

	function turnOffGone() {
		for (const e of gone) if (!e.disabled) onEnable(e, false);
	}

	function removeGone() {
		confirmRemove = false;
		for (const e of gone) onRemove(e);
	}
</script>

{#if check && entries.length > 0}
	<div class="check">
		<button
			onclick={checkAll}
			disabled={checking}
			title="Ask each server whether it still has its model"
		>
			{checking ? 'Checking…' : 'Check all'}
		</button>
		{#if summary}
			<span class="summary" class:bad={gone.length > 0 || problems > 0}>{summary}</span>
		{/if}
		{#if !checking && gone.length > 0}
			<button
				onclick={turnOffGone}
				disabled={gone.every((e) => e.disabled)}
				title="Kept in the list, but not used"
			>
				Turn them off
			</button>
			<button onclick={() => (confirmRemove = true)}>Remove them</button>
		{/if}
	</div>
{/if}

<ol class="entries">
	{#each entries as e, i (e.id)}
		{@const line = capsLine(e)}
		{@const c = checkOf(e)}
		<li class="entry" class:open={openId === e.id} class:off={e.disabled}>
			<div class="entry-head">
				<input
					type="checkbox"
					aria-label={`Use ${e.name}`}
					title={e.disabled ? 'Off: kept, but not used' : 'On: used when it can do the job'}
					checked={!e.disabled}
					onchange={(ev) => onEnable(e, ev.currentTarget.checked)}
				/>
				<button class="entry-name" aria-expanded={openId === e.id} onclick={() => toggle(e.id)}>
					<strong>{e.name}</strong>
					<span class="where">{place(e)}</span>
				</button>
				<button
					aria-label={`Move ${e.name} up`}
					title="Try it earlier"
					disabled={i === 0}
					onclick={() => onMove(e.id, -1)}
				>
					↑
				</button>
				<button
					aria-label={`Move ${e.name} down`}
					title="Try it later"
					disabled={i === entries.length - 1}
					onclick={() => onMove(e.id, 1)}
				>
					↓
				</button>
				<button aria-label={`Remove ${e.name}`} onclick={() => onRemove(e)}>Remove</button>
			</div>
			{#if c?.outcome === 'gone'}
				<p class="help bad" title={c.detail}>Not on the server any more.</p>
			{:else if c?.outcome === 'problem'}
				<p class="help bad">{c.detail}</p>
			{/if}
			{#if e.disabled}
				<p class="help">Off.</p>
			{:else if line}
				<p class="help" title={line.title || undefined}>{line.text}</p>
			{:else}
				<p class="help">Not probed yet.</p>
			{/if}
			{#if openId === e.id}
				<div class="editor">
					{#key e.id}
						{@render editor(e)}
					{/key}
				</div>
			{/if}
		</li>
	{/each}
</ol>

<ConfirmDialog
	open={confirmRemove}
	title={`Remove ${gone.length === 1 ? gone[0].name : `${gone.length} models`}?`}
	message={gone.map((e) => e.name).join(', ')}
	confirmLabel="Remove"
	onconfirm={removeGone}
	oncancel={() => (confirmRemove = false)}
/>

<style>
	.check {
		display: flex;
		align-items: center;
		gap: 10px;
		flex-wrap: wrap;
		margin-top: 8px;
	}

	.summary {
		font-size: 0.85em;
		color: var(--text-muted, #888);
	}

	.bad {
		color: var(--error, #c33);
	}

	.entries {
		list-style: none;
		padding: 0;
		margin: 8px 0 0;
		display: flex;
		flex-direction: column;
		gap: 8px;
	}

	.entry {
		border: 1px solid var(--border, rgba(127, 127, 127, 0.3));
		border-radius: 6px;
		padding: 8px 10px;
	}

	.entry.off .entry-name {
		opacity: 0.55;
	}

	.entry-head {
		display: flex;
		align-items: center;
		gap: 6px;
	}

	.entry-name {
		flex: 1;
		min-width: 0;
		display: flex;
		align-items: baseline;
		gap: 8px;
		text-align: left;
		background: none;
		border: none;
		padding: 2px 0;
		cursor: pointer;
		color: inherit;
		font: inherit;
	}

	.where {
		font-size: 0.85em;
		color: var(--text-muted, #888);
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.editor {
		margin-top: 8px;
		padding-top: 8px;
		border-top: 1px solid var(--border, rgba(127, 127, 127, 0.2));
	}
</style>
