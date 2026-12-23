import { describe, it, expect, vi } from 'vitest';
import JSZip from 'jszip';
import type { NotebookCard, NotebookDetail } from '#lib/notebooks/api.ts';

vi.mock('@tauri-apps/plugin-dialog', () => ({ save: vi.fn() }));
vi.mock('#lib/sandbox/sandbox.ts', () => ({ runPython: vi.fn() }));
vi.mock('#lib/sandbox/availability.ts', () => ({ pythonRuntimeMissing: () => false }));
vi.mock('#lib/stores/settings.ts', async (importOriginal) =>
	(await import('#lib/testing/settings.ts')).mockSettingsModule(importOriginal, {
		settings: () => ({})
	})
);
vi.mock('#lib/stores/toasts.svelte.ts', () => ({ showToast: vi.fn() }));

import { build, htmlPage, safeFileName, tableCells, toIpynb } from './export';
import { notebookToMarkdown } from './toMarkdown';

const card = (kind: string, over: Partial<NotebookCard>): NotebookCard =>
	({
		id: kind,
		notebook_id: 'n',
		position: 1,
		kind,
		title: '',
		body: '',
		meta: '{}',
		version: 1,
		source: '',
		created_at: 0,
		updated_at: 0,
		deleted_at: null,
		row_count: 0,
		rows: [],
		...over
	}) as NotebookCard;

const table = card('table', {
	title: 'Models',
	meta: JSON.stringify({
		columns: [
			{ id: 'name', name: 'Name', type: 'text' },
			{ id: 'price', name: 'Price', type: 'currency', currency: 'USD' }
		]
	}),
	rows: [{ id: 'r', position: 1, cells: '{"name":"JBL","price":129}' }],
	row_count: 1
});
const detail = {
	notebook: { id: 'n', title: 'Speakers', tags: [] },
	cards: [
		card('text', { title: 'Notes', body: 'Loud **and** clear.' }),
		table,
		card('python', {
			title: 'Calc',
			body: 'print(2 + 2)',
			meta: JSON.stringify({ output: { stdout: '4\n', error: null, artifacts: [], notes: [] } })
		})
	]
} as unknown as NotebookDetail;
const full = { detail, rowsOf: (c: NotebookCard) => c.rows };

describe('notebook export', () => {
	it('builds a PDF, a Word file and an OpenDocument file', async () => {
		const pdf = (await build(full, 'pdf')).bytes;
		expect(new TextDecoder().decode(pdf.slice(0, 5))).toBe('%PDF-');
		for (const f of ['docx', 'odt'] as const) {
			const b = (await build(full, f)).bytes;
			expect([b[0], b[1]]).toEqual([0x50, 0x4b]); // a zip
		}
	});

	it('exports a note with a picture from the web, as a link to it', async () => {
		const body =
			'Before\n\n![Map](https://example.com/map.png)\n\n- ![](haruspex-img:abc)\n\n```\n![Map](https://example.com/map.png)\n```';
		const web = { ...full, detail: { ...detail, cards: [card('text', { body })] } };
		const word = (await build(web, 'docx')).bytes;
		const zip = await JSZip.loadAsync(word);
		const text = await zip.file('word/document.xml')!.async('string');
		expect(text).toContain('Picture: Map<');
		expect(text).toContain('[Picture: untitled]');
		// The code sample still says what it said.
		expect(text).toContain('![Map](https://example.com/map.png)');
		expect(await zip.file('word/_rels/document.xml.rels')!.async('string')).toContain(
			'https://example.com/map.png'
		);
		for (const f of ['odt', 'pdf'] as const)
			expect((await build(web, f)).bytes.length).toBeGreaterThan(500);
	});

	it('shows a table cell in a web page as the table does', () => {
		for (const cell of ['plain | text', 'Vec<String>', '2*3*4', '__init__.py', '`a` ~b~ &lt;']) {
			const rows = [{ id: 'r', position: 1, cells: JSON.stringify({ name: cell }) }];
			const { markdown } = notebookToMarkdown({ ...detail, cards: [{ ...table, rows }] });
			const page = new DOMParser().parseFromString(htmlPage('T', markdown), 'text/html');
			expect(page.querySelector('tbody td')?.textContent).toBe(cell);
		}
	});

	it('writes plain Markdown when there are no files', async () => {
		const r = await build(full, 'markdown');
		expect(r.zip).toBeFalsy();
		expect(new TextDecoder().decode(r.bytes)).toContain('| JBL | $129.00 |');
	});

	it('makes one HTML page with the table', () => {
		const html = htmlPage('A <b>', '| a |\n|---|\n| 1 |');
		expect(html).toContain('<title>A &#60;b&#62;</title>');
		expect(html).toContain('<table>');
	});

	it('makes a valid Jupyter notebook with code and output', () => {
		const nb = JSON.parse(toIpynb(detail, full.rowsOf));
		expect(nb.nbformat).toBe(4);
		const code = nb.cells.find((c: { cell_type: string }) => c.cell_type === 'code');
		expect(code.source.join('')).toBe('print(2 + 2)');
		expect(code.outputs[0].text.join('')).toBe('4\n');
	});

	it('gives table cells as typed, without formatting', () => {
		expect(tableCells(table, table.rows)).toEqual([
			['Name', 'Price'],
			['JBL', '129']
		]);
		expect(safeFileName('a/b: c')).toBe('a_b_ c');
	});
});
