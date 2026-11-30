import { describe, it, expect, vi } from 'vitest';
import { allRows } from './tableRows';
import type { NotebookCard, NotebookRow } from '#lib/notebooks/api.ts';

const rows = (n: number): NotebookRow[] =>
	Array.from({ length: n }, (_, i) => ({ id: `r${i}`, position: i, cells: '{}' }));
const card = (inline: number, count: number) =>
	({ id: 't', rows: rows(inline), row_count: count }) as unknown as NotebookCard;

describe('allRows', () => {
	it('needs no read when every row is inline', async () => {
		const read = vi.fn();
		expect(await allRows(card(3, 3), read)).toHaveLength(3);
		expect(read).not.toHaveBeenCalled();
	});

	it('reads them all once when some are missing', async () => {
		const read = vi.fn().mockResolvedValue(rows(450));
		expect(await allRows(card(200, 450), read)).toHaveLength(450);
		expect(read).toHaveBeenCalledExactlyOnceWith('t', 0, 450);
	});
});
