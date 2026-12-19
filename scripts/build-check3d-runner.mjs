#!/usr/bin/env node
// Build static/helpers/check3d-runner.js: check_3d's call and its host over
// the app's loopback endpoints, as one classic (IIFE) script for the page the
// app opens in headless Chromium (src/lib/sandbox/check3dRunnerEntry.ts),
// with the 3D models job's judge (src/lib/models3d/verdict.ts).
// Skipped when the output is newer than every source it can include.
import { existsSync, readdirSync, statSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { build } from 'vite';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const entry = join(root, 'src/lib/sandbox/check3dRunnerEntry.ts');
const outDir = join(root, 'static/helpers');
const out = join(outDir, 'check3d-runner.js');
const sources = (dir) =>
	readdirSync(join(root, dir))
		.filter((f) => f.endsWith('.ts') && !f.endsWith('.test.ts'))
		.map((f) => join(root, dir, f));
const inputs = [
	...sources('src/lib/helpers/three'),
	...sources('src/lib/models3d'),
	...sources('src/lib/models3d/spec'),
	...sources('src/lib/assets/spec'),
	...sources('src/lib/sandbox'),
	...sources('src/lib/utils'),
	join(root, 'node_modules/3d_model_checker_core/package.json'),
	join(root, 'node_modules/three/package.json'),
	join(root, 'node_modules/gltf-validator/package.json'),
	fileURLToPath(import.meta.url)
];

const mtime = (p) => (existsSync(p) ? statSync(p).mtimeMs : 0);
if (existsSync(out) && inputs.every((p) => mtime(p) < mtime(out))) process.exit(0);

await build({
	configFile: false,
	logLevel: 'warn',
	resolve: { alias: { '#lib': join(root, 'src/lib') } },
	build: {
		lib: {
			entry,
			formats: ['iife'],
			name: 'HaruspexCheck3dRunner',
			fileName: () => 'check3d-runner.js'
		},
		outDir,
		emptyOutDir: false,
		minify: true,
		copyPublicDir: false
	}
});
console.warn(`check3d-runner: wrote ${out}`);
