import { describe, expect, it, vi } from 'vitest';
import { render, waitFor } from '@testing-library/svelte';
import WebChart from './WebChart.svelte';
import type { NotebookCard, NotebookRow } from '#lib/notebooks/api.ts';

const rows = (n: number): NotebookRow[] =>
	Array.from({ length: n }, (_, i) => ({
		id: `r${i}`,
		position: i,
		cells: JSON.stringify({ name: `n${i % 4}`, v: i })
	}));

const table = (inline: number, total: number) =>
	({
		id: 't',
		kind: 'table',
		title: 'Budget',
		version: 1,
		deleted_at: null,
		row_count: total,
		rows: rows(inline),
		meta: JSON.stringify({
			columns: [
				{ id: 'name', name: 'Name', type: 'text' },
				{ id: 'v', name: 'V', type: 'number' }
			]
		})
	}) as unknown as NotebookCard;

const chart = (tableId = 't') =>
	({
		id: 'c',
		kind: 'chart',
		title: 'Spend',
		meta: JSON.stringify({ table: tableId, type: 'bar', inputs: { label: 'name', values: ['v'] } })
	}) as unknown as NotebookCard;

vi.stubGlobal(
	'ResizeObserver',
	class {
		observe() {}
		unobserve() {}
		disconnect() {}
	}
);
// jsdom lays nothing out, so give the chart a width.
Object.defineProperty(HTMLElement.prototype, 'clientWidth', { configurable: true, value: 400 });

describe('WebChart', () => {
	it('draws a chart of a small table without asking for rows', async () => {
		const read = vi.fn();
		const { container } = render(WebChart, { card: chart(), cards: [table(3, 3)], read });
		await waitFor(() => expect(container.querySelector('svg')).not.toBeNull());
		expect(read).not.toHaveBeenCalled();
	});

	it('reads every row of a long table once', async () => {
		const read = vi.fn(async () => rows(450));
		const { container } = render(WebChart, { card: chart(), cards: [table(200, 450)], read });
		await waitFor(() => expect(container.querySelector('svg')).not.toBeNull());
		expect(read).toHaveBeenCalledExactlyOnceWith('t', 0, 450);
	});

	it('says when its table is gone', async () => {
		const { getByText } = render(WebChart, { card: chart('x'), cards: [], read: vi.fn() });
		await waitFor(() => getByText('Its table was deleted.'));
	});
});
