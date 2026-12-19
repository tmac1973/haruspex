import { beforeEach, describe, expect, it, vi } from 'vitest';

const files = vi.hoisted(() => new Map<string, number[]>());
const io = vi.hoisted(() => ({
	read: vi.fn(async (path: string) => {
		const f = files.get(path);
		if (!f) throw 'No such file';
		return f;
	}),
	write: vi.fn(async (path: string, bytes: number[], _overwrite: boolean, dryRun: boolean) => {
		if (!dryRun) files.set(path, bytes);
	})
}));
vi.mock('#lib/agent/tools/_assetIo.ts', async (importOriginal) => ({
	...(await importOriginal<typeof import('#lib/agent/tools/_assetIo.ts')>()),
	assetIo: () => io
}));
const runner = vi.hoisted(() => ({ runBuildModule: vi.fn() }));
vi.mock('3d_model_checker_core/three/runModule', () => runner);
const glb = vi.hoisted(() => ({ checkGlb: vi.fn() }));
vi.mock('3d_model_checker_core/glb/check', () => glb);

import { executeTool } from '#lib/agent/tools/index.ts';
import { SHEET_NOTE } from './check-3d';

const GLB = new Uint8Array([103, 108, 84, 70]);
const PNG = 'data:image/png;base64,AA';
const MODULE = 'export default (THREE) => new THREE.Group();';
const enc = (s: string) => [...new TextEncoder().encode(s)];

function ctx(over: Record<string, unknown> = {}) {
	return {
		workingDir: '/proj',
		codeMode: true,
		visionSupported: true,
		pendingImages: [] as { path: string; dataUrl: string }[],
		onProgress: vi.fn(),
		...over
	};
}

function call(args: Record<string, unknown>, c = ctx()) {
	return executeTool('check_3d', args, c as never);
}

beforeEach(() => {
	files.clear();
	io.write.mockClear();
	runner.runBuildModule.mockReset().mockResolvedValue({ glb: GLB, errors: [], missingTracks: [] });
	glb.checkGlb
		.mockReset()
		.mockResolvedValue({ bytes: GLB, report: {}, text: 'Size: 1 m', png: PNG });
});

describe('check_3d under writablePaths', () => {
	it('reports on the model but does not write a GLB left off the list', async () => {
		files.set('/proj/assets/crate.js', enc(MODULE));
		const out = await call(
			{ path: 'assets/crate.js' },
			ctx({ writablePaths: ['assets/crate.js', 'assets/crate.anim.js'] })
		);
		expect(io.write).not.toHaveBeenCalled();
		expect(files.has('/proj/assets/crate.glb')).toBe(false);
		expect(out.result.split('\n')[0]).toBe(
			"Did not write assets/crate.glb: You may write only: assets/crate.js, assets/crate.anim.js. Write assets/crate.glb's content into one of those instead."
		);
		expect(out.result).toContain('Size: 1 m');
	});

	it('writes a GLB on the list', async () => {
		files.set('/proj/assets/crate.js', enc(MODULE));
		const out = await call(
			{ path: 'assets/crate.js' },
			ctx({ writablePaths: ['assets/crate.js', 'assets/crate.glb'] })
		);
		expect(files.get('/proj/assets/crate.glb')).toEqual([...GLB]);
		expect(out.result.split('\n')[0]).toBe('Wrote assets/crate.glb.');
	});
});

describe('check_3d beside a running 3D delegate', () => {
	it('does not write a GLB the delegate holds', async () => {
		const { holdDelegateFiles } = await import('#lib/helpers/three/delegateHolds.ts');
		const release = holdDelegateFiles('/proj', ['assets/crate.glb'], 'Crate');
		try {
			files.set('/proj/assets/crate.js', enc(MODULE));
			const out = await call({ path: 'assets/crate.js' });
			expect(io.write).not.toHaveBeenCalled();
			expect(out.result.split('\n')[0]).toMatch(
				/^Did not write assets\/crate\.glb: assets\/crate\.glb belongs to the 3D delegate "Crate"/
			);
		} finally {
			release();
		}
	});
});

// What the call does with its arguments is the 3D core's to test
// (`3d_model_checker_core`'s call.test.ts); these are the app as its host.
describe('check_3d', () => {
	it('builds a module, writes its GLB beside it and attaches the sheet', async () => {
		files.set('/proj/assets/crate.js', enc(MODULE));
		const c = ctx();
		const out = await call({ path: 'assets/crate.js' }, c);
		expect(runner.runBuildModule.mock.calls[0][0]).toBe(MODULE);
		expect(files.get('/proj/assets/crate.glb')).toEqual([...GLB]);
		expect(out.result).toBe(['Wrote assets/crate.glb.', 'Size: 1 m', SHEET_NOTE].join('\n'));
		expect(out.thumbDataUrl).toBe(PNG);
		expect(c.pendingImages).toEqual([{ path: 'assets/crate.glb', dataUrl: PNG }]);
	});

	it('refuses in a read-only session before running anything', async () => {
		files.set('/proj/a.js', enc(MODULE));
		const out = await call({ path: 'a.js' }, ctx({ codeReadOnly: true }));
		expect(out.result).toMatch(/read-only/);
		expect(runner.runBuildModule).not.toHaveBeenCalled();
	});

	it('leaves the sheet out for a model without vision', async () => {
		files.set('/proj/a.js', enc(MODULE));
		const c = ctx({ visionSupported: false });
		const out = await call({ path: 'a.js' }, c);
		expect(c.pendingImages).toEqual([]);
		expect(out.result).not.toContain(SHEET_NOTE);
	});
});

describe('check_3d with verdict, for the 3D delegate’s final check', () => {
	it('answers as data, writes the GLB, and gives the model no sheet', async () => {
		files.set('/proj/assets/crate.js', enc(MODULE));
		const c = ctx();
		const out = await call({ path: 'assets/crate.js', out: 'assets/crate.glb', verdict: true }, c);
		expect(JSON.parse(out.result)).toEqual({
			ok: true,
			text: 'Wrote assets/crate.glb.\nSize: 1 m',
			problems: [],
			png: PNG
		});
		expect(files.get('/proj/assets/crate.glb')).toEqual([...GLB]);
		expect(c.pendingImages).toEqual([]);
		expect(c.onProgress).not.toHaveBeenCalled();
	});

	it('lists what fails', async () => {
		files.set('/proj/assets/crate.js', enc(MODULE));
		runner.runBuildModule.mockResolvedValue({
			glb: null,
			errors: [{ kind: 'error', message: 'boom', line: 7, file: 'build' }],
			missingTracks: []
		});
		const out = await call({ path: 'assets/crate.js', verdict: true });
		const verdict = JSON.parse(out.result);
		expect(verdict.ok).toBe(false);
		expect(verdict.problems).toEqual(['- line 7: boom']);
		expect(verdict.png).toBeNull();
	});
});
