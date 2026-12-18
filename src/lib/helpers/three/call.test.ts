import { beforeEach, describe, expect, it, vi } from 'vitest';

const runner = vi.hoisted(() => ({ runBuildModule: vi.fn() }));
vi.mock('#lib/helpers/three/runModule.ts', () => runner);
const glb = vi.hoisted(() => ({ checkGlb: vi.fn() }));
vi.mock('#lib/glb/check.ts', () => glb);

import { runCheck3d, type Check3dHost } from './call';

const GLB = new Uint8Array([1, 2, 3]);
const enc = (s: string) => [...new TextEncoder().encode(s)];

function fakeHost(files: Map<string, number[]>): Check3dHost {
	return {
		read: async (path) => {
			const f = files.get(path);
			if (!f) throw 'No such file';
			return f;
		},
		write: async (path, bytes) => {
			files.set(path, [...bytes]);
			return null;
		},
		cwd: '/proj',
		runFrame: async () => {},
		attachSheet: () => false
	};
}

const clean = {
	bytes: GLB,
	report: {},
	text: 'Size: 1 m',
	png: 'png',
	invalid: [],
	clipProblems: []
};

let files: Map<string, number[]>;
beforeEach(() => {
	files = new Map([['/proj/a.js', enc('export default (T) => new T.Group();')]]);
	runner.runBuildModule.mockReset().mockResolvedValue({ glb: GLB, errors: [], missingTracks: [] });
	glb.checkGlb.mockReset().mockResolvedValue(clean);
});

describe('runCheck3d’s ok', () => {
	it('is true for a clean check', async () => {
		const reply = await runCheck3d({ path: 'a.js' }, fakeHost(files));
		expect(reply).toMatchObject({ ok: true, problems: [], png: 'png' });
		expect(files.get('/proj/a.glb')).toEqual([...GLB]);
	});

	it('is false when the module throws, with its line', async () => {
		runner.runBuildModule.mockResolvedValue({
			glb: null,
			errors: [{ kind: 'error', message: 'x is not defined', line: 3, file: 'build' }],
			missingTracks: []
		});
		const reply = await runCheck3d({ path: 'a.js' }, fakeHost(files));
		expect(reply).toMatchObject({ ok: false, problems: ['- line 3: x is not defined'] });
	});

	it('is false when the GLB check fails', async () => {
		glb.checkGlb.mockResolvedValue({ problems: ['The GLB has no meshes.'] });
		const reply = await runCheck3d({ path: 'a.js' }, fakeHost(files));
		expect(reply).toMatchObject({ ok: false, problems: ['- The GLB has no meshes.'] });
	});

	it('is false for validator lines, clip problems and dropped tracks', async () => {
		glb.checkGlb.mockResolvedValue({
			...clean,
			invalid: ['- ACCESSOR_MAX_MISMATCH (2): in Body'],
			clipProblems: ['Clip "Walk": off the floor by 4 cm at 0.5 s.']
		});
		runner.runBuildModule.mockResolvedValue({ glb: GLB, errors: [], missingTracks: ['Tail'] });
		const reply = await runCheck3d({ path: 'a.js' }, fakeHost(files));
		if ('error' in reply) throw new Error(reply.error);
		expect(reply.ok).toBe(false);
		expect(reply.problems).toHaveLength(3);
		expect(reply.problems[2]).toBe('- Clip "Walk": off the floor by 4 cm at 0.5 s.');
	});
});

