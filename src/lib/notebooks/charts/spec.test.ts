import { describe, it, expect } from 'vitest';
import { defaultSpec, emptySpec, parseSpec } from './spec';
import type { NotebookCard } from '#lib/notebooks/api.ts';

const table = (columns: unknown[], title = 'Budget'): NotebookCard => ({
	id: 't1',
	notebook_id: 'n',
	position: 0,
	kind: 'table',
	title,
	body: '',
	meta: JSON.stringify({ columns }),
	version: 1,
	source: '{}',
	created_at: 0,
	updated_at: 0,
	deleted_at: null,
	row_count: 0,
	rows: []
});

describe('parseSpec', () => {
	it('gives the defaults for empty or broken meta', () => {
		expect(parseSpec('{}')).toEqual(emptySpec());
		expect(parseSpec('not json')).toEqual(emptySpec());
	});

	it('drops fields of the wrong shape', () => {
		const s = parseSpec(
			JSON.stringify({
				table: 5,
				type: '',
				inputs: { label: 'a', values: ['b', 3], x: { y: 1 } },
				group: { on: 'yes', summary: 'total', dates: 'decade' },
				names: { a: 'A', b: 2 }
			})
		);
		expect(s.table).toBe('');
		expect(s.type).toBe('bar');
		expect(s.inputs).toEqual({ label: 'a', values: ['b'] });
		expect(s.group).toEqual({ on: false, summary: 'sum', dates: 'month' });
		expect(s.names).toEqual({ a: 'A' });
	});

	it('keeps a valid spec as it was', () => {
		const spec = {
			table: 't1',
			type: 'line',
			inputs: { label: 'd', values: ['v', 'w'] },
			group: { on: true, summary: 'median', dates: 'week' },
			names: { d: 'Day', v: 'Spend', w: 'Budget' },
			tableTitle: 'Money'
		};
		expect(parseSpec(JSON.stringify(spec))).toEqual(spec);
	});
});

describe('defaultSpec', () => {
	it('picks the first label and number columns', () => {
		const s = defaultSpec(
			table([
				{ id: 'u', name: 'Link', type: 'url' },
				{ id: 'n', name: 'Name', type: 'text' },
				{ id: 'p', name: 'Price', type: 'currency' },
				{ id: 'q', name: 'Qty', type: 'number' }
			])
		);
		expect(s).toMatchObject({
			table: 't1',
			tableTitle: 'Budget',
			type: 'bar',
			inputs: { label: 'n', values: ['p'] },
			names: { n: 'Name', p: 'Price' }
		});
		expect(s.group.on).toBe(false);
	});

	it('counts rows when there is no number column', () => {
		const s = defaultSpec(
			table([
				{ id: 'n', name: 'Name', type: 'text' },
				{ id: 's', name: 'Status', type: 'status' }
			])
		);
		expect(s.inputs).toEqual({ label: 'n' });
		expect(s.group).toMatchObject({ on: true, summary: 'count' });
	});

	it('is empty without a table', () => {
		expect(defaultSpec(null)).toEqual(emptySpec());
	});
});
