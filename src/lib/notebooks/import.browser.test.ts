import { afterEach, describe, expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore()
);
const dialog = vi.hoisted(() => ({ open: vi.fn() }));
vi.mock('@tauri-apps/plugin-dialog', () => dialog);
vi.mock('#lib/stores/toasts.svelte.ts', () => ({ showToast: vi.fn() }));
const up = vi.hoisted(() => ({ pickBrowserFiles: vi.fn(), uploadFile: vi.fn() }));
vi.mock('#lib/ipc/upload.ts', () => up);
const api = vi.hoisted(() => ({
	createNotebook: vi.fn(async (title: string) => ({ id: `nb-${title}` })),
	addCard: vi.fn(async () => ({}))
}));
vi.mock('#lib/notebooks/api.ts', async (orig) => ({
	...(await orig<typeof import('#lib/notebooks/api.ts')>()),
	...api
}));

import { __setTransportRuntimeForTest } from '#lib/ipc/transport.ts';
import { importFiles } from './import';

afterEach(() => {
	__setTransportRuntimeForTest(null);
	vi.clearAllMocks();
});

describe('importing in a browser', () => {
	it('reads a CSV in the page and makes a notebook of it', async () => {
		__setTransportRuntimeForTest('browser');
		up.pickBrowserFiles.mockResolvedValue([new File(['Name,Price\nJBL,129\n'], 'speakers.csv')]);
		await expect(importFiles(null)).resolves.toBe('nb-speakers');
		expect(dialog.open).not.toHaveBeenCalled();
		expect(up.pickBrowserFiles.mock.calls[0][0]).toMatchObject({ multiple: true });
		expect(up.pickBrowserFiles.mock.calls[0][0].accept).toContain('.xlsx');
		expect(up.uploadFile).not.toHaveBeenCalled();
		const [, card, source] = api.addCard.mock.calls[0] as unknown as [
			string,
			{ kind: string; rows: string[] },
			{ label: string }
		];
		expect(card.kind).toBe('table');
		expect(card.rows).toHaveLength(1);
		expect(source.label).toBe('speakers.csv');
	});

	it('sends a spreadsheet to the desktop app to read its sheets', async () => {
		__setTransportRuntimeForTest('browser');
		const book = new File([new Uint8Array([0x50, 0x4b])], 'prices.xlsx');
		up.pickBrowserFiles.mockResolvedValue([book]);
		up.uploadFile.mockResolvedValue([{ name: 'Prices', rows: [['Name'], ['JBL']] }]);
		await importFiles('nb-1');
		expect(up.uploadFile).toHaveBeenCalledWith('notebook-sheets', book);
		expect(api.createNotebook).not.toHaveBeenCalled();
		expect((api.addCard.mock.calls[0] as unknown[])[0]).toBe('nb-1');
	});

	it('does nothing when the pick is cancelled', async () => {
		__setTransportRuntimeForTest('browser');
		up.pickBrowserFiles.mockResolvedValue([]);
		await expect(importFiles(null)).resolves.toBeNull();
		expect(api.addCard).not.toHaveBeenCalled();
	});
});
