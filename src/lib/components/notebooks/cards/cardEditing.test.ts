import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { mount, unmount, type Component } from 'svelte';
import { fireEvent, screen } from '@testing-library/svelte';
import { invoke } from '@tauri-apps/api/core';
import { invokeRouter } from '#lib/testing/invoke.ts';
import type { NotebookCard } from '#lib/notebooks/api.ts';
import type { CardViewProps } from '#lib/notebooks/cardKinds.ts';
import type { PythonOutput } from '#lib/notebooks/pythonRun.ts';

/** Stands in for CodeMirror: holds the text, and `type` is the user typing. */
const editor = vi.hoisted(() => ({
	value: '',
	change: (() => {}) as (v: string) => void,
	open: false
}));
vi.mock('#lib/editor/codemirror.ts', () => ({
	createEditor: (_host: HTMLElement, o: { doc: string; onChange: (v: string) => void }) => {
		Object.assign(editor, { value: o.doc, change: o.onChange, open: true });
		return {
			getValue: () => editor.value,
			setValue(v: string) {
				if (v === editor.value) return;
				editor.value = v;
				o.onChange(v);
			},
			focus() {},
			destroy: () => (editor.open = false)
		};
	}
}));
vi.mock('#lib/stores/settings.ts', async (importOriginal) =>
	(await import('#lib/testing/settings.ts')).mockSettingsModule(importOriginal, {
		settings: () => ({ sandboxEnabled: true })
	})
);
const python = vi.hoisted(() => ({ run: vi.fn() }));
vi.mock('#lib/notebooks/pythonRun.ts', async (importOriginal) => ({
	...(await importOriginal<typeof import('#lib/notebooks/pythonRun.ts')>()),
	pythonUnavailable: () => null,
	runPythonCard: python.run
}));

import TextCard from './TextCard.svelte';
import PythonCard from './PythonCard.svelte';
import TableCard from './TableCard.svelte';
import ChecklistCard from './ChecklistCard.svelte';
import * as store from '#lib/stores/notebooks.svelte.ts';
import { dismissToast, getToasts } from '#lib/stores/toasts.svelte.ts';

let db: NotebookCard;
/** While set, a card save waits for it. */
let slow: Promise<void> | null;
let view: ReturnType<typeof mount> | null;

const type = (v: string) => {
	editor.value = v;
	editor.change(v);
};
const settle = () => vi.advanceTimersByTimeAsync(5);
const autosave = () => vi.advanceTimersByTimeAsync(1100);
const told = () => getToasts().some((t) => /changed elsewhere/.test(t.message));
const clash = () => screen.queryByText('This card changed elsewhere.');

/** The card in the fake database, open in the store and shown by `component`. */
async function show(component: Component<CardViewProps>, over: Partial<NotebookCard>) {
	db = {
		id: crypto.randomUUID(),
		notebook_id: 'n',
		position: 1,
		kind: 'text',
		title: '',
		body: 'first',
		meta: '{}',
		version: 1,
		source: '{"kind":"user"}',
		created_at: 0,
		updated_at: 0,
		deleted_at: null,
		row_count: over.rows?.length ?? 0,
		rows: [],
		...over
	};
	await store.openNotebook('n');
	reopen(component);
	await settle();
}

function reopen(component: Component<CardViewProps>) {
	view = mount(component, {
		target: document.body,
		props: {
			get card() {
				return store.getOpenNotebook()!.cards[0];
			}
		}
	});
}

async function close() {
	if (view) await unmount(view);
	view = null;
	await settle();
}

/** An agent changes the card; `heard` says whether the window knows yet. */
async function agentWrites(change: Partial<NotebookCard>, heard = true) {
	db = { ...db, ...change, version: db.version + 1 };
	if (heard) store.emitNotebookChanged('n', [db.id]);
	await settle();
}

beforeEach(() => {
	vi.useFakeTimers();
	slow = null;
	getToasts().forEach((t) => dismissToast(t.id));
	const write = async (expected: unknown, change: Partial<NotebookCard>) => {
		if (slow) await slow;
		if (expected !== db.version) throw 'conflict';
		db = { ...db, ...change, version: db.version + 1 };
		return structuredClone(db);
	};
	vi.mocked(invoke).mockImplementation(
		invokeRouter({
			notebook_list: [],
			notebook_link_status_get: [],
			notebook_get: () => ({
				notebook: { id: 'n', title: 'N', tags: [], links_checked_at: Date.now() },
				cards: [structuredClone(db)]
			}),
			notebook_card_update: (a) =>
				write(a!.expectedVersion, {
					body: (a!.body as string | null) ?? db.body,
					meta: (a!.meta as string | null) ?? db.meta
				}),
			notebook_rows_apply: (a) => {
				const ops = a!.ops as { row_id: string; cells: string }[];
				return write(a!.expectedVersion, {
					rows: db.rows.map((r) => {
						const op = ops.find((o) => o.row_id === r.id);
						return op ? { ...r, cells: op.cells } : r;
					})
				});
			}
		})
	);
});

afterEach(async () => {
	await close();
	vi.useRealTimers();
});

