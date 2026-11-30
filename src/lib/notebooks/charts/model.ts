/**
 * The one way to draw a chart: a table card, its rows and a spec in, an SVG
 * (or the problem that stops it) out. The card, the phone page, exports and
 * the agent tool all call this.
 */
import { columnsOf } from '#lib/notebooks/columns.ts';
import { parseMeta, type NotebookCard, type NotebookRow } from '#lib/notebooks/api.ts';
import type { ChartSpec } from '#lib/notebooks/charts/spec.ts';
import { chartType } from '#lib/notebooks/charts/registry.ts';
import { chartRecords } from '#lib/notebooks/charts/data.ts';
import { sceneToSvg } from '#lib/notebooks/charts/svg.ts';
import type { ChartProblem } from '#lib/notebooks/charts/problems.ts';
import type { Box, ChartData, ChartTheme, Scene } from '#lib/notebooks/charts/types.ts';

/** The box exports and the agent draw in. */
export const EXPORT_BOX: Box = { width: 720, height: 360 };

export interface ChartResult {
	svg: string | null;
	scene: Scene | null;
	data: ChartData | null;
	skipped: number;
	problem: ChartProblem | null;
}

const failed = (problem: ChartProblem, skipped = 0): ChartResult => ({
	svg: null,
	scene: null,
	data: null,
	skipped,
	problem
});

/** The chart card's table among `cards`, or null when it's gone. */
export function tableOf(spec: ChartSpec, cards: NotebookCard[]): NotebookCard | null {
	return (
		cards.find((c) => c.id === spec.table && c.kind === 'table' && c.deleted_at === null) ?? null
	);
}

/** The chart's records only (no drawing), for reading its numbers. */
export function chartDataOf(table: NotebookCard | null, rows: NotebookRow[], spec: ChartSpec) {
	if (!spec.table) return failed({ problem: 'no-table' });
	if (!table || table.deleted_at !== null)
		return failed({ problem: 'table-deleted', name: spec.tableTitle });
	const def = chartType(spec.type);
	if (!def) return failed({ problem: 'unknown-type' });
	const r = chartRecords(columnsOf(parseMeta(table.meta)), rows, spec, def);
	if (r.problem || !r.data) return failed(r.problem ?? { problem: 'no-rows' }, r.skipped);
	return { def, data: r.data, skipped: r.skipped };
}

/** Draw `spec` from `table` and all of its `rows` in `box`. */
export function buildChart(
	table: NotebookCard | null,
	rows: NotebookRow[],
	spec: ChartSpec,
	box: Box,
	theme: ChartTheme,
	label = 'Chart'
): ChartResult {
	const got = chartDataOf(table, rows, spec);
	if ('problem' in got) return got;
	const scene = got.def.build(got.data, box, theme);
	return {
		svg: sceneToSvg(scene, label),
		scene,
		data: got.data,
		skipped: got.skipped,
		problem: null
	};
}
