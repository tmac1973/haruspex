/** Changes the chart settings form makes to a spec, kept apart to test. */
import { columnsOf, type Column } from '#lib/notebooks/columns.ts';
import { parseMeta, type NotebookCard } from '#lib/notebooks/api.ts';
import { chartType } from '#lib/notebooks/charts/registry.ts';
import { defaultSpec, namesOf, type ChartSpec } from '#lib/notebooks/charts/spec.ts';
import { MAX_SERIES, type ChartInput, type ChartTypeDef } from '#lib/notebooks/charts/types.ts';

export const tableColumns = (table: NotebookCard | null): Column[] =>
	table ? columnsOf(parseMeta(table.meta)) : [];

/** The columns `input` can take. */
export function fittingColumns(input: ChartInput, columns: Column[]): Column[] {
	return columns.filter((c) => input.accepts.includes(c.type));
}

/** Fill each unset input of `def` from the first fitting column not used yet. */
function fill(spec: ChartSpec, def: ChartTypeDef, columns: Column[]): ChartSpec {
	const inputs = { ...spec.inputs };
	const used = new Set(Object.values(inputs).flat());
	for (const input of def.inputs) {
		if (inputs[input.key] !== undefined || input.optional) continue;
		const pick =
			fittingColumns(input, columns).find((c) => !used.has(c.id)) ??
			fittingColumns(input, columns)[0];
		if (!pick) continue;
		inputs[input.key] = input.many ? [pick.id] : pick.id;
		used.add(pick.id);
	}
	return { ...spec, inputs };
}

/** `spec` as a chart of `type`: inputs that still fit are kept, the rest filled. */
export function switchType(spec: ChartSpec, type: string, columns: Column[]): ChartSpec {
	const def = chartType(type);
	if (!def) return { ...spec, type };
	const old = chartType(spec.type);
	const inputs: ChartSpec['inputs'] = {};
	const fits = (id: string, input: ChartInput) =>
		columns.some((c) => c.id === id && input.accepts.includes(c.type));
	for (const input of def.inputs) {
		// Same key, or the old type's input at the same place (label → x).
		const was =
			spec.inputs[input.key] ??
			(old ? spec.inputs[old.inputs[def.inputs.indexOf(input)]?.key ?? ''] : undefined);
		if (was === undefined) continue;
		const ids = (Array.isArray(was) ? was : [was]).filter((id) => fits(id, input));
		if (ids.length === 0) continue;
		inputs[input.key] = input.many ? ids.slice(0, MAX_SERIES) : ids[0];
	}
	return withNames(fill({ ...spec, type, inputs }, def, columns), columns);
}

/** `spec` drawn from another table, keeping its type. */
export function switchTable(spec: ChartSpec, table: NotebookCard): ChartSpec {
	const fresh = defaultSpec(table);
	return switchType(
		{ ...fresh, type: spec.type, group: fresh.group },
		spec.type,
		tableColumns(table)
	);
}

/** Set one input; `null` clears it. */
export function setInput(
	spec: ChartSpec,
	key: string,
	value: string | string[] | null,
	columns: Column[]
): ChartSpec {
	const inputs = { ...spec.inputs };
	if (value === null || (Array.isArray(value) && value.length === 0)) delete inputs[key];
	else inputs[key] = Array.isArray(value) ? value.slice(0, MAX_SERIES) : value;
	return withNames({ ...spec, inputs }, columns);
}

/** `spec` with `names` brought up to date. */
export function withNames(spec: ChartSpec, columns: Column[]): ChartSpec {
	return { ...spec, names: namesOf(spec, columns) };
}
