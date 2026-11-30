<script lang="ts">
	/**
	 * A chart card: one table card of this notebook, drawn. It reads every
	 * row of the table and draws again whenever the table changes (its
	 * version moves on every row or column write), so it never goes stale.
	 * Edit opens the settings; the chart previews them as they change, and
	 * they save a second after the last change, or on Done.
	 */
	import { onDestroy, onMount, untrack } from 'svelte';
	import type { NotebookRow } from '#lib/notebooks/api.ts';
	import {
		getOpenBackend,
		getOpenNotebook,
		loadRows,
		saveCard
	} from '#lib/stores/notebooks.svelte.ts';
	import type { CardViewProps } from '#lib/notebooks/cardKinds.ts';
	import { defaultSpec, parseSpec, type ChartSpec } from '#lib/notebooks/charts/spec.ts';
	import { buildChart, tableOf, type ChartResult } from '#lib/notebooks/charts/model.ts';
	import { themeFromCss } from '#lib/notebooks/charts/theme.ts';
	import { problemText } from '#lib/notebooks/charts/problems.ts';
	import { tableColumns, withNames } from '#lib/notebooks/charts/edit.ts';
	import { allRows } from '#lib/notebooks/tableRows.ts';
	import ChartSettings from '#lib/components/notebooks/cards/ChartSettings.svelte';

	let { card, readonly = false }: CardViewProps = $props();

	const stored = $derived(parseSpec(card.meta));
	const cards = $derived(getOpenNotebook()?.cards ?? []);
	const tables = $derived(cards.filter((c) => c.kind === 'table' && c.deleted_at === null));
	const canEdit = $derived(!readonly && getOpenBackend().can.meta);

	let editing = $state(false);
	let draft = $state.raw<ChartSpec | null>(null);
	const spec = $derived(editing && draft ? draft : stored);
	const table = $derived(tableOf(spec, cards));

	// Rows: the table's own when it carries all of them, else read them all,
	// again whenever the table's version moves.
	const complete = $derived(!!table && table.row_count <= table.rows.length);
	const tableKey = $derived(table ? `${table.id}:${table.version}` : '');
	let fetched = $state.raw<{ key: string; rows: NotebookRow[] } | null>(null);
	$effect(() => {
		const key = tableKey;
		const t = untrack(() => table);
		if (!t || untrack(() => complete)) return;
		let current = true;
		void allRows(t, loadRows)
			.then((rows) => {
				if (current) fetched = { key, rows };
			})
			.catch((e) => console.warn('notebooks: reading chart rows failed', e));
		return () => {
			current = false;
		};
	});
	const rows = $derived(
		complete && table ? table.rows : fetched?.key === tableKey ? fetched.rows : null
	);

	// Draw at most once a frame, at the card's width and in its theme.
	let host = $state<HTMLDivElement | null>(null);
	let width = $state(0);
	let themeTick = $state(0);
	let result = $state.raw<ChartResult | null>(null);
	const height = $derived(spec.type === 'pie' ? 240 : 280);
	$effect(() => {
		const inputs = { table, rows, spec, width, height, themeTick, host };
		if (!inputs.host || inputs.width <= 0 || (inputs.table && !inputs.rows)) return;
		const frame = requestAnimationFrame(() => {
			result = buildChart(
				inputs.table,
				inputs.rows ?? [],
				inputs.spec,
				{ width: inputs.width, height: inputs.height },
				themeFromCss(inputs.host!),
				card.title || 'Chart'
			);
		});
		return () => cancelAnimationFrame(frame);
	});

	onMount(() => {
		const media = matchMedia('(prefers-color-scheme: dark)');
		const bump = () => themeTick++;
		media.addEventListener('change', bump);
		const watch = new MutationObserver(bump);
		watch.observe(document.documentElement, { attributes: true });
		return () => {
			media.removeEventListener('change', bump);
			watch.disconnect();
		};
	});

	// Tooltips: the nearest mark with a tip under the pointer.
	let tip = $state<{ text: string; x: number; y: number } | null>(null);
	function hover(e: PointerEvent) {
		const el = (e.target as Element | null)?.closest('[data-tip]');
		const i = el ? Number(el.getAttribute('data-tip')) : -1;
		const text = result?.scene?.tips[i];
		if (!text || !host) {
			tip = null;
			return;
		}
		const box = host.getBoundingClientRect();
		const x = Math.min(e.clientX - box.left + 12, box.width - 160);
		tip = { text, x: Math.max(0, x), y: e.clientY - box.top + 14 };
	}

	// Editing: the draft previews at once and saves a second after the last change.
	let timer: ReturnType<typeof setTimeout> | null = null;

	function startEditing() {
		if (!canEdit || editing) return;
		draft = stored.table ? stored : defaultSpec(tables[0] ?? null);
		editing = true;
		if (!stored.table && draft.table) void flush();
	}

	function change(next: ChartSpec) {
		draft = next;
		if (timer) clearTimeout(timer);
		timer = setTimeout(() => void flush(), 1000);
	}

	// One save at a time: a second one waits, so it carries the version the
	// first came back with rather than clashing with it.
	let saving: Promise<unknown> = Promise.resolve();

	function flush(): Promise<void> {
		const next = saving.then(save);
		saving = next.catch(() => {});
		return next;
	}

	async function save() {
		if (timer) clearTimeout(timer);
		timer = null;
		if (!draft) return;
		const t = tables.find((x) => x.id === draft!.table);
		const next = { ...withNames(draft, tableColumns(t ?? null)), tableTitle: t?.title ?? '' };
		const meta = JSON.stringify(next);
		if (meta === card.meta) return;
		await saveCard(card, { meta });
	}

	async function done() {
		await flush();
		editing = false;
		draft = null;
	}

	// A new chart opens its settings, filled from the notebook's first table.
	onMount(() => {
		if (!stored.table && canEdit) startEditing();
	});

	onDestroy(() => {
		if (timer) {
			clearTimeout(timer);
			void flush();
		}
	});
