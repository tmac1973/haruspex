import { afterEach, describe, expect, it, vi } from 'vitest';
import type { NotebookCard } from '#lib/notebooks/api.ts';

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore()
);
const dialog = vi.hoisted(() => ({ save: vi.fn() }));
vi.mock('@tauri-apps/plugin-dialog', () => dialog);
vi.mock('#lib/sandbox/sandbox.ts', () => ({ runPython: vi.fn() }));
vi.mock('#lib/sandbox/availability.ts', () => ({ pythonRuntimeMissing: () => false }));
vi.mock('#lib/stores/settings.ts', () => ({ getSettings: () => ({}) }));
const toasts = vi.hoisted(() => ({ showToast: vi.fn() }));
vi.mock('#lib/stores/toasts.svelte.ts', () => toasts);
const dl = vi.hoisted(() => ({
	downloadBytes: vi.fn(),
	downloadUrl: vi.fn(),
	hasSaveDialog: vi.fn(() => false)
}));
vi.mock('#lib/utils/download.ts', () => dl);

import { exportTable } from './export';

const table = {
	id: 't',
	notebook_id: 'n',
	kind: 'table',
	title: 'Speakers',
	meta: JSON.stringify({ columns: [{ id: 'name', name: 'Name', type: 'text' }] }),
	rows: [{ id: 'r', position: 1, cells: '{"name":"JBL"}' }],
	row_count: 1
} as unknown as NotebookCard;

afterEach(() => vi.clearAllMocks());

describe('notebook export in a browser', () => {
	it('downloads a table as CSV without asking where', async () => {
		await expect(exportTable(table, 'csv')).resolves.toBe(true);
		expect(dialog.save).not.toHaveBeenCalled();
		expect(dl.downloadBytes).toHaveBeenCalledWith('Name\nJBL\n', 'Speakers.csv', 'text/csv');
	});

	it('refuses Excel, which only the desktop writes', async () => {
		await expect(exportTable(table, 'xlsx')).resolves.toBe(false);
		expect(dl.downloadBytes).not.toHaveBeenCalled();
		expect(toasts.showToast).toHaveBeenCalledWith(
			'Export failed: Excel export needs the desktop app.',
			{ kind: 'error' }
		);
	});
});
