/** Bars per label, side by side for several value columns. */
import type { Column } from '#lib/notebooks/columns.ts';
import type { ChartTypeDef, Mark } from '#lib/notebooks/charts/types.ts';
import {
	BAR_MAX,
	GAP,
	LEGEND_HEIGHT,
	axisWidth,
	barPath,
	categoryHeight,
	categoryMarks,
	legendMarks,
	valueAxis,
	valueAxisMarks
} from '#lib/notebooks/charts/axes.ts';
import { valueText } from '#lib/notebooks/charts/format.ts';

export const bar: ChartTypeDef = {
	id: 'bar',
	label: 'Bar',
	groupBy: 'label',
	inputs: [
		{ key: 'label', label: 'Labels', accepts: ['text', 'status', 'date', 'checkbox'] },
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
		const recs = data.records;
		const vals = recs.map((r) => (r.values.values as (number | null)[] | undefined) ?? []);
		const numbers = vals.flat().filter((v): v is number => typeof v === 'number');
		const axis = valueAxis(numbers, series[0], true);
		const legend = series.length >= 2;
		const top = (legend ? LEGEND_HEIGHT : 0) + 10;
		const left = axisWidth(axis.labels);
		const width = Math.max(10, box.width - left - 8);
		const step = width / Math.max(1, recs.length);
		const labels = recs.map((r) => r.label);
		const bottom = box.height - categoryHeight(labels, step);
		const frame = { left, top, right: left + width, bottom };
		axis.scale.range([bottom, top]);

		const marks: Mark[] = [...valueAxisMarks(axis, frame, theme)];
		const tips: string[] = [];
		const k = Math.max(1, series.length);
		const barW = Math.max(1, Math.min(BAR_MAX, (step * 0.8 - (k - 1) * GAP) / k));
		const groupW = barW * k + GAP * (k - 1);
		const base = axis.scale(0);
		const centres = recs.map((_, i) => left + step * (i + 0.5));
		recs.forEach((r, i) => {
			const x0 = centres[i] - groupW / 2;
			series.forEach((col, j) => {
				const v = vals[i][j];
				if (typeof v !== 'number') return;
				tips.push(`${r.label} · ${col.name}: ${valueText(col, v)}`);
				marks.push({
					kind: 'path',
					d: barPath(x0 + j * (barW + GAP), base, axis.scale(v), barW),
					fill: theme.series[j % theme.series.length],
					tip: tips.length - 1
				});
			});
		});
		marks.push(...categoryMarks(labels, centres, step, frame, theme));
		if (legend) {
			const entries = series.map((c, j) => ({ label: c.name, colour: theme.series[j] }));
			marks.push(...legendMarks(entries, box, theme));
		}
		return { width: box.width, height: box.height, marks, tips };
	}
};
