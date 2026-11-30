/**
 * The promise of the chart registry: a new chart type is one module and one
 * line in the list. Nothing else (the settings, the agent tool, drawing,
 * exports) needs to know about it.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { render, screen } from '@testing-library/svelte';

vi.mock('#lib/notebooks/charts/png.ts', () => ({
	svgToPng: vi.fn(async () => 'data:image/png;base64,RE9U')
}));

import { chartTypes } from './registry';
import { buildChart } from './model';
import { LIGHT_THEME } from './theme';
import { emptySpec } from './spec';
import type { ChartTypeDef } from './types';
import { chartArgSchema } from '#lib/agent/tools/_notebookChart.ts';
import { chartImages } from '#lib/notebooks/chartExport.ts';
import ChartSettings from '#lib/components/notebooks/cards/ChartSettings.svelte';
import type { NotebookCard, NotebookDetail } from '#lib/notebooks/api.ts';

/** A made-up type: one dot per row, at its value. */
const dots: ChartTypeDef = {
	id: 'dots',
	label: 'Dots',
	groupBy: null,
	inputs: [{ key: 'at', label: 'Position', accepts: ['number'] }],
	build: (data, box, theme) => ({
		width: box.width,
		height: box.height,
		tips: data.records.map((r) => `at ${String(r.values.at)}`),
		marks: data.records.map((r, i) => ({
			kind: 'circle',
			cx: Number(r.values.at),
			cy: 10,
			r: 3,
			fill: theme.series[0],
			tip: i
		}))
	})
};

const table = {
	id: 't',
	kind: 'table',
	title: 'T',
	deleted_at: null,
	row_count: 2,
	rows: [
		{ id: 'a', position: 0, cells: '{"n":5}' },
		{ id: 'b', position: 1, cells: '{"n":9}' }
	],
	meta: JSON.stringify({ columns: [{ id: 'n', name: 'N', type: 'number' }] })
} as unknown as NotebookCard;
const spec = { ...emptySpec(), table: 't', type: 'dots', inputs: { at: 'n' } };

beforeEach(() => chartTypes().push(dots));
afterEach(() => {
	const list = chartTypes();
	list.splice(list.indexOf(dots), 1);
});

describe('a new chart type', () => {
	it('is drawn', () => {
		const r = buildChart(table, table.rows, spec, { width: 100, height: 20 }, LIGHT_THEME);
		expect(r.problem).toBeNull();
		expect(r.scene?.tips).toEqual(['at 5', 'at 9']);
	});

	it('is offered in the settings, with its inputs', () => {
		const onchange = vi.fn();
		render(ChartSettings, { spec, tables: [table], onchange });
		const types = [...(screen.getByLabelText('Type') as HTMLSelectElement).options];
		expect(types.map((o) => o.text)).toContain('Dots');
		expect(screen.getByLabelText('Position')).toBeTruthy();
	});

	it('is offered to agents', () => {
		const props = chartArgSchema().properties as Record<string, Record<string, unknown>>;
		expect(props.type.enum).toContain('dots');
		expect(JSON.stringify(props.inputs)).toContain('"at"');
	});

	it('is exported as a picture', async () => {
		const chart = {
			id: 'c',
			kind: 'chart',
			title: 'Dots',
			deleted_at: null,
			meta: JSON.stringify(spec)
		};
		const detail = { notebook: { id: 'n', title: 'N', tags: [] }, cards: [table, chart] };
		const images = await chartImages(detail as unknown as NotebookDetail, (c) => c.rows);
		expect(images.get('c')).toMatchObject({ name: 'Dots.png', mime: 'image/png' });
	});
});
