/**
 * What a chart is, apart from how it looks. A chart type is one module (see
 * `registry.ts`): it names its inputs and the column types each accepts, and
 * turns `ChartData` into a `Scene`. Everything that shows a chart — the card,
 * the phone page, exports and the agent tool — goes through these types, so a
 * new chart type needs no change anywhere else.
 */
import type { Column, ColumnType } from '#lib/notebooks/columns.ts';
import type { Summary } from '#lib/notebooks/charts/summary.ts';

export interface ChartInput {
	/** Key in `ChartSpec.inputs`, e.g. `label`, `values`, `x`, `size`. */
	key: string;
	/** Settings label, e.g. "Values". */
	label: string;
	/** Column types this input takes. */
	accepts: ColumnType[];
	/** Takes several columns (up to `MAX_SERIES`), one series each. */
	many?: boolean;
	/** May be left unset. */
	optional?: boolean;
	/** Optional when grouping is on with one of these summaries. */
	optionalWith?: Summary[];
	/** Rows whose value is below zero, or not above zero, are skipped. */
	min?: 'nonnegative' | 'positive';
}

/** A value in a record: a number (dates as epoch ms), text, or one per series. */
export type RecordValue = number | string | (number | null)[];

export interface ChartRecord {
	/** Stable key: the row id, or the group key. */
	key: string;
	/** The label input's text, formatted. Empty without a label input. */
	label: string;
	/** Input key → value. A `many` input holds one entry per series. */
	values: Record<string, RecordValue>;
}

export interface ChartData {
	/** Input key → the column(s) it reads; unset inputs are absent. */
	inputs: Record<string, Column | Column[]>;
	records: ChartRecord[];
	grouped: boolean;
	summary: Summary;
}

export type Problem =
	'no-table' | 'table-deleted' | 'missing-column' | 'needs-input' | 'no-rows' | 'unknown-type';

interface MarkBase {
	/** Index into `Scene.tips`. */
	tip?: number;
}

export type Mark =
	| (MarkBase & {
			kind: 'rect';
			x: number;
			y: number;
			width: number;
			height: number;
			fill: string;
	  })
	| (MarkBase & {
			kind: 'circle';
			cx: number;
			cy: number;
			r: number;
			fill: string;
			opacity?: number;
			stroke?: string;
	  })
	| (MarkBase & {
			kind: 'path';
			d: string;
			/** Where the path's origin goes (d3 arcs are drawn about 0,0). */
			at?: { x: number; y: number };
			fill?: string;
			stroke?: string;
			strokeWidth?: number;
	  })
	| (MarkBase & {
			kind: 'line';
			x1: number;
			y1: number;
			x2: number;
			y2: number;
			stroke: string;
			strokeWidth?: number;
			dash?: string;
	  })
	| (MarkBase & {
			kind: 'text';
			x: number;
			y: number;
			text: string;
			fill: string;
			size?: number;
			anchor?: 'start' | 'middle' | 'end';
			/** Degrees, about (x, y). */
			rotate?: number;
			weight?: 'normal' | 'bold';
	  });

/** What a chart draws: plain data, with literal colours. */
export interface Scene {
	width: number;
	height: number;
	marks: Mark[];
	tips: string[];
}

export interface ChartTheme {
	/** Eight categorical colours. */
	series: string[];
	text: string;
	muted: string;
	grid: string;
	background: string;
}

export interface Box {
	width: number;
	height: number;
}

export interface ChartTypeDef {
	id: string;
	/** Settings label, e.g. "Bar". */
	label: string;
	inputs: ChartInput[];
	/** The input whose values form groups, or null when the type never groups. */
	groupBy: string | null;
	build(data: ChartData, box: Box, theme: ChartTheme): Scene;
}

/** Most series (value columns) one chart takes. */
export const MAX_SERIES = 8;
