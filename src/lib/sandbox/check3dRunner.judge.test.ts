import { describe, expect, it, vi } from 'vitest';
import type { JudgeInput, ModelVerdict } from '#lib/models3d/verdict.ts';

const verdict = vi.hoisted(() => ({ judgeModel: vi.fn() }));
vi.mock('#lib/models3d/verdict.ts', () => verdict);

import { runJudgeHeadless, type JudgeRunInput } from '#lib/sandbox/check3dRunner.ts';
import type { ModelEntry } from '#lib/models3d/spec/types.ts';
import { modelFiles } from '#lib/models3d/spec/paths.ts';

type Handler = (url: string, init: RequestInit) => Response | Promise<Response>;

function mockFetch(handler: Handler) {
	return vi.fn<typeof fetch>(async (input, init) => handler(String(input), init ?? {}));
}

const entry: ModelEntry = {
	id: 'crate',
	title: 'Crate',
	description: 'a wooden crate',
	height_m: 1,
	parts: ['Lid'],
	clips: [],
	dir: 'assets/generated/model/crate/'
};

/** As the app sends it: plain paths, no `clipSheet`. */
const input: JudgeRunInput = {
	entry,
	files: {
		build: 'assets/generated/model/crate/crate.js',
		anim: 'assets/generated/model/crate/crate.anim.js',
		glb: 'assets/generated/model/crate/crate.glb',
		sheet: 'assets/generated/model/crate/sheet.png'
	},
	stage: 'create'
};

const done: ModelVerdict = {
	done: true,
	problems: [],
	warnings: ['A warning.'],
	text: 'Wrote assets/generated/model/crate/crate.glb.',
	sheetPng: 'data:image/png;base64,AAAA',
	clipSheets: {},
	bend: null,
	bendPng: null,
	glb: new Uint8Array([103, 108, 84, 70])
};

describe('runJudgeHeadless', () => {
	it('judges over the host, reading through the token, and sends the GLB as base64', async () => {
		const fetchFn = mockFetch(() => new Response(new TextEncoder().encode('export default 1')));
		verdict.judgeModel.mockImplementationOnce(async (judge: JudgeInput) => {
			expect(judge.entry).toEqual(entry);
			expect(judge.stage).toBe('create');
			expect(judge.files.glb).toBe(input.files.glb);
			expect(judge.files.clipSheet('Walk')).toBe(modelFiles(entry).clipSheet('Walk'));
			expect(judge.io.cwd).toBe('/work');
			const bytes = await judge.io.read('/work/assets/generated/model/crate/crate.js');
			expect(new TextDecoder().decode(new Uint8Array(bytes))).toBe('export default 1');
			return done;
		});
		const reply = await runJudgeHeadless(input, { cwd: '/work' }, 'tok', fetchFn);
		expect(reply).toEqual({ ...done, glb: 'Z2xURg==' });
		const [url, init] = fetchFn.mock.calls[0];
		expect(url).toBe('/host/read');
		expect((init?.headers as Record<string, string>)['x-hx-token']).toBe('tok');
		expect(JSON.parse(String(init?.body))).toEqual({
			path: '/work/assets/generated/model/crate/crate.js'
		});
	});

	it('passes on a finished GLB to judge in place of the build module', async () => {
		verdict.judgeModel.mockResolvedValueOnce(done);
		const source = { glb: 'assets/generated/model/crate/crate.rigged.glb' };
		await runJudgeHeadless(
			{ ...input, source },
			{ cwd: '/work' },
			'tok',
			mockFetch(() => new Response())
		);
		expect(verdict.judgeModel.mock.lastCall?.[0].source).toEqual(source);
	});

	it('sends no GLB as null', async () => {
		verdict.judgeModel.mockResolvedValueOnce({
			...done,
			done: false,
			problems: ['build() exported nothing.'],
			sheetPng: null,
			glb: null
		});
		const reply = await runJudgeHeadless(
			input,
			{ cwd: null },
			'tok',
			mockFetch(() => new Response())
		);
		expect(reply).toMatchObject({ done: false, glb: null, sheetPng: null });
	});

	it('turns a throw into an error reply', async () => {
		verdict.judgeModel.mockRejectedValueOnce(new Error('WebGL is gone'));
		const reply = await runJudgeHeadless(
			input,
			{ cwd: '/work' },
			'tok',
			mockFetch(() => new Response())
		);
		expect(reply).toEqual({ error: 'WebGL is gone' });
	});
});
