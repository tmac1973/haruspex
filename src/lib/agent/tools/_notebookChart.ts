/**
 * Chart cards for the notebook tools: the `chart` argument's schema (built
 * from the chart registry, so a new chart type reaches agents with no
 * change here), turning that argument into a stored spec with errors a
 * model can act on, and a chart read back as its settings and numbers.
 */
import * as api from '#lib/notebooks/api.ts';
import type { NotebookCard } from '#lib/notebooks/api.ts';
import { COLUMN_TYPE_LABELS, type Column } from '#lib/notebooks/columns.ts';
import { writeCsv } from '#lib/notebooks/csv.ts';
import { chartType, chartTypes } from '#lib/notebooks/charts/registry.ts';
import { emptySpec, parseSpec, type ChartSpec } from '#lib/notebooks/charts/spec.ts';
import { SUMMARIES, isSummary } from '#lib/notebooks/charts/summary.ts';
import { DATE_UNITS, isDateUnit } from '#lib/notebooks/charts/dates.ts';
import { required } from '#lib/notebooks/charts/data.ts';
import { chartDataOf, tableOf } from '#lib/notebooks/charts/model.ts';
import { problemText } from '#lib/notebooks/charts/problems.ts';
import { switchType, tableColumns, withNames } from '#lib/notebooks/charts/edit.ts';
import { valueText } from '#lib/notebooks/charts/format.ts';
import type { ChartInput, ChartRecord } from '#lib/notebooks/charts/types.ts';
import { allRows } from '#lib/notebooks/tableRows.ts';

const accepts = (i: ChartInput) => i.accepts.map((t) => COLUMN_TYPE_LABELS[t]).join(' or ');

/** The `chart` argument of notebook_add_card and notebook_edit_card. */
export function chartArgSchema(): Record<string, unknown> {
	const keys = new Map<string, string[]>();
	for (const t of chartTypes()) {
		for (const i of t.inputs) {
			const uses = keys.get(i.key) ?? [];
			uses.push(
				`${t.id} (${accepts(i)}${i.many ? ', one or more' : ''}${i.optional ? ', optional' : ''})`
			);
			keys.set(i.key, uses);
		}
	}
	const inputs = Object.fromEntries(
		[...keys].map(([key, uses]) => [
			key,
			{
				type: 'string',
				description: `Column name; several separated by commas where one or more. Used by ${uses.join('; ')}.`
			}
		])
	);
	return {
		type: 'object',
		description:
			'kind chart (and edits of a chart card): which table card of this notebook to draw and how. On an edit, what you leave out stays as it was.',
		properties: {
			table: { type: 'string', description: "The table card's id or exact title." },
			type: { type: 'string', enum: chartTypes().map((t) => t.id) },
			inputs: { type: 'object', description: 'Input → column name(s).', properties: inputs },
			group: {
				type: 'string',
				enum: [...SUMMARIES, 'none'],
				description:
					'bar, line, pie: group rows by the label column and sum them up this way; none plots each row.'
			},
			dates: {
				type: 'string',
				enum: [...DATE_UNITS],
				description: 'When grouping by a date column: by day, week, month or year.'
			}
		}
	};
}

const tablesOf = (cards: NotebookCard[]) =>
	cards.filter((c) => c.kind === 'table' && c.deleted_at === null);

function findTable(ref: string, cards: NotebookCard[]): NotebookCard {
	const tables = tablesOf(cards);
	const want = ref.trim();
	const hit =
		tables.find((t) => t.id === want) ??
		tables.find((t) => t.title.trim().toLowerCase() === want.toLowerCase());
	if (hit) return hit;
	const list = tables.map((t) => `${t.id} "${t.title}"`).join(', ');
	throw new Error(
		tables.length
			? `No table "${ref}" in this notebook. Tables: ${list}.`
			: 'This notebook has no table card to chart; add one first.'
	);
}

function findColumn(name: string, columns: Column[]): Column | undefined {
	const n = name.trim().toLowerCase();
	return columns.find((c) => c.name.toLowerCase() === n) ?? columns.find((c) => c.id === name);
}

/** One input's column ids from names, checked against what it accepts. */
function columnIds(input: ChartInput, value: unknown, columns: Column[]): string[] {
	const list = Array.isArray(value) ? value : input.many ? String(value ?? '').split(',') : [value];
	const names = list.map((v) => String(v ?? '').trim()).filter(Boolean);
	if (!input.many && names.length > 1) throw new Error(`inputs.${input.key} takes one column.`);
	return names.map((name) => {
		const col = findColumn(name, columns);
		if (!col) {
			throw new Error(
				`No column "${name}". Columns: ${columns.map((c) => `${c.name} (${COLUMN_TYPE_LABELS[c.type]})`).join(', ')}.`
			);
		}
		if (!input.accepts.includes(col.type)) {
			throw new Error(
				`inputs.${input.key} takes a ${accepts(input)} column; "${col.name}" is ${COLUMN_TYPE_LABELS[col.type]}.`
			);
		}
		return col.id;
	});
}

function applyGroup(spec: ChartSpec, group: unknown, dates: unknown): ChartSpec {
	const next = { ...spec.group };
	if (group !== undefined && group !== null && group !== '') {
		if (group !== 'none' && !isSummary(group))
			throw new Error(`chart.group is one of ${[...SUMMARIES, 'none'].join(', ')}.`);
		next.on = group !== 'none';
		if (isSummary(group)) next.summary = group;
	}
	if (dates !== undefined && dates !== null && dates !== '') {
		if (!isDateUnit(dates)) throw new Error(`chart.dates is one of ${DATE_UNITS.join(', ')}.`);
		next.dates = dates;
	}
	return { ...spec, group: next };
}

