import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen } from '@testing-library/svelte';
import { invoke } from '@tauri-apps/api/core';
import { invokeRouter } from '#lib/testing/invoke.ts';
import type { NotebookCard, NotebookRow } from '#lib/notebooks/api.ts';

vi.mock('#lib/stores/settings.ts', async (importOriginal) =>
	(await import('#lib/testing/settings.ts')).mockSettingsModule(importOriginal, {
		settings: () => ({})
	})
);

import TableCard from './TableCard.svelte';
import * as store from '#lib/stores/notebooks.svelte.ts';

let rows: NotebookRow[];
let meta: string;
let version: number;

/** As core sends a card: its first 200 rows, and how many there are. */
const card = () =>
	({
		id: 'c',
		notebook_id: 'n',
		kind: 'table',
		title: 'T',
		body: '',
		meta,
		version,
		source: '{"kind":"user"}',
		deleted_at: null,
		row_count: rows.length,
		rows: structuredClone(rows.slice(0, 200))
	}) as unknown as NotebookCard;

function table(count: number, type: string, cell: (i: number) => unknown) {
	rows = Array.from({ length: count }, (_, i) => ({
		id: `r${i}`,
		position: i,
		cells: JSON.stringify({ a: cell(i) })
	}));
	meta = JSON.stringify({ columns: [{ id: 'a', name: 'A', type }] });
	version = 1;
}

const drawn = () => document.querySelectorAll('tbody tr').length;

beforeEach(() => {
	vi.mocked(invoke).mockImplementation(
		invokeRouter({
			notebook_list: [],
			notebook_link_status_get: [],
			notebook_get: () => ({
				notebook: { id: 'n', title: 'N', tags: [], links_checked_at: Date.now() },
				cards: [card()]
			}),
			notebook_rows_get: (a) => {
				const offset = a!.offset as number;
				return rows.slice(offset, offset + (a!.limit as number));
			},
			notebook_columns_set: (a) => {
				if (a!.expectedVersion !== version) throw 'conflict';
				meta = JSON.stringify({ columns: JSON.parse(a!.columns as string) });
				version++;
				return card();
			},
			notebook_rows_apply: (a) => {
				if (a!.expectedVersion !== version) throw 'conflict';
				for (const op of a!.ops as { row_id: string; cells: string }[])
					rows.find((r) => r.id === op.row_id)!.cells = op.cells;
				version++;
				return card();
			}
		})
	);
});

describe('a table of more rows than its card carries', () => {
	it('totals every row, and no total before they are read', async () => {
		table(300, 'number', () => 1);
		render(TableCard, { card: card() });
		const total = document.querySelector('tfoot td')!;
		expect(total.textContent?.trim()).toBe('…');
		await vi.waitFor(() => expect(total.textContent?.trim()).toBe('300'));
	});

	it('changes the type of every row', async () => {
		table(300, 'text', () => '5');
		await store.openNotebook('n');
		render(TableCard, { card: card() });
		await fireEvent.click(screen.getByTitle('Text column'));
		await fireEvent.click(screen.getByRole('menuitemradio', { name: 'Number' }));
		await vi.waitFor(() =>
			expect(rows.filter((r) => JSON.parse(r.cells).a === 5)).toHaveLength(300)
		);
	});

	it('draws 200 rows until Show more, and filters all of them', async () => {
		table(450, 'text', (i) => `item ${i}`);
		render(TableCard, { card: card() });
		expect(drawn()).toBe(200);
		await fireEvent.click(await screen.findByRole('button', { name: 'Show more (250 left)' }));
		expect(drawn()).toBe(400);
		await fireEvent.click(screen.getByRole('button', { name: 'Show more (50 left)' }));
		expect(drawn()).toBe(450);
		await fireEvent.input(screen.getByLabelText('Filter rows'), { target: { value: 'item 449' } });
		expect(drawn()).toBe(1);
	});
});
