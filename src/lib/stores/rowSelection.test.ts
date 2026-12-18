import { describe, expect, it } from 'vitest';
import { RowSelection, rowKey, splitRowKey } from './rowSelection.svelte.ts';

describe('RowSelection', () => {
	const rows = ['local:a', 'local:b', 'local:c', 'nas:x'];

	it('toggles one row, and a range from the last one toggled', () => {
		const sel = new RowSelection(() => rows);
		sel.toggle('local:a', false);
		sel.toggle('local:c', true);
		expect(sel.keys).toEqual(['local:a', 'local:b', 'local:c']);
		// A shift-click on a selected row clears the range back to the last one.
		sel.toggle('local:a', true);
		expect(sel.keys).toEqual([]);
	});

	it('keeps only rows still shown, and clears on stop', () => {
		let shown = rows;
		const sel = new RowSelection(() => shown);
		sel.start();
		sel.selectAllShown();
		shown = ['local:b', 'nas:x'];
		expect(sel.keys).toEqual(['local:b', 'nas:x']);
		sel.stop();
		expect(sel.selecting).toBe(false);
		shown = rows;
		expect(sel.keys).toEqual([]);
	});

	it('counts by computer, this one first', () => {
		const sel = new RowSelection(() => rows);
		sel.selectAllShown();
		expect(sel.countsByComputer([{ id: 'nas', name: 'NAS' }])).toBe('3 on this computer, 1 on NAS');
	});

	it('removes each selected row and gathers the failures', async () => {
		const sel = new RowSelection(() => rows);
		sel.start();
		sel.toggle('local:b', false);
		sel.toggle('nas:x', false);
		const seen: string[] = [];
		const failures = await sel.removeSelected(async (where, id) => {
			seen.push(`${where}/${id}`);
			if (where === 'nas') throw new Error('offline');
		});
		expect(seen).toEqual(['local/b', 'nas/x']);
		expect(failures).toEqual(['offline']);
		expect(sel.selecting).toBe(false);
	});

	it('splits a key at its first colon only', () => {
		expect(splitRowKey(rowKey('nas', 'a:b'))).toEqual({ where: 'nas', id: 'a:b' });
	});
});
