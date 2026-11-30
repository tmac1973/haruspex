import { describe, expect, it } from 'vitest';
import { setInput, switchTable, switchType, tableColumns } from './edit';
import { defaultSpec } from './spec';
import type { NotebookCard } from '#lib/notebooks/api.ts';

const card = (id: string, columns: unknown[]) =>
	({ id, kind: 'table', title: id, meta: JSON.stringify({ columns }) }) as unknown as NotebookCard;

const budget = card('Budget', [
	{ id: 'name', name: 'Name', type: 'text' },
	{ id: 'spend', name: 'Spend', type: 'currency' },
	{ id: 'hours', name: 'Hours', type: 'number' },
	{ id: 'st', name: 'Status', type: 'status' }
]);
const cols = tableColumns(budget);

describe('switchType', () => {
	it('moves a bar chart to scatter, keeping the value as y', () => {
		const s = switchType(defaultSpec(budget), 'scatter', cols);
		expect(s.type).toBe('scatter');
		expect(s.inputs.y).toBe('spend');
		expect(s.inputs.x).toBe('hours');
		expect(s.inputs.colour).toBeUndefined();
		expect(s.names).toMatchObject({ spend: 'Spend', hours: 'Hours' });
	});

	it('fills a bubble size from a column not used yet', () => {
		const s = switchType(
			{ ...defaultSpec(budget), type: 'scatter', inputs: { x: 'hours', y: 'spend' } },
			'bubble',
			cols
		);
		expect(s.inputs).toMatchObject({ x: 'hours', y: 'spend', size: 'spend' });
	});
});

describe('switchTable', () => {
	it('keeps the type and picks the new table’s columns', () => {
		const other = card('Scores', [
			{ id: 'who', name: 'Who', type: 'text' },
			{ id: 'pts', name: 'Points', type: 'number' }
		]);
		const s = switchTable({ ...defaultSpec(budget), type: 'line' }, other);
		expect(s).toMatchObject({
			table: 'Scores',
			type: 'line',
			inputs: { label: 'who', values: ['pts'] }
		});
	});
});

describe('setInput', () => {
	it('clears an input with null or an empty list', () => {
		const s = defaultSpec(budget);
		expect(setInput(s, 'values', [], cols).inputs.values).toBeUndefined();
		expect(setInput(s, 'label', null, cols).inputs.label).toBeUndefined();
		expect(setInput(s, 'label', 'st', cols).names.st).toBe('Status');
	});
});
