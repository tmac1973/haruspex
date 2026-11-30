import { describe, it, expect } from 'vitest';
import { buildChart } from './model';
import { emptySpec, type ChartSpec } from './spec';
import { LIGHT_THEME } from './theme';
import type { NotebookCard, NotebookRow } from '#lib/notebooks/api.ts';
import type { Scene } from './types';

const columns = [
	{ id: 'name', name: 'Name', type: 'text' },
	{ id: 'st', name: 'Status', type: 'status', options: ['todo', 'doing', 'done'] },
	{ id: 'a', name: 'Spend', type: 'currency', currency: 'USD' },
	{ id: 'b', name: 'Hours', type: 'number' }
];
const table = {
	id: 't',
	kind: 'table',
	title: 'Budget',
	meta: JSON.stringify({ columns }),
	deleted_at: null
} as unknown as NotebookCard;

const rows = (list: Record<string, unknown>[]): NotebookRow[] =>
	list.map((cells, i) => ({ id: `r${i}`, position: i, cells: JSON.stringify(cells) }));

const three = rows([
	{ name: 'Rent', st: 'done', a: 900, b: 2 },
	{ name: 'Food', st: 'todo', a: 300, b: 5 },
	{ name: 'Fun', st: 'done', a: 100, b: 9 }
]);

const spec = (patch: Partial<ChartSpec>): ChartSpec => ({ ...emptySpec(), table: 't', ...patch });
const box = { width: 600, height: 280 };
const count = (s: Scene | null, kind: string) => s?.marks.filter((m) => m.kind === kind).length;
const tipped = (s: Scene | null) => s?.marks.filter((m) => m.tip !== undefined) ?? [];

describe('buildChart', () => {
	it('draws one bar per row and series', () => {
		const r = buildChart(
			table,
			three,
			spec({ inputs: { label: 'name', values: ['a', 'b'] } }),
			box,
			LIGHT_THEME
		);
		expect(r.problem).toBeNull();
		expect(tipped(r.scene)).toHaveLength(6);
		expect(r.scene?.tips[0]).toBe('Rent · Spend: $900.00');
		expect(r.svg).toContain('<svg');
	});

	it('draws a line path per series and a dot per point', () => {
		const r = buildChart(
			table,
			three,
			spec({ type: 'line', inputs: { label: 'name', values: ['a'] } }),
			box,
			LIGHT_THEME
		);
		const paths = r.scene?.marks.filter((m) => m.kind === 'path' && m.stroke);
		expect(paths).toHaveLength(1);
		expect(count(r.scene, 'circle')).toBe(3);
	});

	it('draws a slice per group and folds past eight into Other', () => {
		const r = buildChart(
			table,
			three,
			spec({
				type: 'pie',
				inputs: { label: 'st' },
				group: { on: true, summary: 'count', dates: 'month' }
			}),
			box,
			LIGHT_THEME
		);
		expect(r.scene?.tips).toEqual(['todo · Count: 1 (33%)', 'done · Count: 2 (67%)']);

		const many = rows(Array.from({ length: 10 }, (_, i) => ({ name: `n${i}`, a: i + 1 })));
		const p = buildChart(
			table,
			many,
			spec({ type: 'pie', inputs: { label: 'name', value: 'a' } }),
			box,
			LIGHT_THEME
		);
		expect(p.scene?.tips).toHaveLength(8);
		expect(p.scene?.tips[7]).toMatch(/^Other · Spend: \$6\.00/);
	});

	it('grows bubbles with their size', () => {
		const r = buildChart(
			table,
			three,
			spec({ type: 'bubble', inputs: { x: 'b', y: 'a', size: 'b' } }),
			box,
			LIGHT_THEME
		);
		const radii = (r.scene?.marks ?? [])
			.filter((m) => m.kind === 'circle' && m.tip !== undefined)
			.map((m) => (m.kind === 'circle' ? m.r : 0));
		// Drawn largest first.
		expect(radii).toEqual([...radii].sort((a, b) => b - a));
		expect(radii[0]).toBeGreaterThan(radii[2]);
	});

	it('colours scatter points by a label, past three as Other', () => {
		const r = buildChart(
			table,
			rows([
				{ name: 'a', a: 1, b: 1 },
				{ name: 'b', a: 2, b: 2 },
				{ name: 'c', a: 3, b: 3 },
				{ name: 'd', a: 4, b: 4 }
			]),
			spec({ type: 'scatter', inputs: { x: 'b', y: 'a', colour: 'name' } }),
			box,
			LIGHT_THEME
		);
		const fills = (r.scene?.marks ?? [])
			.filter((m) => m.kind === 'circle' && m.tip !== undefined)
			.map((m) => (m.kind === 'circle' ? m.fill : ''));
		expect(fills).toEqual([...LIGHT_THEME.series.slice(0, 3), LIGHT_THEME.muted]);
		expect(r.scene?.tips[0]).toBe('Hours: 1 · Spend: $1.00 · a');
	});

	it('says what stops it', () => {
		const s = spec({ inputs: { label: 'name', values: ['a'] }, tableTitle: 'Budget' });
		expect(buildChart(null, [], { ...s, table: '' }, box, LIGHT_THEME).problem).toEqual({
			problem: 'no-table'
		});
		expect(buildChart(null, [], s, box, LIGHT_THEME).problem).toEqual({
			problem: 'table-deleted',
			name: 'Budget'
		});
		expect(buildChart(table, three, { ...s, type: 'radar' }, box, LIGHT_THEME).problem).toEqual({
			problem: 'unknown-type'
		});
		const gone = buildChart(
			table,
			three,
			{ ...s, inputs: { label: 'name', values: ['zz'] }, names: { zz: 'Cost' } },
			box,
			LIGHT_THEME
		);
		expect(gone).toMatchObject({ svg: null, problem: { problem: 'missing-column', name: 'Cost' } });
	});

	it('draws 5,000 scatter points quickly', () => {
		const big = rows(
			Array.from({ length: 5000 }, (_, i) => ({ a: (i * 7919) % 1000, b: (i * 104729) % 977 }))
		);
		const t0 = performance.now();
		const r = buildChart(
			table,
			big,
			spec({ type: 'scatter', inputs: { x: 'b', y: 'a' } }),
			box,
			LIGHT_THEME
		);
		// Loose on purpose: shared CI runners are slow and noisy. This catches
		// work that grows with the square of the rows, not a few ms.
		expect(performance.now() - t0).toBeLessThan(2000);
		expect(r.scene?.tips).toHaveLength(5000);
	});
});
