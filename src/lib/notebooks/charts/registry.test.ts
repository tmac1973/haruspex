import { describe, it, expect } from 'vitest';
import { chartType, chartTypes } from './registry';
import { COLUMN_TYPES } from '#lib/notebooks/columns.ts';

describe('chart registry', () => {
	it('lists the five types in order', () => {
		expect(chartTypes().map((t) => t.id)).toEqual(['bar', 'line', 'pie', 'scatter', 'bubble']);
		expect(chartType('pie')?.label).toBe('Pie');
		expect(chartType('nope')).toBeUndefined();
	});

	it('gives every type valid, unique inputs', () => {
		const ids = new Set<string>();
		for (const t of chartTypes()) {
			expect(ids.has(t.id)).toBe(false);
			ids.add(t.id);
			expect(t.inputs.length).toBeGreaterThan(0);
			const keys = t.inputs.map((i) => i.key);
			expect(new Set(keys).size).toBe(keys.length);
			if (t.groupBy) expect(keys).toContain(t.groupBy);
			for (const i of t.inputs) {
				expect(i.accepts.length).toBeGreaterThan(0);
				for (const a of i.accepts) expect(COLUMN_TYPES).toContain(a);
			}
		}
	});
});
