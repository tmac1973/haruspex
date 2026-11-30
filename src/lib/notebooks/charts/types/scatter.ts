/** Points by two numbers (x may be a date), optionally coloured by a label. */
import { scaleSqrt } from 'd3-scale';
import { max } from 'd3-array';
import type { Column } from '#lib/notebooks/columns.ts';
import type {
	Box,
	ChartData,
	ChartRecord,
	ChartInput,
	ChartTheme,
	ChartTypeDef,
	Mark,
	Scene
} from '#lib/notebooks/charts/types.ts';
import {
	LEGEND_HEIGHT,
	axisWidth,
	continuousAxis,
	continuousMarks,
	legendMarks,
	valueAxis,
	valueAxisMarks
} from '#lib/notebooks/charts/axes.ts';
import { valueText } from '#lib/notebooks/charts/format.ts';

/**
 * Colours a scatter can tell apart: with every pair of points side by side,
 * only the first three palette slots stay distinct, so the rest are "Other".
 */
export const POINT_COLOURS = 3;

/** Past this many points, dots shrink and lose their rings. */
const DENSE = 200;

const X: ChartInput = { key: 'x', label: 'X', accepts: ['number', 'currency', 'date'] };
const Y: ChartInput = { key: 'y', label: 'Y', accepts: ['number', 'currency'] };
const COLOUR: ChartInput = {
	key: 'colour',
	label: 'Colour by',
	accepts: ['text', 'status'],
	optional: true
};

/** The colour-by values in first-seen order. */
function colourGroups(data: ChartData): string[] {
	const groups: string[] = [];
	if (!data.inputs.colour) return groups;
	for (const r of data.records) {
		const g = String(r.values.colour ?? '');
		if (!groups.includes(g)) groups.push(g);
	}
	return groups;
}

function tipOf(data: ChartData, r: ChartRecord): string {
	const { x, y, size, colour } = data.inputs as Record<string, Column | undefined>;
	const parts: string[] = [];
	if (x) parts.push(`${x.name}: ${valueText(x, Number(r.values.x))}`);
	if (y) parts.push(`${y.name}: ${valueText(y, Number(r.values.y))}`);
	if (size) parts.push(`${size.name}: ${valueText(size, Number(r.values.size))}`);
	if (colour && r.values.colour !== undefined) parts.push(String(r.values.colour));
	return parts.join(' · ');
}

function pointLegend(groups: string[], box: Box, theme: ChartTheme): Mark[] {
	if (groups.length === 0) return [];
	const entries = groups
		.slice(0, POINT_COLOURS)
		.map((g, i) => ({ label: g, colour: theme.series[i] }));
	if (groups.length > POINT_COLOURS) entries.push({ label: 'Other', colour: theme.muted });
	return legendMarks(entries, box, theme);
}

/** Draws scatter and bubble; `size` makes it a bubble chart. */
export function buildPoints(data: ChartData, box: Box, theme: ChartTheme, size: boolean): Scene {
	const recs = data.records;
	const groups = colourGroups(data);
	const colourOf = (r: ChartRecord) => {
		if (!data.inputs.colour) return theme.series[0];
		const i = groups.indexOf(String(r.values.colour ?? ''));
		return i >= 0 && i < POINT_COLOURS ? theme.series[i] : theme.muted;
	};

	const axis = valueAxis(
		recs.map((r) => Number(r.values.y)),
		data.inputs.y as Column,
		false
	);
	const top = (groups.length > 0 ? LEGEND_HEIGHT : 0) + 12;
	const left = axisWidth(axis.labels);
	const right = box.width - 14;
	const bottom = box.height - 22;
	const frame = { left, top, right, bottom };
	// Keep the largest mark inside the plot.
	const pad = size ? 24 : 6;
	axis.scale.range([bottom - pad, top + pad]);
	const xa = continuousAxis(
		recs.map((r) => Number(r.values.x)),
		data.inputs.x as Column,
		[left + pad, right - pad]
	);
	const marks: Mark[] = [
		...valueAxisMarks(axis, frame, theme),
		...continuousMarks(xa, frame, theme)
	];

	const radius = scaleSqrt()
		.domain([0, max(recs, (r) => Number(r.values.size)) ?? 1])
		.range([3, 24]);
	// A crowd of dots reads better small and without rings.
	const dense = !size && recs.length > DENSE;
	const points = recs.map((r) => ({
		r,
		rad: size ? radius(Number(r.values.size)) : dense ? 2.5 : 4
	}));
	// Big bubbles first, so small ones stay on top and reachable.
	if (size) points.sort((a, b) => b.rad - a.rad);

	const tips: string[] = [];
	for (const { r, rad } of points) {
		tips.push(tipOf(data, r));
		marks.push({
			kind: 'circle',
			cx: xa.scale(Number(r.values.x)),
			cy: axis.scale(Number(r.values.y)),
			r: rad,
			fill: colourOf(r),
			opacity: size ? 0.75 : undefined,
			stroke: dense ? undefined : theme.background,
			tip: tips.length - 1
		});
	}
	marks.push(...pointLegend(groups, box, theme));
	return { width: box.width, height: box.height, marks, tips };
}

export const scatter: ChartTypeDef = {
	id: 'scatter',
	label: 'Scatter',
	groupBy: null,
	inputs: [X, Y, COLOUR],
	build: (data, box, theme) => buildPoints(data, box, theme, false)
};