</script>

{#if editing && draft}
	<!-- svelte-ignore a11y_no_static_element_interactions -->
	<div
		onkeydown={(e) => {
			if (e.key === 'Escape') {
				e.preventDefault();
				void done();
			}
		}}
	>
		<ChartSettings spec={draft} {tables} onchange={change} />
	</div>
{/if}

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div
	class="chart"
	class:editable={canEdit && !editing}
	bind:this={host}
	bind:clientWidth={width}
	style:min-height="{height}px"
	onpointermove={hover}
	onpointerdown={hover}
	onpointerleave={() => (tip = null)}
	ondblclick={startEditing}
	title={canEdit && !editing ? 'Double-click to change the chart' : undefined}
>
	{#if result?.svg}
		{@html result.svg}
	{:else if result?.problem}
		<p class="problem">{problemText(result.problem)}</p>
	{/if}
	{#if tip}
		<div class="tip" role="tooltip" style:left="{tip.x}px" style:top="{tip.y}px">{tip.text}</div>
	{/if}
</div>

<div class="foot">
	{#if result?.skipped}
		<span class="skipped" title="Values that aren't numbers, or are missing, aren't drawn.">
			{result.skipped}
			{result.skipped === 1 ? 'row' : 'rows'} skipped
		</span>
	{/if}
	{#if editing}
		<button class="done" onclick={() => void done()}>Done</button>
	{:else if canEdit}
		<button class="link" onclick={startEditing}>Edit</button>
	{/if}
</div>

<style>
	.chart {
		position: relative;
		width: 100%;
		display: flex;
		align-items: center;
		justify-content: center;
	}

	.chart.editable {
		cursor: default;
	}

	.chart :global(svg) {
		display: block;
		max-width: 100%;
		height: auto;
	}

	.problem {
		margin: 0;
		color: var(--text-muted);
		font-size: 0.9rem;
	}

	.tip {
		position: absolute;
		z-index: 2;
		max-width: 260px;
		padding: 4px 8px;
		border: 1px solid var(--border);
		border-radius: 6px;
		background: var(--bg-raised);
		color: var(--text-primary);
		font-size: 0.8rem;
		pointer-events: none;
		white-space: nowrap;
		box-shadow: 0 2px 6px rgb(0 0 0 / 0.12);
	}

	.foot {
		display: flex;
		justify-content: flex-end;
		align-items: center;
		gap: 10px;
		margin-top: 4px;
	}

	.skipped {
		margin-right: auto;
		color: var(--text-muted);
		font-size: 0.8rem;
	}

	.done {
		padding: 4px 12px;
		border: none;
		border-radius: 6px;
		background: var(--accent);
		color: var(--accent-contrast);
		cursor: pointer;
		font-size: 0.85rem;
	}

	.link {
		border: none;
		background: none;
		color: var(--text-secondary);
		cursor: pointer;
		font-size: 0.8rem;
		padding: 2px 4px;
	}

	.link:hover {
		color: var(--accent);
	}
</style>
