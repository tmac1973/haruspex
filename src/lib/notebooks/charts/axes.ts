/**
 * Pieces every chart type shares: a value axis with its grid, category and
 * continuous x axes, the legend row and the rounded bar shape. They only
 * compute positions; colours come from the theme.
 */
import { extent } from 'd3-array';
import { scaleLinear, scaleTime, type ScaleLinear, type ScaleTime } from 'd3-scale';
import type { Column } from '#lib/notebooks/columns.ts';
import type { Box, ChartTheme, Mark } from '#lib/notebooks/charts/types.ts';
import { clip, dateTick, textWidth, tickText } from '#lib/notebooks/charts/format.ts';

export const FONT_SIZE = 11;
/** Widest a bar gets; the rest of its slot stays empty. */
export const BAR_MAX = 24;
/** The surface gap between touching marks. */
export const GAP = 2;

/** The plot area inside the box. */
export interface Frame {
	left: number;
	top: number;
	right: number;
	bottom: number;
}

export interface ValueAxis {
	scale: ScaleLinear<number, number>;
	ticks: number[];
	labels: string[];
}

/** A nice linear value axis over `values`; `zero` keeps 0 in range. */
export function valueAxis(values: number[], column: Column | undefined, zero: boolean): ValueAxis {
	let [lo, hi] = extent(values) as [number | undefined, number | undefined];
	lo ??= 0;
	hi ??= 1;
	if (zero) {
		lo = Math.min(0, lo);
		hi = Math.max(0, hi);
	}
	if (lo === hi) {
		lo -= lo === 0 ? 0 : Math.abs(lo) * 0.1;
		hi += hi === 0 ? 1 : Math.abs(hi) * 0.1;
	}
	const scale = scaleLinear().domain([lo, hi]).nice(5);
	let ticks = scale.ticks(5);
	// Whole numbers (counts) get whole ticks: no "0.5 rows".
	if (values.every(Number.isInteger)) {
		const whole = ticks.filter(Number.isInteger);
		ticks = whole.length >= 2 ? whole : scale.domain();
	}
	const top = Math.max(Math.abs(scale.domain()[0]), Math.abs(scale.domain()[1]));
	return { scale, ticks, labels: ticks.map((t) => tickText(column, t, top)) };
}

/** The left margin a value axis needs. */
export function axisWidth(labels: string[]): number {
	return Math.ceil(Math.max(0, ...labels.map((l) => textWidth(l, FONT_SIZE)))) + 10;
}

/** Horizontal grid lines and their labels, on the left. */
export function valueAxisMarks(axis: ValueAxis, frame: Frame, theme: ChartTheme): Mark[] {
	const marks: Mark[] = [];
	axis.ticks.forEach((t, i) => {
		const y = axis.scale(t);
		marks.push({
			kind: 'line',
			x1: frame.left,
			x2: frame.right,
			y1: y,
			y2: y,
			stroke: t === 0 ? theme.muted : theme.grid,
			strokeWidth: 1
		});
		marks.push({
			kind: 'text',
			x: frame.left - 6,
			y: y + 4,
			text: axis.labels[i],
			fill: theme.muted,
			size: FONT_SIZE,
			anchor: 'end'
		});
	});
	return marks;
}

/** Whether category labels must turn to fit `step` px each. */
function turned(labels: string[], step: number): boolean {
	const widest = Math.max(0, ...labels.map((l) => textWidth(clip(l), FONT_SIZE)));
	return widest > step - 4;
}

/** The bottom margin category labels need at `step` px apart. */
export function categoryHeight(labels: string[], step: number): number {
	if (!turned(labels, step)) return 22;
	const widest = Math.max(0, ...labels.map((l) => textWidth(clip(l), FONT_SIZE)));
	return Math.min(90, Math.ceil(widest * 0.71) + 18);
}

