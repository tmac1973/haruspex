/**
 * A table's columns and rows as the records a chart draws: each cell read
 * the way the table reads it, rows with values that don't fit skipped and
 * counted, and — when the chart groups — one record per group.
 */
import { formatCell, type Column, type ColumnType } from '#lib/notebooks/columns.ts';
import type { NotebookRow } from '#lib/notebooks/api.ts';
import type { ChartSpec } from '#lib/notebooks/charts/spec.ts';
import { summarise } from '#lib/notebooks/charts/summary.ts';
import { dateBucket, localDate } from '#lib/notebooks/charts/dates.ts';
import type {
	ChartData,
	ChartInput,
	ChartRecord,
	ChartTypeDef,
	RecordValue
} from '#lib/notebooks/charts/types.ts';
import type { ChartProblem } from '#lib/notebooks/charts/problems.ts';

const NUMERIC: ColumnType[] = ['number', 'currency'];

/** The column a count fills in for a value input. */
export const COUNT_COLUMN: Column = { id: '__count', name: 'Count', type: 'number' };

export interface RecordsResult {
	data: ChartData | null;
	/** Rows left out because a value didn't fit. */
	skipped: number;
	problem: ChartProblem | null;
}

/** Whether the chart groups rows. */
export function grouping(def: ChartTypeDef, spec: ChartSpec): boolean {
	return def.groupBy !== null && spec.group.on;
}

/** An input whose value is summed up per group: a numeric, non-label input. */
function summarised(def: ChartTypeDef, input: ChartInput): boolean {
	return input.key !== def.groupBy && input.accepts.some((t) => NUMERIC.includes(t));
}

/** Whether a spec must set this input. */
export function required(def: ChartTypeDef, spec: ChartSpec, input: ChartInput): boolean {
	if (input.optional) return false;
	if (grouping(def, spec) && input.optionalWith?.includes(spec.group.summary)) return false;
	return true;
}

function parseCells(row: NotebookRow): Record<string, unknown> {
	try {
		const v = JSON.parse(row.cells) as unknown;
		return v && typeof v === 'object' ? (v as Record<string, unknown>) : {};
	} catch {
		return {};
	}
}

const isBlank = (v: unknown) => v === undefined || v === null || v === '';

function readNumber(value: unknown, input: ChartInput): number | undefined {
	if (typeof value !== 'number' || !Number.isFinite(value)) return undefined;
	if (input.min === 'nonnegative' && value < 0) return undefined;
	if (input.min === 'positive' && value <= 0) return undefined;
	return value;
}

function readText(value: unknown): string | undefined {
	const t = isBlank(value) ? '' : String(value).trim();
	return t === '' ? undefined : t;
}

/** One cell as a chart value; undefined when it doesn't fit. */
function readCell(column: Column, value: unknown, input: ChartInput): number | string | undefined {
	switch (column.type) {
		case 'number':
		case 'currency':
			return readNumber(value, input);
		case 'date':
			return typeof value === 'string' && /^\d{4}-\d{2}-\d{2}$/.test(value)
				? localDate(value).getTime()
				: undefined;
		case 'checkbox':
			if (isBlank(value)) return 'No';
			return typeof value === 'boolean' ? (value ? 'Yes' : 'No') : undefined;
		default:
			return readText(value);
	}
}

const pad = (n: number) => String(n).padStart(2, '0');
function isoOf(ms: number): string {
	const d = new Date(ms);
	return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
}

/** A label value as text, formatted the way the table shows it. */
export function labelText(column: Column, value: number | string): string {
	if (column.type === 'date' && typeof value === 'number') return formatCell(column, isoOf(value));
	if (typeof value === 'number') return formatCell(column, value);
	return value;
}

type Inputs = ChartData['inputs'];

/** Each input's column(s), or the problem that stops the chart. */
function resolveInputs(
	columns: Column[],
	spec: ChartSpec,
	def: ChartTypeDef
): { inputs: Inputs } | { problem: ChartProblem } {
	const counting = grouping(def, spec) && spec.group.summary === 'count';
	const inputs: Inputs = {};
	for (const input of def.inputs) {
		if (counting && summarised(def, input)) continue;
		const set = spec.inputs[input.key];
		const ids = set === undefined ? [] : Array.isArray(set) ? set : [set];
		const found = ids.map((id) => columns.find((c) => c.id === id));
		const usable = found.filter((c): c is Column => !!c && input.accepts.includes(c.type));
		if (usable.length > 0) {
			inputs[input.key] = input.many ? usable : usable[0];
			continue;
		}
		if (!required(def, spec, input)) continue;
		const gone = ids.find((_, i) => !found[i]);
		if (gone !== undefined)
			return { problem: { problem: 'missing-column', name: spec.names[gone] } };
		return { problem: { problem: 'needs-input', name: input.label } };
	}
	return { inputs };
}

/** One row's values, or null when a value doesn't fit. */
function readRow(
	cells: Record<string, unknown>,
	inputs: Inputs,
	def: ChartTypeDef
): Record<string, RecordValue> | null {
	const values: Record<string, RecordValue> = {};
	for (const input of def.inputs) {
		const cols = inputs[input.key];
		if (!cols) continue;
		if (Array.isArray(cols)) {
			const vals = cols.map((c) => {
				const v = readCell(c, cells[c.id], input);
				return typeof v === 'number' ? v : null;
			});
			if (vals.every((v) => v === null)) return null;
			values[input.key] = vals;
		} else {
			const v = readCell(cols, cells[cols.id], input);
			if (v === undefined) return null;
			values[input.key] = v;
		}
	}
	return values;
}

