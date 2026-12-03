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
