import { describe, it, expect, vi, beforeEach } from 'vitest';
import type { NotebookCard } from '#lib/notebooks/api.ts';
import { getSettings, updateSettings } from '#lib/stores/settings.ts';

const api = vi.hoisted(() => ({
	getCard: vi.fn(),
	getRows: vi.fn(),
	getNotebook: vi.fn(),
	listNotebooks: vi.fn(),
	addCard: vi.fn(),
	updateCard: vi.fn()
}));

vi.mock('#lib/notebooks/api.ts', async (orig) => ({
	...(await orig<typeof import('#lib/notebooks/api.ts')>()),
	...api
}));
vi.mock('#lib/notebooks/source.ts', () => ({
	appLookups: async () => ({}),
	sourceFromToolContext: async () => ({ kind: 'chat', ref: 'c1', label: 'Budget' })
}));
vi.mock('#lib/stores/notebooks.svelte.ts', () => ({ emitNotebookChanged: vi.fn() }));

import { executeTool, getToolSchemas, type ToolSchemaOpts } from './registry';
import './notebook';
import { chartArgSchema, chartOutline, specFromArg } from './_notebookChart';
import { chartTypes } from '#lib/notebooks/charts/registry.ts';
import { parseSpec } from '#lib/notebooks/charts/spec.ts';
import type { ToolContext } from './types';

const base = {
	notebook_id: 'n1',
	position: 1,
	body: '',
	version: 1,
	source: '{"kind":"user"}',
	created_at: 0,
	updated_at: 0,
	deleted_at: null
};

const budget: NotebookCard = {
	...base,
	id: 't1',
	kind: 'table',
	title: 'Budget',
	meta: JSON.stringify({
		columns: [
			{ id: 'month', name: 'Month', type: 'date' },
			{ id: 'what', name: 'What', type: 'text' },
			{ id: 'spend', name: 'Spend', type: 'currency', currency: 'USD' }
		]
	}),
	row_count: 3,
	rows: [
		{ id: 'r1', position: 1, cells: '{"month":"2026-01-05","what":"Rent","spend":900}' },
		{ id: 'r2', position: 2, cells: '{"month":"2026-01-20","what":"Food","spend":300}' },
		{ id: 'r3', position: 3, cells: '{"month":"2026-02-03","what":"Rent","spend":900}' }
	]
};
const notes: NotebookCard = {
	...base,
	id: 't2',
	kind: 'text',
	title: 'Notes',
	meta: '{}',
	row_count: 0,
	rows: []
};

const ctx = { workingDir: null, shellMode: false, codeMode: false } as unknown as ToolContext;

beforeEach(() => {
	vi.clearAllMocks();
	api.listNotebooks.mockResolvedValue([{ id: 'n1', title: 'Money', tags: [] }]);
	api.getNotebook.mockImplementation(async () => ({
		notebook: { id: 'n1', title: 'Money', tags: [] },
		cards: [budget, notes, ...added]
	}));
	added.length = 0;
	api.addCard.mockImplementation(async (_nb: string, card: NotebookCard) => {
		const c = { ...base, ...card, id: 'ch1', row_count: 0, rows: [] } as NotebookCard;
		added.push(c);
		return c;
	});
});
const added: NotebookCard[] = [];

describe('chart argument', () => {
	it('lists every registered chart type', () => {
		const props = chartArgSchema().properties as Record<string, { enum?: string[] }>;
		expect(props.type.enum).toEqual(chartTypes().map((t) => t.id));
	});

	it('is offered on add and edit', () => {
		const prev = { notebooksTab: getSettings().notebooksTab, leanMode: getSettings().leanMode };
		updateSettings({ notebooksTab: true, leanMode: false });
		try {
			const schemas = getToolSchemas({
				hasWorkingDir: false,
				deepResearch: false,
				visionSupported: true,
				interactive: true
			} as ToolSchemaOpts);
			for (const name of ['notebook_add_card', 'notebook_edit_card']) {
				const s = schemas.find((x) => x.function.name === name);
				expect(s).toBeDefined();
				expect(JSON.stringify(s!.function.parameters)).toContain('"chart"');
			}
		} finally {
			updateSettings(prev);
		}
	});

	it('finds the table and columns by name, any case', () => {
		const s = specFromArg(
			{ table: 'budget', type: 'bar', inputs: { label: 'what', values: 'SPEND' } },
			[budget]
		);
		expect(s).toMatchObject({
			table: 't1',
			tableTitle: 'Budget',
			inputs: { label: 'what', values: ['spend'] }
		});
	});

	it('uses the only table when none is named', () => {
		expect(specFromArg({ type: 'pie' }, [budget, notes]).table).toBe('t1');
	});

	it('says which tables there are when the name is wrong', () => {
		expect(() => specFromArg({ table: 'Costs' }, [budget])).toThrow(/Tables: t1 "Budget"/);
	});

	it('refuses a column of the wrong type, naming what fits', () => {
		expect(() => specFromArg({ table: 'Budget', inputs: { values: 'What' } }, [budget])).toThrow(
			/takes a Number or Currency column; "What" is Text/
		);
	});

	it('refuses an input the type has no use for', () => {
		expect(() => specFromArg({ type: 'pie', inputs: { size: 'Spend' } }, [budget])).toThrow(
			/no input "size"; it takes label, value/
		);
	});

	it('keeps what an edit leaves out, and turns grouping off with none', () => {
		const first = specFromArg(
			{ type: 'bar', inputs: { label: 'Month', values: 'Spend' }, group: 'sum', dates: 'month' },
			[budget]
		);
		const line = specFromArg({ type: 'line' }, [budget], first);
		expect(line).toMatchObject({
			type: 'line',
			inputs: { label: 'month', values: ['spend'] },
			group: { on: true, summary: 'sum', dates: 'month' }
		});
		expect(specFromArg({ group: 'none' }, [budget], line).group.on).toBe(false);
	});
});