describe('runCheck3d native Three.js mode (glb: false)', () => {
	const nativeChecked = {
		report: { animations: [] },
		text: 'Size: 1.00 × 2.00 × 1.00 m',
		png: 'native-png',
		clipProblems: []
	};

	it('inspects directly without writing a .glb or calling checkGlb', async () => {
		runner.runBuildModule.mockResolvedValue({
			glb: null,
			checked: nativeChecked,
			errors: [],
			missingTracks: [],
			clamped: null
		});
		const attached: string[] = [];
		const host: Check3dHost = {
			...fakeHost(files),
			attachSheet: (p) => {
				attached.push(p);
				return true;
			}
		};
		const reply = await runCheck3d({ path: 'a.js', glb: false, export: 'createHero' }, host);
		expect(reply).toMatchObject({ ok: true, problems: [], png: 'native-png' });
		if ('error' in reply) throw new Error(reply.error);
		expect(reply.text.split('\n')[0]).toBe('Checked a.js (native Three.js, no GLB written).');
		expect(files.has('/proj/a.glb')).toBe(false);
		expect(glb.checkGlb).not.toHaveBeenCalled();
		expect(attached).toEqual(['a.js']);
		expect(runner.runBuildModule).toHaveBeenCalledWith(
			expect.any(String),
			expect.objectContaining({
				exportName: 'createHero',
				inspect: expect.any(Object)
			})
		);
	});

	it('rejects invalid argument combinations with glb: false or export', async () => {
		const host = fakeHost(files);
		expect(await runCheck3d({ path: 'a.js', glb: false, out: 'a.glb' }, host)).toEqual({
			error: 'Pass either out or glb: false, not both.'
		});
		expect(await runCheck3d({ path: 'a.js', glb: false, ground: true }, host)).toEqual({
			error:
				'height and ground only apply when writing a .glb; with glb: false, scale or ground the object in your module.'
		});
		expect(await runCheck3d({ path: 'a.glb', glb: false }, host)).toEqual({
			error: 'glb: false works only with a .js or .mjs module.'
		});
		expect(await runCheck3d({ path: 'a.glb', export: 'hero' }, host)).toEqual({
			error: 'export works only with a .js or .mjs module.'
		});
	});
});

describe('runCheck3d with history', () => {
	const part = (x: number) => ({ name: 'Body', min: [x, 0, 0], max: [x + 1, 1, 1], triangles: 12 });
	const report = (x: number, hash: string) => ({
		hash,
		triangles: 12,
		height: 1,
		bounds: { size: [1, 1, 1] },
		parts: [part(x)],
		animations: []
	});
	const checked = (x: number, hash: string, extra = {}) => ({
		...clean,
		report: report(x, hash),
		text: 'FULL',
		brief: 'BRIEF',
		...extra
	});
	const marker = '\n[check_3d state] ';

	async function check(args: Record<string, unknown>) {
		const reply = await runCheck3d(args, fakeHost(files));
		if ('error' in reply) throw new Error(reply.error);
		return reply;
	}

	it('gives the brief report on a clean pass, and the snapshot back when asked', async () => {
		glb.checkGlb.mockResolvedValue(checked(0, 'a'));
		const reply = await check({ path: 'a.js', __haruspex_last_check: null });
		const [text, state] = reply.text.split(marker);
		expect(text).toBe('Wrote a.glb.\nBRIEF');
		expect(JSON.parse(state)).toMatchObject({ v: 1, hash: 'a', triangles: 12 });
	});

	it('keeps the full report when something fails', async () => {
		glb.checkGlb.mockResolvedValue(
			checked(0, 'a', { clipProblems: ['Clip "Walk": off the floor by 4 cm at 0.5 s.'] })
		);
		const reply = await check({ path: 'a.js' });
		expect(reply.text).toBe('Wrote a.glb.\nFULL');
	});

	it('says what changed since the last check, after the first line', async () => {
		glb.checkGlb.mockResolvedValue(checked(0, 'a'));
		const first = await check({ path: 'a.js', __haruspex_last_check: null });
		const last = JSON.parse(first.text.split(marker)[1]);
		glb.checkGlb.mockResolvedValue(checked(0.5, 'b'));
		const moved = await check({ path: 'a.js', __haruspex_last_check: last });
		expect(moved.text.split('\n').slice(0, 3)).toEqual([
			'Wrote a.glb.',
			'Since the last check: moved Body (50 cm).',
			'BRIEF'
		]);
		glb.checkGlb.mockResolvedValue(checked(0, 'a'));
		const same = await check({ path: 'a.js', __haruspex_last_check: last });
		expect(same.text.split('\n')[1]).toBe('Nothing changed since the last check.');
	});

	it('sends no snapshot without the history argument, or when the build fails', async () => {
		glb.checkGlb.mockResolvedValue(checked(0, 'a'));
		expect((await check({ path: 'a.js' })).text).not.toContain(marker);
		runner.runBuildModule.mockResolvedValue({
			glb: null,
			errors: [{ kind: 'error', message: 'x is not defined', line: 3, file: 'build' }],
			missingTracks: []
		});
		const failed = await check({ path: 'a.js', __haruspex_last_check: null });
		expect(failed.text).not.toContain(marker);
	});
});
