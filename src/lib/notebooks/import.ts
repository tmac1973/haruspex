/**
 * Importing into notebooks: Markdown (split at `##` headings, its tables
 * becoming table cards and its task lists checklists), CSV (one table) and
 * spreadsheets (a table per sheet), as a new notebook or into the open one.
 */
import { invoke } from '@tauri-apps/api/core';
import { open } from '@tauri-apps/plugin-dialog';
import { isTauriRuntime } from '#lib/ipc/transport.ts';
import { pickBrowserFiles, uploadFile } from '#lib/ipc/upload.ts';
import { Marked, type Token, type Tokens } from 'marked';
import * as api from '#lib/notebooks/api.ts';
import type { NewCard, NotebookSource } from '#lib/notebooks/api.ts';
import { checklistCells } from '#lib/notebooks/checklist.ts';
import { rowsFromCsv, writeCsv } from '#lib/notebooks/csv.ts';
import { showToast } from '#lib/stores/toasts.svelte.ts';
import { errMessage } from '#lib/utils/error.ts';
import { unescapeMarkdown } from '#lib/utils/markdownEscape.ts';

/** A table card from rows of text, the first its header. */
export function tableCard(title: string, rows: string[][]): NewCard {
	const t = rowsFromCsv(writeCsv(rows));
	return {
		kind: 'table',
		title,
		body: '',
		meta: JSON.stringify({ columns: t.columns }),
		rows: t.rows.map((r) => JSON.stringify(r))
	};
}

function cellText(cell: Tokens.TableCell): string {
	// A cell that is only a link becomes its address, so URL columns are found.
	const only = cell.tokens.length === 1 ? cell.tokens[0] : null;
	if (only?.type === 'link') return (only as Tokens.Link).href;
	return unescapeMarkdown(cell.text).trim();
}

const isTaskList = (t: Token): t is Tokens.List =>
	t.type === 'list' && (t as Tokens.List).items.every((i) => i.task);

/**
 * A task list's rows, in order. A checklist has one level, so a task nested
 * in another follows it as an item of its own; anything else under an item
 * is its note.
 */
function taskRows(list: Tokens.List): string[] {
	return list.items.flatMap((item) => {
		const [first, ...rest] = item.tokens.filter((t) => t.type !== 'checkbox');
		const own = first && first.type !== 'list' ? first : null;
		const under = own ? rest : first ? [first, ...rest] : [];
		const note = under
			.filter((t) => !isTaskList(t))
			.map((t) => t.raw)
			.join('')
			.split('\n')
			.map((l) => l.trim())
			.join('\n');
		const text = (own?.raw ?? '').replace(/^\[[ xX]\]\s*/, '');
		return [
			checklistCells({
				text: unescapeMarkdown(text).trim(),
				done: !!item.checked,
				note: unescapeMarkdown(note)
			}),
			...under.filter(isTaskList).flatMap(taskRows)
		];
	});
}

/** A notebook's title and cards from Markdown. */
export function cardsFromMarkdown(
	markdown: string,
	fallbackTitle: string
): { title: string; cards: NewCard[] } {
	const tokens = new Marked({ gfm: true }).lexer(markdown);
	let title = fallbackTitle;
	const cards: NewCard[] = [];
	let cardTitle = '';
	let text: string[] = [];
	const flush = () => {
		const body = text.join('').trim();
		// A heading with nothing under it is a card still to be written.
		if (body || cardTitle)
			cards.push({ kind: 'text', title: cardTitle, body, meta: '{}', rows: null });
		text = [];
		cardTitle = '';
	};
	const titled = () => {
		const t = cardTitle;
		cardTitle = '';
		return t;
	};
	let first = true;
	for (const tok of tokens as Token[]) {
		if (tok.type === 'heading' && (tok as Tokens.Heading).depth === 1 && first) {
			title = unescapeMarkdown((tok as Tokens.Heading).text).trim() || title;
			first = false;
			continue;
		}
		first = false;
		if (tok.type === 'heading' && (tok as Tokens.Heading).depth === 2) {
			flush();
			cardTitle = unescapeMarkdown((tok as Tokens.Heading).text).trim();
			continue;
		}
		if (tok.type === 'table') {
			const t = tok as Tokens.Table;
			const before = cardTitle;
			if (text.join('').trim()) {
				cardTitle = '';
				const keep = before;
				flush();
				cardTitle = keep;
			}
			cards.push(
				tableCard(titled(), [t.header.map(cellText), ...t.rows.map((r) => r.map(cellText))])
			);
			continue;
		}
		if (isTaskList(tok)) {
			if (text.join('').trim()) {
				const keep = cardTitle;
				cardTitle = '';
				flush();
				cardTitle = keep;
			}
			cards.push({
				kind: 'checklist',
				title: titled(),
				body: '',
				meta: '{}',
				rows: taskRows(tok)
			});
			continue;
		}
		text.push(tok.raw);
	}
	flush();
	return { title, cards };
}

