import { describe, it, expect } from 'vitest';
import { chartRecords } from './data';
import { emptySpec, type ChartSpec } from './spec';
import type { ChartTypeDef } from './types';
import type { Column } from '#lib/notebooks/columns.ts';
import type { NotebookRow } from '#lib/notebooks/api.ts';
import { localDate } from './dates';

const barLike: ChartTypeDef = {
	id: 'bar',
	label: 'Bar',
	groupBy: 'label',
	inputs: [
		{ key: 'label', label: 'Label', accepts: ['text', 'status', 'date', 'checkbox'] },
		{
			key: 'values',
			label: 'Values',
			accepts: ['number', 'currency'],
			many: true,
			optionalWith: ['count']
		}
	],
	build: () => ({ width: 0, height: 0, marks: [], tips: [] })
};

const bubbleLike: ChartTypeDef = {
	id: 'bubble',
	label: 'Bubble',
	groupBy: null,
	inputs: [
		{ key: 'x', label: 'X', accepts: ['number', 'currency', 'date'] },
		{ key: 'y', label: 'Y', accepts: ['number', 'currency'] },
		{ key: 'size', label: 'Size', accepts: ['number', 'currency'], min: 'positive' },
		{ key: 'colour', label: 'Colour', accepts: ['text', 'status'], optional: true }
	],
	build: () => ({ width: 0, height: 0, marks: [], tips: [] })
};

const columns: Column[] = [
	{ id: 'name', name: 'Name', type: 'text' },
	{ id: 'st', name: 'Status', type: 'status', options: ['todo', 'doing', 'done'] },
	{ id: 'day', name: 'Day', type: 'date' },
	{ id: 'a', name: 'A', type: 'number' },
	{ id: 'b', name: 'B', type: 'currency' },
	{ id: 'c', name: 'Cat', type: 'text' }
];

let n = 0;
const row = (cells: Record<string, unknown>): NotebookRow => ({
	id: `r${n++}`,
	position: n,
	cells: JSON.stringify(cells)
});

const spec = (patch: Partial<ChartSpec>): ChartSpec => ({ ...emptySpec(), table: 't', ...patch });

