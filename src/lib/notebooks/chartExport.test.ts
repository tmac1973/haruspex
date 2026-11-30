import { describe, expect, it, vi } from 'vitest';

vi.mock('#lib/notebooks/charts/png.ts', () => ({
	svgToPng: vi.fn(async () => 'data:image/png;base64,UE5H')
}));

import { chartImages } from './chartExport';
import { notebookToMarkdown } from './toMarkdown';
import { toIpynb } from './export';
import type { NotebookCard, NotebookDetail, NotebookRow } from '#lib/notebooks/api.ts';

const card = (patch: Partial<NotebookCard>): NotebookCard =>
	({
		notebook_id: 'n',
		position: 0,
		title: '',
		body: '',
		meta: '{}',
		version: 1,
		source: '{}',
		created_at: 0,
		updated_at: 0,
		deleted_at: null,
		row_count: 0,
		rows: [],
		...patch
	}) as NotebookCard;

const rows = (n: number): NotebookRow[] =>
	Array.from({ length: n }, (_, i) => ({
		id: `r${i}`,
		position: i,
		cells: JSON.stringify({ name: `n${i % 3}`, v: i })
	}));

const table = card({
	id: 't',
	kind: 'table',
	title: 'Budget',
	meta: JSON.stringify({
		columns: [
			{ id: 'name', name: 'Name', type: 'text' },
			{ id: 'v', name: 'V', type: 'number' }
		]
	}),
	row_count: 300,
	rows: rows(200)
});
const spec = { table: 't', type: 'bar', inputs: { label: 'name', values: ['v'] } };
const chart = card({ id: 'c', kind: 'chart', title: 'Spend', meta: JSON.stringify(spec) });
const orphan = card({
	id: 'o',
	kind: 'chart',
	meta: JSON.stringify({ ...spec, table: 'gone', tableTitle: 'Old' })
});

const detail: NotebookDetail = {
	notebook: { id: 'n', title: 'N', tags: [] },
	cards: [table, chart, orphan]
} as unknown as NotebookDetail;

describe('chartImages', () => {
	it('draws each chart from all of its table’s rows', async () => {
		const rowsOf = vi.fn((c: NotebookCard) => (c.id === 't' ? rows(300) : c.rows));
		const images = await chartImages(detail, rowsOf);
		expect(rowsOf).toHaveBeenCalledWith(table);
		expect(images.get('c')).toEqual({
			name: 'Spend.png',
			dataUrl: 'data:image/png;base64,UE5H',
			mime: 'image/png'
		});
		expect(images.get('o')).toBe('Its table “Old” was deleted.');
	});

	it('goes into Markdown as a picture under its title, or a line saying why not', async () => {
		const charts = await chartImages(detail, (c) => c.rows);
		const { markdown, files } = notebookToMarkdown(detail, { charts });
		expect(markdown).toContain('## Spend\n\n![Spend](files/Spend.png)');
		expect(markdown).toContain('## Chart\n\n_Its table “Old” was deleted._');
		expect(files.map((f) => f.name)).toEqual(['Spend.png']);
	});

	it('says what it is when no pictures were drawn', () => {
		expect(notebookToMarkdown(detail).markdown).toContain('_A chart, drawn in Haruspex._');
	});

	it('goes into Jupyter as an attachment', async () => {
		const charts = await chartImages(detail, (c) => c.rows);
		const nb = JSON.parse(toIpynb(detail, (c) => c.rows, charts));
		const cell = nb.cells.find((c: { attachments?: unknown }) => c.attachments);
		expect(cell.attachments['chart.png']['image/png']).toBe('UE5H');
		expect(cell.source.join('')).toContain('![Spend](attachment:chart.png)');
	});
});
