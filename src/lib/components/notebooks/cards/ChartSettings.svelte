<script lang="ts">
	/**
	 * A chart's settings: its table, type, the columns for each of the
	 * type's inputs (only those that fit), and grouping. Every change hands
	 * a new spec to `onchange`; the card saves it.
	 */
	import type { NotebookCard } from '#lib/notebooks/api.ts';
	import { chartType, chartTypes } from '#lib/notebooks/charts/registry.ts';
	import { SUMMARIES, SUMMARY_LABELS, type Summary } from '#lib/notebooks/charts/summary.ts';
	import { DATE_UNITS, DATE_UNIT_LABELS, type DateUnit } from '#lib/notebooks/charts/dates.ts';
	import type { ChartSpec } from '#lib/notebooks/charts/spec.ts';
	import { MAX_SERIES, type ChartInput } from '#lib/notebooks/charts/types.ts';
	import { required } from '#lib/notebooks/charts/data.ts';
	import {
		fittingColumns,
		setInput,
		switchTable,
		switchType,
		tableColumns
	} from '#lib/notebooks/charts/edit.ts';

	interface Props {
		spec: ChartSpec;
		/** The notebook's table cards. */
		tables: NotebookCard[];
		onchange: (spec: ChartSpec) => void;
	}

	let { spec, tables, onchange }: Props = $props();

	const table = $derived(tables.find((t) => t.id === spec.table) ?? null);
	const columns = $derived(tableColumns(table));
	const def = $derived(chartType(spec.type));
	const counting = $derived(!!def?.groupBy && spec.group.on && spec.group.summary === 'count');
	const labelColumn = $derived.by(() => {
		const id = def?.groupBy ? spec.inputs[def.groupBy] : undefined;
		return typeof id === 'string' ? columns.find((c) => c.id === id) : undefined;
	});

	/** Value inputs say nothing while counting rows. */
	function shown(input: ChartInput): boolean {
		if (!counting) return true;
		return input.key === def?.groupBy || !input.optionalWith?.includes('count');
	}

	const selected = (input: ChartInput): string[] => {
		const v = spec.inputs[input.key];
		return v === undefined ? [] : Array.isArray(v) ? v : [v];
	};

	function toggle(input: ChartInput, id: string, on: boolean) {
		const now = selected(input).filter((x) => x !== id);
		onchange(setInput(spec, input.key, on ? [...now, id] : now, columns));
	}

	function group(patch: Partial<ChartSpec['group']>) {
		onchange({ ...spec, group: { ...spec.group, ...patch } });
	}
</script>

<div class="settings">
	<label>
		<span>Table</span>
		<select
			value={spec.table}
			onchange={(e) => {
				const t = tables.find((x) => x.id === e.currentTarget.value);
				if (t) onchange(switchTable(spec, t));
			}}
		>
			{#if !table}<option value={spec.table} disabled>Pick a table</option>{/if}
			{#each tables as t (t.id)}
				<option value={t.id}>{t.title || 'Untitled table'}</option>
			{/each}
		</select>
	</label>

	<label>
		<span>Type</span>
		<select
			value={spec.type}
			onchange={(e) => onchange(switchType(spec, e.currentTarget.value, columns))}
		>
			{#each chartTypes() as t (t.id)}
				<option value={t.id}>{t.label}</option>
			{/each}
		</select>
	</label>

	{#if def}
		{#each def.inputs.filter(shown) as input (input.key)}
			{@const fits = fittingColumns(input, columns)}
			{#if input.many}
				<fieldset>
					<legend>{input.label}</legend>
					{#each fits as c (c.id)}
						{@const on = selected(input).includes(c.id)}
						<label class="check">
							<input
								type="checkbox"
								checked={on}
								disabled={!on && selected(input).length >= MAX_SERIES}
								onchange={(e) => toggle(input, c.id, e.currentTarget.checked)}
							/>
							{c.name}
						</label>
					{:else}
						<span class="none" title="Accepts {input.accepts.join(', ')} columns">
							No column fits.
						</span>
					{/each}
				</fieldset>
			{:else}
				<label>
					<span>{input.label}</span>
					<select
						value={selected(input)[0] ?? ''}
						onchange={(e) =>
							onchange(setInput(spec, input.key, e.currentTarget.value || null, columns))}
					>
						{#if !required(def, spec, input) || selected(input).length === 0}
							<option value="">{required(def, spec, input) ? 'Pick a column' : 'None'}</option>
						{/if}
						{#each fits as c (c.id)}
							<option value={c.id}>{c.name}</option>
						{/each}
					</select>
				</label>
			{/if}
		{/each}

		{#if def.groupBy}
			<label class="check">
				<input
					type="checkbox"
					checked={spec.group.on}
					onchange={(e) => group({ on: e.currentTarget.checked })}
				/>
				Group rows
			</label>
			{#if spec.group.on}
				<label>
					<span>Summary</span>
					<select
						value={spec.group.summary}
						onchange={(e) => group({ summary: e.currentTarget.value as Summary })}
					>
						{#each SUMMARIES as s (s)}
							<option value={s}>{SUMMARY_LABELS[s]}</option>
						{/each}
					</select>
				</label>
				{#if labelColumn?.type === 'date'}
					<label>
						<span>Group dates by</span>
						<select
							value={spec.group.dates}
							onchange={(e) => group({ dates: e.currentTarget.value as DateUnit })}
						>
							{#each DATE_UNITS as u (u)}
								<option value={u}>{DATE_UNIT_LABELS[u]}</option>
							{/each}
						</select>
					</label>
				{/if}
			{/if}
		{/if}
	{/if}
</div>

<style>
	.settings {
		display: flex;
		flex-wrap: wrap;
		gap: 8px 14px;
		align-items: flex-start;
		padding: 8px 0;
		font-size: 0.85rem;
	}

	label {
		display: flex;
		flex-direction: column;
		gap: 2px;
		color: var(--text-secondary);
	}

	label.check {
		flex-direction: row;
		align-items: center;
		gap: 6px;
		color: var(--text-primary);
	}

	.settings > label.check {
		align-self: flex-end;
		padding-bottom: 4px;
	}

	select {
		padding: 3px 6px;
		border: 1px solid var(--border);
		border-radius: 6px;
		background: var(--bg-input);
		color: var(--text-primary);
		font-size: 0.85rem;
	}

	fieldset {
		display: flex;
		flex-wrap: wrap;
		gap: 2px 10px;
		max-width: 100%;
		margin: 0;
		padding: 0;
		border: none;
	}

	legend {
		width: 100%;
		padding: 0 0 2px;
		color: var(--text-secondary);
	}

	.none {
		color: var(--text-muted);
		font-style: italic;
	}
</style>
