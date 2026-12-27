#!/usr/bin/env node
// Every bundle.externalBin entry must be produced by each way of building the
// app: the release workflow, `make dev`, `make app` and dev-setup.sh.
//
// tauri-build validates each externalBin path at compile time, so an entry
// nothing fetches is not a missing feature — it fails the whole build with
// "resource path ... doesn't exist". That is invisible in CI, which stubs every
// sidecar (scripts/ci-placeholder-sidecars.sh), and the release build matrix
// only runs when release-please cuts a tag. So the gap surfaces for the first
// time during a release, after the tag exists, or on the next `make dev`.
//
// Both happened. `binaries/sd-server` was added to externalBin in #252, months
// after the previous release, and v0.2.3's build died on it across all three
// platforms. The fetch script existed the whole time — release.yml simply never
// called it. `make dev` missed ffmpeg the same way (#1113), then Pocket TTS
// (#2162). So existence is the wrong test; reachability from each route is the
// right one.

import { existsSync, readFileSync } from 'node:fs';

const conf = JSON.parse(readFileSync('src-tauri/tauri.conf.json', 'utf8'));
const stems = conf.bundle.externalBin.map((p) => p.split('/').pop());

/** Every script `text` invokes, by file name. Comments don't invoke anything. */
function scriptsIn(text) {
	const code = text.replace(/^\s*#.*$/gm, '');
	return [...code.matchAll(/(?:\.\/scripts|\$SCRIPT_DIR)\/([\w-]+\.sh)/g)].map((m) => m[1]);
}

/** `text` with every script it invokes, and the names of those scripts. */
function closure(route, text) {
	const seen = new Set();
	const queue = scriptsIn(text);
	let haystack = text;
	while (queue.length > 0) {
		const name = queue.shift();
		if (seen.has(name)) continue;
		seen.add(name);
		if (!existsSync(`scripts/${name}`)) {
			console.error(`check-sidecar-coverage: ${route} invokes scripts/${name}, which is missing`);
			process.exit(1);
		}
		const script = readFileSync(`scripts/${name}`, 'utf8');
		haystack += script;
		queue.push(...scriptsIn(script));
	}
	return { haystack, scripts: [...seen] };
}

/** The recipes `make <goal>` runs: its own and its prerequisites'. */
function recipes(makefile, goal) {
	const rules = new Map();
	let current = null;
	for (const line of makefile.split('\n')) {
		const rule = line.match(/^([\w-]+):(?!=)([^#]*)/);
		if (rule) {
			current = { needs: rule[2].split(/\s+/).filter(Boolean), recipe: '' };
			rules.set(rule[1], current);
		} else if (line.startsWith('\t') && current) {
			current.recipe += `${line}\n`;
		}
	}
	if (!rules.has(goal)) {
		console.error(`check-sidecar-coverage: the Makefile has no "${goal}" target`);
		process.exit(1);
	}
	const seen = new Set();
	const visit = (name) => {
		if (seen.has(name) || !rules.has(name)) return '';
		seen.add(name);
		const { needs, recipe } = rules.get(name);
		return needs.map(visit).join('') + recipe;
	};
	return visit(goal);
}

const makefile = readFileSync('Makefile', 'utf8');
const routes = [
	['.github/workflows/release.yml', readFileSync('.github/workflows/release.yml', 'utf8')],
	['make dev', recipes(makefile, 'dev')],
	['make app', recipes(makefile, 'app')],
	['scripts/dev-setup.sh', readFileSync('scripts/dev-setup.sh', 'utf8')]
];

let failed = false;
for (const [route, text] of routes) {
	const { haystack, scripts } = closure(route, text);
	for (const stem of stems.filter((s) => !haystack.includes(s))) {
		failed = true;
		console.error(
			`check-sidecar-coverage: externalBin "${stem}" is never produced by ${route}.\n` +
				`  Neither it nor any script it invokes (${scripts.join(', ')}) writes that name.\n` +
				`  tauri-build will fail with: resource path \`binaries/${stem}-<triple>\` doesn't exist.`
		);
	}
}
if (failed) process.exit(1);

console.log(
	`check-sidecar-coverage: OK — all ${stems.length} externalBin sidecars are produced by ` +
		routes.map(([route]) => route).join(', ')
);
