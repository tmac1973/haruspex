/** A line per value column, across labels or along a date or number axis. */
import { line as d3line } from 'd3-shape';
import type { Column } from '#lib/notebooks/columns.ts';
import type { ChartRecord, ChartTypeDef, Mark } from '#lib/notebooks/charts/types.ts';
import {
	LEGEND_HEIGHT,
	axisWidth,
	categoryHeight,
	categoryMarks,
	continuousAxis,
	continuousMarks,
	legendMarks,
	valueAxis,
	valueAxisMarks
} from '#lib/notebooks/charts/axes.ts';
import { valueText } from '#lib/notebooks/charts/format.ts';

/** Past this many points a series draws no dots (they still take hover). */
const DOTS_UP_TO = 60;

export const line: ChartTypeDef = {
	id: 'line',
	label: 'Line',
	groupBy: 'label',
	inputs: [
		{ key: 'label', label: 'Along', accepts: ['date', 'number', 'text', 'status'] },
		{
			key: 'values',
			label: 'Values',
			accepts: ['number', 'currency'],
			many: true,
			optionalWith: ['count']
		}
	],
	build(data, box, theme) {
		const series = (data.inputs.values as Column[] | undefined) ?? [];
		const labelCol = data.inputs.label as Column;
		const continuous = ['date', 'number', 'currency'].includes(labelCol.type);
		let recs: ChartRecord[] = data.records;
		if (continuous)
			recs = [...recs].sort((a, b) => Number(a.values.label) - Number(b.values.label));
		const vals = recs.map((r) => (r.values.values as (number | null)[] | undefined) ?? []);
		const numbers = vals.flat().filter((v): v is number => typeof v === 'number');
		const axis = valueAxis(numbers, series[0], true);
		const legend = series.length >= 2;
		const top = (legend ? LEGEND_HEIGHT : 0) + 10;
		const left = axisWidth(axis.labels);
		const right = box.width - 12;
		const labels = recs.map((r) => r.label);
		const step = (right - left) / Math.max(1, recs.length);

		const marks: Mark[] = [];
		let xs: number[];
		let bottom: number;
		if (continuous) {
			bottom = box.height - 22;
			const xa = continuousAxis(
				recs.map((r) => Number(r.values.label)),
				labelCol,
				[left + 10, right]
			);
			xs = recs.map((r) => xa.scale(Number(r.values.label)));
			marks.push(...continuousMarks(xa, { left, top, right, bottom }, theme));
		} else {
			bottom = box.height - categoryHeight(labels, step);
			xs = recs.map((_, i) => left + step * (i + 0.5));
			marks.push(...categoryMarks(labels, xs, step, { left, top, right, bottom }, theme));
		}
		axis.scale.range([bottom, top]);
		marks.unshift(...valueAxisMarks(axis, { left, top, right, bottom }, theme));

		const tips: string[] = [];
		series.forEach((col, j) => {
			const colour = theme.series[j % theme.series.length];
			const pts = recs.map((_, i) => ({ x: xs[i], v: vals[i][j] }));
			const d = d3line<{ x: number; v: number | null }>()
				.defined((p) => typeof p.v === 'number')
				.x((p) => p.x)
				.y((p) => axis.scale(p.v as number))(pts);
			if (d) marks.push({ kind: 'path', d, stroke: colour, strokeWidth: 2 });
			const dots = recs.length <= DOTS_UP_TO;
			pts.forEach((p, i) => {
				if (typeof p.v !== 'number') return;
				tips.push(`${recs[i].label} · ${col.name}: ${valueText(col, p.v)}`);
				marks.push({
					kind: 'circle',
					cx: p.x,
					cy: axis.scale(p.v),
					r: dots ? 4 : 5,
					fill: colour,
					opacity: dots ? undefined : 0,
					stroke: dots ? theme.background : undefined,
					tip: tips.length - 1
				});
			});
		});
		if (legend) {
			const entries = series.map((c, j) => ({ label: c.name, colour: theme.series[j] }));
			marks.push(...legendMarks(entries, box, theme));
		}
		return { width: box.width, height: box.height, marks, tips };
	}
};
