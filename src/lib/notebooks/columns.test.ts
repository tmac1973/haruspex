import { describe, it, expect } from 'vitest';
import {
	compare,
	formatCell,
	inferType,
	isValid,
	parseCell,
	total,
	columnsOf,
	type Column
} from './columns';

const col = (type: Column['type'], extra: Partial<Column> = {}): Column => ({
	id: 'c',
	name: 'C',
	type,
	...extra
});

describe('parseCell', () => {
	it('parses numbers with signs, separators and symbols', () => {
		expect(parseCell(col('number'), '1,234.5')).toBe(1234.5);
		expect(parseCell(col('currency'), '$79.99')).toBe(79.99);
		expect(parseCell(col('currency'), 'USD 12')).toBe(12);
		expect(parseCell(col('number'), '-3')).toBe(-3);
	});

	it('keeps what a number would change as text', () => {
		// The same list is in core's tests (notebooks/tests.rs).
		for (const kept of [
			'02134',
			'-007',
			'INV001',
			'SKU 12',
			'555 010 1234',
			'12345678901234567891',
			'1234,567',
			'0,123',
			'.',
			'%',
			'USD'
		]) {
			expect(parseCell(col('number'), kept), kept).toBe(kept);
			expect(parseCell(col('currency'), kept), kept).toBe(kept);
		}
	});

	it('still reads numbers and prices however they are written', () => {
		const read: [string, number][] = [
			['0', 0],
			['0.5', 0.5],
			['.5', 0.5],
			['5.', 5],
			['+5', 5],
			['-1,234,567.89', -1234567.89],
			['1 234 567', 1234567],
			['1\u202f234', 1234],
			['12%', 12],
			['12 %', 12],
			['1e-05', 0.00001],
			['1.5E3', 1500],
			['123456789012345', 123456789012345],
			['0.30000000000000004', 0.30000000000000004],
			['-$5', -5],
			['$ -5', -5],
			['5 €', 5],
			['€1 234', 1234],
			['usd 12', 12],
			['EUR12.50', 12.5],
			['USD $5', 5]
		];
		for (const [raw, n] of read) expect(parseCell(col('number'), raw), raw).toBe(n);
	});

	it('keeps what does not parse as text', () => {
		expect(parseCell(col('number'), 'about 5')).toBe('about 5');
		expect(parseCell(col('date'), 'soon')).toBe('soon');
		expect(parseCell(col('checkbox'), 'maybe')).toBe('maybe');
	});

	it('parses dates to ISO and refuses impossible ones', () => {
		expect(parseCell(col('date'), '2026-03-04')).toBe('2026-03-04');
		expect(parseCell(col('date'), '2026-02-30')).toBe('2026-02-30');
		expect(isValid(col('date'), parseCell(col('date'), '2026-02-30'))).toBe(true);
		for (const d of ['March 4, 2026', 'Wed, 4 Mar 2026', '4-Mar-2026', '3/4/2026', '2026/03/04'])
			expect(parseCell(col('date'), d), d).toBe('2026-03-04');
		expect(parseCell(col('date'), '2026-03-04 10:30')).toBe('2026-03-04');
	});

	it('does not take a year in other text for a date', () => {
		for (const t of ['room 1234', 'TBD 2026', 'March 2026', '2026'])
			expect(parseCell(col('date'), t), t).toBe(t);
	});

	it('parses checkboxes and fixes bare www links', () => {
		expect(parseCell(col('checkbox'), 'yes')).toBe(true);
		expect(parseCell(col('checkbox'), '')).toBe(false);
		expect(parseCell(col('url'), 'www.example.com')).toBe('https://www.example.com');
	});
});

describe('formatCell', () => {
	it('formats currency in the column currency', () => {
		expect(formatCell(col('currency', { currency: 'USD' }), 5)).toMatch(/5\.00/);
	});

	it('shows an invalid value as it was typed', () => {
		expect(formatCell(col('number'), 'about 5')).toBe('about 5');
		expect(isValid(col('number'), 'about 5')).toBe(false);
	});

	it('shows a ticked checkbox as a tick', () => {
		expect(formatCell(col('checkbox'), true)).toBe('✓');
		expect(formatCell(col('checkbox'), false)).toBe('');
	});
});

describe('compare and total', () => {
	it('sorts numbers numerically with blanks last', () => {
		const c = col('number');
		expect([3, '', 10, 2].sort((a, b) => compare(c, a, b))).toEqual([2, 3, 10, '']);
	});

	it('sorts status by its options order', () => {
		const c = col('status', { options: ['todo', 'doing', 'done'] });
		expect(['done', 'todo', 'doing'].sort((a, b) => compare(c, a, b))).toEqual([
			'todo',
			'doing',
			'done'
		]);
	});

	it('totals numbers and ignores text', () => {
		expect(total(col('currency'), [1.5, 'x', 2])).toBe(3.5);
		expect(total(col('text'), [1])).toBeNull();
	});
});

describe('inferType', () => {
	it('recognises each kind of column', () => {
		expect(inferType(['https://a.com', 'http://b.org'])).toBe('url');
		expect(inferType(['$5', '$7.50'])).toBe('currency');
		expect(inferType(['5', '7.5'])).toBe('number');
		expect(inferType(['2026-01-01', '2026-02-02'])).toBe('date');
		expect(inferType(['yes', 'no'])).toBe('checkbox');
		expect(inferType(['5', 'five'])).toBe('text');
		expect(inferType(['', ''])).toBe('text');
	});

	it('leaves codes and phone numbers as text', () => {
		expect(inferType(['02134', '10001'])).toBe('text');
		expect(inferType(['INV001', 'INV002'])).toBe('text');
		expect(inferType(['555 010', '555 011'])).toBe('text');
		expect(inferType(['+15550101234', '+15550109876'])).toBe('text');
		expect(inferType(['12E4', '7E2'])).toBe('text');
	});

	it('is money when any value names the one currency, and text when they name several', () => {
		expect(inferType(['$5', '7'])).toBe('currency');
		expect(inferType(['5 €', '7 €'])).toBe('currency');
		expect(inferType(['$5', '€7'])).toBe('text');
	});
});

describe('columnsOf', () => {
	it('drops malformed columns and defaults unknown types to text', () => {
		expect(
			columnsOf({ columns: [{ id: 'a', name: 'A', type: 'weird' }, null, { name: 'no id' }] })
		).toEqual([{ id: 'a', name: 'A', type: 'text' }]);
		expect(columnsOf({})).toEqual([]);
	});
});