function recordLabel(def: ChartTypeDef, inputs: Inputs, values: Record<string, RecordValue>) {
	const col = def.groupBy ? inputs[def.groupBy] : undefined;
	const v = def.groupBy ? values[def.groupBy] : undefined;
	if (!col || Array.isArray(col)) return '';
	return typeof v === 'number' || typeof v === 'string' ? labelText(col, v) : '';
}

/**
 * The records a chart of `columns` and `rows` draws. Reports a problem when a
 * required input's column is gone or unset, or no row fits.
 */
export function chartRecords(
	columns: Column[],
	rows: NotebookRow[],
	spec: ChartSpec,
	def: ChartTypeDef
): RecordsResult {
	const resolved = resolveInputs(columns, spec, def);
	if ('problem' in resolved) return { data: null, skipped: 0, problem: resolved.problem };
	const { inputs } = resolved;
	const records: ChartRecord[] = [];
	let skipped = 0;
	for (const row of rows) {
		const values = readRow(parseCells(row), inputs, def);
		if (!values) skipped++;
		else records.push({ key: row.id, label: recordLabel(def, inputs, values), values });
	}
	if (records.length === 0) return { data: null, skipped, problem: { problem: 'no-rows' } };
	const data: ChartData = { inputs, records, grouped: false, summary: spec.group.summary };
	return { data: groupRecords(data, def, spec), skipped, problem: null };
}

interface Group {
	key: string;
	label: string;
	/** The label input's value for the group (a date bucket's start). */
	value: number | string;
	records: ChartRecord[];
}

/** Rows split by the label input's value (date labels by bucket). */
function splitGroups(data: ChartData, by: string, labelCol: Column, spec: ChartSpec): Group[] {
	const groups = new Map<string, Group>();
	for (const r of data.records) {
		const v = r.values[by];
		if (typeof v !== 'number' && typeof v !== 'string') continue;
		const b =
			labelCol.type === 'date' && typeof v === 'number'
				? dateBucket(isoOf(v), spec.group.dates)
				: null;
		const key = b ? b.key : String(v);
		let g = groups.get(key);
		if (!g) {
			g = { key, label: b ? b.label : r.label, value: b ? b.at.getTime() : v, records: [] };
			groups.set(key, g);
		}
		g.records.push(r);
	}
	return [...groups.values()];
}

/** Dates and numbers ascending, statuses in option order, the rest as first seen. */
function orderGroups(list: Group[], labelCol: Column): Group[] {
	if (['date', 'number', 'currency'].includes(labelCol.type)) {
		return list.sort((a, b) => Number(a.value) - Number(b.value));
	}
	if (labelCol.type === 'status' && labelCol.options) {
		const order = labelCol.options;
		const rank = (g: Group) => {
			const i = order.indexOf(String(g.value));
			return i < 0 ? order.length : i;
		};
		// Stable: values outside the options keep first-seen order, after them.
		return list.sort((a, b) => rank(a) - rank(b));
	}
	return list;
}

/** One input's summed-up value for a group. */
function groupValue(
	g: Group,
	input: ChartInput,
	cols: Column | Column[],
	spec: ChartSpec
): RecordValue {
	const n = g.records.length;
	if (spec.group.summary === 'count') return input.many ? [n] : n;
	const nums = (pick: (r: ChartRecord) => unknown) =>
		g.records.map(pick).filter((x): x is number => typeof x === 'number');
	if (Array.isArray(cols)) {
		return cols.map((_, i) => {
			const xs = nums((r) => (r.values[input.key] as (number | null)[])[i]);
			return xs.length ? summarise(spec.group.summary, xs, n) : null;
		});
	}
	return (
		summarise(
			spec.group.summary,
			nums((r) => r.values[input.key]),
			n
		) ?? 0
	);
}

/** One record per group of the label input, each value summed up. */
export function groupRecords(data: ChartData, def: ChartTypeDef, spec: ChartSpec): ChartData {
	if (!grouping(def, spec) || !def.groupBy) return data;
	const by = def.groupBy;
	const labelCol = data.inputs[by];
	if (!labelCol || Array.isArray(labelCol)) return data;

	const list = orderGroups(splitGroups(data, by, labelCol, spec), labelCol);
	const inputs = { ...data.inputs };
	const sums = def.inputs.filter((i) => summarised(def, i));
	if (spec.group.summary === 'count') {
		for (const input of sums) inputs[input.key] = input.many ? [COUNT_COLUMN] : COUNT_COLUMN;
	}
	const records: ChartRecord[] = list.map((g) => {
		const values: Record<string, RecordValue> = { [by]: g.value };
		for (const input of sums) {
			const cols = inputs[input.key];
			if (cols) values[input.key] = groupValue(g, input, cols, spec);
		}
		return { key: g.key, label: g.label, values };
	});
	return { inputs, records, grouped: true, summary: spec.group.summary };
}