/** Category labels under the plot, turned 45° when they would overlap. */
export function categoryMarks(
	labels: string[],
	centres: number[],
	step: number,
	frame: Frame,
	theme: ChartTheme
): Mark[] {
	const turn = turned(labels, step);
	// Turned labels need ~13 px each; past that, show every k-th.
	const every = turn ? Math.max(1, Math.ceil(13 / Math.max(step, 0.01))) : 1;
	const marks: Mark[] = [];
	labels.forEach((l, i) => {
		if (i % every !== 0) return;
		const x = centres[i];
		const y = frame.bottom + 14;
		marks.push({
			kind: 'text',
			x,
			y,
			text: clip(l),
			fill: theme.muted,
			size: FONT_SIZE,
			anchor: turn ? 'end' : 'middle',
			rotate: turn ? -45 : undefined
		});
	});
	return marks;
}

export type XScale = ScaleLinear<number, number> | ScaleTime<number, number>;

export interface ContinuousAxis {
	scale: XScale;
	ticks: number[];
	labels: string[];
}

/** A continuous x axis over numbers or dates (epoch ms). */
export function continuousAxis(
	values: number[],
	column: Column | undefined,
	range: [number, number]
): ContinuousAxis {
	let [lo, hi] = extent(values) as [number | undefined, number | undefined];
	lo ??= 0;
	hi ??= 1;
	if (column?.type === 'date') {
		if (lo === hi) {
			lo -= 86_400_000;
			hi += 86_400_000;
		}
		const scale = scaleTime()
			.domain([new Date(lo), new Date(hi)])
			.range(range);
		const ticks = scale.ticks(5).map((d) => d.getTime());
		const span = hi - lo;
		return { scale, ticks, labels: ticks.map((t) => dateTick(t, span)) };
	}
	if (lo === hi) {
		lo -= 1;
		hi += 1;
	}
	const scale = scaleLinear().domain([lo, hi]).nice(5).range(range);
	const ticks = scale.ticks(5);
	const top = Math.max(Math.abs(lo), Math.abs(hi));
	return { scale, ticks, labels: ticks.map((t) => tickText(column, t, top)) };
}

/** Tick labels under the plot for a continuous axis, and its base line. */
export function continuousMarks(axis: ContinuousAxis, frame: Frame, theme: ChartTheme): Mark[] {
	const marks: Mark[] = [
		{
			kind: 'line',
			x1: frame.left,
			x2: frame.right,
			y1: frame.bottom,
			y2: frame.bottom,
			stroke: theme.grid
		}
	];
	axis.ticks.forEach((t, i) => {
		marks.push({
			kind: 'text',
			x: axis.scale(t),
			y: frame.bottom + 14,
			text: axis.labels[i],
			fill: theme.muted,
			size: FONT_SIZE,
			anchor: 'middle'
		});
	});
	return marks;
}

export interface LegendEntry {
	label: string;
	colour: string;
}

export const LEGEND_HEIGHT = 22;

/** A legend row along the top: a dot of colour beside each name. */
export function legendMarks(entries: LegendEntry[], box: Box, theme: ChartTheme): Mark[] {
	const marks: Mark[] = [];
	let x = 8;
	for (const e of entries) {
		const text = clip(e.label, 24);
		const w = 14 + textWidth(text, FONT_SIZE) + 14;
		if (x + w > box.width && x > 8) break;
		marks.push({ kind: 'circle', cx: x + 5, cy: 11, r: 5, fill: e.colour });
		marks.push({ kind: 'text', x: x + 14, y: 15, text, fill: theme.text, size: FONT_SIZE });
		x += w;
	}
	return marks;
}

/**
 * A bar from `base` to `end` (y), `width` wide at `x`, its data end rounded
 * 4 px and its base square.
 */
export function barPath(x: number, base: number, end: number, width: number): string {
	const h = Math.abs(end - base);
	const r = Math.min(4, width / 2, h);
	const up = end < base;
	const n = (v: number) => Math.round(v * 100) / 100;
	if (r <= 0) return `M${n(x)},${n(base)}h${n(width)}V${n(end)}h${n(-width)}Z`;
	const s = up ? 1 : -1;
	return [
		`M${n(x)},${n(base)}`,
		`V${n(end + s * r)}`,
		`Q${n(x)},${n(end)} ${n(x + r)},${n(end)}`,
		`H${n(x + width - r)}`,
		`Q${n(x + width)},${n(end)} ${n(x + width)},${n(end + s * r)}`,
		`V${n(base)}Z`
	].join('');
}