/** A file's name without its folder or extension. */
export function baseName(path: string): string {
	const name = path.split(/[\\/]/).pop() ?? path;
	return name.replace(/\.[^.]+$/, '') || name;
}

type Sheet = { name: string; rows: string[][] };

/** How to read a file to import: from a path here, or from a browser's pick. */
interface ImportSource {
	/** Its name, for the title and the type. */
	name: string;
	text(): Promise<string>;
	sheets(): Promise<Sheet[]>;
}

function pathSource(path: string): ImportSource {
	return {
		name: path,
		text: () => invoke<string>('notebook_import_text', { path }),
		sheets: () => invoke<Sheet[]>('notebook_import_xlsx', { path })
	};
}

/** A browser reads text itself; the desktop app reads a spreadsheet's sheets. */
function browserSource(file: File): ImportSource {
	return {
		name: file.name,
		text: () => file.text(),
		sheets: () => uploadFile<Sheet[]>('notebook-sheets', file)
	};
}

/** The cards a file becomes, and the notebook title it suggests. */
export function cardsFromFile(path: string): Promise<{ title: string; cards: NewCard[] }> {
	return cardsFrom(pathSource(path));
}

async function cardsFrom(src: ImportSource): Promise<{ title: string; cards: NewCard[] }> {
	const ext = src.name.toLowerCase().split('.').pop() ?? '';
	const name = baseName(src.name);
	if (ext === 'md' || ext === 'markdown' || ext === 'txt') {
		return cardsFromMarkdown(await src.text(), name);
	}
	if (ext === 'csv' || ext === 'tsv') {
		let text = await src.text();
		if (ext === 'tsv')
			text = writeCsv(
				text
					.split(/\r?\n/)
					.filter(Boolean)
					.map((l) => l.split('\t'))
			);
		const t = rowsFromCsv(text);
		return {
			title: name,
			cards: [
				{
					kind: 'table',
					title: name,
					body: '',
					meta: JSON.stringify({ columns: t.columns }),
					rows: t.rows.map((r) => JSON.stringify(r))
				}
			]
		};
	}
	if (ext === 'xlsx' || ext === 'xls' || ext === 'ods') {
		const sheets = await src.sheets();
		return { title: name, cards: sheets.map((s) => tableCard(s.name, s.rows)) };
	}
	throw new Error(`${name}.${ext} isn't a file notebooks can import.`);
}

const FILTERS = [
	{
		name: 'Markdown, CSV or spreadsheet',
		extensions: ['md', 'markdown', 'txt', 'csv', 'tsv', 'xlsx', 'xls', 'ods']
	}
];

/**
 * Pick files and import them: into `notebookId` when given, else each as a
 * new notebook. Returns the notebook last imported into, or null.
 */
export async function importFiles(notebookId: string | null): Promise<string | null> {
	let sources: ImportSource[];
	if (isTauriRuntime()) {
		const picked = await open({ multiple: true, filters: FILTERS });
		if (!picked) return null;
		sources = (Array.isArray(picked) ? picked : [picked]).map(pathSource);
	} else {
		const accept = FILTERS[0].extensions.map((e) => `.${e}`).join(',');
		sources = (await pickBrowserFiles({ multiple: true, accept })).map(browserSource);
		if (sources.length === 0) return null;
	}
	let last: string | null = null;
	for (const src of sources) {
		try {
			const { title, cards } = await cardsFrom(src);
			const source: NotebookSource = { kind: 'import', label: src.name.split(/[\\/]/).pop() };
			const target = notebookId ?? (await api.createNotebook(title)).id;
			for (const card of cards) await api.addCard(target, card, source);
			last = target;
		} catch (e) {
			showToast(`Import failed: ${errMessage(e)}`, { kind: 'error' });
		}
	}
	return last;
}
