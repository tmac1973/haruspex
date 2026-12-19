#!/usr/bin/env node
// Copy static/helpers/three-kit.js: three, GLTFExporter and the modelling kit
// as one classic (IIFE) script, for build modules run by check_3d in the
// sandboxed artifact page. The 3D core package builds it
// (`3d_model_checker_core/three-kit.js`); this puts it where the app serves
// it. Skipped when the copy is newer than the package.
import { copyFileSync, existsSync, mkdirSync, statSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const src = createRequire(import.meta.url).resolve('3d_model_checker_core/three-kit.js');
const outDir = join(root, 'static/helpers');
const out = join(outDir, 'three-kit.js');

const mtime = (p) => (existsSync(p) ? statSync(p).mtimeMs : 0);
if (mtime(src) < mtime(out)) process.exit(0);

mkdirSync(outDir, { recursive: true });
copyFileSync(src, out);
console.warn(`three-kit: wrote ${out}`);