describe('a text card', () => {
	async function edit() {
		await show(TextCard, {});
		await fireEvent.click(screen.getByText('Edit'));
		await settle();
		expect(editor.open).toBe(true);
	}

	it('saves a second after typing stops', async () => {
		await edit();
		type('mine');
		await autosave();
		expect(db.body).toBe('mine');
		expect(clash()).toBeNull();
	});

	it("keeps an agent's change and the typing until one is picked", async () => {
		await edit();
		type('first, and mine');
		await agentWrites({ body: 'from the agent' });
		await autosave();
		expect(db.body).toBe('from the agent');
		expect(editor.value).toBe('first, and mine');
		expect(clash()).not.toBeNull();
		screen.getByText('from the agent');

		await fireEvent.click(screen.getByText('Save mine'));
		await settle();
		expect(db.body).toBe('first, and mine');
		expect(clash()).toBeNull();
	});

	it('takes the other version when asked', async () => {
		await edit();
		type('mine');
		await agentWrites({ body: 'from the agent' });
		await fireEvent.click(screen.getByText('Use the other'));
		await autosave();
		expect(editor.value).toBe('from the agent');
		expect(db).toMatchObject({ body: 'from the agent', version: 2 });
	});

	it('shows a change in an editor nothing was typed in', async () => {
		await edit();
		await agentWrites({ body: 'from the agent' });
		expect(editor.value).toBe('from the agent');
		expect(clash()).toBeNull();
		type('from the agent, and mine');
		await autosave();
		expect(db.body).toBe('from the agent, and mine');
	});

	it('saves typing over a change to the title alone', async () => {
		await edit();
		type('mine');
		await agentWrites({ title: 'New' });
		await autosave();
		expect(db).toMatchObject({ title: 'New', body: 'mine' });
		type('mine again');
		await agentWrites({ title: 'Newer' }, false);
		await autosave();
		expect(db).toMatchObject({ title: 'Newer', body: 'mine again' });
	});

	it('stays open with the typing when Done meets a change made elsewhere', async () => {
		await edit();
		type('a long paragraph');
		await agentWrites({ body: 'from the agent' }, false);
		await fireEvent.click(screen.getByText('Done'));
		await settle();
		expect(told()).toBe(true);
		expect(db.body).toBe('from the agent');
		expect(editor).toMatchObject({ open: true, value: 'a long paragraph' });
		expect(clash()).not.toBeNull();
	});

	it('does not clash with its own save when Done follows it', async () => {
		await edit();
		type('mine');
		let go = () => {};
		slow = new Promise((r) => (go = r));
		await fireEvent.focusOut(document.querySelector('.editor')!);
		await fireEvent.click(screen.getByText('Done'));
		go();
		await settle();
		expect(db.body).toBe('mine');
		expect(told()).toBe(false);
		expect(editor.open).toBe(false);
	});

	it('brings back typing that was not saved when the card was closed', async () => {
		await edit();
		type('mine');
		await agentWrites({ body: 'from the agent' });
		await close();
		expect(db.body).toBe('from the agent');
		reopen(TextCard);
		await settle();
		expect(editor).toMatchObject({ open: true, value: 'mine' });
		expect(clash()).not.toBeNull();
	});
});

describe('a Python card', () => {
	const output = {
		stdout: 'hello',
		artifacts: [],
		notes: [],
		ran_at: 0
	} as unknown as PythonOutput;

	it("keeps a run's output when the code is edited while it runs", async () => {
		await show(PythonCard, { kind: 'python', body: 'slow()' });
		let finish: (o: PythonOutput) => void = () => {};
		python.run.mockReturnValueOnce(new Promise((r) => (finish = r)));
		await fireEvent.click(screen.getByText('▶ Run'));
		await settle();
		type('slow() # edited');
		await autosave();
		expect(db.body).toBe('slow() # edited');
		finish(output);
		await settle();
		expect(JSON.parse(db.meta).output).toMatchObject({ stdout: 'hello' });
		expect(db.body).toBe('slow() # edited');
		expect(told()).toBe(false);
	});

	it("keeps an agent's change and the typing until one is picked", async () => {
		await show(PythonCard, { kind: 'python', body: 'a = 1' });
		type('a = 2');
		await agentWrites({ body: 'a = 3' });
		await autosave();
		expect(db.body).toBe('a = 3');
		expect(editor.value).toBe('a = 2');
		await fireEvent.click(screen.getByText('Save mine'));
		await settle();
		expect(db.body).toBe('a = 2');
	});
});

describe('rows', () => {
	const row = (cells: object) => ({ id: 'r1', position: 1, cells: JSON.stringify(cells) });

	it('a table cell keeps what was typed when it could not be saved', async () => {
		await show(TableCard, {
			kind: 'table',
			meta: JSON.stringify({ columns: [{ id: 'a', name: 'A', type: 'text' }] }),
			rows: [row({ a: 'old' })]
		});
		await fireEvent.click(screen.getByText('old'));
		await fireEvent.input(screen.getByLabelText('A'), { target: { value: 'typed' } });
		await agentWrites({ rows: [row({ a: 'agent' })] }, false);
		await fireEvent.keyDown(screen.getByLabelText('A'), { key: 'Enter' });
		await settle();
		expect(told()).toBe(true);
		expect(JSON.parse(db.rows[0].cells)).toEqual({ a: 'agent' });
		expect(screen.getByLabelText<HTMLInputElement>('A').value).toBe('typed');
	});

	it('a checklist item and its note keep what was typed when they could not be saved', async () => {
		await show(ChecklistCard, { kind: 'checklist', rows: [row({ text: 'old', note: 'n' })] });
		for (const label of ['Item', 'Note']) {
			const box = screen.getByLabelText<HTMLInputElement>(label);
			await fireEvent.input(box, { target: { value: 'typed' } });
			await agentWrites({}, false);
			await fireEvent.blur(box);
			await settle();
			expect(screen.getByLabelText<HTMLInputElement>(label).value).toBe('typed');
		}
		expect(JSON.parse(db.rows[0].cells)).toEqual({ text: 'old', note: 'n' });
	});
});
