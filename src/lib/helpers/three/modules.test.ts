import { describe, expect, it } from 'vitest';
import { MAX_MODULES, resolveModuleGraph, rewriteImports, scanImports } from './modules';

const enc = (s: string) => [...new TextEncoder().encode(s)];

function reader(files: Record<string, string>, cwd: string | null = '/proj') {
	const map = new Map(Object.entries(files).map(([k, v]) => [k, enc(v)]));
	return {
		cwd,
		read: async (path: string) => {
			const f = map.get(path);
			if (!f) throw new Error('ENOENT');
			return f;
		}
	};
}

describe('scanImports & rewriteImports', () => {
	it('extracts static imports and re-exports while ignoring comments and strings', () => {
		const src = [
			`// import fake from './commented.js';`,
			`/* export * from './block-comment.js'; */`,
			`import * as THREE from 'three';`,
			`import {`,
			`  PALETTE,`,
			`  makeMat`,
			`} from './materials.js';`,
			`import './side-effect.js';`,
			`export { helper } from '../shared/util';`,
			`const s = "import x from './in-string.js'";`
		].join('\n');

		expect(scanImports(src)).toEqual([
			'three',
			'./materials.js',
			'./side-effect.js',
			'../shared/util'
		]);

		const rewritten = rewriteImports(
			src,
			new Map([
				['./materials.js', '@hx/src/materials.js'],
				['../shared/util', '@hx/shared/util.js']
			])
		);
		expect(rewritten.split('\n')).toHaveLength(src.split('\n').length);
		expect(rewritten).toContain(`} from '@hx/src/materials.js';`);
		expect(rewritten).toContain(`export { helper } from '@hx/shared/util.js';`);
		expect(rewritten).toContain(`// import fake from './commented.js';`);
		expect(rewritten).toContain(`const s = "import x from './in-string.js'";`);
	});
});

describe('resolveModuleGraph', () => {
	it('resolves relative imports, extensionless paths, bundled three addons, and cycles', async () => {
		const io = reader({
			'/proj/src/hero.js': [
				`import * as THREE from 'three';`,
				`import { RoundedBoxGeometry } from 'three/addons/geometries/RoundedBoxGeometry.js';`,
				`import { makeArmor } from './armor';`,
				`export function createHero() { return makeArmor(THREE, RoundedBoxGeometry); }`
			].join('\n'),
			'/proj/src/armor.js': [
				`import { STEEL } from '../palette/index.js';`,
				`import './hero.js';`,
				`export const makeArmor = () => STEEL;`
			].join('\n'),
			'/proj/palette/index.js': `export const STEEL = 0x8899aa;`
		});

		const got = await resolveModuleGraph(
			'src/hero.js',
			new TextDecoder().decode(new Uint8Array(await io.read('/proj/src/hero.js'))),
			io
		);
		if ('refused' in got) throw new Error(got.refused);
		expect(got.source).toContain(`import * as THREE from 'three';`);
		expect(got.source).toContain(`from '@hx/src/armor.js';`);
		expect(Object.keys(got.modules).sort()).toEqual(['@hx/palette/index.js', '@hx/src/armor.js']);
		expect(got.modules['@hx/src/armor.js']).toContain(`from '@hx/palette/index.js';`);
		expect(got.modules['@hx/src/armor.js']).toContain(`import '@hx/src/hero.js';`);
		expect(got.allSources).toHaveLength(3);
	});

	it('refuses unsupported bare specifiers', async () => {
		const io = reader({});
		const got = await resolveModuleGraph('a.js', `import * as CANNON from 'cannon-es';`, io);
		expect(got).toEqual({
			refused:
				'a.js imports "cannon-es", which is not available in check_3d (only "three", bundled three addons, and relative project files).'
		});
	});

	it('refuses relative imports that climb outside the working folder', async () => {
		const io = reader({});
		const got = await resolveModuleGraph('a.js', `import x from '../secret.js';`, io);
		expect(got).toEqual({
			refused: 'a.js: import "../secret.js" climbs outside the working folder.'
		});
	});

	it('refuses missing relative imports', async () => {
		const io = reader({});
		const got = await resolveModuleGraph('src/a.js', `import x from './missing.js';`, io);
		expect(got).toEqual({ refused: 'src/a.js: could not find imported module "./missing.js".' });
	});

	it('caps total loaded modules at MAX_MODULES', async () => {
		const files: Record<string, string> = {};
		for (let i = 0; i <= MAX_MODULES + 1; i++) {
			files[`/proj/m${i}.js`] = `import './m${i + 1}.js';`;
		}
		const io = reader(files);
		const got = await resolveModuleGraph('m0.js', files['/proj/m0.js'], io);
		expect(got).toEqual({
			refused: `check_3d loads at most ${MAX_MODULES} local modules in one run.`
		});
	});
});