describe('chartRecords', () => {
	it('skips and counts a value that is not a number', () => {
		const r = chartRecords(
			columns,
			[row({ name: 'x', a: 1 }), row({ name: 'y', a: 'abc' }), row({ name: 'z', a: 3 })],
			spec({ inputs: { label: 'name', values: ['a'] } }),
			barLike
		);
		expect(r.problem).toBeNull();
		expect(r.skipped).toBe(1);
		expect(r.data?.records.map((x) => x.label)).toEqual(['x', 'z']);
		expect(r.data?.records[0].values.values).toEqual([1]);
	});

	it('reports a deleted column by its last name', () => {
		const r = chartRecords(
			columns,
			[row({ name: 'x', a: 1 })],
			spec({ inputs: { label: 'name', values: ['gone'] }, names: { gone: 'Price' } }),
			barLike
		);
		expect(r.problem).toEqual({ problem: 'missing-column', name: 'Price' });
		expect(r.data).toBeNull();
	});

	it('asks for an input that was never set', () => {
		const r = chartRecords(columns, [row({ a: 1 })], spec({ inputs: { values: ['a'] } }), barLike);
		expect(r.problem).toEqual({ problem: 'needs-input', name: 'Label' });
	});

	it('says when no row fits', () => {
		const r = chartRecords(
			columns,
			[row({ name: 'x', a: 'n/a' })],
			spec({ inputs: { label: 'name', values: ['a'] } }),
			barLike
		);
		expect(r.problem).toEqual({ problem: 'no-rows' });
		expect(r.skipped).toBe(1);
	});

	it('keeps a row with one blank series as null', () => {
		const r = chartRecords(
			columns,
			[row({ name: 'x', a: 1 }), row({ name: 'y', a: 2, b: 5 })],
			spec({ inputs: { label: 'name', values: ['a', 'b'] } }),
			barLike
		);
		expect(r.skipped).toBe(0);
		expect(r.data?.records.map((x) => x.values.values)).toEqual([
			[1, null],
			[2, 5]
		]);
	});

	it('counts rows per status in option order, ignoring values', () => {
		const r = chartRecords(
			columns,
			[
				row({ st: 'done', a: 'junk' }),
				row({ st: 'todo' }),
				row({ st: 'done' }),
				row({ st: 'weird' }),
				row({ st: 'doing' })
			],
			spec({
				inputs: { label: 'st', values: ['a'] },
				group: { on: true, summary: 'count', dates: 'month' }
			}),
			barLike
		);
		expect(r.skipped).toBe(0);
		expect(r.data?.grouped).toBe(true);
		expect(r.data?.records.map((x) => [x.label, x.values.values])).toEqual([
			['todo', [1]],
			['doing', [1]],
			['done', [2]],
			['weird', [1]]
		]);
		expect((r.data?.inputs.values as Column[])[0].name).toBe('Count');
	});

	it('needs no values column when counting', () => {
		const r = chartRecords(
			columns,
			[row({ st: 'done' })],
			spec({ inputs: { label: 'st' }, group: { on: true, summary: 'count', dates: 'month' } }),
			barLike
		);
		expect(r.problem).toBeNull();
		expect(r.data?.records[0].values.values).toEqual([1]);
	});

	it('sums daily rows by month, in date order', () => {
		const r = chartRecords(
			columns,
			[
				row({ day: '2026-11-03', a: 5 }),
				row({ day: '2026-10-30', a: 1 }),
				row({ day: '2026-11-20', a: 7 }),
				row({ day: '2026-10-01', a: 2 })
			],
			spec({
				inputs: { label: 'day', values: ['a'] },
				group: { on: true, summary: 'sum', dates: 'month' }
			}),
			barLike
		);
		const recs = r.data?.records ?? [];
		expect(recs.map((x) => x.key)).toEqual(['2026-10', '2026-11']);
		expect(recs.map((x) => x.values.values)).toEqual([[3], [12]]);
		expect(recs[1].values.label).toBe(localDate('2026-11-01').getTime());
	});

	it('averages each series apart, leaving out blanks', () => {
		const r = chartRecords(
			columns,
			[row({ name: 'x', a: 2, b: 10 }), row({ name: 'x', a: 4 }), row({ name: 'y', b: 1 })],
			spec({
				inputs: { label: 'name', values: ['a', 'b'] },
				group: { on: true, summary: 'average', dates: 'month' }
			}),
			barLike
		);
		expect(r.data?.records.map((x) => [x.label, x.values.values])).toEqual([
			['x', [3, 10]],
			['y', [null, 1]]
		]);
	});

	it('stores dates as epoch ms', () => {
		const r = chartRecords(
			columns,
			[row({ day: '2026-11-29', a: 1, b: 2 })],
			spec({ type: 'bubble', inputs: { x: 'day', y: 'a', size: 'b' } }),
			bubbleLike
		);
		expect(r.data?.records[0].values.x).toBe(localDate('2026-11-29').getTime());
	});

	it('skips and counts a size that is not above zero', () => {
		const r = chartRecords(
			columns,
			[row({ a: 1, b: 0, day: '2026-01-01' }), row({ a: 1, b: 2, day: '2026-01-01' })],
			spec({ inputs: { x: 'a', y: 'a', size: 'b' } }),
			bubbleLike
		);
		expect(r.skipped).toBe(1);
		expect(r.data?.records).toHaveLength(1);
	});

	it('treats an optional input whose column is gone as unset', () => {
		const r = chartRecords(
			columns,
			[row({ a: 1, b: 2 })],
			spec({ inputs: { x: 'a', y: 'a', size: 'b', colour: 'gone' } }),
			bubbleLike
		);
		expect(r.problem).toBeNull();
		expect(r.data?.inputs.colour).toBeUndefined();
	});

	it('does not group a type that never groups', () => {
		const r = chartRecords(
			columns,
			[row({ a: 1, b: 2 }), row({ a: 1, b: 2 })],
			spec({
				inputs: { x: 'a', y: 'a', size: 'b' },
				group: { on: true, summary: 'sum', dates: 'month' }
			}),
			bubbleLike
		);
		expect(r.data?.grouped).toBe(false);
		expect(r.data?.records).toHaveLength(2);
	});

	it('reads checkboxes as Yes and No', () => {
		const cols: Column[] = [...columns, { id: 'ok', name: 'OK', type: 'checkbox' }];
		const r = chartRecords(
			cols,
			[row({ ok: true }), row({}), row({ ok: false })],
			spec({ inputs: { label: 'ok' }, group: { on: true, summary: 'count', dates: 'month' } }),
			barLike
		);
		expect(r.data?.records.map((x) => [x.label, x.values.values])).toEqual([
			['Yes', [1]],
			['No', [2]]
		]);
	});
});