/** The spec drawing `ref` (or the notebook's only table when none is given). */
function pickTable(spec: ChartSpec, ref: unknown, cards: NotebookCard[]): ChartSpec {
	if (ref === undefined && spec.table) return spec;
	const name = typeof ref === 'string' ? ref : '';
	const tables = tablesOf(cards);
	const table = name || tables.length !== 1 ? findTable(name || '(none given)', cards) : tables[0];
	return table.id === spec.table ? spec : { ...spec, table: table.id, inputs: {} };
}

const typeList = () =>
	`chart.type is one of ${chartTypes()
		.map((t) => t.id)
		.join(', ')}.`;

/** `inputs` (input → column names) over the spec's own. */
function applyInputs(spec: ChartSpec, given: unknown, columns: Column[]): ChartSpec {
	if (given === undefined) return spec;
	if (!given || typeof given !== 'object' || Array.isArray(given))
		throw new Error('chart.inputs maps input names to column names.');
	const def = chartType(spec.type)!;
	const inputs = { ...spec.inputs };
	for (const [key, value] of Object.entries(given as Record<string, unknown>)) {
		const input = def.inputs.find((i) => i.key === key);
		if (!input) {
			throw new Error(
				`A ${def.id} chart has no input "${key}"; it takes ${def.inputs.map((i) => i.key).join(', ')}.`
			);
		}
		const ids = columnIds(input, value, columns);
		if (ids.length === 0) delete inputs[key];
		else inputs[key] = input.many ? ids : ids[0];
	}
	return { ...spec, inputs };
}

/**
 * A spec from the tool's `chart` argument: over `base` on an edit (what's
 * left out stays), from nothing on an add. Throws what to fix.
 */
export function specFromArg(arg: unknown, cards: NotebookCard[], base?: ChartSpec): ChartSpec {
	if (!arg || typeof arg !== 'object') throw new Error('Give chart: { table, type, inputs }.');
	const a = arg as Record<string, unknown>;
	let spec = pickTable(base ?? emptySpec(), a.table, cards);
	const table = tableOf(spec, cards);
	if (!table) throw new Error('The chart’s table was deleted; give chart.table.');
	const columns = tableColumns(table);
	const type = a.type === undefined ? spec.type : String(a.type);
	const def = chartType(type);
	if (!def) throw new Error(typeList());
	if (type !== spec.type) spec = switchType(spec, type, columns);
	spec = applyGroup(applyInputs(spec, a.inputs, columns), a.group, a.dates);
	// Fill what's still unset from the table's first fitting columns.
	spec = switchType(spec, spec.type, columns);
	const missing = def.inputs.find(
		(i) => spec.inputs[i.key] === undefined && required(def, spec, i)
	);
	if (missing) throw new Error(`Give chart.inputs.${missing.key}: a ${accepts(missing)} column.`);
	return { ...withNames(spec, columns), tableTitle: table.title };
}

/** A record's value for one input, as CSV cells. */
function cells(r: ChartRecord, input: ChartInput, cols: Column | Column[], label: boolean) {
	const v = r.values[input.key];
	if (Array.isArray(cols)) {
		const vals = Array.isArray(v) ? v : [];
		return cols.map((_, i) => (vals[i] === null || vals[i] === undefined ? '' : String(vals[i])));
	}
	if (label) return [r.label || valueText(cols, v as number | string)];
	if (cols.type === 'date' && typeof v === 'number') return [valueText(cols, v)];
	return [v === undefined ? '' : String(v)];
}

/** A chart card as the tools show it: its settings, then the numbers it draws. */
export async function chartOutline(
	card: NotebookCard,
	cards: NotebookCard[],
	limit = 20
): Promise<string> {
	const spec = parseSpec(card.meta);
	const def = chartType(spec.type);
	const table = tableOf(spec, cards);
	const title = card.title ? ` "${card.title}"` : '';
	const tableName = table ? `"${table.title}" (${table.id})` : `"${spec.tableTitle}"`;
	const inputs = Object.entries(spec.inputs)
		.map(
			([k, v]) =>
				`${k}: ${(Array.isArray(v) ? v : [v]).map((id) => spec.names[id] ?? id).join(', ')}`
		)
		.join(' · ');
	const labelId = def?.groupBy ? spec.inputs[def.groupBy] : undefined;
	const byDate = tableColumns(table).some((c) => c.id === labelId && c.type === 'date');
	const grouping =
		def?.groupBy && spec.group.on
			? ` · grouped: ${spec.group.summary}${byDate ? `, dates by ${spec.group.dates}` : ''}`
			: '';
	const head = `[${card.id}] chart${title} — ${spec.type} of ${tableName} · ${inputs}${grouping}`;

	const rows = table ? await allRows(table, api.getRows) : [];
	const got = chartDataOf(table, rows, spec);
	if ('problem' in got) return `${head}\n${problemText(got.problem ?? { problem: 'no-rows' })}`;
	const { data } = got;
	const used = got.def.inputs.filter((i) => data.inputs[i.key]);
	const header = used.flatMap((i) => {
		const c = data.inputs[i.key];
		return Array.isArray(c) ? c.map((x) => x.name) : [c.name];
	});
	const body = data.records
		.slice(0, limit)
		.map((r) => used.flatMap((i) => cells(r, i, data.inputs[i.key], i.key === got.def.groupBy)));
	const more = data.records.length > limit ? `\n…${data.records.length - limit} more` : '';
	const skipped = got.skipped ? `\n${got.skipped} rows skipped (values that don't fit).` : '';
	return `${head}\n${writeCsv([header, ...body])}${more}${skipped}`;
}
