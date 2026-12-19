#!/usr/bin/env node
// Write src/lib/helpers/three/check3dTool.json, check_3d's name, description
// and parameters from the 3D core's callArgs, for the Rust side to include_str!.
// check3dTool.test.ts fails when the file drifts; run `npm run
// export:check3d-tool` then, after a core upgrade too.
import { execFileSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const out = join(root, 'src/lib/helpers/three/check3dTool.json');
const { CHECK_3D_DESCRIPTION, CHECK_3D_PARAMETERS } = await import(
	join(root, 'node_modules/3d_model_checker_core/dist/three/callArgs.js')
);
const tool = {
	name: 'check_3d',
	description: CHECK_3D_DESCRIPTION,
	parameters: CHECK_3D_PARAMETERS
};
writeFileSync(out, JSON.stringify(tool, null, '\t') + '\n');
execFileSync('npx', ['prettier', '--write', out], { cwd: root, stdio: 'ignore' });
console.warn(`check3d-tool: wrote ${out}`);
