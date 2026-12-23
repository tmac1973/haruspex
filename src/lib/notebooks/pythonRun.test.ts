import { describe, it, expect, vi, beforeEach } from 'vitest';
import type { NotebookCard } from '#lib/notebooks/api.ts';

const py = vi.hoisted(() => ({ runPython: vi.fn() }));
vi.mock('#lib/sandbox/sandbox.ts', () => py);
vi.mock('#lib/sandbox/availability.ts', () => ({ pythonRuntimeMissing: () => false }));
vi.mock('#lib/stores/settings.ts', async (importOriginal) =>
	(await import('#lib/testing/settings.ts')).mockSettingsModule(importOriginal, {
		settings: () => ({ sandboxEnabled: true, sandboxTimeoutSeconds: 60 })
	})
);
vi.mock('#lib/notebooks/api.ts', async (orig) => ({
	...(await orig<typeof import('#lib/notebooks/api.ts')>()),
	getRows: vi.fn()
}));

import {
	cardScript,
	isStale,
	keepArtifacts,
	prelude,
	RESULT_MARK,
	runPythonCard,
	splitResult,
	tableSpecs
} from './pythonRun';

function card(over: Partial<NotebookCard>): NotebookCard {
	return {
		id: 'c',
		notebook_id: 'n1',
		position: 1,
		kind: 'table',
		title: 'Speakers',
		body: '',
		meta: JSON.stringify({
			columns: [
				{ id: 'name', name: 'Name', type: 'text' },
				{ id: 'price', name: 'Price', type: 'currency' }
			]
		}),
		version: 2,
		source: '{"kind":"user"}',
		created_at: 0,
		updated_at: 0,
		deleted_at: null,
		row_count: 1,
		rows: [{ id: 'r1', position: 1, cells: '{"name":"JBL","price":129}' }],
		...over
	};
}

const ok = (over: Record<string, unknown> = {}) => ({
	stdout: '',
	stderr: '',
	result: '',
	error: null,
	artifacts: 0,
	artifactsList: [],
	notes: [],
	duration_ms: 5,
	...over
});

describe('python cards', () => {
	beforeEach(() => {
		py.runPython.mockReset();
	});

	it('names tables by title, numbering repeats', async () => {
		const specs = await tableSpecs([
			card({ id: 'a' }),
			card({ id: 'b' }),
			card({ id: 'p', kind: 'python' })
		]);
		expect(specs.map((s) => s.name)).toEqual(['Speakers', 'Speakers (2)']);
		expect(specs[0].rows).toEqual([{ name: 'JBL', price: 129 }]);
	});

	it('numbers columns that share a name, since pandas gives two of one name as a table', async () => {
		const columns = ['Price', 'Price', 'Price (2)', 'Name'].map((name, i) => ({
			id: `c${i}`,
			name,
			type: 'number'
		}));
		const [spec] = await tableSpecs([card({ meta: JSON.stringify({ columns }) })]);
		// The same case is in core's python_card.rs.
		expect(spec.columns.map((c) => c.name)).toEqual(['Price', 'Price (3)', 'Price (2)', 'Name']);
	});

	it('hands the tables over as a JSON string literal', async () => {
		const code = prelude(await tableSpecs([card({ title: 'Say "hi"\n' })]));
		const literal = /_nb_json\.loads\((.*)\)\)/.exec(code)?.[1] ?? '';
		expect(JSON.parse(JSON.parse(literal))[0].name).toBe('Say "hi"');
		expect(code).toContain('pd.to_numeric');
	});

	it('runs the tables, the code and the result as one script, since each run starts afresh', async () => {
		py.runPython.mockResolvedValueOnce(
			ok({ stdout: `hello\n${RESULT_MARK}Name,Price\nJBL,129\n` })
		);
		const t = card({ id: 't' });
		const out = await runPythonCard(card({ id: 'p', kind: 'python', body: 'print("hello")' }), [t]);
		expect(py.runPython).toHaveBeenCalledTimes(1);
		const [id, script] = py.runPython.mock.calls[0];
		expect(id).toBe('notebook-n1');
		expect(script).toContain('tables = _nb_frames(');
		expect(script).toContain('_nb_code = "print(\\"hello\\")"');
		expect(script).toContain('exec(compile(_nb_code, "<card>", "exec"), globals())');
		expect(out.stdout).toBe('hello\n');
		expect(out.result).toBe('hello');
		expect(out.result_csv).toBe('Name,Price\nJBL,129\n');
		expect(out.read_versions).toEqual({ t: 2 });
	});

	it('takes the result CSV from after the last mark only', () => {
		expect(splitResult('plain\n')).toEqual({ stdout: 'plain\n' });
		expect(splitResult(`a${RESULT_MARK}x,y\n1,2\n`)).toEqual({ stdout: 'a', csv: 'x,y\n1,2\n' });
		expect(splitResult(`a${RESULT_MARK}`)).toEqual({ stdout: 'a', csv: undefined });
		expect(cardScript([], 'x = 1')).toContain('_nb_code = "x = 1"');
	});

	it('is stale once a table it read changes', () => {
		const out = { read_versions: { t: 2 } } as unknown as Parameters<typeof isStale>[0];
		expect(isStale(out, [card({ id: 't', version: 2 })])).toBe(false);
		expect(isStale(out, [card({ id: 't', version: 3 })])).toBe(true);
	});

	it('leaves out pictures over 2 MB', () => {
		const big = { kind: 'image' as const, mime: 'image/png', dataUrl: 'x'.repeat(3 * 1024 * 1024) };
		const small = { kind: 'image' as const, mime: 'image/png', dataUrl: 'x' };
		const { kept, notes } = keepArtifacts([big, small]);
		expect(kept).toEqual([small]);
		expect(notes[0]).toMatch(/2 MB/);
	});
});
