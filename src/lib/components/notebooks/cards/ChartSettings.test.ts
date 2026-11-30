import { describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen } from '@testing-library/svelte';
import ChartSettings from './ChartSettings.svelte';
import { defaultSpec, type ChartSpec } from '#lib/notebooks/charts/spec.ts';
import type { NotebookCard } from '#lib/notebooks/api.ts';

const table = {
	id: 't',
	kind: 'table',
	title: 'Budget',
	deleted_at: null,
	meta: JSON.stringify({
		columns: [
			{ id: 'name', name: 'Name', type: 'text' },
			{ id: 'day', name: 'Day', type: 'date' },
			{ id: 'spend', name: 'Spend', type: 'currency' },
			{ id: 'hours', name: 'Hours', type: 'number' }
		]
	})
} as unknown as NotebookCard;

function setup(patch: Partial<ChartSpec> = {}) {
	const onchange = vi.fn();
	const spec = { ...defaultSpec(table), ...patch };
	render(ChartSettings, { spec, tables: [table], onchange });
	return { onchange, spec };
}

const options = (label: string) =>
	[...(screen.getByLabelText(label) as HTMLSelectElement).options].map((o) => o.text);

describe('ChartSettings', () => {
	it('lists only number columns for values', () => {
		setup();
		const values = screen.getByRole('group', { name: 'Values' });
		expect(values.textContent).toContain('Spend');
		expect(values.textContent).toContain('Hours');
		expect(values.textContent).not.toContain('Name');
	});

	it('takes one value for a pie', () => {
		setup({ type: 'pie', inputs: { label: 'name', value: 'spend' } });
		expect(screen.queryByRole('group', { name: 'Values' })).toBeNull();
		expect(options('Value')).toEqual(['Spend', 'Hours']);
	});

	it('offers no grouping for a scatter', () => {
		setup({ type: 'scatter', inputs: { x: 'hours', y: 'spend' } });
		expect(screen.queryByLabelText('Group rows')).toBeNull();
		expect(options('Colour by')).toEqual(['None', 'Name']);
	});

	it('asks how to group dates when the labels are dates', () => {
		setup({
			inputs: { label: 'day', values: ['spend'] },
			group: { on: true, summary: 'sum', dates: 'month' }
		});
		expect(options('Group dates by')).toEqual(['Day', 'Week', 'Month', 'Year']);
	});

	it('hides values while counting rows', () => {
		setup({ group: { on: true, summary: 'count', dates: 'month' } });
		expect(screen.queryByRole('group', { name: 'Values' })).toBeNull();
	});

	it('keeps fitting columns when the type changes', async () => {
		const { onchange } = setup();
		await fireEvent.change(screen.getByLabelText('Type'), { target: { value: 'line' } });
		const next = onchange.mock.calls[0][0] as ChartSpec;
		expect(next.type).toBe('line');
		expect(next.inputs).toEqual({ label: 'name', values: ['spend'] });
	});

	it('adds a series when its box is ticked', async () => {
		const { onchange } = setup();
		await fireEvent.click(screen.getByLabelText('Hours'));
		expect((onchange.mock.calls[0][0] as ChartSpec).inputs.values).toEqual(['spend', 'hours']);
	});
});
