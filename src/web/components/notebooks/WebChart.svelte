<script lang="ts">
	/**
	 * A chart card on the web: drawn like the desktop's, from every row of
	 * its table, and again whenever the notebook is read anew. Tap a mark
	 * to see its value. Its settings change only on the desktop.
	 */
	import { untrack } from 'svelte';
	import type { NotebookCard, NotebookRow } from '#lib/notebooks/api.ts';
	import { parseSpec } from '#lib/notebooks/charts/spec.ts';
	import { buildChart, tableOf, type ChartResult } from '#lib/notebooks/charts/model.ts';
	import { themeFromCss } from '#lib/notebooks/charts/theme.ts';
	import { problemText } from '#lib/notebooks/charts/problems.ts';
	import { allRows, type RowReader } from '#lib/notebooks/tableRows.ts';

	let { card, cards, read }: { card: NotebookCard; cards: NotebookCard[]; read: RowReader } =
		$props();

	const spec = $derived(parseSpec(card.meta));
	const table = $derived(tableOf(spec, cards));
	const complete = $derived(!!table && table.row_count <= table.rows.length);
	const tableKey = $derived(table ? `${table.id}:${table.version}` : '');

	let fetched = $state.raw<{ key: string; rows: NotebookRow[] } | null>(null);
	$effect(() => {
		// Read again only when the table's version moves, not on every reload.
		const key = tableKey;
		const t = untrack(() => table);
		if (!t || untrack(() => complete)) return;
		let current = true;
		void allRows(t, read)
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

	let host = $state<HTMLDivElement | null>(null);
	let width = $state(0);
	const height = $derived(spec.type === 'pie' ? 220 : 240);
	const result = $derived.by((): ChartResult | null => {
		if (!host || width <= 0 || (table && !rows)) return null;
		return buildChart(
			table,
			rows ?? [],
			spec,
			{ width, height },
			themeFromCss(host),
			card.title || 'Chart'
		);
	});

	let tip = $state<string | null>(null);
	function show(e: PointerEvent) {
		const el = (e.target as Element | null)?.closest('[data-tip]');
		const i = el ? Number(el.getAttribute('data-tip')) : -1;
		tip = result?.scene?.tips[i] ?? null;
	}
</script>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div
	class="chart"
	bind:this={host}
	bind:clientWidth={width}
	style:min-height="{height}px"
	onpointerdown={show}
	onpointermove={show}
>
	{#if result?.svg}
		{@html result.svg}
	{:else if result?.problem}
		<p class="hint">{problemText(result.problem)}</p>
	{/if}
</div>
{#if tip}<p class="tip" role="status">{tip}</p>{/if}
{#if result?.skipped}
	<p class="hint">{result.skipped} {result.skipped === 1 ? 'row' : 'rows'} skipped</p>
{/if}
<p class="hint">Open on the desktop to change this.</p>

<style>
	.chart {
		width: 100%;
		display: flex;
		align-items: center;
		justify-content: center;
	}

	.chart :global(svg) {
		display: block;
		max-width: 100%;
		height: auto;
	}

	.tip {
		margin: 4px 0 0;
		font-size: 0.85rem;
	}

	.hint {
		margin: 4px 0 0;
		color: var(--text-muted);
		font-size: 0.8rem;
	}
</style>
