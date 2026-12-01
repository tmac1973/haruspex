import { untrack } from 'svelte';
import type { NotebookCard, NotebookRow } from '#lib/notebooks/api.ts';
import { allRows, type RowReader } from '#lib/notebooks/tableRows.ts';

/**
 * Reactive loader for a chart card's source table rows (shared by desktop
 * ChartCard and web WebChart).
 *
 * Uses the table's inline rows when all rows are already present, otherwise
 * fetches every row and re-reads only when the table's `id:version` moves.
 */
export function createChartRows(
	getTable: () => NotebookCard | null,
	read: RowReader
): { readonly rows: NotebookRow[] | null } {
	const complete = $derived.by(() => {
		const t = getTable();
		return !!t && t.row_count <= t.rows.length;
	});
	const tableKey = $derived.by(() => {
		const t = getTable();
		return t ? `${t.id}:${t.version}` : '';
	});
	let fetched = $state.raw<{ key: string; rows: NotebookRow[] } | null>(null);

	$effect(() => {
		const key = tableKey;
		const t = untrack(getTable);
		if (!t || untrack(() => complete)) return;
		let current = true;
		void allRows(t, read)
			.then((rows) => {
				if (current) fetched = { key, rows };
			})
			.catch((e) => console.warn('notebooks: reading chart rows failed', e));
		return () => {
			current = false;
		};
	});

	const rows = $derived.by(() => {
		const t = getTable();
		return complete && t ? t.rows : fetched?.key === tableKey ? fetched.rows : null;
	});

	return {
		get rows() {
			return rows;
		}
	};
}
