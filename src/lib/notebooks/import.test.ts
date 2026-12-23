import { describe, it, expect, vi } from 'vitest';

vi.mock('@tauri-apps/plugin-dialog', () => ({ open: vi.fn() }));
vi.mock('#lib/stores/toasts.svelte.ts', () => ({ showToast: vi.fn() }));

import { baseName, cardsFromMarkdown, tableCard } from './import';
import { notebookToMarkdown } from './toMarkdown';
import type { NotebookCard, NotebookDetail } from '#lib/notebooks/api.ts';

vi.mock('#lib/sandbox/sandbox.ts', () => ({ runPython: vi.fn() }));
vi.mock('#lib/sandbox/availability.ts', () => ({ pythonRuntimeMissing: () => false }));
vi.mock('#lib/stores/settings.ts', async (importOriginal) =>
	(await import('#lib/testing/settings.ts')).mockSettingsModule(importOriginal, {
		settings: () => ({})
	})
);

describe('importing Markdown', () => {
	it('splits at ## headings into text, table and checklist cards', () => {
		const md = `# Trip

Intro line.

## Packing
- [x] Passport
- [ ] Snorkel

## Hotels
Some text first.

| Name | Price | Link |
|---|---|---|
| Sea View | $120 | [example.com](https://example.com/sea) |

## Notes
Bring cash.
`;
		const { title, cards } = cardsFromMarkdown(md, 'file');
		expect(title).toBe('Trip');
		expect(cards.map((c) => `${c.kind}:${c.title}`)).toEqual([
			'text:',
			'checklist:Packing',
			'text:',
			'table:Hotels',
			'text:Notes'
		]);
		expect(cards[1].rows).toEqual([
			'{"text":"Passport","done":true}',
			'{"text":"Snorkel","done":false}'
		]);
		const cols = JSON.parse(cards[3].meta).columns;
		expect(cols.map((c: { type: string }) => c.type)).toEqual(['text', 'currency', 'url']);
		expect(JSON.parse(cards[3].rows![0])).toEqual({
			name: 'Sea View',
			price: 120,
			link: 'https://example.com/sea'
		});
	});

	it('round-trips what export writes', () => {
		const table = tableCard('Models', [
			['Name', 'Price'],
			['JBL', '129']
		]);
		const detail = {
			notebook: { id: 'n', title: 'Speakers', tags: [] },
			cards: [
				{
					...table,
					id: 'a',
					rows: table.rows!.map((cells, i) => ({ id: `r${i}`, position: i, cells }))
				},
				{ id: 'b', kind: 'text', title: 'Notes', body: 'Loud.', meta: '{}', rows: [] },
				{
					id: 'c',
					kind: 'checklist',
					title: 'Todo',
					body: '',
					meta: '{}',
					rows: [{ id: 'x', position: 1, cells: '{"text":"Buy","done":false}' }]
				}
			] as unknown as NotebookCard[]
		} as unknown as NotebookDetail;
		const { markdown } = notebookToMarkdown(detail);
		const back = cardsFromMarkdown(markdown, 'x');
		expect(back.title).toBe('Speakers');
		expect(back.cards.map((c) => `${c.kind}:${c.title}`)).toEqual([
			'table:Models',
			'text:Notes',
			'checklist:Todo'
		]);
		expect(JSON.parse(back.cards[0].rows![0])).toEqual({ name: 'JBL', price: 129 });
	});

	it("keeps a checklist item's note through export and import", () => {
		const detail = {
			notebook: { id: 'n', title: 'Setup', tags: [] },
			cards: [
				{
					id: 'c',
					kind: 'checklist',
					title: 'Steps',
					body: '',
					meta: '{}',
					rows: [
						{
							id: 'x',
							position: 1,
							cells:
								'{"text":"Install Docker","done":true,"note":"Installed 27.3.\\nAdded tim to docker."}'
						},
						{ id: 'y', position: 2, cells: '{"text":"Open port 3000","done":false}' }
					]
				}
			] as unknown as NotebookCard[]
		} as unknown as NotebookDetail;
		const back = cardsFromMarkdown(notebookToMarkdown(detail).markdown, 'x');
		expect(back.cards[0].kind).toBe('checklist');
		expect(back.cards[0].rows!.map((r) => JSON.parse(r))).toEqual([
			{ text: 'Install Docker', done: true, note: 'Installed 27.3.\nAdded tim to docker.' },
			{ text: 'Open port 3000', done: false }
		]);
	});

	it('makes a nested task an item of its own, and keeps other text under an item as its note', () => {
		const { cards } = cardsFromMarkdown(
			'- [ ] Pack\n  - [x] Passport\n  - [ ] Socks\n    - wool\n- [x] Book\n',
			'f'
		);
		expect(cards).toHaveLength(1);
		expect(cards[0].rows!.map((r) => JSON.parse(r))).toEqual([
			{ text: 'Pack', done: false },
			{ text: 'Passport', done: true },
			{ text: 'Socks', done: false, note: '- wool' },
			{ text: 'Book', done: true }
		]);
	});

	it('keeps a heading with nothing under it', () => {
		const { cards } = cardsFromMarkdown('# T\n\n## Ideas\n\n## Notes\n\nHi\n\n## Last\n', 'f');
		expect(cards.map((c) => [c.title, c.body])).toEqual([
			['Ideas', ''],
			['Notes', 'Hi'],
			['Last', '']
		]);
	});

	it('reads back text that looks like markup as export wrote it', () => {
		const odd = ['Vec<String>', '2*3*4', '__init__.py', '[x](y)', 'C:\\_tmp', '1. a | b', '&lt;'];
		const table = tableCard(odd[0], [['*A*'], ...odd.map((o) => [o])]);
		const rows = (cells: string[]) => cells.map((c, i) => ({ id: `r${i}`, position: i, cells: c }));
		const items = odd.map((text) => JSON.stringify({ text, done: false, note: text }));
		const detail = {
			notebook: { id: 'n', title: '_T_', tags: [] },
			cards: [
				{ ...table, id: 'a', rows: rows(table.rows!) },
				{ id: 'c', kind: 'checklist', title: '', body: '', meta: '{}', rows: rows(items) }
			] as unknown as NotebookCard[]
		} as unknown as NotebookDetail;
		const back = cardsFromMarkdown(notebookToMarkdown(detail).markdown, 'x');
		expect(back.title).toBe('_T_');
		expect(back.cards[0].title).toBe('Vec<String>');
		expect(JSON.parse(back.cards[0].meta).columns[0].name).toBe('*A*');
		expect(back.cards[0].rows).toEqual(table.rows);
		expect(back.cards[1].rows!.map((r) => JSON.parse(r))).toEqual(items.map((i) => JSON.parse(i)));
	});

	it('names a notebook after its file', () => {
		expect(baseName('/home/u/Trip notes.md')).toBe('Trip notes');
		expect(baseName('C:\\x\\prices.csv')).toBe('prices');
	});
});
