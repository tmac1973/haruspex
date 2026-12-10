#!/usr/bin/env node
// Build static/helpers/office-builder.mjs: the office writers' builders
// (src/lib/office/nodeEntry.ts) as one ES module for the bundled Node, which
// core runs to make a document, spreadsheet or deck when no window is open
// (src-tauri/crates/haruspex-services/src/host_tools/office.rs).
// `@tauri-apps/api/core` becomes the builder's line to Rust
// (src/lib/office/nodeHost.ts).
// Skipped when the output is newer than every source it can include.
import { existsSync, readdirSync, statSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { build } from 'esbuild';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const entry = join(root, 'src/lib/office/nodeEntry.ts');
const out = join(root, 'static/helpers/office-builder.mjs');
const sources = (dir) =>
	readdirSync(join(root, dir))
		.filter((f) => f.endsWith('.ts') && !f.endsWith('.test.ts'))
		.map((f) => join(root, dir, f));
const inputs = [
	...sources('src/lib/office'),
	...sources('src/lib/documents'),
	...sources('src/lib/slides'),
	...sources('src/lib/utils'),
	...sources('src/lib/agent/tools'),
	join(root, 'node_modules/pdfmake/package.json'),
	join(root, 'node_modules/pptxgenjs/package.json'),
	fileURLToPath(import.meta.url)
];

const mtime = (p) => (existsSync(p) ? statSync(p).mtimeMs : 0);
if (existsSync(out) && inputs.every((p) => mtime(p) < mtime(out))) process.exit(0);

await build({
	entryPoints: [entry],
	bundle: true,
	platform: 'node',
	target: 'node22',
	format: 'esm',
	outfile: out,
	minify: true,
	legalComments: 'none',
	logLevel: 'warning',
	alias: { '@tauri-apps/api/core': join(root, 'src/lib/office/nodeHost.ts') },
	// Bundled CommonJS (pdfmake, jszip) may `require` Node's own modules.
	banner: {
		js: "import { createRequire as __hxRequire } from 'node:module'; const require = __hxRequire(import.meta.url);"
	}
});
console.warn(`office-builder: wrote ${out}`);
