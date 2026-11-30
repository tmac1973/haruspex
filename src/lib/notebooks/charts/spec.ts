/**
 * A Chart card's settings, as stored in its `meta`. Columns are named by id,
 * so renaming a column or the table keeps the chart working; `names` and
 * `tableTitle` remember what they were called, to say what went missing.
 */
import { columnsOf, type Column, type ColumnType } from '#lib/notebooks/columns.ts';
import { isSummary, type Summary } from '#lib/notebooks/charts/summary.ts';
import { isDateUnit, type DateUnit } from '#lib/notebooks/charts/dates.ts';
import { parseMeta, type NotebookCard } from '#lib/notebooks/api.ts';
import { MAX_SERIES } from '#lib/notebooks/charts/types.ts';

export interface ChartSpec {
	/** The table card's id, in the same notebook; empty when there was none. */
	table: string;
	/** A chart type id from the registry. */
	type: string;
	/** Input key → column id, or ids for a `many` input. */
	inputs: Record<string, string | string[]>;
	group: { on: boolean; summary: Summary; dates: DateUnit };
	/** Column id → its name when the chart was last saved. */
	names: Record<string, string>;
	/** The table's title when the chart was last saved. */
	tableTitle: string;
}

export function emptySpec(): ChartSpec {
	return {
		table: '',
		type: 'bar',
		inputs: {},
		group: { on: false, summary: 'sum', dates: 'month' },
		names: {},
		tableTitle: ''
	};
}

const str = (v: unknown): v is string => typeof v === 'string';

function strings(v: unknown): Record<string, string> {
	if (!v || typeof v !== 'object' || Array.isArray(v)) return {};
	return Object.fromEntries(Object.entries(v).filter((e): e is [string, string] => str(e[1])));
}

/** A spec from a card's meta JSON. Never throws; fills what's missing. */
export function parseSpec(metaJson: string): ChartSpec {
	const m = parseMeta(metaJson);
	const spec = emptySpec();
	if (str(m.table)) spec.table = m.table;
	if (str(m.type) && m.type) spec.type = m.type;
	if (m.inputs && typeof m.inputs === 'object' && !Array.isArray(m.inputs)) {
		for (const [k, v] of Object.entries(m.inputs)) {
			if (str(v)) spec.inputs[k] = v;
			else if (Array.isArray(v)) spec.inputs[k] = v.filter(str).slice(0, MAX_SERIES);
		}
	}
	const g = m.group as Record<string, unknown> | undefined;
	if (g && typeof g === 'object') {
		spec.group.on = g.on === true;
		if (isSummary(g.summary)) spec.group.summary = g.summary;
		if (isDateUnit(g.dates)) spec.group.dates = g.dates;
	}
	spec.names = strings(m.names);
	if (str(m.tableTitle)) spec.tableTitle = m.tableTitle;
	return spec;
}

const LABEL_TYPES: ColumnType[] = ['text', 'status', 'date', 'checkbox'];
const NUMBER_TYPES: ColumnType[] = ['number', 'currency'];

/**
 * A bar chart of `table`: its first Text/Status/Date/Checkbox column as the
 * label and first Number/Currency column as the value. With no number
 * column, it counts rows per label.
 */
export function defaultSpec(table: NotebookCard | null): ChartSpec {
	const spec = emptySpec();
	if (!table) return spec;
	spec.table = table.id;
	spec.tableTitle = table.title;
	const columns = columnsOf(parseMeta(table.meta));
	const label = columns.find((c) => LABEL_TYPES.includes(c.type));
	const value = columns.find((c) => NUMBER_TYPES.includes(c.type));
	if (label) spec.inputs.label = label.id;
	if (value) spec.inputs.values = [value.id];
	else spec.group = { ...spec.group, on: true, summary: 'count' };
	spec.names = namesOf(spec, columns);
	return spec;
}

/** Every column id a spec uses. */
export function specColumnIds(spec: ChartSpec): string[] {
	return Object.values(spec.inputs).flatMap((v) => (Array.isArray(v) ? v : [v]));
}

/** `names` for a spec: each used column's current name. */
export function namesOf(spec: ChartSpec, columns: Column[]): Record<string, string> {
	const out: Record<string, string> = {};
	for (const id of specColumnIds(spec)) {
		const c = columns.find((x) => x.id === id);
		out[id] = c ? c.name : (spec.names[id] ?? id);
	}
	return out;
}