describe('chartOutline', () => {
	it('gives the settings and the summed-up numbers', async () => {
		const spec = specFromArg(
			{ inputs: { label: 'Month', values: 'Spend' }, group: 'sum', dates: 'month' },
			[budget]
		);
		const card = {
			...base,
			id: 'ch1',
			kind: 'chart',
			title: 'Monthly',
			meta: JSON.stringify(spec),
			row_count: 0,
			rows: []
		} as NotebookCard;
		const out = await chartOutline(card, [budget, card]);
		expect(out).toContain(
			'[ch1] chart "Monthly" — bar of "Budget" (t1) · label: Month · values: Spend · grouped: sum, dates by month'
		);
		expect(out).toMatch(/Month,Spend\n.*2026.*,1200\n.*2026.*,900/);
	});

	it('gives a grouped pie its sums, not its labels twice', async () => {
		const spec = specFromArg(
			{ type: 'pie', inputs: { label: 'What', value: 'Spend' }, group: 'sum' },
			[budget]
		);
		const card = {
			...base,
			id: 'ch2',
			kind: 'chart',
			title: '',
			meta: JSON.stringify(spec),
			row_count: 0,
			rows: []
		} as NotebookCard;
		const out = await chartOutline(card, [budget, card]);
		expect(out).toContain('What,Spend\nRent,1800\nFood,300');
	});

	it('says why it can’t draw', async () => {
		const card = {
			...base,
			id: 'ch1',
			kind: 'chart',
			title: '',
			meta: JSON.stringify({ table: 'gone', tableTitle: 'Old' }),
			row_count: 0,
			rows: []
		} as NotebookCard;
		expect(await chartOutline(card, [])).toContain('Its table “Old” was deleted.');
	});
});

describe('notebook tools with charts', () => {
	it('add a bar chart, change it to a line, and read it back', async () => {
		const add = await executeTool(
			'notebook_add_card',
			{
				notebook: 'n1',
				kind: 'chart',
				title: 'Spend',
				chart: {
					table: 'Budget',
					type: 'bar',
					inputs: { label: 'What', values: 'Spend' },
					group: 'sum'
				}
			},
			ctx
		);
		expect(add.result).toContain('Added chart card ch1');
		expect(add.result).toMatch(/What,Spend\nRent,1800\nFood,300/);
		const stored = parseSpec((api.addCard.mock.calls[0][1] as NotebookCard).meta);
		expect(stored.inputs).toEqual({ label: 'what', values: ['spend'] });

		api.getCard.mockResolvedValue(added[0]);
		api.updateCard.mockImplementation(async (id: string, _v: number, patch: { meta: string }) => ({
			...added[0],
			meta: patch.meta,
			version: 2
		}));
		const edit = await executeTool(
			'notebook_edit_card',
			{ card: 'ch1', chart: { type: 'line' } },
			ctx
		);
		expect(edit.result).toContain('Changed card ch1.');
		const meta = parseSpec(api.updateCard.mock.calls[0][2].meta);
		expect(meta).toMatchObject({ type: 'line', inputs: { label: 'what', values: ['spend'] } });
		expect(meta.group.on).toBe(true);
	});

	it('refuses chart on a card that isn’t a chart', async () => {
		api.getCard.mockResolvedValue(notes);
		const out = await executeTool(
			'notebook_edit_card',
			{ card: 't2', chart: { type: 'pie' } },
			ctx
		);
		expect(out.result).toMatch(/only chart cards take chart/);
	});
});
